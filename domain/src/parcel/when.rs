//! When a parcel is due, in the words shops and carriers use: "tomorrow",
//! "Thursday, December 17 by 9:00pm", "January 9 - January 12". Days are
//! read against the day the mail was sent, since "tomorrow" in a mail
//! opened on Friday is not Saturday.
//!
//! English only, and US order for a date in figures unless the figures
//! can only be read the other way round.

use chrono::{Datelike, Duration, NaiveDate, Weekday};
use serde::{Deserialize, Serialize};

use crate::booking::{Clock, Day};

/// When a parcel is expected: a day or a run of days, and the hours of the
/// last of them when the mail gave any.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Due {
    pub first: Day,
    pub last: Day,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<Clock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<Clock>,
}

/// How far past the mail a date may lie before it is about something else.
const HORIZON: i64 = 120;

/// The words after which a mail says when the parcel comes.
const CUES: [&str; 15] = [
    "arriving",
    "arrives",
    "arrive",
    "arrival",
    "expected delivery",
    "estimated delivery",
    "scheduled delivery",
    "scheduled for delivery",
    "delivery date",
    "delivery by",
    "delivery on",
    "deliver your package",
    "will be delivered",
    "delivery between",
    "now expected",
];

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Number(u32, usize),
    Mark(char),
}

/// Letters, digits and the marks a date or an hour is written with.
fn tokens(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_ascii_digit() {
            let mut digits = String::new();
            while let Some(d) = chars.next_if(char::is_ascii_digit) {
                digits.push(d);
            }
            // Longer figures are an order or a tracking number.
            let value = if digits.len() <= 4 {
                digits.parse().unwrap_or(0)
            } else {
                u32::MAX
            };
            out.push(Token::Number(value, digits.len()));
        } else if c.is_alphabetic() {
            let mut word = String::new();
            while let Some(l) = chars.next_if(|c| c.is_alphabetic() || *c == '.') {
                // "Dec." and "p.m." lose their points.
                word.extend(l.to_lowercase().filter(|c| *c != '.'));
            }
            out.push(Token::Word(word));
        } else {
            chars.next();
            match c {
                ':' | '/' => out.push(Token::Mark(c)),
                '-' | '\u{2010}'..='\u{2014}' => out.push(Token::Mark('-')),
                _ => {}
            }
        }
    }
    out
}

fn month(word: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    MONTHS
        .iter()
        .position(|m| {
            *m == word
                || (word.len() == 3 && m.starts_with(word))
                || (word == "sept" && *m == "september")
        })
        .map(|at| at as u32 + 1)
}

fn weekday(word: &str) -> Option<Weekday> {
    match word {
        "monday" | "mon" => Some(Weekday::Mon),
        "tuesday" | "tue" | "tues" => Some(Weekday::Tue),
        "wednesday" | "wed" => Some(Weekday::Wed),
        "thursday" | "thu" | "thur" | "thurs" => Some(Weekday::Thu),
        "friday" | "fri" => Some(Weekday::Fri),
        "saturday" | "sat" => Some(Weekday::Sat),
        "sunday" | "sun" => Some(Weekday::Sun),
        _ => None,
    }
}

struct Reader<'a> {
    tokens: &'a [Token],
    at: usize,
    sent: NaiveDate,
}

