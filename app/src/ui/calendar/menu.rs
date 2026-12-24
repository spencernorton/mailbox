//! Outlook-style context menus for calendar events and empty time slots.
//!
//! Pure helpers build a declarative plan ([`EventMenuPlan`], [`SlotMenuPlan`])
//! and formatted copy/email summaries so every visibility and labeling rule
//! runs under plain unit tests without a display. [`EventMenu`] and
//! [`SlotMenu`] wrap one shared `gtk::PopoverMenu` each, parented to the
//! calendar card so reloads never leave a menu dangling.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::{NaiveDate, TimeZone};
use gtk::{gdk, gio, glib, graphene};
use mailrs_domain::calendar::{EVENT_COLORS, Event, Kind, Occurrence};
use mailrs_domain::invitation::Answer;
use mailrs_domain::translate::{fill, gettext};
use mailrs_domain::{AccountId, EpochMillis, Provider};

use super::draft::{self, Availability, Editing, TypeChoice};
use crate::ui::safe_popover::safe_popup;
use mailrs_client::calendar_words as words;

/// The eleven Google event color names, in [`EVENT_COLORS`] order.
pub(super) fn event_color_names() -> Vec<String> {
    vec![
        gettext("Lavender"),
        gettext("Sage"),
        gettext("Grape"),
        gettext("Flamingo"),
        gettext("Banana"),
        gettext("Tangerine"),
        gettext("Peacock"),
        gettext("Graphite"),
        gettext("Blueberry"),
        gettext("Basil"),
        gettext("Tomato"),
    ]
}

/// Everything the event context menu needs to decide which sections and
/// actions to show.
#[derive(Debug, Clone)]
pub struct EventMenuContext {
    pub occurrence: Occurrence,
    pub editing: Editing,
    pub provider: Option<Provider>,
    /// Account's Outlook master categories `(display_name, #rrggbb)`.
    pub categories: Vec<(String, String)>,
    pub has_writable_calendar: bool,
    pub has_mail_account: bool,
    pub proposable: bool,
    pub join_label: Option<String>,
    pub join_url: Option<String>,
    /// True when opened from the `EventPopover` header button so "View Details"
    /// is omitted (details are already open).
    pub from_popover: bool,
}

/// Pure, testable description of an event context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventMenuPlan {
    pub edit_label: Option<String>,
    pub add_attendees: bool,
    pub view_details: bool,
    pub grant_access: bool,
    pub join_label: Option<String>,
    pub respond: bool,
    pub current_answer: Option<Answer>,
    pub propose: bool,
    pub show_as: Vec<Availability>,
    pub current_show_as: Availability,
    pub color_title: Option<String>,
    pub colors: Vec<(String, String)>,
    pub current_color: String,
    pub show_private: bool,
    pub is_private: bool,
    pub duplicate: bool,
    pub email_attendees: bool,
    pub email_organizer: bool,
    pub forward: bool,
    pub delete_label: Option<String>,
}

/// Where an empty-slot context menu was opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotTarget {
    Timed { start: EpochMillis, end: EpochMillis },
    AllDay { day: NaiveDate },
    MonthDay { day: NaiveDate },
}

impl SlotTarget {
    pub fn day(self, zone: &impl TimeZone) -> NaiveDate {
        match self {
            SlotTarget::Timed { start, .. } => chrono::DateTime::<chrono::Utc>::from_timestamp_millis(start)
                .map(|t| t.with_timezone(zone).date_naive())
                .unwrap_or_else(|| chrono::Local::now().date_naive()),
            SlotTarget::AllDay { day } | SlotTarget::MonthDay { day } => day,
        }
    }
}

/// Pure, testable description of an empty-slot context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotMenuPlan {
    pub new_event: bool,
    pub quick_add: bool,
    pub new_all_day: bool,
    pub new_focus: bool,
    pub new_away: bool,
    pub open_day: bool,
    pub time_options: bool,
}

/// Actions dispatched by [`EventMenu`].
pub enum EventAction {
    Edit(Occurrence),
    AddAttendees(Occurrence),
    ViewDetails(Occurrence, Option<gtk::Widget>),
    GrantAccess(AccountId),
    Join(String),
    CopyLink(String),
    Answer(Occurrence, Answer),
    AnswerWithNote(Occurrence, Option<gtk::Widget>),
    Propose(Occurrence),
    ShowAs(Occurrence, Availability),
    SetColor(Occurrence, Option<String>),
    SetPrivate(Occurrence, bool),
    Duplicate(Occurrence),
    EmailAttendees(Occurrence),
    EmailOrganizer(Occurrence),
    Forward(Occurrence),
    CopyDetails(Occurrence),
    Delete(Occurrence),
}

/// Actions dispatched by [`SlotMenu`].
pub enum SlotAction {
    NewEvent(SlotTarget),
    QuickAdd(SlotTarget),
    NewAllDay(NaiveDate),
    NewTyped(SlotTarget, TypeChoice),
    GoToToday,
    OpenDay(NaiveDate),
    TimeOptions(gtk::Widget, f64, f64),
}

