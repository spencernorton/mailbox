//! The event editor: a window of its own beside the main one, with the
//! event's fields in two columns, what it is, when, its Time zone beside
//! the times it reads, and with whom on the left, and its calendar,
//! everyone's free/busy, reminders and options on the right, one column
//! when the window is narrow, and a page for a custom repeat. It shows a
//! `Draft` and changes it through the draft's setters; the rules live
//! there.
//!
//! Every handler below closes over `Rc::downgrade(&editor)`, never
//! `Rc::clone`. The window's own widget tree holds the handlers, and a
//! handler holding a strong `Rc<Editor>` back into a tree the `Editor`
//! itself owns (through `window` and `nav`) would keep both alive
//! forever, zone list and all. The one strong reference that keeps the
//! editor alive for as long as the window is open lives in a closure on
//! the window's own `close-request` signal, which nothing in `Editor`
//! points back to.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use adw::prelude::*;
use chrono::{Datelike, NaiveDate, NaiveTime, Offset, Weekday};
use chrono_tz::{TZ_VARIANTS, Tz};
use gtk::glib;
use mailrs_domain::calendar::hours::WorkingHours;
use mailrs_domain::calendar::repeat::{Custom, Ends, Frequency, Repeat};
use mailrs_domain::calendar::{
    self, Attachment, BusySpan, Calendar, Declines, Reminder, ReminderMethod,
};
use mailrs_domain::translate::{fill, gettext, ngettext};
use mailrs_domain::{AccountId, EpochMillis, Provider};
use mailrs_sync::Offers;

use super::attachments::{self, Uploaded};
use super::colour_pick::ColourPick;
use super::draft::{self, Availability, Draft, Meeting, OwnCalls, Part, TypeChoice};
use super::free_busy::{Answers, Schedules, days_covered};
use super::planner;
use super::schedule::{Named, Person, ScheduleView};
use super::tint;
use crate::ui;
use crate::ui::autocomplete::{self, Contacts};
use mailrs_client::calendar_layout as layout;
use mailrs_client::calendar_words::{self as words, REMINDER_CHOICES};
use mailrs_client::plugins::external::MeetingPayload;
use mailrs_client::plugins::{MeetingLink, PluginMeetingProvider};

/// Which field gets initial keyboard focus when the editor window opens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Focus {
    #[default]
    Title,
    Guests,
}

/// Optional behavior when opening the event editor window.
#[derive(Default)]
pub struct OpenOptions {
    pub focus: Focus,
    pub on_delete: Option<(draft::Removal, Box<dyn Fn()>)>,
    /// Opens the file chooser once the editor shows, for quick create's
    /// Attach File.
    pub attach: bool,
}

/// The calendars a new event may go on, and every calendar by key.
pub struct Choices {
    pub writable: Vec<(AccountId, String, Calendar)>,
    /// The calendars the person took off the sidebar's list, by account
    /// and id, which the Calendar row leaves out.
    pub hidden: HashSet<(AccountId, String)>,
    pub calendars: HashMap<(AccountId, String), Calendar>,
    /// What "Attach File…" needs from outside the editor.
    pub attaching: Rc<Attaching>,
    /// The accounts whose events can move to another calendar
    /// (`Offers::moves_events`). An existing event of any other account
    /// shows its calendar as a label.
    pub moving: HashSet<AccountId>,
    /// What each writable account's provider keeps, for the Type row and
    /// the decline choice (`draft::creatable_types`).
    pub offers: HashMap<AccountId, Offers>,
    /// Provider for each account, for Show As and Outlook category choices.
    pub providers: HashMap<AccountId, Provider>,
    /// Outlook master categories `(display_name, #rrggbb)` per account.
    pub categories: HashMap<AccountId, Vec<(String, String)>>,
    /// The accounts whose new invitations get a Teams meeting by default.
    pub teams_defaults: HashSet<AccountId>,
    /// What the Meeting row offers besides the calendar's own calls.
    pub meetings: Rc<Meetings>,
    /// Asks an account's server when people are free, for the Scheduling
    /// group. `None` leaves the group out.
    pub schedules: Option<Rc<Schedules>>,
    /// The person's own working hours, which Best times keeps to.
    pub working_hours: WorkingHours,
}

/// What attaching a file needs from outside the editor: whether the
/// account granted Drive, a way to ask for it, and the upload itself,
/// which runs on the sync runtime.
pub struct Attaching {
    /// Whether the account's events carry files at all
    /// (`Offers::event_files`). When not, there is no "Attach File…" and
    /// nothing asks the account for Drive.
    pub offered: Box<dyn Fn(AccountId) -> bool>,
    /// Whether the account has not granted Drive, so "Attach File…" asks
    /// for it before it offers a file chooser.
    pub withheld: Box<dyn Fn(AccountId) -> bool>,
    /// Asks the account for Drive.
    pub ask: Box<dyn Fn(AccountId)>,
    /// Starts uploading a waiting file to the account's Drive, counting
    /// the bytes sent into the counter. Aborting the handle stops it.
    pub upload:
        Box<dyn Fn(AccountId, Attachment, Arc<AtomicU64>) -> tokio::task::JoinHandle<Uploaded>>,
}

/// A meeting command on its way: the link it made, `Ok(None)` when no
/// usable link came back, or why it failed. Aborting the handle stops the
/// command.
pub type Made = tokio::task::JoinHandle<Result<Option<String>, String>>;

/// What the Meeting row needs from outside the editor.
pub struct Meetings {
    /// The enabled plugins' providers, read once as the editor opened.
    pub providers: Vec<PluginMeetingProvider>,
    /// Starts a provider's command on the sync runtime.
    pub make: Box<dyn Fn(PluginMeetingProvider, MeetingPayload) -> Made>,
}

/// One choice of the Meeting row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MeetingChoice {
    None,
    Own(OwnCalls),
    /// An index into [`Meetings::providers`].
    Provider(usize),
}

/// A file on its way to Drive while the editor is open.
struct Upload {
    id: u64,
    /// The file as it waits, with its path.
    file: Attachment,
    size: u64,
    sent: Arc<AtomicU64>,
    abort: tokio::task::AbortHandle,
    bar: gtk::ProgressBar,
}

struct Editor {
    window: adw::Window,
    nav: adw::NavigationView,
    draft: RefCell<Draft>,
    /// The draft as the window first showed it, to tell what the person
    /// changed since.
    shown: RefCell<Option<Draft>>,
    save: gtk::Button,
    view_zone: Tz,
    /// The end row's own date button and its popover calendar, set again
    /// from the draft whenever the start moves it (Step 3).
    end_date: RefCell<Option<(gtk::MenuButton, gtk::Calendar)>>,
    end_time: RefCell<Option<gtk::DropDown>>,
    /// The start row's date button, its calendar and its time, set again
    /// from the draft when All day changes the start.
    start_date: RefCell<Option<(gtk::MenuButton, gtk::Calendar)>>,
    start_time: RefCell<Option<gtk::DropDown>>,
    /// The Time zone row, shown only for a timed event.
    zone_row: RefCell<Option<adw::ComboRow>>,
    /// The zone names beside the start and end times, shown while the
    /// event's zone differs from the system's.
    zone_tags: RefCell<Option<(gtk::Label, gtk::Label)>>,
    /// Set while a handler is writing a widget from the draft rather than
    /// the other way round, so that write does not read back as a change.
    quiet: Cell<bool>,
    /// Once the person has picked a time zone of their own, a calendar
    /// change stops moving it for them.
    zone_touched: Cell<bool>,
    title_row: RefCell<Option<adw::EntryRow>>,
    repeat_row: RefCell<Option<adw::ComboRow>>,
    /// The Repeats row's own choices, worked out from the draft's start
    /// day (`repeat::presets`): the six fixed ones, and a monthly
    /// ordinal or two worked out from that day ("the second Tuesday",
    /// "the last Friday"). `refresh_repeat_row` rebuilds this, and
    /// carries the draft's own choice to the new day
    /// (`Repeat::carried`), whenever the start date changes.
    repeat_presets: RefCell<Vec<Repeat>>,
    /// The Repeats row's selected index the draft actually holds, put
    /// back when the Custom page is left without pressing Done.
    repeat_confirmed: Cell<u32>,
    repeat_quiet: Cell<bool>,
    guests_group: RefCell<Option<adw::PreferencesGroup>>,
    /// The boxed list that holds the guest rows and, last, the field.
    guest_list: RefCell<Option<gtk::ListBox>>,
    guest_rows: RefCell<Vec<adw::ActionRow>>,
    /// The field new guests are typed into, read again on Save.
    guest_entry: RefCell<Option<gtk::Entry>>,
    reminders_group: RefCell<Option<adw::PreferencesGroup>>,
    /// The calendar whose own reminders show while `draft.reminders` is
    /// `None`. Follows the calendar row on a new event.
    reminders_calendar: RefCell<Calendar>,
    /// The rows the reminders group holds, the Add Reminder row last,
    /// so a rebuild takes every one of them out first.
    reminder_rows: RefCell<Vec<gtk::Widget>>,
    /// The Custom Repeat page's content, rebuilt each time the Repeats
    /// row asks for it rather than kept live, so a start moved after the
    /// page was last open still seeds the right default weekday.
    custom_container: gtk::Box,
    custom_state: RefCell<Custom>,
    /// Every calendar by key, to tell whether the draft's is a primary
    /// one, the only kind Google keeps out of office and focus time on.
    calendars: HashMap<(AccountId, String), Calendar>,
    /// What each writable account's provider keeps, for
    /// [`draft::account_types`] and the decline choice.
    offers: HashMap<AccountId, Offers>,
    providers: HashMap<AccountId, Provider>,
    categories: HashMap<AccountId, Vec<(String, String)>>,
    show_as_row: RefCell<Option<adw::ComboRow>>,
    show_as_list: RefCell<Vec<Availability>>,
    colour: ColourPick,
    /// Event, Focus time or Out of office, for a new event or one of
    /// those two types.
    type_row: RefCell<Option<adw::ComboRow>>,
    /// The types the Type row lists now, in its order: the account's own,
    /// and an existing entry's type.
    type_list: RefCell<Vec<TypeChoice>>,
    /// What out of office and focus time decline, and the message: the
    /// group, its Decline row and its Message row.
    decline_group: RefCell<Option<(adw::PreferencesGroup, adw::ComboRow, adw::EntryRow)>>,
    /// Rows Google refuses on out of office and focus time: all day, the
    /// place, the guests and busy (the Meeting row follows the type in
    /// `refresh_meeting`). Hidden while the draft is one of those types.
    kind_hidden: RefCell<Vec<gtk::Widget>>,
    attaching: Rc<Attaching>,
    /// The Attachments group, its rows, and "Attach File…".
    files_group: RefCell<Option<(adw::PreferencesGroup, gtk::Button)>>,
    file_rows: RefCell<Vec<adw::ActionRow>>,
    /// Files uploading now. Each joins the draft once Drive answers.
    uploads: RefCell<Vec<Upload>>,
    next_upload: Cell<u64>,
    /// The Meeting row and its spinner; `None` when the event already has
    /// a call, which shows as a plain row instead.
    meeting_row: RefCell<Option<(adw::ComboRow, adw::Spinner)>>,
    /// The choices the Meeting row lists now, in its order.
    meeting_list: RefCell<Vec<MeetingChoice>>,
    /// The accounts whose new invitations get a Teams meeting by default.
    teams_defaults: HashSet<AccountId>,
    meetings: Rc<Meetings>,
    /// The meeting command running now and its id; aborting kills the
    /// command.
    making: RefCell<Option<(u64, tokio::task::AbortHandle)>>,
    next_making: Cell<u64>,
    /// The Scheduling group: a timeline of the event's day with a row for
    /// the person and each guest, shown while the account's server says
    /// when people are free.
    schedule: ScheduleView,
    schedules: Option<Rc<Schedules>>,
    /// Each writable account's own address, for its row on the timeline.
    addresses: HashMap<AccountId, String>,
    /// What the calendars answered over the event's own days, for the
    /// timeline when those days fall outside the two weeks.
    day: RefCell<Answers>,
    /// What they answered over the two weeks Best times looks through.
    horizon: RefCell<Answers>,
    own_hours: WorkingHours,
}

/// One calendar Best times weighs: its taken time, its owner's working
/// week in their zone when the server said, and who they are.
type Weighed = (Vec<BusySpan>, Option<(WorkingHours, Tz)>, Named);

/// Which answers an ask fills.
#[derive(Debug, Clone, Copy)]
enum Over {
    Day,
    Horizon,
}

/// An account and a span of time.
type Span = (AccountId, EpochMillis, EpochMillis);

/// Whether `outer` holds the whole of `inner`, on the same account.
fn covers(outer: Span, inner: Span) -> bool {
    outer.0 == inner.0 && outer.1 <= inner.1 && inner.2 <= outer.2
}

/// How big the window opens: wide enough for both columns.
const WINDOW_WIDTH: i32 = 1040;
const WINDOW_HEIGHT: i32 = 780;
/// The widest window that stacks the two columns, in `sp`: below it the
/// columns could not keep their fields whole side by side.
const NARROW: i32 = 880;

/// `spans` without one stretch that is exactly `slot`, the event's own
/// time: a second booking at the same times is a real clash and stays.
fn without_slot(
    mut spans: Vec<BusySpan>,
    slot: Option<(EpochMillis, EpochMillis)>,
) -> Vec<BusySpan> {
    if let Some((start, end)) = slot
        && let Some(at) = spans.iter().position(|s| s.start == start && s.end == end)
    {
        spans.remove(at);
    }
    spans
}

/// One of the window's two columns of groups, spaced as a preferences
/// page spaces them.
fn column() -> gtk::Box {
    gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(24)
        .valign(gtk::Align::Start)
        .build()
}

/// What a window edits, so asking to edit the same event again brings its
/// window forward rather than opening a second one on it: the account,
/// the calendar and the event's id there (an id is only unique within its
/// calendar), and the occurrence's start for one of a series.
type Editing = (AccountId, String, String, Option<EpochMillis>);

/// What `draft` edits; `None` for a new event, which always gets a window
/// of its own.
fn editing(draft: &Draft) -> Option<Editing> {
    let base = draft.base.as_ref()?;
    Some((
        draft.account_id,
        base.calendar.clone(),
        base.id.clone(),
        draft.occurrence.as_ref().map(|o| o.start),
    ))
}

thread_local! {
    /// The editors open now, oldest first, by what each edits: `None` for a
    /// new event. A window drops its editor as it closes. The app asks
    /// about these in its tray copy too, which never starts GTK, so nothing
    /// here touches a widget while none is open.
    static OPEN: RefCell<Vec<(Option<Editing>, Weak<Editor>)>> =
        const { RefCell::new(Vec::new()) };
}

/// The open editors, oldest first.
fn open_editors() -> Vec<Rc<Editor>> {
    OPEN.with_borrow(|open| open.iter().filter_map(|(_, e)| e.upgrade()).collect())
}