impl Reader<'_> {
    fn peek(&self, ahead: usize) -> Option<&Token> {
        self.tokens.get(self.at + ahead)
    }

    fn word(&self, ahead: usize) -> &str {
        match self.peek(ahead) {
            Some(Token::Word(word)) => word,
            _ => "",
        }
    }

    fn mark(&self, ahead: usize, mark: char) -> bool {
        self.peek(ahead) == Some(&Token::Mark(mark))
    }

    fn number(&self, ahead: usize) -> Option<(u32, usize)> {
        match self.peek(ahead) {
            Some(Token::Number(value, len)) => Some((*value, *len)),
            _ => None,
        }
    }

    fn skip(&mut self, words: &[&str]) -> bool {
        let hit = words.contains(&self.word(0));
        self.at += usize::from(hit);
        hit
    }

    /// The year nearest the mail that a date without one can mean.
    fn near(&self, month: u32, day: u32) -> Option<NaiveDate> {
        let year = self.sent.year();
        [year - 1, year, year + 1]
            .into_iter()
            .filter_map(|y| NaiveDate::from_ymd_opt(y, month, day))
            .min_by_key(|date| (*date - self.sent).num_days().abs())
    }

    fn full(&mut self, year: Option<(u32, usize)>, month: u32, day: u32) -> Option<NaiveDate> {
        match year {
            Some((year, 4)) => {
                self.at += 1;
                NaiveDate::from_ymd_opt(year as i32, month, day)
            }
            _ => self.near(month, day),
        }
    }

    /// `12/17/2026`, `12/17`, `17/12/2026`, `12-17-2026` or `2026-12-17`.
    fn figures(&mut self) -> Option<NaiveDate> {
        let (first, len) = self.number(0)?;
        let mark = ['/', '-'].into_iter().find(|m| self.mark(1, *m))?;
        let (second, _) = self.number(2).filter(|(n, _)| *n <= 31)?;
        let third = self.mark(3, mark).then(|| self.number(4)).flatten();
        if len == 4 {
            let (day, _) = third?;
            self.at += 5;
            return NaiveDate::from_ymd_opt(first as i32, second, day);
        }
        // "9-12" is a run of days or hours, not a date.
        if mark == '-' && third.is_none() {
            return None;
        }
        let (month, day) = match first > 12 {
            true => (second, first),
            false => (first, second),
        };
        self.at += 3;
        match third {
            Some((year, len)) if len == 4 || len == 2 => {
                self.at += 2;
                let year = if len == 2 { 2000 + year } else { year };
                NaiveDate::from_ymd_opt(year as i32, month, day)
            }
            _ => self.near(month, day),
        }
    }

    /// `December 17, 2026`, `Dec 17` or `17 December`.
    fn named(&mut self) -> Option<NaiveDate> {
        let ordinal = |r: &mut Self| {
            r.skip(&["st", "nd", "rd", "th"]);
        };
        if let Some(month) = month(self.word(0)) {
            let (day, len) = self.number(1)?;
            if len > 2 {
                return None;
            }
            self.at += 2;
            ordinal(self);
            return self.full(self.number(0), month, day);
        }
        let (day, len) = self.number(0)?;
        let skip = usize::from(matches!(self.word(1), "st" | "nd" | "rd" | "th"));
        let month = month(self.word(1 + skip)).filter(|_| len <= 2)?;
        self.at += 2 + skip;
        self.full(self.number(0), month, day)
    }

    fn day(&mut self) -> Option<NaiveDate> {
        let start = self.at;
        let said = match self.word(0) {
            "today" | "tonight" => Some(self.sent),
            // Overnight is before the next morning's hours.
            "tomorrow" | "overnight" => Some(self.sent + Duration::days(1)),
            _ => None,
        };
        if let Some(day) = said {
            self.at += 1;
            // "Tomorrow, December 18".
            let after = self.at;
            if let Some(date) = self.figures().or_else(|| self.named()) {
                return Some(date);
            }
            self.at = after;
            return Some(day);
        }
        if let Some(name) = weekday(self.word(0)) {
            self.at += 1;
            let after = self.at;
            if let Some(date) = self.figures().or_else(|| self.named()) {
                return Some(date);
            }
            self.at = after;
            // The first such day from the mail on.
            let ahead = (7 + i64::from(name.num_days_from_monday())
                - i64::from(self.sent.weekday().num_days_from_monday()))
                % 7;
            return Some(self.sent + Duration::days(ahead));
        }
        let found = self.figures().or_else(|| self.named());
        if found.is_none() {
            self.at = start;
        }
        found
    }

    /// `9:00pm`, `10 PM` or `21:00`, and whether it said which half of the
    /// day it means.
    fn clock(&mut self) -> Option<(u32, u32, Option<bool>)> {
        let (hour, len) = self.number(0).filter(|(h, len)| *h < 24 && *len <= 2)?;
        let minutes = self
            .mark(1, ':')
            .then(|| self.number(2).filter(|(m, len)| *m < 60 && *len == 2))
            .flatten();
        let used = if minutes.is_some() { 3 } else { 1 };
        let half = match self.word(used) {
            "am" => Some(false),
            "pm" => Some(true),
            _ => None,
        };
        // A bare number is no time: "9" of "January 9".
        if len == 0 || (minutes.is_none() && half.is_none()) {
            return None;
        }
        self.at += used + usize::from(half.is_some());
        Some((hour, minutes.map_or(0, |(m, _)| m), half))
    }

    fn hours(&mut self) -> (Option<Clock>, Option<Clock>) {
        let clock = |(hour, minute, half): (u32, u32, Option<bool>), other: Option<bool>| {
            let hour = match half.or(other) {
                Some(true) if hour < 12 => hour + 12,
                Some(false) if hour == 12 => 0,
                _ => hour,
            };
            (hour * 60 + minute) as Clock
        };
        let start = self.at;
        self.skip(&["arriving"]);
        let until = self.skip(&["by", "before"]);
        self.skip(&["between", "from", "at"]);
        // "4 - 8 PM": the first figure has no half of its own.
        let bare = self
            .number(0)
            .filter(|(h, len)| *h < 24 && *len <= 2)
            .filter(|_| self.mark(1, '-') && self.number(2).is_some());
        let first = match self.clock() {
            Some(first) => Some(first),
            None => bare.map(|(hour, _)| {
                self.at += 1;
                (hour, 0, None)
            }),
        };
        let Some(first) = first else {
            self.at = start;
            return (None, None);
        };
        if until {
            return (None, Some(clock(first, None)));
        }
        let joined = self.mark(0, '-') || matches!(self.word(0), "and" | "to");
        if joined {
            self.at += 1;
            if let Some(last) = self.clock() {
                return (Some(clock(first, last.2)), Some(clock(last, None)));
            }
        }
        if first.2.is_none() && bare.is_some() {
            self.at = start;
            return (None, None);
        }
        (None, Some(clock(first, None)))
    }

    fn due(&mut self) -> Option<Due> {
        self.skip(&["by", "on", "between", "from", "before"]);
        let first = self.day()?;
        let mut last = first;
        let start = self.at;
        let joined = self.mark(0, '-') || matches!(self.word(0), "and" | "to" | "through");
        if joined {
            self.at += 1;
            if let Some(day) = self.day() {
                last = day;
            } else if let Some((day, _)) = self
                .number(0)
                .filter(|(_, len)| *len <= 2 && !self.mark(1, ':'))
                .filter(|_| !matches!(self.word(1), "am" | "pm"))
            {
                // "January 9-12".
                self.at += 1;
                last = first.with_day(day).unwrap_or(first);
            } else {
                self.at = start;
            }
        }
        // The mail is never about a day before it, nor one months away.
        let ahead = |day: NaiveDate| (day - self.sent).num_days();
        if last < first || ahead(last) < -1 || ahead(last) > HORIZON {
            return None;
        }
        let (from, by) = self.hours();
        Some(Due {
            first: Day::of(first),
            last: Day::of(last),
            from,
            by,
        })
    }
}

