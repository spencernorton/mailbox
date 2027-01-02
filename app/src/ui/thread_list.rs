//! The middle pane: threads of the current mailbox, or search results.
//! One page of rows loads at a time; scrolling near the end asks for more.
//! Every row is held once, behind an `Rc`, and shared with the list model.

mod entry;
mod filters;
mod motion;
mod pointed;
mod pull;
mod sort;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::ui::safe_popover::safe_popup_at;
use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};
use mailrs_domain::{AccountId, Target, ThreadSummary};

use super::sidebar::DRAG_MAIL;
use super::thread_row::{OpenMenu, RowButton, RowButtons, ThreadRow};
use crate::logos::Logos;
use crate::photos::ContactPhotos;
use crate::sender_logos::SenderLogos;
use mailrs_client::diff::{Splice, splice};
use mailrs_client::settings::{AvatarLayout, ListDensity, PreviewLines};
use mailrs_domain::translate::gettext;

/// The keys that open the menu of the row with the focus, in GTK's
/// accelerator syntax. The Keyboard Shortcuts dialog lists these.
pub const MENU_KEYS: [&str; 2] = ["Menu", "<Shift>F10"];

/// How long the list waits after a change before it asks which rows on
/// screen need previews, so a scroll asks a few times a second rather
/// than every frame.
const PREVIEW_PAUSE: std::time::Duration = std::time::Duration::from_millis(150);

/// What is selected in the list.
/// The rows are the ones the list holds, shared rather than copied: a
/// select-all over a large mailbox hands out every row.
pub enum Picked {
    None,
    One(Row),
    Many(Vec<Row>),
}

type Key = (AccountId, String, Option<String>);

/// A row shared between the list model and the rows this pane keeps.
pub type Row = Rc<ThreadSummary>;

/// An automatic read mark and the row revisions it started from.
pub struct Reading {
    pub target: Target,
    original: Vec<Row>,
}

fn key(row: &ThreadSummary) -> Key {
    (row.account_id, row.id.clone(), row.message_id.clone())
}

/// The row read while it was selected, in a list that shows unread mail
/// only. It stays until the selection moves, so Delete and Archive still
/// advance from it.
#[derive(Default)]
struct Kept {
    key: Option<Key>,
    /// The list no longer holds it, and the row on screen is the old copy.
    restored: bool,
}

impl Kept {
    /// A row taken out on purpose, by a delete or a move, is not kept.
    fn forget_unless_in(&mut self, rows: &[Row]) {
        if !rows.iter().any(|r| self.key.as_ref() == Some(&key(r))) {
            *self = Kept::default();
        }
    }
}

/// `new` with the kept row back in place when a refresh left it out, and
/// whether it was put back. Only a row that is still selected stays.
fn with_kept(
    mut new: Vec<Row>,
    old: &[Row],
    kept: Option<&Key>,
    selected: &HashSet<Key>,
    sort: mailrs_domain::ListSort,
) -> (Vec<Row>, bool) {
    let Some(kept) = kept.filter(|k| selected.contains(*k)) else {
        return (new, false);
    };
    if new.iter().any(|row| key(row) == *kept) {
        return (new, false);
    }
    let Some(row) = old.iter().find(|row| key(row) == *kept) else {
        return (new, false);
    };
    let mut row = Rc::clone(row);
    Rc::make_mut(&mut row).unread = false;
    let at = new.partition_point(|held| sort.cmp(held, &row).is_lt());
    new.insert(at, row);
    (new, true)
}

fn reads_row(target: &Target, row: &ThreadSummary) -> bool {
    row.unread
        && target.account_id == row.account_id
        && target.thread_id == row.id
        && (target.message_id.is_none() || target.message_id == row.message_id)
}

/// How the rows draw: preview lines, density, bold unread, bold senders,
/// faces and security marks.
#[derive(Clone, Copy, PartialEq, Eq)]
struct RowAppearance {
    lines: PreviewLines,
    density: ListDensity,
    bold: bool,
    bold_senders: bool,
    avatar: Option<AvatarLayout>,
    protection: bool,
}

pub struct ThreadList {
    pub page: adw::NavigationPage,
    pub sidebar_button: gtk::ToggleButton,
    pub search_button: gtk::ToggleButton,
    pub filters: filters::Filters,
    pub sorting: Rc<sort::Sorting>,
    /// Where `CategoryBar::install_categories` puts the chips, right under
    /// the header and above the notice cards, so a card never lands
    /// between the header and the chips.
    pub categories_slot: gtk::Box,
    /// The notices' bell in the header and the urgent cards over the
    /// list; the window fills both from its notices.
    pub bell: super::notices::Bell,
    pub search_entry: gtk::SearchEntry,
    search_bar: gtk::SearchBar,
    /// "All Inboxes", and under it the unread count and category.
    title: gtk::Label,
    subtitle: gtk::Label,
    /// The header and the bar at the page's foot, between which New moves
    /// as the window narrows ([`super::narrow_header`]).
    header: adw::HeaderBar,
    compose_button: gtk::Button,
    bottom_slot: adw::Bin,
    toolbar: adw::ToolbarView,
    narrow: Cell<bool>,
    stack: gtk::Stack,
    empty: adw::StatusPage,
    /// The empty inbox in season: the scene and its line.
    zero: super::seasonal::Page,
    /// Whether the person's holiday is on, for the empty inbox.
    season: Cell<Option<mailrs_client::seasonal::Holiday>>,
    /// The empty list is the inbox's: the one that gets the scene.
    zero_inbox: Cell<bool>,
    store: gio::ListStore,
    selection: gtk::MultiSelection,
    view: gtk::ListView,
    scroller: gtk::ScrolledWindow,
    pull: Rc<pull::Pull>,
    more: gtk::Button,
    rows: Rc<RefCell<Vec<Row>>>,
    reading: Rc<RefCell<Vec<Rc<Reading>>>>,
    kept: RefCell<Kept>,
    /// The rows of the drag in progress.
    dragged: Rc<RefCell<Vec<Row>>>,
    show_accounts: Rc<Cell<bool>>,
    appearance: Rc<Cell<RowAppearance>>,
    /// The local day the on-screen dates were drawn against. A slow tick
    /// compares against this and notices midnight passing while the list
    /// stays open.
    day: Cell<chrono::NaiveDate>,
    /// Lower-case VIP addresses; their rows get a star.
    vips: Rc<RefCell<HashSet<String>>>,
    /// Conversations with a task still open, which get the task mark.
    tasked: Rc<RefCell<HashSet<(AccountId, String)>>>,
    /// Saved contact photos, read as visible rows ask for them.
    photos: Rc<RefCell<Option<Rc<ContactPhotos>>>>,
    /// Sender logos, drawn where a contact has no photo.
    logos: Rc<RefCell<Option<Rc<Logos>>>>,
    /// Automatic company logos resolved by sender domain, drawn where
    /// there is neither.
    company_logos: Rc<RefCell<Option<Rc<SenderLogos>>>>,
    /// The row widgets the list made, which it recycles as it scrolls.
    made: Rc<RefCell<Vec<glib::WeakRef<ThreadRow>>>>,
    /// Rows that left the list, while the space they leave closes.
    motion: Rc<RefCell<motion::Motion>>,
    /// The row GTK was last asked to bring into view, and the frame that
    /// was in. GTK scrolls to it as it lays out the next one.
    coming: Cell<Option<(usize, i64)>>,
    /// Asks which rows on screen need previews (`connect_previews`).
    ask_previews: RefCell<Option<Rc<dyn Fn()>>>,
    /// Draws one row for the item it holds.
    bind: Rc<dyn Fn(&gtk::ListItem)>,
    muted: Cell<bool>,
    navigation: RefCell<Navigation>,
    /// The menu a right click on a row opens. It has no model until the
    /// window hands over the conversation's own through `set_row_menu`.
    row_popover: gtk::PopoverMenu,
    /// The row under the pointer and the buttons it shows.
    pointed: Rc<pointed::Pointed>,
}