/// Primary action label for editing an event.
pub fn edit_label(editing: Editing) -> Option<String> {
    match editing {
        Editing::Whole => Some(gettext("Edit…")),
        Editing::Guest => Some(gettext("Edit Personal Settings…")),
        Editing::NeedsPermission | Editing::None => None,
    }
}

/// Destructive action label, distinguishing cancelling a meeting with guests,
/// deleting a solo event, and removing an invitation copy.
pub fn delete_label(editing: Editing, event: &Event) -> Option<String> {
    match editing {
        Editing::Whole if event.guests.iter().any(|g| !g.me) => {
            Some(gettext("Cancel Meeting…"))
        }
        Editing::Whole => Some(gettext("Delete")),
        Editing::Guest => Some(gettext("Remove from Calendar")),
        Editing::NeedsPermission | Editing::None => None,
    }
}

/// Whether the event accepts attendees in the editor.
pub fn can_add_attendees(editing: Editing, event: &Event, provider: Option<Provider>) -> bool {
    editing == Editing::Whole
        && !event.kind.made_elsewhere()
        && (event.kind == Kind::Event
            || (provider == Some(Provider::Microsoft)
                && matches!(event.kind, Kind::OutOfOffice(_))))
}

/// The organizer's email address when someone else organizes `event`.
pub fn organizer_email(event: &Event) -> Option<String> {
    if let Some(guest) = event.guests.iter().find(|g| g.organizer && !g.me)
        && !guest.email.trim().is_empty()
    {
        return Some(guest.email.clone());
    }
    let org = event.organizer.as_deref()?.trim();
    if org.is_empty() {
        return None;
    }
    let is_me = event
        .guests
        .iter()
        .any(|g| g.me && g.email.eq_ignore_ascii_case(org));
    (!is_me).then(|| org.to_string())
}

/// Deduplicated email addresses of all participants other than the current user.
pub fn other_attendee_emails(event: &Event) -> Vec<String> {
    let mut emails: Vec<String> = Vec::new();
    let push_unique = |list: &mut Vec<String>, addr: &str| {
        let trimmed = addr.trim();
        if !trimmed.is_empty() && !list.iter().any(|e| e.eq_ignore_ascii_case(trimmed)) {
            list.push(trimmed.to_string());
        }
    };
    for guest in &event.guests {
        if !guest.me {
            push_unique(&mut emails, &guest.email);
        }
    }
    if let Some(org) = organizer_email(event) {
        push_unique(&mut emails, &org);
    }
    emails
}

/// Color or Outlook category choices `(display_name, #rrggbb)` for `provider`.
///
/// On Microsoft accounts, only synced master categories can be written back to
/// Graph's `categories` array; when none are cached, the submenu stays hidden.
pub fn color_choices(
    provider: Option<Provider>,
    categories: &[(String, String)],
) -> Vec<(String, String)> {
    if provider == Some(Provider::Microsoft) {
        return categories.to_vec();
    }
    event_color_names()
        .into_iter()
        .zip(EVENT_COLORS.iter().map(|(_, hex)| (*hex).to_string()))
        .collect()
}

/// Plain-text summary of `o` for `Copy Details` and `Forward…`.
pub fn event_summary_text<Z: TimeZone>(
    o: &Occurrence,
    calendar_name: &str,
    zone: &Z,
) -> String
where
    Z::Offset: std::fmt::Display,
{
    let event = &o.event;
    let mut lines = Vec::new();
    if !event.title.trim().is_empty() {
        lines.push(event.title.trim().to_string());
    }
    let when = words::when_words(o, zone);
    if !when.is_empty() {
        lines.push(fill(&gettext("When: {when}"), &[("when", &when)]));
    }
    let event_zone: chrono_tz::Tz = event.zone.parse().unwrap_or_else(|_| draft::local_zone());
    if let Some(repeats) = words::series_words(&event.rules, o.start, event_zone) {
        lines.push(fill(&gettext("Repeats: {repeats}"), &[("repeats", &repeats)]));
    }
    if !event.place.trim().is_empty() {
        lines.push(fill(
            &gettext("Location: {place}"),
            &[("place", event.place.trim())],
        ));
    }
    if let Some(join) = mailrs_client::meeting::join(event)
        && !event.place.contains(&join.url)
    {
        lines.push(fill(&gettext("Meeting link: {url}"), &[("url", &join.url)]));
    }
    if !calendar_name.trim().is_empty() {
        lines.push(fill(
            &gettext("Calendar: {calendar}"),
            &[("calendar", calendar_name.trim())],
        ));
    }
    let people: Vec<String> = event
        .guests
        .iter()
        .map(|g| match g.name.as_deref() {
            Some(name) if !name.trim().is_empty() => format!("{} <{}>", name.trim(), g.email),
            _ => g.email.clone(),
        })
        .collect();
    if !people.is_empty() {
        lines.push(fill(
            &gettext("Attendees: {people}"),
            &[("people", &people.join(", "))],
        ));
    }
    let notes = mailrs_mime::notes::text(&event.description);
    if !notes.trim().is_empty() {
        lines.push(String::new());
        lines.push(notes.trim().to_string());
    }
    lines.join("\n")
}

