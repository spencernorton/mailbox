//! Moving mail by drag and drop, and creating, renaming, and deleting labels.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use gtk::glib;
use mailrs_domain::{AccountId, Label, LabelKind};
use mailrs_sync::{History, MailAction, NewLabels};

use super::press::{Press, Scope};
use super::reach::Reach;
use super::{MainWindow, Target};
use crate::ui::Mailbox;
use crate::ui::confirm::{Tone, confirm};
use crate::ui::conversation::ConversationView;
use crate::ui::sidebar::LabelDrop;
use crate::ui::sidebar::tree::{self, Placement, Refusal, label_rows};
use mailrs_client::offered::Filing;
use mailrs_client::plugins::{PluginHostAction, missing_folder, move_by_name};
use mailrs_domain::translate::{fill, gettext};

/// What to do with a label once it exists, given it.
pub(super) type AfterCreate = Box<dyn Fn(&Rc<MainWindow>, Label)>;

impl MainWindow {
    /// Moves the dragged rows into `mailbox`. True when the drop was taken.
    pub(super) fn drop_on(self: &Rc<Self>, mailbox: Mailbox) -> bool {
        let rows = self.list.dragged();
        if rows.is_empty() {
            return false;
        }
        let targets: Vec<Target> = rows.iter().map(|row| Target::from_row(row)).collect();
        if let Mailbox::Plugin(plugin_mailbox) = mailbox {
            return self.drop_on_plugin(plugin_mailbox, targets);
        }
        if let Mailbox::Smart(smart) = &mailbox
            && let Some(name) = smart.lists_folder()
        {
            return self.drop_into_named(name, &targets);
        }
        let open = self.conversation.read(|o| o.among(&targets)) == Some(true);
        let reach = Reach {
            targets,
            marks: Default::default(),
            muted: false,
            mailbox: self.shown(),
        };
        let view = Rc::clone(&self.conversation);
        self.press_on(&view, reach, Scope::Carried { open }, Press::Drop(mailbox))
    }

    /// Drops each account's mail on that account's own folder called
    /// `name`, as a smart folder lists it, so it moves the way a drop on
    /// that folder moves it, out of the Trash or Spam included, and names
    /// each account that has none. Hidden folders are left out, since the
    /// smart folder never lists them.
    fn drop_into_named(self: &Rc<Self>, name: &str, targets: &[Target]) -> bool {
        let accounts = self.accounts_with_labels(false);
        let (moves, unmoved) = move_by_name(targets, &accounts, name);
        let view = Rc::clone(&self.conversation);
        let taken = self.in_flight.one_press(|| {
            let mut taken = false;
            for (targets, folder) in named_drops(moves, name) {
                taken |= self.drop_in_folder(&view, self.shown(), targets, Press::Drop(folder));
            }
            taken
        });
        for (account_id, _) in &unmoved {
            if let Some((account, _)) = accounts.iter().find(|(a, _)| a.id == *account_id)
                && let PluginHostAction::Toast(said) = missing_folder(account, name)
            {
                self.toast(&said);
            }
        }
        taken
    }

    /// Carries out `drop`, a [`Press::Drop`] or [`Press::File`] of
    /// `targets`, listed in `mailbox` and reached from `view`, on their own
    /// account's folder, as one account's share of a move by name. True
    /// when it was taken.
    pub(super) fn drop_in_folder(
        self: &Rc<Self>,
        view: &Rc<ConversationView>,
        mailbox: Mailbox,
        targets: Vec<Target>,
        drop: Press,
    ) -> bool {
        // A script answers late, so the open conversation counts only while its view still shows `mailbox`.
        let open = same_list(&self.mailbox_of(view), &mailbox)
            && view.read(|o| o.among(&targets)) == Some(true);
        let reach = Reach {
            targets,
            marks: Default::default(),
            muted: false,
            mailbox,
        };
        self.press_on(view, reach, Scope::Carried { open }, drop)
    }

    /// Asks for a name and creates a label in `account_id`, or a folder on
    /// an account that files in folders. With `then`, runs it on the new
    /// label, as the label menu does to apply it.
    pub(super) fn new_label(self: &Rc<Self>, account_id: AccountId, then: Option<AfterCreate>) {
        self.new_label_from(account_id, then, "");
    }

    /// Asks for a new label's name with "Parent/" typed already, so the
    /// new one nests under `parent_id`.
    pub(super) fn new_label_inside(self: &Rc<Self>, account_id: AccountId, parent_id: String) {
        if let Some(parent) = self.label_name(account_id, &parent_id) {
            self.new_label_from(account_id, None, &format!("{parent}/"));
        }
    }

