//! Dark colours for mail that paints its own, which [`adapt`] makes from
//! the cleaned HTML a sender designed for a white page.
//!
//! Turning a newsletter's colours over by a filter (`invert`) shifts every
//! hue and turns pictures into negatives. This module instead rewrites
//! each colour the message names, by the role the colour plays:
//!
//! - a background or a shadow that is light becomes dark, keeping its hue,
//!   so a white card becomes the dark paper and a pale yellow notice a
//!   deep olive one; a background that is dark already stays as it is;
//! - text that is dark becomes light, keeping its hue, so a link stays
//!   blue and a warning red; text that is light already stays light;
//! - a border keeps standing out from the paper it now sits on.
//!
//! Lightness is read and set in Oklab, where equal steps look equal, so a
//! grey ramp keeps its order and a brand colour keeps its tone. Every
//! background ends up in a dark band and every text colour in a light one,
//! which keeps text readable on whatever background it sat on before.
//! Pictures are left alone: a photograph should not change.
//!
//! The rewrite reads the `style` attributes, the old `bgcolor` and
//! `color` attributes, and the `<style>` blocks of HTML the cleaner wrote
//! (`crate::sanitize`), whose attributes are always double-quoted. It
//! never adds a declaration or an element, so nothing a message could not
//! already do becomes possible.

use std::fmt::Write;
use std::sync::LazyLock;

/// What a colour is used for, which decides where it moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Text, carets and text decorations.
    Ink,
    /// Backgrounds, gradients and shadows.
    Paper,
    /// Borders, outlines and rules.
    Edge,
}

/// The Oklab lightness white paper becomes: a step above the dark page
/// (`#1e1e21`) the message sits on, so the message still reads as a sheet.
const PAPER_L: f64 = 0.27;
/// How far the lightest of the light backgrounds above mid grey spread
/// over the dark band, so a grey panel on a white card stays apart from it.
const PAPER_SPREAD: f64 = 0.30;
/// Text this dark or darker turns light; lighter text keeps its colour.
const INK_TURN: f64 = 0.62;
/// The lightness black text becomes. Not white: pure white text on the
/// dark paper glares in a long newsletter.
const INK_TOP: f64 = 0.94;
/// How much of the light band text spreads over: black lands at
/// [`INK_TOP`] and the lightest text that turns at `INK_TOP - INK_SPREAD`,
/// which is [`INK_FLOOR`].
const INK_SPREAD: f64 = 0.22;
/// The least lightness text keeps after the rewrite.
const INK_FLOOR: f64 = 0.72;

/// The colour of the paper an adapted message sits on: white, adapted.
pub fn paper() -> &'static str {
    static PAPER: LazyLock<String> =
        LazyLock::new(|| map(Rgba::opaque(255, 255, 255), Role::Paper).css());
    &PAPER
}

/// The colour of text that names none: the near-black the light page
/// uses (`#1d1d20`), adapted.
pub fn ink() -> &'static str {
    static INK: LazyLock<String> =
        LazyLock::new(|| map(Rgba::opaque(0x1d, 0x1d, 0x20), Role::Ink).css());
    &INK
}

/// The colour of a link that names none: the light page's link blue
/// (`#1c71d8`), adapted.
pub fn link() -> &'static str {
    static LINK: LazyLock<String> =
        LazyLock::new(|| map(Rgba::opaque(0x1c, 0x71, 0xd8), Role::Ink).css());
    &LINK
}

/// `html`, cleaned, with every colour it names moved for a dark page.
pub fn adapt(html: &str) -> String {
    let mut out = String::with_capacity(html.len() + html.len() / 16);
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let Some(close) = tag_end(rest) else {
            break;
        };
        let tag = &rest[..close];
        out.push_str(&adapt_tag(tag));
        rest = &rest[close..];
        if is_style_start(tag) {
            let end = find_ascii_ci(rest, "</style").unwrap_or(rest.len());
            out.push_str(&adapt_sheet(&rest[..end], 0));
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    out
}

/// Where the tag at the start of `html` ends, just past its `>`. The
/// cleaner quotes every attribute value and escapes `>` inside none of
/// them, but a quoted `>` is skipped to be safe.
fn tag_end(html: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in html.char_indices().skip(1) {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return Some(i + 1),
            _ => {}
        }
    }
    None
}

