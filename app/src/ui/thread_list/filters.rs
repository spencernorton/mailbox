//! Quick conditions for the current list, kept while moving between mailboxes.

use std::rc::Rc;

use gtk::prelude::*;
use mailrs_domain::ListFilter;
use mailrs_domain::translate::gettext;

pub struct Filters {
    pub button: gtk::MenuButton,
    /// Compact bar of dismissible chips shown directly under the list header
    /// while one or more quick filters are active.
    pub bar: gtk::Box,
    unread: gtk::CheckButton,
    flagged: gtk::CheckButton,
    attachments: gtk::CheckButton,
    clear: gtk::Button,
    chips: [gtk::Button; 3],
}

fn filter_chip(label: &str, remove_name: &str, target: &gtk::CheckButton) -> gtk::Button {
    let inner = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    inner.append(&gtk::Label::new(Some(label)));
    inner.append(&gtk::Image::from_icon_name("window-close-symbolic"));
    let chip = gtk::Button::builder()
        .child(&inner)
        .tooltip_text(remove_name)
        .css_classes(["filter-chip"])
        .visible(false)
        .build();
    super::super::name(&chip, remove_name);
    let weak = target.downgrade();
    chip.connect_clicked(move |_| {
        if let Some(check) = weak.upgrade() {
            check.set_active(false);
        }
    });
    chip
}

impl Filters {
    pub fn new() -> Self {
        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let unread = gtk::CheckButton::with_label(&gettext("Unread Only"));
        let flagged = gtk::CheckButton::with_label(&gettext("Flagged Only"));
        let attachments = gtk::CheckButton::with_label(&gettext("With Attachments"));
        for check in [&unread, &flagged, &attachments] {
            super::super::name(check, &check.label().unwrap_or_default());
            content.append(check);
        }
        let hint = gtk::Label::builder()
            .label(gettext("Match all selected filters"))
            .css_classes(["dim-label", "caption"])
            .build();
        content.append(&hint);
        let clear = gtk::Button::builder()
            .label(gettext("Clear Filters"))
            .sensitive(false)
            .build();
        content.append(&clear);
        let checks = [unread.clone(), flagged.clone(), attachments.clone()];
        clear.connect_clicked(move |_| {
            for check in &checks {
                check.set_active(false);
            }
        });
        let popover = gtk::Popover::builder().child(&content).build();
        let button = gtk::MenuButton::builder()
            .icon_name("penguin-mail-filter-symbolic")
            .tooltip_text(gettext("Filter Messages"))
            .popover(&popover)
            .build();
        super::super::name(&button, &gettext("Filter Messages"));

        let bar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .css_classes(["filter-bar"])
            .visible(false)
            .build();
        let chips = [
            filter_chip(
                &gettext("Unread"),
                &gettext("Remove Unread filter"),
                &unread,
            ),
            filter_chip(
                &gettext("Flagged"),
                &gettext("Remove Flagged filter"),
                &flagged,
            ),
            filter_chip(
                &gettext("Attachments"),
                &gettext("Remove Attachments filter"),
                &attachments,
            ),
        ];
        for chip in &chips {
            bar.append(chip);
        }
        Self {
            button,
            bar,
            unread,
            flagged,
            attachments,
            clear,
            chips,
        }
    }

    pub fn clear(&self) {
        for check in [&self.unread, &self.flagged, &self.attachments] {
            check.set_active(false);
        }
    }

    pub fn get(&self) -> ListFilter {
        ListFilter {
            unread: self.unread.is_active(),
            flagged: self.flagged.is_active(),
            attachments: self.attachments.is_active(),
        }
    }

    pub fn connect_changed(&self, changed: impl Fn() + 'static) {
        let changed = Rc::new(changed);
        for check in [&self.unread, &self.flagged, &self.attachments] {
            let changed = Rc::clone(&changed);
            let button = self.button.downgrade();
            let bar = self.bar.downgrade();
            let clear = self.clear.downgrade();
            let checks = [
                self.unread.downgrade(),
                self.flagged.downgrade(),
                self.attachments.downgrade(),
            ];
            let chips = [
                self.chips[0].downgrade(),
                self.chips[1].downgrade(),
                self.chips[2].downgrade(),
            ];
            check.connect_toggled(move |_| {
                let Some(button) = button.upgrade() else {
                    return;
                };
                let mut active = false;
                for (check, chip) in checks.iter().zip(chips.iter()) {
                    let on = check.upgrade().is_some_and(|c| c.is_active());
                    active |= on;
                    if let Some(chip) = chip.upgrade() {
                        chip.set_visible(on);
                    }
                }
                if let Some(bar) = bar.upgrade() {
                    bar.set_visible(active);
                }
                if let Some(clear) = clear.upgrade() {
                    clear.set_sensitive(active);
                }
                if active {
                    button.add_css_class("accent");
                } else {
                    button.remove_css_class("accent");
                }
                let label = if active {
                    gettext("Filter Messages (Active)")
                } else {
                    gettext("Filter Messages")
                };
                button.set_tooltip_text(Some(&label));
                super::super::name(&button, &label);
                changed();
            });
        }
    }
}

#[cfg(test)]
pub(super) fn check() {
    use std::cell::Cell;
    let filters = Filters::new();
    let changes = Rc::new(Cell::new(0));
    let calls = Rc::clone(&changes);
    filters.connect_changed(move || calls.set(calls.get() + 1));
    assert!(!filters.get().active());
    assert!(!filters.clear.is_sensitive());
    assert!(!filters.bar.is_visible());
    filters.unread.set_active(true);
    filters.flagged.set_active(true);
    assert!(filters.get().unread && filters.get().flagged);
    assert!(!filters.get().attachments);
    assert!(filters.button.has_css_class("accent"));
    assert!(filters.clear.is_sensitive());
    assert!(filters.bar.is_visible());
    assert!(filters.chips[0].is_visible() && filters.chips[1].is_visible());
    assert!(!filters.chips[2].is_visible());
    // Clicking an active filter chip clears that filter directly.
    filters.chips[0].emit_clicked();
    assert!(!filters.get().unread && filters.get().flagged);
    assert!(!filters.chips[0].is_visible() && filters.bar.is_visible());
    filters.clear();
    assert!(!filters.get().active());
    assert!(!filters.button.has_css_class("accent"));
    assert!(!filters.clear.is_sensitive());
    assert!(!filters.bar.is_visible());
    assert_eq!(changes.get(), 4);
}