    /// The New Label dialog with `start` in its entry and the cursor
    /// after it.
    fn new_label_from(
        self: &Rc<Self>,
        account_id: AccountId,
        then: Option<AfterCreate>,
        start: &str,
    ) {
        let filing = Filing::of([self.offers(account_id)]);
        let entry = gtk::Entry::builder()
            .text(start)
            .placeholder_text(gettext("Name, or Parent/Name to nest it"))
            .activates_default(true)
            .build();
        focus_at_end(&entry);
        let dialog = adw::AlertDialog::builder()
            .heading(filing.new_heading())
            .extra_child(&entry)
            .build();
        dialog.add_responses(&[
            ("cancel", &gettext("Cancel")),
            ("create", &gettext("Create")),
        ]);
        dialog.set_response_appearance("create", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("create"));
        dialog.set_close_response("cancel");
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            if dialog.choose_future(Some(&this.window)).await != "create" {
                return;
            }
            let name = entry.text().trim().to_string();
            if name.is_empty() {
                return;
            }
            let Some(sync) = this.core.account(account_id) else {
                return this.toast(&gettext("That account is not connected"));
            };
            let wanted = name.clone();
            match this
                .core
                .call_for(account_id, async move { sync.create_label(&wanted).await })
                .await
            {
                Ok(label) => match then {
                    Some(then) => then(&this, label),
                    None => this.toast(&fill(&gettext("Created “{name}”"), &[("name", &name)])),
                },
                Err(err) => this.failed(&filing.create_failed(), &err),
            }
        });
    }

    pub(super) fn rename_label(self: &Rc<Self>, account_id: AccountId, label_id: String) {
        let Some(current) = self.label_name(account_id, &label_id) else {
            return;
        };
        let filing = Filing::of([self.offers(account_id)]);
        let entry = gtk::Entry::builder()
            .text(&current)
            .activates_default(true)
            .build();
        focus_when_shown(&entry);
        let dialog = adw::AlertDialog::builder()
            .heading(filing.rename_heading())
            .body(filing.rename_body())
            .extra_child(&entry)
            .build();
        dialog.add_responses(&[
            ("cancel", &gettext("Cancel")),
            ("rename", &gettext("Rename")),
        ]);
        dialog.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("rename"));
        dialog.set_close_response("cancel");
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            if dialog.choose_future(Some(&this.window)).await != "rename" {
                return;
            }
            let name = entry.text().trim().to_string();
            if name.is_empty() || name == current {
                return;
            }
            let Some(sync) = this.core.account(account_id) else {
                return this.toast(&gettext("That account is not connected"));
            };
            let wanted = name.clone();
            if let Err(err) = this
                .core
                .call_for(account_id, async move {
                    sync.rename_label(&label_id, &wanted).await
                })
                .await
            {
                this.failed(&filing.rename_failed(), &err);
            }
        });
    }

    /// Carries out a label dropped on another row of its account: moves
    /// it among its siblings, or renames it into or out of a parent, or
    /// says why it stays.
    pub(super) fn drop_label(self: &Rc<Self>, drop: LabelDrop) {
        let labels = self.labels_of(drop.account_id);
        let order = self.label_order(drop.account_id);
        let rows = label_rows(&labels, &order);
        let filing = Filing::of([self.offers(drop.account_id)]);
        match tree::place(&rows, &drop.dragged, &drop.target, drop.zone) {
            Ok(Some(placement)) => self.place_label(drop.account_id, drop.dragged, placement),
            Ok(None) => {}
            Err(Refusal::OwnSubtree) => self.toast(&filing.inside_itself()),
            Err(Refusal::Taken(name)) => self.toast(&filing.name_taken(&name)),
        }
    }

    /// Moves a label one place up (`-1`) or down (`1`) among its
    /// siblings, from its menu.
    pub(super) fn move_label(self: &Rc<Self>, account_id: AccountId, label_id: String, by: i32) {
        let labels = self.labels_of(account_id);
        let order = self.label_order(account_id);
        let rows = label_rows(&labels, &order);
        if let Some(placement) = tree::step(&rows, &label_id, by) {
            self.place_label(account_id, label_id, placement);
        }
    }

    fn place_label(self: &Rc<Self>, account_id: AccountId, label_id: String, placement: Placement) {
        let Some(sync) = self.core.account(account_id) else {
            return self.toast(&gettext("That account is not connected"));
        };
        let filing = Filing::of([self.offers(account_id)]);
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let Placement { name, order } = placement;
            if let Err(err) = this
                .core
                .call_for(account_id, async move {
                    sync.place_label(&label_id, &name, &order).await
                })
                .await
            {
                this.failed(&filing.rename_failed(), &err);
            }
        });
    }

    pub(super) fn delete_label(self: &Rc<Self>, account_id: AccountId, label_id: String) {
        let Some(name) = self.label_name(account_id, &label_id) else {
            return;
        };
        let filing = Filing::of([self.offers(account_id)]);
        let provider = self
            .account(account_id)
            .map(|account| mailrs_discover::resolved_provider_name(account.provider_name()))
            .unwrap_or_default();
        let question = confirm(
            &fill(&gettext("Delete “{name}”?"), &[("name", &name)]),
            &filing.delete_body(&provider),
            &gettext("Delete"),
            Tone::Destructive,
        );
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            if !question.ask(&this.window).await {
                return;
            }
            let Some(sync) = this.core.account(account_id) else {
                return this.toast(&gettext("That account is not connected"));
            };
            let deleted = label_id.clone();
            match this
                .core
                .call_for(account_id, async move { sync.delete_label(&deleted).await })
                .await
            {
                Ok(()) => {
                    this.listing
                        .change(|screen| screen.label_deleted(account_id, &label_id));
                    this.toast(&fill(&gettext("Deleted “{name}”"), &[("name", &name)]));
                }
                Err(err) => this.failed(&filing.delete_failed(), &err),
            }
        });
    }

    /// Gives a label colour `index` of Gmail's palette.
    pub(super) fn color_label(
        self: &Rc<Self>,
        account_id: AccountId,
        label_id: String,
        index: usize,
    ) {
        let Some((background, text)) = mailrs_client::format::LABEL_COLORS.get(index) else {
            return;
        };
        let Some(sync) = self.core.account(account_id) else {
            return self.toast(&gettext("That account is not connected"));
        };
        let color = mailrs_gmail::LabelColor {
            background_color: background.to_string(),
            text_color: text.to_string(),
        };
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            if let Err(err) = this
                .core
                .call_for(account_id, async move {
                    sync.set_label_color(&label_id, color).await
                })
                .await
            {
                this.failed(&gettext("Could not change the color: {reason}"), &err);
            }
        });
    }

    /// The label menu for mail from several accounts: every user label
    /// name any of them holds, once each. `None` when none holds a label.
    pub(super) fn labels_by_name(
        self: &Rc<Self>,
        accounts: &HashSet<AccountId>,
        popover: &gtk::Popover,
    ) -> Option<gtk::Widget> {
        let mut names: Vec<String> = Vec::new();
        for account_id in accounts {
            for label in self.labels_of(*account_id) {
                if label.kind == LabelKind::User
                    && !names.iter().any(|n| n.eq_ignore_ascii_case(&label.name))
                {
                    names.push(label.name);
                }
            }
        }
        if names.is_empty() {
            return None;
        }
        names.sort_by_key(|n| n.to_lowercase());
        let list = gtk::ListBox::builder()
            .css_classes(["navigation-sidebar"])
            .selection_mode(gtk::SelectionMode::None)
            .build();
        for name in &names {
            let shown = gtk::Label::builder()
                .label(name.replace('/', " › "))
                .xalign(0.0)
                .build();
            let row = gtk::ListBoxRow::builder()
                .child(&shown)
                .activatable(true)
                .build();
            crate::ui::name(&row, &super::label_row_name(name, false));
            list.append(&row);
        }
        let names = Rc::new(names);
        let (weak, pop) = (Rc::downgrade(self), popover.clone());
        let picked = Rc::clone(&names);
        list.connect_row_activated(move |_, row| {
            let (Some(win), Some(name)) = (weak.upgrade(), picked.get(row.index() as usize)) else {
                return;
            };
            pop.popdown();
            win.label_by_name(name.clone());
        });
        let query = Rc::new(RefCell::new(String::new()));
        let shown = Rc::clone(&query);
        list.set_filter_func(move |row| {
            names
                .get(row.index() as usize)
                .is_some_and(|name| name_matches(name, &shown.borrow()))
        });
        let scroller = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(360)
            .min_content_width(220)
            .build();
        let filing = Filing::Labels;
        let (search, none) = picker_search(
            &filing.find(),
            &filing.no_match(),
            popover,
            &list,
            &scroller,
            {
                let list = list.clone();
                move |text| {
                    *query.borrow_mut() = text.to_string();
                    list.invalidate_filter();
                }
            },
        );
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&search);
        content.append(&scroller);
        content.append(&none);
        Some(content.upcast())
    }

    /// Adds the label called `name` to the targets. An account without a
    /// label by that name gets one only if the person says so; otherwise
    /// only the mail in accounts that hold the name gets it.
    fn label_by_name(self: &Rc<Self>, name: String) {
        let reach = self.reach(&self.conversation);
        // On a folder account the label is a folder the mail moves into,
        // out of the list it was picked from.
        let from = self.moved_from(&reach.mailbox);
        let targets = reach.targets;
        if targets.is_empty() {
            return;
        }
        let add = vec![name];
        let plan = NewLabels::plan(&targets, &add, &[], |account_id| {
            self.labels_of(account_id)
                .into_iter()
                .map(|l| l.name)
                .collect()
        });
        let label = move |create: bool| MailAction::Label {
            add: add.clone(),
            remove: vec![],
            create,
        };
        if plan.is_empty() {
            return self.perform_from(targets, label(true), History::Record, None, from, None);
        }
        let kept = plan.kept(&targets);
        let emails: HashMap<AccountId, String> = self
            .accounts()
            .into_iter()
            .map(|a| (a.id, a.email))
            .collect();
        let who = plan.who(|id| emails.get(&id).cloned().unwrap_or_default());
        let mut question = confirm(&plan.heading(), &who, &gettext("Create"), Tone::Suggested);
        if !kept.is_empty() {
            question = question.declining(&gettext("Only Where It Exists"));
        }
        let this = Rc::clone(self);
        glib::spawn_future_local(async move {
            let create = question.ask(&this.window).await;
            let targets = if create { targets } else { kept };
            let action = label(create);
            this.perform_from(targets, action, History::Record, None, from, None);
        });
    }

    fn label_name(&self, account_id: AccountId, label_id: &str) -> Option<String> {
        self.labels_of(account_id)
            .into_iter()
            .find(|l| l.id == label_id && l.kind == LabelKind::User)
            .map(|l| l.name)
    }
}

