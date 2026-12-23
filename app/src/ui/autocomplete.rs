//! Recipient suggestions under the composer's address fields and the event
//! editor's Guests field. Typing shows matching correspondents; arrows
//! move, Enter or Tab picks, Esc closes. Each row says which accounts'
//! contacts hold the person, or that only mail found them.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use futures::future::LocalBoxFuture;
use gtk::{gdk, gio, glib, pango};
use mailrs_domain::AccountId;
use mailrs_domain::translate::{fill, gettext};
use mailrs_store::contacts::Suggestion;

use crate::ui::safe_popover::safe_popup_at;
use mailrs_client::compose::{format_recipients, parse_recipients};
use mailrs_client::contacts::{cue, current_token, suggest};
use mailrs_client::format::{account_color_index, account_label};

/// Shared, replaceable list of people to suggest.
pub type Contacts = Rc<RefCell<Rc<Vec<Suggestion>>>>;

/// The account a message goes out from, which the field's owner keeps
/// current. Its contacts come first in the list.
pub type Sending = Rc<Cell<Option<AccountId>>>;

pub type Lookup = Rc<dyn Fn(String) -> LocalBoxFuture<'static, Vec<Suggestion>>>;

/// Cancels the pending display and debounce when the field changes. A
/// request already at a mail server can finish without changing the field.
#[derive(Default)]
pub(super) struct PendingLookup(RefCell<Option<glib::JoinHandle<()>>>);

impl PendingLookup {
    pub(super) fn cancel(&self) {
        if let Some(previous) = self.0.take() {
            previous.abort();
        }
    }

    pub(super) fn start(
        &self,
        lookup: &Lookup,
        text: &str,
        show: impl FnOnce(Vec<Suggestion>) + 'static,
    ) {
        if text.chars().count() < 3 || !mailrs_domain::query::is_free_text(text) {
            return;
        }
        let (lookup, text) = (Rc::clone(lookup), text.to_owned());
        self.0.replace(Some(glib::spawn_future_local(async move {
            glib::timeout_future(Duration::from_millis(500)).await;
            show(lookup(text).await);
        })));
    }
}

/// Runs with the field's text once a suggestion is picked, in place of
/// the field showing it.
type OnPick = dyn Fn(&str);

const SHOWN: usize = 6;

struct Completion {
    entry: gtk::Entry,
    popover: gtk::Popover,
    list: gtk::ListBox,
    contacts: Contacts,
    sending: Sending,
    shown: RefCell<Vec<Suggestion>>,
    on_pick: Option<Box<OnPick>>,
    lookup: Option<Lookup>,
    pending: PendingLookup,
}

/// A field's suggestions, for a key that would rather pick than move
/// on (the chips fields' Tab) to ask for the highlighted one directly.
pub struct Attached(Rc<Completion>);

impl Attached {
    /// Picks the highlighted suggestion. True when one was there to pick:
    /// a whole address that was typed highlights none but its own.
    pub fn accept_top(&self) -> bool {
        if !self.0.popover.is_visible() {
            return false;
        }
        let Some(row) = self.0.list.selected_row() else {
            return false;
        };
        self.0.accept(row.index() as usize);
        true
    }

    pub(super) fn menu_has_focus(&self) -> bool {
        menu_has_focus(&self.0.list)
    }
}

/// Adds suggestions to `entry`, for a message that goes out from the
/// account `sending` holds. A pick writes the address into the field,
/// followed by a comma, for the field to read.
pub fn attach(
    entry: &gtk::Entry,
    contacts: Contacts,
    sending: Sending,
    lookup: Option<Lookup>,
) -> Attached {
    attach_with(entry, contacts, sending, None, lookup)
}

/// Adds suggestions to `entry`, and hands the field's text with the
/// picked address in it to `on_pick` instead of writing it, for a field
/// that turns an address into something else at once, such as the event
/// editor's guest list.
pub fn attach_picking(entry: &gtk::Entry, contacts: Contacts, on_pick: impl Fn(&str) + 'static) {
    attach_with(
        entry,
        contacts,
        Sending::default(),
        Some(Box::new(on_pick)),
        None,
    );
}

