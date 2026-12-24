//! Package notifications: one when a parcel has come or waits to be picked
//! up, and one the morning it goes out if the person asked for that too. A
//! click opens the parcel on the Packages page, and Open Mail the message
//! that told of it, whose own notification gives way to the parcel's.
//! `mailrs_client::parcels::news` decides which parcels are news.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use chrono::Local;
use gtk::{gio, glib};
use mailrs_client::parcels::news::{self, Wish};
use mailrs_client::plugins::packages::{self, PackagesPlugin};
use mailrs_domain::booking::Step;
use mailrs_domain::{AccountId, MessageMeta};
use mailrs_store::parcels as store;

use super::App;
use super::notifications::parcel_key;

/// How long new mail waits to be read for parcels before its own
/// notification goes out. A slower read files the parcel all the same, and
/// its news follows.
const READING: Duration = Duration::from_secs(4);

/// What this run has told of parcels.
#[derive(Default)]
pub(super) struct Told {
    /// One pass posts and writes down at a time, so two events that come
    /// together never tell the same news twice.
    turn: tokio::sync::Mutex<()>,
    /// The step each parcel was last told at.
    steps: RefCell<HashMap<i64, Step>>,
}

impl App {
    /// Whether the Packages plugin is on.
    pub(super) fn tracks_parcels(&self) -> bool {
        self.settings_with(|s| self.plugins_with(|p| p.is_enabled(packages::ID, s)))
    }

    /// Hands the engine the plugin's switch.
    pub(super) fn follow_parcel_switch(&self) {
        mailrs_sync::set_tracking(self.tracks_parcels());
    }

    /// The switch changed. Turned on, the mail that is here already is read
    /// at once rather than at the next check.
    pub(super) fn parcel_switch_changed(&self) {
        self.follow_parcel_switch();
        if self.tracks_parcels() {
            self.core.poke_all();
        }
    }

    /// Registers what a package notification offers, and tells what a mail
    /// brought when the app closed before it could.
    pub(super) fn start_parcel_notices(self: &Rc<Self>) {
        self.install_parcel_actions();
        self.tell_parcel_news();
    }

    /// Goes over the parcels for news, after a mail changed one.
    pub(super) fn tell_parcel_news(self: &Rc<Self>) {
        let this = Rc::clone(self);
        glib::spawn_future_local(async move { this.post_parcel_news().await });
    }

    /// Posts what the person has not been told yet, and writes each step
    /// down once the desktop took its notification.
    async fn post_parcel_news(self: &Rc<Self>) {
        // The demo tells nobody that a made-up parcel came.
        if self.core.demo || !self.tracks_parcels() {
            return;
        }
        let _turn = self.parcels_told.turn.lock().await;
        let read = self
            .core
            .read(|c| Ok((store::list(c)?, store::since(c)?)))
            .await;
        let (rows, since) = match read {
            Ok(read) => read,
            Err(err) => return tracing::warn!(%err, "could not read the packages for news"),
        };
        let (wish, named) = self.settings_with(|s| {
            let wish = self.plugins_with(|p| PackagesPlugin::wish(&p.config_for(packages::ID, s)));
            (wish, s.notification_previews)
        });
        let today = Local::now().date_naive();
        let plan = news::plan(&rows, since, wish, named, today, mailrs_sync::parcel_day);
        let mut told = plan.quiet;
        for notice in &plan.notices {
            if self.notifications.parcels(notice).await {
                let mut steps = self.parcels_told.steps.borrow_mut();
                steps.extend(notice.parcels.iter().copied());
                told.extend(&notice.parcels);
            }
        }
        if told.is_empty() {
            return;
        }
        let written = self
            .core
            .write(move |c| {
                told.iter()
                    .try_for_each(|(id, step)| store::told(c, *id, *step))
            })
            .await;
        if let Err(err) = written {
            tracing::warn!(%err, "could not record what was told of the packages");
        }
    }