fn is_style_start(tag: &str) -> bool {
    tag.get(..6)
        .is_some_and(|t| t.eq_ignore_ascii_case("<style"))
        && tag[6..].starts_with(|c: char| c == '>' || c == '/' || c.is_ascii_whitespace())
}

fn find_ascii_ci(haystack: &str, needle: &str) -> Option<usize> {
    let lower = haystack.to_ascii_lowercase();
    lower.find(needle)
}

/// One tag with the colours in its attributes moved.
fn adapt_tag(tag: &str) -> String {
    if tag.starts_with("</") || tag.starts_with("<!") {
        return tag.to_string();
    }
    let mut out = String::with_capacity(tag.len() + 8);
    let mut rest = tag;
    while let Some(eq) = rest.find("=\"") {
        let name_start = rest[..eq]
            .rfind(|c: char| c.is_ascii_whitespace())
            .map_or(0, |i| i + 1);
        let name = rest[name_start..eq].to_ascii_lowercase();
        let value_start = eq + 2;
        let Some(value_len) = rest[value_start..].find('"') else {
            break;
        };
        let value = &rest[value_start..value_start + value_len];
        out.push_str(&rest[..value_start]);
        let changed = match name.as_str() {
            "style" => Some(escape(&adapt_declarations(&unescape(value)))),
            "bgcolor" => legacy(value).map(|c| map(c, Role::Paper).css()),
            "color" => legacy(value).map(|c| map(c, Role::Ink).css()),
            _ => None,
        };
        out.push_str(changed.as_deref().unwrap_or(value));
        rest = &rest[value_start + value_len..];
    }
    out.push_str(rest);
    out
}

/// The character references the serializer writes inside a double-quoted
/// attribute, read back.
fn unescape(value: &str) -> String {
    if !value.contains('&') {
        return value.to_string();
    }
    value
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

fn escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            c => out.push(c),
        }
    }
    out
}

/// A colour an old attribute names: a colour CSS reads, or three or six
/// hex digits without their `#`, as a browser reads them.
fn legacy(value: &str) -> Option<Rgba> {
    let value = value.trim();
    parse_color(value).or_else(|| {
        let hex = matches!(value.len(), 3 | 6) && value.chars().all(|c| c.is_ascii_hexdigit());
        hex.then(|| parse_hex(value)).flatten()
    })
}

/// How deep grouping rules and nested functions are read. A sender can
/// nest them as deep as they like, and each level is a call; past this
/// the rest is copied as it is, rather than letting a message run the
/// stack out.
const MAX_DEPTH: usize = 12;

/// A stylesheet with the colours in its declarations moved. Rules inside
/// grouping rules such as `@media` are read the same way, `depth` levels
/// down already.
fn adapt_sheet(css: &str, depth: usize) -> String {
    if depth > MAX_DEPTH {
        return css.to_string();
    }
    let mut out = String::with_capacity(css.len() + css.len() / 16);
    let mut rest = css;
    loop {
        let Some(open) = find_outside(rest, '{') else {
            out.push_str(rest);
            return out;
        };
        let prelude = &rest[..open];
        let Some(close) = matching_brace(rest, open) else {
            out.push_str(rest);
            return out;
        };
        out.push_str(&rest[..=open]);
        let inner = &rest[open + 1..close];
        let head = without_comments(prelude);
        let head = head
            .trim_start_matches(|c: char| c.is_whitespace() || c == ';' || c == '}')
            .to_ascii_lowercase();
        let grouping = [
            "@media",
            "@supports",
            "@container",
            "@layer",
            "@document",
            "@-moz-document",
        ]
        .iter()
        .any(|at| head.trim_start().starts_with(at));
        if grouping {
            out.push_str(&adapt_sheet(inner, depth + 1));
        } else if head.trim_start().starts_with('@') {
            // `@font-face`, `@keyframes` and the like: copied as they are.
            out.push_str(inner);
        } else {
            out.push_str(&adapt_declarations(inner));
        }
        out.push('}');
        rest = &rest[close + 1..];
    }
}

/// The first `wanted` in `css` outside comments and strings.
fn find_outside(css: &str, wanted: char) -> Option<usize> {
    let bytes = css.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(_) if b == b'\\' => i += 1,
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if unquoted_url_end(bytes, i).is_some() => {
                // A `/*` inside it is part of the address, not a comment.
                i = unquoted_url_end(bytes, i).unwrap_or(i);
            }
            None if b == b'/' && bytes.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| i + 2 + end + 1);
            }
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == wanted as u8 => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

