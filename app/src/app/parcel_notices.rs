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
use mailrs_store::parcels::{self as store, Row};

use super::App;
use super::notifications::parcel_key;

/// How long new mail waits to be read for parcels before its own
/// notification goes out. A slower read files the parcel all the same, and
/// its news follows.
const READING: Duration = Duration::from_secs(4);
/// The same for the number of its parcel, when the mail only links to it.
const LOOKING: Duration = Duration::from_secs(5);
/// Seconds between two looks for the numbers that are still missing. The
/// store knows which of them are worth another one.
const LOOK_EVERY: u32 = 20 * 60;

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

    /// Whether a shop's link may be opened for the number its mail left out.
    pub(super) fn looks_up_parcels(&self) -> bool {
        let wanted = self.settings_with(|s| {
            self.plugins_with(|p| PackagesPlugin::looks_up(&p.config_for(packages::ID, s)))
        });
        wanted && self.tracks_parcels()
    }

    /// Looks for the numbers that are missing, if the person wants that.
    /// One that turns up comes back as a change of the parcel.
    pub(super) fn look_up_parcels(self: &Rc<Self>) {
        if self.looks_up_parcels() {
            let core = Rc::clone(&self.core);
            glib::spawn_future_local(async move { core.look_up_parcel_numbers().await });
        }
    }

    /// Registers what a package notification offers, and tells what a mail
    /// brought when the app closed before it could.
    pub(super) fn start_parcel_notices(self: &Rc<Self>) {
        self.install_parcel_actions();
        self.parcels_changed();
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local(LOOK_EVERY, move || match weak.upgrade() {
            Some(app) => {
                app.look_up_parcels();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }

    /// A mail or a look at a shop's page changed a parcel.
    pub(super) fn parcels_changed(self: &Rc<Self>) {
        self.tell_parcel_news();
        self.look_up_parcels();
    }

    /// Goes over the parcels for news.
    fn tell_parcel_news(self: &Rc<Self>) {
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
                            Ok(_) => drop(read.send(id)),
                            Err(err) => {
                                tracing::debug!(%err, "could not read new mail for parcels")
                            }
                        }
                    }
                });
                let mut about: Vec<String> = Vec::new();
                let _ = tokio::time::timeout(READING, async {
                    while let Some(id) = reads.recv().await {
                        about.push(id);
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
        let told_of = self.parcels_of(account_id, &about).await;
        let lacks_number = |row: &Row| row.parcel.tracking.is_none();
        if self.looks_up_parcels() && told_of.values().flatten().any(lacks_number) {
            let looking = self.core.look_up_parcel_numbers();
            let _ = glib::future_with_timeout(LOOKING, looking).await;
        }
        self.post_parcel_news().await;
        // Asked again: its number may have shown a parcel to be the one the
        // carrier wrote about.
        let told_of = self.parcels_of(account_id, &about).await;
        let steps = self.parcels_told.steps.borrow();
        // Only the mail that brought the news: a later one about the same
        // step, such as the carrier's after the shop's, is mail like any other.
        found.retain(|message| {
            !told_of.get(&message.id).is_some_and(|rows| {
                rows.iter().any(|row| {
                    let step = row.parcel.step;
                    steps.get(&row.id) == Some(&step)
                        && row.parcel.reached(step) == Some(message.date)
                })
            })
        });
        found
    }

    /// The parcels each of these messages is about.
    async fn parcels_of(
        &self,
        account_id: AccountId,
        messages: &[String],
    ) -> HashMap<String, Vec<Row>> {
        let messages = messages.to_vec();
        let read = self.core.read(move |c| {
            messages
                .into_iter()
                .map(|id| {
                    let rows = store::rows_of_message(c, account_id, &id)?;
                    Ok((id, rows))
                })
                .collect::<mailrs_store::Result<_>>()
        });
        read.await.unwrap_or_default()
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
