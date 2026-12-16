//! The event window's Scheduling group: a timeline of the event's day
//! with a row for the organizer and one for each guest, their taken time
//! drawn as bars from the free/busy their calendars share, and the event's
//! own span marked across every row. Under it the Best times group lists
//! what `planner` found over the next two weeks, each with a button that
//! moves the event there. What the rows say comes from `free_busy` and
//! `planner`; this file only draws it.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::{NaiveDate, Timelike};
use chrono_tz::Tz;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene};
use mailrs_domain::EpochMillis;
use mailrs_domain::calendar::{BusyKind, BusySpan};
use mailrs_domain::translate::{fill, gettext, ngettext};

use super::free_busy::{mark, mark_words};
use super::planner::Pick;
use super::{layout, words};
use crate::ui::name;

const HOUR: EpochMillis = 3_600_000;
/// How tall each person's bar is.
const ROW_HEIGHT: i32 = 22;
/// How wide the column of names is at least.
const NAME_WIDTH: i32 = 132;
/// How many characters of a name the column shows before it ellipsizes.
const NAME_CHARS: i32 = 16;

/// One person the timeline shows: a name and an address, whether it is
/// the person making the event, and what their calendar answered (`None`
/// when it said nothing).
#[derive(Debug, Clone)]
pub struct Person {
    pub name: String,
    pub address: String,
    pub you: bool,
    pub busy: Option<Vec<BusySpan>>,
}

/// The stretch of the day the timeline shows: 07:00 to 20:00, widened
/// to the whole hours around an event that starts earlier or ends later,
/// within the day it starts on, or to an hour past an event that runs
/// into the next day.
pub fn shown_span(start: EpochMillis, end: EpochMillis, zone: Tz) -> (EpochMillis, EpochMillis) {
    let local = |at: EpochMillis| {
        chrono::DateTime::from_timestamp_millis(at)
            .unwrap_or_default()
            .with_timezone(&zone)
    };
    let first: NaiveDate = local(start).date_naive();
    let start_hour = f64::from(local(start).hour());
    let from = layout::instant_at(first, start_hour.min(7.0), &zone);
    let day_end = layout::instant_at(first + chrono::Duration::days(1), 0.0, &zone);
    let evening = layout::instant_at(first, 20.0, &zone);
    let to = if end > day_end {
        // Whole hours from the first edge, which is a whole local hour.
        let past = end + HOUR - from;
        from + (past + HOUR - 1) / HOUR * HOUR
    } else if end == day_end {
        day_end
    } else {
        let past = local(end);
        let hour = f64::from(past.hour()) + if past.minute() > 0 { 1.0 } else { 0.0 };
        evening.max(layout::instant_at(first, hour, &zone)).min(day_end)
    };
    (from, to.max(from + HOUR))
}

/// Where `at` falls across a bar `width` wide showing `span`, clamped to
/// its ends.
pub fn x_of(at: EpochMillis, span: (EpochMillis, EpochMillis), width: f64) -> f64 {
    let (from, to) = span;
    if to <= from {
        return 0.0;
    }
    let part = (at - from) as f64 / (to - from) as f64;
    part.clamp(0.0, 1.0) * width
}

/// The gap kept between one hour's words and the next.
const WORDS_GAP: f64 = 8.0;

mod imp {
    use std::cell::RefCell;

    use super::*;