impl ThreadList {
    pub fn new(
        on_select: impl Fn(Picked) + 'static,
        on_search: impl Fn(String) + 'static,
    ) -> Rc<ThreadList> {
        let store = gio::ListStore::new::<glib::BoxedAnyObject>();
        let selection = gtk::MultiSelection::new(Some(store.clone()));
        let show_accounts = Rc::new(Cell::new(true));
        let rows: Rc<RefCell<Vec<Row>>> = Rc::new(RefCell::new(Vec::new()));
        let row_popover = gtk::PopoverMenu::from_model(None::<&gio::MenuModel>);
        super::name_menu_items(&row_popover);
        row_popover.set_has_arrow(false);
        row_popover.set_halign(gtk::Align::Start);
        let dragged: Rc<RefCell<Vec<Row>>> = Rc::new(RefCell::new(Vec::new()));
        let made: Rc<RefCell<Vec<glib::WeakRef<ThreadRow>>>> = Rc::default();
        let factory = gtk::SignalListItemFactory::new();
        let making = Rc::clone(&made);
        let (all, drag_rows, picked) = (Rc::clone(&rows), Rc::clone(&dragged), selection.clone());
        let menu = row_popover.clone();
        let pointed = Rc::new(pointed::Pointed::new(Rc::clone(&rows)));
        let (row_acts, redrawn) = (pointed.acts(), Rc::clone(&pointed));
        factory.connect_setup(move |_, item| {
            let item = item
                .downcast_ref::<gtk::ListItem>()
                .expect("list items are ListItems");
            let row = ThreadRow::default();
            row.set_item(item);
            making.borrow_mut().push(row.downgrade());
            context_menu(&row, item, &picked, &menu);
            pointed::wire(&row, &all, &row_acts);
            // Dragging a selected row takes the whole selection along.
            let source = gtk::DragSource::new();
            source.set_actions(gdk::DragAction::MOVE);
            let counted = Rc::clone(&drag_rows);
            let (list_item, all, taken_rows, picked) = (
                item.clone(),
                Rc::clone(&all),
                Rc::clone(&drag_rows),
                picked.clone(),
            );
            source.connect_prepare(move |_, _, _| {
                let position = list_item.position();
                let rows = all.borrow();
                let taken: Vec<Row> = if picked.is_selected(position) {
                    (0..rows.len() as u32)
                        .filter(|p| picked.is_selected(*p))
                        .filter_map(|p| rows.get(p as usize).map(Rc::clone))
                        .collect()
                } else {
                    rows.get(position as usize)
                        .map(Rc::clone)
                        .into_iter()
                        .collect()
                };
                if taken.is_empty() {
                    return None;
                }
                *taken_rows.borrow_mut() = taken;
                Some(gdk::ContentProvider::for_value(&DRAG_MAIL.to_value()))
            });
            source.connect_drag_begin(move |source, drag| {
                let count = counted.borrow().len();
                let label = gtk::Label::builder()
                    .label(count.to_string())
                    .css_classes(["drag-badge"])
                    .build();
                let icon = gtk::DragIcon::for_drag(drag);
                icon.set_child(Some(&label));
                source.set_icon(None::<&gdk::Paintable>, 0, 0);
            });
            row.add_controller(source);
            item.set_child(Some(&row));
        });
        let appearance = Rc::new(Cell::new(RowAppearance {
            lines: PreviewLines::Two,
            density: ListDensity::Comfortable,
            bold: true,
            bold_senders: false,
            avatar: Some(AvatarLayout::PortraitColumn),
            protection: false,
        }));
        let row_appearance = Rc::clone(&appearance);
        let list_width: Rc<Cell<i32>> = Rc::default();
        let row_width = Rc::clone(&list_width);
        let shown = Rc::clone(&show_accounts);
        let vips: Rc<RefCell<HashSet<String>>> = Rc::new(RefCell::new(HashSet::new()));
        let starred_people = Rc::clone(&vips);
        let tasked: Rc<RefCell<HashSet<(AccountId, String)>>> = Rc::default();
        let with_tasks = Rc::clone(&tasked);
        let photos: Rc<RefCell<Option<Rc<ContactPhotos>>>> = Rc::default();
        let faces = Rc::clone(&photos);
        let logos: Rc<RefCell<Option<Rc<Logos>>>> = Rc::default();
        let row_logos = Rc::clone(&logos);
        let company_logos: Rc<RefCell<Option<Rc<SenderLogos>>>> = Rc::default();
        let company_marks = Rc::clone(&company_logos);
        let moving: Rc<RefCell<motion::Motion>> = Rc::default();
        let dressing = Rc::clone(&moving);
        let reading: Rc<RefCell<Vec<Rc<Reading>>>> = Rc::default();
        let pending_reads = Rc::clone(&reading);
        let bind: Rc<dyn Fn(&gtk::ListItem)> = Rc::new(move |item| {
            let (Some(row), Some(object)) = (
                item.child().and_downcast::<ThreadRow>(),
                item.item().and_downcast::<glib::BoxedAnyObject>(),
            ) else {
                return;
            };
            let stored = object.borrow::<Row>();
            let mut thread = Cow::Borrowed(stored.as_ref());
            if pending_reads
                .borrow()
                .iter()
                .any(|read| reads_row(&read.target, &thread))
            {
                thread.to_mut().unread = false;
            }
            // The face the row shows: on a Follow Up or Outbox row, the
            // recipient's, not the sender's own.
            let sender = super::thread_row::person(&thread).1.to_lowercase();
            let vip = starred_people.borrow().contains(&sender);
            let appearance = row_appearance.get();
            // A contact's photo first, then a logo. A message in Junk shows
            // initials: a forged sender wears no face and no logo.
            let picture = appearance.avatar.filter(|_| !thread.junk).and_then(|_| {
                let photo = faces.borrow().as_ref().and_then(|f| f.texture(&sender));
                photo
                    .or_else(|| {
                        let passed = crate::logos::passed(thread.security);
                        row_logos.borrow().as_ref()?.texture(&sender, passed)
                    })
                    .or_else(|| company_marks.borrow().as_ref()?.texture(&sender))
            });
            let task = with_tasks
                .borrow()
                .contains(&(thread.account_id, thread.id.clone()));
            row.bind(
                &thread,
                shown.get(),
                vip,
                appearance.avatar,
                picture.as_ref(),
                appearance.protection,
            );
            row.set_task(task);
            row.set_list_width(row_width.get());
            row.set_appearance(
                &thread,
                appearance.lines,
                appearance.density,
                appearance.bold,
                appearance.bold_senders,
            );
            redrawn.drawn(&row, &thread);
            // A widget bound while rows glide takes its part of the motion,
            // so a recycled tile keeps no gap that is not its own.
            let motion = dressing.borrow();
            if !motion.idle() {
                motion.dress(&row);
            }
        });
        let binds = Rc::clone(&bind);
        factory.connect_bind(move |_, item| {
            let item = item
                .downcast_ref::<gtk::ListItem>()
                .expect("list items are ListItems");
            binds(item);
        });
        let view = gtk::ListView::builder()
            .model(&selection)
            .factory(&factory)
            .css_classes(["navigation-sidebar", "thread-list"])
            .single_click_activate(false)
            // One Tab stop for the whole list: Tab and Shift+Tab leave it,
            // and the arrows, Home, End, Page Up and Page Down move
            // between rows, opening each as before.
            .tab_behavior(gtk::ListTabBehavior::Item)
            .build();
        view.add_controller(menu_keys());
        land_on_selection(&view, &selection);
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&view)
            .build();
        // The scroller gives the list the position it follows.
        pointed.follow(&view);
        // A compact row sizes its sender from the list's width, one width
        // for every row, so the rows tell the list's width to the rows made.
        // The scroller's adjustment says when that width changes, which a
        // tick callback would ask the frame clock for at every frame.
        if let Some(adjustment) = view.hadjustment() {
            let (shared, rows_made) = (Rc::clone(&list_width), Rc::clone(&made));
            adjustment.connect_page_size_notify(move |adjustment| {
                let width = adjustment.page_size() as i32;
                if width != shared.replace(width) {
                    for row in rows_made.borrow().iter().filter_map(|row| row.upgrade()) {
                        row.set_list_width(width);
                    }
                }
            });
        }
        row_popover.set_parent(&scroller);
        let popover = row_popover.clone();
        scroller.connect_destroy(move |_| popover.unparent());
        let empty = adw::StatusPage::builder()
            .icon_name("penguin-mail-inbox-symbolic")
            .title(gettext("No Mail"))
            .build();
        empty.add_css_class("compact");
        let spinner = adw::Spinner::builder()
            .width_request(32)
            .height_request(32)
            .halign(gtk::Align::Center)
            .valign(gtk::Align::Center)
            .build();
        let stack = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .build();
        stack.add_named(&scroller, Some("list"));
        stack.add_named(&empty, Some("empty"));
        let zero = super::seasonal::Page::new(super::seasonal::Words::Zero);
        stack.add_named(&zero.widget, Some("zero"));
        stack.add_named(&spinner, Some("loading"));

        let search_entry = gtk::SearchEntry::builder()
            // The two search terms are Gmail's own and stay in English.
            .placeholder_text(gettext("Search mail, e.g. from:ann has:attachment"))
            .hexpand(true)
            .build();
        let search_bar = gtk::SearchBar::builder()
            .child(
                &adw::Clamp::builder()
                    .maximum_size(520)
                    .child(&search_entry)
                    .build(),
            )
            .show_close_button(false)
            .build();
        search_bar.connect_entry(&search_entry);

