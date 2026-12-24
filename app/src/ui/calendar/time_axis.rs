//! Calendar Y-axis time options: additional time zones, time zone header
//! labels, and the right-click popover on the Day/Week time gutter.
//!
//! Pure formatting, DST-aware hour conversion, and zone search live at the
//! top of the module so they run under unit tests without a display; the GTK
//! header builder and [`TimeOptionsPopover`] sit below them.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

use adw::prelude::*;
use chrono::{LocalResult, Locale, NaiveDate, Offset, TimeZone};
use chrono_tz::{TZ_VARIANTS, Tz};
use gtk::{gdk, graphene};
use mailrs_domain::calendar::clock::{ClockFormat, format_time};
use mailrs_domain::translate::{date_locale, fill, gettext};

use super::time_grid::{GUTTER, SECONDARY_GUTTER};
use crate::ui::safe_popover::safe_popup;
use mailrs_client::settings::{CalendarClock, Change, MAX_SECONDARY_TIME_ZONES, Settings};

/// Common world time zones offered before the user types a search query,
/// ordered West-to-East around UTC so adding a zone takes a single click.
const POPULAR_ZONES: &[Tz] = &[
    Tz::Pacific__Honolulu,
    Tz::America__Los_Angeles,
    Tz::America__Denver,
    Tz::America__Chicago,
    Tz::America__New_York,
    Tz::UTC,
    Tz::Europe__London,
    Tz::Europe__Paris,
    Tz::Europe__Berlin,
    Tz::Asia__Dubai,
    Tz::Asia__Kolkata,
    Tz::Asia__Singapore,
    Tz::Asia__Tokyo,
    Tz::Australia__Sydney,
];

/// Maximum number of matches rendered inside the popover's scrollable zone list.
const SEARCH_RESULT_LIMIT: usize = 40;

/// The computer's active IANA time zone.
pub fn local_zone() -> Tz {
    mailrs_domain::calendar::local::zone()
}

/// Parses configured additional time zone names, filtering out invalid entries,
/// duplicates, and `local` itself, capped at [`MAX_SECONDARY_TIME_ZONES`].
pub fn parse_secondary(names: &[String], local: Tz) -> Vec<Tz> {
    let mut zones = Vec::with_capacity(names.len().min(MAX_SECONDARY_TIME_ZONES));
    for raw in names {
        let Ok(tz) = raw.trim().parse::<Tz>() else {
            continue;
        };
        if tz == local || zones.contains(&tz) {
            continue;
        }
        zones.push(tz);
        if zones.len() >= MAX_SECONDARY_TIME_ZONES {
            break;
        }
    }
    zones
}

/// The date whose DST rules govern secondary hour labels and abbreviations:
/// `today` when the visible range contains it, otherwise the range's first day.
pub fn reference_day(days: &[NaiveDate], today: NaiveDate) -> NaiveDate {
    if days.contains(&today) {
        today
    } else {
        days.first().copied().unwrap_or(today)
    }
}

/// An instant near noon in `tz` on `day`, avoiding DST transition hours.
fn sample_in_zone(tz: Tz, day: NaiveDate) -> chrono::DateTime<Tz> {
    let noon = day.and_hms_opt(12, 0, 0).expect("12:00:00 is valid");
    match tz.from_local_datetime(&noon) {
        LocalResult::Single(dt) | LocalResult::Ambiguous(dt, _) => dt,
        LocalResult::None => {
            let later = day.and_hms_opt(14, 0, 0).expect("14:00:00 is valid");
            tz.from_local_datetime(&later)
                .earliest()
                .unwrap_or_else(|| noon.and_utc().with_timezone(&tz))
        }
    }
}

/// Seconds east of UTC for `tz` on `day`.
pub fn zone_offset_secs(tz: Tz, day: NaiveDate) -> i32 {
    sample_in_zone(tz, day).offset().fix().local_minus_utc()
}

/// Formats a UTC offset in seconds as `"UTC"`, `"UTC-7"`, `"UTC+5:30"`, etc.
pub fn format_utc_offset(offset_secs: i32) -> String {
    if offset_secs == 0 {
        return "UTC".to_string();
    }
    let sign = if offset_secs > 0 { '+' } else { '-' };
    let abs = offset_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    if mins == 0 {
        format!("UTC{sign}{hours}")
    } else {
        format!("UTC{sign}{hours}:{mins:02}")
    }
}

/// Short time zone abbreviation for the Y-axis column header on `day` (e.g.
/// `"MST"`, `"EST"`, `"GMT"`, `"UTC"`, falling back to `"UTC+4"` when tzdata
/// only provides a numeric offset).
pub fn zone_abbrev(tz: Tz, day: NaiveDate) -> String {
    if tz == Tz::UTC || tz == Tz::Etc__UTC {
        return "UTC".to_string();
    }
    let dt = sample_in_zone(tz, day);
    let raw = dt.format("%Z").to_string();
    if raw.is_empty() || raw.starts_with('+') || raw.starts_with('-') {
        format_utc_offset(dt.offset().fix().local_minus_utc())
    } else {
        raw
    }
}