    /// The hours above the bars: each mark is where its hour falls along
    /// the bars, from 0 to 1, and the hour in words.
    #[derive(Default)]
    pub struct HourScale {
        pub marks: RefCell<Vec<(f64, String)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for HourScale {
        const NAME: &'static str = "MailrsHourScale";
        type Type = super::HourScale;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for HourScale {}

    impl WidgetImpl for HourScale {
        // As wide as it is given, so the words never widen the column, and
        // one line of words tall.
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Horizontal {
                return (0, 0, -1, -1);
            }
            let (_, height) = self.obj().create_pango_layout(Some("0")).pixel_size();
            (height, height, -1, -1)
        }

        // Names every hour that fits, or every second or third, the same
        // step all along so the words keep time with the lines below.
        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let widget = self.obj();
            let width = f64::from(widget.width());
            let marks = self.marks.borrow();
            let laid: Vec<_> = marks
                .iter()
                .map(|(part, words)| (*part, widget.create_pango_layout(Some(words))))
                .collect();
            let widest = laid
                .iter()
                .map(|(_, layout)| f64::from(layout.pixel_size().0))
                .fold(0.0, f64::max);
            let apart = match laid.as_slice() {
                [first, second, ..] => (second.0 - first.0) * width,
                _ => width,
            };
            let step = if apart > 0.0 {
                ((widest + WORDS_GAP) / apart).ceil().max(1.0) as usize
            } else {
                1
            };
            let colour = widget.color();
            for (part, layout) in laid.iter().step_by(step) {
                let wide = f64::from(layout.pixel_size().0);
                let x = (part * width + 3.0).min(width - wide);
                if x < 0.0 {
                    continue;
                }
                snapshot.save();
                snapshot.translate(&graphene::Point::new(x.round() as f32, 0.0));
                snapshot.append_layout(layout, &colour);
                snapshot.restore();
            }
        }
    }
}

glib::wrapper! {
    /// The hours above the timeline's bars.
    pub struct HourScale(ObjectSubclass<imp::HourScale>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl HourScale {
    fn new(marks: Vec<(f64, String)>) -> HourScale {
        let scale: HourScale = glib::Object::builder()
            .property("hexpand", true)
            .property("accessible-role", gtk::AccessibleRole::Presentation)
            .build();
        scale.set_css_classes(&["caption", "dim-label"]);
        scale.imp().marks.replace(marks);
        scale
    }
}

/// What one bar draws.
#[derive(Debug, Clone, Default)]
struct Bar {
    span: (EpochMillis, EpochMillis),
    event: (EpochMillis, EpochMillis),
    /// `None` when the calendar said nothing, which draws a plain track.
    busy: Option<Vec<BusySpan>>,
    /// The hour lines across the bar.
    hours: Vec<EpochMillis>,
}

fn rgba(hex: &str, alpha: f32) -> gdk::RGBA {
    let mut colour = gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK);
    colour.set_alpha(alpha);
    colour
}

fn kind_colour(kind: BusyKind) -> gdk::RGBA {
    match kind {
        BusyKind::Busy => rgba("#e01b24", 0.85),
        BusyKind::Tentative => rgba("#e5a50a", 0.75),
        BusyKind::Away => rgba("#9141ac", 0.85),
    }
}

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(h / 2.0).min(w / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
    cr.close_path();
}

/// A drawing area that draws `bar`: the track, an hour line each hour,
/// the taken stretches and the event's span.
fn bar_area(bar: Rc<RefCell<Bar>>) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::builder()
        .hexpand(true)
        .content_height(ROW_HEIGHT)
        .accessible_role(gtk::AccessibleRole::Presentation)
        .build();
    area.set_draw_func(move |area, cr, width, height| {
        let bar = bar.borrow();
        let (w, h) = (f64::from(width), f64::from(height));
        let fg = area.color();
        let set = |cr: &gtk::cairo::Context, c: &gdk::RGBA| {
            cr.set_source_rgba(
                f64::from(c.red()),
                f64::from(c.green()),
                f64::from(c.blue()),
                f64::from(c.alpha()),
            );
        };
        let mut track = fg;
        track.set_alpha(0.08);
        set(cr, &track);
        rounded(cr, 0.0, 2.0, w, h - 4.0, 5.0);
        let _ = cr.fill();
        let mut grid = fg;
        grid.set_alpha(0.12);
        set(cr, &grid);
        cr.set_line_width(1.0);
        for at in &bar.hours {
            let x = x_of(*at, bar.span, w).round() + 0.5;
            cr.move_to(x, 2.0);
            cr.line_to(x, h - 2.0);
        }
        let _ = cr.stroke();
        if let Some(busy) = &bar.busy {
            for span in busy {
                if span.end <= bar.span.0 || span.start >= bar.span.1 {
                    continue;
                }
                let (left, right) = (x_of(span.start, bar.span, w), x_of(span.end, bar.span, w));
                set(cr, &kind_colour(span.kind));
                rounded(cr, left, 4.0, (right - left).max(2.0), h - 8.0, 3.0);
                let _ = cr.fill();
            }
        }
        let accent = adw::StyleManager::default().accent_color_rgba();
        let (left, right) = (x_of(bar.event.0, bar.span, w), x_of(bar.event.1, bar.span, w));
        let mut fill_colour = accent;
        fill_colour.set_alpha(0.22);
        set(cr, &fill_colour);
        cr.rectangle(left, 0.0, (right - left).max(2.0), h);
        let _ = cr.fill();
        set(cr, &accent);
        cr.set_line_width(2.0);
        cr.move_to(left + 1.0, 0.0);
        cr.line_to(left + 1.0, h);
        cr.move_to(right - 1.0, 0.0);
        cr.line_to(right - 1.0, h);
        let _ = cr.stroke();
    });
    area
}