        // "All Inboxes" leads the list column, with the unread count and
        // category under it, both flush left where the chips and the rows
        // start. `adw::WindowTitle` centres its two labels on each other
        // and in the bar, so two plain labels stand in for it.
        let title = gtk::Label::builder()
            .label(gettext("All Inboxes"))
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["title"])
            .build();
        let subtitle = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .visible(false)
            .css_classes(["subtitle"])
            .build();
        let titles = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Start)
            .css_classes(["list-header-title"])
            .build();
        titles.append(&title);
        titles.append(&subtitle);
        let sidebar_button = gtk::ToggleButton::builder()
            .icon_name("sidebar-show-symbolic")
            .tooltip_text(gettext("Show Mailboxes"))
            .visible(false)
            .build();
        let compose_button = gtk::Button::builder()
            .icon_name("mail-message-new-symbolic")
            .tooltip_text(gettext("New Message (C)"))
            .action_name("win.compose")
            .build();
        let search_button = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text(gettext("Search (/)"))
            .build();
        search_button
            .bind_property("active", &search_bar, "search-mode-enabled")
            .bidirectional()
            .sync_create()
            .build();
        // The tooltips already say what these do; the spoken name takes
        // the words and leaves the keys to a property of their own.
        super::name(&search_entry, &gettext("Search mail"));
        super::name(&sidebar_button, &gettext("Show Mailboxes"));
        for button in [
            compose_button.upcast_ref::<gtk::Widget>(),
            search_button.upcast_ref(),
        ] {
            let tip = button.tooltip_text().unwrap_or_default();
            super::name_with_shortcut(button, &tip);
        }
        let header = adw::HeaderBar::builder().show_title(false).build();
        header.pack_start(&sidebar_button);
        header.pack_start(&titles);
        header.pack_end(&compose_button);
        header.pack_end(&search_button);
        let bell = super::notices::Bell::new();
        header.pack_end(&bell.button);
        let filters = filters::Filters::new();
        header.pack_end(&filters.button);
        let sorting = Rc::new(sort::Sorting::new());
        header.pack_end(&sorting.button);

        // Named, so a GTK theme can reach the slot without counting the
        // top bars.
        let categories_slot = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .css_classes(["categories-slot"])
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&categories_slot);
        toolbar.add_top_bar(&filters.bar);
        toolbar.add_top_bar(&search_bar);
        toolbar.add_top_bar(&bell.cards);
        // A page can contain only replies to one conversation, leaving
        // no scrollbar. Keep the next server page reachable by a button.
        let more = gtk::Button::builder()
            .label(gettext("More"))
            .halign(gtk::Align::Center)
            .margin_top(6)
            .margin_bottom(6)
            .visible(false)
            .build();
        super::name(&more, &gettext("More"));
        stack.set_vexpand(true);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let pull = pull::Pull::new(&stack, &scroller);
        content.append(&pull.widget);
        content.append(&more);
        toolbar.set_content(Some(&content));
        let bottom_slot = adw::Bin::builder()
            .halign(gtk::Align::Center)
            .margin_top(6)
            .margin_bottom(6)
            .build();
        toolbar.add_bottom_bar(&bottom_slot);
        toolbar.set_reveal_bottom_bars(false);
        let page = adw::NavigationPage::builder()
            .title(gettext("Mail"))
            .tag("list")
            .child(&toolbar)
            .build();

        let list = Rc::new(ThreadList {
            page,
            sidebar_button,
            search_button,
            filters,
            sorting,
            categories_slot,
            bell,
            search_entry,
            search_bar,
            title,
            subtitle,
            header,
            compose_button,
            bottom_slot,
            toolbar,
            narrow: Cell::new(false),
            stack,
            empty,
            zero,
            season: Cell::new(None),
            zero_inbox: Cell::new(false),
            store,
            selection,
            view,
            scroller,
            pull,
            more,
            rows,
            reading,
            kept: RefCell::new(Kept::default()),
            dragged,
            show_accounts,
            appearance,
            day: Cell::new(chrono::Local::now().date_naive()),
            vips,
            tasked,
            photos,
            logos,
            company_logos,
            made,
            motion: moving,
            coming: Cell::new(None),
            ask_previews: RefCell::new(None),
            bind,
            muted: Cell::new(false),
            navigation: RefCell::new(Navigation::default()),
            row_popover,
            pointed,
        });
        // A row's date says "Yesterday", a weekday or a date only for
        // the day it was drawn. A list left open past midnight redraws its
        // rows when the local day changes; a minute's poll also catches a
        // clock moved by hand. Seconds, not millis, so GLib can batch this
        // with the other slow timers.
        let weak = Rc::downgrade(&list);
        glib::timeout_add_seconds_local(60, move || match weak.upgrade() {
            Some(list) => {
                list.roll_day(chrono::Local::now().date_naive());
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        // A search's subtitle is its query, which the open entry already
        // shows; it comes back when the entry closes.
        let weak = Rc::downgrade(&list);
        list.search_bar
            .connect_search_mode_enabled_notify(move |_| {
                if let Some(list) = weak.upgrade() {
                    list.show_subtitle();
                }
            });
        let weak = Rc::downgrade(&list);
        list.search_entry.connect_changed(move |_| {
            if let Some(list) = weak.upgrade() {
                list.show_subtitle();
            }
        });
        let weak = Rc::downgrade(&list);
        list.selection.connect_selection_changed(move |_, _, _| {
            let Some(list) = weak.upgrade() else { return };
            if !list.muted.get() {
                list.navigation
                    .borrow_mut()
                    .selected(list.single_position());
                list.drop_kept_if_left();
                on_select(list.picked());
            }
        });
        list.search_entry.connect_activate(move |entry| {
            let query = entry.text().trim().to_string();
            if !query.is_empty() {
                on_search(query);
            }
        });
        // The Norvi build keeps the search box open at the top of the
        // list: no toggle to open or close it. It lives in the header
        // itself — Compose to its left, Sort and Filters to its right —
        // and the mailbox title goes, so the box leads the column.
        if mailrs_client::packaging::BUILT_FOR == mailrs_client::packaging::Packaging::Norvi {
            list.search_button.set_visible(false);
            list.search_bar.set_search_mode(true);
            list.header.remove(&list.compose_button);
            if let Some(titles) = list.title.parent() {
                titles.set_visible(false);
            }
            list.search_entry.unparent();
            list.header.pack_start(&list.compose_button);
            // The search box is the header's title, so it takes whatever
            // width the window gives the centre instead of sitting at
            // its natural width on the left. Shorten the placeholder so it
            // never truncates mid-word inside the header bar, keeping the
            // operator hint on hover.
            list.search_entry
                .set_placeholder_text(Some(&gettext("Search mail")));
            list.search_entry
                .set_tooltip_text(Some(&gettext("Search mail, e.g. from:ann has:attachment")));
            list.search_entry.set_hexpand(true);
            list.search_entry.set_halign(gtk::Align::Fill);
            list.header.set_title_widget(Some(&list.search_entry));
            list.header.set_show_title(true);
            list.search_bar.set_visible(false);
        }
        list
    }

    pub fn set_pull_to_refresh(&self, enabled: bool) {
        self.pull.set_enabled(enabled);
    }

    pub fn set_title(&self, title: &str, subtitle: &str) {
        self.pull.reset();
        self.title.set_label(title);
        self.subtitle.set_label(subtitle);
        self.show_subtitle();
        self.page.set_title(title);
    }

    /// Shows the subtitle when the layout has room for it and it says
    /// something the search entry under it does not. The subtitle hangs
    /// 7 px below the header bar (style.css, `.list-header-title`), into
    /// room the chips leave under it. A mailbox with no chips keeps that
    /// room empty, so a banner or the first row under the header does not
    /// cover the subtitle.
    pub(crate) fn show_subtitle(&self) {
        let layout = super::narrow_header::header_layout(self.narrow.get());
        // Norvi's header hides both titles for the search box. Room kept
        // for a subtitle there set the list 7 px below the message beside it.
        let titled = self
            .title
            .parent()
            .is_some_and(|titles| titles.get_visible());
        let query = self.search_entry.text();
        let searching = self.search_bar.is_search_mode().then_some(query.as_str());
        let shows = subtitle_shows(titled && layout.subtitle, &self.subtitle.label(), searching);
        self.subtitle.set_visible(shows);
        self.categories_slot
            .set_height_request(if shows { 7 } else { 0 });
    }

    /// Lays the header out for a phone or for a wider window. On a phone
    /// the unread line goes, the title shrinks a step, and New Message
    /// moves to a bar at the foot of the list with its name beside the
    /// icon.
    pub fn set_narrow(&self, narrow: bool) {
        if self.narrow.replace(narrow) == narrow {
            return;
        }
        let layout = super::narrow_header::header_layout(narrow);
        self.show_subtitle();
        match layout.small_title {
            true => self.title.add_css_class("small"),
            false => self.title.remove_css_class("small"),
        }
        if layout.new_below {
            self.header.remove(&self.compose_button);
            let content = adw::ButtonContent::builder()
                .icon_name("mail-message-new-symbolic")
                .label(gettext("New Message"))
                .build();
            self.compose_button.set_child(Some(&content));
            for class in ["suggested-action", "pill", "bottom-new"] {
                self.compose_button.add_css_class(class);
            }
            self.bottom_slot.set_child(Some(&self.compose_button));
        } else {
            self.bottom_slot.set_child(None::<&gtk::Widget>);
            self.compose_button
                .set_icon_name("mail-message-new-symbolic");
            for class in ["suggested-action", "pill", "bottom-new"] {
                self.compose_button.remove_css_class(class);
            }
            // New sits at the outer end with Search inside it, so Search
            // comes off and goes back after New. The Norvi header keeps
            // its pinned search row instead and is left as built.
            if mailrs_client::packaging::BUILT_FOR != mailrs_client::packaging::Packaging::Norvi {
                self.header.remove(&self.search_button);
                self.header.remove(&self.filters.button);
                self.header.remove(&self.sorting.button);
                self.header.pack_end(&self.compose_button);
                self.header.pack_end(&self.search_button);
                self.header.pack_end(&self.filters.button);
                self.header.pack_end(&self.sorting.button);
            } else {
                // Back from the phone layout: Compose goes left of the
                // search box again. The title widget stays in place in
                // both layouts; reassigning it would not reparent it.
                self.header.pack_start(&self.compose_button);
            }
        }
        self.toolbar.set_reveal_bottom_bars(layout.new_below);
    }

    /// Adds a bar of the window's between the header and the list.
    pub(super) fn add_top_bar(&self, bar: &impl IsA<gtk::Widget>) {
        self.toolbar.add_top_bar(bar);
    }

    pub fn set_show_accounts(&self, show: bool) {
        if self.show_accounts.replace(show) != show {
            // Rebind every row so account dots appear or disappear.
            self.rebind();
        }
    }

    /// Draws every row again, for example after account colours change.
    /// Only the rows the list has made are drawn now; the rest read the
    /// same settings when they scroll into view.
    pub fn rebind(&self) {
        self.redraw_made(|_| true);
    }

    /// Clears the dot as soon as the body is shown, even if the account
    /// is still waiting to write the flag. Fresh rows use the same mark.
    pub fn begin_read(&self, target: Target) -> Rc<Reading> {
        let original = self
            .rows
            .borrow()
            .iter()
            .filter(|row| reads_row(&target, row))
            .cloned()
            .collect();
        let reading = Rc::new(Reading { target, original });
        self.reading.borrow_mut().push(Rc::clone(&reading));
        self.redraw_made(|row| reads_row(&reading.target, row));
        reading
    }

    /// Keeps a successful read visible while the list refresh is queued.
    /// A replacement row already has its own status, which may be newer.
    pub fn end_read(&self, reading: &Rc<Reading>, succeeded: bool) {
        self.reading
            .borrow_mut()
            .retain(|held| !Rc::ptr_eq(held, reading));
        if succeeded {
            self.update_rows(|row| {
                if !reading.original.iter().any(|old| Rc::ptr_eq(old, row)) {
                    return false;
                }
                Rc::make_mut(row).unread = false;
                true
            });
        }
        self.redraw_made(|row| reads_row(&reading.target, row));
    }

    /// Draws the rows' dates again when `today` differs from the day they
    /// were drawn for. Returns whether the dates were redrawn.
    fn roll_day(&self, today: chrono::NaiveDate) -> bool {
        if self.day.get() == today {
            return false;
        }
        self.day.set(today);
        self.rebind();
        true
    }

    /// Hands the list the contact photos its rows show. A photo not read
    /// yet arrives later, and only the rows showing that person are drawn
    /// again.
    pub fn set_photos(self: &Rc<Self>, photos: Rc<ContactPhotos>) {
        let list = Rc::downgrade(self);
        photos.on_texture(move |addresses| match list.upgrade() {
            Some(list) => {
                list.photos_arrived(addresses);
                true
            }
            None => false,
        });
        *self.photos.borrow_mut() = Some(photos);
        self.rebind();
    }

    /// Hands the list the sender logos its rows show where a contact has
    /// no photo. A logo not read yet arrives later and the rows from that
    /// domain are drawn again.
    pub fn set_logos(self: &Rc<Self>, logos: Rc<Logos>) {
        let list = Rc::downgrade(self);
        logos.on_texture(move |domains| match list.upgrade() {
            Some(list) => {
                list.redraw_made(|thread| {
                    crate::logos::sender_domain(super::thread_row::person(thread).1)
                        .is_some_and(|domain| domains.contains(&domain))
                });
                true
            }
            None => false,
        });
        *self.logos.borrow_mut() = Some(logos);
        self.rebind();
    }

    /// Hands the list the automatic company logo resolver. Logos not in memory
    /// arrive asynchronously and redraw only the visible rows of that domain.
    pub(crate) fn set_company_logos(self: &Rc<Self>, logos: Rc<SenderLogos>) {
        let list = Rc::downgrade(self);
        logos.on_texture(move |domains| match list.upgrade() {
            Some(list) => {
                list.redraw_made(|thread| {
                    let person = super::thread_row::person(thread).1;
                    SenderLogos::matches_domains(person, domains)
                });
                true
            }
            None => false,
        });
        *self.company_logos.borrow_mut() = Some(logos);
        self.rebind();
    }

    /// Draws every row again after the photos on disk changed: contacts
    /// loaded, or were turned off.
    pub fn photos_changed(&self) {
        self.rebind();
    }

    /// Draws again the rows on screen whose person's photo just arrived.
    fn photos_arrived(&self, addresses: &[String]) {
        self.redraw_made(|thread| {
            let person = super::thread_row::person(thread).1;
            addresses.iter().any(|a| a.eq_ignore_ascii_case(person))
        });
    }

    /// Draws again the rows the list made whose thread `which` accepts.
    fn redraw_made(&self, which: impl Fn(&ThreadSummary) -> bool) {
        let rows: Vec<ThreadRow> = {
            let mut made = self.made.borrow_mut();
            made.retain(|row| row.upgrade().is_some());
            made.iter().filter_map(|row| row.upgrade()).collect()
        };
        for row in rows {
            let Some(item) = row.item() else { continue };
            let showing = item
                .item()
                .and_downcast::<glib::BoxedAnyObject>()
                .is_some_and(|object| which(&object.borrow::<Row>()));
            if showing {
                (self.bind)(&item);
            }
        }
    }

    pub fn set_appearance(
        &self,
        lines: PreviewLines,
        density: ListDensity,
        bold: bool,
        bold_senders: bool,
        avatar: Option<AvatarLayout>,
        protection: bool,
    ) {
        let appearance = RowAppearance {
            lines,
            density,
            bold,
            bold_senders,
            avatar,
            protection,
        };
        if self.appearance.replace(appearance) != appearance {
            self.rebind();
            self.ask_previews();
        }
    }

    /// Hands `visible` the rows on screen that need previews, checking the
    /// viewport rather than all bound rows, which GTK also keeps offscreen.
    /// The list asks only when the answer can have changed: a scroll, a
    /// resize, the list showing or hiding, new rows, or a new appearance.
    /// Changes that come within `PREVIEW_PAUSE` of each other share one ask.
    pub fn connect_previews(
        self: &Rc<Self>,
        visible: impl Fn(Vec<mailrs_domain::Target>) + 'static,
    ) {
        let (weak, visible, pending) = (
            Rc::downgrade(self),
            Rc::new(visible),
            Rc::new(Cell::new(false)),
        );
        let ask: Rc<dyn Fn()> = Rc::new(move || {
            if pending.replace(true) {
                return;
            }
            let (weak, visible, pending) = (weak.clone(), Rc::clone(&visible), Rc::clone(&pending));
            glib::timeout_add_local_once(PREVIEW_PAUSE, move || {
                pending.set(false);
                let Some(list) = weak.upgrade() else { return };
                if !list.view.is_mapped() {
                    return visible(Vec::new());
                }
                // Rows a scroll brings in are bound and placed at the next layout.
                crate::ui::after_layout(&list.view, move || {
                    if let Some(list) = weak.upgrade() {
                        visible(list.visible_previews());
                    }
                });
            });
        });
        let adjustment = self.scroller.vadjustment();
        let again = Rc::clone(&ask);
        adjustment.connect_value_changed(move |_| again());
        let again = Rc::clone(&ask);
        adjustment.connect_changed(move |_| again());
        let again = Rc::clone(&ask);
        self.view.connect_map(move |_| again());
        let again = Rc::clone(&ask);
        self.view.connect_unmap(move |_| again());
        ask();
        self.ask_previews.replace(Some(ask));
    }

    /// Asks again which rows need previews, after the rows changed.
    fn ask_previews(&self) {
        let ask = self.ask_previews.borrow().clone();
        if let Some(ask) = ask {
            ask();
        }
    }

    fn visible_previews(&self) -> Vec<mailrs_domain::Target> {
        if self.appearance.get().lines == PreviewLines::None || !self.view.is_mapped() {
            return Vec::new();
        }
        let mut visible = Vec::new();
        // GTK keeps the focus and anchor rows unmapped, with stale bounds.
        for row in self
            .made
            .borrow()
            .iter()
            .filter_map(|row| row.upgrade())
            .filter(|row| row.is_mapped())
        {
            let Some(bounds) = row.compute_bounds(&self.scroller) else {
                continue;
            };
            if bounds.width() <= 0.0
                || bounds.height() <= 0.0
                || bounds.y() >= self.scroller.height() as f32
                || bounds.y() + bounds.height() <= 0.0
            {
                continue;
            }
            let Some(object) = row
                .item()
                .and_then(|item| item.item())
                .and_downcast::<glib::BoxedAnyObject>()
            else {
                continue;
            };
            let thread = object.borrow::<Row>();
            if thread.snippet.is_empty() && !thread.scheduled {
                visible.push((bounds.y(), mailrs_domain::Target::for_preview(&thread)));
            }
        }
        visible.sort_by(|a, b| a.0.total_cmp(&b.0));
        visible.into_iter().map(|(_, target)| target).collect()
    }

    pub fn preview_arrived(&self, target: &mailrs_domain::Target, text: &str) {
        if text.is_empty() {
            return;
        }
        self.amend(
            |row| Target::for_preview(row) == *target && row.snippet.is_empty(),
            |row| row.snippet = text.to_string(),
        );
    }

    /// Changes the rows `which` accepts where they stand, leaving the
    /// selection and the scroll alone.
    pub fn amend(
        &self,
        which: impl Fn(&ThreadSummary) -> bool,
        change: impl Fn(&mut ThreadSummary),
    ) {
        let mut changed = HashSet::new();
        self.update_rows(|row| {
            if !which(row) {
                return false;
            }
            change(Rc::make_mut(row));
            changed.insert(key(row));
            true
        });
        self.redraw_made(|row| changed.contains(&key(row)));
    }

    /// Changes row data while preserving the current pane and selection.
    fn update_rows(&self, mut update: impl FnMut(&mut Row) -> bool) {
        for (index, row) in self.rows.borrow_mut().iter_mut().enumerate() {
            if update(row)
                && let Some(object) = self
                    .store
                    .item(index as u32)
                    .and_downcast::<glib::BoxedAnyObject>()
            {
                *object.borrow_mut::<Row>() = Rc::clone(row);
            }
        }
    }

    /// Marks the rows of these conversations as having an open task.
    pub fn set_tasked(&self, tasked: HashSet<(AccountId, String)>) {
        if *self.tasked.borrow() != tasked {
            *self.tasked.borrow_mut() = tasked;
            self.rebind();
        }
    }

    /// Marks rows from these addresses as VIP mail.
    pub fn set_vips(&self, vips: HashSet<String>) {
        if *self.vips.borrow() != vips {
            *self.vips.borrow_mut() = vips;
            self.rebind();
        }
    }

    /// The rows loaded so far, for asking the mailbox for the page after
    /// them. The mailbox may hold more.
    pub fn loaded(&self) -> mailrs_sync::Loaded {
        mailrs_sync::Loaded::rows(&self.rows.borrow())
    }

    /// Runs `more` near the list's end or when the reader asks for the
    /// next server page with the button, even when no scrollbar is needed.
    pub fn connect_more(&self, more: impl Fn() + 'static) {
        let more = Rc::new(more);
        let clicked = Rc::clone(&more);
        self.more.connect_clicked(move |_| clicked());
        self.scroller
            .vadjustment()
            .connect_value_changed(move |adjustment| {
                let seen = adjustment.value() + adjustment.page_size();
                if adjustment.upper() - seen < adjustment.page_size() {
                    more();
                }
            });
    }

    pub fn show_loading(&self) {
        self.pull.reset();
        self.more.set_visible(false);
        self.stack.set_visible_child_name("loading");
    }

    /// A grouped or filtered page may be too short to scroll, so its
    /// next page must also be reachable by a button.
    pub fn show_more(&self, more: bool) {
        self.more.set_visible(more);
    }

    /// The line under the empty list's title, saying what fills the
    /// mailbox; empty for none. The status page reads its description as
    /// markup, so the text is escaped: a plugin's line must not become a
    /// link that opens any address outside the sandbox.
    pub fn set_empty_description(&self, description: &str) {
        self.empty.set_description(
            (!description.is_empty())
                .then(|| glib::markup_escape_text(description))
                .as_deref(),
        );
    }

    /// Updates the list with one splice, keeping the selected rows selected
    /// when they are still present. The rows land still.
    pub fn set_rows(&self, rows: Vec<Row>, empty_title: &str, empty_icon: &str) {
        self.put_rows(rows, empty_title, empty_icon, &[]);
    }

    /// `set_rows`, where the rows at `leaving`, positions in the rows held
    /// now, glide out (`motion`).
    fn put_rows(&self, rows: Vec<Row>, empty_title: &str, empty_icon: &str, leaving: &[usize]) {
        let keys = self.selected_keys();
        let rows = {
            let mut kept = self.kept.borrow_mut();
            let (rows, restored) = with_kept(
                rows,
                &self.rows.borrow(),
                kept.key.as_ref(),
                &keys,
                self.sorting.get(),
            );
            kept.restored = restored;
            rows
        };
        self.place_rows(rows, keys, empty_title, empty_icon, leaving);
    }

    fn place_rows(
        &self,
        rows: Vec<Row>,
        keys: HashSet<Key>,
        empty_title: &str,
        empty_icon: &str,
        leaving: &[usize],
    ) {
        self.muted.set(true);
        let old = self.rows.replace(rows);
        let at_top = self.scroller.vadjustment().value() <= 0.5;
        {
            let new = self.rows.borrow();
            if let Some(change) = splice(&old, &new) {
                let keep_top = change.keeps_top(at_top);
                let (added, gone, changed) = self.exchange(&old, &new, &change);
                let next = motion::plan(self, &old, leaving, &change, &added);
                // At the top, and where the person took a row out, the rows
                // below come up. The next one stops under their pointer.
                let filled = (at_top || !leaving.is_empty()).then_some(change.position as usize);
                let coming = self.coming.take();
                let coming = coming.filter(|(_, frame)| *frame == self.frame());
                motion::hold(self, filled, coming.map(|(at, _)| at), |at| {
                    !gone.contains(&at)
                });
                // Bind runs inside the splice and dresses new rows from the
                // motion. A splice with no motion of its own ends a glide.
                let moving = motion::swap(&self.motion, next);
                self.store.splice(change.position, change.removed, &added);
                // A splice frees the tiles it no longer needs; every glide
                // frame walks `made`, so their rows must not pile up there.
                self.made.borrow_mut().retain(|row| row.upgrade().is_some());
                self.redraw_made(|row| changed.contains(&key(row)));
                if moving {
                    motion::play(self);
                }
                // The list keeps its first visible row in view, which pushes
                // new mail above the top; scroll back so it shows.
                if keep_top {
                    self.view.scroll_to(0, gtk::ListScrollFlags::NONE, None);
                }
            }
        }
        self.pointed.look_again();
        self.reselect(&keys);
        self.navigation.borrow_mut().position = self.single_position();
        self.muted.set(false);
        self.empty.set_title(empty_title);
        self.empty.set_icon_name(Some(empty_icon));
        let was_empty = old.is_empty();
        let now_empty = self.rows.borrow().is_empty();
        self.zero_inbox.set(empty_title == gettext("Inbox Zero"));
        let page = if !now_empty {
            "list"
        } else if self.season.get().is_some() && self.zero_inbox.get() {
            "zero"
        } else {
            "empty"
        };
        // The burst marks the moment the inbox empties, not each refresh
        // of one that already is.
        if page == "zero"
            && !was_empty
            && self.stack.visible_child_name().as_deref() == Some("list")
        {
            self.zero.burst();
        }
        self.stack.set_visible_child_name(page);
        self.ask_previews();
    }

    /// What goes into the store for `change`, the positions in `old` whose
    /// rows leave, and the rows that stay but read differently now. A row
    /// that stays keeps its object, so GTK knows it again and can hold the
    /// list on it. GTK draws no such row anew.
    fn exchange(
        &self,
        old: &[Row],
        new: &[Row],
        change: &Splice,
    ) -> (Vec<glib::BoxedAnyObject>, HashSet<usize>, HashSet<Key>) {
        let from = change.position as usize;
        let mut held: HashMap<Key, usize> = (from..from + change.removed as usize)
            .map(|at| (key(&old[at]), at))
            .collect();
        let mut changed = HashSet::new();
        let added = new[change.added.clone()]
            .iter()
            .map(|row| {
                let object = held
                    .remove(&key(row))
                    .and_then(|at| self.store.item(at as u32))
                    .and_downcast::<glib::BoxedAnyObject>();
                let Some(object) = object else {
                    return glib::BoxedAnyObject::new(Rc::clone(row));
                };
                let before = std::mem::replace(&mut *object.borrow_mut::<Row>(), Rc::clone(row));
                if before != *row {
                    changed.insert(key(row));
                }
                object
            })
            .collect();
        (added, held.into_values().collect(), changed)
    }

    /// Brings the row at `position` into view and gives it the focus.
    fn bring(&self, position: usize) {
        self.view
            .scroll_to(position as u32, gtk::ListScrollFlags::FOCUS, None);
        self.coming.set(Some((position, self.frame())));
    }

    /// The frame the list was last drawn in, or is being drawn in.
    fn frame(&self) -> i64 {
        self.view
            .frame_clock()
            .map_or(0, |clock| clock.frame_counter())
    }

    /// Dresses the empty inbox for `holiday`, or strips it.
    pub fn set_season(&self, holiday: Option<mailrs_client::seasonal::Holiday>, motion: bool) {
        self.season.set(holiday);
        self.zero.set(holiday, motion);
        if self.stack.visible_child_name().as_deref() != Some("list")
            && self.stack.visible_child_name().as_deref() != Some("loading")
        {
            let zero = holiday.is_some() && self.zero_inbox.get();
            self.stack
                .set_visible_child_name(if zero { "zero" } else { "empty" });
        }
    }

    /// Adds a page of older rows at the end, leaving the selection alone.
    pub fn append(&self, rows: Vec<Row>) {
        if rows.is_empty() {
            return;
        }
        self.muted.set(true);
        let added: Vec<glib::BoxedAnyObject> = rows
            .iter()
            .map(|row| glib::BoxedAnyObject::new(Rc::clone(row)))
            .collect();
        let at = self.store.n_items();
        self.rows.borrow_mut().extend(rows);
        self.store.splice(at, 0, &added);
        self.muted.set(false);
        self.stack.set_visible_child_name("list");
        self.ask_previews();
    }

    /// Puts fresh rows in place of the ones belonging to `changed` threads.
    /// Rows that came back keep the list in its sort order; the rest drop out.
    /// Which fresh rows belong below the last one loaded is the list
    /// feed's call (`ListFeed::place`), made before they get here.
    pub fn replace_threads(&self, changed: &[(AccountId, String)], fresh: Vec<ThreadSummary>) {
        let touched = |row: &ThreadSummary| {
            changed
                .iter()
                .any(|(account_id, id)| *account_id == row.account_id && *id == row.id)
        };
        let mut rows: Vec<Row> = self
            .rows
            .borrow()
            .iter()
            .filter(|row| !touched(row))
            .map(Rc::clone)
            .collect();
        let sort = self.sorting.get();
        for row in fresh {
            let row = Rc::new(row);
            let at = rows.partition_point(|held| sort.cmp(held, &row).is_lt());
            rows.insert(at, row);
        }
        let title = self.empty.title().to_string();
        let icon = self
            .empty
            .icon_name()
            .map(|i| i.to_string())
            .unwrap_or_default();
        self.set_rows(rows, &title, &icon);
    }

    /// The keys of the selected rows.
    fn selected_keys(&self) -> HashSet<Key> {
        let rows = self.rows.borrow();
        self.positions()
            .into_iter()
            .filter_map(|p| rows.get(p).map(|row| key(row)))
            .collect()
    }

    /// Selects exactly the rows whose keys are in `keys`, in one change to
    /// the selection rather than one per row.
    fn reselect(&self, keys: &HashSet<Key>) {
        let rows = self.rows.borrow();
        let selected = gtk::Bitset::new_empty();
        for position in positions_of(&rows, keys) {
            selected.add(position);
        }
        let every = gtk::Bitset::new_range(0, rows.len() as u32);
        self.selection.set_selection(&selected, &every);
    }

    /// The selected positions, in order, read off the selection itself
    /// rather than asked of every row.
    fn positions(&self) -> Vec<usize> {
        let selected = self.selection.selection();
        match gtk::BitsetIter::init_first(&selected) {
            Some((rest, first)) => std::iter::once(first)
                .chain(rest)
                .map(|p| p as usize)
                .collect(),
            None => Vec::new(),
        }
    }

    fn single_position(&self) -> Option<usize> {
        let selected = self.selection.selection();
        (selected.size() == 1).then(|| selected.minimum() as usize)
    }

    /// How many rows are selected.
    pub fn selected_count(&self) -> usize {
        self.selection.selection().size() as usize
    }

    pub fn picked(&self) -> Picked {
        let mut picked = self.selected_rows();
        match picked.len() {
            0 => Picked::None,
            1 => Picked::One(picked.remove(0)),
            _ => Picked::Many(picked),
        }
    }

    pub fn selected_rows(&self) -> Vec<Row> {
        let rows = self.rows.borrow();
        self.positions()
            .into_iter()
            .filter_map(|p| rows.get(p).map(Rc::clone))
            .collect()
    }

    /// Whether the list holds a row of the thread, without selecting it.
    #[cfg(test)]
    pub fn lists(&self, account_id: AccountId, thread_id: &str) -> bool {
        self.rows
            .borrow()
            .iter()
            .any(|row| row.account_id == account_id && row.id == thread_id)
    }

    /// Selects a row alone: the thread's first row, or the given message's row.
    pub fn select(&self, account_id: AccountId, thread_id: &str, message_id: Option<&str>) {
        let position = self.rows.borrow().iter().position(|t| {
            t.account_id == account_id
                && t.id == thread_id
                && message_id.is_none_or(|m| t.message_id.as_deref() == Some(m))
        });
        if let Some(position) = position {
            // Restoring or advancing the selection is not a navigation gesture.
            self.navigation.borrow_mut().position = Some(position);
            self.selection.select_item(position as u32, true);
            self.bring(position);
        }
    }

    /// The position of the row with the keyboard focus, if it has one.
    fn focused_position(&self) -> Option<u32> {
        self.view
            .focus_child()?
            .first_child()
            .and_downcast::<ThreadRow>()?
            .position()
    }

    /// Selects the row in focus, which opens it, or keeps the selected
    /// one. Says whether a row is selected.
    pub fn open_focused(&self) -> bool {
        if let Some(position) = self.focused_position() {
            self.selection.select_item(position, true);
        }
        !self.selection.selection().is_empty()
    }

    /// Adds the row in focus to the selection, or takes it out.
    pub fn toggle_focused(&self) {
        let Some(position) = self.focused_position() else {
            return;
        };
        if self.selection.is_selected(position) {
            self.selection.unselect_item(position);
        } else {
            self.selection.select_item(position, false);
        }
    }

    /// Puts the keyboard focus back on the selected row, once the list is
    /// on screen again after a conversation stacked over it.
    pub fn focus_selected(&self) {
        let (view, chosen) = (self.view.downgrade(), self.selection.selection());
        if chosen.is_empty() {
            return;
        }
        glib::idle_add_local_once(move || {
            if let Some(view) = view.upgrade() {
                view.scroll_to(chosen.minimum(), gtk::ListScrollFlags::FOCUS, None);
            }
        });
    }

    pub fn unselect(&self) {
        self.muted.set(true);
        self.selection.unselect_all();
        *self.navigation.borrow_mut() = Navigation::default();
        self.muted.set(false);
    }

    pub fn select_all(&self) {
        self.selection.select_all();
    }

    /// Moves to the row `delta` away from the last selected one and opens it.
    pub fn step(&self, delta: i32) {
        let count = self.rows.borrow().len() as i64;
        if count == 0 {
            return;
        }
        let next = match self.positions().last() {
            None => 0,
            Some(&current) => (current as i64 + delta as i64).clamp(0, count - 1),
        };
        self.selection.select_item(next as u32, true);
        self.bring(next as usize);
    }

    /// The row to open once the selected rows leave, following navigation
    /// when requested and falling back to the other side at the list edge.
    pub fn neighbour_of_selected(&self, follow_direction: bool) -> Option<ThreadSummary> {
        let selected = self.selection.selection();
        if selected.is_empty() {
            return None;
        }
        let rows = self.rows.borrow();
        let at = neighbour(
            rows.len(),
            selected.minimum() as usize,
            selected.maximum() as usize,
            follow_direction && self.navigation.borrow().backwards,
        )?;
        rows.get(at).map(|row| (**row).clone())
    }

    /// Keeps only the rows `keep` accepts, leaving the rest selected as they
    /// were. Every row a person archives, deletes or moves leaves through
    /// here, so the rows below glide up into its place.
    pub fn retain(&self, keep: impl Fn(&ThreadSummary) -> bool) {
        let mut leaving = Vec::new();
        let rows: Vec<Row> = self
            .rows
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(at, row)| {
                let kept = keep(row);
                if !kept {
                    leaving.push(at);
                }
                kept.then(|| Rc::clone(row))
            })
            .collect();
        // Mail that was deleted or moved goes even when it was kept.
        self.kept.borrow_mut().forget_unless_in(&rows);
        let title = self.empty.title().to_string();
        let icon = self
            .empty
            .icon_name()
            .map(|i| i.to_string())
            .unwrap_or_default();
        self.put_rows(rows, &title, &icon, &leaving);
    }

    /// Keeps the selected row of `reading`, now read, in the list while an
    /// unread-only list would drop it, until the selection moves.
    pub fn keep_read(&self, reading: &Reading) {
        let selected = self.selected_keys();
        self.kept.borrow_mut().key = reading
            .original
            .iter()
            .map(|row| key(row))
            .find(|k| selected.contains(k));
    }

    /// The mailbox or its filter changed: nothing is kept any more.
    pub fn release_kept(&self) {
        *self.kept.borrow_mut() = Kept::default();
    }

    /// The selection moved off the kept row, so the list drops it if it
    /// no longer belongs.
    fn drop_kept_if_left(&self) {
        let Some(gone) = ({
            let kept = self.kept.borrow();
            let selected = self.selected_keys();
            kept.key
                .clone()
                .filter(|k| !selected.contains(k))
                .map(|k| (k, kept.restored))
        }) else {
            return;
        };
        *self.kept.borrow_mut() = Kept::default();
        if gone.1 {
            self.retain(|row| key(row) != gone.0);
        }
    }

    /// Runs `open` with a row that was double-clicked or activated with Enter.
    pub fn connect_open(&self, open: impl Fn(ThreadSummary) + 'static) {
        let rows = Rc::clone(&self.rows);
        self.view.connect_activate(move |_, position| {
            let row = rows
                .borrow()
                .get(position as usize)
                .map(|row| (**row).clone());
            if let Some(row) = row {
                open(row);
            }
        });
    }

    /// Asks `offers` which buttons a row shows under the pointer, and
    /// runs `press` with the row whose button was clicked.
    pub fn connect_row_buttons(
        &self,
        offers: impl Fn(&ThreadSummary) -> RowButtons + 'static,
        press: impl Fn(&ThreadSummary, RowButton) + 'static,
    ) {
        self.pointed.connect(offers, press);
    }

    /// The rows of the last drag.
    pub fn dragged(&self) -> Vec<Row> {
        self.dragged.borrow().clone()
    }

    pub fn open_search(&self) {
        self.search_bar.set_search_mode(true);
        self.search_entry.grab_focus();
    }

    pub fn close_search(&self) {
        // The Norvi search box never closes; leaving a search there
        // clears what was typed instead.
        if mailrs_client::packaging::BUILT_FOR == mailrs_client::packaging::Packaging::Norvi {
            self.search_entry.set_text("");
            return;
        }
        self.search_bar.set_search_mode(false);
    }

    pub fn search_open(&self) -> bool {
        // The Norvi search box is always there. It counts as open while it
        // holds a search, so Escape goes on to what lies behind it.
        if mailrs_client::packaging::BUILT_FOR == mailrs_client::packaging::Packaging::Norvi {
            return !self.search_entry.text().is_empty();
        }
        self.search_bar.is_search_mode()
    }

    /// Makes `model` what a right click on a row offers. The conversation
    /// view owns the menu and its wording, so a row menu and More Actions
    /// never drift apart.
    pub fn set_row_menu(&self, model: &gio::MenuModel) {
        self.row_popover.set_menu_model(Some(model));
    }
}