fn attach_with(
    entry: &gtk::Entry,
    contacts: Contacts,
    sending: Sending,
    on_pick: Option<Box<OnPick>>,
    lookup: Option<Lookup>,
) -> Attached {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .focusable(false)
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .child(&list)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(320)
        .build();
    let popover = gtk::Popover::builder()
        .child(&scroller)
        .autohide(false)
        .has_arrow(false)
        .focusable(false)
        .position(gtk::PositionType::Bottom)
        .halign(gtk::Align::Start)
        .css_classes(["recipient-suggestions"])
        .build();
    popover.set_parent(entry);
    let completion = Rc::new(Completion {
        entry: entry.clone(),
        popover,
        list,
        contacts,
        sending,
        shown: RefCell::new(Vec::new()),
        on_pick,
        lookup,
        pending: PendingLookup::default(),
    });

    let weak = Rc::downgrade(&completion);
    entry.connect_changed(move |_| {
        if let Some(c) = weak.upgrade() {
            c.update();
        }
    });
    let weak = Rc::downgrade(&completion);
    completion.list.connect_row_activated(move |_, row| {
        if let Some(c) = weak.upgrade() {
            c.accept(row.index() as usize);
        }
    });

    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let composing = crate::ui::track_preedit(entry);
    let weak = Rc::downgrade(&completion);
    keys.connect_key_pressed(move |_, key, _, modifiers| {
        let Some(c) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        // Enter and the arrows belong to an input method composing a word.
        if composing.get() {
            return glib::Propagation::Proceed;
        }
        if !c.popover.is_visible() {
            if matches!(
                key,
                gdk::Key::Escape | gdk::Key::Return | gdk::Key::KP_Enter
            ) {
                c.pending.cancel();
            }
            return glib::Propagation::Proceed;
        }
        if menu_has_focus(&c.list) {
            return glib::Propagation::Proceed;
        }
        if address_key(&c.list, key, modifiers) {
            return glib::Propagation::Stop;
        }
        match key {
            gdk::Key::Down => c.step(1),
            gdk::Key::Up => c.step(-1),
            gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::Tab => {
                // No row selected: the entry takes the key as it always did.
                let Some(row) = c.list.selected_row() else {
                    return glib::Propagation::Proceed;
                };
                c.accept(row.index() as usize);
            }
            gdk::Key::Escape => c.dismiss(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    });
    entry.add_controller(keys);

    let focus = gtk::EventControllerFocus::new();
    let weak = Rc::downgrade(&completion);
    focus.connect_leave(move |_| {
        if let Some(c) = weak.upgrade() {
            // A click on a suggestion moves focus first; let it land.
            let later = Rc::downgrade(&c);
            glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
                if let Some(c) = later.upgrade()
                    && !focused(&c.entry)
                {
                    c.dismiss();
                }
            });
        }
    });
    entry.add_controller(focus);

    // The popover belongs to the entry; it must go before the entry does.
    let keep = Rc::clone(&completion);
    entry.connect_destroy(move |_| {
        keep.pending.cancel();
        keep.popover.unparent();
    });
    Attached(completion)
}

impl Completion {
    fn dismiss(&self) {
        self.pending.cancel();
        self.popover.popdown();
    }

    fn update(self: &Rc<Self>) {
        self.pending.cancel();
        let text = self.entry.text();
        if !focused(&self.entry) {
            self.popover.popdown();
            return;
        }
        let (start, token) = current_token(&text);
        let entered: Vec<String> = parse_recipients(&text[..start])
            .into_iter()
            .map(|a| a.email)
            .collect();
        let contacts = Rc::clone(&self.contacts.borrow());
        let from = self.sending.get();
        let found: Vec<Suggestion> = suggest(&contacts, token, &entered, SHOWN, from)
            .into_iter()
            .cloned()
            .collect();
        if found.is_empty() {
            self.popover.popdown();
            if let Some(lookup) = &self.lookup {
                let weak = Rc::downgrade(self);
                self.pending.start(lookup, token, move |found| {
                    if let Some(c) = weak.upgrade()
                        && focused(&c.entry)
                        && !found.is_empty()
                    {
                        let found = found
                            .into_iter()
                            .filter(|c| {
                                !entered
                                    .iter()
                                    .any(|email| email.eq_ignore_ascii_case(&c.email))
                            })
                            .take(SHOWN)
                            .collect::<Vec<_>>();
                        if !found.is_empty() {
                            c.show(found);
                        }
                    }
                });
            }
            return;
        }
        self.show(found);
    }

    fn show(&self, found: Vec<Suggestion>) {
        let text = self.entry.text();
        let (_, token) = current_token(&text);
        self.list.remove_all();
        for contact in &found {
            self.list.append(&row(contact, self.sending.get()));
        }
        // A whole address the person typed is theirs to keep: it selects its
        // own row if it is listed, and none if it is not, so Enter takes
        // what was typed rather than a longer address that starts with it.
        let first = match mailrs_client::compose::is_address(token) {
            true => found
                .iter()
                .position(|s| s.email.eq_ignore_ascii_case(token.trim())),
            false => Some(0),
        };
        self.list.select_row(
            first
                .and_then(|at| self.list.row_at_index(at as i32))
                .as_ref(),
        );
        *self.shown.borrow_mut() = found;
        self.list
            .set_size_request(self.entry.width().clamp(360, 460), -1);
        let rect = gdk::Rectangle::new(0, 0, 1, self.entry.height());
        let _ = safe_popup_at(&self.popover, &rect);
    }