/// Friendly display name for `tz`: `"America/New_York"` -> `"New York"`,
/// `"America/Argentina/Buenos_Aires"` -> `"Buenos Aires"`, `"UTC"` -> `"UTC"`.
pub fn zone_city(tz: Tz) -> String {
    if tz == Tz::UTC || tz == Tz::Etc__UTC {
        return "UTC".to_string();
    }
    let name = tz.name();
    let leaf = name.rsplit('/').next().unwrap_or(name);
    leaf.replace('_', " ")
}

/// Subtitle line for a zone row: `"EST · UTC-5 · America/New_York"` (or
/// `"UTC · Coordinated Universal Time"` for UTC).
pub fn zone_detail(tz: Tz, day: NaiveDate) -> String {
    if tz == Tz::UTC || tz == Tz::Etc__UTC {
        return gettext("Coordinated Universal Time");
    }
    let abbrev = zone_abbrev(tz, day);
    let offset = format_utc_offset(zone_offset_secs(tz, day));
    if abbrev == offset {
        format!("{offset} · {}", tz.name())
    } else {
        format!("{abbrev} · {offset} · {}", tz.name())
    }
}

/// Concise offset tag for picker rows: `"EST · UTC-5"` or `"UTC+4"`.
pub fn zone_badge(tz: Tz, day: NaiveDate) -> String {
    let abbrev = zone_abbrev(tz, day);
    let offset = format_utc_offset(zone_offset_secs(tz, day));
    if abbrev == offset {
        offset
    } else {
        format!("{abbrev} · {offset}")
    }
}

/// Tooltip text for a Y-axis time zone header label.
pub fn zone_tooltip(tz: Tz, day: NaiveDate) -> String {
    if tz == Tz::UTC || tz == Tz::Etc__UTC {
        return gettext("UTC (Coordinated Universal Time)");
    }
    let city = zone_city(tz);
    let abbrev = zone_abbrev(tz, day);
    let offset = format_utc_offset(zone_offset_secs(tz, day));
    if abbrev == offset {
        format!("{city} ({offset}) · {}", tz.name())
    } else {
        format!("{city} ({abbrev}, {offset}) · {}", tz.name())
    }
}

/// Formats the wall-clock time in `target_tz` corresponding to `local_hour:00`
/// in `local_tz` on `day`. Respects half-hour/quarter-hour offsets and DST on
/// `day`.
pub fn hour_in_zone(
    day: NaiveDate,
    local_hour: u32,
    local_tz: Tz,
    target_tz: Tz,
    format: ClockFormat,
    locale: Locale,
) -> String {
    let Some(naive) = day.and_hms_opt(local_hour, 0, 0) else {
        return String::new();
    };
    let Some(millis) = mailrs_domain::calendar::local::instant(&local_tz, naive) else {
        return String::new();
    };
    let Some(utc) = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(millis) else {
        return String::new();
    };
    let converted = utc.with_timezone(&target_tz);
    format_time(converted.time(), format, locale)
}

/// Whether `tz` is a canonical user-facing IANA zone worth listing in search.
/// Excludes `Etc/GMT+N` (POSIX inverted signs), `SystemV/*`, and legacy
/// single-word aliases other than `UTC`.
fn is_searchable_zone(tz: Tz) -> bool {
    if tz == Tz::UTC {
        return true;
    }
    let name = tz.name();
    if name.starts_with("Etc/") || name.starts_with("SystemV/") || name.starts_with("US/") {
        return false;
    }
    name.contains('/')
}

/// Searches available IANA time zones matching `query`, excluding `exclude`,
/// ordered by relevance and capped at `limit`. An empty query returns
/// [`POPULAR_ZONES`] minus `exclude`.
pub fn search_zones(query: &str, exclude: &[Tz], day: NaiveDate, limit: usize) -> Vec<Tz> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return POPULAR_ZONES
            .iter()
            .copied()
            .filter(|tz| !exclude.contains(tz))
            .take(limit)
            .collect();
    }

    let mut ranked: Vec<(u8, bool, &str, Tz)> = Vec::new();
    for tz in TZ_VARIANTS {
        if !is_searchable_zone(tz) || exclude.contains(&tz) {
            continue;
        }
        let name = tz.name();
        let name_lower = name.to_lowercase();
        let name_spaced = name_lower.replace('_', " ");
        let city_lower = zone_city(tz).to_lowercase();
        let abbrev_lower = zone_abbrev(tz, day).to_lowercase();
        let offset_lower = format_utc_offset(zone_offset_secs(tz, day)).to_lowercase();

        let score = if abbrev_lower == needle || city_lower == needle || name_lower == needle {
            Some(0)
        } else if city_lower.starts_with(&needle) {
            Some(1)
        } else if abbrev_lower.starts_with(&needle)
            || offset_lower == needle
            || offset_lower.starts_with(&needle)
            || name_spaced
                .split('/')
                .any(|segment| segment.starts_with(&needle))
        {
            Some(2)
        } else if name_spaced.contains(&needle)
            || name_lower.contains(&needle)
            || offset_lower.contains(&needle)
        {
            Some(3)
        } else {
            None
        };

        if let Some(score) = score {
            let popular = POPULAR_ZONES.contains(&tz);
            ranked.push((score, !popular, name, tz));
        }
    }

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(b.2)));
    ranked
        .into_iter()
        .take(limit)
        .map(|(_, _, _, tz)| tz)
        .collect()
}