/// Puts the cursor in `entry` once its dialog is on screen; dialogs
/// otherwise focus their default button.
/// Focuses `entry` once it shows, with the cursor after its text rather
/// than the text selected, so typing adds to it.
fn focus_at_end(entry: &gtk::Entry) {
    entry.connect_map(|entry| {
        let entry = entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus_without_selecting();
            entry.set_position(-1);
        });
    });
}

fn focus_when_shown(entry: &(impl IsA<gtk::Widget> + Clone + 'static)) {
    entry.connect_map(|entry| {
        let entry = entry.clone();
        glib::idle_add_local_once(move || {
            entry.grab_focus();
        });
    });
}

/// The moves [`move_by_name`] finds for mail dropped on a smart folder
/// listing `name`, each as its group of mail and the account's folder of
/// that name to drop it on. Every folder carries `name`, which an account
/// may spell in another case, so each drop's toast says the same and they
/// share one toast and its Undo.
fn named_drops(moves: Vec<PluginHostAction>, name: &str) -> Vec<(Vec<Target>, Mailbox)> {
    moves
        .into_iter()
        .filter_map(|action| match action {
            PluginHostAction::MoveToAccountFolder {
                account_id,
                folder_id,
                targets,
                ..
            } => Some((
                targets,
                Mailbox::Label {
                    account_id,
                    label_id: folder_id,
                    name: name.to_string(),
                },
            )),
            _ => None,
        })
        .collect()
}

/// Whether `a` and `b` are one list: a smart mailbox saved since holds
/// new conditions, and is still the one on screen.
fn same_list(a: &Mailbox, b: &Mailbox) -> bool {
    match (a, b) {
        (Mailbox::Smart(a), Mailbox::Smart(b)) => a.id == b.id,
        _ => a == b,
    }
}

/// The most folders a search in the move picker lists. An account can
/// hold hundreds, and each is a row built as the popover opens.
const MOST_FOUND: usize = 50;

/// The labels the move picker lists. Without a `query`, those the sidebar
/// shows; with one, any whose name holds it, hidden or not, so a folder
/// nobody subscribes to can still take mail.
pub(super) fn picked<'a>(
    labels: &'a [Label],
    hidden: &std::collections::BTreeSet<String>,
    query: &str,
) -> Vec<&'a Label> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return labels.iter().filter(|l| !hidden.contains(&l.id)).collect();
    }
    labels
        .iter()
        .filter(|l| l.name.to_lowercase().contains(&query))
        .take(MOST_FOUND)
        .collect()
}

