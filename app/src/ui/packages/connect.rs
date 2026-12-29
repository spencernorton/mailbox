//! A carrier that writes of a delivery only once the person asks for it:
//! the offer over the parcels nobody reported, the steps that turn its
//! mails on, and the row in the plugin's settings that says whether they
//! come.
//!
//! The carrier's own page opens in the browser, and the person signs in
//! there. Nothing of that account comes back to the app, so the next mail
//! is what shows whether it worked.

use std::rc::Rc;

use adw::prelude::*;
use chrono::{Local, NaiveDate};
use gtk::{gio, glib};
use mailrs_client::parcels::Mood;
use mailrs_client::parcels::notices::{self, Offer, Standing, Steps};
use mailrs_domain::parcel::{Carrier, Coming};
use mailrs_domain::translate::{fill, gettext, with_reason};
use mailrs_store::parcels as store;

use super::rows::Tile;
use super::{Packages, Width, now, parts};
use crate::app::App;

/// The page's side margins in the dialog, and the gap between its parts.
const SIDE: i32 = 20;
const GAP: i32 = 14;

fn column(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, gap)
}

/// The offer over the parcels nobody reported.
pub(super) struct Bar {
    pub root: gtk::Box,
    pub tile: Tile,
    /// The button that opens the steps, at the end of the line, and the
    /// same under the words where the line is too short for both.
    beside: gtk::Button,
    below: gtk::Button,
}

impl Bar {
    pub fn new(page: &Rc<Packages>, offer: &Offer) -> Bar {
        let connect = || {
            let label = format!("{}…", notices::title(&offer.carrier));
            let button = gtk::Button::builder()
                .label(label)
                .valign(gtk::Align::Center)
                .halign(gtk::Align::Start)
                .css_classes(["cts-btn", "pk-act", "yes"])
                .build();
            let (weak, carrier) = (Rc::downgrade(page), offer.carrier.clone());
            button.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.connect(carrier.clone());
                }
            });
            button
        };
        let (beside, below) = (connect(), connect());
        below.add_css_class("below");
        let words = column(2);
        words.set_hexpand(true);
        words.set_valign(gtk::Align::Center);
        words.append(&parts::label(&offer.title, &["pk-offer-title"]));
        words.append(&parts::label(&offer.body, &["pk-offer-body"]));
        words.append(&below);
        let away = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text(gettext("Dismiss"))
            .valign(gtk::Align::Center)
            .css_classes(["cts-iconbtn"])
            .build();
        crate::ui::name(&away, &gettext("Dismiss"));
        let (weak, carrier) = (Rc::downgrade(page), offer.carrier.clone());
        away.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.decline(carrier.clone());
            }
        });
        let tile = Tile::new(page, Some(offer.carrier.clone()));
        let root = gtk::Box::builder()
            .accessible_role(gtk::AccessibleRole::Group)
            .css_classes(["pk-offer"])
            .build();
        crate::ui::name(&root, &offer.title);
        root.append(&tile.root);
        root.append(&words);
        root.append(&beside);
        root.append(&away);
        Bar {
            root,
            tile,
            beside,
            below,
        }
    }

    pub fn fit(&self, width: Width) {
        self.beside.set_visible(width != Width::Narrow);
        self.below.set_visible(width == Width::Narrow);
    }
}

/// The style class of how a line feels, and the sign before it.
fn mood(mood: Mood) -> (&'static str, &'static str) {
    match mood {
        Mood::Good => ("good", "penguin-mail-ct-ok-symbolic"),
        Mood::Trouble => ("bad", "dialog-warning-symbolic"),
        Mood::Plain => ("plain", "content-loading-symbolic"),
    }
}

/// `text` as markup, with the words the carrier's page uses in bold.
fn marked(text: &str, names: &[&str]) -> String {
    let text = glib::markup_escape_text(text).to_string();
    names.iter().fold(text, |text, name| {
        text.replace(name, &format!("<b>{name}</b>"))
    })
}

/// The dialog, and the button that says the person went through the steps.
pub(super) struct Dialog {
    pub dialog: adw::Dialog,
    pub done: gtk::Button,
}