/// Whether an event window is open, on a new event or an existing one.
pub(crate) fn any_open() -> bool {
    !open_editors().is_empty()
}

/// The event windows holding something not saved yet, oldest first. A
/// window that only shows an event as it was is left out.
pub(crate) fn unsaved() -> Vec<adw::Window> {
    open_editors()
        .into_iter()
        .filter(|editor| editor.unsaved())
        .map(|editor| editor.window.clone())
        .collect()
}

/// Closes every event window without a question.
pub(crate) fn close_all() {
    for editor in open_editors() {
        editor.window.close();
    }
}

/// Shows the editor in a window of its own, beside `parent`'s window
/// rather than over it, so the calendar stays in reach while the event
/// is set up. An event already open in a window brings that window
/// forward instead. `on_save` gets the draft when the person presses
/// Save.
pub fn open(
    parent: &impl IsA<gtk::Widget>,
    draft: Draft,
    choices: Choices,
    contacts: Contacts,
    options: OpenOptions,
    on_save: impl Fn(Draft) + 'static,
) {
    let edits = editing(&draft);
    let already = OPEN.with_borrow_mut(|open| {
        open.retain(|(_, editor)| editor.strong_count() > 0);
        open.iter()
            .find(|(e, _)| edits.is_some() && *e == edits)
            .and_then(|(_, editor)| editor.upgrade())
    });
    if let Some(editor) = already {
        editor.window.present();
        return;
    }
    let is_new = draft.is_new();
    let title = if is_new {
        gettext("New Event")
    } else {
        gettext("Edit Event")
    };
    let save = gtk::Button::builder()
        .label(gettext("Save"))
        .css_classes(["suggested-action"])
        .sensitive(draft.can_save())
        .build();
    let cancel = gtk::Button::with_label(&gettext("Cancel"));
    let nav = adw::NavigationView::new();
    let window = adw::Window::builder()
        .title(&title)
        .default_width(WINDOW_WIDTH)
        .default_height(WINDOW_HEIGHT)
        .width_request(360)
        .height_request(360)
        .content(&nav)
        .build();
    // The app's own window classes, light or dark, and its application,
    // as a composer's window takes them.
    crate::ui::window::track_dark_class(&window);
    let view_zone = draft::local_zone();
    let addresses = choices
        .writable
        .iter()
        .map(|(account, address, _)| (*account, address.clone()))
        .collect();

    let editor = Rc::new(Editor {
        window: window.clone(),
        nav: nav.clone(),
        draft: RefCell::new(draft),
        shown: RefCell::new(None),
        save: save.clone(),
        view_zone,
        end_date: RefCell::new(None),
        end_time: RefCell::new(None),
        start_date: RefCell::new(None),
        start_time: RefCell::new(None),
        zone_row: RefCell::new(None),
        zone_tags: RefCell::new(None),
        quiet: Cell::new(false),
        zone_touched: Cell::new(false),
        title_row: RefCell::new(None),
        repeat_row: RefCell::new(None),
        // Filled in by `refresh_repeat_row`, which `repeat_group` calls
        // once the row itself exists.
        repeat_presets: RefCell::new(Vec::new()),
        repeat_confirmed: Cell::new(0),
        repeat_quiet: Cell::new(false),
        guests_group: RefCell::new(None),
        guest_list: RefCell::new(None),
        guest_rows: RefCell::new(Vec::new()),
        guest_entry: RefCell::new(None),
        reminders_group: RefCell::new(None),
        reminders_calendar: RefCell::new(Calendar::default()),
        reminder_rows: RefCell::new(Vec::new()),
        custom_container: gtk::Box::new(gtk::Orientation::Vertical, 0),
        custom_state: RefCell::new(Custom {
            every: 1,
            frequency: Frequency::Weekly,
            days: Vec::new(),
            ends: Ends::Never,
        }),
        calendars: choices.calendars.clone(),
        offers: choices.offers.clone(),
        providers: choices.providers.clone(),
        categories: choices.categories.clone(),
        show_as_row: RefCell::new(None),
        show_as_list: RefCell::new(Vec::new()),
        colour: ColourPick::new(&parent.display()),
        type_row: RefCell::new(None),
        type_list: RefCell::new(Vec::new()),
        decline_group: RefCell::new(None),
        kind_hidden: RefCell::new(Vec::new()),
        attaching: Rc::clone(&choices.attaching),
        files_group: RefCell::new(None),
        file_rows: RefCell::new(Vec::new()),
        uploads: RefCell::new(Vec::new()),
        next_upload: Cell::new(0),
        meeting_row: RefCell::new(None),
        meeting_list: RefCell::new(Vec::new()),
        teams_defaults: choices.teams_defaults.clone(),
        meetings: Rc::clone(&choices.meetings),
        making: RefCell::new(None),
        next_making: Cell::new(0),
        schedule: ScheduleView::new(),
        schedules: choices.schedules.clone(),
        addresses,
        day: RefCell::new(Answers::default()),
        horizon: RefCell::new(Answers::default()),
        own_hours: choices.working_hours,
    });
    OPEN.with_borrow_mut(|open| open.push((edits, Rc::downgrade(&editor))));

    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&save);
    if !is_new && let Some((removal, on_delete)) = options.on_delete {
        let delete_words = match removal {
            draft::Removal::Event => gettext("Delete"),
            draft::Removal::OwnCopy => gettext("Remove from My Calendar"),
        };
        let delete_button = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .css_classes(["flat"])
            .tooltip_text(&delete_words)
            .build();
        ui::name(&delete_button, &delete_words);
        let weak = Rc::downgrade(&editor);
        delete_button.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.window.close();
            }
            on_delete();
        });
        header.pack_end(&delete_button);
    }
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    let (form, narrow) = editor.form(&choices, contacts);
    // Laying the form out settles what a new event starts with.
    let shown = editor.draft.borrow().clone();
    editor.shown.replace(Some(shown));
    toolbar.set_content(Some(&form));
    window.add_breakpoint(narrow);
    // The window is named for the event once it has a title, so two of
    // them tell apart in the window switcher.
    if let Some(row) = editor.title_row.borrow().as_ref() {
        let target = window.downgrade();
        let fallback = title.clone();
        let name_window = move |row: &adw::EntryRow| {
            if let Some(window) = target.upgrade() {
                let typed = row.text();
                let typed = typed.trim();
                window.set_title(Some(if typed.is_empty() { &fallback } else { typed }));
            }
        };
        name_window(row);
        row.connect_changed(name_window);
    }
    let form_page = adw::NavigationPage::builder()
        .title(&title)
        .tag("form")
        .child(&toolbar)
        .build();
    nav.add(&form_page);

    // The Custom Repeat page is built once, here, and kept in the
    // NavigationView for the window's whole life (`nav.add`, never
    // `nav.remove`): a page only ever pushed loses its parent once
    // popped, and an accessibility walk still holding it then crashes
    // the app (libadwaita-dialog-traps). `refresh_custom_page` rebuilds
    // its contents from the draft each time it is about to show.
    let done = gtk::Button::builder()
        .label(gettext("Done"))
        .css_classes(["suggested-action"])
        .build();
    let custom_header = adw::HeaderBar::new();
    custom_header.pack_end(&done);
    let custom_toolbar = adw::ToolbarView::new();
    custom_toolbar.add_top_bar(&custom_header);
    custom_toolbar.set_content(Some(&editor.custom_container));
    let custom_page = adw::NavigationPage::builder()
        .title(gettext("Custom Repeat"))
        .tag("custom")
        .child(&custom_toolbar)
        .build();
    nav.add(&custom_page);

    let weak = Rc::downgrade(&editor);
    done.connect_clicked(move |_| {
        if let Some(this) = weak.upgrade() {
            this.commit_custom();
        }
    });
    let weak = Rc::downgrade(&editor);
    nav.connect_popped(move |_, page| {
        if page.tag().as_deref() == Some("custom")
            && let Some(this) = weak.upgrade()
        {
            this.revert_repeat_row();
        }
    });

    let weak = Rc::downgrade(&editor);
    cancel.connect_clicked(move |_| {
        if let Some(this) = weak.upgrade() {
            this.window.close();
        }
    });
    // Escape leaves the Custom Repeat page, and otherwise closes the
    // window, as Cancel does.
    let weak = Rc::downgrade(&editor);
    let keys = gtk::ShortcutController::new();
    keys.add_shortcut(gtk::Shortcut::new(
        gtk::ShortcutTrigger::parse_string("Escape"),
        Some(gtk::CallbackAction::new(move |_, _| {
            if let Some(this) = weak.upgrade() {
                if this.nav.visible_page_tag().as_deref() == Some("custom") {
                    this.nav.pop();
                } else {
                    this.window.close();
                }
            }
            glib::Propagation::Stop
        })),
    ));
    window.add_controller(keys);
    let weak = Rc::downgrade(&editor);
    save.connect_clicked(move |_| {
        let Some(this) = weak.upgrade() else { return };
        // An address still in the Guests field, such as one picked from
        // the suggestions, joins the guests; text that is not an address
        // keeps the window open with the field marked.
        let entry = this.guest_entry.borrow().clone();
        if let Some(entry) = entry
            && !this.take_typed_guests(&entry)
        {
            entry.grab_focus();
            return;
        }
        if !this.may_save() {
            return;
        }
        // A file still uploading goes to the queue instead, which uploads
        // it with the event.
        this.hand_uploads_to_queue();
        let draft = this.draft.borrow().clone();
        this.window.close();
        // The save has the draft now, so this window holds nothing unsaved.
        drop(this);
        on_save(draft);
    });
    // The one strong reference. Dropping it here, rather than in any
    // widget's own handler, is what lets the whole tree free once the
    // window closes.
    let held = RefCell::new(Some(Rc::clone(&editor)));
    window.connect_close_request(move |_| {
        // Cancel stops every upload still running. A Save has already
        // handed them to the queue. A meeting command still running stops
        // too, which kills its script.
        let taken = held.borrow_mut().take();
        if let Some(editor) = taken {
            for upload in editor.uploads.take() {
                upload.abort.abort();
            }
            if let Some((_, abort)) = editor.making.take() {
                abort.abort();
            }
        }
        glib::Propagation::Proceed
    });

    window.set_default_widget(Some(&save));
    // Focus Guests when opened via "Add Attendees…", otherwise Title so
    // typing names a new event and Enter saves.
    let focus_guest = if options.focus == Focus::Guests {
        editor
            .guest_entry
            .borrow()
            .as_ref()
            .filter(|entry| entry.is_sensitive() && gtk::prelude::WidgetExt::is_visible(*entry))
            .cloned()
    } else {
        None
    };
    if let Some(entry) = focus_guest.as_ref() {
        GtkWindowExt::set_focus(&window, Some(entry));
    } else if let Some(row) = editor.title_row.borrow().as_ref()
        && row.is_sensitive()
    {
        GtkWindowExt::set_focus(&window, Some(row));
    }
    window.present();
    if let Some(entry) = focus_guest {
        glib::idle_add_local_once(move || {
            entry.grab_focus();
        });
    }
    if options.attach {
        let weak = Rc::downgrade(&editor);
        glib::idle_add_local_once(move || {
            if let Some(editor) = weak.upgrade() {
                editor.pick_file();
            }
        });
    }
}

impl Editor {
    /// Whether the window holds something not saved yet: a change since it
    /// opened, a new event that came with anything in it, or a guest still
    /// typed, a file still uploading or a meeting link still being made.
    fn unsaved(&self) -> bool {
        let draft = self.draft.borrow();
        let typed = self
            .guest_entry
            .borrow()
            .as_ref()
            .is_some_and(|entry| !entry.text().trim().is_empty());
        typed
            || !self.uploads.borrow().is_empty()
            || self.making.borrow().is_some()
            || self.shown.borrow().as_ref() != Some(&*draft)
            || (draft.is_new() && draft.carries_anything())
    }

    fn refresh_save(&self) {
        self.save.set_sensitive(self.may_save());
    }

    /// Whether Save may go ahead: the draft can save and no meeting
    /// command is still making the link it would carry.
    fn may_save(&self) -> bool {
        self.draft.borrow().can_save() && self.making.borrow().is_none()
    }

    /// Whether the person may change `part` of the event
    /// ([`draft::may_change`]).
    fn may(&self, part: Part) -> bool {
        draft::may_change(self.draft.borrow().base.as_ref(), part)
    }

    /// The window's content: what the event is, when and with whom in the
    /// left column; its calendar, the Scheduling timeline, reminders and
    /// options in the right one. The breakpoint it answers stacks the
    /// columns in a narrow window, left over right. Each part a guest may
    /// not change shows read-only.
    fn form(
        self: &Rc<Self>,
        choices: &Choices,
        contacts: Contacts,
    ) -> (gtk::Widget, adw::Breakpoint) {
        let title_group = self.title_group();
        let when_group = self.when_group();
        let decline_group = self.decline_group();
        let repeat_group = self.repeat_group();
        let calendar_group = self.calendar_group(choices);
        let place_group = self.place_group();
        let guests_group = self.guests_group_widget(contacts);
        self.kind_hidden
            .borrow_mut()
            .extend([place_group.clone().upcast(), guests_group.clone().upcast()]);
        let reminders_group = self.reminders_group_widget(choices);
        let notes_group = self.notes_group();
        let files_group = self.files_group_widget();
        self.kind_hidden
            .borrow_mut()
            .push(files_group.clone().upcast());
        let options_group = self.options_group();
        let schedule_group = self.schedule_group();
        let best_group = self.best_group();
        let main = column();
        for group in [
            &title_group,
            &when_group,
            &decline_group,
            &repeat_group,
            &place_group,
            &guests_group,
            &notes_group,
            &files_group,
        ] {
            main.append(group);
        }
        let side = column();
        for group in [
            &calendar_group,
            &schedule_group,
            &best_group,
            &reminders_group,
            &options_group,
        ] {
            side.append(group);
        }
        title_group.set_sensitive(self.may(Part::Title));
        when_group.set_sensitive(self.may(Part::When));
        repeat_group.set_sensitive(self.may(Part::Repeat));
        place_group.set_sensitive(self.may(Part::Place));
        notes_group.set_sensitive(self.may(Part::Notes));
        if let Some(group) = self.guests_group.borrow().as_ref() {
            group.set_sensitive(self.may(Part::Guests));
        }
        self.refresh_type();
        self.refresh_show_as();
        self.refresh_color();
        self.refresh_schedule();
        if !self.may(Part::When) {
            let organizer = self.organizer_words();
            when_group.set_description(Some(&fill(
                &gettext("{organizer} organizes this event, so its time, place and guests stay as they set them."),
                &[("organizer", &organizer)],
            )));
        }
        let columns = gtk::Box::builder()
            .homogeneous(true)
            .spacing(36)
            .margin_top(24)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        columns.append(&main);
        columns.append(&side);
        let clamp = adw::Clamp::builder()
            .maximum_size(1160)
            .tightening_threshold(1160)
            .child(&columns)
            .build();
        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();
        // A field reached with Tab scrolls into view, as on a preferences
        // page.
        if let Some(viewport) = scrolled.child().and_downcast::<gtk::Viewport>() {
            viewport.set_scroll_to_focus(true);
        }
        let narrow = adw::Breakpoint::new(
            adw::BreakpointCondition::parse(&format!("max-width: {NARROW}sp"))
                .expect("a valid breakpoint"),
        );
        narrow.add_setter(
            &columns,
            "orientation",
            Some(&gtk::Orientation::Vertical.to_value()),
        );
        narrow.add_setter(&columns, "homogeneous", Some(&false.to_value()));
        narrow.add_setter(&columns, "spacing", Some(&24.to_value()));
        narrow.add_setter(&columns, "margin-start", Some(&12.to_value()));
        narrow.add_setter(&columns, "margin-end", Some(&12.to_value()));
        narrow.add_setter(&clamp, "maximum-size", Some(&600.to_value()));
        narrow.add_setter(&clamp, "tightening-threshold", Some(&400.to_value()));
        (scrolled.upcast(), narrow)
    }