/// Labels each clock directly above its hours and opens Time Options from
/// the heading row even when the labels are turned off.
pub fn fill_tz_header(
    container: &gtk::Box,
    secondary: &[Tz],
    settings: &Settings,
    ref_day: NaiveDate,
    slides: &[Option<gtk::CssProvider>],
    on_click: impl Fn(&gtk::Button) + Clone + 'static,
) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
    let options = gettext("Time Options");
    if !settings.calendar_show_time_zone {
        let button = gtk::Button::builder()
            .icon_name("preferences-system-time-symbolic")
            .css_classes(["flat", "tz-options"])
            .tooltip_text(&options)
            .width_request(GUTTER as i32)
            .build();
        crate::ui::name(&button, &options);
        button.connect_clicked(on_click);
        container.append(&button);
        return;
    }
    for (index, (tz, local)) in secondary
        .iter()
        .copied()
        .map(|tz| (tz, false))
        .chain(std::iter::once((local_zone(), true)))
        .enumerate()
    {
        let city = if local {
            zone_city(tz)
        } else {
            city_label(tz, &settings.calendar_time_zone_labels)
        };
        let city_text = gtk::Label::builder()
            .label(&city)
            .css_classes(["tz-city"])
            .xalign(1.0)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(if local { 7 } else { 11 })
            .build();
        let offset = gtk::Label::builder()
            .label(format_utc_offset(zone_offset_secs(tz, ref_day)))
            .css_classes(["tz-offset"])
            .xalign(1.0)
            .build();
        let labels = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .valign(gtk::Align::Center)
            .build();
        labels.append(&city_text);
        labels.append(&offset);
        let detail = if local {
            fill(
                &gettext("Local time ({zone})"),
                &[("zone", &zone_tooltip(tz, ref_day))],
            )
        } else {
            format!("{city} · {}", zone_detail(tz, ref_day))
        };
        let button = gtk::Button::builder()
            .child(&labels)
            .width_request(if local {
                GUTTER as i32
            } else {
                SECONDARY_GUTTER as i32
            })
            .css_classes([
                "flat",
                "tz-column",
                if local { "primary" } else { "secondary" },
            ])
            .tooltip_text(&detail)
            .build();
        crate::ui::describe(&button, &detail, &options);
        button.connect_clicked(on_click.clone());
        apply_slide(&button, slides.get(index).and_then(Option::as_ref));
        container.append(&button);
    }
}

/// Starts a widget at its old position and eases it into its new slot.
/// The brief dip in opacity keeps the two clocks legible as they cross.
pub(super) fn reorder_slide(x: f32, y: f32) -> Option<gtk::CssProvider> {
    if x.abs().max(y.abs()) < 0.5 {
        return None;
    }
    let css = gtk::CssProvider::new();
    css.load_from_string(&format!(
        "@keyframes time-zone-slide {{
            from {{ transform: translate({x:.3}px, {y:.3}px); opacity: 1; }}
            50% {{ opacity: 0.4; }}
            to {{ transform: translate(0, 0); opacity: 1; }}
        }}
        * {{ animation: time-zone-slide 180ms ease-out; }}"
    ));
    Some(css)
}