/// When an unquoted `url(` starts at `at`, where its `)` is. Such an
/// address may hold `/*`, `;` or `{` as plain characters, so the scanners
/// step over it whole. A quoted address is left to their string handling.
fn unquoted_url_end(bytes: &[u8], at: usize) -> Option<usize> {
    let starts = bytes.get(at..at + 4)?.eq_ignore_ascii_case(b"url(")
        && (at == 0
            || !(bytes[at - 1].is_ascii_alphanumeric() || matches!(bytes[at - 1], b'-' | b'_')));
    if !starts {
        return None;
    }
    let mut i = at + 4;
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    if matches!(bytes.get(i), Some(b'"' | b'\'')) {
        return None;
    }
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b')' => return Some(i),
            _ => i += 1,
        }
    }
    None
}

/// The `}` that closes the `{` at `open`, counting the blocks inside.
fn matching_brace(css: &str, open: usize) -> Option<usize> {
    let bytes = css.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(_) if b == b'\\' => i += 1,
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if unquoted_url_end(bytes, i).is_some() => {
                // A `/*` inside it is part of the address, not a comment.
                i = unquoted_url_end(bytes, i).unwrap_or(i);
            }
            None if b == b'/' && bytes.get(i + 1) == Some(&b'*') => {
                i = css[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| i + 2 + end + 1);
            }
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'{' => depth += 1,
            None if b == b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            None => {}
        }
        i += 1;
    }
    None
}

/// A list of declarations, as a `style` attribute or a rule holds them,
/// with the colours of the properties that paint moved. A nested block,
/// which CSS nesting allows, is copied as it is.
fn adapt_declarations(list: &str) -> String {
    let mut out = String::with_capacity(list.len() + 16);
    for (i, declaration) in split_top(list, ';').into_iter().enumerate() {
        if i > 0 {
            out.push(';');
        }
        if declaration.contains('{') {
            out.push_str(declaration);
            continue;
        }
        let Some(colon) = find_outside(declaration, ':') else {
            out.push_str(declaration);
            continue;
        };
        let name = without_comments(&declaration[..colon])
            .trim()
            .to_ascii_lowercase();
        match role_of(&name) {
            Some(role) => {
                out.push_str(&declaration[..=colon]);
                out.push_str(&adapt_value(&declaration[colon + 1..], role, 0));
            }
            None => out.push_str(declaration),
        }
    }
    out
}

/// `list` cut at each `separator` outside parentheses, strings and comments.
fn split_top(list: &str, separator: char) -> Vec<&str> {
    let bytes = list.as_bytes();
    let mut parts = Vec::new();
    let (mut depth, mut start, mut i) = (0i32, 0, 0);
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(_) if b == b'\\' => i += 1,
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if unquoted_url_end(bytes, i).is_some() => {
                // A `/*` inside it is part of the address, not a comment.
                i = unquoted_url_end(bytes, i).unwrap_or(i);
            }
            None if b == b'/' && bytes.get(i + 1) == Some(&b'*') => {
                i = list[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |end| i + 2 + end + 1);
            }
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'(' || b == b'{' => depth += 1,
            None if b == b')' || b == b'}' => depth -= 1,
            None if depth <= 0 && b == separator as u8 => {
                parts.push(&list[start..i]);
                start = i + 1;
            }
            None => {}
        }
        i += 1;
    }
    parts.push(&list[start..]);
    parts
}

/// `css` with its comments taken out, for reading a property's name or a
/// rule's head; the text written out keeps them.
fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(at) = rest.find("/*") {
        out.push_str(&rest[..at]);
        out.push(' ');
        rest = rest[at + 2..]
            .find("*/")
            .map_or("", |end| &rest[at + 2 + end + 2..]);
    }
    out.push_str(rest);
    out
}

/// The role a property's colours play, or `None` for a property whose
/// value names no colour worth moving.
fn role_of(property: &str) -> Option<Role> {
    let property = property.strip_prefix("-webkit-").unwrap_or(property);
    match property {
        "color"
        | "text-fill-color"
        | "caret-color"
        | "text-decoration-color"
        | "text-emphasis-color"
        | "text-decoration" => Some(Role::Ink),
        "background" | "background-color" | "background-image" | "box-shadow" | "text-shadow" => {
            Some(Role::Paper)
        }
        _ if property.starts_with("border")
            || property.starts_with("outline")
            || property.starts_with("column-rule") =>
        {
            Some(Role::Edge)
        }
        _ => None,
    }
}