    /// The name or address of whoever organizes a limited event, for the
    /// When group's description.
    fn organizer_words(&self) -> String {
        let draft = self.draft.borrow();
        let Some(base) = &draft.base else {
            return String::new();
        };
        base.guests
            .iter()
            .find(|g| g.organizer)
            .map(|g| g.name.clone().unwrap_or_else(|| g.email.clone()))
            .or_else(|| base.organizer.clone())
            .unwrap_or_default()
    }

    // ---- Title ----

    fn title_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let row = adw::EntryRow::builder().title(gettext("Title")).build();
        row.set_text(&self.draft.borrow().title);
        let weak = Rc::downgrade(self);
        row.connect_changed(move |row| {
            let Some(this) = weak.upgrade() else { return };
            this.draft.borrow_mut().title = row.text().to_string();
            this.refresh_save();
        });
        let weak = Rc::downgrade(self);
        row.connect_entry_activated(move |_| {
            let Some(this) = weak.upgrade() else { return };
            if this.may_save() {
                this.save.emit_clicked();
            }
        });
        group.add(&row);
        self.title_row.replace(Some(row));
        let (offered, typed) = {
            let draft = self.draft.borrow();
            (draft.is_new(), draft.kind.decline().is_some())
        };
        if offered || typed {
            group.add(&self.type_row());
        }
        group
    }

    // ---- Type ----

    /// The Type row: Event, Focus time or Out of office, as many of them
    /// as the account's provider keeps (`refresh_type` fills it). Google
    /// never changes a type, so an existing out of office or focus time
    /// shows its own insensitive; `refresh_type` makes it insensitive on
    /// a calendar that is not primary too.
    fn type_row(self: &Rc<Self>) -> adw::ComboRow {
        let row = adw::ComboRow::builder().title(gettext("Type")).build();
        crate::ui::name_combo_row_items(&row);
        let weak = Rc::downgrade(self);
        row.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let choice = this
                .type_list
                .borrow()
                .get(row.selected() as usize)
                .copied()
                .unwrap_or(TypeChoice::Event);
            let declines = this.account_offers().declines;
            {
                let mut draft = this.draft.borrow_mut();
                draft.set_type(choice);
                if !declines {
                    draft.clear_declines();
                }
            }
            this.refresh_type();
            this.refresh_save();
            this.refresh_schedule();
        });
        self.type_row.replace(Some(row.clone()));
        row
    }

    /// What the draft's account keeps. `Offers::EVERYTHING` keeps no
    /// types, so an account the editor was not told of makes events.
    fn account_offers(&self) -> Offers {
        let account = self.draft.borrow().account_id;
        self.offers
            .get(&account)
            .copied()
            .unwrap_or(Offers::EVERYTHING)
    }

    fn account_provider(&self) -> Option<Provider> {
        let account = self.draft.borrow().account_id;
        self.providers.get(&account).copied()
    }

    /// Shows the rows the draft's type takes and hides the ones Google
    /// refuses on it, turns all day off for out of office and focus time,
    /// and lets the Type row change only a new event on a primary
    /// calendar, putting a new event on another calendar back to Event.
    /// On an account that can make only events (`draft::account_types`)
    /// the row does not show at all, and the decline choice shows only
    /// where the provider keeps it.
    fn refresh_type(self: &Rc<Self>) {
        let offers = self.account_offers();
        let creatable = draft::account_types(&offers);
        let primary = {
            let draft = self.draft.borrow();
            self.calendars
                .get(&(draft.account_id, draft.calendar.clone()))
                .is_some_and(|c| c.primary)
        };
        let (offers_type, typed, all_day, title) = {
            let mut draft = self.draft.borrow_mut();
            if draft.is_new() && (!primary || !creatable.contains(&draft.type_choice())) {
                draft.set_type(TypeChoice::Event);
            }
            (
                draft.offers_type(primary),
                draft.kind.decline().is_some(),
                draft.all_day,
                draft.title.clone(),
            )
        };
        // A type fills in its own name as the title. Each write below
        // emits a signal whose handler borrows the draft, so the borrow
        // above has ended first.
        let title_row = self.title_row.borrow().clone();
        if let Some(title_row) = title_row
            && title_row.text() != title
        {
            title_row.set_text(&title);
        }
        let row = self.type_row.borrow().clone();
        if let Some(row) = row {
            let choice = self.draft.borrow().type_choice();
            let mut list = creatable.clone();
            if !list.contains(&choice) {
                list.push(choice);
            }
            list.sort_by_key(|t| draft::TYPE_ORDER.iter().position(|o| o == t));
            // Rebuilding the model runs the row's handler, which the
            // quiet flag holds off.
            self.quiet.set(true);
            if *self.type_list.borrow() != list {
                let names: Vec<String> = list.iter().map(|t| type_words(*t)).collect();
                let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                row.set_model(Some(&gtk::StringList::new(&refs)));
                self.type_list.replace(list.clone());
            }
            let index = list.iter().position(|t| *t == choice).unwrap_or(0) as u32;
            if row.selected() != index {
                row.set_selected(index);
            }
            self.quiet.set(false);
            row.set_visible(typed || creatable.len() > 1);
            row.set_sensitive(offers_type);
            let note = match (offers_type, typed) {
                (false, false) if creatable.contains(&TypeChoice::Focus) => {
                    gettext("Out of office and focus time go on a primary calendar")
                }
                (false, false) => gettext("Out of office goes on a primary calendar"),
                _ => String::new(),
            };
            row.set_subtitle(&note);
        }
        // Cloned out: `set_active` runs the all-day handler, which borrows
        // the draft, before it returns. Only providers with Google-style
        // strict typed events (`offers.declines`) forbid all-day, place,
        // guests, and Show As on Out of office; Outlook uses `showAs: "oof"`
        // on ordinary events.
        let strict_typed = typed && offers.declines;
        let hidden = self.kind_hidden.borrow().clone();
        if strict_typed
            && let Some(all_day_row) = hidden
                .first()
                .and_then(|w| w.downcast_ref::<adw::SwitchRow>())
            && all_day_row.is_active() != all_day
        {
            all_day_row.set_active(all_day);
        }
        for widget in hidden {
            widget.set_visible(!strict_typed);
        }
        // A type picked after the editor opened brings its own decline
        // choice and message, which the rows show. Each write runs a
        // handler that borrows the draft, which is free by now.
        let decline = self.draft.borrow().kind.decline().cloned();
        let group = self.decline_group.borrow().clone();
        if let Some((group, row, text)) = group {
            group.set_visible(strict_typed);
            if let Some(decline) = decline {
                let index = DECLINES
                    .iter()
                    .position(|d| *d == decline.meetings)
                    .unwrap_or(0) as u32;
                if row.selected() != index {
                    row.set_selected(index);
                }
                if text.text() != decline.message {
                    text.set_text(&decline.message);
                }
                text.set_sensitive(decline.meetings != Declines::Nothing);
            }
        }
        self.refresh_meeting();
        self.refresh_show_as();
    }

    /// Which meetings out of office or focus time declines while it runs,
    /// and the message the organizers get, as Google's own editor asks.
    fn decline_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Meetings"))
            .build();
        let (meetings, message) = {
            let draft = self.draft.borrow();
            match draft.kind.decline() {
                Some(decline) => (decline.meetings, decline.message.clone()),
                None => (Declines::Nothing, String::new()),
            }
        };
        let row = adw::ComboRow::builder().title(gettext("Decline")).build();
        crate::ui::name_combo_row_items(&row);
        // The row's title says Decline, so each choice names only which
        // meetings, short enough not to be cut off.
        let names = [
            gettext("None"),
            gettext("New only"),
            gettext("New and existing"),
        ];
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        row.set_model(Some(&gtk::StringList::new(&refs)));
        row.set_selected(DECLINES.iter().position(|d| *d == meetings).unwrap_or(0) as u32);
        let text = adw::EntryRow::builder().title(gettext("Message")).build();
        text.set_text(&message);
        text.set_sensitive(meetings != Declines::Nothing);
        let weak = Rc::downgrade(self);
        let message_row = text.clone();
        row.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            let meetings = DECLINES
                .get(row.selected() as usize)
                .copied()
                .unwrap_or(Declines::Nothing);
            this.draft.borrow_mut().set_declines(meetings);
            message_row.set_sensitive(meetings != Declines::Nothing);
        });
        let weak = Rc::downgrade(self);
        text.connect_changed(move |row| {
            let Some(this) = weak.upgrade() else { return };
            this.draft.borrow_mut().set_decline_message(&row.text());
        });
        group.add(&row);
        group.add(&text);
        self.decline_group.replace(Some((group.clone(), row, text)));
        group
    }

    // ---- When ----

    fn when_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let all_day = adw::SwitchRow::builder()
            .title(gettext("All day"))
            .active(self.draft.borrow().all_day)
            .build();

        let (start_day, start_time, end_day, end_time_value) = {
            let d = self.draft.borrow();
            (d.start_day(), d.start_clock(), d.end_day(), d.end_clock())
        };

        let start_date = date_button(start_day, &gettext("Start date"), {
            let weak = Rc::downgrade(self);
            move |day| {
                if let Some(this) = weak.upgrade()
                    && !this.quiet.get()
                {
                    this.set_start_date(day);
                }
            }
        });
        if let Some(calendar) = start_date
            .popover()
            .and_then(|p| p.child())
            .and_downcast::<gtk::Calendar>()
        {
            *self.start_date.borrow_mut() = Some((start_date.clone(), calendar));
        }
        let start_time_drop = time_dropdown(start_time);
        ui::name(&start_time_drop, &gettext("Start time"));
        let weak = Rc::downgrade(self);
        start_time_drop.connect_selected_notify(move |drop| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let Some(time) = selected_time(drop) else {
                return;
            };
            this.set_start_time(time);
        });

        let end_date_calendar = gtk::Calendar::new();
        crate::ui::set_calendar_date(&end_date_calendar, &day_to_glib(end_day));
        let end_date_button = gtk::MenuButton::builder()
            .label(format_date(end_day))
            .popover(&gtk::Popover::builder().child(&end_date_calendar).build())
            .valign(gtk::Align::Center)
            .build();
        ui::name(&end_date_button, &gettext("End date"));
        let weak = Rc::downgrade(self);
        let shown = end_date_button.clone();
        end_date_calendar.connect_day_selected(move |calendar| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let picked = calendar.date();
            if let Some(day) = NaiveDate::from_ymd_opt(
                picked.year(),
                picked.month() as u32,
                picked.day_of_month() as u32,
            ) {
                shown.set_label(&format_date(day));
                shown.popdown();
                this.set_end_date(day);
            }
        });
        *self.end_date.borrow_mut() = Some((end_date_button.clone(), end_date_calendar));

        let end_time_drop = time_dropdown(end_time_value);
        ui::name(&end_time_drop, &gettext("End time"));
        let weak = Rc::downgrade(self);
        end_time_drop.connect_selected_notify(move |drop| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let Some(time) = selected_time(drop) else {
                return;
            };
            this.set_end_time(time);
        });
        *self.end_time.borrow_mut() = Some(end_time_drop.clone());
        *self.start_time.borrow_mut() = Some(start_time_drop.clone());

        let starts = adw::ActionRow::builder().title(gettext("Starts")).build();
        starts.add_suffix(&start_date);
        starts.add_suffix(&start_time_drop);
        let (start_tag, end_tag) = (zone_tag_label(), zone_tag_label());
        starts.add_suffix(&start_tag);
        let ends = adw::ActionRow::builder().title(gettext("Ends")).build();
        ends.add_suffix(&end_date_button);
        ends.add_suffix(&end_time_drop);
        ends.add_suffix(&end_tag);
        *self.zone_tags.borrow_mut() = Some((start_tag, end_tag));
        self.show_zone_tags();

        let weak = Rc::downgrade(self);
        let (t1, t2) = (start_time_drop.clone(), end_time_drop.clone());
        all_day.connect_active_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            this.draft.borrow_mut().set_all_day(row.is_active());
            t1.set_visible(!row.is_active());
            t2.set_visible(!row.is_active());
            // Leaving all day moves the start to 09:00 and can move the
            // zone off UTC, so the start row and the zone row follow.
            this.show_start();
            this.show_end();
            this.show_zone();
            // A calendar may keep other reminders for all-day events.
            if this.draft.borrow().reminders.is_none() {
                this.rebuild_reminders();
            }
            this.refresh_schedule();
        });
        start_time_drop.set_visible(!all_day.is_active());
        end_time_drop.set_visible(!all_day.is_active());

        // First in the list, where `refresh_type` looks for it.
        self.kind_hidden
            .borrow_mut()
            .insert(0, all_day.clone().upcast());
        group.add(&all_day);
        group.add(&starts);
        group.add(&ends);
        // The zone sits with the times, not under More, so a calendar set
        // to another zone shows which one the times are read in.
        group.add(&self.zone_row());
        group
    }

    fn set_start_date(self: &Rc<Self>, day: NaiveDate) {
        self.draft.borrow_mut().pick_start_day(day);
        self.show_end();
        self.refresh_save();
        // A moved start date can change which monthly ordinal the
        // Repeats row means, or take "the last <day>" off the table.
        self.refresh_repeat_row(true);
        self.refresh_schedule();
    }

    fn set_start_time(self: &Rc<Self>, time: NaiveTime) {
        self.draft.borrow_mut().pick_start_clock(time);
        self.show_end();
        self.refresh_schedule();
    }

    // The end rows show what the draft holds, since an end before the
    // start moves to the next day.
    fn set_end_date(self: &Rc<Self>, day: NaiveDate) {
        self.draft.borrow_mut().pick_end_day(day);
        self.show_end();
        self.refresh_schedule();
    }

    fn set_end_time(self: &Rc<Self>, time: NaiveTime) {
        self.draft.borrow_mut().pick_end_clock(time);
        self.show_end();
        self.refresh_schedule();
    }

    /// Sets the start row's widgets from the draft without their own
    /// handlers reading the change back in.
    fn show_start(&self) {
        self.quiet.set(true);
        let (day, time) = {
            let draft = self.draft.borrow();
            (draft.start_day(), draft.start_clock())
        };
        if let Some((button, calendar)) = self.start_date.borrow().as_ref() {
            button.set_label(&format_date(day));
            crate::ui::set_calendar_date(calendar, &day_to_glib(day));
        }
        if let Some(drop) = self.start_time.borrow().as_ref() {
            select_time(drop, time);
        }
        self.quiet.set(false);
        self.show_zone_tags();
    }

    /// Shows the Time zone row for a timed event only, on the zone the
    /// draft's times are read in.
    fn show_zone(&self) {
        let Some(row) = self.zone_row.borrow().clone() else {
            return;
        };
        let (all_day, zone) = {
            let draft = self.draft.borrow();
            (draft.all_day, draft.shown_zone())
        };
        row.set_visible(!all_day);
        if let Some(i) = TZ_VARIANTS.iter().position(|tz| *tz == zone)
            && row.selected() != i as u32
        {
            // The row's handler would mark the zone as the person's own
            // pick; the quiet flag holds it off.
            self.quiet.set(true);
            row.set_selected(i as u32);
            self.quiet.set(false);
        }
    }

    /// Sets the end row's widgets from the draft without their own
    /// handlers reading the change back in.
    fn show_end(&self) {
        self.quiet.set(true);
        let (day, time) = {
            let draft = self.draft.borrow();
            (draft.end_day(), draft.end_clock())
        };
        if let Some((button, calendar)) = self.end_date.borrow().as_ref() {
            button.set_label(&format_date(day));
            crate::ui::set_calendar_date(calendar, &day_to_glib(day));
        }
        if let Some(drop) = self.end_time.borrow().as_ref() {
            select_time(drop, time);
        }
        self.quiet.set(false);
        self.show_zone_tags();
    }

    /// Names the zone beside each time when it is not the system's, so a
    /// clock read in another zone is never mistaken for local time.
    fn show_zone_tags(&self) {
        let Some((start_tag, end_tag)) = self.zone_tags.borrow().clone() else {
            return;
        };
        let (zone, start, end, all_day) = {
            let d = self.draft.borrow();
            (d.shown_zone(), d.start, d.end, d.all_day)
        };
        for (tag, at) in [(start_tag, start), (end_tag, end)] {
            let text = zone_tag(zone, self.view_zone, at).filter(|_| !all_day);
            tag.set_visible(text.is_some());
            tag.set_label(text.as_deref().unwrap_or_default());
            tag.set_tooltip_text(Some(zone.name()));
        }
    }

    // ---- Repeats ----

    fn repeat_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let row = adw::ComboRow::builder().title(gettext("Repeats")).build();
        crate::ui::name_combo_row_items(&row);
        *self.repeat_row.borrow_mut() = Some(row.clone());
        self.refresh_repeat_row(false);
        let weak = Rc::downgrade(self);
        row.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.repeat_quiet.get() {
                return;
            }
            let index = row.selected();
            let preset = this.repeat_presets.borrow().get(index as usize).cloned();
            let Some(preset) = preset else {
                this.open_custom_page();
                return;
            };
            this.draft.borrow_mut().repeat = preset;
            row.set_subtitle("");
            this.repeat_confirmed.set(index);
        });
        group.add(&row);
        group
    }

    /// Rebuilds the Repeats row's own choices from the draft's current
    /// start day (`repeat::presets`), and carries the draft's own choice
    /// to that day (`Repeat::carried`), so a choice that named a
    /// specific date, such as "the fourth Monday", still means the same
    /// thing, or the closest thing still offered, after the start date
    /// moves. Called once when the row is built, and again from
    /// `set_start_date`.
    fn refresh_repeat_row(self: &Rc<Self>, carry: bool) {
        let (presets, carried) = self.draft.borrow_mut().repeat_choices(carry);
        let names: Vec<String> = presets
            .iter()
            .map(words::repeat_words)
            .chain([gettext("Custom…")])
            .collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let index = repeat_index(&presets, &carried);
        let off_menu = !presets.contains(&carried);
        *self.repeat_presets.borrow_mut() = presets;
        self.repeat_confirmed.set(index);
        let Some(row) = self.repeat_row.borrow().clone() else {
            return;
        };
        self.repeat_quiet.set(true);
        row.set_model(Some(&gtk::StringList::new(&refs)));
        row.set_selected(index);
        // Whatever is not one of the row's own choices, such as a custom
        // repeat or a rule the menu cannot show, still reads in full
        // under the row.
        let subtitle = if off_menu {
            words::repeat_words(&carried)
        } else {
            String::new()
        };
        row.set_subtitle(&subtitle);
        self.repeat_quiet.set(false);
    }

    fn open_custom_page(self: &Rc<Self>) {
        let start_day = self.draft.borrow().start_day();
        let seed = match &self.draft.borrow().repeat {
            Repeat::Custom(custom) => custom.clone(),
            _ => Custom {
                every: 1,
                frequency: Frequency::Weekly,
                days: vec![start_day.weekday()],
                ends: Ends::Never,
            },
        };
        *self.custom_state.borrow_mut() = seed;
        self.refresh_custom_page();
        self.nav.push_by_tag("custom");
    }

    /// Rebuilds the Custom Repeat page's fields from `custom_state`.
    fn refresh_custom_page(self: &Rc<Self>) {
        while let Some(child) = self.custom_container.first_child() {
            self.custom_container.remove(&child);
        }
        let page = adw::PreferencesPage::new();
        let main = adw::PreferencesGroup::new();

        let start_day = self.draft.borrow().start_day();
        let state = self.custom_state.borrow().clone();
        let every = adw::SpinRow::with_range(1.0, 99.0, 1.0);
        every.set_title(&gettext("Every"));
        every.set_value(f64::from(state.every));
        let unit = adw::ComboRow::new();
        crate::ui::name_combo_row_items(&unit);
        unit.set_title(&gettext("Unit"));
        unit.set_model(Some(&unit_model(state.every)));
        unit.set_selected(frequency_index(state.frequency));

        let weekdays = adw::ActionRow::builder().title(gettext("On")).build();
        let days_box = gtk::Box::builder()
            .spacing(4)
            .css_classes(["linked"])
            .valign(gtk::Align::Center)
            .build();
        for day in WEEK {
            let label = weekday_name(day);
            let toggle = gtk::ToggleButton::builder()
                .active(state.days.contains(&day))
                .build();
            toggle.set_child(Some(&gtk::Label::new(Some(&first_letter(&label)))));
            ui::name(&toggle, &label);
            let weak = Rc::downgrade(self);
            toggle.connect_toggled(move |toggle| {
                let Some(this) = weak.upgrade() else { return };
                let mut state = this.custom_state.borrow_mut();
                state.days.retain(|d| *d != day);
                if toggle.is_active() {
                    state.days.push(day);
                }
            });
            days_box.append(&toggle);
        }
        weekdays.add_suffix(&days_box);
        weekdays.set_visible(state.frequency == Frequency::Weekly);

        let weak = Rc::downgrade(self);
        let unit_widget = unit.clone();
        every.connect_changed(move |row| {
            let Some(this) = weak.upgrade() else { return };
            let n = row.value().round().clamp(1.0, 99.0) as u32;
            this.custom_state.borrow_mut().every = n;
            let selected = unit_widget.selected();
            unit_widget.set_model(Some(&unit_model(n)));
            unit_widget.set_selected(selected);
        });

        let weak = Rc::downgrade(self);
        let weekdays_row = weekdays.clone();
        unit.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            let frequency = FREQUENCIES[row.selected() as usize];
            this.custom_state.borrow_mut().frequency = frequency;
            weekdays_row.set_visible(frequency == Frequency::Weekly);
        });

        main.add(&every);
        main.add(&unit);
        main.add(&weekdays);

        let stops = adw::PreferencesGroup::builder()
            .title(gettext("Stops"))
            .build();
        let never_check = gtk::CheckButton::new();
        let on_date_check = gtk::CheckButton::new();
        on_date_check.set_group(Some(&never_check));
        let after_check = gtk::CheckButton::new();
        after_check.set_group(Some(&never_check));
        ui::name(&never_check, &gettext("Never"));
        ui::name(&on_date_check, &gettext("On a date"));
        ui::name(&after_check, &gettext("After"));

        let never_row = adw::ActionRow::builder()
            .title(gettext("Never"))
            .activatable_widget(&never_check)
            .build();
        never_row.add_prefix(&never_check);

        let ends_day = match state.ends {
            Ends::On(day) => day,
            _ => start_day,
        };
        let end_date_button = date_button(ends_day, &gettext("End date of the repeat"), {
            let weak = Rc::downgrade(self);
            let on_date_check = on_date_check.clone();
            move |day| {
                let Some(this) = weak.upgrade() else { return };
                this.custom_state.borrow_mut().ends = Ends::On(day);
                on_date_check.set_active(true);
            }
        });
        let on_date_row = adw::ActionRow::builder()
            .title(gettext("On a date"))
            .activatable_widget(&on_date_check)
            .build();
        on_date_row.add_prefix(&on_date_check);
        on_date_row.add_suffix(&end_date_button);

        let times = if let Ends::After(n) = state.ends {
            n
        } else {
            1
        };
        let count = gtk::SpinButton::with_range(1.0, 999.0, 1.0);
        count.set_value(f64::from(times));
        let count_label = gtk::Label::new(Some(&ngettext("time", "times", times)));
        ui::name(&count, &gettext("Number of times"));
        let weak = Rc::downgrade(self);
        let (after_check_for_count, count_label_for_count) =
            (after_check.clone(), count_label.clone());
        count.connect_value_changed(move |spin| {
            let Some(this) = weak.upgrade() else { return };
            let n = spin.value().round().clamp(1.0, 999.0) as u32;
            this.custom_state.borrow_mut().ends = Ends::After(n);
            count_label_for_count.set_label(&ngettext("time", "times", n));
            after_check_for_count.set_active(true);
        });
        let after_row = adw::ActionRow::builder()
            .title(gettext("After"))
            .activatable_widget(&after_check)
            .build();
        after_row.add_prefix(&after_check);
        let after_suffix = gtk::Box::builder()
            .spacing(6)
            .valign(gtk::Align::Center)
            .build();
        after_suffix.append(&count);
        after_suffix.append(&count_label);
        after_row.add_suffix(&after_suffix);

        for check in [&never_check, &on_date_check, &after_check] {
            let weak = Rc::downgrade(self);
            let kind = if std::ptr::eq(check, &never_check) {
                0
            } else if std::ptr::eq(check, &on_date_check) {
                1
            } else {
                2
            };
            check.connect_toggled(move |check| {
                if !check.is_active() {
                    return;
                }
                let Some(this) = weak.upgrade() else { return };
                let mut state = this.custom_state.borrow_mut();
                state.ends = match kind {
                    0 => Ends::Never,
                    1 => match state.ends {
                        Ends::On(day) => Ends::On(day),
                        _ => Ends::On(start_day),
                    },
                    _ => match state.ends {
                        Ends::After(n) => Ends::After(n),
                        _ => Ends::After(1),
                    },
                };
            });
        }
        match state.ends {
            Ends::Never => never_check.set_active(true),
            Ends::On(_) => on_date_check.set_active(true),
            Ends::After(_) => after_check.set_active(true),
        }

        stops.add(&never_row);
        stops.add(&on_date_row);
        stops.add(&after_row);

        page.add(&main);
        page.add(&stops);
        self.custom_container.append(&page);
    }

    fn commit_custom(self: &Rc<Self>) {
        let custom = self.custom_state.borrow().clone();
        let words = words::repeat_words(&Repeat::Custom(custom.clone()));
        self.draft.borrow_mut().repeat = Repeat::Custom(custom);
        let off_menu_index = self.repeat_presets.borrow().len() as u32;
        if let Some(row) = self.repeat_row.borrow().as_ref() {
            self.repeat_quiet.set(true);
            row.set_selected(off_menu_index);
            row.set_subtitle(&words);
            self.repeat_quiet.set(false);
        }
        self.repeat_confirmed.set(off_menu_index);
        self.nav.pop();
    }

    /// Puts the Repeats row back on the choice it had, for a pop that was
    /// not Done: the back button or Escape.
    fn revert_repeat_row(&self) {
        if let Some(row) = self.repeat_row.borrow().as_ref() {
            self.repeat_quiet.set(true);
            row.set_selected(self.repeat_confirmed.get());
            self.repeat_quiet.set(false);
        }
    }

    // ---- Calendar ----

    /// A choice of calendar for a new event, or for an existing one among
    /// its own account's writable calendars, where saving another one
    /// moves the event. A guest's calendar, or one missing from the
    /// choices, shows as a label.
    fn calendar_group(self: &Rc<Self>, choices: &Choices) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let draft = self.draft.borrow();
        let offered: Vec<(AccountId, String, Calendar)> =
            draft::calendar_choices(&draft, &choices.writable, &choices.hidden)
                .into_iter()
                .cloned()
                .collect();
        let current = offered
            .iter()
            .position(|(a, _, c)| *a == draft.account_id && c.id == draft.calendar);
        let choose = picks_calendar(
            draft.is_new(),
            self.may(Part::Calendar) && current.is_some(),
            choices.moving.contains(&draft.account_id),
        );
        if choose {
            let row = adw::ComboRow::builder().title(gettext("Calendar")).build();
            crate::ui::name_combo_row_items(&row);
            // The model holds each entry's key, and the factory finds the
            // entry from the item it is handed. The closed row is a list
            // item too, and its position is not the selected index, so a
            // lookup by position showed one calendar while the draft held
            // another (libadwaita-dialog-traps).
            let keys: Vec<String> = offered
                .iter()
                .map(|(account, _, c)| calendar_key(*account, &c.id))
                .collect();
            let refs: Vec<&str> = keys.iter().map(String::as_str).collect();
            row.set_model(Some(&gtk::StringList::new(&refs)));
            let entries = Rc::new(offered);
            let factory = gtk::SignalListItemFactory::new();
            factory.connect_setup(move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                item.set_child(Some(&calendar_item_widget()));
            });
            let bind_entries = Rc::clone(&entries);
            factory.connect_bind(move |_, item| {
                let Some(item) = item.downcast_ref::<gtk::ListItem>() else {
                    return;
                };
                let Some(key) = item.item().and_downcast::<gtk::StringObject>() else {
                    return;
                };
                let Some((_, address, calendar)) = calendar_entry(&bind_entries, &key.string())
                else {
                    return;
                };
                if let Some(child) = item.child() {
                    fill_calendar_item(&child, calendar, address);
                }
            });
            row.set_factory(Some(&factory));
            if let Some(i) = current {
                row.set_selected(i as u32);
            }
            let is_new = draft.is_new();
            drop(draft);
            let weak = Rc::downgrade(self);
            row.connect_selected_notify(move |row| {
                let Some(this) = weak.upgrade() else { return };
                let Some((account_id, _, calendar)) = entries.get(row.selected() as usize) else {
                    return;
                };
                let calendar = calendar.clone();
                let account_id = *account_id;
                let provider = this.providers.get(&account_id).copied();
                {
                    let mut draft = this.draft.borrow_mut();
                    draft.account_id = account_id;
                    draft.calendar = calendar.id.clone();
                    draft.provider = provider;
                    // An existing event keeps its own zone wherever it
                    // moves; only a new one takes its calendar's.
                    if is_new
                        && !this.zone_touched.get()
                        && let Ok(zone) = calendar.zone.parse::<Tz>()
                    {
                        draft.set_zone(zone);
                    }
                }
                this.show_zone();
                this.show_start();
                this.show_end();
                *this.reminders_calendar.borrow_mut() = calendar.clone();
                if this.draft.borrow().reminders.is_none() {
                    this.rebuild_reminders();
                }
                this.refresh_type();
                this.refresh_show_as();
                this.refresh_color();
                this.refresh_save();
                this.refresh_schedule();
            });
            group.add(&row);
        } else {
            let name = choices
                .calendars
                .get(&(draft.account_id, draft.calendar.clone()))
                .map(|c| c.name.clone())
                .unwrap_or_default();
            let row = ui::plain_row()
                .title(gettext("Calendar"))
                .subtitle(name)
                .build();
            group.add(&row);
        }
        group
    }

    // ---- Place ----

    fn place_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::new();
        let row = adw::EntryRow::builder().title(gettext("Place")).build();
        row.set_text(&self.draft.borrow().place);
        let weak = Rc::downgrade(self);
        row.connect_changed(move |row| {
            let Some(this) = weak.upgrade() else { return };
            this.draft.borrow_mut().place = row.text().to_string();
            this.refresh_meeting();
        });
        group.add(&row);
        group
    }

    // ---- Guests ----

    fn guests_group_widget(self: &Rc<Self>, contacts: Contacts) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Guests"))
            .build();
        let entry = gtk::Entry::builder()
            .placeholder_text(gettext("Add guests"))
            .hexpand(true)
            .valign(gtk::Align::Center)
            .css_classes(["guest-entry"])
            .build();
        ui::name(&entry, &gettext("Add guests"));
        let weak = Rc::downgrade(self);
        let picking = entry.downgrade();
        autocomplete::attach_picking(&entry, contacts, move |text| {
            if let (Some(this), Some(entry)) = (weak.upgrade(), picking.upgrade()) {
                this.take_guests(&entry, text);
            }
        });
        let weak = Rc::downgrade(self);
        entry.connect_activate(move |entry| {
            if let Some(this) = weak.upgrade() {
                this.take_typed_guests(entry);
            }
        });
        // The guests and the field share one boxed list, as Place does
        // above, with the field as its last row; the group would put a bare
        // field after its own list.
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let field = adw::PreferencesRow::builder()
            .activatable(false)
            .focusable(false)
            .child(&entry)
            .css_classes(["guest-field"])
            .build();
        list.append(&field);
        group.add(&list);
        self.guest_entry.replace(Some(entry));
        self.guest_list.replace(Some(list));
        *self.guests_group.borrow_mut() = Some(group.clone());
        self.rebuild_guests();
        group
    }

    /// Adds the addresses the Guests field holds and empties it, or leaves
    /// the parts that are not addresses in it, marked. Answers whether the
    /// field is clear. The borrow of the draft ends before any widget
    /// changes, since `set_text` runs the field's own handlers.
    fn take_typed_guests(self: &Rc<Self>, entry: &gtk::Entry) -> bool {
        self.take_guests(entry, &entry.text())
    }

    /// [`Self::take_typed_guests`] for `text`, which a picked suggestion
    /// hands over before the field shows it.
    fn take_guests(self: &Rc<Self>, entry: &gtk::Entry, text: &str) -> bool {
        if text.trim().is_empty() {
            return true;
        }
        let before = self.draft.borrow().guests.len();
        let left = self.draft.borrow_mut().take_guests(text);
        let added = self.draft.borrow().guests.len() > before;
        let clear = left.is_empty();
        entry.set_text(&left);
        entry.set_position(-1);
        if clear {
            entry.remove_css_class("error");
            entry.set_tooltip_text(None);
        } else {
            entry.add_css_class("error");
            entry.set_tooltip_text(Some(&fill(
                &gettext("Not an address: {text}"),
                &[("text", &left)],
            )));
        }
        if added {
            self.rebuild_guests();
            self.refresh_save();
        }
        clear
    }

    /// Rebuilds every guest row from `draft.guests`, replacing whatever
    /// rows were there.
    fn rebuild_guests(self: &Rc<Self>) {
        let Some(list) = self.guest_list.borrow().clone() else {
            return;
        };
        for row in self.guest_rows.borrow_mut().drain(..) {
            list.remove(&row);
        }
        let guests = self.draft.borrow().guests.clone();
        let mut rows = Vec::new();
        for guest in &guests {
            let shown = guest.name.clone().unwrap_or_else(|| guest.email.clone());
            let subtitle = fill(
                &gettext("{address} · {answer}"),
                &[
                    ("address", &guest.email),
                    ("answer", &words::answer_words(guest)),
                ],
            );
            let row = ui::plain_row()
                .title(shown.clone())
                .subtitle(subtitle)
                .build();
            if !guest.organizer {
                let remove = gtk::Button::builder()
                    .icon_name("window-close-symbolic")
                    .css_classes(["flat"])
                    .valign(gtk::Align::Center)
                    .build();
                ui::name(
                    &remove,
                    &fill(&gettext("Remove {guest}"), &[("guest", &shown)]),
                );
                let weak = Rc::downgrade(self);
                let email = guest.email.clone();
                remove.connect_clicked(move |_| {
                    let Some(this) = weak.upgrade() else { return };
                    this.draft
                        .borrow_mut()
                        .guests
                        .retain(|g| !g.email.eq_ignore_ascii_case(&email));
                    this.rebuild_guests();
                });
                row.add_suffix(&remove);
            }
            // Each guest goes before the field, which stays last.
            list.insert(&row, rows.len() as i32);
            rows.push(row);
        }
        *self.guest_rows.borrow_mut() = rows;
        self.refresh_meeting();
        // Whether a file says the guests can open it follows the list.
        self.rebuild_files();
        self.refresh_schedule();
    }

    // ---- Reminders ----

    fn reminders_group_widget(self: &Rc<Self>, choices: &Choices) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Reminders"))
            .sensitive(self.may(Part::Reminders))
            .build();
        let draft = self.draft.borrow();
        let calendar = choices
            .calendars
            .get(&(draft.account_id, draft.calendar.clone()))
            .cloned()
            .unwrap_or_default();
        drop(draft);
        *self.reminders_calendar.borrow_mut() = calendar;
        *self.reminders_group.borrow_mut() = Some(group.clone());
        self.rebuild_reminders();
        group
    }

    /// The calendar's own reminders for the draft: an all-day event's when
    /// the calendar keeps those apart.
    fn reminders_default(&self) -> Vec<Reminder> {
        let all_day = self.draft.borrow().all_day;
        self.reminders_calendar
            .borrow()
            .default_reminders(all_day)
            .to_vec()
    }

    /// Rebuilds the reminders group's rows from `draft.reminders`, or the
    /// calendar's own default while the person has changed none of them.
    fn rebuild_reminders(self: &Rc<Self>) {
        let Some(group) = self.reminders_group.borrow().clone() else {
            return;
        };
        for row in self.reminder_rows.borrow_mut().drain(..) {
            group.remove(&row);
        }
        let inherited = self.draft.borrow().reminders.is_none();
        group.set_description(reminders_description(inherited).as_deref());
        let list = self
            .draft
            .borrow()
            .reminders
            .clone()
            .unwrap_or_else(|| self.reminders_default());
        let mut rows: Vec<gtk::Widget> = Vec::new();
        for (i, reminder) in list.iter().enumerate() {
            let row = self.reminder_row(i, *reminder);
            group.add(&row);
            rows.push(row.upcast());
        }
        let add = adw::ButtonRow::builder()
            .title(gettext("Add Reminder"))
            .start_icon_name("list-add-symbolic")
            .build();
        let weak = Rc::downgrade(self);
        add.connect_activated(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let mut list = this
                .draft
                .borrow()
                .reminders
                .clone()
                .unwrap_or_else(|| this.reminders_default());
            list.push(Reminder {
                minutes: 10,
                method: ReminderMethod::Notification,
            });
            this.draft.borrow_mut().reminders = Some(list);
            this.rebuild_reminders();
        });
        group.add(&add);
        rows.push(add.upcast());
        *self.reminder_rows.borrow_mut() = rows;
    }

    fn reminder_row(self: &Rc<Self>, index: usize, reminder: Reminder) -> adw::ComboRow {
        let (title, subtitle) = reminder_row_words(reminder.method);
        let row = adw::ComboRow::builder().title(title).build();
        if let Some(subtitle) = subtitle {
            row.set_subtitle(&subtitle);
        }
        crate::ui::name_combo_row_items(&row);
        let values = reminder_choice_values(reminder.minutes);
        let names: Vec<String> = values.iter().map(|m| words::reminder_words(*m)).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        row.set_model(Some(&gtk::StringList::new(&refs)));
        if let Some(i) = values.iter().position(|m| *m == reminder.minutes) {
            row.set_selected(i as u32);
        }
        let remove = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        ui::name(&remove, &gettext("Remove reminder"));
        row.add_suffix(&remove);

        let weak = Rc::downgrade(self);
        let values_for_combo = values.clone();
        row.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            let Some(minutes) = values_for_combo.get(row.selected() as usize) else {
                return;
            };
            let mut list = this
                .draft
                .borrow()
                .reminders
                .clone()
                .unwrap_or_else(|| this.reminders_default());
            if let Some(entry) = list.get_mut(index) {
                entry.minutes = *minutes;
            }
            this.draft.borrow_mut().reminders = Some(list);
            this.rebuild_reminders();
        });
        let weak = Rc::downgrade(self);
        remove.connect_clicked(move |_| {
            let Some(this) = weak.upgrade() else { return };
            let mut list = this
                .draft
                .borrow()
                .reminders
                .clone()
                .unwrap_or_else(|| this.reminders_default());
            if index < list.len() {
                list.remove(index);
            }
            this.draft.borrow_mut().reminders = Some(list);
            this.rebuild_reminders();
        });
        row
    }

    // ---- Notes ----

    fn notes_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Notes"))
            .build();
        let view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::Word)
            .height_request(88)
            .top_margin(6)
            .bottom_margin(6)
            .left_margin(6)
            .right_margin(6)
            .build();
        view.buffer().set_text(&self.draft.borrow().notes);
        ui::name(&view, &gettext("Notes"));
        let frame = gtk::Frame::builder().child(&view).build();
        let weak = Rc::downgrade(self);
        view.buffer().connect_changed(move |buffer| {
            let Some(this) = weak.upgrade() else { return };
            let (start, end) = buffer.bounds();
            this.draft.borrow_mut().notes = buffer.text(&start, &end, false).to_string();
            this.refresh_meeting();
        });
        group.add(&frame);
        group
    }

    // ---- Attachments ----

    fn files_group_widget(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Attachments"))
            .build();
        let attach = gtk::Button::builder()
            .child(
                &adw::ButtonContent::builder()
                    .icon_name("mail-attachment-symbolic")
                    .label(gettext("Attach File…"))
                    .build(),
            )
            .css_classes(["flat"])
            .valign(gtk::Align::Center)
            .build();
        ui::name(&attach, &gettext("Attach File…"));
        let weak = Rc::downgrade(self);
        attach.connect_clicked(move |_| {
            if let Some(this) = weak.upgrade() {
                this.pick_file();
            }
        });
        group.set_header_suffix(Some(&attach));
        self.files_group.replace(Some((group.clone(), attach)));
        self.rebuild_files();
        group
    }

    /// Rebuilds the Attachments rows: the draft's files, then the ones
    /// still uploading. A guest sees the files and cannot change them.
    fn rebuild_files(self: &Rc<Self>) {
        let Some((group, attach)) = self.files_group.borrow().clone() else {
            return;
        };
        let old = self.file_rows.take();
        for row in old {
            group.remove(&row);
        }
        let (files, can_attach, has_guests, account) = {
            let draft = self.draft.borrow();
            (
                draft.attachments.clone(),
                draft.can_attach(),
                draft.has_other_guests(),
                draft.account_id,
            )
        };
        let can_attach = can_attach && (self.attaching.offered)(account);
        let mut rows = Vec::new();
        for (index, file) in files.iter().enumerate() {
            let row = attachments::row(file);
            let sharing = attachments::share_note(file, has_guests).filter(|_| can_attach);
            if let Some(words) = &sharing
                && file.waiting.is_none()
            {
                row.set_subtitle(words);
            }
            if file.problem == Some(calendar::UploadProblem::NeedsAccess) {
                let grant = gtk::Button::builder()
                    .label(gettext("Grant Access"))
                    .css_classes(["flat"])
                    .valign(gtk::Align::Center)
                    .build();
                ui::name(
                    &grant,
                    &fill(
                        &gettext("Grant access to upload {file}"),
                        &[("file", &attachments::title(file))],
                    ),
                );
                let weak = Rc::downgrade(self);
                grant.connect_clicked(move |_| {
                    if let Some(this) = weak.upgrade() {
                        (this.attaching.ask)(account);
                    }
                });
                row.add_suffix(&grant);
            }
            if sharing.is_some() {
                let share = gtk::CheckButton::builder()
                    .active(file.share == Some(true))
                    .valign(gtk::Align::Center)
                    .tooltip_text(gettext("Share with guests"))
                    .build();
                ui::name(
                    &share,
                    &fill(
                        &gettext("Share {file} with the guests"),
                        &[("file", &attachments::title(file))],
                    ),
                );
                let weak = Rc::downgrade(self);
                share.connect_toggled(move |share| {
                    let Some(this) = weak.upgrade() else { return };
                    this.draft.borrow_mut().set_share(index, share.is_active());
                    this.rebuild_files();
                });
                row.add_suffix(&share);
            }
            if can_attach {
                let remove = gtk::Button::builder()
                    .icon_name("window-close-symbolic")
                    .css_classes(["flat"])
                    .valign(gtk::Align::Center)
                    .tooltip_text(gettext("Remove"))
                    .build();
                ui::name(
                    &remove,
                    &fill(
                        &gettext("Remove {file}"),
                        &[("file", &attachments::title(file))],
                    ),
                );
                let weak = Rc::downgrade(self);
                remove.connect_clicked(move |_| {
                    let Some(this) = weak.upgrade() else { return };
                    this.draft.borrow_mut().detach(index);
                    this.rebuild_files();
                });
                row.add_suffix(&remove);
            }
            group.add(&row);
            rows.push(row);
        }
        let uploading: Vec<(u64, String, gtk::ProgressBar)> = self
            .uploads
            .borrow()
            .iter()
            .map(|u| (u.id, attachments::title(&u.file), u.bar.clone()))
            .collect();
        for (id, title, bar) in uploading {
            let row = ui::plain_row().title_lines(1).build();
            row.set_title(&title);
            let icon = gtk::Image::from_icon_name("mail-attachment-symbolic");
            icon.add_css_class("dim-label");
            row.add_prefix(&icon);
            // The bar outlives the row a rebuild drops, since the timer
            // moves it; it leaves the old row's suffix box first.
            if let Some(old) = bar.parent().and_downcast::<gtk::Box>() {
                old.remove(&bar);
            }
            row.add_suffix(&bar);
            let cancel = gtk::Button::builder()
                .icon_name("process-stop-symbolic")
                .css_classes(["flat"])
                .valign(gtk::Align::Center)
                .tooltip_text(gettext("Cancel Upload"))
                .build();
            ui::name(
                &cancel,
                &fill(&gettext("Cancel upload of {file}"), &[("file", &title)]),
            );
            let weak = Rc::downgrade(self);
            cancel.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.cancel_upload(id);
                }
            });
            row.add_suffix(&cancel);
            group.add(&row);
            rows.push(row);
        }
        let shown = can_attach || !rows.is_empty();
        group.set_visible(shown);
        attach.set_visible(can_attach);
        *self.file_rows.borrow_mut() = rows;
    }

    /// "Attach File…": asks for Drive when the account has not granted
    /// it, and otherwise offers a file chooser and uploads what it picks.
    fn pick_file(self: &Rc<Self>) {
        let account = self.draft.borrow().account_id;
        if (self.attaching.withheld)(account) {
            (self.attaching.ask)(account);
            return;
        }
        let dialog = gtk::FileDialog::builder()
            .title(gettext("Attach File"))
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        let parent = Some(self.window.clone().upcast::<gtk::Window>());
        glib::spawn_future_local(async move {
            let Ok(file) = dialog.open_future(parent.as_ref()).await else {
                return;
            };
            let info = file
                .query_info_future(
                    "standard::size,standard::content-type,standard::display-name",
                    gtk::gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await;
            let Some(this) = weak.upgrade() else { return };
            let (Some(path), Ok(info)) = (file.path(), info) else {
                this.say_file_problem(&gettext(
                    "Penguin Mail can attach only a file saved on this computer.",
                ));
                return;
            };
            let mime = info
                .content_type()
                .and_then(|kind| gtk::gio::content_type_get_mime_type(&kind))
                .map(|m| m.to_string())
                .unwrap_or_else(|| "application/octet-stream".into());
            let waiting = Attachment {
                title: info.display_name().to_string(),
                mime_type: mime,
                waiting: Some(path.display().to_string()),
                share: Some(true),
                ..Attachment::default()
            };
            this.start_upload(account, waiting, u64::try_from(info.size()).unwrap_or(0));
        });
    }

    /// Uploads `file` for `account`, with a row that shows how far it got
    /// and a button that stops it.
    fn start_upload(self: &Rc<Self>, account: AccountId, file: Attachment, size: u64) {
        self.say_file_problem("");
        let id = self.next_upload.get();
        self.next_upload.set(id + 1);
        let sent = Arc::new(AtomicU64::new(0));
        let handle = (self.attaching.upload)(account, file.clone(), Arc::clone(&sent));
        let bar = gtk::ProgressBar::builder()
            .valign(gtk::Align::Center)
            .width_request(96)
            .build();
        ui::name(
            &bar,
            &fill(
                &gettext("Uploading {file}"),
                &[("file", &attachments::title(&file))],
            ),
        );
        self.uploads.borrow_mut().push(Upload {
            id,
            file,
            size,
            sent,
            abort: handle.abort_handle(),
            bar,
        });
        self.rebuild_files();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            let Some(this) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let uploads = this.uploads.borrow();
            let Some(upload) = uploads.iter().find(|u| u.id == id) else {
                return glib::ControlFlow::Break;
            };
            let sent = upload.sent.load(Ordering::SeqCst);
            match upload.size {
                0 => upload.bar.pulse(),
                size => upload
                    .bar
                    .set_fraction((sent as f64 / size as f64).min(1.0)),
            }
            glib::ControlFlow::Continue
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // An aborted upload answers an error here: Cancel, Save and the
            // window closing each took it off the list already.
            let Ok(answer) = handle.await else { return };
            let Some(this) = weak.upgrade() else { return };
            let Some(upload) = this.take_upload(id) else {
                return;
            };
            match answer {
                Uploaded::Done(done) => this.draft.borrow_mut().attach(done),
                // No network: the file waits, and the queue uploads it with
                // the event.
                Uploaded::Later => this.draft.borrow_mut().attach(upload.file),
                Uploaded::NeedsPermission => (this.attaching.ask)(account),
                Uploaded::Failed(reason) => this.say_file_problem(&fill(
                    &gettext("Could not attach {file}: {reason}"),
                    &[
                        ("file", &attachments::title(&upload.file)),
                        ("reason", &reason),
                    ],
                )),
            }
            this.rebuild_files();
        });
    }

    fn take_upload(&self, id: u64) -> Option<Upload> {
        let mut uploads = self.uploads.borrow_mut();
        let at = uploads.iter().position(|u| u.id == id)?;
        Some(uploads.remove(at))
    }

    fn cancel_upload(self: &Rc<Self>, id: u64) {
        if let Some(upload) = self.take_upload(id) {
            upload.abort.abort();
        }
        self.rebuild_files();
    }

    /// Stops the uploads still running and puts each file in the draft
    /// as waiting, for the queue to upload with the event.
    fn hand_uploads_to_queue(&self) {
        let uploads = self.uploads.take();
        for upload in uploads {
            upload.abort.abort();
            self.draft.borrow_mut().attach(upload.file);
        }
    }

    /// Says what went wrong with a file under the Attachments heading, or
    /// clears it for `""`.
    fn say_file_problem(&self, words: &str) {
        if let Some((group, _)) = self.files_group.borrow().as_ref() {
            group.set_description((!words.is_empty()).then_some(words));
        }
    }

    /// The Time zone the event's times are read in: the calendar's own
    /// until the person picks another, which then sticks through
    /// calendar changes. Its list is built when the editor opens.
    fn zone_row(self: &Rc<Self>) -> adw::ComboRow {
        let row = adw::ComboRow::builder()
            .title(gettext("Time zone"))
            .enable_search(true)
            .build();
        crate::ui::name_combo_row_items(&row);
        row.set_visible(!self.draft.borrow().all_day);
        row.set_sensitive(self.may(Part::Zone));
        let names: Vec<&str> = TZ_VARIANTS.iter().map(|tz| tz.name()).collect();
        row.set_model(Some(&gtk::StringList::new(&names)));
        row.set_expression(Some(&gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<gtk::Expression>,
            "string",
        )));
        let current = self.draft.borrow().shown_zone();
        if let Some(i) = TZ_VARIANTS.iter().position(|tz| *tz == current) {
            row.set_selected(i as u32);
        }
        let weak = Rc::downgrade(self);
        row.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            if let Some(tz) = TZ_VARIANTS.get(row.selected() as usize) {
                this.draft.borrow_mut().set_zone(*tz);
                this.zone_touched.set(true);
                this.show_start();
                this.show_end();
                // The timeline reads the day in the event's zone.
                this.refresh_schedule();
            }
        });
        *self.zone_row.borrow_mut() = Some(row.clone());
        row
    }

    // ---- Options ----

    /// The rarer choices, laid open: show as, private, the colour or
    /// category, and the meeting.
    fn options_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Options"))
            .build();

        let show_as = adw::ComboRow::builder()
            .title(gettext("Show as"))
            .sensitive(self.may(Part::Busy))
            .build();
        crate::ui::name_combo_row_items(&show_as);
        let weak = Rc::downgrade(self);
        show_as.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            let choice = this
                .show_as_list
                .borrow()
                .get(row.selected() as usize)
                .copied()
                .unwrap_or(Availability::Busy);
            this.draft.borrow_mut().set_availability(choice);
        });
        group.add(&show_as);
        self.show_as_row.replace(Some(show_as.clone()));
        self.kind_hidden.borrow_mut().push(show_as.upcast());

        let private = adw::SwitchRow::builder()
            .title(gettext("Private"))
            .subtitle(gettext(
                "Only people who can change this calendar see the details",
            ))
            .active(self.draft.borrow().private)
            .sensitive(self.may(Part::Private))
            .build();
        let weak = Rc::downgrade(self);
        private.connect_active_notify(move |row| {
            if let Some(this) = weak.upgrade() {
                this.draft.borrow_mut().private = row.is_active();
            }
        });
        group.add(&private);

        self.colour.row.set_sensitive(self.may(Part::Color));
        let weak = Rc::downgrade(self);
        self.colour.row.connect_selected_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.quiet.get() {
                return;
            }
            this.draft.borrow_mut().color = this.colour.value_at(row.selected());
        });
        group.add(&self.colour.row);

        let has_conference = self
            .draft
            .borrow()
            .base
            .as_ref()
            .and_then(|b| b.conference.clone());
        if let Some(link) = has_conference {
            let row = ui::plain_row()
                .title(words::conference_name(&link))
                .subtitle(link)
                .build();
            row.set_sensitive(self.may(Part::Meet));
            group.add(&row);
        } else {
            // `refresh_meeting` fills the row and decides when it shows.
            let row = adw::ComboRow::builder().build();
            // Before any text: a link or a plugin's error must not parse as
            // markup.
            row.set_use_markup(false);
            row.set_title(&gettext("Meeting"));
            crate::ui::name_combo_row_items(&row);
            let spinner = adw::Spinner::builder().visible(false).build();
            row.add_suffix(&spinner);
            row.set_sensitive(self.may(Part::Meet));
            let weak = Rc::downgrade(self);
            row.connect_selected_notify(move |row| {
                let Some(this) = weak.upgrade() else { return };
                if this.quiet.get() {
                    return;
                }
                let choice = this
                    .meeting_list
                    .borrow()
                    .get(row.selected() as usize)
                    .copied()
                    .unwrap_or(MeetingChoice::None);
                this.pick_meeting(choice);
            });
            group.add(&row);
            self.meeting_row.replace(Some((row, spinner)));
        }
        group
    }

    // ---- Show as & Color/Category ----

    fn refresh_show_as(&self) {
        let Some(row) = self.show_as_row.borrow().clone() else {
            return;
        };
        let provider = self.account_provider();
        let current = self.draft.borrow().availability();
        let mut list = draft::available_show_as(provider).to_vec();
        if !list.contains(&current) {
            list.push(current);
        }
        self.quiet.set(true);
        if *self.show_as_list.borrow() != list {
            let names: Vec<String> = list.iter().map(|a| a.label()).collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            row.set_model(Some(&gtk::StringList::new(&refs)));
            self.show_as_list.replace(list.clone());
        }
        let index = list.iter().position(|a| *a == current).unwrap_or(0) as u32;
        if row.selected() != index {
            row.set_selected(index);
        }
        self.quiet.set(false);
    }

    /// Fills the Color row, or Category on Outlook, for the draft's
    /// account and calendar, and shows it only where it offers a choice.
    fn refresh_color(&self) {
        let (account_id, calendar, current) = {
            let draft = self.draft.borrow();
            (
                draft.account_id,
                draft.calendar.clone(),
                draft.color.clone(),
            )
        };
        let provider = self.providers.get(&account_id).copied();
        let categories = self
            .categories
            .get(&account_id)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let calendar_colour = self
            .calendars
            .get(&(account_id, calendar))
            .map(|c| c.color.clone())
            .unwrap_or_default();
        self.quiet.set(true);
        let offers = self
            .colour
            .fill(provider, categories, &calendar_colour, current.as_deref());
        self.quiet.set(false);
        self.colour.row.set_visible(offers);
    }

    // ---- Scheduling ----

    /// The Scheduling group. Best times, which follows it, comes from
    /// [`Self::best_group`].
    fn schedule_group(self: &Rc<Self>) -> adw::PreferencesGroup {
        self.schedule.group.clone()
    }

    fn best_group(&self) -> adw::PreferencesGroup {
        self.schedule.best.clone()
    }

    /// Moves the event to start at `at`, as long as it was.
    fn move_start(self: &Rc<Self>, at: EpochMillis) {
        self.draft.borrow_mut().set_start(at);
        self.show_start();
        self.show_end();
        self.refresh_repeat_row(true);
        self.refresh_save();
        self.refresh_schedule();
    }

    /// Whether the Scheduling group shows: a timed event whose time the
    /// person may change, on an account whose server says when people
    /// are free.
    fn schedule_shown(&self) -> bool {
        let (account, all_day, event) = {
            let draft = self.draft.borrow();
            (
                draft.account_id,
                draft.all_day,
                draft.type_choice() == TypeChoice::Event,
            )
        };
        self.schedules.is_some()
            && event
            && !all_day
            && self.may(Part::When)
            && self.offers.get(&account).is_some_and(|o| o.free_busy)
    }

    /// The account and every day the event touches in its own zone
    /// ([`days_covered`]), for the timeline.
    fn day_span(&self) -> Span {
        let draft = self.draft.borrow();
        let (_, from, to) = days_covered(draft.start, draft.end, draft.rows_zone());
        (draft.account_id, from, to)
    }

    /// The account and the two weeks Best times looks through: from the
    /// start of the person's today, [`planner::HORIZON_DAYS`] days.
    fn horizon_span(&self) -> Span {
        let draft = self.draft.borrow();
        let zone = self.view_zone;
        let today = chrono::Utc::now().with_timezone(&zone).date_naive();
        let from = layout::instant_at(today, 0.0, &zone);
        let to = layout::instant_at(
            today + chrono::Duration::days(planner::HORIZON_DAYS),
            0.0,
            &zone,
        );
        (draft.account_id, from, to)
    }

    /// When the event being edited sat as it was opened, and who already
    /// had it on their calendar then, by lower-case address: the person
    /// and each guest who had not declined it. Their calendars report
    /// that slot as taken. `None` for a new event.
    fn own_slot(&self) -> Option<((EpochMillis, EpochMillis), HashSet<String>)> {
        let draft = self.draft.borrow();
        let base = draft.base.as_ref()?;
        let slot = draft
            .occurrence
            .as_ref()
            .map_or((base.start, base.end), |o| (o.start, o.end));
        let holders = base
            .guests
            .iter()
            .filter(|g| g.answer != Some(mailrs_domain::invitation::Answer::No))
            .map(|g| g.email.to_lowercase())
            .collect();
        Some((slot, holders))
    }

    /// The draft account's own address, when it has one.
    fn own_address(&self) -> Option<String> {
        let account = self.draft.borrow().account_id;
        self.addresses
            .get(&account)
            .filter(|a| !a.is_empty())
            .cloned()
    }

    fn answers(&self, over: Over) -> &RefCell<Answers> {
        match over {
            Over::Day => &self.day,
            Over::Horizon => &self.horizon,
        }
    }

    /// Shows the Scheduling and Best times groups for the draft's time
    /// and guests, after asking the server about anyone not asked about
    /// yet: over the two weeks, and over the event's own days too when
    /// they fall outside them.
    fn refresh_schedule(self: &Rc<Self>) {
        let shown = self.schedule_shown();
        self.schedule.group.set_visible(shown);
        if !shown {
            self.schedule.best.set_visible(false);
            return;
        }
        let horizon = self.horizon_span();
        let day = self.day_span();
        self.ask_over(Over::Horizon, horizon);
        if !covers(horizon, day) {
            self.ask_over(Over::Day, day);
        }
        self.show_schedule();
    }

    /// Asks the account's server, over `span`, about the person and each
    /// guest those answers hold nothing for and no ask is out for. A
    /// reply for answers that started again since is dropped.
    fn ask_over(self: &Rc<Self>, over: Over, span: Span) {
        let Some(ask) = self.schedules.clone() else {
            return;
        };
        let (account, from, to) = span;
        let mut wanted: Vec<String> = self.own_address().into_iter().collect();
        wanted.extend(self.draft.borrow().guests.iter().map(|g| g.email.clone()));
        let (generation, asked) = {
            let mut answers = self.answers(over).borrow_mut();
            answers.cover(account, from, to);
            answers.ask_for(wanted)
        };
        if asked.is_empty() {
            return;
        }
        let handle = ask(account, asked.clone(), from, to);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let reply = handle.await.ok().flatten();
            let Some(this) = weak.upgrade() else { return };
            let kept = this
                .answers(over)
                .borrow_mut()
                .take(generation, &asked, reply);
            if kept && this.schedule_shown() {
                this.show_schedule();
            }
        });
    }

    /// Draws the timeline, the person first and then each guest, and the
    /// best times over the two weeks for everyone whose calendar answered.
    fn show_schedule(self: &Rc<Self>) {
        let horizon_span = self.horizon_span();
        // A reply that came after midnight is for the two weeks from the
        // day before; ask for the new ones before showing anything.
        // Asking covers the new span at once, so this runs only once.
        if self.horizon.borrow().span() != Some(horizon_span) {
            if self.schedules.is_some() {
                self.refresh_schedule();
            }
            return;
        }
        let own = self.own_address();
        let own_slot = self.own_slot();
        let from_horizon = covers(horizon_span, self.day_span());
        let draft = self.draft.borrow();
        let horizon = self.horizon.borrow();
        let day = self.day.borrow();
        let timeline: &Answers = if from_horizon { &horizon } else { &day };
        // An event being edited is itself taken time on the calendars of
        // the person and the guests who had it. The servers say nothing of
        // which event a stretch is, so one stretch that is the event's own
        // slot, to the minute, goes for each of them: else every meeting
        // would clash with itself and offer to move. A guest added since
        // has no such stretch to lose.
        let busy_in = |answers: &Answers, address: &str, you: bool| {
            let key = address.to_lowercase();
            let slot = own_slot
                .as_ref()
                .filter(|(_, holders)| you || holders.contains(&key))
                .map(|(slot, _)| *slot);
            answers
                .get(&key)
                .and_then(|a| a.busy.clone())
                .map(|spans| without_slot(spans, slot))
        };
        // Who the event is for: the person, then each guest. An
        // organizer's own copy lists them among the guests.
        let mut who: Vec<(String, String, bool)> = Vec::new();
        if let Some(own) = &own {
            who.push((own.clone(), own.clone(), true));
        }
        for guest in &draft.guests {
            if own
                .as_ref()
                .is_some_and(|o| o.eq_ignore_ascii_case(&guest.email))
            {
                continue;
            }
            let name = guest.name.clone().unwrap_or_else(|| guest.email.clone());
            who.push((name, guest.email.clone(), false));
        }
        let people: Vec<Person> = who
            .iter()
            .map(|(name, address, you)| Person {
                name: name.clone(),
                address: address.clone(),
                you: *you,
                busy: busy_in(timeline, address, *you),
            })
            .collect();
        let zone = draft.rows_zone();
        self.schedule
            .show(&people, (draft.start, draft.end), zone, timeline.checking());

        // Best times, once there is someone to meet.
        if !who.iter().any(|(_, _, you)| !you) {
            self.schedule.best.set_visible(false);
            return;
        }
        self.schedule.best.set_visible(true);
        let mut taken: Vec<Weighed> = Vec::new();
        let mut left_out = Vec::new();
        // Someone still being asked about could be busy at any time
        // offered, so nothing is offered until everyone has answered.
        let waiting = who
            .iter()
            .any(|(_, address, _)| horizon.get(address).is_none());
        for (name, address, you) in &who {
            let Some(answer) = horizon.get(address) else {
                continue;
            };
            match busy_in(&horizon, address, *you) {
                Some(busy) => {
                    // The person's own hours come from Preferences.
                    let hours = answer
                        .working
                        .as_ref()
                        .filter(|_| !you)
                        .and_then(|w| Some((w.hours, w.zone.parse::<Tz>().ok()?)));
                    let shown = if *you { gettext("You") } else { name.clone() };
                    taken.push((
                        busy,
                        hours,
                        Named {
                            name: shown,
                            you: *you,
                        },
                    ));
                }
                None if !you => left_out.push(name.clone()),
                None => {}
            }
        }
        let calendars: Vec<planner::Calendar> = taken
            .iter()
            .map(|(busy, hours, _)| planner::Calendar {
                busy: busy.as_slice(),
                hours: *hours,
            })
            .collect();
        let named: Vec<Named> = taken.iter().map(|(_, _, n)| n.clone()).collect();
        let now = chrono::Utc::now();
        let picks = if waiting || calendars.is_empty() {
            Vec::new()
        } else {
            // The person's working hours, lunch and days are their own,
            // on their own clock; the rows show the times in the event's.
            planner::best_times(&planner::Wanted {
                calendars: &calendars,
                length: draft.end - draft.start,
                from: now.timestamp_millis().max(horizon_span.1),
                to: horizon_span.2,
                zone: self.view_zone,
                own: self.own_hours,
                asked: draft.start,
            })
        };
        let weak = Rc::downgrade(self);
        let take: Rc<dyn Fn(EpochMillis)> = Rc::new(move |at| {
            if let Some(this) = weak.upgrade() {
                this.move_start(at);
            }
        });
        self.schedule.show_best(
            &picks,
            &named,
            zone,
            now.with_timezone(&zone).date_naive(),
            draft.start,
            &left_out,
            waiting,
            take,
        );
    }

    // ---- Meeting ----

    /// Lists the Meeting row's choices for the draft's calendar and keeps
    /// the pick the new list still holds; an own call the calendar does
    /// not offer goes back to None. Until the person picks, a new
    /// invitation's row follows its account's Teams default
    /// ([`Draft::settle_meeting`]). The row shows only when it offers more
    /// than None, and never for out of office or focus time, which take no
    /// call.
    fn refresh_meeting(self: &Rc<Self>) {
        let Some((row, _)) = self.meeting_row.borrow().clone() else {
            return;
        };
        let typed = self.draft.borrow().kind.decline().is_some() && self.account_offers().declines;
        let (own, was) = {
            let mut draft = self.draft.borrow_mut();
            let key = (draft.account_id, draft.calendar.clone());
            let own = draft.own_calls(self.calendars.get(&key));
            draft.settle_meeting(own, self.teams_defaults.contains(&key.0));
            // Read before the rebuild below, which moves the selection. A
            // row nobody has picked from shows what the draft settled on.
            let list = self.meeting_list.borrow();
            let list = if draft.meeting_picked { &list[..] } else { &[] };
            (own, pick_before(list, row.selected(), &draft.meeting))
        };
        let list = meeting_choices(own, self.meetings.providers.len());
        let index = if typed { 0 } else { index_of(&list, was) };
        if index == 0 && was != MeetingChoice::None {
            self.stop_making();
            self.draft.borrow_mut().meeting = Meeting::None;
        }
        // Rebuilding the model runs the row's handler, which the quiet
        // flag holds off.
        self.quiet.set(true);
        if *self.meeting_list.borrow() != list {
            let names: Vec<String> = list
                .iter()
                .map(|c| meeting_words(*c, &self.meetings.providers))
                .collect();
            let refs: Vec<&str> = names.iter().map(String::as_str).collect();
            row.set_model(Some(&gtk::StringList::new(&refs)));
            self.meeting_list.replace(list.clone());
        }
        if row.selected() != index {
            row.set_selected(index);
        }
        self.quiet.set(false);
        // A call asked for on a patch of one occurrence would reach that
        // occurrence alone; offering it there would read as changing the
        // whole series.
        let in_series = self
            .draft
            .borrow()
            .occurrence
            .as_ref()
            .is_some_and(|o| mailrs_domain::calendar::series::in_series(&o.event));
        row.set_visible(!typed && !in_series && list.len() > 1);
        self.refresh_save();
    }

    /// Puts the Meeting row's pick in the draft. A plugin's fixed link
    /// goes in at once; a plugin command starts making one.
    fn pick_meeting(self: &Rc<Self>, choice: MeetingChoice) {
        self.stop_making();
        let meeting = match choice {
            MeetingChoice::None => Meeting::None,
            MeetingChoice::Own(own) => Meeting::Own(own),
            MeetingChoice::Provider(index) => match &self.meetings.providers[index].link {
                MeetingLink::Fixed(link) => {
                    if let Some((row, _)) = self.meeting_row.borrow().as_ref() {
                        row.set_subtitle(link);
                    }
                    Meeting::Link(link.clone())
                }
                MeetingLink::Command { .. } => {
                    self.make_meeting(index);
                    Meeting::None
                }
            },
        };
        self.draft.borrow_mut().pick_meeting(meeting);
        self.refresh_save();
    }

    /// Stops the meeting command still running and clears what the row
    /// says about it.
    fn stop_making(&self) {
        if let Some((_, abort)) = self.making.take() {
            // shortcut: a meeting the service already made stays there, since plugins have no delete command; add one when a provider leaves rooms behind that people notice.
            abort.abort();
        }
        if let Some((row, spinner)) = self.meeting_row.borrow().as_ref() {
            spinner.set_visible(false);
            row.set_subtitle("");
        }
    }

    /// Runs provider `index`'s command for the draft, with a spinner on the
    /// row and Save held until it answers. An answer that arrives after
    /// another pick, or after the window closed, is dropped.
    fn make_meeting(self: &Rc<Self>, index: usize) {
        let Some((row, spinner)) = self.meeting_row.borrow().clone() else {
            return;
        };
        let payload = {
            let draft = self.draft.borrow();
            MeetingPayload {
                title: draft.title.trim().to_string(),
                start: draft.start,
                end: draft.end,
                zone: draft.zone.clone(),
                all_day: draft.all_day,
            }
        };
        let handle = (self.meetings.make)(self.meetings.providers[index].clone(), payload);
        let id = self.next_making.get();
        self.next_making.set(id + 1);
        self.making.replace(Some((id, handle.abort_handle())));
        spinner.set_visible(true);
        row.set_subtitle(&gettext("Making a meeting link…"));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // An aborted command answers an error here: a new pick and the
            // window closing each took it off already.
            let Ok(answer) = handle.await else { return };
            let Some(this) = weak.upgrade() else { return };
            if this
                .making
                .borrow()
                .as_ref()
                .is_none_or(|(running, _)| *running != id)
            {
                return;
            }
            this.making.take();
            spinner.set_visible(false);
            match answer {
                Ok(Some(link)) => {
                    row.set_subtitle(&link);
                    this.draft.borrow_mut().meeting = Meeting::Link(link);
                }
                failed => {
                    let reason = failed
                        .err()
                        .unwrap_or_else(|| gettext("The plugin gave no meeting link"));
                    let words = fill(
                        &gettext("Plugin failed: {reason}"),
                        &[("reason", &clipped(&reason))],
                    );
                    this.quiet.set(true);
                    row.set_selected(0);
                    this.quiet.set(false);
                    row.set_subtitle(&words);
                    row.upcast_ref::<gtk::Widget>()
                        .announce(&words, gtk::AccessibleAnnouncementPriority::Medium);
                }
            }
            this.refresh_save();
        });
    }
}

