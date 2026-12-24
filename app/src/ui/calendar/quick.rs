//! `Quick`, the popover a drag across empty time or N opens, which makes
//! an event without the editor. Its header names the entry's type, which
//! a menu changes where the calendar takes more than events, and the time
//! it runs; under it the title takes the cursor. Three tabs follow:
//! Details holds the date and times, all day and the repeat, the place,
//! the account's own video call and the notes; People the guests, what
//! their calendars say about the time, and the next start that suits
//! everyone; Options how the time shows, the reminder, the zone, privacy,
//! the colour, and a file to attach, which the editor takes. Last come
//! the calendar it goes on, More Details for the editor, and Save. Enter
//! in the title saves.
//!
//! It shows a [`Draft`] and changes it only through the draft's setters,
//! as the editor does, so the rules live in `draft.rs` and More Details
//! opens the editor on everything set here.
//!
//! One popover serves the whole view, parented to the calendar's card
//! the way the event popover is (`popover.rs`'s own doc comment): a
//! reload or a carousel step can destroy the block or the day cell
//! `show` last pointed at, but never the card. `show` repositions and
//! refills the one popover rather than building a new one each time.
//!
//! Every handler closes over `Rc::downgrade` of the popover: the widget
//! tree holds the handlers, and a strong reference back into a tree the
//! `Quick` owns would keep both alive for good.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use chrono::{NaiveDate, NaiveTime, Timelike};
use chrono_tz::{TZ_VARIANTS, Tz};
use gtk::{gdk, glib, graphene};
use mailrs_domain::calendar::repeat::Repeat;
use mailrs_domain::calendar::{BusySpan, Calendar, Reminder, ReminderMethod};
use mailrs_domain::translate::{fill, gettext};
use mailrs_domain::{AccountId, EpochMillis, Provider};
use mailrs_sync::Offers;

use super::colour_pick::ColourPick;
use super::draft::{self, Availability, Draft, Meeting, OwnCalls, TypeChoice};
use super::editor;
use super::free_busy::{
    SUGGESTION_STEP, Suggestion, days_covered, last_day, mark, mark_words, suggestion,
};
use super::tint;
use crate::ui::autocomplete::{self, Contacts};
use crate::ui::name;
use crate::ui::safe_popover::{PopoverResult, safe_popup};
use mailrs_client::calendar_layout as layout;
use mailrs_client::calendar_words::{self as words, REMINDER_CHOICES};

pub use super::free_busy::Schedules;

/// Marks a span on the grid, or clears the mark with `None`.
pub type Ghost = dyn Fn(Option<(EpochMillis, EpochMillis)>);

/// The account free/busy asks through, the first and last day it
/// covers, and the span from the first day's midnight to the midnight
/// after the last.
type Covered = (AccountId, (NaiveDate, NaiveDate), EpochMillis, EpochMillis);

/// What More Details opens the editor for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum More {
    /// The editor on the draft.
    Details,
    /// The editor on the draft, with its file chooser open.
    Attach,
}

/// Everything one opening of the popover works from.
pub struct Setup {
    /// The new event on the calendar it starts on, from the slot.
    pub draft: Draft,
    /// The calendars it can go on, as `(account, address, calendar)`.
    pub choices: Vec<(AccountId, String, Calendar)>,
    /// Which of `choices` the draft is on.
    pub current: usize,
    /// What each choice's account keeps, in the order of `choices`.
    pub offers: Vec<Offers>,
    pub providers: Vec<Option<Provider>>,
    /// Each account's Outlook categories, for the colour row.
    pub categories: HashMap<AccountId, Vec<(String, String)>>,
    /// The accounts whose new invitations get a Teams meeting by default.
    pub teams_defaults: HashSet<AccountId>,
    pub contacts: Contacts,
    pub today: NaiveDate,
    /// Marks the span on the grid as it changes.
    pub ghost: Box<Ghost>,
    /// Free/busy for the People tab, where the view can ask for it.
    pub schedules: Option<Rc<Schedules>>,
    pub on_save: Box<dyn Fn(Draft)>,
    pub on_more: Box<dyn Fn(Draft, More)>,
}

/// What [`Setup`] leaves with the popover until the next `show`.
struct Context {
    /// The span the slot marked, which a type change starts again from.
    slot: (EpochMillis, EpochMillis),
    today: NaiveDate,
    offers: Vec<Offers>,
    providers: Vec<Option<Provider>>,
    categories: HashMap<AccountId, Vec<(String, String)>>,
    teams_defaults: HashSet<AccountId>,
    // Shared rather than boxed, so a call takes its own handle and runs
    // after the borrow of the context ends: the view's answer to a save
    // may open quick create again, which refills the context.
    ghost: Rc<Ghost>,
    schedules: Option<Rc<Schedules>>,
    on_save: Rc<dyn Fn(Draft)>,
    on_more: Rc<dyn Fn(Draft, More)>,
}

/// The type menu's words for `choice`, a button's, so in title case.
pub fn type_label(choice: TypeChoice) -> String {
    match choice {
        TypeChoice::Event => gettext("Event"),
        TypeChoice::Focus => gettext("Focus Time"),
        TypeChoice::OutOfOffice => gettext("Out of Office"),
    }
}

/// The lines the calendar button and its list show for each choice: its
/// name, and under it the account's address once the choices span more
/// than one account, where two may share a name such as "Personal".
pub fn choice_lines(choices: &[(AccountId, String, Calendar)]) -> Vec<(String, Option<String>)> {
    let several = choices
        .iter()
        .any(|(a, _, _)| Some(a) != choices.first().map(|(a, _, _)| a));
    choices
        .iter()
        .map(|(_, address, calendar)| (calendar.name.clone(), several.then(|| address.clone())))
        .collect()
}

/// A choice as a screen reader says it: the name, then the account
/// where the list shows one.
pub fn spoken_choice(name: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => fill(
            &gettext("{name}, {account}"),
            &[("name", name), ("account", account)],
        ),
        None => name.to_string(),
    }
}

/// The words of the Reminder row's first choice, the calendar's own
/// reminders for the event: the one reminder it keeps, or none.
pub fn calendar_reminder_words(defaults: &[Reminder]) -> String {
    match defaults {
        [] => gettext("No reminder (default)"),
        [one] => fill(
            &gettext("{reminder} (default)"),
            &[("reminder", &words::reminder_words(one.minutes))],
        ),
        _ => gettext("Calendar default"),
    }
}

/// The Reminder row's choice the draft stands for: 0 for the calendar's
/// own, the index after it of a single notification the row offers, or
/// the last for none. Anything else the row cannot show reads as the
/// calendar's own.
pub fn reminder_index(reminders: Option<&[Reminder]>) -> usize {
    match reminders {
        None => 0,
        Some([]) => REMINDER_CHOICES.len() + 1,
        Some([one]) if one.method == ReminderMethod::Notification => REMINDER_CHOICES
            .iter()
            .position(|m| *m == one.minutes)
            .map_or(0, |i| i + 1),
        Some(_) => 0,
    }
}

/// The reminders the Reminder row's choice at `index` sets, by the
/// order [`reminder_index`] reads: `None` leaves the calendar's own.
pub fn reminders_at(index: usize) -> Option<Vec<Reminder>> {
    match index {
        0 => None,
        i if i <= REMINDER_CHOICES.len() => Some(vec![Reminder {
            minutes: REMINDER_CHOICES[i - 1],
            method: ReminderMethod::Notification,
        }]),
        _ => Some(Vec::new()),
    }
}

/// The meeting switch's words for the calendar's own calls: brand names,
/// so not translated themselves.
pub fn own_call_words(calls: OwnCalls) -> String {
    let service = match calls {
        OwnCalls::Meet => "Google Meet",
        OwnCalls::Teams => "Microsoft Teams",
    };
    fill(&gettext("{service} meeting"), &[("service", service)])
}

/// A calendar as the button and the list draw it: the calendar's dot,
/// its name, and the account under it when there is one to tell apart.
struct ChoiceView {
    widget: gtk::Box,
    dot: gtk::Box,
    name: gtk::Label,
    account: gtk::Label,
}

impl ChoiceView {
    fn new() -> ChoiceView {
        let dot = gtk::Box::builder()
            .css_classes(["checked-dot"])
            .valign(gtk::Align::Center)
            .build();
        let name = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["caption"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(24)
            .build();
        let account = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["caption", "quick-account"])
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build();
        let lines = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .build();
        lines.append(&name);
        lines.append(&account);
        let widget = gtk::Box::builder().spacing(8).build();
        widget.append(&dot);
        widget.append(&lines);
        ChoiceView {
            widget,
            dot,
            name,
            account,
        }
    }

    fn show(&self, colour: &str, name: &str, account: Option<&str>) {
        self.dot
            .set_css_classes(&["checked-dot", &tint::css_class(colour)]);
        self.name.set_label(name);
        self.account.set_label(account.unwrap_or_default());
        self.account.set_visible(account.is_some());
    }
}

/// A row of the Details tab: an icon that marks what the row holds, and
/// the row's own widgets after it.
fn detail_row(icon: &str, child: &impl IsA<gtk::Widget>) -> gtk::Box {
    let image = gtk::Image::builder()
        .icon_name(icon)
        .css_classes(["dim-label"])
        .valign(gtk::Align::Center)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    let row = gtk::Box::builder().spacing(10).build();
    row.append(&image);
    row.append(child);
    row
}