/// Opens `popover` under the pointer on a right click or long press of
/// `row`, or at the row's corner from the keyboard. A click outside the
/// selection takes the row it landed on first, so the menu acts on what
/// the pointer is over rather than on whatever was selected before.
///
/// The popover belongs to the list rather than to the row. Taking a new
/// row opens its conversation, the list redraws, and a row can lose its
/// place on screen while the menu is up, which would take a menu of its
/// own down with it.
fn context_menu(
    row: &ThreadRow,
    item: &gtk::ListItem,
    selection: &gtk::MultiSelection,
    popover: &gtk::PopoverMenu,
) {
    let show: OpenMenu = {
        let (popover, item, selection) = (popover.clone(), item.clone(), selection.clone());
        let row = row.downgrade();
        Rc::new(move |at: Option<(f64, f64)>| {
            let (Some(row), Some(list)) = (row.upgrade(), popover.parent()) else {
                return;
            };
            let position = item.position();
            if position != gtk::INVALID_LIST_POSITION && !selection.is_selected(position) {
                selection.select_item(position, true);
            }
            let (x, y) = at.unwrap_or((16.0, 16.0));
            let Some(point) = row.compute_point(&list, &graphene::Point::new(x as f32, y as f32))
            else {
                return;
            };
            let point = gdk::Rectangle::new(point.x() as i32, point.y() as i32, 1, 1);
            let _ = safe_popup_at(&popover, &point);
        })
    };
    let click = gtk::GestureClick::builder()
        .button(gdk::BUTTON_SECONDARY)
        .build();
    let open = Rc::clone(&show);
    click.connect_pressed(move |_, _, x, y| open(Some((x, y))));
    row.add_controller(click);
    let press = gtk::GestureLongPress::new();
    let open = Rc::clone(&show);
    press.connect_pressed(move |_, x, y| open(Some((x, y))));
    row.add_controller(press);
    row.set_menu(show);
}