/// The Meeting row's choices: None, the calendar's own call service when
/// it has one, then each plugin provider in order.
fn meeting_choices(own: Option<OwnCalls>, providers: usize) -> Vec<MeetingChoice> {
    std::iter::once(MeetingChoice::None)
        .chain(own.map(MeetingChoice::Own))
        .chain((0..providers).map(MeetingChoice::Provider))
        .collect()
}

/// The Meeting row's pick before a refill: the choice it shows, or while
/// nobody has picked from it the call the draft asks for.
fn pick_before(list: &[MeetingChoice], selected: u32, meeting: &Meeting) -> MeetingChoice {
    match list.get(selected as usize) {
        Some(choice) => *choice,
        None => match meeting {
            Meeting::Own(own) => MeetingChoice::Own(*own),
            _ => MeetingChoice::None,
        },
    }
}

/// Where `pick` sits in `list`. An own call matches whichever service the
/// calendar has, and a choice the list lost falls back to None.
fn index_of(list: &[MeetingChoice], pick: MeetingChoice) -> u32 {
    list.iter()
        .position(|choice| match (choice, pick) {
            (MeetingChoice::Own(_), MeetingChoice::Own(_)) => true,
            (choice, pick) => *choice == pick,
        })
        .unwrap_or(0) as u32
}