/// Computes the full event context menu structure from `ctx`.
pub fn event_menu_plan(ctx: &EventMenuContext) -> EventMenuPlan {
    let event = &ctx.occurrence.event;
    let editable = matches!(ctx.editing, Editing::Whole | Editing::Guest);
    let limited = draft::limited(event);
    let google_strict_kind =
        event.kind.decline().is_some() && ctx.provider != Some(Provider::Microsoft);
    let show_as = if editable && !google_strict_kind {
        draft::available_show_as(ctx.provider).to_vec()
    } else {
        Vec::new()
    };
    let colors = if editable {
        color_choices(ctx.provider, &ctx.categories)
    } else {
        Vec::new()
    };
    let color_title = (!colors.is_empty()).then(|| {
        if ctx.provider == Some(Provider::Microsoft) {
            gettext("Categorize")
        } else {
            gettext("Color")
        }
    });
    let current_color = event
        .color
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let others = other_attendee_emails(event);
    let org = organizer_email(event);
    let email_organizer = ctx.has_mail_account && limited && org.is_some();
    let email_attendees = ctx.has_mail_account && !others.is_empty() && (!limited || others.len() > 1);

    EventMenuPlan {
        edit_label: edit_label(ctx.editing),
        add_attendees: can_add_attendees(ctx.editing, event, ctx.provider),
        view_details: !ctx.from_popover,
        grant_access: ctx.editing == Editing::NeedsPermission,
        join_label: ctx.join_url.as_ref().and(ctx.join_label.clone()),
        respond: limited && ctx.editing != Editing::None,
        current_answer: event.my_answer,
        propose: limited && ctx.proposable,
        show_as,
        current_show_as: Availability::from_event(event),
        color_title,
        colors,
        current_color,
        show_private: ctx.editing == Editing::Whole,
        is_private: event.private,
        duplicate: ctx.has_writable_calendar && !event.kind.made_elsewhere(),
        email_attendees,
        email_organizer,
        forward: ctx.has_mail_account,
        delete_label: delete_label(ctx.editing, event),
    }
}

/// Computes the empty-slot context menu structure.
pub fn slot_menu_plan(
    target: SlotTarget,
    has_writable_calendar: bool,
    offered_types: &[TypeChoice],
) -> SlotMenuPlan {
    SlotMenuPlan {
        new_event: has_writable_calendar,
        quick_add: has_writable_calendar
            && matches!(target, SlotTarget::Timed { .. } | SlotTarget::MonthDay { .. }),
        new_all_day: has_writable_calendar,
        new_focus: has_writable_calendar && offered_types.contains(&TypeChoice::Focus),
        new_away: has_writable_calendar && offered_types.contains(&TypeChoice::OutOfOffice),
        open_day: matches!(target, SlotTarget::MonthDay { .. }),
        time_options: matches!(target, SlotTarget::Timed { .. } | SlotTarget::AllDay { .. }),
    }
}

fn answer_target(answer: Option<Answer>) -> &'static str {
    match answer {
        Some(Answer::Yes) => "yes",
        Some(Answer::Maybe) => "maybe",
        Some(Answer::No) => "no",
        None => "",
    }
}

fn parse_answer(value: &str) -> Option<Answer> {
    match value {
        "yes" => Some(Answer::Yes),
        "maybe" => Some(Answer::Maybe),
        "no" => Some(Answer::No),
        _ => None,
    }
}

type EventActionBuilder = Box<dyn Fn(&EventMenuContext, Option<gtk::Widget>) -> Option<EventAction>>;
type SlotActionBuilder = Box<dyn Fn(SlotTarget, Option<gtk::Widget>, f64, f64) -> Option<SlotAction>>;
type SlotAnchor = (SlotTarget, glib::WeakRef<gtk::Widget>, f64, f64);

/// Shared right-click / keyboard context menu for calendar events.
pub struct EventMenu {
    popover: gtk::PopoverMenu,
    actions: gio::SimpleActionGroup,
    current: RefCell<Option<(EventMenuContext, Option<glib::WeakRef<gtk::Widget>>)>>,
    on_action: Rc<dyn Fn(EventAction)>,
}