/// A drop-down's item as a label, cut short past `most` characters when
/// given.
fn label_factory(most: Option<i32>) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        let label = gtk::Label::builder().xalign(0.0).build();
        if let Some(most) = most {
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
            label.set_max_width_chars(most);
        }
        item.set_child(Some(&label));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
            return;
        };
        if let (Some(text), Some(label)) = (
            item.item().and_downcast::<gtk::StringObject>(),
            item.child().and_downcast::<gtk::Label>(),
        ) {
            label.set_label(&text.string());
        }
    });
    factory
}

/// A tick for the picked row of a list the popover opens.
fn tick() -> gtk::Image {
    gtk::Image::builder()
        .icon_name("object-select-symbolic")
        .hexpand(true)
        .halign(gtk::Align::End)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build()
}

/// The zone the Details tab shows and reads the draft's times in: the
/// reader's own, as the grid beside it shows them, whatever zone the
/// event is written in; an all-day event's dates are UTC dates.
fn shown_zone(draft: &Draft) -> Tz {
    if draft.all_day {
        Tz::UTC
    } else {
        draft::local_zone()
    }
}

fn local_day(at: EpochMillis, zone: Tz) -> NaiveDate {
    chrono::DateTime::from_timestamp_millis(at)
        .unwrap_or_default()
        .with_timezone(&zone)
        .date_naive()
}

fn local_time(at: EpochMillis, zone: Tz) -> NaiveTime {
    chrono::DateTime::from_timestamp_millis(at)
        .unwrap_or_default()
        .with_timezone(&zone)
        .time()
}

fn hours_of(time: NaiveTime) -> f64 {
    f64::from(time.hour()) + f64::from(time.minute()) / 60.0
}

/// Where the end goes when its clock is set to `time` in `zone`: on the
/// day the end shows, so a span of several days keeps its last day, and
/// on the day after the start when that would not end after the start,
/// so 23:00 to 01:00 runs past midnight.
pub fn end_at(start: EpochMillis, end: EpochMillis, time: NaiveTime, zone: Tz) -> EpochMillis {
    let at = layout::instant_at(last_day(start, end, zone), hours_of(time), &zone);
    if at > start {
        return at;
    }
    let next = local_day(start, zone) + chrono::Duration::days(1);
    layout::instant_at(next, hours_of(time), &zone)
}

/// The header's time line: the date and the clock, or the day or days a
/// whole-day entry covers, which a clock would read as "00:00–00:00".
/// Out of office runs whole days in the reader's zone; an all-day event
/// keeps UTC dates (`words::landing_words`).
fn time_line(draft: &Draft) -> String {
    if draft.all_day {
        return words::landing_words(draft.start, draft.end, true, &chrono::Local);
    }
    if draft.type_choice() == TypeChoice::OutOfOffice {
        let zone = draft::local_zone();
        let first = local_day(draft.start, zone);
        let last = local_day((draft.end - 1).max(draft.start), zone);
        return if first == last {
            fill(
                &gettext("{date} · All day"),
                &[("date", &mailrs_client::format::long_date(first))],
            )
        } else {
            words::all_day_range_words(first, last)
        };
    }
    words::span_words(draft.start, draft.end, false, &chrono::Local)
}

/// One guest's row on the People tab: the picture, the name and address,
/// what their calendar says, and the button that takes them off.
struct GuestRow {
    row: gtk::ListBoxRow,
    mark: gtk::Label,
}

pub struct Quick {
    pub popover: gtk::Popover,
    /// The stable widget `show`'s bounds are computed against, and the
    /// popover is parented to.
    parent: gtk::Widget,

    kind_button: gtk::MenuButton,
    kind_label: gtk::Label,
    kind_static: gtk::Box,
    kind_static_label: gtk::Label,
    kind_list: gtk::ListBox,
    /// The types the kind menu offers, in its order.
    kinds: RefCell<Vec<TypeChoice>>,
    time: gtk::Label,
    title: gtk::Entry,
    tabs: adw::ToggleGroup,
    people_count: gtk::Label,
    stack: gtk::Stack,

    date: gtk::MenuButton,
    date_calendar: gtk::Calendar,
    start_time: gtk::DropDown,
    dash: gtk::Label,
    end_time: gtk::DropDown,
    end_date: gtk::MenuButton,
    end_calendar: gtk::Calendar,
    all_day_box: gtk::Box,
    all_day: gtk::Switch,
    repeat: gtk::DropDown,
    repeats: RefCell<Vec<Repeat>>,
    place_row: gtk::Box,
    place: gtk::Entry,
    meeting_row: gtk::Box,
    meeting_label: gtk::Label,
    meeting: gtk::Switch,
    notes: gtk::TextView,
    notes_hint: gtk::Label,

    guest_entry: gtk::Entry,
    guest_list: gtk::ListBox,
    guest_rows: RefCell<Vec<GuestRow>>,
    no_guests: gtk::Label,
    checking: gtk::Label,
    suggestion_box: gtk::Box,
    suggestion_text: gtk::Label,
    suggestion_move: gtk::Button,
    suggested: Cell<Option<EpochMillis>>,
    /// What each address's calendar said, by address in lower case:
    /// `None` when it would not say.
    answers: RefCell<HashMap<String, Option<Vec<BusySpan>>>>,
    /// The account and the days `answers` cover.
    answered_for: Cell<Option<(AccountId, (NaiveDate, NaiveDate))>>,
    /// Counts the free/busy asks, so an answer to an older one, or to an
    /// earlier opening, is dropped.
    asked: Cell<u64>,
    guests_attached: Cell<bool>,

    show_as: adw::ComboRow,
    show_as_list: RefCell<Vec<Availability>>,
    reminder: adw::ComboRow,
    zone: adw::ComboRow,
    private: adw::SwitchRow,
    colour: ColourPick,
    attach: gtk::Button,

    /// The picked calendar as the button shows it.
    current: ChoiceView,
    /// Opens the list of calendars; `current` is its child.
    calendar_button: gtk::MenuButton,
    /// The calendars on offer, one row each, with the picked one ticked.
    list: gtk::ListBox,
    /// The tick on each row of `list`, in order.
    ticks: RefCell<Vec<gtk::Image>>,
    choices: RefCell<Vec<(AccountId, String, Calendar)>>,
    picked: Cell<usize>,
    save: gtk::Button,
    more: gtk::Button,

    draft: RefCell<Option<Draft>>,
    context: RefCell<Option<Context>>,
    /// Set while the code, not the person, changes a widget, so its
    /// handler leaves the draft alone.
    quiet: Cell<bool>,
    /// Set once the person picks a zone, which a calendar change then
    /// leaves alone.
    zone_touched: Cell<bool>,
}

impl Quick {
    /// Builds the one popover this view will ever open, parented to
    /// `parent`, so it survives a reload; `show` repositions it at
    /// whichever slot a press or N marked.
    pub fn new(parent: &impl IsA<gtk::Widget>) -> Rc<Quick> {
        // ---- Header ----
        let kind_label = gtk::Label::new(Some(&gettext("Event")));
        let kind_icon = gtk::Image::builder()
            .icon_name("x-office-calendar-symbolic")
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let kind_box = gtk::Box::builder().spacing(6).build();
        kind_box.append(&kind_icon);
        kind_box.append(&kind_label);
        let kind_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["navigation-sidebar"])
            .build();
        let kind_button = gtk::MenuButton::builder()
            .child(&kind_box)
            .popover(&gtk::Popover::builder().child(&kind_list).build())
            .css_classes(["flat", "quick-kind"])
            .halign(gtk::Align::Start)
            .always_show_arrow(true)
            .build();
        let time = gtk::Label::builder()
            .xalign(1.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::Start)
            .css_classes(["dim-label", "caption"])
            .build();
        // A calendar that takes events alone has nothing to pick, so the
        // type reads as a plain line rather than a button that does not
        // open.
        let kind_static_label = gtk::Label::new(Some(&gettext("Event")));
        let kind_static = gtk::Box::builder()
            .spacing(6)
            .css_classes(["quick-kind-static"])
            .visible(false)
            .build();
        kind_static.append(
            &gtk::Image::builder()
                .icon_name("x-office-calendar-symbolic")
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build(),
        );
        kind_static.append(&kind_static_label);
        let header = gtk::Box::builder().spacing(6).build();
        header.append(&kind_button);
        header.append(&kind_static);
        header.append(&time);

        let title = gtk::Entry::builder()
            .placeholder_text(gettext("Add title"))
            .activates_default(false)
            .css_classes(["quick-title"])
            .build();
        name(&title, &gettext("Title"));

        // ---- Tabs ----
        let people_count = gtk::Label::builder()
            .css_classes(["quick-count"])
            .visible(false)
            .build();
        let people_tab = gtk::Box::builder()
            .spacing(6)
            .halign(gtk::Align::Center)
            .build();
        people_tab.append(&gtk::Label::new(Some(&gettext("People"))));
        people_tab.append(&people_count);
        let tabs = adw::ToggleGroup::builder()
            .homogeneous(true)
            .css_classes(["quick-tabs"])
            .build();
        name(&tabs, &gettext("Event details"));
        tabs.add(
            adw::Toggle::builder()
                .name("details")
                .label(gettext("Details"))
                .build(),
        );
        tabs.add(
            adw::Toggle::builder()
                .name("people")
                .label(gettext("People"))
                .child(&people_tab)
                .build(),
        );
        tabs.add(
            adw::Toggle::builder()
                .name("options")
                .label(gettext("Options"))
                .build(),
        );
        tabs.set_active_name(Some("details"));