fn meeting_words(choice: MeetingChoice, providers: &[PluginMeetingProvider]) -> String {
    match choice {
        MeetingChoice::None => gettext("None"),
        // Brands, so not translated.
        MeetingChoice::Own(OwnCalls::Meet) => "Google Meet".into(),
        MeetingChoice::Own(OwnCalls::Teams) => "Microsoft Teams".into(),
        MeetingChoice::Provider(index) => providers[index].name.clone(),
    }
}

/// A plugin's reason short enough to read out: it is the last line its
/// script printed, which can run on.
fn clipped(reason: &str) -> String {
    const MOST: usize = 200;
    if reason.len() <= MOST {
        return reason.to_string();
    }
    format!("{}…", &reason[..reason.floor_char_boundary(MOST)])
}

const FREQUENCIES: [Frequency; 4] = [
    Frequency::Daily,
    Frequency::Weekly,
    Frequency::Monthly,
    Frequency::Yearly,
];

const WEEK: [Weekday; 7] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
    Weekday::Sat,
    Weekday::Sun,
];

/// The Decline row's choices, in the order it lists them.
const DECLINES: [Declines; 3] = [Declines::Nothing, Declines::New, Declines::All];

/// The Type row's name for `choice`.
fn type_words(choice: TypeChoice) -> String {
    match choice {
        TypeChoice::Event => gettext("Event"),
        TypeChoice::Focus => gettext("Focus time"),
        TypeChoice::OutOfOffice => gettext("Out of office"),
    }
}