/// A property's value with each colour in it moved for `role`. Addresses
/// in `url(...)` and quoted strings are left as they are.
fn adapt_value(value: &str, role: Role, depth: usize) -> String {
    if depth > MAX_DEPTH {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 8);
    let mut i = 0;
    let bytes = value.as_bytes();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let end = value[i + 1..]
                .find(b as char)
                .map_or(value.len(), |e| i + 1 + e + 1);
            out.push_str(&value[i..end]);
            i = end;
        } else if b == b'#' {
            let len = value[i + 1..]
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(value.len() - i - 1);
            let token = &value[i..i + 1 + len];
            match parse_hex(&token[1..]) {
                Some(color) => out.push_str(&map(color, role).css()),
                None => out.push_str(token),
            }
            i += 1 + len;
        } else if b.is_ascii_alphabetic() || b == b'-' {
            let len = value[i..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
                .unwrap_or(value.len() - i);
            let word = &value[i..i + len];
            let after = i + len;
            if value[after..].starts_with('(') {
                let Some(paren) = closing_paren(&value[after..]) else {
                    // A call that never closes is copied as it is.
                    out.push_str(&value[i..]);
                    break;
                };
                let close = after + paren + 1;
                let call = &value[i..close];
                if word.eq_ignore_ascii_case("url") {
                    out.push_str(call);
                } else if let Some(color) = parse_color(call) {
                    out.push_str(&map(color, role).css());
                } else {
                    // A gradient or another function: the colours inside
                    // move, the rest stays.
                    out.push_str(word);
                    out.push('(');
                    out.push_str(&adapt_value(&value[after + 1..close - 1], role, depth + 1));
                    out.push(')');
                }
                i = close;
            } else {
                match named(&word.to_ascii_lowercase()) {
                    Some(color) => out.push_str(&map(color, role).css()),
                    None => out.push_str(word),
                }
                i = after;
            }
        } else {
            let c = value[i..].chars().next().expect("inside the value");
            out.push(c);
            i += c.len_utf8();
        }
    }
    out
}