impl EventMenu {
    pub fn new(
        parent: &impl IsA<gtk::Widget>,
        on_action: impl Fn(EventAction) + 'static,
    ) -> Rc<EventMenu> {
        let popover = gtk::PopoverMenu::from_model_full(
            &gio::Menu::new(),
            gtk::PopoverMenuFlags::NESTED,
        );
        crate::ui::name_menu_items(&popover);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_parent(parent);
        let actions = gio::SimpleActionGroup::new();
        popover.insert_action_group("calmenu", Some(&actions));
        Rc::new(EventMenu {
            popover,
            actions,
            current: RefCell::new(None),
            on_action: Rc::new(on_action),
        })
    }

    pub fn hide(&self) {
        self.popover.popdown();
    }

    /// Rebuilds the actions and menu model for `ctx` and opens the popover
    /// at `point` inside `anchor` (or pointing at `anchor`'s bounds when
    /// opened via keyboard or the popover's More button).
    pub fn show(
        self: &Rc<Self>,
        anchor: &gtk::Widget,
        point: Option<(f64, f64)>,
        ctx: EventMenuContext,
    ) {
        let plan = event_menu_plan(&ctx);
        let anchor_weak = anchor.downgrade();
        self.current.replace(Some((ctx, Some(anchor_weak))));
        self.install_actions(&plan);
        let model = build_event_menu(&plan);
        self.popover.set_menu_model(Some(&model));
        point_popover(&self.popover, anchor, point);
        let _ = safe_popup(&self.popover);
    }

    fn install_actions(self: &Rc<Self>, plan: &EventMenuPlan) {
        for name in [
            "edit",
            "add-attendees",
            "view",
            "grant",
            "join",
            "copy-link",
            "answer",
            "answer-note",
            "propose",
            "show-as",
            "color",
            "private",
            "duplicate",
            "email-attendees",
            "email-organizer",
            "forward",
            "copy-details",
            "delete",
        ] {
            self.actions.remove_action(name);
        }

        let add_simple = |name: &str, f: EventActionBuilder| {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                let Some(this) = weak.upgrade() else { return };
                let current = this.current.borrow().clone();
                let Some((ctx, anchor)) = current else { return };
                if let Some(ev) = f(&ctx, anchor.and_then(|w| w.upgrade())) {
                    (this.on_action)(ev);
                }
            });
            self.actions.add_action(&action);
        };

        add_simple("edit", Box::new(|ctx, _| Some(EventAction::Edit(ctx.occurrence.clone()))));
        add_simple(
            "add-attendees",
            Box::new(|ctx, _| Some(EventAction::AddAttendees(ctx.occurrence.clone()))),
        );
        add_simple(
            "view",
            Box::new(|ctx, anchor| Some(EventAction::ViewDetails(ctx.occurrence.clone(), anchor))),
        );
        add_simple(
            "grant",
            Box::new(|ctx, _| Some(EventAction::GrantAccess(ctx.occurrence.account_id))),
        );
        add_simple(
            "join",
            Box::new(|ctx, _| ctx.join_url.clone().map(EventAction::Join)),
        );
        add_simple(
            "copy-link",
            Box::new(|ctx, _| ctx.join_url.clone().map(EventAction::CopyLink)),
        );
        add_simple(
            "answer-note",
            Box::new(|ctx, anchor| Some(EventAction::AnswerWithNote(ctx.occurrence.clone(), anchor))),
        );
        add_simple(
            "propose",
            Box::new(|ctx, _| Some(EventAction::Propose(ctx.occurrence.clone()))),
        );
        add_simple(
            "duplicate",
            Box::new(|ctx, _| Some(EventAction::Duplicate(ctx.occurrence.clone()))),
        );
        add_simple(
            "email-attendees",
            Box::new(|ctx, _| Some(EventAction::EmailAttendees(ctx.occurrence.clone()))),
        );
        add_simple(
            "email-organizer",
            Box::new(|ctx, _| Some(EventAction::EmailOrganizer(ctx.occurrence.clone()))),
        );
        add_simple(
            "forward",
            Box::new(|ctx, _| Some(EventAction::Forward(ctx.occurrence.clone()))),
        );
        add_simple(
            "copy-details",
            Box::new(|ctx, _| Some(EventAction::CopyDetails(ctx.occurrence.clone()))),
        );
        add_simple(
            "delete",
            Box::new(|ctx, _| Some(EventAction::Delete(ctx.occurrence.clone()))),
        );

        let answer = gio::SimpleAction::new_stateful(
            "answer",
            Some(glib::VariantTy::STRING),
            &answer_target(plan.current_answer).to_variant(),
        );
        let weak = Rc::downgrade(self);
        answer.connect_activate(move |action, param| {
            let Some(this) = weak.upgrade() else { return };
            let Some(picked) = param.and_then(|v| v.str()).and_then(parse_answer) else {
                return;
            };
            action.set_state(&answer_target(Some(picked)).to_variant());
            let current = this.current.borrow().clone();
            if let Some((ctx, _)) = current {
                (this.on_action)(EventAction::Answer(ctx.occurrence, picked));
            }
        });
        self.actions.add_action(&answer);

        let show_as = gio::SimpleAction::new_stateful(
            "show-as",
            Some(glib::VariantTy::STRING),
            &plan.current_show_as.as_str().to_variant(),
        );
        let weak = Rc::downgrade(self);
        show_as.connect_activate(move |action, param| {
            let Some(this) = weak.upgrade() else { return };
            let Some(avail) = param.and_then(|v| v.str()).and_then(Availability::from_str) else {
                return;
            };
            action.set_state(&avail.as_str().to_variant());
            let current = this.current.borrow().clone();
            if let Some((ctx, _)) = current {
                (this.on_action)(EventAction::ShowAs(ctx.occurrence, avail));
            }
        });
        self.actions.add_action(&show_as);

        let color = gio::SimpleAction::new_stateful(
            "color",
            Some(glib::VariantTy::STRING),
            &plan.current_color.to_variant(),
        );
        let weak = Rc::downgrade(self);
        color.connect_activate(move |action, param| {
            let Some(this) = weak.upgrade() else { return };
            let Some(value) = param.and_then(|v| v.str()) else {
                return;
            };
            action.set_state(&value.to_variant());
            let chosen = (!value.is_empty()).then(|| value.to_string());
            let current = this.current.borrow().clone();
            if let Some((ctx, _)) = current {
                (this.on_action)(EventAction::SetColor(ctx.occurrence, chosen));
            }
        });
        self.actions.add_action(&color);

        let private = gio::SimpleAction::new_stateful("private", None, &plan.is_private.to_variant());
        let weak = Rc::downgrade(self);
        private.connect_activate(move |action, _| {
            let Some(this) = weak.upgrade() else { return };
            let next = !action
                .state()
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false);
            action.set_state(&next.to_variant());
            let current = this.current.borrow().clone();
            if let Some((ctx, _)) = current {
                (this.on_action)(EventAction::SetPrivate(ctx.occurrence, next));
            }
        });
        self.actions.add_action(&private);
    }
}