/// The row to move to from `from` in a picker, `down` or up, skipping rows
/// that cannot take a pick (`usable` is false). With no row chosen yet the
/// first usable one comes first. `None` leaves the choice where it is.
fn step_row(usable: &[bool], from: Option<usize>, down: bool) -> Option<usize> {
    match (from, down) {
        (None, _) => usable.iter().position(|u| *u),
        (Some(i), true) => (i + 1..usable.len()).find(|&n| usable[n]),
        (Some(i), false) => usable[..i.min(usable.len())].iter().rposition(|u| *u),
    }
}

/// Whether a label called `name` answers a typed `query`: any part of the
/// name, in any case, so a nested label is found by its parent too.
pub(super) fn name_matches(name: &str, query: &str) -> bool {
    name.to_lowercase().contains(&query.trim().to_lowercase())
}

/// The type-to-narrow entry of a label or folder picker, and the line shown
/// when nothing matches. Typing runs `refilter`, which narrows `list`; the
/// highlight then goes to the first row that can take a pick. Up and Down
/// move it, Enter applies it as a click would, Escape closes `popover`.
pub(super) fn picker_search(
    placeholder: &str,
    none: &str,
    popover: &gtk::Popover,
    list: &gtk::ListBox,
    scroller: &gtk::ScrolledWindow,
    refilter: impl Fn(&str) + 'static,
) -> (gtk::SearchEntry, gtk::Label) {
    list.set_selection_mode(gtk::SelectionMode::Single);
    let search = gtk::SearchEntry::builder()
        .placeholder_text(placeholder)
        .margin_top(6)
        .margin_bottom(2)
        .margin_start(6)
        .margin_end(6)
        .build();
    crate::ui::name(&search, placeholder);
    let message = gtk::Label::builder()
        .label(none)
        .wrap(true)
        .max_width_chars(28)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .visible(false)
        .build();
    let rows = {
        let list = list.clone();
        move || -> Vec<gtk::ListBoxRow> { (0..).map_while(|n| list.row_at_index(n)).collect() }
    };
    let usable = |rows: &[gtk::ListBoxRow]| -> Vec<bool> {
        rows.iter()
            .map(|r| r.is_sensitive() && r.is_child_visible())
            .collect()
    };
    let settle = {
        let (list, message, rows) = (list.clone(), message.clone(), rows.clone());
        let scroller = scroller.clone();
        move || {
            let rows = rows();
            let any = rows.iter().any(|r| r.is_child_visible());
            message.set_visible(!any);
            scroller.set_visible(any);
            match step_row(&usable(&rows), None, true) {
                Some(n) => list.select_row(Some(&rows[n])),
                None => list.unselect_all(),
            }
        }
    };
    settle();
    search.connect_search_changed(move |search| {
        refilter(&search.text());
        settle();
    });
    let pop = popover.clone();
    search.connect_stop_search(move |_| pop.popdown());
    let chosen = list.clone();
    search.connect_activate(move |_| {
        if let Some(row) = chosen.selected_row() {
            row.emit_activate();
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (list, adjustment) = (list.clone(), scroller.vadjustment());
    keys.connect_key_pressed(move |_, key, _, _| {
        let down = match key {
            gtk::gdk::Key::Down => true,
            gtk::gdk::Key::Up => false,
            _ => return glib::Propagation::Proceed,
        };
        let rows = rows();
        let current = list.selected_row().map(|r| r.index() as usize);
        if let Some(n) = step_row(&usable(&rows), current, down) {
            list.select_row(Some(&rows[n]));
            // The entry keeps focus, so the list does not scroll by itself.
            if let Some(b) = rows[n].compute_bounds(&list) {
                let (top, bottom) = (f64::from(b.y()), f64::from(b.y() + b.height()));
                if top < adjustment.value() {
                    adjustment.set_value(top);
                } else if bottom > adjustment.value() + adjustment.page_size() {
                    adjustment.set_value(bottom - adjustment.page_size());
                }
            }
        }
        glib::Propagation::Stop
    });
    search.add_controller(keys);
    focus_when_shown(&search);
    (search, message)
}

/// In a demo window, a smart folder stands for each account's own folder
/// of its name: a press there names that folder as where the mail sits,
/// a drop from it on that folder is refused as one already there, mail
/// dropped on it from the Trash leaves the Trash, as a drop on that
/// folder does, and one Ctrl+Z takes a drop across two accounts back,
/// leaving the drop before it for the next.
#[cfg(test)]
pub(crate) async fn check_smart_folder() {
    use mailrs_domain::{Folder, MailSet, SmartMailbox};
    use mailrs_sync::{MovedFrom, TriageAction};

    let core = mailrs_client::core::Core::open(true).expect("isolated demo core");
    let gio = gtk::gio::Application::builder()
        .application_id("io.github.c9dev.PenguinMail.SmartFolderTest")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    gio.register(gtk::gio::Cancellable::NONE).unwrap();
    let app = crate::app::App::new(&gio, core, true, None, None);
    let account_id = app
        .reload_accounts()
        .await
        .unwrap()
        .into_iter()
        .find(|(account, _)| account.email == "dana.reyes@example.com")
        .expect("the demo's Gmail account with a Work label")
        .0
        .id;
    let win = MainWindow::new(&app);
    let work = Mailbox::Smart(SmartMailbox {
        id: "work".into(),
        name: "Work".into(),
        folder: Some("Work".into()),
        account: None,
        match_all: true,
        conditions: Vec::new(),
        unread_count: Default::default(),
        trash_sent_without_asking: false,
    });
    assert_eq!(
        win.moved_from(&work),
        MovedFrom::one(account_id, MailSet::Mailbox("Label_work".into())),
        "a press in the smart folder Work names the account's own Work"
    );
    let own_work = Mailbox::Label {
        account_id,
        label_id: "Label_work".into(),
        name: "Work".into(),
    };
    let listed = Reach {
        targets: vec![Target::thread(account_id, "t-recipe")],
        marks: Default::default(),
        muted: false,
        mailbox: work.clone(),
    };
    let view = Rc::clone(&win.conversation);
    let carried = Scope::Carried { open: false };
    assert!(
        !win.press_on(&view, listed, carried, Press::Drop(own_work.clone())),
        "mail dropped from the smart folder Work on the account's own Work is there already"
    );

    // The demo's accounts start on the sync runtime after the store opens.
    for _ in 0..200 {
        if app.core.account(account_id).is_some() {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    let hike = vec![Target::thread(account_id, "t-hike")];
    let trash = MailAction::Triage(TriageAction::Trash);
    let trashed = app
        .core
        .act(hike.clone(), trash, History::Skip, MovedFrom::nowhere())
        .await;
    assert!(
        trashed.first_error().is_none(),
        "{:?}",
        trashed.first_error()
    );
    let places_of = |account: AccountId, id: &str| {
        let core = Rc::clone(&app.core);
        let ids = [id.to_string()];
        async move {
            let mut held = core
                .read(move |c| mailrs_store::messages::by_ids(c, account, &ids))
                .await
                .expect("the store reads");
            held.pop().expect("the sample is stored").held.mailboxes
        }
    };
    let places = || places_of(account_id, "hike-1");
    let trash_id = "TRASH".to_string();
    assert!(places().await.contains(&trash_id), "{:?}", places().await);
    win.show_mailbox(Mailbox::Folder {
        account_id: Some(account_id),
        folder: Folder::Trash,
    });
    assert!(win.drop_into_named("Work", &hike), "the drop is taken");
    let mut held = Vec::new();
    for _ in 0..200 {
        held = places().await;
        if !held.contains(&trash_id) {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        !held.contains(&trash_id) && held.contains(&"Label_work".to_string()),
        "mail dropped on the smart folder Work leaves the Trash for Work: {held:?}"
    );

    let fernwood = app
        .reload_accounts()
        .await
        .unwrap()
        .into_iter()
        .find(|(account, _)| account.email == "dana@fernwood.example")
        .expect("the demo's second Gmail account")
        .0
        .id;
    let sync = app.core.account(fernwood).expect("the second account runs");
    let made = app
        .core
        .call_for(fernwood, async move { sync.create_label("Work").await })
        .await
        .expect("the demo makes a Work label");
    app.reload_accounts().await.unwrap();
    win.show_mailbox(Mailbox::Unified(crate::ui::Standard::Inbox));
    let both = [
        (account_id, "t-recipe", "recipe-1", "Label_work"),
        (fernwood, "t-crit", "crit-1", made.id.as_str()),
    ];
    let targets: Vec<Target> = both
        .iter()
        .map(|(a, thread, ..)| Target::thread(*a, *thread))
        .collect();
    // Each sample's places once they all sit in Work, or all in the Inbox.
    let settled = async |in_work: bool| {
        let mut all = Vec::new();
        for _ in 0..200 {
            all.clear();
            for (account, _, id, label) in both {
                all.push((label, places_of(account, id).await));
            }
            let there = |(label, held): &(&str, Vec<String>)| {
                held.iter().any(|m| m == label) == in_work
                    && held.iter().any(|m| m == "INBOX") != in_work
            };
            if all.iter().all(there) {
                return Ok(());
            }
            glib::timeout_future(std::time::Duration::from_millis(50)).await;
        }
        Err(all)
    };
    assert!(win.drop_into_named("Work", &targets), "the drop is taken");
    let filed = settled(true).await;
    assert!(
        filed.is_ok(),
        "both accounts file the drop in Work: {filed:?}"
    );
    win.undo();
    let back = settled(false).await;
    assert!(
        back.is_ok(),
        "one Ctrl+Z takes the drop back in both accounts: {back:?}"
    );
    win.undo();
    for _ in 0..200 {
        held = places().await;
        if held.contains(&trash_id) {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        held.contains(&trash_id),
        "the next Ctrl+Z takes back the drop before, out of the Trash: {held:?}"
    );

    win.show_mailbox(Mailbox::Folder {
        account_id: Some(account_id),
        folder: Folder::Trash,
    });
    let linked = PluginHostAction::MoveToAccountFolder {
        account_id,
        folder_id: "Label_work".into(),
        folder_name: "Work".into(),
        targets: hike.clone(),
    };
    win.execute_plugin_actions("linked", "work", &view, win.shown(), vec![linked]);
    for _ in 0..200 {
        held = places().await;
        if !held.contains(&trash_id) {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        !held.contains(&trash_id) && held.contains(&"Label_work".to_string()),
        "a plugin's move into its linked folder Work leaves the Trash, as a drop there does: {held:?}"
    );

    // The label list's Move to Inbox over mail in the smart folder Work
    // takes it out of the account's own Work, as a drop on the Inbox does.
    win.show_mailbox(work.clone());
    let popover = win.label_popover_for(hike.clone(), Default::default(), None, work.clone());
    popover
        .child()
        .and_then(|content| content.first_child())
        .and_downcast::<gtk::Button>()
        .expect("Move to Inbox leads the label list")
        .emit_clicked();
    let inbox_id = "INBOX".to_string();
    for _ in 0..200 {
        held = places().await;
        if held.contains(&inbox_id) {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        held.contains(&inbox_id) && !held.contains(&"Label_work".to_string()),
        "Move to Inbox from the smart folder Work leaves the account's own Work: {held:?}"
    );

    // A plugin's move into each account's folder of one name, which the
    // second account spells in lower case, is one press for Ctrl+Z.
    win.show_mailbox(Mailbox::Unified(crate::ui::Standard::Inbox));
    let linked = both
        .iter()
        .zip(["Work", "work"])
        .map(
            |(&(account_id, thread, _, label), name)| PluginHostAction::MoveToAccountFolder {
                account_id,
                folder_id: label.into(),
                folder_name: name.into(),
                targets: vec![Target::thread(account_id, thread)],
            },
        )
        .collect();
    win.execute_plugin_actions("linked", "work", &view, win.shown(), linked);
    let filed = settled(true).await;
    assert!(filed.is_ok(), "the plugin files both in Work: {filed:?}");
    win.undo();
    let back = settled(false).await;
    assert!(
        back.is_ok() && places().await.contains(&inbox_id),
        "one Ctrl+Z takes the plugin's move back in both accounts, however each spells Work, and leaves the move before: {back:?}"
    );

    super::in_flight::check_keyboard_undo(&win);

    // A script's move of mail picked in the Inbox answers once the window
    // shows Work with that conversation open, which Work still lists.
    win.show_mailbox(own_work);
    let summary = app
        .core
        .read(move |c| mailrs_store::threads::get_thread(c, account_id, "t-hike"))
        .await
        .unwrap()
        .expect("the demo's hike");
    win.open_thread(summary);
    let showing = || win.conversation.read(|o| o.thread_id.clone());
    for _ in 0..200 {
        if showing().is_some() {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(
        showing().as_deref(),
        Some("t-hike"),
        "the hike opens in Work"
    );
    let late = PluginHostAction::MoveToAccountFolder {
        account_id,
        folder_id: "Label_work".into(),
        folder_name: "Work".into(),
        targets: hike,
    };
    let inbox = Mailbox::Unified(crate::ui::Standard::Inbox);
    win.execute_plugin_actions("script", "work", &view, inbox, vec![late]);
    for _ in 0..200 {
        held = places().await;
        if held.contains(&"Label_work".to_string()) {
            break;
        }
        glib::timeout_future(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        held.contains(&"Label_work".to_string()) && showing().as_deref() == Some("t-hike"),
        "a script's late move into Work keeps open the conversation Work still lists: {held:?}"
    );

    // Clients is a label of the second account.
    let gmail = app
        .core
        .demo_gmail(fernwood)
        .expect("the second account's Gmail");
    super::in_flight::check_held_rows_list_again(&win, fernwood, &gmail).await;

    // The demo app at hand also serves the Preferences row's check.
    crate::ui::plugins_prefs::check_switch_clears_the_reason(&app);
    win.window.destroy();
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use mailrs_domain::{Account, AccountState, Label, LabelKind, Provider, Target};

    use super::{Mailbox, name_matches, named_drops, picked, same_list, step_row};
    use mailrs_client::plugins::move_by_name;

    fn label(id: &str) -> Label {
        Label {
            role: None,
            account_id: 1,
            id: id.into(),
            name: id.into(),
            kind: LabelKind::User,
            color: None,
        }
    }

    #[test]
    fn the_picker_lists_what_shows_until_a_search_reaches_the_rest() {
        let labels = [label("Lists"), label("Old/Lists 2019"), label("Receipts")];
        let hidden = BTreeSet::from(["Old/Lists 2019".to_string()]);

        let ids = |found: Vec<&Label>| found.into_iter().map(|l| l.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(picked(&labels, &hidden, "")), ["Lists", "Receipts"]);
        assert_eq!(
            ids(picked(&labels, &hidden, " LISTS")),
            ["Lists", "Old/Lists 2019"]
        );
    }

    /// Each account's mail is dropped on that account's own folder, named
    /// as the smart folder names it, so the toasts join.
    #[test]
    fn a_smart_folder_drop_lands_on_each_accounts_own_folder() {
        let account = |id| Account {
            mail_off: false,
            id,
            email: format!("a{id}@example.com"),
            state: AccountState::Ok,
            provider: Provider::Imap,
            provider_name: None,
        };
        let folder = |account_id, id: &str, name: &str| Label {
            account_id,
            name: name.into(),
            ..label(id)
        };
        let accounts = vec![
            (account(1), vec![folder(1, "Label_7", "Receipts")]),
            (account(2), vec![folder(2, "INBOX/receipts", "receipts")]),
            (account(3), vec![]),
        ];
        let targets = [
            Target::thread(2, "b"),
            Target::thread(1, "a"),
            Target::thread(3, "c"),
        ];
        let (moves, unmoved) = move_by_name(&targets, &accounts, "Receipts");
        let drops = named_drops(moves, "Receipts");
        let on = |account_id, label_id: &str| Mailbox::Label {
            account_id,
            label_id: label_id.into(),
            name: "Receipts".into(),
        };
        assert_eq!(
            drops,
            [
                (vec![Target::thread(1, "a")], on(1, "Label_7")),
                (vec![Target::thread(2, "b")], on(2, "INBOX/receipts")),
            ]
        );
        assert_eq!(unmoved, [(3, vec![Target::thread(3, "c")])]);
    }

    #[test]
    fn a_smart_mailbox_saved_since_is_the_same_list() {
        let smart = |id: &str, name: &str| {
            Mailbox::Smart(mailrs_domain::SmartMailbox {
                id: id.into(),
                name: name.into(),
                folder: Some("Work".into()),
                account: None,
                match_all: true,
                conditions: Vec::new(),
                unread_count: Default::default(),
                trash_sent_without_asking: false,
            })
        };
        assert!(same_list(&smart("work", "Work"), &smart("work", "Office")));
        assert!(!same_list(&smart("work", "Work"), &smart("home", "Work")));
        let inbox = Mailbox::Unified(crate::ui::Standard::Inbox);
        assert!(same_list(&inbox, &inbox.clone()));
        assert!(!same_list(&inbox, &smart("work", "Work")));
    }

    #[test]
    fn a_search_lists_a_bounded_number_of_folders() {
        let labels: Vec<Label> = (0..200).map(|n| label(&format!("Archive/{n}"))).collect();
        assert_eq!(
            picked(&labels, &BTreeSet::new(), "archive").len(),
            super::MOST_FOUND
        );
    }

    #[test]
    fn a_query_matches_anywhere_in_a_name_in_any_case() {
        assert!(name_matches("Work/Tax 2025", "tax"));
        assert!(name_matches("Work/Tax 2025", " WORK/t"));
        assert!(name_matches("Receipts", ""));
        assert!(!name_matches("Receipts", "work"));
    }

    #[test]
    fn a_nested_folder_is_found_by_its_parent_name() {
        let labels = [label("Work/Tax"), label("Home"), label("Workshop")];
        let found = picked(&labels, &BTreeSet::new(), "work");
        let ids: Vec<_> = found.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["Work/Tax", "Workshop"]);
    }

    #[test]
    fn the_highlight_starts_on_the_first_usable_row_and_skips_the_rest() {
        let usable = [false, true, false, true];
        assert_eq!(step_row(&usable, None, true), Some(1));
        assert_eq!(step_row(&usable, Some(1), true), Some(3));
        assert_eq!(step_row(&usable, Some(3), true), None);
        assert_eq!(step_row(&usable, Some(3), false), Some(1));
        assert_eq!(step_row(&usable, Some(1), false), None);
        assert_eq!(step_row(&[false], None, true), None);
    }
}