/// Menu and Shift+F10 on the list, for the row with the focus. The focus
/// sits on the list item GTK wraps each row in, and the row is a child of
/// that item, so a key controller on the row would never see the key.
fn menu_keys() -> gtk::ShortcutController {
    let controller = gtk::ShortcutController::new();
    for keys in MENU_KEYS {
        let trigger = gtk::ShortcutTrigger::parse_string(keys);
        let action = gtk::CallbackAction::new(|list, _| {
            let opened = list
                .focus_child()
                .and_then(|item| item.first_child())
                .and_downcast::<ThreadRow>()
                .is_some_and(|row| row.open_menu());
            match opened {
                true => glib::Propagation::Stop,
                false => glib::Propagation::Proceed,
            }
        });
        controller.add_shortcut(gtk::Shortcut::new(trigger, Some(action)));
    }
    controller
}

/// Moves the focus to the open conversation's row when Tab brings it
/// into the list, or to the first row when none is open (`entry`). GTK
/// would go back to the row the focus last left, which a reload or a
/// selection made elsewhere can leave somewhere else. A press in the list
/// brings the focus in to the row under the pointer, so that way in is
/// left alone.
fn land_on_selection(view: &gtk::ListView, selection: &gtk::MultiSelection) {
    let pressed = Rc::new(Cell::new(false));
    let press = gtk::GestureClick::builder().button(0).build();
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    let held = Rc::clone(&pressed);
    press.connect_pressed(move |_, _, _, _| held.set(true));
    // A press on a row's button brings no focus in. One that does has by
    // the time this runs.
    let held = Rc::clone(&pressed);
    press.connect_end(move |_, _| {
        let held = Rc::clone(&held);
        glib::idle_add_local_once(move || held.set(false));
    });
    view.add_controller(press);
    let focus = gtk::EventControllerFocus::new();
    let held = Rc::clone(&pressed);
    focus.connect_leave(move |_| held.set(false));
    let (list, selection) = (view.downgrade(), selection.clone());
    focus.connect_enter(move |_| {
        if pressed.replace(false) {
            return;
        }
        // The move waits for GTK to finish the focus change under way.
        let (list, selection) = (list.clone(), selection.clone());
        glib::idle_add_local_once(move || {
            let Some(list) = list.upgrade() else { return };
            let Some(row) = list.focus_child() else {
                return;
            };
            let focused = row
                .first_child()
                .and_downcast::<ThreadRow>()
                .and_then(|row| row.position());
            let chosen = selection.selection();
            let first = (!chosen.is_empty()).then(|| chosen.minimum());
            let held = focused.is_some_and(|at| chosen.contains(at));
            if let Some(to) = entry::landing(selection.n_items(), focused, held, first) {
                list.scroll_to(to, gtk::ListScrollFlags::FOCUS, None);
            }
        });
    });
    view.add_controller(focus);
}