fn build_event_menu(plan: &EventMenuPlan) -> gio::Menu {
    let root = gio::Menu::new();

    // Section 1: Open / Edit / Add Attendees / Join
    let primary = gio::Menu::new();
    if let Some(label) = &plan.edit_label {
        primary.append(Some(label), Some("calmenu.edit"));
    }
    if plan.add_attendees {
        primary.append(Some(&gettext("Add Attendees…")), Some("calmenu.add-attendees"));
    }
    if plan.view_details {
        primary.append(Some(&gettext("View Details")), Some("calmenu.view"));
    }
    if plan.grant_access {
        primary.append(
            Some(&gettext("Grant Calendar Access…")),
            Some("calmenu.grant"),
        );
    }
    if let Some(join_label) = &plan.join_label {
        primary.append(Some(join_label), Some("calmenu.join"));
        primary.append(
            Some(&gettext("Copy Meeting Link")),
            Some("calmenu.copy-link"),
        );
    }
    if primary.n_items() > 0 {
        root.append_section(None, &primary);
    }

    // Section 2: Respond (for invitations)
    if plan.respond {
        let respond_section = gio::Menu::new();
        let respond = gio::Menu::new();
        let choices = gio::Menu::new();
        for (label, target) in [
            (gettext("Accept"), "yes"),
            (gettext("Tentative"), "maybe"),
            (gettext("Decline"), "no"),
        ] {
            let item = gio::MenuItem::new(Some(&label), None);
            item.set_action_and_target_value(Some("calmenu.answer"), Some(&target.to_variant()));
            choices.append_item(&item);
        }
        respond.append_section(None, &choices);
        let extra = gio::Menu::new();
        extra.append(
            Some(&gettext("Respond with Note…")),
            Some("calmenu.answer-note"),
        );
        if plan.propose {
            extra.append(Some(&gettext("Propose New Time…")), Some("calmenu.propose"));
        }
        respond.append_section(None, &extra);
        respond_section.append_submenu(Some(&gettext("Respond")), &respond);
        root.append_section(None, &respond_section);
    }

    // Section 3: Show As / Categorize (or Color) / Private
    let organize = gio::Menu::new();
    if !plan.show_as.is_empty() {
        let sub = gio::Menu::new();
        for &avail in &plan.show_as {
            let item = gio::MenuItem::new(Some(&avail.label()), None);
            item.set_action_and_target_value(
                Some("calmenu.show-as"),
                Some(&avail.as_str().to_variant()),
            );
            sub.append_item(&item);
        }
        organize.append_submenu(Some(&gettext("Show As")), &sub);
    }
    if let Some(title) = &plan.color_title {
        let sub = gio::Menu::new();
        let entries = gio::Menu::new();
        for (name, hex) in &plan.colors {
            let item = gio::MenuItem::new(Some(name), None);
            item.set_action_and_target_value(
                Some("calmenu.color"),
                Some(&hex.to_ascii_lowercase().to_variant()),
            );
            entries.append_item(&item);
        }
        sub.append_section(None, &entries);
        let clear = gio::Menu::new();
        let item = gio::MenuItem::new(Some(&gettext("Calendar Color")), None);
        item.set_action_and_target_value(Some("calmenu.color"), Some(&"".to_variant()));
        clear.append_item(&item);
        sub.append_section(None, &clear);
        organize.append_submenu(Some(title), &sub);
    }
    if plan.show_private {
        organize.append(Some(&gettext("Private")), Some("calmenu.private"));
    }
    if organize.n_items() > 0 {
        root.append_section(None, &organize);
    }

    // Section 4: Duplicate / Email / Forward / Copy Details
    let share = gio::Menu::new();
    if plan.duplicate {
        share.append(Some(&gettext("Duplicate…")), Some("calmenu.duplicate"));
    }
    if plan.email_attendees {
        share.append(
            Some(&gettext("Email Attendees…")),
            Some("calmenu.email-attendees"),
        );
    }
    if plan.email_organizer {
        share.append(
            Some(&gettext("Email Organizer…")),
            Some("calmenu.email-organizer"),
        );
    }
    if plan.forward {
        share.append(Some(&gettext("Forward…")), Some("calmenu.forward"));
    }
    share.append(Some(&gettext("Copy Details")), Some("calmenu.copy-details"));
    if share.n_items() > 0 {
        root.append_section(None, &share);
    }

    // Section 5: Delete / Cancel Meeting / Remove from Calendar
    if let Some(label) = &plan.delete_label {
        let danger = gio::Menu::new();
        danger.append(Some(label), Some("calmenu.delete"));
        root.append_section(None, &danger);
    }

    root
}