    fn step(&self, delta: i32) {
        let count = self.shown.borrow().len() as i32;
        let current = self.list.selected_row().map_or(-1, |r| r.index());
        let next = (current + delta).clamp(0, count - 1);
        self.list.select_row(self.list.row_at_index(next).as_ref());
    }

    /// Replaces what is being typed with suggestion `index`, or hands the
    /// result to `on_pick`.
    fn accept(&self, index: usize) {
        let Some(contact) = self.shown.borrow().get(index).cloned() else {
            return;
        };
        let joined = picked_text(&self.entry.text(), &format_recipients(&[contact.address()]));
        self.dismiss();
        match &self.on_pick {
            Some(on_pick) => on_pick(&joined),
            None => {
                self.entry.set_text(&joined);
                self.entry.set_position(-1);
            }
        }
        self.entry.grab_focus_without_selecting();
    }
}

/// The row opens its menu on a secondary click. Its copy action also
/// serves the keyboard shortcut, which can run without opening the menu.
pub(super) fn address_menu(row: &gtk::ListBoxRow, email: &str) {
    let menu: Rc<OnceCell<gtk::PopoverMenu>> = Rc::default();
    let open = {
        let (row, menu) = (row.downgrade(), Rc::clone(&menu));
        move |at: Option<(i32, i32)>| {
            let Some(row) = row.upgrade() else { return };
            let menu = menu.get_or_init(|| {
                let model = gio::Menu::new();
                model.append(Some(&gettext("Copy Address")), Some("address.copy"));
                let popover = gtk::PopoverMenu::from_model(Some(&model));
                popover.set_has_arrow(false);
                popover.set_halign(gtk::Align::Start);
                popover.set_parent(&row);
                super::name_menu_items(&popover);
                popover
            });
            let (x, y) = at.unwrap_or((row.width() / 2, row.height() / 2));
            let _ = safe_popup_at(menu, &gdk::Rectangle::new(x, y, 1, 1));
        }
    };

    let actions = gio::SimpleActionGroup::new();
    let copy = gio::SimpleAction::new("copy", None);
    let weak = row.downgrade();
    let email = email.to_owned();
    copy.connect_activate(move |_, _| {
        if let Some(row) = weak.upgrade() {
            row.clipboard().set_text(&email);
            row.announce(
                &gettext("Address copied"),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
    });
    let show = gio::SimpleAction::new("menu", None);
    let from_keyboard = open.clone();
    show.connect_activate(move |_, _| from_keyboard(None));
    actions.add_action(&copy);
    actions.add_action(&show);
    row.insert_action_group("address", Some(&actions));

    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    click.connect_pressed(move |click, _, x, y| {
        click.set_state(gtk::EventSequenceState::Claimed);
        open(Some((x as i32, y as i32)));
    });
    row.add_controller(click);
    row.connect_destroy(move |_| {
        if let Some(menu) = menu.get() {
            menu.unparent();
        }
    });
}

/// The entry handles suggestion keys until the native menu holds focus.
pub(super) fn menu_has_focus(list: &gtk::ListBox) -> bool {
    list.root()
        .and_then(|root| root.focus())
        .is_some_and(|focused| {
            focused.is::<gtk::PopoverMenu>()
                || focused.ancestor(gtk::PopoverMenu::static_type()).is_some()
        })
}

pub(super) fn address_key(
    list: &gtk::ListBox,
    key: gdk::Key,
    modifiers: gdk::ModifierType,
) -> bool {
    let modifiers = modifiers & gtk::accelerator_get_default_mod_mask();
    let shift = gdk::ModifierType::SHIFT_MASK;
    let action = match key.to_lower() {
        gdk::Key::Menu if modifiers.is_empty() => "address.menu",
        gdk::Key::F10 if modifiers == shift => "address.menu",
        gdk::Key::c if modifiers == (super::PRIMARY | shift) => "address.copy",
        _ => return false,
    };
    list.selected_row()
        .or_else(|| list.row_at_index(0))
        .is_some_and(|row| row.activate_action(action, None).is_ok())
}

/// The field's text once `chosen`, a formatted address, replaces the word
/// being typed in `text`, followed by a comma for the next one.
pub fn picked_text(text: &str, chosen: &str) -> String {
    let (start, _) = current_token(text);
    let head = text[..start].trim_end();
    if head.is_empty() {
        format!("{chosen}, ")
    } else {
        format!("{head} {chosen}, ")
    }
}

/// Whether typing goes to `entry`. Its inner text widget holds the focus.
fn focused(entry: &gtk::Entry) -> bool {
    entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN)
}

/// One suggestion: the name, then the address with the account cue at the
/// end of the same line. A person without a name shows the address on top
/// and the cue alone below it.
fn row(contact: &Suggestion, from: Option<AccountId>) -> gtk::ListBoxRow {
    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(2)
        .margin_top(4)
        .margin_bottom(4)
        .build();
    let named = contact.name.as_deref().filter(|n| !n.trim().is_empty());
    content.append(
        &gtk::Label::builder()
            .label(named.unwrap_or(&contact.email))
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build(),
    );
    let detail = gtk::Box::builder().spacing(12).build();
    if named.is_some() {
        detail.append(
            &gtk::Label::builder()
                .label(&contact.email)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(pango::EllipsizeMode::End)
                .css_classes(["dim-label", "caption"])
                .build(),
        );
    }
    let shown = cue(&contact.accounts, from, account_label);
    let source = gtk::Box::builder()
        .spacing(4)
        .hexpand(named.is_none())
        .halign(gtk::Align::End)
        .css_classes(["suggestion-source"])
        .build();
    if let Some(all) = &shown.tooltip {
        source.set_tooltip_text(Some(all));
    }
    let dots = gtk::Box::builder()
        .spacing(2)
        .valign(gtk::Align::Center)
        .build();
    for account in &shown.dots {
        dots.append(
            &gtk::Box::builder()
                .valign(gtk::Align::Center)
                .css_classes([
                    "account-dot".to_string(),
                    format!("account-{}", account_color_index(*account)),
                ])
                .build(),
        );
    }
    if !shown.dots.is_empty() {
        source.append(&dots);
    }
    source.append(
        &gtk::Label::builder()
            .label(&shown.text)
            .ellipsize(pango::EllipsizeMode::Middle)
            .max_width_chars(24)
            // Held at its full width up to that cap, so the address
            // beside it gives way first.
            .width_chars(shown.text.chars().count().min(24) as i32)
            .css_classes(["dim-label", "caption"])
            .build(),
    );
    detail.append(&source);
    content.append(&detail);
    let row = gtk::ListBoxRow::builder()
        .child(&content)
        .focusable(false)
        .build();
    address_menu(&row, &contact.email);
    let person = match named {
        Some(name) => fill(
            &gettext("{name}, {address}"),
            &[("name", name), ("address", &contact.email)],
        ),
        None => contact.email.clone(),
    };
    super::name(
        &row,
        &fill(
            &gettext("{person}, {source}"),
            &[("person", &person), ("source", &shown.spoken)],
        ),
    );
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pick_replaces_the_word_being_typed() {
        assert_eq!(
            picked_text("Lo", "Love <love@example.com>"),
            "Love <love@example.com>, "
        );
    }

    #[test]
    fn a_pick_keeps_the_addresses_before_it() {
        assert_eq!(
            picked_text("ann@example.com, Lo", "Love <love@example.com>"),
            "ann@example.com, Love <love@example.com>, "
        );
    }
}

#[cfg(test)]
pub(crate) mod checks {
    use super::*;
    use crate::ui::composer::fixes;

    pub fn run() {
        fixes::each(&[(
            "Enter keeps a whole address that was typed",
            enter_keeps_a_whole_address_that_was_typed,
        )]);
    }

    fn enter_keeps_a_whole_address_that_was_typed() {
        let entry = gtk::Entry::new();
        let window = gtk::Window::builder().child(&entry).build();
        window.present();
        let known = Suggestion {
            name: Some("Joe".into()),
            email: "joe@firm.com.au".into(),
            organization: None,
            photo_file: None,
            accounts: vec![1],
            score: 1,
            last_seen: 0,
        };
        attach(
            &entry,
            Rc::new(RefCell::new(Rc::new(vec![known]))),
            Sending::default(),
            None,
        );
        entry.grab_focus();
        fixes::spin(std::time::Duration::from_millis(100));
        entry.set_text("joe@firm.com");
        fixes::spin(std::time::Duration::from_millis(100));
        let lists: Vec<gtk::ListBox> = fixes::descendants(entry.upcast_ref())
            .into_iter()
            .filter_map(|widget| widget.downcast::<gtk::ListBox>().ok())
            .collect();
        let list = lists.first().expect("the list of suggestions");
        assert!(
            list.row_at_index(0).is_some(),
            "the longer address is listed"
        );
        assert!(
            list.selected_row().is_none(),
            "Enter would take the longer address"
        );
        window.destroy();
    }
}
