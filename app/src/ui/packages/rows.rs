//! One parcel on the page: a line that says what it is, how far it is and
//! where, and under it, when the line is pressed, the days it passed each
//! place, its numbers and what to do about it.

use std::rc::Rc;

use adw::prelude::*;
use mailrs_client::parcels::{self, Card, Mood, Stop};
use mailrs_client::plugins::packages::ICON;
use mailrs_domain::parcel::Group;
use mailrs_domain::translate::gettext;

use super::{Packages, Width, parts};
use crate::ui::copied::Copied;

/// What a button under a line does.
type Press = Box<dyn Fn(&Rc<Packages>, &gtk::Button)>;

/// How wide the places a parcel passes stand where there is room to spare,
/// so they stay together over the numbers and the buttons.
const STOPS_WIDE: i32 = 600;

/// The widgets of one parcel that change while it is on the page.
pub(super) struct Row {
    pub root: gtk::Box,
    /// The line, which shows and hides the details.
    pub line: gtk::Button,
    details: gtk::Revealer,
    stops: gtk::Grid,
    track: gtk::Box,
    /// Where it is, at the end of the line, and the same under the name
    /// where the line is too short for both.
    place: gtk::Box,
    below: gtk::Label,
}

fn column() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 0)
}

/// A label that stays on one line.
fn words(text: &str, classes: &[&str]) -> gtk::Label {
    gtk::Label::builder()
        .label(text)
        .xalign(0.0)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .single_line_mode(true)
        .visible(!text.is_empty())
        .css_classes(classes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        .build()
}

/// The style class of how a parcel's news feels.
fn mood_class(card: &Card) -> &'static str {
    match (card.mood, card.group) {
        (Mood::Good, _) => "good",
        (Mood::Trouble, _) => "bad",
        (Mood::Plain, Group::Today) => "today",
        (Mood::Plain, _) => "plain",
    }
}

impl Row {
    pub fn new(page: &Rc<Packages>, card: &Card, first: bool) -> Row {
        let mood = mood_class(card);
        let tile = gtk::Image::builder()
            .icon_name(match card.mood {
                Mood::Good => "penguin-mail-ct-ok-symbolic",
                Mood::Trouble => "dialog-warning-symbolic",
                Mood::Plain => ICON,
            })
            .pixel_size(18)
            .valign(gtk::Align::Center)
            .css_classes(["pk-tile", mood])
            .build();
        let name = column();
        name.set_hexpand(true);
        name.set_valign(gtk::Align::Center);
        name.append(&words(&card.title, &["pk-name"]));
        name.append(&words(&card.from, &["pk-from"]));
        let detail = [card.status.as_str(), card.detail.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let below = words(&detail, &["pk-status", "below", mood]);
        name.append(&below);

        let track = track(&card.stops, mood);
        let place = column();
        place.set_valign(gtk::Align::Center);
        place.add_css_class("pk-place");
        for (text, classes) in [
            (&card.status, &["pk-status", mood][..]),
            (&card.detail, &["pk-detail"][..]),
        ] {
            let label = words(text, classes);
            label.set_xalign(1.0);
            place.append(&label);
        }
        let inner = gtk::Box::builder().css_classes(["pk-inner"]).build();
        inner.append(&tile);
        inner.append(&name);
        inner.append(&track);
        inner.append(&place);
        let line = gtk::Button::builder()
            .child(&inner)
            .css_classes(["pk-line"])
            .build();
        crate::ui::name(&line, &card.spoken());

        let stops = stops(card);
        let details = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(200)
            .child(&details(page, card, &stops))
            .build();
        let root = column();
        root.set_accessible_role(gtk::AccessibleRole::ListItem);
        root.add_css_class("pk-item");
        if !first {
            root.append(&gtk::Box::builder().css_classes(["pk-sep"]).build());
        }
        root.append(&line);
        root.append(&details);
        let (weak, id) = (Rc::downgrade(page), card.id);
        line.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.toggle(id);
            }
        });
        Row {
            root,
            line,
            details,
            stops,
            track,
            place,
            below,
        }
    }

    pub fn set_open(&self, open: bool) {
        self.details.set_reveal_child(open);
        self.line
            .update_state(&[gtk::accessible::State::Expanded(Some(open))]);
        match open {
            true => self.root.add_css_class("open"),
            false => self.root.remove_css_class("open"),
        }
    }

    pub fn fit(&self, width: Width) {
        self.track.set_visible(width == Width::Wide);
        self.place.set_visible(width != Width::Narrow);
        self.below.set_visible(width == Width::Narrow);
        let (request, align) = match width {
            Width::Wide => (STOPS_WIDE, gtk::Align::Start),
            Width::Medium | Width::Narrow => (-1, gtk::Align::Fill),
        };
        self.stops.set_width_request(request);
        self.stops.set_halign(align);
    }
}