/// Opens a page in the browser for the button that was pressed, and says
/// whether it did.
pub(super) type Opener = fn(&'static str, &gtk::Button, Box<dyn FnOnce(bool)>);

fn in_browser(page: &'static str, from: &gtk::Button, then: Box<dyn FnOnce(bool)>) {
    let window = from.root().and_downcast::<gtk::Window>();
    gtk::UriLauncher::new(page).launch(window.as_ref(), gio::Cancellable::NONE, |opened| {
        then(opened.is_ok());
    });
}

/// The steps for `carrier`, or nothing when it has none.
pub(super) fn dialog(
    carrier: &Carrier,
    standing: &Standing,
    today: NaiveDate,
    opener: Opener,
) -> Option<Dialog> {
    let Steps {
        intro,
        open,
        page,
        steps,
        names,
        notes,
    } = notices::steps(carrier, standing.address.as_deref())?;
    let body = column(GAP);
    body.set_margin_top(8);
    body.set_margin_bottom(SIDE);
    body.set_margin_start(SIDE);
    body.set_margin_end(SIDE);
    if standing.coming != Coming::Off {
        let day_of = mailrs_sync::parcel_day;
        let (words, feels) = notices::line(carrier, standing.coming, today, day_of);
        let (class, sign) = mood(feels);
        let line = gtk::Box::builder()
            .spacing(8)
            .css_classes(["pk-status", "pk-standing", class])
            .build();
        line.append(
            &gtk::Image::builder()
                .icon_name(sign)
                .valign(gtk::Align::Start)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build(),
        );
        line.append(&parts::label(&words, &[]));
        body.append(&line);
    }
    body.append(&parts::label(&intro, &[]));

    let open_button = gtk::Button::builder()
        .child(&crate::ui::external_link_content(&open, 6))
        .halign(gtk::Align::Start)
        .css_classes(["cts-btn", "pk-act", "yes"])
        .build();
    crate::ui::name(&open_button, &open);
    let missed = fill(
        &gettext("Your browser did not open. The page is {page}"),
        &[("page", page)],
    );
    let missed = parts::label(&missed, &["pk-offer-body"]);
    missed.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    missed.set_selectable(true);
    missed.set_visible(false);
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list", "pk-steps"])
        .build();
    for (number, text) in (1..).zip(&steps) {
        let badge = gtk::Label::builder()
            .label(number.to_string())
            .valign(gtk::Align::Start)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .css_classes(["pk-step"])
            .build();
        let words = parts::label("", &[]);
        words.set_markup(&marked(text, &names));
        let said = column(8);
        said.set_hexpand(true);
        said.append(&words);
        if number == 1 {
            said.append(&open_button);
            said.append(&missed);
        }
        let line = gtk::Box::builder().css_classes(["pk-step-line"]).build();
        line.append(&badge);
        line.append(&said);
        let row = gtk::ListBoxRow::builder()
            .activatable(false)
            .selectable(false)
            .focusable(false)
            .child(&line)
            .build();
        crate::ui::name(&row, text);
        list.append(&row);
    }
    body.append(&list);
    let small = column(6);
    for note in &notes {
        small.append(&parts::label(note, &["pk-offer-body"]));
    }
    body.append(&small);

    // Once they come there is nothing to set up, and nothing to save.
    let works = matches!(standing.coming, Coming::On(_));
    let cancel = gtk::Button::with_label(&match works {
        true => gettext("Close"),
        false => gettext("Cancel"),
    });
    let done = gtk::Button::builder()
        .label(gettext("Done"))
        .visible(!works)
        .sensitive(false)
        .build();
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&done);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(
        &gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .child(&body)
            .build(),
    ));
    let dialog = adw::Dialog::builder()
        .title(notices::title(carrier))
        .content_width(460)
        .child(&toolbar)
        .css_classes(["pk-connect"])
        .build();
    let closes = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = closes.upgrade() {
            dialog.close();
        }
    });
    // Nobody is done before they saw the page. With it open, Done is what
    // is left to press here.
    let next = done.downgrade();
    open_button.connect_clicked(move |button| {
        let (next, missed) = (next.clone(), missed.downgrade());
        let from = button.downgrade();
        let then = move |opened: bool| {
            let (Some(done), Some(missed)) = (next.upgrade(), missed.upgrade()) else {
                return;
            };
            done.set_sensitive(true);
            missed.set_visible(!opened);
            if !opened {
                missed.announce(&missed.text(), gtk::AccessibleAnnouncementPriority::Medium);
            } else if let Some(from) = from.upgrade().filter(|_| done.is_visible()) {
                from.remove_css_class("yes");
                done.add_css_class("suggested-action");
                done.grab_focus();
            }
        };
        opener(page, button, Box::new(then));
    });
    dialog.set_focus(Some(&open_button));
    Some(Dialog { dialog, done })
}