/// The Scheduling and Best times groups and the widgets `show` and
/// `show_best` change.
pub struct ScheduleView {
    pub group: adw::PreferencesGroup,
    list: gtk::ListBox,
    rows: RefCell<Vec<gtk::ListBoxRow>>,
    /// Keeps the rows' names column one width while they are shown.
    names_column: RefCell<Option<gtk::SizeGroup>>,
    /// The times the planner found, each with a button that takes it.
    pub best: adw::PreferencesGroup,
    best_list: gtk::ListBox,
    best_rows: RefCell<Vec<gtk::Widget>>,
}

/// One calendar a Best times row may name: who it is, and whether it is
/// the person's own.
#[derive(Debug, Clone)]
pub struct Named {
    pub name: String,
    pub you: bool,
}

/// What a pick says about who it suits: everyone, or who is tentative
/// then and whose working day it falls outside, by their place in
/// `named`.
pub fn reason_words(pick: &Pick, named: &[Named]) -> String {
    let mut reasons = Vec::new();
    match pick.tentative.as_slice() {
        [] => {}
        [one] => {
            reasons.push(match named.get(*one) {
                Some(who) if who.you => gettext("You are tentative"),
                Some(who) => fill(&gettext("{name} is tentative"), &[("name", &who.name)]),
                None => String::new(),
            });
        }
        many => reasons.push(fill(
            &ngettext(
                "{count} person is tentative",
                "{count} people are tentative",
                many.len() as u32,
            ),
            &[("count", &many.len().to_string())],
        )),
    }
    match pick.outside.as_slice() {
        [] => {}
        [one] => {
            if let Some(who) = named.get(*one) {
                reasons.push(fill(
                    &gettext("Outside {name}'s working hours"),
                    &[("name", &who.name)],
                ));
            }
        }
        many => reasons.push(fill(
            &ngettext(
                "Outside {count} person's working hours",
                "Outside {count} people's working hours",
                many.len() as u32,
            ),
            &[("count", &many.len().to_string())],
        )),
    }
    reasons.retain(|r| !r.is_empty());
    if reasons.is_empty() {
        if named.iter().any(|n| !n.you) {
            gettext("Everyone is free")
        } else {
            gettext("You are free")
        }
    } else {
        reasons.join(" · ")
    }
}