/// Where the `)` that closes the `(` starting `call` is, counting the
/// calls inside and skipping quoted strings.
fn closing_paren(call: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut quote = None;
    for (i, c) in call.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// An sRGB colour with its alpha.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Rgba {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

impl Rgba {
    const fn opaque(r: u8, g: u8, b: u8) -> Rgba {
        Rgba {
            r: r as f64 / 255.0,
            g: g as f64 / 255.0,
            b: b as f64 / 255.0,
            a: 1.0,
        }
    }

    fn css(self) -> String {
        let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        let (r, g, b) = (channel(self.r), channel(self.g), channel(self.b));
        if self.a >= 1.0 {
            format!("#{r:02x}{g:02x}{b:02x}")
        } else {
            let mut alpha = String::new();
            let _ = write!(alpha, "{:.3}", self.a.clamp(0.0, 1.0));
            let alpha = alpha.trim_end_matches('0').trim_end_matches('.');
            format!(
                "rgba({r},{g},{b},{})",
                if alpha.is_empty() { "0" } else { alpha }
            )
        }
    }
}

fn parse_hex(digits: &str) -> Option<Rgba> {
    if !digits.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |i: usize| u8::from_str_radix(&digits[i..=i], 16).ok().map(|v| v * 17);
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    let (r, g, b, a) = match digits.len() {
        3 => (nibble(0)?, nibble(1)?, nibble(2)?, 255),
        4 => (nibble(0)?, nibble(1)?, nibble(2)?, nibble(3)?),
        6 => (byte(0)?, byte(2)?, byte(4)?, 255),
        8 => (byte(0)?, byte(2)?, byte(4)?, byte(6)?),
        _ => return None,
    };
    let mut color = Rgba::opaque(r, g, b);
    color.a = f64::from(a) / 255.0;
    Some(color)
}

/// A colour CSS spells as `#hex`, `rgb()`, `rgba()`, `hsl()`, `hsla()`
/// or a name, or `None` for anything else, `transparent` and
/// `currentColor` among them, which have nothing to move.
fn parse_color(text: &str) -> Option<Rgba> {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix('#') {
        return parse_hex(hex);
    }
    let lower = text.to_ascii_lowercase();
    let Some(open) = lower.find('(') else {
        return named(&lower);
    };
    let function = lower[..open].trim();
    let inner = lower[open + 1..].trim_end().strip_suffix(')')?;
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .collect();
    let alpha = |part: Option<&&str>| -> Option<f64> {
        match part {
            None => Some(1.0),
            Some(p) => match p.strip_suffix('%') {
                Some(pct) => pct.parse::<f64>().ok().map(|v| v / 100.0),
                None => p.parse::<f64>().ok(),
            },
        }
    };
    match function {
        "rgb" | "rgba" if parts.len() >= 3 => {
            let channel = |p: &str| -> Option<f64> {
                match p.strip_suffix('%') {
                    Some(pct) => pct.parse::<f64>().ok().map(|v| v / 100.0),
                    None => p.parse::<f64>().ok().map(|v| v / 255.0),
                }
            };
            Some(Rgba {
                r: channel(parts[0])?.clamp(0.0, 1.0),
                g: channel(parts[1])?.clamp(0.0, 1.0),
                b: channel(parts[2])?.clamp(0.0, 1.0),
                a: alpha(parts.get(3))?.clamp(0.0, 1.0),
            })
        }
        "hsl" | "hsla" if parts.len() >= 3 => {
            let hue = parts[0].trim_end_matches("deg").parse::<f64>().ok()?;
            let percent = |p: &str| p.strip_suffix('%').unwrap_or(p).parse::<f64>().ok();
            let (s, l) = (percent(parts[1])? / 100.0, percent(parts[2])? / 100.0);
            let (r, g, b) = hsl_to_rgb(hue, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
            Some(Rgba {
                r,
                g,
                b,
                a: alpha(parts.get(3))?.clamp(0.0, 1.0),
            })
        }
        _ => None,
    }
}

fn hsl_to_rgb(hue: f64, s: f64, l: f64) -> (f64, f64, f64) {
    let h = hue.rem_euclid(360.0) / 360.0;
    let q = if l < 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let p = 2.0 * l - q;
    let channel = |mut t: f64| {
        t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    (channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0))
}

/// The colour `color` becomes in the role it plays. A colour already
/// right for a dark page comes back exactly as it was.
fn map(color: Rgba, role: Role) -> Rgba {
    let (l, c, h) = oklch(color);
    let (l2, c2) = match role {
        Role::Paper if l > 0.5 => {
            let l2 = PAPER_L + (1.0 - l) * PAPER_SPREAD;
            // Pale tints keep their hue; a vivid button keeps most of
            // its colour, a little quieter on the dark page.
            (l2, c * 0.85)
        }
        Role::Paper => return color,
        Role::Ink if l < INK_TURN => (INK_TOP - l / INK_TURN * INK_SPREAD, c),
        Role::Ink if l >= INK_FLOOR => return color,
        Role::Ink => (INK_FLOOR, c),
        Role::Edge if l > 0.5 => (PAPER_L + 0.10 + (1.0 - l) * PAPER_SPREAD, c * 0.85),
        Role::Edge => (0.62 - l * 0.4, c),
    };
    let (r, g, b) = from_oklch(l2, c2, h);
    Rgba {
        r,
        g,
        b,
        a: color.a,
    }
}

fn linear(v: f64) -> f64 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn gamma(v: f64) -> f64 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

fn oklch(color: Rgba) -> (f64, f64, f64) {
    let (r, g, b) = (linear(color.r), linear(color.g), linear(color.b));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let lightness = 0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s;
    let a = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let bb = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    (lightness, a.hypot(bb), bb.atan2(a))
}

/// The sRGB colour of an Oklch one, with its chroma lowered until it fits
/// in sRGB, so a hue is never traded for a clipped channel.
fn from_oklch(l: f64, c: f64, h: f64) -> (f64, f64, f64) {
    let attempt = |c: f64| {
        let (a, b) = (c * h.cos(), c * h.sin());
        let l_ = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
        let m_ = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
        let s_ = (l - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
        (
            4.076_741_662_1 * l_ - 3.307_711_591_3 * m_ + 0.230_969_929_2 * s_,
            -1.268_438_004_6 * l_ + 2.609_757_401_1 * m_ - 0.341_319_396_5 * s_,
            -0.004_196_086_3 * l_ - 0.703_418_614_7 * m_ + 1.707_614_701 * s_,
        )
    };
    let fits = |(r, g, b): (f64, f64, f64)| {
        let ok = |v: f64| (-1e-4..=1.0 + 1e-4).contains(&v);
        ok(r) && ok(g) && ok(b)
    };
    let mut rgb = attempt(c);
    if !fits(rgb) {
        let (mut low, mut high) = (0.0, c);
        for _ in 0..24 {
            let mid = (low + high) / 2.0;
            if fits(attempt(mid)) {
                low = mid;
            } else {
                high = mid;
            }
        }
        rgb = attempt(low);
    }
    (
        gamma(rgb.0.clamp(0.0, 1.0)),
        gamma(rgb.1.clamp(0.0, 1.0)),
        gamma(rgb.2.clamp(0.0, 1.0)),
    )
}

/// The colour a CSS name stands for. `transparent` and `currentcolor`
/// are not here: they have nothing to move.
fn named(name: &str) -> Option<Rgba> {
    let hex = NAMED
        .binary_search_by(|(n, _)| n.cmp(&name))
        .ok()
        .map(|i| NAMED[i].1)?;
    Some(Rgba::opaque(
        (hex >> 16) as u8,
        ((hex >> 8) & 0xff) as u8,
        (hex & 0xff) as u8,
    ))
}

/// The CSS named colours, in byte order for the binary search.
const NAMED: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// WCAG's contrast ratio between two opaque colours.
    fn contrast(a: Rgba, b: Rgba) -> f64 {
        let luminance =
            |c: Rgba| 0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b);
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    fn hex(text: &str) -> Rgba {
        parse_color(text).expect("a colour")
    }

    #[test]
    fn the_names_are_sorted_for_the_search() {
        assert!(NAMED.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(named("white"), Some(Rgba::opaque(255, 255, 255)));
        assert_eq!(named("rebeccapurple"), Some(Rgba::opaque(0x66, 0x33, 0x99)));
        assert_eq!(named("transparent"), None);
    }

    #[test]
    fn colours_parse_in_every_spelling() {
        let white = Rgba::opaque(255, 255, 255);
        for spelling in [
            "#fff",
            "#FFFFFF",
            "#ffff",
            "#ffffffff",
            "white",
            "White",
            "rgb(255,255,255)",
            "rgb(255 255 255)",
            "rgba(255, 255, 255, 1)",
            "rgb(100%,100%,100%)",
            "hsl(0, 0%, 100%)",
            "hsla(120deg 50% 100% / 1)",
        ] {
            assert_eq!(parse_color(spelling), Some(white), "{spelling}");
        }
        assert_eq!(parse_color("rgba(0,0,0,.5)").map(|c| c.a), Some(0.5));
        assert_eq!(parse_color("#12"), None);
        assert_eq!(parse_color("currentColor"), None);
        assert_eq!(parse_color("transparent"), None);
    }

    #[test]
    fn white_paper_becomes_the_dark_paper_and_black_text_turns_light() {
        let paper = map(hex("#ffffff"), Role::Paper);
        let ink = map(hex("#000000"), Role::Ink);
        let (paper_l, _, _) = oklch(paper);
        assert!((paper_l - PAPER_L).abs() < 0.01, "{paper_l}");
        assert!(contrast(paper, ink) > 12.0, "{}", contrast(paper, ink));
        assert_eq!(super::paper(), paper.css());
    }

    /// Pairs a sender chose for a white page stay readable once both move.
    #[test]
    fn text_stays_readable_on_the_background_it_had() {
        let pairs = [
            ("#ffffff", "#333333"),
            ("#ffffff", "#999999"),
            ("#f4f4f4", "#222222"),
            ("#fff3cd", "#856404"),
            ("#d4edda", "#155724"),
            ("#f8d7da", "#721c24"),
            ("#e8f0fe", "#1a73e8"),
            ("#1a73e8", "#ffffff"),
            ("#0072c6", "#ffffff"),
            ("#ffc107", "#000000"),
            ("#333333", "#ffffff"),
            ("#222222", "#cccccc"),
            ("#ffeb3b", "#212121"),
            ("#8bc34a", "#ffffff"),
            ("#e53935", "#ffffff"),
            ("#fafafa", "#757575"),
        ];
        for (background, text) in pairs {
            let before = contrast(hex(background), hex(text));
            let after = contrast(map(hex(background), Role::Paper), map(hex(text), Role::Ink));
            assert!(
                after >= 4.5 || after >= before,
                "{text} on {background}: {before:.2} before, {after:.2} after"
            );
        }
    }

    #[test]
    fn hues_survive_the_move() {
        for (color, role) in [
            ("#1a73e8", Role::Ink),
            ("#d93025", Role::Ink),
            ("#188038", Role::Ink),
            ("#fff3cd", Role::Paper),
            ("#e8f0fe", Role::Paper),
            ("#1a73e8", Role::Paper),
        ] {
            let (_, c, h) = oklch(hex(color));
            let (_, c2, h2) = oklch(map(hex(color), role));
            let turn = (h - h2).abs().min(std::f64::consts::TAU - (h - h2).abs());
            assert!(c2 < 0.02 || turn < 0.15, "{color} turned {turn:.3} rad");
            assert!(c < 0.02 || c2 > 0.01, "{color} lost its colour");
        }
    }

    #[test]
    fn dark_designs_stay_dark_and_light_text_stays_light() {
        for dark in ["#121212", "#1e1e1e", "#2d2d2d"] {
            assert_eq!(map(hex(dark), Role::Paper).css(), hex(dark).css());
        }
        let (l, _, _) = oklch(map(hex("#ffffff"), Role::Ink));
        assert!(l > 0.99);
    }

    #[test]
    fn borders_stand_out_from_the_paper() {
        let paper = map(hex("#ffffff"), Role::Paper);
        for border in ["#dddddd", "#e0e0e0", "#000000", "#333333", "#ffffff"] {
            let edge = map(hex(border), Role::Edge);
            assert!(contrast(paper, edge) > 1.3, "{border}");
        }
    }

    #[test]
    fn alpha_is_kept() {
        assert_eq!(
            map(hex("rgba(0,0,0,0.5)"), Role::Ink).a,
            0.5,
            "the alpha stays"
        );
        assert!(
            map(hex("rgba(0,0,0,0.5)"), Role::Ink)
                .css()
                .starts_with("rgba(")
        );
    }

    #[test]
    fn styles_change_only_their_colours() {
        let out = adapt_declarations(
            "color:#000;background:#fff url('https://x/a.png') no-repeat;font:12px \"Segoe UI\";border:1px solid #ddd !important;padding:0",
        );
        assert!(
            out.starts_with(&format!("color:{}", map(hex("#000"), Role::Ink).css())),
            "{out}"
        );
        assert!(out.contains("url('https://x/a.png') no-repeat"), "{out}");
        assert!(
            out.contains(&format!("background:{} url(", super::paper())),
            "{out}"
        );
        assert!(out.contains("font:12px \"Segoe UI\""), "{out}");
        assert!(
            out.contains(&format!(
                "solid {} !important",
                map(hex("#ddd"), Role::Edge).css()
            )),
            "{out}"
        );
        assert!(out.ends_with(";padding:0"), "{out}");
    }

    #[test]
    fn gradients_move_every_stop() {
        let out = adapt_declarations(
            "background-image:linear-gradient(to bottom, #ffffff 0%, rgb(240,240,240) 50%, white 100%)",
        );
        let paper = super::paper();
        assert!(
            out.contains(&format!("linear-gradient(to bottom, {paper} 0%,")),
            "{out}"
        );
        assert!(!out.contains("rgb(240,240,240)"), "{out}");
        assert!(out.ends_with(&format!("50%, {paper} 100%)")), "{out}");
        assert_eq!(out.matches('(').count(), out.matches(')').count(), "{out}");
    }

    #[test]
    fn words_that_are_no_colour_stay() {
        let out = adapt_declarations(
            "border-collapse:collapse;border-style:solid;color:inherit;background:transparent",
        );
        assert_eq!(
            out,
            "border-collapse:collapse;border-style:solid;color:inherit;background:transparent"
        );
    }

    #[test]
    fn a_stylesheet_moves_rules_and_grouped_rules_and_leaves_fonts() {
        let css = "body{background:#fff;color:#111}@media (max-width:600px){.a{color:black}}@font-face{font-family:X;src:url(x)}.b:hover{color:#00f}";
        let out = adapt_sheet(css, 0);
        assert!(
            out.contains(&format!("body{{background:{};", super::paper())),
            "{out}"
        );
        assert!(!out.contains("color:black"), "{out}");
        assert!(
            out.contains("@font-face{font-family:X;src:url(x)}"),
            "{out}"
        );
        assert!(out.contains(".b:hover{color:"), "{out}");
        assert!(!out.contains("color:#00f"), "{out}");
    }

    #[test]
    fn html_attributes_and_style_blocks_move_and_text_stays() {
        let html = "<style>.x{color:#000}</style><table bgcolor=\"#FFFFFF\"><tr><td style=\"color:#333;font-family:&quot;Segoe UI&quot;\"><font color=\"red\">color:#000 in text</font></td></tr></table>";
        let out = adapt(html);
        assert!(
            out.contains("color:#000 in text"),
            "text is not touched: {out}"
        );
        assert!(
            out.contains(&format!("bgcolor=\"{}\"", super::paper())),
            "{out}"
        );
        assert!(out.contains("font-family:&quot;Segoe UI&quot;"), "{out}");
        assert!(!out.contains("<style>.x{color:#000}"), "{out}");
        assert!(!out.contains("color=\"red\""), "{out}");
        assert!(out.contains("color=\"#"), "{out}");
    }

    #[test]
    fn a_legacy_attribute_may_leave_out_its_hash() {
        assert_eq!(legacy("ffffff"), Some(Rgba::opaque(255, 255, 255)));
        assert_eq!(legacy("fff"), Some(Rgba::opaque(255, 255, 255)));
        assert_eq!(legacy("nonsense"), None);
    }

    #[test]
    fn broken_css_loses_nothing() {
        for css in [
            "a{color:#000",
            "a{color:rgb(0,0",
            "}}}{",
            "a{b{c:d}",
            "/* x",
        ] {
            let out = adapt_sheet(css, 0);
            assert!(!out.is_empty() || css.is_empty(), "{css}");
        }
        assert_eq!(adapt("<p>a < b"), "<p>a < b");
        assert_eq!(adapt_value("rgb(0,0", Role::Ink, 0), "rgb(0,0");
    }

    /// A sender can nest functions and grouping rules without end; the
    /// rewrite stops reading deep ones rather than running the stack out.
    #[test]
    fn deep_nesting_is_copied_not_followed() {
        let deep = format!(
            "color:{}#000{}",
            "var(--a,".repeat(100_000),
            ")".repeat(100_000)
        );
        let out = adapt_declarations(&deep);
        assert_eq!(out.len(), deep.len(), "copied as it was past the limit");
        let sheet = format!(
            "{}a{{color:#000}}{}",
            "@media all{".repeat(50_000),
            "}".repeat(50_000)
        );
        assert_eq!(adapt_sheet(&sheet, 0).len(), sheet.len());
        // Shallow nesting is still read.
        assert!(!adapt_declarations("color:var(--a,#000)").contains("#000"));
    }

    /// An unquoted address may hold `/*`, which is no comment there: the
    /// declarations after it are still read, each by its own role.
    #[test]
    fn a_slash_star_in_an_address_is_no_comment() {
        let out =
            adapt_declarations("background:#fff url(https://example.com/*/hero.png);color:#000");
        assert!(out.contains("url(https://example.com/*/hero.png)"), "{out}");
        let ink = map(parse_color("#000").unwrap(), Role::Ink).css();
        assert!(out.ends_with(&format!("color:{ink}")), "{out}");
        let sheet = adapt_sheet("a{background:url(x/*/y.png)} b{color:#000}", 0);
        assert!(sheet.ends_with(&format!("b{{color:{ink}}}")), "{sheet}");
    }

    /// A comment before a property's name or inside a rule's head does not
    /// hide it.
    #[test]
    fn comments_hide_no_property() {
        let out = adapt_declarations("background:#fff; /* text; here */ color:#000");
        assert!(!out.contains("#000"), "{out}");
        assert!(out.contains("/* text; here */"), "{out}");
        let out = adapt_sheet("/* top */ @media screen { a { color: #000 } }", 0);
        assert!(!out.contains("#000"), "{out}");
    }
}