/// Shared right-click context menu for empty time slots and day cells.
pub struct SlotMenu {
    popover: gtk::PopoverMenu,
    actions: gio::SimpleActionGroup,
    current: RefCell<Option<SlotAnchor>>,
    on_action: Rc<dyn Fn(SlotAction)>,
}

impl SlotMenu {
    pub fn new(
        parent: &impl IsA<gtk::Widget>,
        on_action: impl Fn(SlotAction) + 'static,
    ) -> Rc<SlotMenu> {
        let popover = gtk::PopoverMenu::from_model_full(
            &gio::Menu::new(),
            gtk::PopoverMenuFlags::NESTED,
        );
        crate::ui::name_menu_items(&popover);
        popover.set_has_arrow(false);
        popover.set_halign(gtk::Align::Start);
        popover.set_parent(parent);
        let actions = gio::SimpleActionGroup::new();
        popover.insert_action_group("calslot", Some(&actions));
        let menu = Rc::new(SlotMenu {
            popover,
            actions,
            current: RefCell::new(None),
            on_action: Rc::new(on_action),
        });
        menu.install_actions();
        menu
    }

    pub fn hide(&self) {
        self.popover.popdown();
    }

    pub fn show(
        &self,
        anchor: &gtk::Widget,
        x: f64,
        y: f64,
        target: SlotTarget,
        has_writable_calendar: bool,
        offered_types: &[TypeChoice],
    ) {
        let plan = slot_menu_plan(target, has_writable_calendar, offered_types);
        self.current
            .replace(Some((target, anchor.downgrade(), x, y)));
        let model = build_slot_menu(&plan);
        self.popover.set_menu_model(Some(&model));
        point_popover(&self.popover, anchor, Some((x, y)));
        let _ = safe_popup(&self.popover);
    }

    fn install_actions(self: &Rc<Self>) {
        let add = |name: &str, f: SlotActionBuilder| {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                let Some(this) = weak.upgrade() else { return };
                let current = this.current.borrow().clone();
                let Some((target, anchor, x, y)) = current else {
                    return;
                };
                if let Some(ev) = f(target, anchor.upgrade(), x, y) {
                    (this.on_action)(ev);
                }
            });
            self.actions.add_action(&action);
        };

        add(
            "new-event",
            Box::new(|target, _, _, _| Some(SlotAction::NewEvent(target))),
        );
        add(
            "quick-add",
            Box::new(|target, _, _, _| Some(SlotAction::QuickAdd(target))),
        );
        add(
            "new-all-day",
            Box::new(|target, _, _, _| Some(SlotAction::NewAllDay(target.day(&chrono::Local)))),
        );
        add(
            "new-focus",
            Box::new(|target, _, _, _| Some(SlotAction::NewTyped(target, TypeChoice::Focus))),
        );
        add(
            "new-away",
            Box::new(|target, _, _, _| Some(SlotAction::NewTyped(target, TypeChoice::OutOfOffice))),
        );
        add("today", Box::new(|_, _, _, _| Some(SlotAction::GoToToday)));
        add(
            "open-day",
            Box::new(|target, _, _, _| Some(SlotAction::OpenDay(target.day(&chrono::Local)))),
        );
        add(
            "time-options",
            Box::new(|_, anchor, x, y| anchor.map(|w| SlotAction::TimeOptions(w, x, y))),
        );
    }
}