/// The Repeats row's index for `repeat` among `presets`: its position, or
/// the row after them ("Custom…") for one none of them shows.
fn repeat_index(presets: &[Repeat], repeat: &Repeat) -> u32 {
    presets
        .iter()
        .position(|p| p == repeat)
        .map_or(presets.len() as u32, |i| i as u32)
}

fn frequency_index(frequency: Frequency) -> u32 {
    FREQUENCIES
        .iter()
        .position(|f| *f == frequency)
        .unwrap_or(1) as u32
}

fn unit_model(every: u32) -> gtk::StringList {
    let names = [
        ngettext("day", "days", every),
        ngettext("week", "weeks", every),
        ngettext("month", "months", every),
        ngettext("year", "years", every),
    ];
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    gtk::StringList::new(&refs)
}

/// A weekday's full name. The same words the invitation card's recurrence
/// line already uses (`domain/src/invitation/recurrence.rs`), read
/// through plain `gettext` rather than through a second function, so the
/// template gains no new msgid for them.
fn weekday_name(day: Weekday) -> String {
    match day {
        Weekday::Mon => gettext("Monday"),
        Weekday::Tue => gettext("Tuesday"),
        Weekday::Wed => gettext("Wednesday"),
        Weekday::Thu => gettext("Thursday"),
        Weekday::Fri => gettext("Friday"),
        Weekday::Sat => gettext("Saturday"),
        Weekday::Sun => gettext("Sunday"),
    }
}