        // ---- Details ----
        let date_calendar = gtk::Calendar::new();
        let date = gtk::MenuButton::builder()
            .popover(&gtk::Popover::builder().child(&date_calendar).build())
            .valign(gtk::Align::Center)
            .build();
        name(&date, &gettext("Start date"));
        let start_time = editor::time_dropdown(NaiveTime::MIN);
        name(&start_time, &gettext("Start time"));
        let dash = gtk::Label::builder()
            .label("–")
            .css_classes(["dim-label"])
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let end_time = editor::time_dropdown(NaiveTime::MIN);
        name(&end_time, &gettext("End time"));
        let end_calendar = gtk::Calendar::new();
        let end_date = gtk::MenuButton::builder()
            .popover(&gtk::Popover::builder().child(&end_calendar).build())
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        name(&end_date, &gettext("End date"));
        let when = gtk::Box::builder().spacing(6).build();
        for widget in [
            date.upcast_ref::<gtk::Widget>(),
            start_time.upcast_ref(),
            dash.upcast_ref(),
            end_time.upcast_ref(),
            end_date.upcast_ref(),
        ] {
            when.append(widget);
        }

        let all_day = gtk::Switch::builder().valign(gtk::Align::Center).build();
        name(&all_day, &gettext("All day"));
        let all_day_box = gtk::Box::builder().spacing(8).build();
        all_day_box.append(
            &gtk::Label::builder()
                .label(gettext("All day"))
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build(),
        );
        all_day_box.append(&all_day);
        let repeat = gtk::DropDown::builder()
            .halign(gtk::Align::End)
            .hexpand(true)
            .css_classes(["flat"])
            .build();
        // The button shows a long repeat such as "Monthly on the fourth
        // Thursday" cut short; the list it opens shows it whole.
        repeat.set_factory(Some(&label_factory(Some(20))));
        repeat.set_list_factory(Some(&label_factory(None)));
        name(&repeat, &gettext("Repeats"));
        let repeat_icon = gtk::Image::builder()
            .icon_name("media-playlist-repeat-symbolic")
            .css_classes(["dim-label"])
            .hexpand(true)
            .halign(gtk::Align::End)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        repeat.set_hexpand(false);
        let day_line = gtk::Box::builder().spacing(6).margin_start(26).build();
        day_line.append(&all_day_box);
        day_line.append(&repeat_icon);
        day_line.append(&repeat);

        let place = gtk::Entry::builder()
            .placeholder_text(gettext("Add location"))
            .hexpand(true)
            .build();
        name(&place, &gettext("Location"));
        let place_row = detail_row("mark-location-symbolic", &place);

        let meeting_label = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let meeting = gtk::Switch::builder().valign(gtk::Align::Center).build();
        let meeting_line = gtk::Box::builder().spacing(8).hexpand(true).build();
        meeting_line.append(&meeting_label);
        meeting_line.append(&meeting);
        let meeting_row = detail_row("camera-web-symbolic", &meeting_line);

        let notes = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(6)
            .bottom_margin(6)
            .left_margin(8)
            .right_margin(8)
            .accepts_tab(false)
            .build();
        name(&notes, &gettext("Notes"));
        let notes_hint = gtk::Label::builder()
            .label(gettext("Add notes or an agenda"))
            .xalign(0.0)
            .yalign(0.0)
            .margin_start(10)
            .margin_top(6)
            .can_target(false)
            .css_classes(["dim-label"])
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let notes_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(64)
            .max_content_height(120)
            .propagate_natural_height(true)
            .hexpand(true)
            .child(&notes)
            .build();
        let notes_overlay = gtk::Overlay::builder()
            .child(&notes_scroll)
            .css_classes(["quick-notes", "card"])
            .hexpand(true)
            .build();
        notes_overlay.add_overlay(&notes_hint);
        let notes_row = detail_row("format-justify-left-symbolic", &notes_overlay);
        notes_row.set_valign(gtk::Align::Start);

        let details = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        details.append(&detail_row("preferences-system-time-symbolic", &when));
        details.append(&day_line);
        details.append(&place_row);
        details.append(&meeting_row);
        details.append(&notes_row);

        // ---- People ----
        let guest_entry = gtk::Entry::builder()
            .placeholder_text(gettext("Add guests by name or address"))
            .primary_icon_name("system-users-symbolic")
            .hexpand(true)
            .css_classes(["guest-entry"])
            .build();
        name(&guest_entry, &gettext("Add guests"));
        // A pixel of room on each side, so the scroller around the list
        // does not clip the boxed list's own outline.
        let guest_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list", "quick-guests"])
            .margin_top(1)
            .margin_bottom(2)
            .margin_start(1)
            .margin_end(1)
            .visible(false)
            .build();
        let no_guests = gtk::Label::builder()
            .label(gettext(
                "Guests you add here get the invitation when you save",
            ))
            .wrap(true)
            .xalign(0.0)
            .css_classes(["dim-label", "caption"])
            .build();
        let checking = gtk::Label::builder()
            .label(gettext("Checking calendars…"))
            .xalign(0.0)
            .visible(false)
            .css_classes(["dim-label", "caption"])
            .build();
        let suggestion_text = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .wrap(true)
            .build();
        let suggestion_move = gtk::Button::builder()
            .css_classes(["quick-move"])
            .valign(gtk::Align::Center)
            .build();
        let suggestion_box = gtk::Box::builder()
            .spacing(10)
            .css_classes(["card", "quick-suggestion"])
            .visible(false)
            .build();
        suggestion_box.append(&suggestion_text);
        suggestion_box.append(&suggestion_move);
        let people = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        people.append(&guest_entry);
        people.append(&no_guests);
        let guests_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(220)
            .child(&guest_list)
            .build();
        people.append(&guests_scroll);
        people.append(&checking);
        people.append(&suggestion_box);