/// The positions of the rows whose keys are in `keys`, in order.
fn positions_of(rows: &[Row], keys: &HashSet<Key>) -> Vec<u32> {
    if keys.is_empty() {
        return Vec::new();
    }
    // Borrowed keys, so a row is looked up without copying its ids.
    let wanted: HashSet<(AccountId, &str, Option<&str>)> = keys
        .iter()
        .map(|(account_id, id, message_id)| (*account_id, id.as_str(), message_id.as_deref()))
        .collect();
    rows.iter()
        .enumerate()
        .filter(|(_, row)| {
            wanted.contains(&(row.account_id, row.id.as_str(), row.message_id.as_deref()))
        })
        .map(|(p, _)| p as u32)
        .collect()
}

/// Only movement between single rows establishes a direction. Extending a
/// selection or refreshing the list must not reverse the person's last move.
#[derive(Default)]
struct Navigation {
    position: Option<usize>,
    backwards: bool,
}

impl Navigation {
    fn selected(&mut self, position: Option<usize>) {
        if let (Some(before), Some(after)) = (self.position, position)
            && before != after
        {
            self.backwards = after < before;
        }
        self.position = position;
    }
}

/// Chooses a row outside the removed range, preferring the navigation direction.
fn neighbour(len: usize, first: usize, last: usize, backwards: bool) -> Option<usize> {
    let before = first.checked_sub(1);
    let after = (last + 1 < len).then_some(last + 1);
    if backwards {
        before.or(after)
    } else {
        after.or(before)
    }
}

/// Whether the list header shows `subtitle`: the layout has room, it says
/// something, and it is not the query of a search whose entry is open
/// (`searching` holds the entry's text then).
fn subtitle_shows(room: bool, subtitle: &str, searching: Option<&str>) -> bool {
    room && !subtitle.is_empty() && searching.is_none_or(|query| query.trim() != subtitle.trim())
}

#[cfg(test)]
pub(crate) mod checks {
    use super::*;