/// How far the parcel is, as four short bars. They hide while the line is
/// open, since the places under it say the same with their days.
fn track(stops: &[Stop], mood: &str) -> gtk::Box {
    let track = gtk::Box::builder()
        .homogeneous(true)
        .spacing(3)
        .valign(gtk::Align::Center)
        // The button around it says all this in words.
        .accessible_role(gtk::AccessibleRole::Presentation)
        .css_classes(["pk-track", mood])
        .build();
    for stop in stops {
        let bar = gtk::Box::builder().css_classes(["pk-bar"]).build();
        if stop.passed {
            bar.add_css_class("on");
        }
        track.append(&bar);
    }
    track
}

/// The places it passes, each with the day a mail told of it.
fn stops(card: &Card) -> gtk::Grid {
    let grid = gtk::Grid::builder()
        .column_homogeneous(true)
        // With `Row::fit`'s alignment, GTK would else ask how wide the names
        // are at this height, which wrapping names cannot answer.
        .valign(gtk::Align::Start)
        .css_classes(["pk-stops", mood_class(card)])
        .build();
    for (at, stop) in (0..).zip(&card.stops) {
        let mark = gtk::Box::builder().build();
        let dot = gtk::Box::builder()
            .valign(gtk::Align::Center)
            .css_classes(["pk-dot"])
            .build();
        mark.append(&dot);
        if let Some(next) = card.stops.get(at as usize + 1) {
            let line = gtk::Box::builder()
                .hexpand(true)
                .valign(gtk::Align::Center)
                .css_classes(["pk-way"])
                .build();
            if next.passed {
                line.add_css_class("on");
            }
            mark.append(&line);
        }
        let name = parts::label(&stop.name, &["pk-stop"]);
        let when = parts::label(&stop.when, &["pk-when"]);
        if stop.passed {
            dot.add_css_class("on");
            name.add_css_class("on");
        }
        // Together, so a day stays under its place when the next one wraps.
        let said = column();
        said.append(&name);
        said.append(&when);
        grid.attach(&mark, at, 0, 1, 1);
        grid.attach(&said, at, 1, 1, 1);
    }
    grid
}

/// A number with its name and a button that copies it.
fn number(said: &str, value: &str, copy: &str) -> gtk::Box {
    let holder = gtk::Box::builder()
        .spacing(6)
        .valign(gtk::Align::Center)
        .build();
    holder.append(&words(said, &["pk-what"]));
    let label = words(value, &["pk-number"]);
    label.set_selectable(true);
    // Reached by the button beside it, so Tab does not stop twice.
    label.set_focusable(false);
    holder.append(&label);
    let button = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text(copy)
        .valign(gtk::Align::Center)
        .css_classes(["cts-iconbtn", "pk-copy"])
        .build();
    crate::ui::name(&button, copy);
    let copied = Copied::new(&button);
    let value = value.to_string();
    button.connect_clicked(move |button| {
        button.clipboard().set_text(&value);
        copied.show();
        button.announce(
            &gettext("Copied"),
            gtk::AccessibleAnnouncementPriority::Medium,
        );
    });
    holder.append(&button);
    holder
}