fn build_slot_menu(plan: &SlotMenuPlan) -> gio::Menu {
    let root = gio::Menu::new();
    let create = gio::Menu::new();
    if plan.new_event {
        create.append(Some(&gettext("New Event…")), Some("calslot.new-event"));
    }
    if plan.quick_add {
        create.append(Some(&gettext("Quick Add…")), Some("calslot.quick-add"));
    }
    if plan.new_all_day {
        create.append(
            Some(&gettext("New All-Day Event…")),
            Some("calslot.new-all-day"),
        );
    }
    if plan.new_focus {
        create.append(
            Some(&gettext("New Focus Time…")),
            Some("calslot.new-focus"),
        );
    }
    if plan.new_away {
        create.append(
            Some(&gettext("New Out of Office…")),
            Some("calslot.new-away"),
        );
    }
    if create.n_items() > 0 {
        root.append_section(None, &create);
    }

    let nav = gio::Menu::new();
    nav.append(Some(&gettext("Go to Today")), Some("calslot.today"));
    if plan.open_day {
        nav.append(Some(&gettext("Open Day View")), Some("calslot.open-day"));
    }
    if plan.time_options {
        nav.append(
            Some(&gettext("Time Options…")),
            Some("calslot.time-options"),
        );
    }
    root.append_section(None, &nav);
    root
}