        // ---- Options ----
        let show_as = adw::ComboRow::builder().title(gettext("Show as")).build();
        crate::ui::name_combo_row_items(&show_as);
        // The value goes under the title, where a long reminder or zone
        // reads whole rather than cut off beside it.
        let reminder = adw::ComboRow::builder()
            .title(gettext("Reminder"))
            .use_subtitle(true)
            .build();
        crate::ui::name_combo_row_items(&reminder);
        let zone = adw::ComboRow::builder()
            .title(gettext("Time zone"))
            .enable_search(true)
            .use_subtitle(true)
            .build();
        crate::ui::name_combo_row_items(&zone);
        let names: Vec<&str> = TZ_VARIANTS.iter().map(|tz| tz.name()).collect();
        zone.set_expression(Some(&gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<gtk::Expression>,
            "string",
        )));
        zone.set_model(Some(&gtk::StringList::new(&names)));
        let private = adw::SwitchRow::builder().title(gettext("Private")).build();
        let colour = ColourPick::new(&parent.as_ref().display());
        let option_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        option_list.append(&show_as);
        option_list.append(&reminder);
        option_list.append(&zone);
        option_list.append(&private);
        option_list.append(&colour.row);
        let attach = gtk::Button::builder()
            .css_classes(["flat"])
            .halign(gtk::Align::Start)
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("mail-attachment-symbolic")
                    .label(gettext("Attach File…"))
                    .build(),
            )
            .build();
        name(&attach, &gettext("Attach File…"));
        let options = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .build();
        options.append(&option_list);
        options.append(&attach);

        let stack = gtk::Stack::builder()
            .hhomogeneous(true)
            .vhomogeneous(false)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(120)
            .interpolate_size(true)
            .build();
        stack.add_named(&details, Some("details"));
        stack.add_named(&people, Some("people"));
        stack.add_named(&options, Some("options"));

        // ---- Footer ----
        // A list rather than a menu: a menu's items cannot carry the
        // calendar's dot or a second line for its account, and three
        // calendars can be called Personal.
        let current = ChoiceView::new();
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["navigation-sidebar", "quick-calendars"])
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(360)
            .child(&list)
            .build();
        let list_popover = gtk::Popover::builder().child(&scroller).build();
        let calendar_button = gtk::MenuButton::builder()
            .child(&current.widget)
            .popover(&list_popover)
            .css_classes(["flat", "quick-calendar"])
            .halign(gtk::Align::Start)
            .hexpand(true)
            .always_show_arrow(true)
            .build();
        let more = gtk::Button::builder()
            .label(gettext("More Details"))
            .css_classes(["flat"])
            .build();
        let save = gtk::Button::builder()
            .label(gettext("Save"))
            .css_classes(["suggested-action"])
            .sensitive(false)
            .build();
        let footer = gtk::Box::builder()
            .spacing(6)
            .css_classes(["quick-footer"])
            .build();
        footer.append(&calendar_button);
        footer.append(&more);
        footer.append(&save);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(12)
            .margin_end(12)
            .width_request(380)
            .css_classes(["quick-create"])
            .build();
        for child in [
            header.upcast_ref::<gtk::Widget>(),
            title.upcast_ref(),
            tabs.upcast_ref(),
            stack.upcast_ref(),
            gtk::Separator::new(gtk::Orientation::Horizontal).upcast_ref(),
            footer.upcast_ref(),
        ] {
            content.append(child);
        }
        // The popover never grows past this, whatever a calendar's name, a
        // repeat's words or a guest's address asks for: each of those
        // ellipsizes or wraps inside it instead.
        let clamp = adw::Clamp::builder()
            .maximum_size(400)
            .tightening_threshold(400)
            .child(&content)
            .build();
        let popover = gtk::Popover::builder()
            .child(&clamp)
            .has_arrow(true)
            .position(gtk::PositionType::Right)
            .build();
        popover.set_parent(parent);

        let this = Rc::new(Quick {
            popover,
            parent: parent.clone().upcast(),
            kind_button,
            kind_label,
            kind_static,
            kind_static_label,
            kind_list,
            kinds: RefCell::new(Vec::new()),
            time,
            title,
            tabs,
            people_count,
            stack,
            date,
            date_calendar,
            start_time,
            dash,
            end_time,
            end_date,
            end_calendar,
            all_day_box,
            all_day,
            repeat,
            repeats: RefCell::new(Vec::new()),
            place_row,
            place,
            meeting_row,
            meeting_label,
            meeting,
            notes,
            notes_hint,
            guest_entry,
            guest_list,
            guest_rows: RefCell::new(Vec::new()),
            no_guests,
            checking,
            suggestion_box,
            suggestion_text,
            suggestion_move,
            suggested: Cell::new(None),
            answers: RefCell::new(HashMap::new()),
            answered_for: Cell::new(None),
            asked: Cell::new(0),
            guests_attached: Cell::new(false),
            show_as,
            show_as_list: RefCell::new(Vec::new()),
            reminder,
            zone,
            private,
            colour,
            attach,
            current,
            calendar_button,
            list,
            ticks: RefCell::new(Vec::new()),
            choices: RefCell::new(Vec::new()),
            picked: Cell::new(0),
            save,
            more,
            draft: RefCell::new(None),
            context: RefCell::new(None),
            quiet: Cell::new(false),
            zone_touched: Cell::new(false),
        });
        this.connect(&list_popover);
        this
    }

    /// Wires every widget's handler to the draft.
    fn connect(self: &Rc<Self>, list_popover: &gtk::Popover) {
        let weak = Rc::downgrade(self);
        self.kind_list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let picked = usize::try_from(row.index())
                .ok()
                .and_then(|i| this.kinds.borrow().get(i).copied());
            if let Some(popover) = this.kind_button.popover() {
                popover.popdown();
            }
            if let Some(choice) = picked {
                this.pick_kind(choice);
            }
        });
        let weak = Rc::downgrade(self);
        self.tabs.connect_active_name_notify(move |tabs| {
            let Some(this) = weak.upgrade() else { return };
            if let Some(name) = tabs.active_name() {
                this.stack.set_visible_child_name(&name);
            }
        });
        let weak = Rc::downgrade(self);
        self.title.connect_changed(move |entry| {
            let Some(this) = weak.upgrade() else { return };
            this.save.set_sensitive(!entry.text().trim().is_empty());
            if this.quiet.get() {
                return;
            }
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.title = entry.text().to_string();
            }
        });
        let weak = Rc::downgrade(self);
        self.title.connect_activate(move |entry| {
            let Some(this) = weak.upgrade() else { return };
            if !entry.text().trim().is_empty() {
                this.finish(None);
            }
        });
        let weak = Rc::downgrade(self);
        self.save.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.finish(None);
            }
        });
        let weak = Rc::downgrade(self);
        self.more.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.finish(Some(More::Details));
            }
        });
        let weak = Rc::downgrade(self);
        self.attach.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.finish(Some(More::Attach));
            }
        });

        // Details.
        let weak = Rc::downgrade(self);
        self.date_calendar.connect_day_selected(move |calendar| {
            let Some(this) = weak.upgrade() else { return };
            let picked = calendar.date();
            let Some(day) = NaiveDate::from_ymd_opt(
                picked.year(),
                picked.month() as u32,
                picked.day_of_month() as u32,
            ) else {
                return;
            };
            this.date.popdown();
            if !this.quiet.get() {
                this.set_start_date(day);
            }
        });
        let weak = Rc::downgrade(self);
        self.end_calendar.connect_day_selected(move |calendar| {
            let Some(this) = weak.upgrade() else { return };
            let picked = calendar.date();
            let Some(day) = NaiveDate::from_ymd_opt(
                picked.year(),
                picked.month() as u32,
                picked.day_of_month() as u32,
            ) else {
                return;
            };
            this.end_date.popdown();
            if !this.quiet.get() {
                this.set_end_date(day);
            }
        });
        let weak = Rc::downgrade(self);
        self.start_time.connect_selected_notify(move |drop| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            if let Some(time) = editor::selected_time(drop) {
                this.set_start_time(time);
            }
        });
        let weak = Rc::downgrade(self);
        self.end_time.connect_selected_notify(move |drop| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            if let Some(time) = editor::selected_time(drop) {
                this.set_end_time(time);
            }
        });
        let weak = Rc::downgrade(self);
        self.all_day.connect_active_notify(move |switch| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.set_all_day(switch.is_active());
            }
            this.show_when();
            this.refresh_reminders();
            this.refresh_people();
        });
        let weak = Rc::downgrade(self);
        self.repeat.connect_selected_notify(move |drop| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let preset = this.repeats.borrow().get(drop.selected() as usize).cloned();
            if let (Some(preset), Some(draft)) = (preset, this.draft.borrow_mut().as_mut()) {
                draft.repeat = preset;
            }
        });
        let weak = Rc::downgrade(self);
        self.place.connect_changed(move |entry| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.place = entry.text().to_string();
            }
            this.refresh_meeting();
        });
        let weak = Rc::downgrade(self);
        self.meeting.connect_active_notify(move |switch| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let own = this.own_calls().filter(|_| switch.is_active());
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.pick_meeting(own.map_or(Meeting::None, Meeting::Own));
            }
        });
        let weak = Rc::downgrade(self);
        self.notes.buffer().connect_changed(move |buffer| {
            let Some(this) = weak.upgrade() else { return };
            this.notes_hint.set_visible(buffer.char_count() == 0);
            if this.quiet.get() {
                return;
            }
            let text = buffer
                .text(&buffer.start_iter(), &buffer.end_iter(), false)
                .to_string();
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.notes = text;
            }
            this.refresh_meeting();
        });

        // People.
        let weak = Rc::downgrade(self);
        self.guest_entry.connect_activate(move |entry| {
            if let Some(this) = weak.upgrade() {
                this.take_guests(&entry.text());
            }
        });
        let weak = Rc::downgrade(self);
        self.suggestion_move.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let Some(at) = this.suggested.get() else {
                return;
            };
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.set_start(at);
            }
            this.show_when();
            this.refresh_people();
        });

        // Options.
        let weak = Rc::downgrade(self);
        self.show_as.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let picked = this
                .show_as_list
                .borrow()
                .get(row.selected() as usize)
                .copied();
            if let (Some(picked), Some(draft)) = (picked, this.draft.borrow_mut().as_mut()) {
                draft.set_availability(picked);
            }
        });
        let weak = Rc::downgrade(self);
        self.reminder.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.reminders = reminders_at(row.selected() as usize);
            }
        });
        let weak = Rc::downgrade(self);
        self.zone.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let Some(tz) = TZ_VARIANTS.get(row.selected() as usize) else {
                return;
            };
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.zone = tz.name().to_string();
            }
            this.zone_touched.set(true);
            // The repeat's day follows the zone its rule is written in.
            this.show_when();
        });
        let weak = Rc::downgrade(self);
        self.private.connect_active_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.private = row.is_active();
            }
        });

        let weak = Rc::downgrade(self);
        self.colour.row.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let picked = this.colour.value_at(row.selected());
            if let Some(draft) = this.draft.borrow_mut().as_mut() {
                draft.color = picked;
            }
        });

        // The calendar list.
        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let Ok(index) = usize::try_from(row.index()) else {
                return;
            };
            if let Some(list) = this.calendar_button.popover() {
                list.popdown();
            }
            this.move_to(index);
            this.title.grab_focus();
        });
        // The list opens on the picked calendar, so arrows start from it.
        let weak = Rc::downgrade(self);
        list_popover.connect_show(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let picked = i32::try_from(this.picked.get()).unwrap_or(0);
            if let Some(row) = this.list.row_at_index(picked) {
                row.grab_focus();
            }
        });
        // Closing leaves no answer to come back to.
        let weak = Rc::downgrade(self);
        self.popover.connect_closed(move |_| {
            if let Some(this) = weak.upgrade() {
                this.asked.set(this.asked.get() + 1);
            }
        });
    }

    /// Shows the popover for `setup`, on `side` of `rect` in `anchor`'s
    /// own coordinates: `anchor` is the time grid or the month grid,
    /// translated into the card's coordinates, which is where the popover
    /// itself is parented.
    pub fn show(
        self: &Rc<Self>,
        anchor: &gtk::Widget,
        rect: &gdk::Rectangle,
        side: gtk::PositionType,
        setup: Setup,
    ) {
        if !self.guests_attached.replace(true) {
            let weak = Rc::downgrade(self);
            autocomplete::attach_picking(&self.guest_entry, setup.contacts.clone(), move |text| {
                if let Some(this) = weak.upgrade() {
                    this.take_guests(text);
                }
            });
        }
        self.asked.set(self.asked.get() + 1);
        self.answers.borrow_mut().clear();
        self.answered_for.set(None);
        self.zone_touched.set(false);
        let Setup {
            draft,
            choices,
            current,
            offers,
            providers,
            categories,
            teams_defaults,
            contacts: _,
            today,
            ghost,
            schedules,
            on_save,
            on_more,
        } = setup;
        self.context.replace(Some(Context {
            slot: (draft.start, draft.end),
            today,
            offers,
            providers,
            categories,
            teams_defaults,
            ghost: Rc::from(ghost),
            schedules,
            on_save: Rc::from(on_save),
            on_more: Rc::from(on_more),
        }));
        self.draft.replace(Some(draft));
        self.fill_choices(choices, current);

        self.quiet.set(true);
        self.title.set_text("");
        self.place.set_text("");
        self.notes.buffer().set_text("");
        self.meeting.set_active(false);
        self.private.set_active(false);
        self.guest_entry.set_text("");
        self.quiet.set(false);
        self.save.set_sensitive(false);
        self.tabs.set_active_name(Some("details"));
        self.stack.set_visible_child_name("details");
        self.refresh_calendar();

        if let Some(point) = anchor.compute_point(
            &self.parent,
            &graphene::Point::new(rect.x() as f32, rect.y() as f32),
        ) {
            let translated = gdk::Rectangle::new(
                point.x().round() as i32,
                point.y().round() as i32,
                rect.width(),
                rect.height(),
            );
            self.popover.set_pointing_to(Some(&translated));
        }
        self.popover.set_position(side);
        if safe_popup(&self.popover) == PopoverResult::Shown {
            self.title.grab_focus();
        }
    }

    /// Closes the popover, such as when the view's range changes under
    /// it.
    pub fn hide(&self) {
        self.popover.popdown();
    }

    /// Saves the draft, or hands it to the editor for `more`. A guest
    /// still typed in the field joins first, as the editor's Save takes
    /// one, so a typed guest is never left uninvited.
    fn finish(self: &Rc<Self>, more: Option<More>) {
        let typed = self.guest_entry.text().to_string();
        // Where the entry's type takes no guests the tab is off and the
        // field out of reach, and the event drops guests anyway.
        if !self.strict_typed() && !self.take_guests(&typed) {
            // A guest typed wrong would be left out without a word; the
            // field says why, marked, on its tab.
            self.tabs.set_active_name(Some("people"));
            self.guest_entry.grab_focus();
            return;
        }
        let Some(mut draft) = self.draft.borrow().clone() else {
            return;
        };
        draft.title = self.title.text().trim().to_string();
        if more.is_none() && draft.title.is_empty() {
            return;
        }
        self.popover.popdown();
        let Some((on_save, on_more)) = self
            .context
            .borrow()
            .as_ref()
            .map(|c| (Rc::clone(&c.on_save), Rc::clone(&c.on_more)))
        else {
            return;
        };
        match more {
            None => on_save(draft),
            Some(more) => on_more(draft, more),
        }
    }

    // ---- The calendar ----

    /// Fills the calendar list with `choices`, `current` picked.
    fn fill_choices(&self, choices: Vec<(AccountId, String, Calendar)>, current: usize) {
        self.list.remove_all();
        let mut ticks = Vec::new();
        for ((name, account), (_, _, calendar)) in choice_lines(&choices).iter().zip(&choices) {
            let view = ChoiceView::new();
            view.show(&calendar.color, name, account.as_deref());
            let tick = tick();
            view.widget.append(&tick);
            let row = gtk::ListBoxRow::builder().child(&view.widget).build();
            crate::ui::name(&row, &spoken_choice(name, account.as_deref()));
            self.list.append(&row);
            ticks.push(tick);
        }
        self.ticks.replace(ticks);
        // One calendar leaves nothing to pick, so the row reads as the
        // plain line it was.
        let several = choices.len() > 1;
        self.calendar_button.set_sensitive(several);
        self.calendar_button.set_always_show_arrow(several);
        self.choices.replace(choices);
        self.picked.set(current);
    }

    /// Puts the draft on the calendar at `index`, as the editor's
    /// Calendar row does: the account and the calendar change, and a new
    /// event takes the calendar's zone unless the person picked one.
    fn move_to(self: &Rc<Self>, index: usize) {
        let Some((account, _, calendar)) = self.choices.borrow().get(index).cloned() else {
            return;
        };
        let provider = self
            .context
            .borrow()
            .as_ref()
            .and_then(|c| c.providers.get(index).copied().flatten());
        self.picked.set(index);
        if let Some(draft) = self.draft.borrow_mut().as_mut() {
            draft.account_id = account;
            draft.calendar = calendar.id.clone();
            draft.provider = provider;
            if !self.zone_touched.get() && calendar.zone.parse::<Tz>().is_ok() {
                draft.zone = calendar.zone.clone();
            }
        }
        self.refresh_calendar();
    }

    /// Shows everything that follows the picked calendar: the button,
    /// the types, the call, how the time shows, the reminder, the colour
    /// and the file, then the draft's time and the guests' calendars.
    fn refresh_calendar(self: &Rc<Self>) {
        let index = self.picked.get();
        let choices = self.choices.borrow().clone();
        if let Some((_, _, calendar)) = choices.get(index) {
            let lines = choice_lines(&choices);
            let account = lines.get(index).and_then(|(_, account)| account.as_deref());
            self.current.show(&calendar.color, &calendar.name, account);
            for (at, tick) in self.ticks.borrow().iter().enumerate() {
                tick.set_opacity(if at == index { 1.0 } else { 0.0 });
            }
            name(
                &self.calendar_button,
                &fill(
                    &gettext("Calendar: {name}"),
                    &[("name", &spoken_choice(&calendar.name, account))],
                ),
            );
        }
        self.refresh_kinds();
        self.refresh_typed();
        self.refresh_show_as();
        self.refresh_reminders();
        self.refresh_zone();
        self.refresh_color();
        let files = self.offers().event_files;
        self.attach.set_visible(files);
        self.show_when();
        self.refresh_people();
    }

    /// What the picked calendar's account keeps.
    fn offers(&self) -> Offers {
        self.context
            .borrow()
            .as_ref()
            .and_then(|c| c.offers.get(self.picked.get()).copied())
            .unwrap_or(Offers::EVERYTHING)
    }

    fn picked_calendar(&self) -> Option<Calendar> {
        self.choices
            .borrow()
            .get(self.picked.get())
            .map(|(_, _, c)| c.clone())
    }

    // ---- The type ----

    /// Fills the type menu with what the picked calendar takes, keeping
    /// the type picked where it still can, and leaves a plain label on a
    /// calendar that takes events alone.
    fn refresh_kinds(self: &Rc<Self>) {
        let offers = self.offers();
        let types = self
            .picked_calendar()
            .and_then(|calendar| draft::type_switch(&offers, &calendar));
        let list = types.clone().unwrap_or_else(|| vec![TypeChoice::Event]);
        let had = self
            .draft
            .borrow()
            .as_ref()
            .map_or(TypeChoice::Event, Draft::type_choice);
        let kept = draft::kept_type(had, &list);
        self.kind_list.remove_all();
        for choice in &list {
            let label = gtk::Label::builder()
                .label(type_label(*choice))
                .xalign(0.0)
                .build();
            let line = gtk::Box::builder().spacing(12).build();
            line.append(&label);
            let tick = tick();
            tick.set_opacity(if *choice == kept { 1.0 } else { 0.0 });
            line.append(&tick);
            let row = gtk::ListBoxRow::builder().child(&line).build();
            name(&row, &type_label(*choice));
            self.kind_list.append(&row);
        }
        self.kinds.replace(list.clone());
        let several = list.len() > 1;
        self.kind_button.set_visible(several);
        self.kind_static.set_visible(!several);
        if kept != had {
            self.pick_kind(kept);
        } else {
            self.show_kind(kept);
        }
    }

    fn show_kind(&self, choice: TypeChoice) {
        self.kind_label.set_label(&type_label(choice));
        self.kind_static_label.set_label(&type_label(choice));
        name(
            &self.kind_button,
            &fill(&gettext("Type: {type}"), &[("type", &type_label(choice))]),
        );
    }

    /// Makes the entry `choice` from the slot's own span, with the type's
    /// defaults: focus time runs two hours, out of office whole days. What
    /// the person set besides stays; a title the type filled in follows
    /// the type.
    fn pick_kind(self: &Rc<Self>, choice: TypeChoice) {
        let (slot, today, declines) = {
            let context = self.context.borrow();
            let Some(context) = context.as_ref() else {
                return;
            };
            let declines = context
                .offers
                .get(self.picked.get())
                .is_some_and(|o| o.declines);
            (context.slot, context.today, declines)
        };
        let title = {
            let mut draft = self.draft.borrow_mut();
            let Some(draft) = draft.as_mut() else { return };
            draft.title = self.title.text().to_string();
            if draft.all_day {
                draft.set_all_day(false);
            }
            draft.set_span(slot.0, slot.1);
            draft.new_as(choice, today, declines);
            draft.title.clone()
        };
        if self.title.text() != title {
            self.quiet.set(true);
            self.title.set_text(&title);
            self.title.set_position(-1);
            self.quiet.set(false);
            self.save.set_sensitive(!title.trim().is_empty());
        }
        for (at, row) in self.kinds.borrow().iter().enumerate() {
            if let Some(line) = self
                .kind_list
                .row_at_index(at as i32)
                .and_then(|r| r.child())
                .and_then(|c| c.last_child())
            {
                line.set_opacity(if *row == choice { 1.0 } else { 0.0 });
            }
        }
        self.show_kind(choice);
        self.refresh_typed();
        self.refresh_show_as();
        self.show_when();
        self.refresh_people();
    }

    /// Hides what Google refuses on out of office and focus time, which
    /// it types strictly: all day, the place, the guests, the call and how
    /// the time shows. Outlook keeps out of office as an ordinary event
    /// shown as away, so nothing hides there.
    fn refresh_typed(self: &Rc<Self>) {
        let strict = self.strict_typed();
        self.all_day_box.set_visible(!strict);
        self.place_row.set_visible(!strict);
        self.show_as.set_visible(!strict);
        if let Some(people) = self.tabs.toggle_by_name("people") {
            people.set_enabled(!strict);
        }
        if strict && self.tabs.active_name().as_deref() == Some("people") {
            self.tabs.set_active_name(Some("details"));
        }
        self.refresh_meeting();
    }

    /// The call service the picked calendar's server makes a link with,
    /// which out of office and focus time take none of.
    fn own_calls(&self) -> Option<OwnCalls> {
        self.picked_calendar()
            .as_ref()
            .and_then(OwnCalls::of)
            .filter(|_| !self.typed())
    }

    /// Shows the switch for the calendar's own call, on or off as the
    /// draft has it, which until the person moves it follows the account's
    /// Teams default ([`Draft::settle_meeting`]).
    fn refresh_meeting(&self) {
        let own = self.own_calls();
        let on = {
            let mut draft = self.draft.borrow_mut();
            let Some(draft) = draft.as_mut() else { return };
            let teams = self
                .context
                .borrow()
                .as_ref()
                .is_some_and(|c| c.teams_defaults.contains(&draft.account_id));
            draft.settle_meeting(own, teams);
            matches!(draft.meeting, Meeting::Own(_))
        };
        self.meeting_row.set_visible(own.is_some());
        if let Some(own) = own {
            self.meeting_label.set_label(&own_call_words(own));
            name(&self.meeting, &own_call_words(own));
        }
        let quiet = self.quiet.replace(true);
        self.meeting.set_active(on);
        self.quiet.set(quiet);
    }

    /// Whether the draft is out of office or focus time.
    fn typed(&self) -> bool {
        self.draft
            .borrow()
            .as_ref()
            .is_some_and(|d| d.kind.decline().is_some())
    }

    /// Whether the draft is a type the provider keeps strictly, as Google
    /// keeps out of office and focus time: no guests, no place, no call.
    fn strict_typed(&self) -> bool {
        self.typed() && self.offers().declines
    }

    // ---- The time ----

    /// Shows the draft's date and times, the all-day switch, the repeat
    /// choices for its start day and the header's time line, and marks
    /// the span on the grid.
    fn show_when(self: &Rc<Self>) {
        let Some(draft) = self.draft.borrow().clone() else {
            return;
        };
        let zone = shown_zone(&draft);
        let start_day = local_day(draft.start, zone);
        let end_day = if draft.all_day {
            draft.end_day()
        } else {
            last_day(draft.start, draft.end, zone)
        };
        let days = draft.all_day || draft.type_choice() == TypeChoice::OutOfOffice;
        self.quiet.set(true);
        self.date.set_label(&mailrs_client::format::short_date(
            start_day,
            chrono::Local::now().date_naive(),
        ));
        crate::ui::set_calendar_date(&self.date_calendar, &editor::day_to_glib(start_day));
        self.end_date.set_label(&mailrs_client::format::short_date(
            end_day,
            chrono::Local::now().date_naive(),
        ));
        crate::ui::set_calendar_date(&self.end_calendar, &editor::day_to_glib(end_day));
        editor::select_time(&self.start_time, local_time(draft.start, zone));
        editor::select_time(&self.end_time, local_time(draft.end, zone));
        self.start_time.set_visible(!days);
        self.end_time.set_visible(!days);
        self.end_date.set_visible(end_day != start_day);
        self.dash.set_visible(!days || end_day != start_day);
        self.all_day.set_active(draft.all_day);
        // The repeat's day is the one the rule is written for: in the
        // event's own zone, or the UTC date of an all-day event
        // (`Draft::rules`), as the editor reads it.
        let rule_day = local_day(draft.start, draft.rows_zone());
        let presets = mailrs_domain::calendar::repeat::presets(rule_day);
        let carried = draft.repeat.carried(rule_day);
        let names: Vec<String> = presets.iter().map(words::repeat_words).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.repeat.set_model(Some(&gtk::StringList::new(&refs)));
        let index = presets.iter().position(|p| *p == carried).unwrap_or(0);
        self.repeat.set_selected(index as u32);
        self.quiet.set(false);
        self.repeats.replace(presets);
        if let Some(draft) = self.draft.borrow_mut().as_mut() {
            draft.repeat = carried;
        }
        self.time.set_label(&time_line(&draft));
        let ghost = self.context.borrow().as_ref().map(|c| Rc::clone(&c.ghost));
        if let Some(ghost) = ghost {
            // Out of office shows in the all-day row, which takes no ghost.
            ghost(
                (draft.type_choice() != TypeChoice::OutOfOffice && !draft.all_day)
                    .then_some((draft.start, draft.end)),
            );
        }
    }

    fn set_start_date(self: &Rc<Self>, day: NaiveDate) {
        if let Some(draft) = self.draft.borrow_mut().as_mut() {
            let zone = shown_zone(draft);
            let time = local_time(draft.start, zone);
            let at = layout::instant_at(day, hours_of(time), &zone);
            draft.set_start(at);
        }
        self.show_when();
        self.refresh_people();
    }

    fn set_end_date(self: &Rc<Self>, day: NaiveDate) {
        if let Some(draft) = self.draft.borrow_mut().as_mut() {
            let zone = shown_zone(draft);
            let at = if draft.all_day || draft.type_choice() == TypeChoice::OutOfOffice {
                let last = day.max(local_day(draft.start, zone));
                layout::instant_at(last, 24.0, &zone)
            } else {
                layout::instant_at(day, hours_of(local_time(draft.end, zone)), &zone)
            };
            draft.set_end(at);
        }
        self.show_when();
        self.refresh_people();
    }

    fn set_start_time(self: &Rc<Self>, time: NaiveTime) {
        if let Some(draft) = self.draft.borrow_mut().as_mut() {
            let zone = shown_zone(draft);
            let day = local_day(draft.start, zone);
            draft.set_start(layout::instant_at(day, hours_of(time), &zone));
        }
        self.show_when();
        self.refresh_people();
    }

    /// Moves the end's clock, keeping its day ([`end_at`]).
    fn set_end_time(self: &Rc<Self>, time: NaiveTime) {
        if let Some(draft) = self.draft.borrow_mut().as_mut() {
            let at = end_at(draft.start, draft.end, time, shown_zone(draft));
            draft.set_end(at);
        }
        self.show_when();
        self.refresh_people();
    }

    // ---- Options ----

    fn refresh_show_as(&self) {
        let provider = self.draft.borrow().as_ref().and_then(|d| d.provider);
        let current = self
            .draft
            .borrow()
            .as_ref()
            .map_or(Availability::Busy, Draft::availability);
        let mut list = draft::available_show_as(provider).to_vec();
        if !list.contains(&current) {
            list.push(current);
        }
        let names: Vec<String> = list.iter().map(|a| a.label()).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.quiet.set(true);
        self.show_as.set_model(Some(&gtk::StringList::new(&refs)));
        let index = list.iter().position(|a| *a == current).unwrap_or(0);
        self.show_as.set_selected(index as u32);
        self.quiet.set(false);
        self.show_as_list.replace(list);
    }

    /// The reminder choices, the calendar's own for the event first, with
    /// the draft's own picked.
    fn refresh_reminders(&self) {
        let Some(calendar) = self.picked_calendar() else {
            return;
        };
        let (all_day, reminders) = self
            .draft
            .borrow()
            .as_ref()
            .map_or((false, None), |d| (d.all_day, d.reminders.clone()));
        let mut names = vec![calendar_reminder_words(calendar.default_reminders(all_day))];
        names.extend(REMINDER_CHOICES.iter().map(|m| words::reminder_words(*m)));
        names.push(gettext("No reminder"));
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.quiet.set(true);
        self.reminder.set_model(Some(&gtk::StringList::new(&refs)));
        self.reminder
            .set_selected(reminder_index(reminders.as_deref()) as u32);
        self.quiet.set(false);
    }

    /// The zone the draft is written in, picked in the list; an all-day
    /// event has none of its own.
    fn refresh_zone(&self) {
        let (all_day, zone) = self
            .draft
            .borrow()
            .as_ref()
            .map_or((false, String::new()), |d| (d.all_day, d.zone.clone()));
        self.zone.set_visible(!all_day);
        if let Some(i) = TZ_VARIANTS.iter().position(|tz| tz.name() == zone) {
            self.quiet.set(true);
            self.zone.set_selected(i as u32);
            self.quiet.set(false);
        }
    }

    /// The colours the account's provider offers in one compact list, the
    /// calendar's own colour first, with the draft's picked. Outlook
    /// colours an event through its categories, which the list holds
    /// there, and the row hides when the mailbox keeps none.
    fn refresh_color(self: &Rc<Self>) {
        let (account, provider, current) = {
            let draft = self.draft.borrow();
            let Some(draft) = draft.as_ref() else { return };
            (draft.account_id, draft.provider, draft.color.clone())
        };
        let categories = self
            .context
            .borrow()
            .as_ref()
            .and_then(|c| c.categories.get(&account).cloned())
            .unwrap_or_default();
        let calendar_colour = self.picked_calendar().map(|c| c.color).unwrap_or_default();
        self.quiet.set(true);
        let offers = self
            .colour
            .fill(provider, &categories, &calendar_colour, current.as_deref());
        self.quiet.set(false);
        self.colour.row.set_visible(offers);
    }

    // ---- People ----

    /// Adds the addresses in `text` and empties the field, or leaves the
    /// parts that are not addresses in it, marked. Answers whether the
    /// field is clear.
    fn take_guests(self: &Rc<Self>, text: &str) -> bool {
        if text.trim().is_empty() {
            return true;
        }
        let left = match self.draft.borrow_mut().as_mut() {
            Some(draft) => draft.take_guests(text),
            None => return true,
        };
        self.guest_entry.set_text(&left);
        self.guest_entry.set_position(-1);
        if left.is_empty() {
            self.guest_entry.remove_css_class("error");
            self.guest_entry.set_tooltip_text(None);
        } else {
            self.guest_entry.add_css_class("error");
            self.guest_entry.set_tooltip_text(Some(&fill(
                &gettext("Not an address: {text}"),
                &[("text", &left)],
            )));
        }
        self.refresh_people();
        left.is_empty()
    }

    fn remove_guest(self: &Rc<Self>, email: &str) {
        if let Some(draft) = self.draft.borrow_mut().as_mut() {
            draft
                .guests
                .retain(|g| !g.email.eq_ignore_ascii_case(email));
        }
        self.refresh_people();
    }

    /// Rebuilds the guest rows and the tab's count, and asks the
    /// calendars of anyone not asked yet about the event's day.
    fn refresh_people(self: &Rc<Self>) {
        let guests = self
            .draft
            .borrow()
            .as_ref()
            .map(|d| d.guests.clone())
            .unwrap_or_default();
        for old in self.guest_rows.borrow_mut().drain(..) {
            self.guest_list.remove(&old.row);
        }
        let mut rows = Vec::new();
        for guest in &guests {
            let shown = guest
                .name
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| guest.email.clone());
            let avatar = adw::Avatar::builder()
                .size(32)
                .text(&shown)
                .show_initials(true)
                .accessible_role(gtk::AccessibleRole::Presentation)
                .build();
            let who = gtk::Label::builder()
                .label(&shown)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let address = gtk::Label::builder()
                .label(&guest.email)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::Middle)
                .css_classes(["dim-label", "caption"])
                .visible(guest.name.as_deref().is_some_and(|n| !n.trim().is_empty()))
                .build();
            let lines = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .hexpand(true)
                .valign(gtk::Align::Center)
                .build();
            lines.append(&who);
            lines.append(&address);
            let mark = gtk::Label::builder()
                .css_classes(["caption", "quick-mark"])
                .visible(false)
                .build();
            let remove = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .css_classes(["flat", "circular"])
                .valign(gtk::Align::Center)
                .build();
            name(
                &remove,
                &fill(&gettext("Remove {guest}"), &[("guest", &shown)]),
            );
            let weak = Rc::downgrade(self);
            let email = guest.email.clone();
            remove.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.remove_guest(&email);
                }
            });
            let line = gtk::Box::builder()
                .spacing(10)
                .margin_top(6)
                .margin_bottom(6)
                .margin_start(8)
                .margin_end(4)
                .build();
            line.append(&avatar);
            line.append(&lines);
            line.append(&mark);
            line.append(&remove);
            let row = gtk::ListBoxRow::builder()
                .child(&line)
                .activatable(false)
                .build();
            name(&row, &shown);
            self.guest_list.append(&row);
            rows.push(GuestRow { row, mark });
        }
        self.guest_rows.replace(rows);
        self.guest_list.set_visible(!guests.is_empty());
        self.no_guests.set_visible(guests.is_empty());
        self.people_count.set_label(&guests.len().to_string());
        self.people_count.set_visible(!guests.is_empty());
        self.refresh_meeting();
        // Asking first lets go of answers for other days before the marks
        // draw, so nothing reads free for time no server checked.
        self.ask_schedules();
        self.show_marks();
    }

    /// The account's own address, which free/busy asks about with the
    /// guests, since the time must suit the organizer too.
    fn own_address(&self) -> Option<String> {
        self.choices
            .borrow()
            .get(self.picked.get())
            .map(|(_, address, _)| address.clone())
            .filter(|a| !a.is_empty())
    }

    /// The days free/busy covers for the draft, every one the event
    /// touches in the reader's zone, and their span ([`days_covered`]).
    fn day_span(&self) -> Option<Covered> {
        let draft = self.draft.borrow();
        let draft = draft.as_ref()?;
        let (days, from, to) = days_covered(draft.start, draft.end, draft::local_zone());
        Some((draft.account_id, days, from, to))
    }

    /// Asks the account's server about everyone not asked yet for the
    /// event's days. Other days or another account start the answers
    /// again; an answer to an older ask is dropped when it comes.
    fn ask_schedules(self: &Rc<Self>) {
        let Some((account, days, from, to)) = self.day_span() else {
            return;
        };
        if self.answered_for.get() != Some((account, days)) {
            self.answers.borrow_mut().clear();
            self.answered_for.set(Some((account, days)));
            // An ask still out answers for other days and is dropped when
            // it comes, so nothing is being checked until a new one goes.
            self.checking.set_visible(false);
        }
        let Some(ask) = self
            .context
            .borrow()
            .as_ref()
            .and_then(|c| c.schedules.clone())
        else {
            return;
        };
        if self.typed() {
            self.checking.set_visible(false);
            return;
        }
        let guests: Vec<String> = self
            .draft
            .borrow()
            .as_ref()
            .map(|d| d.guests.iter().map(|g| g.email.clone()).collect())
            .unwrap_or_default();
        if guests.is_empty() {
            self.checking.set_visible(false);
            return;
        }
        let mut wanted = guests;
        wanted.extend(self.own_address());
        let missing: Vec<String> = {
            let answers = self.answers.borrow();
            wanted
                .into_iter()
                .filter(|a| !answers.contains_key(&a.to_lowercase()))
                .collect()
        };
        if missing.is_empty() {
            return;
        }
        let ask_id = self.asked.get() + 1;
        self.asked.set(ask_id);
        self.checking.set_visible(true);
        let handle = ask(account, missing.clone(), from, to);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let answer = handle.await.ok().flatten();
            let Some(this) = weak.upgrade() else { return };
            if this.asked.get() != ask_id || this.answered_for.get() != Some((account, days)) {
                return;
            }
            this.checking.set_visible(false);
            {
                let mut answers = this.answers.borrow_mut();
                match answer {
                    Some(schedules) => {
                        for schedule in schedules {
                            answers.insert(schedule.email.to_lowercase(), schedule.busy);
                        }
                    }
                    // The server would not say for anyone; asking again
                    // for the same people would only fail again.
                    None => {
                        for address in &missing {
                            answers.insert(address.to_lowercase(), None);
                        }
                    }
                }
            }
            this.show_marks();
        });
    }

    /// What each guest's calendar says about the event's time, and the
    /// next start that suits everyone who answered.
    fn show_marks(self: &Rc<Self>) {
        let Some(draft) = self.draft.borrow().clone() else {
            return;
        };
        let answers = self.answers.borrow();
        let zone = chrono::Local;
        for (guest, row) in draft.guests.iter().zip(self.guest_rows.borrow().iter()) {
            let busy = answers
                .get(&guest.email.to_lowercase())
                .and_then(|b| b.as_deref());
            let marked = mark_words(mark(busy, draft.start, draft.end), &zone);
            match marked {
                Some((text, class)) => {
                    row.mark.set_label(&format!("● {text}"));
                    row.mark.set_css_classes(&["caption", "quick-mark", class]);
                    row.mark.set_visible(true);
                }
                None => row.mark.set_visible(false),
            }
        }
        let mut answered: Vec<&[BusySpan]> = draft
            .guests
            .iter()
            .filter_map(|g| {
                answers
                    .get(&g.email.to_lowercase())
                    .and_then(|b| b.as_deref())
            })
            .collect();
        if !answered.is_empty()
            && let Some(own) = self
                .own_address()
                .and_then(|a| answers.get(&a.to_lowercase()).and_then(|b| b.as_deref()))
        {
            answered.push(own);
        }
        let latest = self.day_span().map_or(draft.end, |(_, _, _, to)| to);
        let offer = if draft.all_day || draft.type_choice() != TypeChoice::Event {
            Suggestion::Nothing
        } else {
            suggestion(
                &answered,
                draft.start,
                draft.end - draft.start,
                SUGGESTION_STEP,
                latest,
            )
        };
        match offer {
            Suggestion::Nothing => {
                self.suggested.set(None);
                self.suggestion_box.set_visible(false);
            }
            Suggestion::MoveTo(at) => {
                let time = words::clock_words(at, &zone);
                self.suggested.set(Some(at));
                self.suggestion_text.set_label(&fill(
                    &gettext("Everyone is free at {time}"),
                    &[("time", &time)],
                ));
                self.suggestion_move
                    .set_label(&fill(&gettext("Move to {time}"), &[("time", &time)]));
                self.suggestion_move.set_visible(true);
                self.suggestion_box.set_visible(true);
            }
            Suggestion::NoTimeLater => {
                self.suggested.set(None);
                self.suggestion_text
                    .set_label(&gettext("No later time that day suits everyone"));
                self.suggestion_move.set_visible(false);
                self.suggestion_box.set_visible(true);
            }
        }
    }
}