    /// An open list on a quiet window asks the frame clock for nothing, so
    /// the app does not wake at every frame while nobody uses it.
    fn an_idle_list_does_not_wake_the_frame_clock() {
        let list = ThreadList::new(|_| {}, |_| {});
        let window = gtk::Window::builder()
            .default_width(400)
            .default_height(500)
            .child(&list.page)
            .build();
        window.present();
        let context = glib::MainContext::default();
        let spin = |millis: u64| {
            let end = std::time::Instant::now() + std::time::Duration::from_millis(millis);
            while std::time::Instant::now() < end {
                while context.iteration(false) {}
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        spin(700);
        let clock = window
            .frame_clock()
            .expect("a presented window has a clock");
        let frames = Rc::new(Cell::new(0));
        let counted = Rc::clone(&frames);
        let handler = clock.connect_update(move |_| counted.set(counted.get() + 1));
        spin(1000);
        clock.disconnect(handler);
        assert!(
            frames.get() < 10,
            "an idle list ran {} frames in a second",
            frames.get()
        );
        window.close();
    }

    pub(crate) fn run() {
        an_idle_list_does_not_wake_the_frame_clock();
        super::pointed::checks::a_double_click_trashes_one_row();
        super::pull::checks::run();
        crate::ui::thread_row::check_appearance();
        filters::check();
        let list = ThreadList::new(|_| {}, |_| {});
        if mailrs_client::packaging::BUILT_FOR == mailrs_client::packaging::Packaging::Norvi {
            let parent = list
                .search_entry
                .parent()
                .expect("the search is in the header");
            list.search_entry.set_text("from:ann");
            for _ in 0..2 {
                list.set_narrow(true);
                list.set_narrow(false);
                assert_eq!(list.search_entry.parent(), Some(parent.clone()));
                assert_eq!(list.search_entry.text(), "from:ann");
            }
            assert!(list.search_open());
            list.close_search();
            assert!(!list.search_open());
            assert!(list.search_entry.text().is_empty());
            assert!(list.search_entry.is_visible());
            list.set_title("All Inboxes", "32 unread");
            assert!(
                list.categories_slot.height_request() <= 0,
                "the header keeps no room for a subtitle it does not show"
            );
        }
        let calls = Rc::new(Cell::new(0));
        let clicked = Rc::clone(&calls);
        list.connect_more(move || clicked.set(clicked.get() + 1));
        assert!(!list.more.is_visible());
        list.show_more(true);
        assert!(list.more.is_visible());
        assert_eq!(list.more.label().as_deref(), Some(gettext("More").as_str()));
        list.more.emit_clicked();
        assert_eq!(calls.get(), 1);
        let row = ThreadSummary {
            account_id: 1,
            id: "plans".into(),
            preview_message_id: Some("matching-message".into()),
            from: "Ann".into(),
            subject: "Project plans".into(),
            snippet: "The updated plans are ready.".into(),
            last_message_at: mailrs_sync::now_millis(),
            message_count: 25,
            unread: true,
            ..Default::default()
        };
        list.set_title("Work / Clients", "");
        list.set_rows(
            vec![Rc::new(row.clone())],
            "No Mail",
            "mail-unread-symbolic",
        );
        list.selection.select_item(0, false);
        let mut empty = row.clone();
        empty.snippet.clear();
        list.set_rows(vec![Rc::new(empty)], "No Mail", "mail-unread-symbolic");
        list.preview_arrived(&mailrs_domain::Target::for_preview(&row), "Fetched preview");
        assert_eq!(list.rows.borrow()[0].snippet, "Fetched preview");
        assert!(list.selection.is_selected(0));
        assert_eq!(
            list.store
                .item(0)
                .unwrap()
                .downcast::<glib::BoxedAnyObject>()
                .unwrap()
                .borrow::<Row>()
                .snippet,
            "Fetched preview"
        );

        list.selection.select_item(0, false);
        list.set_rows(
            vec![Rc::new(ThreadSummary {
                message_count: 50,
                ..row
            })],
            "No Mail",
            "mail-unread-symbolic",
        );
        assert!(list.selection.is_selected(0));
        if let Some(directory) = std::env::var_os("PENGUIN_MAIL_TEST_LIST_SHOTS") {
            save_shots(&list, std::path::Path::new(&directory));
        }
        list.unselect();
        list.set_rows(
            (0..5)
                .map(|n| {
                    Rc::new(ThreadSummary {
                        account_id: 1,
                        id: n.to_string(),
                        ..Default::default()
                    })
                })
                .collect(),
            "No Mail",
            "mail-unread-symbolic",
        );
        assert!(list.neighbour_of_selected(true).is_none());
        list.select(1, "4", None);
        list.step(-1);
        assert_eq!(list.neighbour_of_selected(true).unwrap().id, "2");
        assert_eq!(list.neighbour_of_selected(false).unwrap().id, "4");
        // Advancing after a deletion and refreshing the list preserve the gesture.
        list.select(1, "2", None);
        list.retain(|row| row.id != "3");
        assert_eq!(list.neighbour_of_selected(true).unwrap().id, "1");
        list.select(1, "1", None);
        list.retain(|row| row.id != "2");
        assert_eq!(list.neighbour_of_selected(true).unwrap().id, "0");
        // A refresh moves the selected row without inventing a navigation gesture.
        list.retain(|row| row.id != "0");
        assert!(list.navigation.borrow().backwards);
        assert_eq!(list.navigation.borrow().position, Some(0));
        assert_eq!(list.neighbour_of_selected(true).unwrap().id, "4");
        list.select(1, "4", None);
        assert!(
            list.navigation.borrow().backwards,
            "edge fallback keeps direction"
        );
        list.unselect();
        list.select(1, "1", None);
        assert!(
            !list.navigation.borrow().backwards,
            "a new mailbox starts down"
        );
        list.show_loading();
        assert!(!list.more.is_visible());
        // Dates are drawn against a day; the list must notice the day move.
        // The days are fixed, so the result does not depend on when this runs.
        let today = chrono::NaiveDate::from_ymd_opt(2026, 3, 10).unwrap();
        list.day.set(today);
        assert!(
            !list.roll_day(today),
            "a list does not redraw for its own day"
        );
        let tomorrow = today + chrono::Duration::days(1);
        assert!(
            list.roll_day(tomorrow),
            "a day that passed must redraw the dates"
        );
        assert!(list.roll_day(today), "and so must a clock moved backwards");
        assert!(!list.roll_day(today), "but only once per day");
        let description = "<a href=\"file:///\">x</a> & y";
        list.set_empty_description(description);
        assert!(
            crate::ui::preferences::dialog::descendants(list.empty.upcast_ref())
                .iter()
                .filter_map(|widget| widget.downcast_ref::<gtk::Label>())
                .any(|label| label.text() == description),
            "the empty list shows its description as written"
        );
        motion_checks();
        long_list_checks();
    }

    /// GTK keeps widgets for some two hundred rows. In a longer list a
    /// removal brings a row into reach, and GTK makes and binds its widget
    /// inside the splice, with the motion already set.
    fn long_list_checks() {
        let settings = gtk::Settings::default().expect("the checks have a display");
        let animated = settings.is_gtk_enable_animations();
        settings.set_gtk_enable_animations(true);
        let list = ThreadList::new(|_| {}, |_| {});
        let weak = Rc::downgrade(&list);
        list.connect_row_buttons(
            |_| RowButtons {
                trash: true,
                flag: true,
            },
            move |row, _| {
                if let Some(list) = weak.upgrade() {
                    list.retain(|kept| kept.id != row.id);
                }
            },
        );
        let navigation = adw::NavigationView::new();
        navigation.add(&list.page);
        let window = adw::Window::builder()
            .default_width(390)
            .default_height(640)
            .content(&navigation)
            .build();
        window.present();
        let rows: Vec<Row> = (0..600)
            .map(|n| {
                Rc::new(ThreadSummary {
                    account_id: 1,
                    id: n.to_string(),
                    from: "Ann".into(),
                    subject: format!("Plans {n}"),
                    ..Default::default()
                })
            })
            .collect();
        list.set_rows(rows, "No Mail", "mail-unread-symbolic");
        assert!(
            spin_until(|| tiles(&list).get(4).is_some_and(|(_, y, _)| *y > 0.0)),
            "the rows reach the screen"
        );
        spin_frames(&list, 2);
        let live = || {
            let made = list.made.borrow();
            made.iter().filter(|row| row.upgrade().is_some()).count()
        };
        let made = live();
        assert!(made < 600, "GTK keeps a widget for every row: {made}");
        let first = list
            .made
            .borrow()
            .iter()
            .filter_map(|row| row.upgrade())
            .find(|row| id_of(row) == "0")
            .expect("the first row is bound");
        let face = crate::ui::preferences::dialog::descendants(first.upcast_ref())
            .into_iter()
            .find_map(|widget| widget.downcast::<adw::Avatar>().ok())
            .expect("the bound row has an avatar");
        assert!(face.is_visible(), "initials show before contacts load");
        list.set_photos(Rc::new(ContactPhotos::new()));
        assert!(
            face.is_visible(),
            "an empty address book still shows initials"
        );
        let dress = |avatar| {
            list.set_appearance(
                PreviewLines::Two,
                ListDensity::Comfortable,
                true,
                false,
                avatar,
                false,
            );
        };
        dress(Some(AvatarLayout::Inline));
        assert_eq!(face.size(), 24);
        dress(None);
        assert!(!face.is_visible());
        dress(Some(AvatarLayout::PortraitColumn));
        assert_eq!(face.size(), 34);
        // `amend` draws the row again where it stands. A company the app
        // knows wears its mark, but never in Junk, where anyone can say
        // they are that company.
        let core = mailrs_client::core::Core::open(true).expect("isolated demo core");
        list.set_company_logos(SenderLogos::new(std::path::PathBuf::new(), core, false));
        let marked = |junk| {
            list.amend(
                |row| row.id == "0",
                |row| {
                    row.from_email = "notifications@github.com".into();
                    row.junk = junk;
                },
            );
            face.custom_image().is_some()
        };
        assert!(marked(false), "a company the app knows shows its mark");
        assert!(!marked(true), "mail in Junk shows initials");
        assert!(marked(false));
        drop(first);
        drop(face);

        list.retain(|row| row.id != "1");
        spin_frames(&list, 3);
        assert_eq!(live(), made, "a row made while rows glide keeps its widget");

        // A row's own Trash button takes the row out inside its click.
        let third = list
            .made
            .borrow()
            .iter()
            .filter_map(|row| row.upgrade())
            .find(|row| id_of(row) == "3")
            .expect("row 3 has a widget");
        third.buttons().0.emit_clicked();
        drop(third);
        assert!(!ids(&list).contains(&"3".to_string()), "the row is gone");
        spin_frames(&list, 3);
        assert_eq!(live(), made, "the row made in its place keeps its widget");
        assert!(spin_until(|| list.motion.borrow().idle()), "the gaps close");

        // Another mailbox's rows take new tiles and free the old ones,
        // which the list forgets rather than walking on every glide frame.
        for mailbox in ["Work", "Home"] {
            let other: Vec<Row> = (0..600)
                .map(|n| {
                    Rc::new(ThreadSummary {
                        account_id: 1,
                        id: format!("{mailbox} {n}"),
                        ..Default::default()
                    })
                })
                .collect();
            list.set_rows(other, "No Mail", "mail-unread-symbolic");
            spin_frames(&list, 2);
        }
        assert_eq!(
            list.made.borrow().len(),
            live(),
            "the list holds only the rows it still shows"
        );
        window.close();
        settings.set_gtk_enable_animations(animated);
    }

    /// Rows a person removes glide out (`motion`), and nothing else moves.
    fn motion_checks() {
        let settings = gtk::Settings::default().expect("the checks have a display");
        let animated = settings.is_gtk_enable_animations();
        settings.set_gtk_enable_animations(true);
        let list = ThreadList::new(|_| {}, |_| {});
        let navigation = adw::NavigationView::new();
        navigation.add(&list.page);
        let window = adw::Window::builder()
            .default_width(390)
            .default_height(640)
            .content(&navigation)
            .build();
        window.present();
        let rows: Vec<Row> = (0..40)
            .map(|n| {
                Rc::new(ThreadSummary {
                    account_id: 1,
                    id: n.to_string(),
                    from: "Ann".into(),
                    subject: format!("Plans {n}"),
                    ..Default::default()
                })
            })
            .collect();
        let asked: Rc<RefCell<Vec<Vec<mailrs_domain::Target>>>> = Rc::default();
        let asking = Rc::clone(&asked);
        list.connect_previews(move |targets| asking.borrow_mut().push(targets));
        list.set_rows(rows, "No Mail", "mail-unread-symbolic");
        assert!(list.motion.borrow().idle(), "a first load lands still");
        // Rows map before their first layout, with no place yet.
        assert!(
            spin_until(|| tiles(&list).get(4).is_some_and(|(_, y, _)| *y > 0.0)),
            "the rows reach the screen"
        );
        assert!(
            spin_until(|| asked.borrow().last().is_some_and(|targets| {
                targets.contains(&mailrs_domain::Target::thread(1, "0"))
            })),
            "the rows that land ask for their previews: {:?}",
            asked.borrow().last()
        );
        spin_frames(&list, 2);
        // The gaps lean on list item margins and on drawing outside the
        // tile, seen to work on GTK 4.22 only; before it the rows land still.
        if gtk::minor_version() < 22 {
            list.retain(|row| row.id != "1");
            assert!(list.motion.borrow().idle());
            window.close();
            settings.set_gtk_enable_animations(animated);
            return;
        }

        let before = tiles(&list);
        list.retain(|row| row.id != "1");
        assert!(
            !ids(&list).contains(&"1".to_string()),
            "the store changes at once"
        );
        assert!(
            gaps(&list).iter().any(|(id, gap)| id == "2" && *gap > 0),
            "the row under the one that left keeps its space: {:?}, rows {before:?}, motion on {}",
            gaps(&list),
            crate::ui::animations_on()
        );
        assert!(!list.motion.borrow().idle());
        assert!(
            spin_until(|| list.motion.borrow().idle() && gaps(&list).is_empty()),
            "the gap closes: {:?}",
            gaps(&list)
        );

        // Rapid triage: the second removal folds the first gap into its own.
        list.retain(|row| row.id != "2");
        list.retain(|row| row.id != "3");
        let open = gaps(&list);
        assert_eq!(open.len(), 1, "one gap is open: {open:?}");
        assert_eq!(open[0].0, "4");
        assert!(spin_until(
            || list.motion.borrow().idle() && gaps(&list).is_empty()
        ));

        // A row the top edge cuts off leaves at once, as it always did:
        // a gap there would scroll the rows on screen. Scrolled straight
        // from the top, GTK anchors the list on the row at the edge and the
        // next row takes its place, motion or not; scrolled from anywhere
        // else, as a wheel does, it keeps the rows on screen where they are.
        let adjustment = list.scroller.vadjustment();
        let (_, y, height) = tiles(&list)[3].clone();
        let cut_off = f64::from(y + height / 2.0);
        adjustment.set_value(cut_off + 30.0);
        spin_frames(&list, 2);
        adjustment.set_value(cut_off);
        spin_frames(&list, 3);
        let shown = tiles(&list);
        let cut = shown
            .iter()
            .find(|(_, y, height)| *y < 0.0 && y + height > 0.0)
            .expect("a row is cut off at the top")
            .0
            .clone();
        let (first, top, _) = shown
            .iter()
            .find(|(_, y, _)| *y >= 0.0)
            .expect("a row shows whole")
            .clone();
        list.retain(|row| row.id != cut);
        assert!(gaps(&list).is_empty());
        assert!(list.motion.borrow().idle());
        spin_frames(&list, 3);
        assert!(gaps(&list).is_empty());
        let now = tiles(&list)
            .into_iter()
            .find(|(id, _, _)| *id == first)
            .expect("the first whole row stays on screen")
            .1;
        assert!(
            (now - top).abs() < 1.0,
            "row {first} moved from {top} to {now}"
        );

        // The same however the person scrolled there and however the rows
        // go. GTK cuts its scroll position to a whole pixel.
        let all = list.rows.borrow().clone();
        // Puts every row back and scrolls by `steps`. Returns the rows on
        // screen and which of them is the first whole one.
        let scrolled = |steps: &[f64]| {
            list.set_rows(all.clone(), "No Mail", "mail-unread-symbolic");
            for value in [&[0.0], steps].concat() {
                adjustment.set_value(value);
                spin_frames(&list, 2);
            }
            let shown = tiles(&list);
            let first = shown.iter().position(|(_, y, _)| *y >= 0.0);
            (shown, first.expect("a row shows whole"))
        };
        // Where a row starts and ends once nothing moves any more.
        let settled = |id: &str| {
            assert!(spin_until(|| list.motion.borrow().idle()));
            spin_frames(&list, 3);
            let shown = tiles(&list);
            let row = shown.into_iter().find(|(row, _, _)| row == id);
            row.map(|(_, y, height)| (y, y + height))
        };
        let stands = |id: &str, place: f32, when: &str| {
            let now = settled(id);
            assert!(
                now.is_some_and(|(top, _)| (top - place).abs() <= 1.0),
                "{when}: row {id} belongs at {place}, it is at {now:?}"
            );
        };
        let whole = |id: &str, when: &str| {
            let (now, page) = (settled(id), adjustment.page_size() as f32);
            assert!(
                now.is_some_and(|(top, bottom)| top >= -1.0 && bottom <= page + 1.0),
                "{when}: row {id} is out of view, at {now:?}"
            );
        };
        for steps in [&[300.0][..], &[600.0, 400.0, 300.0], &[330.0, 300.0]] {
            let (shown, at) = scrolled(steps);
            let leaving = [at - 1, at + 2, at + 3].map(|at| shown[at].0.clone());
            list.retain(|row| !leaving.contains(&row.id));
            stands(&shown[at].0, shown[at].1, "rows above and below leave");

            let (shown, at) = scrolled(steps);
            let first = all.iter().position(|row| row.id == shown[at].0);
            let first = first.expect("the row is listed");
            let listed = all
                .iter()
                .enumerate()
                .filter(|(at, _)| !(first - 3..first).contains(at))
                .map(|(_, row)| {
                    Rc::new(ThreadSummary {
                        unread: true,
                        ..(**row).clone()
                    })
                })
                .collect();
            list.set_rows(listed, "No Mail", "mail-unread-symbolic");
            stands(&shown[at].0, shown[at].1, "a listing changed every row");
            let made = list.made.borrow().clone();
            let mut drawn = made.iter().filter_map(|row| row.upgrade());
            assert!(
                drawn.all(|row| !row.is_mapped() || row.has_css_class("unread")),
                "a row that changed is not drawn again"
            );

            // The next row comes up under the pointer, not the one above.
            let (shown, at) = scrolled(steps);
            list.retain(|row| row.id != shown[at].0);
            assert_eq!(gaps(&list)[0].0, shown[at + 1].0);
            stands(&shown[at + 1].0, shown[at].1, "the first whole row leaves");
            stands(&shown[at - 1].0, shown[at - 1].1, "the row above it");
        }
        // The window selects the row to open next before the open one goes.
        let (shown, at) = scrolled(&[600.0, 300.0]);
        list.select(1, &shown[at + 3].0, None);
        list.retain(|row| row.id != shown[at + 2].0);
        stands(&shown[at + 3].0, shown[at + 2].1, "the open row leaves");
        stands(&shown[at + 1].0, shown[at + 1].1, "the row above it");
        let (shown, at) = scrolled(&[600.0, 300.0]);
        list.select(1, &shown[at - 1].0, None);
        list.retain(|row| row.id != shown[at].0);
        whole(&shown[at - 1].0, "the next row was cut off at the top");
        scrolled(&[600.0]);
        list.select(1, &all[1].id, None);
        list.retain(|row| row.id != all[0].id);
        whole(&all[1].id, "the open row had been scrolled away");
        list.unselect();
        // Back at the top, the first row's gap closes upward as well.
        let (shown, at) = scrolled(&[300.0, 0.0]);
        list.retain(|row| row.id != shown[at].0);
        spin_frames(&list, 1);
        assert!(adjustment.value() <= 0.5, "the list left its top");
        stands(&shown[at + 1].0, shown[at].1, "the first row leaves");
        scrolled(&[]);

        // A listing that lands while rows glide ends the glide at once,
        // unless it changes nothing.
        let leaving = tiles(&list)[1].0.clone();
        list.retain(|row| row.id != leaving);
        assert!(!list.motion.borrow().idle());
        let same = list.rows.borrow().clone();
        list.set_rows(same, "No Mail", "mail-unread-symbolic");
        assert!(
            !list.motion.borrow().idle(),
            "an equal listing lets it glide"
        );
        let fewer: Vec<Row> = list
            .rows
            .borrow()
            .iter()
            .filter(|row| row.id != "30")
            .cloned()
            .collect();
        list.set_rows(fewer, "No Mail", "mail-unread-symbolic");
        assert!(list.motion.borrow().idle());
        assert!(gaps(&list).is_empty(), "{:?}", gaps(&list));
        spin_frames(&list, 2);

        // The desktop's settings stop the motion.
        settings.set_gtk_enable_animations(false);
        assert!(!crate::ui::animations_on());
        let leaving = tiles(&list)[1].0.clone();
        let seen = asked.borrow().len();
        list.retain(|row| row.id != leaving);
        assert!(list.motion.borrow().idle());
        assert!(gaps(&list).is_empty());

        // A change asks which rows need previews; then, with nothing
        // changing, the list falls quiet. It used to ask every 250 ms. A busy
        // machine can lay the change out after the ask, which asks once more.
        assert!(spin_until(|| asked.borrow().len() > seen), "a change asks");
        let quiet = || {
            let before = asked.borrow().len();
            let wait = glib::MainLoop::new(None, false);
            let done = wait.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                done.quit()
            });
            wait.run();
            asked.borrow().len() == before
        };
        assert!(
            (0..3).any(|_| quiet()),
            "nothing changes, yet the list goes on asking"
        );
        settings.set_gtk_enable_animations(true);
        const REDUCED: &str = "gtk-interface-reduced-motion";
        if let Some(reduced) = settings.find_property(REDUCED)
            && let Some(reduce) = glib::EnumClass::with_type(reduced.value_type())
                .and_then(|class| class.to_value_by_nick("reduce"))
        {
            let before = settings.property_value(REDUCED);
            settings.set_property_from_value(REDUCED, &reduce);
            assert!(!crate::ui::animations_on());
            spin_frames(&list, 2);
            let leaving = tiles(&list)[1].0.clone();
            list.retain(|row| row.id != leaving);
            assert!(list.motion.borrow().idle());
            assert!(gaps(&list).is_empty());
            settings.set_property_from_value(REDUCED, &before);
        }
        assert!(crate::ui::animations_on());
        window.close();
        settings.set_gtk_enable_animations(animated);
    }