/// How things stand with the mails of `carrier`. A store that does not
/// answer is no reason to keep the steps from the person.
async fn standing(app: &Rc<App>, carrier: &Carrier, today: NaiveDate) -> Standing {
    let of = carrier.clone();
    let read = app
        .core
        .read(move |c| notices::standing(c, &of, today, mailrs_sync::parcel_day))
        .await;
    read.unwrap_or_else(|err| {
        tracing::warn!(%err, "could not read whether a carrier writes of deliveries");
        Standing::default()
    })
}

/// Shows the steps for `carrier` over `parent`. `done` gets what there is
/// to say once the person went through them, or why it could not be saved.
pub(super) fn present(
    parent: &impl IsA<gtk::Widget>,
    app: &Rc<App>,
    carrier: Carrier,
    done: impl Fn(Result<String, String>) + 'static,
) {
    let (parent, app) = (parent.as_ref().downgrade(), Rc::clone(app));
    glib::spawn_future_local(async move {
        let today = Local::now().date_naive();
        let standing = standing(&app, &carrier, today).await;
        let shown = dialog(&carrier, &standing, today, in_browser);
        let (Some(parent), Some(shown)) = (parent.upgrade(), shown) else {
            return;
        };
        let (done, closes) = (Rc::new(done), shown.dialog.downgrade());
        shown.done.connect_clicked(move |_| {
            if let Some(dialog) = closes.upgrade() {
                dialog.close();
            }
            let (core, carrier) = (Rc::clone(&app.core), carrier.clone());
            let done = Rc::clone(&done);
            glib::spawn_future_local(async move {
                let (of, at) = (carrier.clone(), now());
                let written = core
                    .write(move |c| store::asked_for_notices(c, &of, at))
                    .await;
                done(match written {
                    Ok(()) => Ok(notices::done(&carrier)),
                    Err(err) => {
                        let said = gettext("Could not save the change: {reason}");
                        Err(with_reason(&said, &err, &[]))
                    }
                });
            });
        });
        shown.dialog.present(Some(&parent));
    });
}

/// The row in the plugin's settings for each carrier that has to be asked.
/// It says how things stand and opens the steps.
pub fn rows(app: &Rc<App>) -> Vec<adw::ActionRow> {
    Carrier::with_notices()
        .map(|carrier| {
            let row = crate::ui::plain_row().activatable(true).build();
            row.set_title(&notices::title(&carrier));
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            tell(&row, app, &carrier);
            let weak = Rc::downgrade(app);
            row.connect_activated(move |row| {
                let Some(app) = weak.upgrade() else { return };
                let (shown, of) = (row.downgrade(), carrier.clone());
                let after = Rc::downgrade(&app);
                present(row, &app, carrier.clone(), move |saved| {
                    let (Some(row), Some(app)) = (shown.upgrade(), after.upgrade()) else {
                        return;
                    };
                    match saved {
                        Ok(_) => tell(&row, &app, &of),
                        Err(why) => row.set_subtitle(&why),
                    }
                    // Its page may be open behind Preferences.
                    if let Some(window) = app.window() {
                        window.packages.reload();
                    }
                });
            });
            row
        })
        .collect()
}

/// Puts how things stand with the mails of `carrier` under the row's title.
fn tell(row: &adw::ActionRow, app: &Rc<App>, carrier: &Carrier) {
    let (row, app, carrier) = (row.downgrade(), Rc::clone(app), carrier.clone());
    glib::spawn_future_local(async move {
        let today = Local::now().date_naive();
        let coming = standing(&app, &carrier, today).await.coming;
        let (words, _) = notices::line(&carrier, coming, today, mailrs_sync::parcel_day);
        if let Some(row) = row.upgrade() {
            row.set_subtitle(&words);
        }
    });
}
