//! The suggestion list under the search field.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gdk, glib, pango};
use mailrs_domain::translate::{fill, gettext};

use super::autocomplete::{
    Contacts, Lookup, PendingLookup, address_key, address_menu, menu_has_focus,
};
use crate::ui::safe_popover::safe_popup_at;
use mailrs_client::search::{Suggestion, suggestions};

struct Suggest {
    entry: gtk::SearchEntry,
    popover: gtk::Popover,
    list: gtk::ListBox,
    contacts: Contacts,
    lookup: Lookup,
    pending: PendingLookup,
    labels: Box<dyn Fn() -> Vec<String>>,
    shown: RefCell<Vec<Suggestion>>,
    /// Set once the arrows moved into the list, so Enter picks a row
    /// instead of running the plain search.
    chosen: Cell<bool>,
    /// Set while the entry text is being replaced by a pick.
    picking: Cell<bool>,
}

/// Suggests searches under `entry`. `labels` gives label names to offer.
pub fn attach(
    entry: &gtk::SearchEntry,
    contacts: Contacts,
    lookup: Lookup,
    labels: impl Fn() -> Vec<String> + 'static,
) {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .focusable(false)
        .build();
    let popover = gtk::Popover::builder()
        .child(&list)
        .autohide(false)
        .has_arrow(false)
        .focusable(false)
        .position(gtk::PositionType::Bottom)
        .halign(gtk::Align::Start)
        .build();
    popover.set_parent(entry);
    let suggest = Rc::new(Suggest {
        entry: entry.clone(),
        popover,
        list,
        contacts,
        lookup,
        pending: PendingLookup::default(),
        labels: Box::new(labels),
        shown: RefCell::new(Vec::new()),
        chosen: Cell::new(false),
        picking: Cell::new(false),
    });

    let weak = Rc::downgrade(&suggest);
    entry.connect_changed(move |_| {
        if let Some(s) = weak.upgrade() {
            s.update();
        }
    });
    let weak = Rc::downgrade(&suggest);
    suggest.list.connect_row_activated(move |_, row| {
        if let Some(s) = weak.upgrade() {
            s.pick(row.index() as usize);
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let weak = Rc::downgrade(&suggest);
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        let Some(s) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        if !s.popover.is_visible() {
            if matches!(
                key,
                gdk::Key::Escape | gdk::Key::Return | gdk::Key::KP_Enter
            ) {
                s.pending.cancel();
            }
            return glib::Propagation::Proceed;
        }
        if menu_has_focus(&s.list) {
            return glib::Propagation::Proceed;
        }
        if address_key(&s.list, key, modifiers) {
            return glib::Propagation::Stop;
        }
        match key {
            gdk::Key::Down => s.step(1),
            gdk::Key::Up => s.step(-1),
            gdk::Key::Return | gdk::Key::KP_Enter if s.chosen.get() => {
                let index = s.list.selected_row().map_or(0, |r| r.index() as usize);
                s.pick(index);
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                s.dismiss();
                return glib::Propagation::Proceed;
            }
            gdk::Key::Escape => s.dismiss(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    entry.add_controller(keys);
    let focus = gtk::EventControllerFocus::new();
    let weak = Rc::downgrade(&suggest);
    focus.connect_leave(move |_| {
        let later = weak.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            if let Some(s) = later.upgrade()
                && !s
                    .entry
                    .state_flags()
                    .contains(gtk::StateFlags::FOCUS_WITHIN)
            {
                s.dismiss();
            }
        });
    });
    entry.add_controller(focus);
    let keep = Rc::clone(&suggest);
    entry.connect_destroy(move |_| {
        keep.pending.cancel();
        keep.popover.unparent();
    });
}

impl Suggest {
    fn focused(&self) -> bool {
        self.entry
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN)
    }

    fn dismiss(&self) {
        self.pending.cancel();
        self.popover.popdown();
    }

    fn update(self: &Rc<Self>) {
        self.pending.cancel();
        if self.picking.get() || !self.focused() {
            return self.popover.popdown();
        }
        let text = self.entry.text();
        let contacts = Rc::clone(&self.contacts.borrow());
        let found = suggestions(&text, &contacts, &(self.labels)());
        if found.is_empty() {
            return self.popover.popdown();
        }
        if !found.iter().any(|s| s.address.is_some()) {
            let weak = Rc::downgrade(self);
            self.pending.start(&self.lookup, &text, move |found| {
                if let Some(s) = weak.upgrade()
                    && s.focused()
                    && !s.chosen.get()
                    && !found.is_empty()
                {
                    s.show(suggestions(&s.entry.text(), &found, &(s.labels)()));
                }
            });
        }
        self.show(found);
    }

    fn show(&self, found: Vec<Suggestion>) {
        self.list.remove_all();
        for suggestion in &found {
            self.list.append(&row(suggestion));
        }
        self.list.unselect_all();
        self.chosen.set(false);
        *self.shown.borrow_mut() = found;
        self.list
            .set_size_request(self.entry.width().clamp(260, 480), -1);
        let rect = gdk::Rectangle::new(0, 0, 1, self.entry.height());
        let _ = safe_popup_at(&self.popover, &rect);
    }

    fn step(&self, delta: i32) {
        let count = self.shown.borrow().len() as i32;
        let current = self.list.selected_row().map_or(-1, |r| r.index());
        let next = (current + delta).clamp(0, count - 1);
        self.list.select_row(self.list.row_at_index(next).as_ref());
        self.chosen.set(true);
    }

    /// Runs suggestion `index` as the search.
    fn pick(&self, index: usize) {
        let Some(suggestion) = self.shown.borrow().get(index).cloned() else {
            return;
        };
        self.dismiss();
        self.picking.set(true);
        self.entry.set_text(&suggestion.query);
        self.entry.set_position(-1);
        self.picking.set(false);
        self.entry.emit_by_name::<()>("activate", &[]);
    }
}

fn row(suggestion: &Suggestion) -> gtk::ListBoxRow {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .build();
    let title = gtk::Label::builder()
        .label(&suggestion.label)
        .xalign(0.0)
        .ellipsize(pango::EllipsizeMode::End)
        .build();
    content.append(&title);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .focusable(false)
        .build();
    if let Some(email) = &suggestion.address {
        address_menu(&row, email);
        title.add_css_class("heading");
        if email != &suggestion.label {
            content.append(
                &gtk::Label::builder()
                    .label(email)
                    .xalign(0.0)
                    .ellipsize(pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build(),
            );
            super::name(
                &row,
                &fill(
                    &gettext("{name}, {address}"),
                    &[("name", &suggestion.label), ("address", email)],
                ),
            );
            return row;
        }
    }
    super::name(&row, &suggestion.label);
    row
}