    /// The thread ids in the list's store, in order.
    fn ids(list: &ThreadList) -> Vec<String> {
        (0..list.store.n_items())
            .filter_map(|at| list.store.item(at).and_downcast::<glib::BoxedAnyObject>())
            .map(|object| object.borrow::<Row>().id.clone())
            .collect()
    }

    /// The thread id a row widget shows, empty for none.
    fn id_of(row: &ThreadRow) -> String {
        row.item()
            .and_then(|item| item.item())
            .and_downcast::<glib::BoxedAnyObject>()
            .map(|object| object.borrow::<Row>().id.clone())
            .unwrap_or_default()
    }

    /// Every tile holding a gap open, by the thread id its row shows.
    fn gaps(list: &ThreadList) -> Vec<(String, i32)> {
        list.made
            .borrow()
            .iter()
            .filter_map(|row| row.upgrade())
            .filter_map(|row| {
                let gap = row.parent()?.margin_top();
                (gap > 0).then(|| (id_of(&row), gap))
            })
            .collect()
    }

    /// The rows on screen from the top: thread id, and the tile's top and
    /// height in the list.
    fn tiles(list: &ThreadList) -> Vec<(String, f32, f32)> {
        let mut tiles: Vec<(String, f32, f32)> = list
            .made
            .borrow()
            .iter()
            .filter_map(|row| row.upgrade())
            .filter(|row| row.is_mapped())
            .filter_map(|row| {
                let bounds = row.parent()?.compute_bounds(&list.view)?;
                Some((id_of(&row), bounds.y(), bounds.height()))
            })
            .collect();
        tiles.sort_by(|a, b| a.1.total_cmp(&b.1));
        tiles
    }

    /// Runs the main loop until `done` holds, for at most two seconds, and
    /// says whether it did.
    fn spin_until(done: impl Fn() -> bool) -> bool {
        let context = glib::MainContext::default();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !done() {
            if std::time::Instant::now() >= end {
                return false;
            }
            while context.iteration(false) {}
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        true
    }

    /// Runs the main loop until the list has drawn `frames` more frames, so
    /// a change has been laid out. A tick asks for each next frame, which
    /// one redraw alone would not.
    fn spin_frames(list: &ThreadList, frames: u32) {
        let ticks = Rc::new(Cell::new(0));
        let count = Rc::clone(&ticks);
        let tick = list.view.add_tick_callback(move |_, _| {
            count.set(count.get() + 1);
            glib::ControlFlow::Continue
        });
        assert!(spin_until(|| ticks.get() > frames), "the list draws");
        tick.remove();
    }

    fn save_shots(list: &ThreadList, directory: &std::path::Path) {
        std::fs::create_dir_all(directory).unwrap();
        let navigation = adw::NavigationView::new();
        navigation.add(&list.page);
        let window = adw::Window::builder()
            .default_width(390)
            .default_height(640)
            .content(&navigation)
            .build();
        let style = adw::StyleManager::default();
        let previous = style.color_scheme();
        window.present();
        for (name, scheme) in [
            ("light", adw::ColorScheme::ForceLight),
            ("dark", adw::ColorScheme::ForceDark),
        ] {
            style.set_color_scheme(scheme);
            let wait = glib::MainLoop::new(None, false);
            let done = wait.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                done.quit()
            });
            wait.run();
            let paintable = gtk::WidgetPaintable::new(Some(&window));
            let snapshot = gtk::Snapshot::new();
            paintable.snapshot(
                &snapshot,
                f64::from(window.width()),
                f64::from(window.height()),
            );
            let texture = window
                .renderer()
                .unwrap()
                .render_texture(snapshot.to_node().unwrap(), None);
            texture
                .save_to_png(directory.join(format!("folder-more-{name}.png")))
                .unwrap();
        }
        window.close();
        style.set_color_scheme(previous);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> Row {
        Rc::new(ThreadSummary {
            account_id: 1,
            id: id.into(),
            ..ThreadSummary::default()
        })
    }

    fn unread_row(id: &str) -> Row {
        Rc::new(ThreadSummary {
            unread: true,
            ..(*row(id)).clone()
        })
    }

    fn keys(ids: &[&str]) -> HashSet<Key> {
        ids.iter().map(|id| key(&row(id))).collect()
    }

    fn ids(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn a_message_read_while_selected_stays_in_the_list() {
        let old = vec![unread_row("a"), unread_row("b")];
        let kept = key(&old[0]);
        let (rows, restored) = with_kept(
            vec![Rc::clone(&old[1])],
            &old,
            Some(&kept),
            &keys(&["a"]),
            Default::default(),
        );
        assert!(restored);
        assert_eq!(ids(&rows).len(), 2);
        assert!(rows.iter().all(|r| r.id != "a" || !r.unread));
    }

    #[test]
    fn a_message_read_goes_once_the_selection_moves() {
        let old = vec![unread_row("a"), unread_row("b")];
        let kept = key(&old[0]);
        let (rows, restored) = with_kept(
            vec![Rc::clone(&old[1])],
            &old,
            Some(&kept),
            &keys(&["b"]),
            Default::default(),
        );
        assert!(!restored);
        assert_eq!(ids(&rows), ["b"]);
    }

    #[test]
    fn a_message_that_matches_still_is_not_added_twice() {
        let old = vec![unread_row("a")];
        let kept = key(&old[0]);
        let (rows, restored) = with_kept(
            old.clone(),
            &old,
            Some(&kept),
            &keys(&["a"]),
            Default::default(),
        );
        assert!(!restored);
        assert_eq!(ids(&rows), ["a"]);
    }

    #[test]
    fn a_kept_message_that_is_deleted_goes_at_once() {
        let a = unread_row("a");
        let mut kept = Kept {
            key: Some(key(&a)),
            restored: true,
        };
        kept.forget_unless_in(&[unread_row("b")]);
        assert!(kept.key.is_none());
        let (rows, restored) = with_kept(
            vec![unread_row("b")],
            &[a, unread_row("b")],
            kept.key.as_ref(),
            &keys(&["a"]),
            Default::default(),
        );
        assert!(!restored);
        assert_eq!(ids(&rows), ["b"]);
    }

    #[test]
    fn nothing_is_kept_when_no_message_was_read() {
        let old = vec![unread_row("a")];
        let (rows, restored) = with_kept(Vec::new(), &old, None, &keys(&["a"]), Default::default());
        assert!(!restored);
        assert!(rows.is_empty());
    }

    #[test]
    fn a_pending_read_only_clears_the_dot_for_mail_it_covers() {
        let grouped = ThreadSummary {
            account_id: 1,
            id: "t".into(),
            unread: true,
            ..ThreadSummary::default()
        };
        let flat = ThreadSummary {
            message_id: Some("m".into()),
            ..grouped.clone()
        };
        let whole = Target::thread(1, "t");
        let one = Target::from_row(&flat);
        assert!(reads_row(&whole, &grouped));
        assert!(reads_row(&whole, &flat));
        assert!(reads_row(&one, &flat));
        assert!(!reads_row(&one, &grouped));
        assert!(!reads_row(&Target::thread(2, "t"), &grouped));
    }

    #[test]
    fn a_selection_finds_its_rows_again_after_the_list_changes() {
        let rows: Vec<Row> = ["a", "b", "c", "d"].into_iter().map(row).collect();
        let keys: HashSet<Key> = [key(&rows[3]), key(&rows[1]), (1, "gone".into(), None)]
            .into_iter()
            .collect();
        assert_eq!(positions_of(&rows, &keys), [1, 3]);
        assert!(positions_of(&rows, &HashSet::new()).is_empty());
    }

    #[test]
    fn fifteen_thousand_selected_rows_come_back_in_one_pass() {
        let rows: Vec<Row> = (0..15_000).map(|n| row(&format!("t{n}"))).collect();
        let keys: HashSet<Key> = rows[200..].iter().map(|r| key(r)).collect();
        let found = positions_of(&rows, &keys);
        assert_eq!(found.len(), 14_800);
        assert_eq!(found.first(), Some(&200));
    }

    #[test]
    fn the_next_row_opens_after_the_selection_or_else_the_one_before() {
        assert_eq!(neighbour(5, 1, 2, false), Some(3));
        assert_eq!(neighbour(5, 3, 4, false), Some(2));
        assert_eq!(neighbour(5, 0, 4, false), None);
        assert_eq!(neighbour(1, 0, 0, false), None);
    }

    #[test]
    fn moving_up_prefers_the_row_before_and_falls_back_at_the_top() {
        assert_eq!(neighbour(5, 2, 3, true), Some(1));
        assert_eq!(neighbour(5, 0, 1, true), Some(2));
        assert_eq!(neighbour(5, 0, 4, true), None);
        assert_eq!(neighbour(1, 0, 0, true), None);
    }

    #[test]
    fn navigation_tracks_moves_but_not_reselection_or_multiple_rows() {
        let mut navigation = Navigation::default();
        navigation.selected(Some(4));
        assert!(!navigation.backwards);
        navigation.selected(Some(3));
        assert!(navigation.backwards);
        navigation.selected(Some(3));
        assert!(navigation.backwards);
        navigation.selected(None);
        navigation.selected(Some(4));
        assert!(navigation.backwards);
        navigation.selected(Some(5));
        assert!(!navigation.backwards);
    }

    #[test]
    fn a_search_does_not_repeat_its_query_under_the_title() {
        assert!(!super::subtitle_shows(true, "hike", Some("hike ")));
        assert!(super::subtitle_shows(true, "hike", None));
        assert!(super::subtitle_shows(true, "19 unread", Some("hike")));
        assert!(!super::subtitle_shows(false, "19 unread", None));
        assert!(!super::subtitle_shows(true, "", None));
    }
}