/// When a pick runs: "Today", "Tomorrow" or the day, then the times.
pub fn pick_when_words(start: EpochMillis, end: EpochMillis, zone: Tz, today: NaiveDate) -> String {
    let day = chrono::DateTime::from_timestamp_millis(start)
        .unwrap_or_default()
        .with_timezone(&zone)
        .date_naive();
    let date = if day == today {
        gettext("Today")
    } else if Some(day) == today.succ_opt() {
        gettext("Tomorrow")
    } else {
        words::full_date_words(day)
    };
    fill(
        &gettext("{date} · {start}–{end}"),
        &[
            ("date", &date),
            ("start", &words::clock_words(start, &zone)),
            ("end", &words::clock_words(end, &zone)),
        ],
    )
}

impl Default for ScheduleView {
    fn default() -> Self {
        Self::new()
    }
}

impl ScheduleView {
    pub fn new() -> ScheduleView {
        let list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list", "schedule-list"])
            .build();
        let group = adw::PreferencesGroup::builder()
            .title(gettext("Scheduling"))
            .build();
        group.add(&list);
        let best_list = gtk::ListBox::builder()
            .selection_mode(gtk::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        let best = adw::PreferencesGroup::builder()
            .title(gettext("Best times"))
            .visible(false)
            .build();
        best.add(&best_list);
        ScheduleView {
            group,
            list,
            rows: RefCell::new(Vec::new()),
            names_column: RefCell::new(None),
            best,
            best_list,
            best_rows: RefCell::new(Vec::new()),
        }
    }

    /// Draws `people` over the day of the event from `event.0` to
    /// `event.1` in `zone`, and says whether calendars are being asked.
    pub fn show(
        &self,
        people: &[Person],
        event: (EpochMillis, EpochMillis),
        zone: Tz,
        checking: bool,
    ) {
        for row in self.rows.borrow_mut().drain(..) {
            self.list.remove(&row);
        }
        let span = shown_span(event.0, event.1, zone);
        let hours: Vec<EpochMillis> = (1..)
            .map(|n| span.0 + n * HOUR)
            .take_while(|at| *at < span.1)
            .collect();
        let mut rows = Vec::new();
        let marks = std::iter::once(span.0)
            .chain(hours.iter().copied())
            .map(|at| {
                (
                    x_of(at, span, 1.0),
                    words::clock_words(at, &zone),
                )
            })
            .collect();
        // The names' column is as wide in every row, and the header's
        // blank keeps it too, so the hours sit over the bars.
        let names_column = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        let header = gtk::Box::builder()
            .spacing(10)
            .margin_start(12)
            .margin_end(12)
            .margin_top(8)
            .build();
        let blank = gtk::Box::builder()
            .width_request(NAME_WIDTH)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        names_column.add_widget(&blank);
        header.append(&blank);
        header.append(&HourScale::new(marks));
        let header_row = gtk::ListBoxRow::builder()
            .child(&header)
            .activatable(false)
            .selectable(false)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        self.list.append(&header_row);
        rows.push(header_row);
        for person in people {
            let busy = person.busy.as_deref();
            let marked = mark_words(mark(busy, event.0, event.1), &zone);
            let shown = if person.you {
                gettext("You")
            } else {
                person.name.clone()
            };
            let who = gtk::Label::builder()
                .label(&shown)
                .tooltip_text(&person.address)
                .xalign(0.0)
                .width_chars(NAME_CHARS)
                .max_width_chars(NAME_CHARS)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let said = gtk::Label::builder()
                .xalign(0.0)
                .width_chars(NAME_CHARS)
                .max_width_chars(NAME_CHARS)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label"])
                .build();
            match (&marked, busy, checking) {
                (Some((text, class)), _, _) => {
                    said.set_label(text);
                    said.set_css_classes(&["caption", class]);
                }
                (None, None, true) => said.set_label(&gettext("Checking…")),
                (None, _, _) => said.set_label(&gettext("No free/busy")),
            }
            let names = gtk::Box::builder()
                .orientation(gtk::Orientation::Vertical)
                .width_request(NAME_WIDTH)
                .valign(gtk::Align::Center)
                .build();
            names.append(&who);
            names.append(&said);
            names_column.add_widget(&names);
            let bar = Rc::new(RefCell::new(Bar {
                span,
                event,
                busy: person.busy.clone(),
                hours: hours.clone(),
            }));
            let line = gtk::Box::builder()
                .spacing(10)
                .margin_start(12)
                .margin_end(12)
                .margin_top(6)
                .margin_bottom(6)
                .build();
            line.append(&names);
            line.append(&bar_area(bar));
            let row = gtk::ListBoxRow::builder()
                .child(&line)
                .activatable(false)
                .selectable(false)
                .build();
            let spoken = match &marked {
                Some((text, _)) => fill(
                    &gettext("{name}: {mark}"),
                    &[("name", &shown), ("mark", text)],
                ),
                None => shown.clone(),
            };
            name(&row, &spoken);
            self.list.append(&row);
            rows.push(row);
        }
        self.rows.replace(rows);
        self.names_column.replace(Some(names_column));
        let description = if people.iter().all(|p| p.you) {
            gettext("Add guests to see when they are free")
        } else if checking {
            gettext("Checking calendars…")
        } else {
            String::new()
        };
        self.group
            .set_description((!description.is_empty()).then_some(description.as_str()));
    }

    /// Lists `picks`, best first, for the calendars `named`, in `zone`:
    /// the event's own time `current` marked as such, every other one
    /// with a Use button that hands its start to `take`. `left_out` names
    /// the guests whose calendars did not answer, and `looking` says the
    /// two weeks are still being asked about.
    #[allow(clippy::too_many_arguments)]
    pub fn show_best(
        &self,
        picks: &[Pick],
        named: &[Named],
        zone: Tz,
        today: NaiveDate,
        current: EpochMillis,
        left_out: &[String],
        looking: bool,
        take: Rc<dyn Fn(EpochMillis)>,
    ) {
        for row in self.best_rows.borrow_mut().drain(..) {
            self.best_list.remove(&row);
        }
        let mut rows: Vec<gtk::Widget> = Vec::new();
        for pick in picks {
            let when = pick_when_words(pick.start, pick.end, zone, today);
            let because = reason_words(pick, named);
            let row = adw::ActionRow::builder()
                .title(&when)
                .subtitle(&because)
                .build();
            if pick.start == current {
                let here = gtk::Label::builder()
                    .label(gettext("Current time"))
                    .css_classes(["dim-label"])
                    .valign(gtk::Align::Center)
                    .build();
                row.add_suffix(&here);
            } else {
                let button = gtk::Button::builder()
                    .label(gettext("Use"))
                    .valign(gtk::Align::Center)
                    .build();
                // The button's own label names it; which time it takes is
                // said after, as each row's Use reads the same.
                button.update_property(&[gtk::accessible::Property::Description(&fill(
                    &gettext("Moves the event to {when}"),
                    &[("when", &when)],
                ))]);
                let take = Rc::clone(&take);
                let start = pick.start;
                button.connect_clicked(move |_| take(start));
                row.add_suffix(&button);
                row.set_activatable_widget(Some(&button));
            }
            self.best_list.append(&row);
            rows.push(row.upcast());
        }
        if picks.is_empty() {
            let words = if looking {
                gettext("Looking for times…")
            } else {
                gettext("No time in the next two weeks suits everyone")
            };
            let row = adw::ActionRow::builder().title(&words).build();
            if looking {
                row.add_suffix(&adw::Spinner::builder().valign(gtk::Align::Center).build());
            }
            self.best_list.append(&row);
            rows.push(row.upcast());
        }
        self.best_rows.replace(rows);
        let description = match left_out {
            [] => gettext("In your working hours over the next two weeks"),
            names => fill(
                &ngettext(
                    "Leaves out {names}, whose calendar did not answer",
                    "Leaves out {names}, whose calendars did not answer",
                    names.len() as u32,
                ),
                &[("names", &names.join(", "))],
            ),
        };
        self.best.set_description(Some(&description));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(zone: Tz, day: (i32, u32, u32), hours: f64) -> EpochMillis {
        layout::instant_at(
            NaiveDate::from_ymd_opt(day.0, day.1, day.2).unwrap(),
            hours,
            &zone,
        )
    }

    #[test]
    fn the_timeline_shows_the_working_day_widened_to_the_event() {
        let zone: Tz = "America/Denver".parse().unwrap();
        let day = (2026, 12, 15);
        assert_eq!(
            shown_span(at(zone, day, 14.0), at(zone, day, 15.0), zone),
            (at(zone, day, 7.0), at(zone, day, 20.0))
        );
        assert_eq!(
            shown_span(at(zone, day, 6.5), at(zone, day, 21.25), zone),
            (at(zone, day, 6.0), at(zone, day, 22.0)),
            "the whole hours around an early start and a late end"
        );
        let late = shown_span(at(zone, day, 23.0), at(zone, (2026, 12, 16), 1.0), zone);
        assert_eq!(late.1, at(zone, (2026, 12, 16), 2.0), "an hour past the next morning");
        let midnight = shown_span(at(zone, day, 23.0), at(zone, (2026, 12, 16), 0.0), zone);
        assert_eq!(
            midnight,
            (at(zone, day, 7.0), at(zone, (2026, 12, 16), 0.0)),
            "an event ending at midnight shows to midnight"
        );
    }

    fn pick(tentative: Vec<usize>, outside: Vec<usize>) -> Pick {
        Pick {
            start: 0,
            end: HOUR,
            penalty: 0,
            tentative,
            outside,
        }
    }

    fn named(name: &str, you: bool) -> Named {
        Named {
            name: name.into(),
            you,
        }
    }

    #[test]
    fn a_pick_says_who_it_does_not_quite_suit() {
        let people = [named("You", true), named("Rui Costa", false), named("Ana", false)];
        assert_eq!(reason_words(&pick(vec![], vec![]), &people), "Everyone is free");
        assert_eq!(reason_words(&pick(vec![], vec![]), &people[..1]), "You are free");
        assert_eq!(reason_words(&pick(vec![1], vec![]), &people), "Rui Costa is tentative");
        assert_eq!(reason_words(&pick(vec![0], vec![]), &people), "You are tentative");
        assert_eq!(
            reason_words(&pick(vec![1, 2], vec![2]), &people),
            "2 people are tentative · Outside Ana's working hours"
        );
    }

    #[test]
    fn a_pick_is_dated_today_tomorrow_or_by_its_day() {
        let zone: Tz = "Europe/Lisbon".parse().unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let ten = at(zone, (2026, 12, 15), 10.0);
        assert!(pick_when_words(ten, ten + HOUR, zone, today).starts_with("Today · "));
        let tomorrow = at(zone, (2026, 12, 16), 10.0);
        assert!(pick_when_words(tomorrow, tomorrow + HOUR, zone, today).starts_with("Tomorrow · "));
        let later = at(zone, (2026, 12, 18), 10.0);
        let words = pick_when_words(later, later + HOUR, zone, today);
        assert!(words.contains("18"), "{words}");
        assert!(!words.starts_with("Today") && !words.starts_with("Tomorrow"), "{words}");
    }

    #[test]
    fn a_moment_falls_across_the_bar_in_proportion() {
        let span = (0, 10 * HOUR);
        assert_eq!(x_of(5 * HOUR, span, 200.0), 100.0);
        assert_eq!(x_of(-HOUR, span, 200.0), 0.0);
        assert_eq!(x_of(11 * HOUR, span, 200.0), 200.0);
        assert_eq!(x_of(HOUR, (5, 5), 200.0), 0.0);
    }
}