/// What shows once the line is pressed.
fn details(page: &Rc<Packages>, card: &Card, stops: &gtk::Grid) -> gtk::Box {
    let holder = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .css_classes(["pk-details"])
        .build();
    holder.append(stops);

    let numbers = adw::WrapBox::builder()
        .child_spacing(20)
        .line_spacing(2)
        .visible(card.tracking.is_some() || card.order.is_some())
        .build();
    for (value, said, copy) in [
        (
            &card.tracking,
            gettext("Tracking number"),
            gettext("Copy Tracking Number"),
        ),
        (
            &card.order,
            gettext("Order number"),
            gettext("Copy Order Number"),
        ),
    ] {
        if let Some(value) = value {
            numbers.append(&number(&said, value, &copy));
        }
    }
    holder.append(&numbers);

    let actions = adw::WrapBox::builder()
        .child_spacing(8)
        .line_spacing(8)
        .build();
    let add = |label: String, class: Option<&str>, run: Press| {
        let button = gtk::Button::builder()
            .label(label)
            .css_classes(["cts-btn", "pk-act"])
            .build();
        if let Some(class) = class {
            button.add_css_class(class);
        }
        let weak = Rc::downgrade(page);
        button.connect_clicked(move |button| {
            if let Some(page) = weak.upgrade() {
                run(&page, button);
            }
        });
        actions.append(&button);
    };
    if let Some(link) = card.page.clone() {
        add(
            gettext("Track Package"),
            Some("yes"),
            Box::new(move |_, button| crate::ui::open_https(link.as_str(), button)),
        );
    }
    if let Some(mail) = card.mail.clone() {
        add(
            gettext("Open Mail"),
            None,
            Box::new(move |page, _| {
                (page.hooks.open_mail)(mail.account_id, mail.thread_id.clone());
            }),
        );
    }
    let (id, title) = (card.id, card.title.clone());
    match (card.delivered(), card.by_hand) {
        (false, _) => add(
            gettext("Mark as Delivered"),
            None,
            Box::new(move |page, _| page.mark(vec![id], &title, true)),
        ),
        (true, true) => add(
            gettext("Not Delivered Yet"),
            None,
            Box::new(move |page, _| page.mark(vec![id], &title, false)),
        ),
        (true, false) => {}
    }
    let title = card.title.clone();
    add(
        gettext("Remove"),
        None,
        Box::new(move |page, _| page.remove(id, &title)),
    );
    holder.append(&actions);
    holder
}

/// The heading over one group.
pub(super) struct Heading {
    pub root: gtk::Box,
    /// What the group means, beside the title, and the same under it where
    /// the line is too short for both.
    note: gtk::Label,
    below: gtk::Label,
}

impl Heading {
    pub fn fit(&self, width: Width) {
        let said = !self.note.label().is_empty();
        self.note.set_visible(said && width != Width::Narrow);
        self.below.set_visible(said && width == Width::Narrow);
    }
}

impl Packages {
    /// The heading over one group, and what can be done with all of it.
    pub(super) fn heading(self: &Rc<Self>, group: &[Card]) -> Heading {
        let head = gtk::Box::builder().css_classes(["tk-group"]).build();
        let kind = group[0].group;
        let title = parts::label(&parcels::heading(kind), &["tk-group-title"]);
        title.set_accessible_role(gtk::AccessibleRole::Heading);
        let said = parcels::heading_note(kind).unwrap_or_default();
        let note = parts::label(&said, &["tk-group-sub"]);
        note.set_hexpand(true);
        let below = parts::label(&said, &["tk-group-sub"]);
        let line = gtk::Box::builder().spacing(8).build();
        line.append(&title);
        line.append(&note);
        let text = column();
        text.set_hexpand(true);
        text.append(&line);
        text.append(&below);
        head.append(&text);
        if kind == Group::Silent {
            let all = gtk::Button::builder()
                .label(gettext("Mark All as Delivered"))
                .valign(gtk::Align::Center)
                .css_classes(["flat", "tk-link"])
                .build();
            let ids: Vec<i64> = group.iter().map(|card| card.id).collect();
            let title = group[0].title.clone();
            let weak = Rc::downgrade(self);
            all.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.mark(ids.clone(), &title, true);
                }
            });
            head.append(&all);
        }
        Heading {
            root: head,
            note,
            below,
        }
    }
}