/// The day a text starts with.
pub fn read(text: &str, sent: NaiveDate) -> Option<Due> {
    let tokens = tokens(text);
    Reader {
        tokens: &tokens,
        at: 0,
        sent,
    }
    .due()
}

/// The first day a text names after one of the cues, on the cue's line or
/// on the line below it.
pub fn find<'a>(lines: impl IntoIterator<Item = &'a str>, sent: NaiveDate) -> Option<Due> {
    let lines: Vec<&str> = lines
        .into_iter()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    lines.iter().enumerate().find_map(|(at, line)| {
        // "Out for delivery on December 17 at 9:41 am" is when it left.
        let low = line
            .to_lowercase()
            .replace("out for delivery", "out for ~~~~~~~~");
        let end = CUES
            .iter()
            .filter_map(|cue| low.find(cue).map(|from| from + cue.len()))
            .min()?;
        let rest = low.get(end..).unwrap_or_default();
        // Long sentences are terms and offers, not news of a parcel.
        if line.chars().count() > 200 {
            return None;
        }
        within(rest, sent).or_else(|| {
            let below = lines.get(at + 1)?;
            read(below, sent)
        })
    })
}

/// The first day anywhere in `text`.
fn within(text: &str, sent: NaiveDate) -> Option<Due> {
    let tokens = tokens(text);
    (0..tokens.len()).find_map(|at| {
        Reader {
            tokens: &tokens,
            at,
            sent,
        }
        .due()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Tuesday.
    fn sent() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()
    }

    fn date(month: u32, day: u32) -> Day {
        let year = if month < 6 { 2027 } else { 2026 };
        Day::of(NaiveDate::from_ymd_opt(year, month, day).unwrap())
    }

    fn at(hour: u16, minute: u16) -> Option<Clock> {
        Some(hour * 60 + minute)
    }

    #[test]
    fn days_are_read_the_ways_shops_write_them() {
        let one = |day: Day| (day, day);
        for (text, (first, last)) in [
            ("today", one(date(12, 15))),
            ("Tomorrow", one(date(12, 16))),
            ("tomorrow, December 17", one(date(12, 17))),
            ("Saturday", one(date(12, 19))),
            ("Tuesday", one(date(12, 15))),
            ("Monday", one(date(12, 21))),
            ("by December 28", one(date(12, 28))),
            ("Dec. 28th", one(date(12, 28))),
            ("28 December 2026", one(date(12, 28))),
            ("January 9", one(date(1, 9))),
            ("Mon, Jan 4", one(date(1, 4))),
            ("Thursday, December 17, 2026", one(date(12, 17))),
            ("Thursday, 12/17/2026", one(date(12, 17))),
            ("12/17/26", one(date(12, 17))),
            ("17/12/2026", one(date(12, 17))),
            ("2026-12-17", one(date(12, 17))),
            ("12-17-2026", one(date(12, 17))),
            ("January 9 - January 12", (date(1, 9), date(1, 12))),
            ("January 9-12", (date(1, 9), date(1, 12))),
            (
                "Sat, Dec 19 \u{2013} Fri, Dec 25",
                (date(12, 19), date(12, 25)),
            ),
            (
                "between December 19 and December 22",
                (date(12, 19), date(12, 22)),
            ),
            ("Friday to Monday", (date(12, 18), date(12, 21))),
        ] {
            let due = read(text, sent()).unwrap_or_else(|| panic!("{text}"));
            assert_eq!((due.first, due.last), (first, last), "{text}");
            assert_eq!((due.from, due.by), (None, None), "{text}");
        }
    }

    #[test]
    fn hours_follow_the_day() {
        for (text, day, from, by) in [
            (
                "today 4:00 PM - 8:00 PM",
                date(12, 15),
                at(16, 0),
                at(20, 0),
            ),
            ("today by 10 PM", date(12, 15), None, at(22, 0)),
            (
                "overnight 4 AM \u{2013} 8 AM",
                date(12, 16),
                at(4, 0),
                at(8, 0),
            ),
            ("tomorrow 4 - 8 p.m.", date(12, 16), at(16, 0), at(20, 0)),
            (
                "Thursday, December 17, 2026 arriving by 9:00pm",
                date(12, 17),
                None,
                at(21, 0),
            ),
            (
                "Thursday, December 17, 2026 Between 9:30am and 1:30pm",
                date(12, 17),
                at(9, 30),
                at(13, 30),
            ),
            ("Friday 10:00 - 12:00", date(12, 18), at(10, 0), at(12, 0)),
            ("Friday by noon", date(12, 18), None, None),
            (
                "today 12:15 AM - 1:00 AM",
                date(12, 15),
                at(0, 15),
                at(1, 0),
            ),
            ("today by 12 PM", date(12, 15), None, at(12, 0)),
        ] {
            let due = read(text, sent()).unwrap_or_else(|| panic!("{text}"));
            assert_eq!((due.last, due.from, due.by), (day, from, by), "{text}");
        }
    }

    #[test]
    fn what_is_no_day_is_none() {
        for text in [
            "",
            "soon",
            "to your door",
            "May we help?",
            "9400100000000000000006",
            "12-17",
            "February 30",
            "13/13/2026",
            "December 1, 2026",
            "December 17, 2028",
            "99999999999 and 88888888",
        ] {
            assert_eq!(read(text, sent()), None, "{text}");
        }
    }

    #[test]
    fn a_day_counts_after_its_cue_on_that_line_or_the_next() {
        let found = |text: &str| find(text.lines(), sent()).map(|due| due.last);
        assert_eq!(
            found("Order placed December 14\nArriving tomorrow"),
            Some(date(12, 16))
        );
        assert_eq!(
            found("Estimated delivery:\n\n  Sat, Dec 19"),
            Some(date(12, 19))
        );
        assert_eq!(
            found("Expected to arrive by December 28"),
            Some(date(12, 28))
        );
        assert_eq!(
            found("USPS expects to deliver your package today by 9:00pm."),
            Some(date(12, 15))
        );
        assert_eq!(found("Now expected tomorrow by 9 PM"), Some(date(12, 16)));
        assert_eq!(found("Your order was placed on December 14"), None);
        assert_eq!(
            found("Your item is out for delivery on December 15, 2026 at 9:41 am"),
            None
        );
        assert_eq!(found("Arriving soon\nDana Reyes\nToday only"), None);
        let terms = format!(
            "Arrives by December 20 {}",
            "when you order now ".repeat(20)
        );
        assert_eq!(found(&terms), None, "an offer, not news");
    }
}