fn first_letter(word: &str) -> String {
    word.chars().next().map(String::from).unwrap_or_default()
}

/// A reminder row's title and subtitle. The drop-down beside the title
/// shows the time, so the title names the row's role rather than saying
/// the time again.
fn reminder_row_words(method: ReminderMethod) -> (String, Option<String>) {
    let subtitle = (method == ReminderMethod::Email).then(|| gettext("By email"));
    (gettext("Reminder"), subtitle)
}

/// The Reminders group's description: a sentence while the event keeps
/// its calendar's reminders, and nothing once the person has changed them.
fn reminders_description(inherited: bool) -> Option<String> {
    inherited.then(|| gettext("Uses the calendar's default"))
}

/// `REMINDER_CHOICES` with `minutes` added when it is not already one of
/// them, sorted.
fn reminder_choice_values(minutes: u32) -> Vec<u32> {
    let mut values: Vec<u32> = REMINDER_CHOICES.to_vec();
    if !values.contains(&minutes) {
        values.push(minutes);
        values.sort_unstable();
    }
    values
}

/// A button showing a date that opens a calendar in a popover.
fn date_button(
    day: NaiveDate,
    spoken: &str,
    on_pick: impl Fn(NaiveDate) + 'static,
) -> gtk::MenuButton {
    let calendar = gtk::Calendar::new();
    crate::ui::set_calendar_date(&calendar, &day_to_glib(day));
    let button = gtk::MenuButton::builder()
        .label(format_date(day))
        .popover(&gtk::Popover::builder().child(&calendar).build())
        .valign(gtk::Align::Center)
        .build();
    ui::name(&button, spoken);
    let shown = button.clone();
    calendar.connect_day_selected(move |calendar| {
        let picked = calendar.date();
        if let Some(day) = NaiveDate::from_ymd_opt(
            picked.year(),
            picked.month() as u32,
            picked.day_of_month() as u32,
        ) {
            shown.set_label(&format_date(day));
            shown.popdown();
            on_pick(day);
        }
    });
    button
}