fn point_popover(popover: &gtk::PopoverMenu, anchor: &gtk::Widget, point: Option<(f64, f64)>) {
    let Some(parent) = popover.parent() else {
        return;
    };
    match point {
        Some((x, y)) => {
            popover.set_has_arrow(false);
            if let Some(p) = anchor.compute_point(&parent, &graphene::Point::new(x as f32, y as f32))
            {
                popover.set_pointing_to(Some(&gdk::Rectangle::new(
                    p.x().round() as i32,
                    p.y().round() as i32,
                    1,
                    1,
                )));
            }
        }
        None => {
            popover.set_has_arrow(true);
            if let Some(bounds) = anchor.compute_bounds(&parent) {
                popover.set_pointing_to(Some(&gdk::Rectangle::new(
                    bounds.x().round() as i32,
                    bounds.y().round() as i32,
                    bounds.width().round().max(1.0) as i32,
                    bounds.height().round().max(1.0) as i32,
                )));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use chrono::{TimeZone, Utc};
    use mailrs_domain::calendar::{Decline, Guest, Status};

    use super::*;

    fn sample_occurrence(event: Event) -> Occurrence {
        Occurrence {
            account_id: 1,
            start: event.start,
            end: event.end,
            event: Arc::new(event),
        }
    }

    fn base_ctx(event: Event, editing: Editing, provider: Option<Provider>) -> EventMenuContext {
        EventMenuContext {
            occurrence: sample_occurrence(event),
            editing,
            provider,
            categories: vec![
                ("Work".into(), "#004e8c".into()),
                ("Personal".into(), "#47d041".into()),
            ],
            has_writable_calendar: true,
            has_mail_account: true,
            proposable: false,
            join_label: None,
            join_url: None,
            from_popover: false,
        }
    }

    #[test]
    fn organizer_meeting_offers_edit_add_attendees_cancel_and_email_attendees() {
        mailrs_domain::translate::set_date_locale("en_US");
        let event = Event {
            title: "Sprint planning".into(),
            busy: true,
            guests: vec![
                Guest {
                    email: "me@example.com".into(),
                    me: true,
                    organizer: true,
                    ..Default::default()
                },
                Guest {
                    email: "alex@example.com".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let plan = event_menu_plan(&base_ctx(event, Editing::Whole, Some(Provider::Microsoft)));
        assert_eq!(plan.edit_label.as_deref(), Some("Edit…"));
        assert!(plan.add_attendees);
        assert!(plan.view_details);
        assert!(!plan.respond);
        assert_eq!(
            plan.show_as,
            vec![
                Availability::Free,
                Availability::Tentative,
                Availability::Busy,
                Availability::OutOfOffice,
            ]
        );
        assert_eq!(plan.color_title.as_deref(), Some("Categorize"));
        assert_eq!(plan.colors.len(), 2);
        assert!(plan.show_private);
        assert!(plan.duplicate);
        assert!(plan.email_attendees);
        assert!(!plan.email_organizer);
        assert!(plan.forward);
        assert_eq!(plan.delete_label.as_deref(), Some("Cancel Meeting…"));
    }

    #[test]
    fn guest_invitation_offers_respond_personal_settings_remove_and_email_organizer() {
        let event = Event {
            title: "Vendor demo".into(),
            busy: true,
            status: Status::Tentative,
            my_answer: Some(Answer::Maybe),
            organizer: Some("alice@vendor.com".into()),
            guests: vec![
                Guest {
                    email: "alice@vendor.com".into(),
                    organizer: true,
                    ..Default::default()
                },
                Guest {
                    email: "me@example.com".into(),
                    me: true,
                    answer: Some(Answer::Maybe),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut ctx = base_ctx(event, Editing::Guest, Some(Provider::Microsoft));
        ctx.proposable = true;
        let plan = event_menu_plan(&ctx);
        assert_eq!(plan.edit_label.as_deref(), Some("Edit Personal Settings…"));
        assert!(!plan.add_attendees);
        assert!(plan.respond);
        assert_eq!(plan.current_answer, Some(Answer::Maybe));
        assert!(plan.propose);
        assert_eq!(plan.current_show_as, Availability::Tentative);
        assert!(!plan.show_private);
        assert!(plan.email_organizer);
        assert!(
            !plan.email_attendees,
            "one-on-one invitation needs only Email Organizer"
        );
        assert_eq!(plan.delete_label.as_deref(), Some("Remove from Calendar"));
    }

    #[test]
    fn google_event_shows_google_colors_and_free_or_busy() {
        let event = Event {
            title: "Dentist".into(),
            busy: false,
            ..Default::default()
        };
        let plan = event_menu_plan(&base_ctx(event, Editing::Whole, Some(Provider::Gmail)));
        assert_eq!(plan.show_as, vec![Availability::Free, Availability::Busy]);
        assert_eq!(plan.current_show_as, Availability::Free);
        assert_eq!(plan.color_title.as_deref(), Some("Color"));
        assert_eq!(plan.colors.len(), EVENT_COLORS.len());
        assert_eq!(plan.delete_label.as_deref(), Some("Delete"));
    }

    #[test]
    fn microsoft_without_categories_omits_categorize_submenu() {
        let mut ctx = base_ctx(Event::default(), Editing::Whole, Some(Provider::Microsoft));
        ctx.categories.clear();
        let plan = event_menu_plan(&ctx);
        assert_eq!(plan.color_title, None);
        assert!(plan.colors.is_empty());
    }

    #[test]
    fn readonly_event_still_allows_view_copy_duplicate_and_forward() {
        let event = Event {
            title: "Company holiday".into(),
            ..Default::default()
        };
        let plan = event_menu_plan(&base_ctx(event, Editing::None, Some(Provider::Microsoft)));
        assert_eq!(plan.edit_label, None);
        assert_eq!(plan.delete_label, None);
        assert!(!plan.add_attendees);
        assert!(plan.view_details);
        assert!(plan.show_as.is_empty());
        assert!(plan.duplicate);
        assert!(plan.forward);
    }

    #[test]
    fn google_focus_time_hides_add_attendees_and_show_as() {
        let event = Event {
            title: "Focus time".into(),
            kind: Kind::Focus(Decline::default()),
            ..Default::default()
        };
        let plan = event_menu_plan(&base_ctx(event, Editing::Whole, Some(Provider::Gmail)));
        assert!(!plan.add_attendees);
        assert!(plan.show_as.is_empty());
    }

    #[test]
    fn slot_menu_adapts_to_grid_strip_and_month() {
        let day = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let types = [TypeChoice::Event, TypeChoice::OutOfOffice];
        let timed = slot_menu_plan(
            SlotTarget::Timed {
                start: 0,
                end: 1_800_000,
            },
            true,
            &types,
        );
        assert!(timed.new_event && timed.quick_add && timed.new_all_day);
        assert!(!timed.new_focus && timed.new_away);
        assert!(timed.time_options && !timed.open_day);

        let month = slot_menu_plan(SlotTarget::MonthDay { day }, true, &types);
        assert!(month.new_event && month.quick_add && month.open_day && !month.time_options);

        let strip = slot_menu_plan(SlotTarget::AllDay { day }, true, &types);
        assert!(strip.new_event && !strip.quick_add && strip.time_options);
    }

    #[test]
    fn event_summary_formats_title_time_place_link_attendees_and_notes() {
        mailrs_domain::translate::set_date_locale("en_US");
        let start = Utc
            .with_ymd_and_hms(2026, 12, 7, 15, 0, 0)
            .unwrap()
            .timestamp_millis();
        let event = Event {
            title: "Design review".into(),
            start,
            end: start + 3_600_000,
            zone: "UTC".into(),
            place: "Room A".into(),
            conference: Some("https://teams.microsoft.com/l/meetup-join/abc".into()),
            description: "<p>Bring slides.</p>".into(),
            guests: vec![Guest {
                email: "alex@example.com".into(),
                name: Some("Alex".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = event_summary_text(&sample_occurrence(event), "Work", &Utc);
        assert!(text.contains("Design review"));
        assert!(text.contains("Location: Room A"));
        assert!(text.contains("Meeting link: https://teams.microsoft.com/l/meetup-join/abc"));
        assert!(text.contains("Calendar: Work"));
        assert!(text.contains("Attendees: Alex <alex@example.com>"));
        assert!(text.contains("Bring slides."));
    }
}