    /// Reads new mail for parcels and tells their news first. What comes
    /// back is the mail that still needs a notification of its own: all of
    /// it but the messages whose news went out as a parcel's.
    pub(super) async fn after_parcel_news(
        self: &Rc<Self>,
        account_id: AccountId,
        mut found: Vec<MessageMeta>,
    ) -> Vec<MessageMeta> {
        let wish = self.settings_with(|s| {
            self.plugins_with(|p| PackagesPlugin::wish(&p.config_for(packages::ID, s)))
        });
        if self.core.demo || wish == Wish::Never || !self.tracks_parcels() {
            return found;
        }
        let Some(sync) = self.core.account(account_id) else {
            return found;
        };
        let ids: Vec<String> = found.iter().map(|m| m.id.clone()).collect();
        let about = self
            .core
            .call(async move {
                let (read, mut reads) = tokio::sync::mpsc::unbounded_channel();
                // Its own task, so a read that outlasts the wait is finished
                // rather than dropped half way.
                tokio::spawn(async move {
                    for id in ids {
                        match sync.parcels_in(&id).await {
                            Ok(parcels) if parcels.is_empty() => {}
                            Ok(parcels) => drop(read.send((id, parcels))),
                            Err(err) => {
                                tracing::debug!(%err, "could not read new mail for parcels")
                            }
                        }
                    }
                });
                let mut about: HashMap<String, Vec<i64>> = HashMap::new();
                let _ = tokio::time::timeout(READING, async {
                    while let Some((id, parcels)) = reads.recv().await {
                        about.insert(id, parcels);
                    }
                })
                .await;
                Ok::<_, std::convert::Infallible>(about)
            })
            .await
            .unwrap_or_default();
        if about.is_empty() {
            return found;
        }
        self.post_parcel_news().await;
        let parcels: Vec<i64> = about.values().flatten().copied().collect();
        let rows = self
            .core
            .read(move |c| {
                parcels
                    .iter()
                    .filter_map(|id| store::get(c, *id).transpose())
                    .collect::<mailrs_store::Result<Vec<_>>>()
            })
            .await
            .unwrap_or_default();
        let steps = self.parcels_told.steps.borrow();
        // Only the mail that brought the news: a later one about the same
        // step, such as the carrier's after the shop's, is mail like any other.
        found.retain(|message| {
            !about.get(&message.id).is_some_and(|parcels| {
                rows.iter().any(|row| {
                    let step = row.parcel.step;
                    parcels.contains(&row.id)
                        && steps.get(&row.id) == Some(&step)
                        && row.parcel.reached(step) == Some(message.date)
                })
            })
        });
        found
    }

    /// Takes back a parcel's notification, once the person has seen the
    /// parcel in the app.
    pub(crate) fn parcel_seen(&self, id: i64) {
        self.notifications.withdraw(&parcel_key(id));
    }

    fn install_parcel_actions(self: &Rc<Self>) {
        let add = |name: &str, run: fn(&Rc<App>, Option<i64>)| {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, parameter| {
                let id = parameter
                    .and_then(|p| p.get::<String>())
                    .and_then(|id| id.parse().ok());
                if let Some(app) = weak.upgrade() {
                    run(&app, id);
                }
            });
            self.gio.add_action(&action);
        };
        // Without a number, from the notification that names several, the
        // page alone opens.
        add("show-parcel", |app, id| app.show_window().show_parcel(id));
        add("parcel-mail", |app, id| {
            let Some(id) = id else { return };
            app.parcel_seen(id);
            let app = Rc::clone(app);
            glib::spawn_future_local(async move {
                let mail = app.core.read(move |c| store::mail_of(c, id)).await;
                let window = app.show_window();
                match mail {
                    Ok(Some((account_id, thread_id, _))) => {
                        window.open_parcel_mail(account_id, thread_id);
                    }
                    // Deleted since: the parcel still says what it said.
                    _ => window.show_parcel(Some(id)),
                }
            });
        });
    }
}