#[allow(deprecated)] // A provider scoped to one widget needs its style context.
pub(super) fn apply_slide(widget: &impl IsA<gtk::Widget>, css: Option<&gtk::CssProvider>) {
    if let Some(css) = css {
        widget
            .style_context()
            .add_provider(css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    }
}

fn city_label(tz: Tz, labels: &BTreeMap<String, String>) -> String {
    labels
        .get(tz.name())
        .cloned()
        .unwrap_or_else(|| zone_city(tz))
}

/// The right-click Time Options popover anchored to the calendar Y-axis.
///
/// Parented to the calendar's stable `views` stack so changing time format or
/// adding/removing time zones redraws the grid live behind it without closing
/// the popover mid-interaction.
pub struct TimeOptionsPopover {
    popover: gtk::Popover,
    clock_group: adw::ToggleGroup,
    show_tz_row: adw::SwitchRow,
    active_list: gtk::ListBox,
    picker_box: gtk::Box,
    search: gtk::SearchEntry,
    picker_list: gtk::ListBox,
    empty_label: gtk::Label,
    limit_label: gtk::Label,
    /// Current state mirrored from settings so clicks inside the popover can
    /// compute the next `CalendarTimeZones` list without extra plumbing.
    secondary: RefCell<Vec<Tz>>,
    labels: RefCell<BTreeMap<String, String>>,
    show_time_zone: Cell<bool>,
    ref_day: Cell<NaiveDate>,
    /// Current search result rows, parallel to `picker_list` children.
    candidates: RefCell<Vec<Tz>>,
    /// Suppresses callback echo while `sync` updates widgets from settings.
    syncing: Cell<bool>,
    on_change: Rc<dyn Fn(Change)>,
}

impl TimeOptionsPopover {
    pub fn new(parent: &impl IsA<gtk::Widget>, on_change: impl Fn(Change) + 'static) -> Rc<Self> {
        let on_change: Rc<dyn Fn(Change)> = Rc::new(on_change);

        let title = gtk::Label::builder()
            .label(gettext("Time Options"))
            .css_classes(["time-options-title"])
            .halign(gtk::Align::Start)
            .build();

        let format_heading = gtk::Label::builder()
            .label(gettext("Time Format"))
            .css_classes(["time-options-section"])
            .halign(gtk::Align::Start)
            .build();

        let clock_group = adw::ToggleGroup::builder()
            .homogeneous(true)
            .hexpand(true)
            .build();
        crate::ui::name(&clock_group, &gettext("Time format"));
        clock_group.add(
            adw::Toggle::builder()
                .name("12h")
                .label(gettext("12-hour"))
                .build(),
        );
        clock_group.add(
            adw::Toggle::builder()
                .name("24h")
                .label(gettext("24-hour"))
                .build(),
        );
        clock_group.add(
            adw::Toggle::builder()
                .name("auto")
                .label(gettext("Auto"))
                .tooltip(gettext("Follow system clock"))
                .build(),
        );

        let format_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        format_box.append(&format_heading);
        format_box.append(&clock_group);

        let show_tz_row = adw::SwitchRow::builder()
            .title(gettext("Show time zone"))
            .build();
        let display_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        display_list.append(&show_tz_row);

        let zones_heading = gtk::Label::builder()
            .label(gettext("Additional Time Zones"))
            .css_classes(["time-options-section"])
            .halign(gtk::Align::Start)
            .build();

        let active_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .visible(false)
            .build();

        let search = gtk::SearchEntry::builder()
            .placeholder_text(gettext("Choose a time zone…"))
            .hexpand(true)
            .build();
        crate::ui::name(&search, &gettext("Search time zones"));

        let picker_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .activate_on_single_click(true)
            .css_classes(["navigation-sidebar", "tz-picker-list"])
            .build();

        let empty_label = gtk::Label::builder()
            .label(gettext("No matching time zones"))
            .css_classes(["time-options-hint"])
            .margin_top(12)
            .margin_bottom(12)
            .visible(false)
            .build();

        let picker_scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .max_content_height(176)
            .propagate_natural_height(true)
            .child(&picker_list)
            .build();

        let picker_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(6)
            .build();
        picker_box.append(&search);
        picker_box.append(&picker_scroller);
        picker_box.append(&empty_label);

        let limit_label = gtk::Label::builder()
            .label(fill(
                &gettext("Up to {count} additional time zones"),
                &[("count", &MAX_SECONDARY_TIME_ZONES.to_string())],
            ))
            .css_classes(["time-options-hint"])
            .halign(gtk::Align::Start)
            .visible(false)
            .build();

        let zones_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .build();
        zones_box.append(&zones_heading);
        zones_box.append(&active_list);
        zones_box.append(&picker_box);
        zones_box.append(&limit_label);

        let content = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .width_request(296)
            .build();
        content.append(&title);
        content.append(&format_box);
        content.append(&display_list);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        content.append(&zones_box);

        let popover = gtk::Popover::builder()
            .child(&content)
            .autohide(true)
            .position(gtk::PositionType::Right)
            .css_classes(["time-options-popover"])
            .build();
        popover.set_parent(parent);

        let this = Rc::new(Self {
            popover,
            clock_group,
            show_tz_row,
            active_list,
            picker_box,
            search,
            picker_list,
            empty_label,
            limit_label,
            secondary: RefCell::new(Vec::new()),
            labels: RefCell::new(BTreeMap::new()),
            show_time_zone: Cell::new(false),
            ref_day: Cell::new(chrono::Local::now().date_naive()),
            candidates: RefCell::new(Vec::new()),
            syncing: Cell::new(false),
            on_change,
        });

        let weak = Rc::downgrade(&this);
        this.clock_group.connect_active_name_notify(move |group| {
            let Some(this) = weak.upgrade() else { return };
            if this.syncing.get() {
                return;
            }
            let clock = match group.active_name().as_deref() {
                Some("12h") => CalendarClock::Hour12,
                Some("24h") => CalendarClock::Hour24,
                _ => CalendarClock::Automatic,
            };
            (this.on_change)(Change::CalendarClock(clock));
        });

        let weak = Rc::downgrade(&this);
        this.show_tz_row.connect_active_notify(move |row| {
            let Some(this) = weak.upgrade() else { return };
            if this.syncing.get() {
                return;
            }
            let active = row.is_active();
            this.show_time_zone.set(active);
            (this.on_change)(Change::CalendarShowTimeZone(active));
        });

        let weak = Rc::downgrade(&this);
        this.search.connect_search_changed(move |_| {
            if let Some(this) = weak.upgrade()
                && !this.syncing.get()
            {
                this.rebuild_picker();
            }
        });

        let weak = Rc::downgrade(&this);
        this.search.connect_activate(move |_| {
            let Some(this) = weak.upgrade() else { return };
            // GtkSearchEntry debounces `search-changed` (~150 ms); refresh so
            // typing a query and pressing Enter immediately picks the right match.
            this.rebuild_picker();
            let first = this.candidates.borrow().first().copied();
            if let Some(first) = first {
                this.add_zone(first);
            }
        });

        let weak = Rc::downgrade(&this);
        this.picker_list.connect_row_activated(move |_, row| {
            let Some(this) = weak.upgrade() else { return };
            let tz = usize::try_from(row.index())
                .ok()
                .and_then(|i| this.candidates.borrow().get(i).copied());
            if let Some(tz) = tz {
                this.add_zone(tz);
            }
        });

        this
    }

    /// Opens the popover pointing at `(x, y)` in `anchor`'s coordinates.
    pub fn popup_at(
        self: &Rc<Self>,
        anchor: &impl IsA<gtk::Widget>,
        x: f64,
        y: f64,
        settings: &Settings,
        ref_day: NaiveDate,
    ) {
        self.syncing.set(true);
        self.search.set_text("");
        self.sync(settings, ref_day);
        if let Some(parent) = self.popover.parent()
            && let Some(point) =
                anchor.compute_point(&parent, &graphene::Point::new(x as f32, y as f32))
        {
            let max_x = (parent.width() - 1).max(0) as f32;
            let max_y = (parent.height() - 1).max(0) as f32;
            let px = point.x().clamp(0.0, max_x).round() as i32;
            let py = point.y().clamp(0.0, max_y).round() as i32;
            self.popover
                .set_pointing_to(Some(&gdk::Rectangle::new(px, py, 1, 1)));
        }
        let _ = safe_popup(&self.popover);
    }

    pub fn hide(&self) {
        self.popover.popdown();
    }

    pub fn is_open(&self) -> bool {
        self.popover.is_visible()
    }

    /// Refreshes all controls from `settings` and `ref_day` without firing
    /// change callbacks.
    pub fn sync(self: &Rc<Self>, settings: &Settings, ref_day: NaiveDate) {
        self.syncing.set(true);
        self.ref_day.set(ref_day);
        self.show_time_zone.set(settings.calendar_show_time_zone);

        let clock_name = match settings.calendar_clock {
            CalendarClock::Hour12 => "12h",
            CalendarClock::Hour24 => "24h",
            CalendarClock::Automatic => "auto",
        };
        self.clock_group.set_active_name(Some(clock_name));

        let local = local_zone();
        self.show_tz_row
            .set_active(settings.calendar_show_time_zone);
        self.show_tz_row.set_subtitle(&format!(
            "{} ({})",
            zone_city(local),
            zone_badge(local, ref_day)
        ));

        let secondary = parse_secondary(&settings.calendar_time_zones, local);
        let old = self.secondary.replace(secondary);
        self.labels
            .replace(settings.calendar_time_zone_labels.clone());
        self.rebuild_active_list(&old);
        self.rebuild_picker();
        self.syncing.set(false);
    }

    fn add_zone(self: &Rc<Self>, tz: Tz) {
        let mut zones = self.secondary.borrow().clone();
        if zones.len() >= MAX_SECONDARY_TIME_ZONES || zones.contains(&tz) || tz == local_zone() {
            return;
        }
        zones.push(tz);
        let names: Vec<String> = zones.iter().map(|z| z.name().to_string()).collect();
        let labels = self.labels.borrow().clone();
        let should_show = !self.show_time_zone.get();
        self.syncing.set(true);
        self.search.set_text("");
        self.syncing.set(false);
        (self.on_change)(Change::CalendarTimeZones(names, labels));
        if should_show {
            self.show_time_zone.set(true);
            (self.on_change)(Change::CalendarShowTimeZone(true));
        }
    }

    fn remove_zone(self: &Rc<Self>, tz: Tz) {
        let zones: Vec<String> = self
            .secondary
            .borrow()
            .iter()
            .copied()
            .filter(|&z| z != tz)
            .map(|z| z.name().to_string())
            .collect();
        let labels = self.labels.borrow().clone();
        (self.on_change)(Change::CalendarTimeZones(zones, labels));
    }

    fn move_zone(&self, tz: Tz, offset: isize) {
        let mut zones = self.secondary.borrow().clone();
        let Some(from) = zones.iter().position(|&zone| zone == tz) else {
            return;
        };
        let Some(to) = from.checked_add_signed(offset).filter(|&i| i < zones.len()) else {
            return;
        };
        zones.swap(from, to);
        let names = zones
            .into_iter()
            .map(|zone| zone.name().to_string())
            .collect();
        let labels = self.labels.borrow().clone();
        (self.on_change)(Change::CalendarTimeZones(names, labels));
        if self.popover.is_mapped()
            && let Some(row) = self.active_list.row_at_index(to as i32)
        {
            row.grab_focus();
        }
    }

    fn rebuild_active_list(self: &Rc<Self>, old: &[Tz]) {
        let zones = self.secondary.borrow().clone();
        let slides = if self.active_list.is_mapped()
            && crate::ui::animations_on()
            && old != zones
            && zones.len() == old.len()
            && zones.iter().all(|zone| old.contains(zone))
        {
            let mut slot_y = 0.0;
            zones
                .iter()
                .map(|zone| {
                    let index = old.iter().position(|old| old == zone)?;
                    let row = self.active_list.row_at_index(index as i32)?;
                    let y = slot_y;
                    slot_y += row.height() as f32;
                    row.compute_bounds(&self.active_list)
                        .and_then(|bounds| reorder_slide(0.0, bounds.y() - y))
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        while let Some(child) = self.active_list.first_child() {
            self.active_list.remove(&child);
        }
        let ref_day = self.ref_day.get();
        let has_any = !zones.is_empty();
        self.active_list.set_visible(has_any);
        let at_limit = zones.len() >= MAX_SECONDARY_TIME_ZONES;
        self.picker_box.set_visible(!at_limit);
        self.limit_label.set_visible(at_limit);

        for (index, &tz) in zones.iter().enumerate() {
            let city = city_label(tz, &self.labels.borrow());
            let row = adw::EntryRow::builder()
                .title(zone_detail(tz, ref_day))
                .text(&city)
                .max_length(64)
                .show_apply_button(true)
                .build();
            let edit_label = fill(
                &gettext("City label for {zone}"),
                &[("zone", &zone_city(tz))],
            );
            crate::ui::name(&row, &edit_label);
            row.set_tooltip_text(Some(&edit_label));
            let weak = Rc::downgrade(self);
            row.connect_apply(move |entry| {
                let Some(this) = weak.upgrade() else { return };
                let zones = this
                    .secondary
                    .borrow()
                    .iter()
                    .map(|z| z.name().to_string())
                    .collect();
                let mut labels = this.labels.borrow().clone();
                if entry.text().trim() == zone_city(tz) {
                    labels.remove(tz.name());
                } else {
                    labels.insert(tz.name().to_string(), entry.text().to_string());
                }
                (this.on_change)(Change::CalendarTimeZones(zones, labels));
                entry.set_text(&city_label(tz, &this.labels.borrow()));
            });
            if zones.len() > 1 {
                for (offset, icon, label, can_move) in [
                    (-1, "go-up-symbolic", gettext("Move {zone} up"), index > 0),
                    (
                        1,
                        "go-down-symbolic",
                        gettext("Move {zone} down"),
                        index + 1 < zones.len(),
                    ),
                ] {
                    let label = fill(&label, &[("zone", &city)]);
                    let button = gtk::Button::builder()
                        .icon_name(icon)
                        .css_classes(["flat", "circular"])
                        .valign(gtk::Align::Center)
                        .tooltip_text(&label)
                        .sensitive(can_move)
                        .build();
                    crate::ui::name(&button, &label);
                    let weak = Rc::downgrade(self);
                    button.connect_clicked(move |_| {
                        if let Some(this) = weak.upgrade() {
                            this.move_zone(tz, offset);
                        }
                    });
                    row.add_suffix(&button);
                }
            }
            let remove = gtk::Button::builder()
                .icon_name("window-close-symbolic")
                .css_classes(["flat", "circular"])
                .valign(gtk::Align::Center)
                .tooltip_text(gettext("Remove time zone"))
                .build();
            crate::ui::name(
                &remove,
                &fill(&gettext("Remove {zone}"), &[("zone", &city)]),
            );
            let weak = Rc::downgrade(self);
            remove.connect_clicked(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.remove_zone(tz);
                }
            });
            row.add_suffix(&remove);
            apply_slide(&row, slides.get(index).and_then(Option::as_ref));
            self.active_list.append(&row);
        }
    }

    fn rebuild_picker(self: &Rc<Self>) {
        while let Some(child) = self.picker_list.first_child() {
            self.picker_list.remove(&child);
        }
        let mut exclude = self.secondary.borrow().clone();
        exclude.push(local_zone());
        let ref_day = self.ref_day.get();
        let query = self.search.text();
        let matches = search_zones(query.as_str(), &exclude, ref_day, SEARCH_RESULT_LIMIT);
        let is_empty = matches.is_empty();
        self.picker_list.set_visible(!is_empty);
        self.empty_label.set_visible(is_empty);

        for &tz in &matches {
            let city = zone_city(tz);
            let badge = zone_badge(tz, ref_day);
            let city_label = gtk::Label::builder()
                .label(&city)
                .halign(gtk::Align::Start)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let badge_label = gtk::Label::builder()
                .label(&badge)
                .css_classes(["tz-picker-offset"])
                .halign(gtk::Align::End)
                .build();
            let line = gtk::Box::builder()
                .orientation(gtk::Orientation::Horizontal)
                .spacing(8)
                .css_classes(["tz-picker-row"])
                .build();
            line.append(&city_label);
            line.append(&badge_label);
            let row = gtk::ListBoxRow::builder()
                .child(&line)
                .tooltip_text(zone_tooltip(tz, ref_day))
                .build();
            crate::ui::name(
                &row,
                &fill(
                    &gettext("Add {zone}, {offset}"),
                    &[("zone", &city), ("offset", &badge)],
                ),
            );
            self.picker_list.append(&row);
        }
        self.candidates.replace(matches);
    }
}

/// Formats `local_hour` in `target_tz` using the app's active clock format and
/// date locale.
pub fn current_hour_in_zone(day: NaiveDate, local_hour: u32, target_tz: Tz) -> String {
    hour_in_zone(
        day,
        local_hour,
        local_zone(),
        target_tz,
        mailrs_client::clock_format::current(),
        date_locale(),
    )
}

#[cfg(test)]
pub(crate) mod checks {
    use super::*;
    use crate::ui::calendar::time_grid::TimeGrid;

    /// Exercises the live re-entrant callback loop (popover click -> Settings
    /// Change -> CalendarView::preferences_changed -> popover.sync) that
    /// unit tests without widgets cannot reach.
    pub(crate) fn run() {
        let host = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let settings = Rc::new(RefCell::new(Settings {
            calendar_show_time_zone: false,
            ..Settings::default()
        }));
        let ref_day = NaiveDate::from_ymd_opt(2026, 11, 23).unwrap();
        let slot: Rc<RefCell<Option<Rc<TimeOptionsPopover>>>> = Rc::new(RefCell::new(None));

        let settings_cb = settings.clone();
        let slot_cb = slot.clone();
        let popover = TimeOptionsPopover::new(&host, move |change| {
            change.apply(&mut settings_cb.borrow_mut());
            let snap = settings_cb.borrow().clone();
            if let Some(pop) = slot_cb.borrow().as_ref() {
                pop.sync(&snap, ref_day);
            }
        });
        slot.replace(Some(popover.clone()));
        popover.sync(&settings.borrow(), ref_day);

        // Selecting a row in the picker re-entrantly calls sync() -> rebuild_picker()
        // and must not panic with RefCell already borrowed.
        let first_tz = *popover
            .candidates
            .borrow()
            .first()
            .expect("popular zones populate picker");
        let first_row = popover
            .picker_list
            .row_at_index(0)
            .expect("picker has a first row");
        first_row.activate();
        assert_eq!(
            settings.borrow().calendar_time_zones,
            vec![first_tz.name().to_string()]
        );
        assert!(
            settings.borrow().calendar_show_time_zone,
            "adding an additional time zone turns on the time zone header"
        );

        // Searching and pressing Enter also re-entrantly calls sync().
        popover.search.set_text("Tokyo");
        popover.search.emit_activate();
        assert!(
            settings
                .borrow()
                .calendar_time_zones
                .contains(&"Asia/Tokyo".to_string())
        );
        let city = popover
            .active_list
            .row_at_index(1)
            .unwrap()
            .downcast::<adw::EntryRow>()
            .unwrap();
        city.set_text("Yokohama");
        city.emit_by_name::<()>("apply", &[]);
        assert_eq!(
            settings
                .borrow()
                .calendar_time_zone_labels
                .get("Asia/Tokyo")
                .map(String::as_str),
            Some("Yokohama")
        );

        popover.move_zone(Tz::Asia__Tokyo, -1);
        popover.move_zone(Tz::Asia__Tokyo, -1);
        assert_eq!(
            settings.borrow().calendar_time_zones,
            ["Asia/Tokyo", first_tz.name()]
        );
        assert_eq!(
            city_label(
                Tz::Asia__Tokyo,
                &settings.borrow().calendar_time_zone_labels
            ),
            "Yokohama"
        );
        popover.move_zone(Tz::Asia__Tokyo, 1);
        assert_eq!(
            settings.borrow().calendar_time_zones,
            [first_tz.name(), "Asia/Tokyo"]
        );

        // Toggling clock format and Show Time Zone updates settings cleanly.
        popover.clock_group.set_active_name(Some("12h"));
        assert_eq!(settings.borrow().calendar_clock, CalendarClock::Hour12);
        popover.clock_group.set_active_name(Some("24h"));
        assert_eq!(settings.borrow().calendar_clock, CalendarClock::Hour24);
        popover.show_tz_row.set_active(false);
        assert!(!settings.borrow().calendar_show_time_zone);

        // Removing a zone shrinks the active list without panicking.
        popover.remove_zone(Tz::Asia__Tokyo);
        assert!(
            !settings
                .borrow()
                .calendar_time_zones
                .contains(&"Asia/Tokyo".to_string())
        );
        assert!(settings.borrow().calendar_time_zone_labels.is_empty());

        // Header and TimeGrid gutter width stay aligned for secondary zones.
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let secondary = vec![Tz::America__New_York, Tz::Europe__London];
        let mut display = settings.borrow().clone();
        display.calendar_show_time_zone = true;
        fill_tz_header(&header, &secondary, &display, ref_day, &[], |_| {});
        let mut labels = 0;
        let mut child = header.first_child();
        while let Some(widget) = child {
            labels += 1;
            child = widget.next_sibling();
        }
        assert_eq!(labels, 3);
        display.calendar_show_time_zone = false;
        fill_tz_header(&header, &secondary, &display, ref_day, &[], |_| {});
        assert!(header.first_child().unwrap().is::<gtk::Button>());

        let grid = TimeGrid::new();
        grid.set_secondary_zones(&secondary);
        assert_eq!(grid.gutter_width(), GUTTER + 2.0 * SECONDARY_GUTTER);

        popover.popover.unparent();
        slot.replace(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_offset_formats_whole_and_fractional_hours() {
        assert_eq!(format_utc_offset(0), "UTC");
        assert_eq!(format_utc_offset(-7 * 3600), "UTC-7");
        assert_eq!(format_utc_offset(5 * 3600 + 30 * 60), "UTC+5:30");
        assert_eq!(format_utc_offset(5 * 3600 + 45 * 60), "UTC+5:45");
    }

    #[test]
    fn zone_abbreviations_follow_dst_on_the_visible_day() {
        let winter = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
        let summer = NaiveDate::from_ymd_opt(2026, 7, 15).unwrap();
        assert_eq!(zone_abbrev(Tz::America__Denver, winter), "MST");
        assert_eq!(zone_abbrev(Tz::America__Denver, summer), "MDT");
        assert_eq!(zone_abbrev(Tz::Europe__London, winter), "GMT");
        assert_eq!(zone_abbrev(Tz::Europe__London, summer), "BST");
        assert_eq!(zone_abbrev(Tz::UTC, winter), "UTC");
        // Numeric-only tzdata abbreviation falls back to UTC+4.
        assert_eq!(zone_abbrev(Tz::Asia__Dubai, winter), "UTC+4");
    }

    #[test]
    fn hour_conversion_handles_dst_gaps_and_half_hour_offsets() {
        // March 18, 2026: US is already on DST (MDT = UTC-6), UK is still on GMT (UTC+0).
        let gap_day = NaiveDate::from_ymd_opt(2026, 3, 18).unwrap();
        assert_eq!(
            hour_in_zone(
                gap_day,
                9,
                Tz::America__Denver,
                Tz::Europe__London,
                ClockFormat::Hour24,
                Locale::en_US,
            ),
            "15:00"
        );
        // July 15, 2026: US is MDT (UTC-6), UK is BST (UTC+1) -> +7 hours.
        let summer = NaiveDate::from_ymd_opt(2026, 7, 15).unwrap();
        assert_eq!(
            hour_in_zone(
                summer,
                9,
                Tz::America__Denver,
                Tz::Europe__London,
                ClockFormat::Hour24,
                Locale::en_US,
            ),
            "16:00"
        );
        // India (UTC+5:30) from MST (UTC-7) in January -> +12:30.
        let winter = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
        assert_eq!(
            hour_in_zone(
                winter,
                9,
                Tz::America__Denver,
                Tz::Asia__Kolkata,
                ClockFormat::Hour12,
                Locale::en_US,
            ),
            "9:30 PM"
        );
    }

    #[test]
    fn parse_secondary_drops_local_duplicates_invalid_and_excess() {
        let raw = vec![
            "America/Denver".to_string(),
            "Not/A_Zone".to_string(),
            "America/New_York".to_string(),
            "America/New_York".to_string(),
            "Europe/London".to_string(),
            "Asia/Tokyo".to_string(),
            "Australia/Sydney".to_string(),
        ];
        assert_eq!(
            parse_secondary(&raw, Tz::America__Denver),
            vec![Tz::America__New_York, Tz::Europe__London, Tz::Asia__Tokyo]
        );
    }

    #[test]
    fn search_matches_city_abbreviation_and_offset_and_excludes_existing() {
        let winter = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
        let by_abbrev = search_zones("EST", &[], winter, 10);
        assert_eq!(by_abbrev.first(), Some(&Tz::America__New_York));

        let by_city = search_zones("tokyo", &[Tz::America__Denver], winter, 10);
        assert_eq!(by_city.first(), Some(&Tz::Asia__Tokyo));

        let excluded = search_zones("tokyo", &[Tz::Asia__Tokyo], winter, 10);
        assert!(!excluded.contains(&Tz::Asia__Tokyo));

        let empty_excludes_local = search_zones("", &[Tz::America__Denver], winter, 20);
        assert!(!empty_excludes_local.contains(&Tz::America__Denver));
        assert!(empty_excludes_local.contains(&Tz::America__New_York));
    }

    #[test]
    fn reference_day_prefers_today_when_visible_else_first_day() {
        let mon = NaiveDate::from_ymd_opt(2026, 11, 23).unwrap();
        let tue = NaiveDate::from_ymd_opt(2026, 11, 24).unwrap();
        let fri = NaiveDate::from_ymd_opt(2026, 11, 27).unwrap();
        assert_eq!(reference_day(&[mon, tue], tue), tue);
        assert_eq!(reference_day(&[mon, tue], fri), mon);
        assert_eq!(reference_day(&[], fri), fri);
    }
}