/// `day` as GLib's own `gtk::Calendar` reads it, noon so no zone's
/// rounding moves it to the day before or after.
pub(super) fn day_to_glib(day: NaiveDate) -> glib::DateTime {
    glib::DateTime::from_local(day.year(), day.month() as i32, day.day() as i32, 12, 0, 0.0)
        .expect("a real date")
}

fn format_date(day: NaiveDate) -> String {
    mailrs_client::format::short_date(day, chrono::Local::now().date_naive())
}

pub(super) fn time_dropdown(current: NaiveTime) -> gtk::DropDown {
    let times = draft::time_choices(current);
    let names: Vec<String> = times
        .iter()
        .map(|&t| mailrs_client::clock_format::time_text(t))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    // Centred like the date button beside it: a drop-down left to fill
    // stretches to the row's full height and stands taller than the button.
    let drop = gtk::DropDown::builder()
        .model(&gtk::StringList::new(&refs))
        .enable_search(true)
        .valign(gtk::Align::Center)
        .build();
    drop.set_expression(Some(&time_expression()));
    if let Some(i) = times.iter().position(|t| *t == current) {
        drop.set_selected(i as u32);
    }
    drop
}

/// What a time drop-down's search reads: the string each row shows. Without
/// an expression, typing in the search matches nothing.
fn time_expression() -> gtk::Expression {
    gtk::PropertyExpression::new(
        gtk::StringObject::static_type(),
        None::<gtk::Expression>,
        "string",
    )
    .upcast()
}

fn zone_tag_label() -> gtk::Label {
    gtk::Label::builder()
        .valign(gtk::Align::Center)
        .css_classes(["dim-label"])
        .visible(false)
        .build()
}

/// The short name of `zone` at `at` ("UTC", "CET"), or `None` when its clock
/// reads the same as the system zone's `local` at that instant.
fn zone_tag(zone: Tz, local: Tz, at: EpochMillis) -> Option<String> {
    let instant = chrono::DateTime::from_timestamp_millis(at)?;
    let there = instant.with_timezone(&zone);
    (there.offset().fix() != instant.with_timezone(&local).offset().fix())
        .then(|| there.format("%Z").to_string())
}

/// The time an open `gtk::DropDown` built by [`time_dropdown`] holds now,
/// read back from its shown string.
pub(super) fn selected_time(drop: &gtk::DropDown) -> Option<NaiveTime> {
    let text = drop
        .selected_item()
        .and_downcast::<gtk::StringObject>()?
        .string();
    mailrs_client::clock_format::parse_time_text(&text)
}

pub(super) fn select_time(drop: &gtk::DropDown, time: NaiveTime) {
    let times = draft::time_choices(time);
    let names: Vec<String> = times
        .iter()
        .map(|&t| mailrs_client::clock_format::time_text(t))
        .collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    drop.set_model(Some(&gtk::StringList::new(&refs)));
    if let Some(i) = times.iter().position(|t| *t == time) {
        drop.set_selected(i as u32);
    }
}

/// The key the Calendar row's model holds for a calendar: its account
/// and id, which together name it, since two accounts can share a
/// calendar id.
/// Whether the Calendar row is a choice: always for a new event, and for
/// an existing one only when the person may move it (`may_move`) and its
/// account moves events between calendars at all.
fn picks_calendar(is_new: bool, may_move: bool, account_moves: bool) -> bool {
    is_new || (may_move && account_moves)
}

fn calendar_key(account: AccountId, id: &str) -> String {
    format!("{account}\u{1f}{id}")
}

/// The entry `key` names among the Calendar row's choices.
fn calendar_entry<'a>(
    entries: &'a [(AccountId, String, Calendar)],
    key: &str,
) -> Option<&'a (AccountId, String, Calendar)> {
    entries
        .iter()
        .find(|(account, _, c)| calendar_key(*account, &c.id) == key)
}

/// The Calendar row's per-item widget: a colour swatch and a two-line
/// label, filled in by [`fill_calendar_item`]. Built once per list item
/// and reused as the item scrolls, the way `gtk::SignalListItemFactory`
/// expects.
fn calendar_item_widget() -> gtk::Box {
    let row = gtk::Box::builder()
        .spacing(8)
        .valign(gtk::Align::Center)
        .build();
    // `checkbutton.calendar-check` is the sidebar's own rule for this
    // dot (`app/data/style.css`); a plain `gtk::Box` has no hook for it,
    // so a real (non-interactive) check button reuses that rule rather
    // than adding a second one this task's file list has no room for.
    let dot = gtk::CheckButton::builder()
        .active(true)
        .can_focus(false)
        .can_target(false)
        .build();
    // Decorative: the row's own name already says which calendar it is,
    // so a screen reader gets nothing more from a dot it cannot press.
    dot.set_accessible_role(gtk::AccessibleRole::Presentation);
    let names = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .valign(gtk::Align::Center)
        .build();
    let name = gtk::Label::builder().xalign(0.0).build();
    let address = gtk::Label::builder()
        .xalign(0.0)
        .css_classes(["dim-label", "caption"])
        .build();
    names.append(&name);
    names.append(&address);
    row.append(&dot);
    row.append(&names);
    row
}

fn fill_calendar_item(item: &gtk::Widget, calendar: &Calendar, address: &str) {
    let Some(row) = item.clone().downcast::<gtk::Box>().ok() else {
        return;
    };
    let Some(dot) = row.first_child().and_downcast::<gtk::CheckButton>() else {
        return;
    };
    dot.set_css_classes(&["calendar-check", &tint::css_class(&calendar.color)]);
    if let Some(names) = row
        .first_child()
        .and_then(|d| d.next_sibling())
        .and_downcast::<gtk::Box>()
    {
        if let Some(name) = names.first_child().and_downcast::<gtk::Label>() {
            name.set_label(&calendar.name);
        }
        if let Some(address_label) = names
            .first_child()
            .and_then(|n| n.next_sibling())
            .and_downcast::<gtk::Label>()
        {
            address_label.set_label(address);
        }
    }
    ui::name(
        item,
        &fill(
            &gettext("{name}, {address}"),
            &[("name", &calendar.name), ("address", address)],
        ),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_being_edited_is_not_its_own_clash() {
        let taken = |start, end| BusySpan {
            start,
            end,
            kind: calendar::BusyKind::Busy,
        };
        let spans = vec![taken(10, 20), taken(10, 25), taken(30, 40)];
        assert_eq!(
            without_slot(spans.clone(), Some((10, 20))),
            vec![taken(10, 25), taken(30, 40)],
            "only the stretch that is the event's own slot goes"
        );
        assert_eq!(
            without_slot(spans.clone(), None),
            spans,
            "a new event keeps them all"
        );
        assert_eq!(
            without_slot(vec![taken(10, 20), taken(10, 20)], Some((10, 20))),
            vec![taken(10, 20)],
            "a second booking at the same times is a real clash"
        );
    }

    #[test]
    fn a_zone_other_than_the_systems_is_named_beside_the_time() {
        let at = 1_791_214_200_000; // 2026-10-05 15:30 UTC
        let (utc, berlin) = (chrono_tz::UTC, chrono_tz::Europe::Berlin);
        assert_eq!(zone_tag(utc, berlin, at).as_deref(), Some("UTC"));
        assert_eq!(zone_tag(berlin, utc, at).as_deref(), Some("CEST"));
        assert_eq!(zone_tag(berlin, berlin, at), None);
    }

    fn calendar(id: &str, name: &str) -> Calendar {
        Calendar {
            id: id.into(),
            name: name.into(),
            ..Calendar::default()
        }
    }

    fn entries() -> Vec<(AccountId, String, Calendar)> {
        vec![
            (
                1,
                "me@example.com".into(),
                calendar("me@example.com", "Personal"),
            ),
            (2, "me@work.pt".into(), calendar("team", "Design team")),
            (1, "me@example.com".into(), calendar("family", "Family")),
        ]
    }

    #[test]
    fn a_reminder_row_leaves_the_time_to_its_drop_down() {
        // The drop-down shows "10 minutes before"; a title saying it too
        // read the time twice.
        assert_eq!(
            reminder_row_words(ReminderMethod::Notification),
            (gettext("Reminder"), None)
        );
        assert_eq!(
            reminder_row_words(ReminderMethod::Email),
            (gettext("Reminder"), Some(gettext("By email")))
        );
    }

    #[test]
    fn reminders_left_to_the_calendar_say_so_in_a_sentence() {
        assert_eq!(
            reminders_description(true).as_deref(),
            Some("Uses the calendar's default")
        );
        assert_eq!(reminders_description(false), None);
    }

    #[test]
    fn an_existing_event_picks_its_calendar_only_where_events_move() {
        assert!(
            picks_calendar(true, false, false),
            "a new event always picks"
        );
        assert!(picks_calendar(false, true, true));
        assert!(
            !picks_calendar(false, true, false),
            "an account that cannot move events shows a label"
        );
        assert!(
            !picks_calendar(false, false, true),
            "a guest's event stays put"
        );
    }

    #[test]
    fn a_calendar_row_item_finds_its_entry_by_key_not_by_position() {
        let entries = entries();
        let key = calendar_key(1, "family");
        let (account, _, found) = calendar_entry(&entries, &key).expect("the key names an entry");
        assert_eq!((*account, found.name.as_str()), (1, "Family"));
    }

    #[test]
    fn the_meeting_row_keeps_its_pick_across_accounts() {
        use MeetingChoice::{None, Own, Provider};
        let google = meeting_choices(Some(OwnCalls::Meet), 2);
        assert_eq!(
            google,
            [None, Own(OwnCalls::Meet), Provider(0), Provider(1)]
        );
        let outlook = meeting_choices(Option::None, 2);
        let work = meeting_choices(Some(OwnCalls::Teams), 2);
        assert_eq!(outlook, [None, Provider(0), Provider(1)]);
        assert_eq!(
            index_of(&outlook, Own(OwnCalls::Meet)),
            0,
            "Outlook.com makes no call of its own"
        );
        assert_eq!(
            work[index_of(&work, Own(OwnCalls::Meet)) as usize],
            Own(OwnCalls::Teams),
            "Microsoft 365 makes Teams instead"
        );
        assert_eq!(
            outlook[index_of(&outlook, Provider(1)) as usize],
            Provider(1)
        );
        assert_eq!(google[index_of(&google, Provider(1)) as usize], Provider(1));
        assert_eq!(index_of(&google, None), 0);
        assert_eq!(index_of(&meeting_choices(Option::None, 0), Provider(0)), 0);
    }

    #[test]
    fn the_meeting_row_opens_on_the_call_a_waiting_event_asks_for() {
        let work = meeting_choices(Some(OwnCalls::Teams), 1);
        let unfilled = gtk::INVALID_LIST_POSITION;
        let first = pick_before(&[], unfilled, &Meeting::Own(OwnCalls::Teams));
        assert_eq!(
            work[index_of(&work, first) as usize],
            MeetingChoice::Own(OwnCalls::Teams)
        );
        assert_eq!(
            pick_before(&[], unfilled, &Meeting::None),
            MeetingChoice::None
        );
        // Once filled, the row's own pick counts.
        assert_eq!(
            pick_before(&work, 0, &Meeting::Own(OwnCalls::Teams)),
            MeetingChoice::None
        );
    }

    #[test]
    fn a_long_plugin_reason_is_clipped_on_a_character() {
        assert_eq!(clipped("no token"), "no token");
        let long = "é".repeat(150);
        let short = clipped(&long);
        assert!(short.len() <= 200 + '…'.len_utf8());
        assert!(short.ends_with("é…"));
    }

    #[test]
    fn the_same_calendar_id_on_two_accounts_keeps_two_keys() {
        assert_ne!(calendar_key(1, "team"), calendar_key(2, "team"));
        assert!(calendar_entry(&entries(), &calendar_key(1, "team")).is_none());
    }
}