/// The scroll that shows a slot from `top` to `bottom` in a view `page`
/// tall scrolled to `value`, over content `upper` tall: `value` itself
/// when the slot already shows, else the slot in the middle of the view,
/// within the content's ends.
pub fn reveal(top: f64, bottom: f64, value: f64, page: f64, upper: f64) -> f64 {
    if top >= value && bottom <= value + page {
        return value;
    }
    let middle = (top + bottom) / 2.0 - page / 2.0;
    middle.min(upper - page).max(0.0)
}

/// The side of its slot quick create opens on: the right, unless the
/// slot's middle `x` sits in the right half of a grid `width` wide,
/// where the popover would run out of the window.
pub fn side(x: f64, width: f64) -> gtk::PositionType {
    if x > width / 2.0 {
        gtk::PositionType::Left
    } else {
        gtk::PositionType::Right
    }
}

/// The part of a span from `y`, `height` tall, that falls inside a view
/// `page` tall, at least one pixel, so the popover's arrow points at
/// what shows.
pub fn clamp_span(y: f64, height: f64, page: f64) -> (f64, f64) {
    let top = y.clamp(0.0, (page - 1.0).max(0.0));
    let bottom = (y + height).min(page).max(top + 1.0);
    (top, bottom - top)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: EpochMillis = 60_000;

    #[test]
    fn a_slot_already_on_screen_leaves_the_scroll_alone() {
        assert_eq!(reveal(600.0, 650.0, 400.0, 500.0, 1800.0), 400.0);
    }

    #[test]
    fn a_slot_below_the_view_scrolls_it_to_the_middle() {
        // An evening slot at 21:15 with the grid showing 08:00 to 18:00.
        assert_eq!(reveal(1275.0, 1335.0, 480.0, 600.0, 1440.0), 840.0);
    }

    #[test]
    fn a_reveal_never_scrolls_past_either_end() {
        assert_eq!(reveal(1400.0, 1440.0, 0.0, 600.0, 1440.0), 840.0);
        assert_eq!(reveal(0.0, 60.0, 700.0, 600.0, 1440.0), 0.0);
    }

    #[test]
    fn the_popover_opens_toward_the_wider_side_of_the_grid() {
        assert_eq!(side(200.0, 1000.0), gtk::PositionType::Right);
        assert_eq!(side(800.0, 1000.0), gtk::PositionType::Left);
    }

    #[test]
    fn the_rect_a_popover_points_at_stays_inside_the_view() {
        assert_eq!(clamp_span(-30.0, 60.0, 500.0), (0.0, 30.0));
        assert_eq!(clamp_span(480.0, 60.0, 500.0), (480.0, 20.0));
        assert_eq!(clamp_span(100.0, 60.0, 500.0), (100.0, 60.0));
    }

    fn entry(
        account: AccountId,
        address: &str,
        id: &str,
        name: &str,
    ) -> (AccountId, String, Calendar) {
        (
            account,
            address.into(),
            Calendar {
                id: id.into(),
                name: name.into(),
                ..Calendar::default()
            },
        )
    }

    #[test]
    fn one_accounts_calendars_go_by_their_names() {
        let choices = [
            entry(1, "me@example.com", "me@example.com", "Personal"),
            entry(1, "me@example.com", "team", "Team"),
        ];
        assert_eq!(
            choice_lines(&choices),
            [("Personal".to_string(), None), ("Team".to_string(), None)]
        );
    }

    #[test]
    fn calendars_of_several_accounts_carry_their_address_under_the_name() {
        let choices = [
            entry(1, "me@example.com", "me@example.com", "Personal"),
            entry(2, "me@work.pt", "me@work.pt", "Personal"),
        ];
        assert_eq!(
            choice_lines(&choices),
            [
                ("Personal".to_string(), Some("me@example.com".to_string())),
                ("Personal".to_string(), Some("me@work.pt".to_string()))
            ]
        );
    }

    #[test]
    fn a_calendar_with_an_account_says_both_out_loud() {
        assert_eq!(
            spoken_choice("Personal", Some("me@work.pt")),
            "Personal, me@work.pt"
        );
        assert_eq!(spoken_choice("Personal", None), "Personal");
    }

    #[test]
    fn the_reminder_row_reads_and_sets_the_drafts_reminders() {
        let notify = |minutes| Reminder {
            minutes,
            method: ReminderMethod::Notification,
        };
        assert_eq!(reminder_index(None), 0, "the calendar's own");
        assert_eq!(reminders_at(0), None);
        let fifteen = REMINDER_CHOICES.iter().position(|m| *m == 15).unwrap() + 1;
        assert_eq!(reminder_index(Some(&[notify(15)])), fifteen);
        assert_eq!(reminders_at(fifteen), Some(vec![notify(15)]));
        let none = REMINDER_CHOICES.len() + 1;
        assert_eq!(reminder_index(Some(&[])), none);
        assert_eq!(reminders_at(none), Some(Vec::new()));
        assert_eq!(
            reminder_index(Some(&[notify(15), notify(60)])),
            0,
            "two reminders the row cannot show read as the calendar's own"
        );
        let mailed = Reminder {
            minutes: 15,
            method: ReminderMethod::Email,
        };
        assert_eq!(reminder_index(Some(&[mailed])), 0);
    }

    #[test]
    fn the_first_reminder_choice_says_what_the_calendar_keeps() {
        assert!(calendar_reminder_words(&[]).contains("No reminder"));
        assert!(calendar_reminder_words(&[]).contains("default"));
        let one = calendar_reminder_words(&[Reminder {
            minutes: 15,
            method: ReminderMethod::Notification,
        }]);
        assert!(one.contains(&words::reminder_words(15)), "{one}");
    }

    fn at(zone: Tz, day: (i32, u32, u32), hours: f64) -> EpochMillis {
        layout::instant_at(
            NaiveDate::from_ymd_opt(day.0, day.1, day.2).unwrap(),
            hours,
            &zone,
        )
    }

    #[test]
    fn a_new_end_clock_keeps_the_ends_own_day() {
        let zone: Tz = "America/Denver".parse().unwrap();
        let five = NaiveTime::from_hms_opt(17, 0, 0).unwrap();
        // Monday 14:00 to Wednesday 15:00: the end stays on Wednesday.
        let (start, end) = (
            at(zone, (2026, 12, 14), 14.0),
            at(zone, (2026, 12, 16), 15.0),
        );
        assert_eq!(
            end_at(start, end, five, zone),
            at(zone, (2026, 12, 16), 17.0)
        );
        // 23:00 to 23:30, then 01:00: past midnight, onto the next day.
        let (start, end) = (
            at(zone, (2026, 12, 14), 23.0),
            at(zone, (2026, 12, 14), 23.5),
        );
        let one = NaiveTime::from_hms_opt(1, 0, 0).unwrap();
        assert_eq!(end_at(start, end, one, zone), at(zone, (2026, 12, 15), 1.0));
        // An end at midnight belongs to the day before it.
        let (start, end) = (
            at(zone, (2026, 12, 14), 22.0),
            at(zone, (2026, 12, 15), 0.0),
        );
        assert_eq!(
            end_at(start, end, NaiveTime::from_hms_opt(23, 0, 0).unwrap(), zone),
            at(zone, (2026, 12, 14), 23.0)
        );
    }

    #[test]
    fn free_busy_covers_every_day_the_event_touches() {
        let zone: Tz = "America/Denver".parse().unwrap();
        let (start, end) = (
            at(zone, (2026, 12, 14), 23.0),
            at(zone, (2026, 12, 15), 1.0),
        );
        let ((first, last), from, to) = days_covered(start, end, zone);
        assert_eq!(first, NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
        assert_eq!(last, NaiveDate::from_ymd_opt(2026, 12, 15).unwrap());
        assert_eq!(to - from, 48 * 60 * MINUTE);
        assert!(to >= end);
        // The day the clocks go back runs 25 hours.
        let (start, end) = (at(zone, (2026, 11, 1), 9.0), at(zone, (2026, 11, 1), 10.0));
        let (_, from, to) = days_covered(start, end, zone);
        assert_eq!(to - from, 25 * 60 * MINUTE);
    }

    #[test]
    fn the_meeting_switch_names_the_accounts_own_service() {
        assert!(own_call_words(OwnCalls::Teams).contains("Microsoft Teams"));
        assert!(own_call_words(OwnCalls::Meet).contains("Google Meet"));
    }
}
