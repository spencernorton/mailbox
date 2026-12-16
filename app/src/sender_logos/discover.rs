//! Multi-tier company logo discovery for a canonical sender domain:
//!
//! 1. BIMI DNS TXT (`default._bimi.<exact>` then `default._bimi.<domain>`).
//! 2. Direct HTTPS website icon discovery (`<head>` links, Web App Manifest,
//!    and well-known icon paths on the sender's own domain).
//! 3. Privacy-gated fallback (DuckDuckGo Icons, then Google Favicon V2) ONLY
//!    when direct resolution found no sharp mark and DNS confirms the domain
//!    is a publicly routable host.

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::pin::Pin;
use std::time::{Duration, Instant};

use base64::Engine;
use mailrs_mime::html::{Piece, walk};
use serde::Deserialize;
use gtk::gio;
use gtk::prelude::CancellableExt;
use tokio::sync::Semaphore;
use url::Url;

use super::domain::SenderTarget;
use super::render::{NormalizedLogo, normalize_to_png};

/// Maximum HTML bytes inspected when looking for `<head>` icon links.
pub(crate) const MAX_HTML_BYTES: usize = 256 * 1024;
/// Maximum Web App Manifest JSON size read.
pub(crate) const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// Maximum image or SVG size downloaded for one logo candidate.
pub(crate) const MAX_IMAGE_BYTES: usize = 512 * 1024;

/// Native shorter edge considered crisp enough to stop looking further.
const SHARP_EDGE: u32 = 32;

/// Maximum icon candidates attempted from a single HTML document.
const MAX_HTML_CANDIDATES: usize = 4;

/// Maximum wall-clock budget spent on direct website fetches (Tier 2) before
/// yielding to Tier 3 fallbacks so tarpitted WAFs never starve the domain.
const DIRECT_BUDGET: Duration = Duration::from_secs(6);

/// What DNS reports for a company domain before any fallback proxy is queried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DnsStatus {
    /// At least one globally routable public A/AAAA/MX record exists.
    Public,
    /// The local resolver answers with private or internal addresses only:
    /// a DNS filter's block answer (an AdGuard block points at a LAN host)
    /// or a split-horizon zone. The domain is still a registrable public
    /// one (`domain::target` checked its suffix), so the public icon
    /// services may be asked; the domain itself is never contacted.
    Private,
    /// The domain does not exist or has no address or mail records.
    Absent,
    /// DNS lookup failed transiently (timeout, network unreachable, SERVFAIL).
    TransientError,
}

/// Outcome of one bounded HTTPS fetch.
#[derive(Debug, Clone)]
pub(crate) enum FetchOutcome {
    Ok {
        final_url: String,
        content_type: String,
        bytes: Vec<u8>,
    },
    /// Server answered with a non-2xx HTTP status (e.g. 403 WAF, 404 Not Found).
    HttpError,
    /// DNS/TCP/TLS/timeout failure before a valid HTTP response arrived.
    TransportError,
}

/// Overall result of resolving a company logo for one domain.
#[derive(Debug, Clone)]
pub(crate) enum ResolveResult {
    Found(Vec<u8>),
    /// Confirmed absent (safe to store in the 14-day negative disk cache).
    Missing,
    /// Transient network or resolver failure (retry later with backoff).
    TransientError,
}

/// Network boundary for logo discovery so unit tests run offline in memory.
pub(crate) trait LogoNet: Send + Sync {
    fn txt<'a>(
        &'a self,
        name: &'a str,
    ) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + 'a>>;

    fn dns_status<'a>(
        &'a self,
        domain: &'a str,
    ) -> Pin<Box<dyn Future<Output = DnsStatus> + Send + 'a>>;

    fn fetch<'a>(
        &'a self,
        url: &'a str,
        max_bytes: usize,
        accept: &'a str,
        stop_after_head: bool,
    ) -> Pin<Box<dyn Future<Output = FetchOutcome> + Send + 'a>>;
}

/// One candidate icon URL discovered from HTML or a Web App Manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IconCandidate {
    pub url: String,
    pub score: u32,
}

/// Parses a BIMI `l=https://...` logo URL from DNS TXT record strings.
pub(crate) fn parse_bimi_logo_url(records: &[String]) -> Option<String> {
    for record in records {
        let mut version_ok = false;
        let mut location: Option<String> = None;
        for part in record.split(';') {
            let Some((raw_key, raw_val)) = part.split_once('=') else {
                continue;
            };
            let key = raw_key.trim().to_ascii_lowercase();
            let val = raw_val.trim();
            match key.as_str() {
                "v" if val.eq_ignore_ascii_case("BIMI1") => version_ok = true,
                "l" if !val.is_empty() => {
                    if let Ok(parsed) = Url::parse(val)
                        && parsed.scheme() == "https"
                        && parsed.host_str().is_some()
                    {
                        location = Some(parsed.to_string());
                    }
                }
                _ => {}
            }
        }
        if version_ok && let Some(url) = location {
            return Some(url);
        }
    }
    None
}

/// Extracts scored icon candidates and an optional Web App Manifest URL from
/// an HTML document's `<head>`, honoring `<base href>`.
pub(crate) fn extract_html_icons(html: &str, page_url: &str) -> (Vec<IconCandidate>, Option<String>) {
    let mut base = Url::parse(page_url).ok();
    let mut raw_icons: Vec<(String, u32)> = Vec::new();
    let mut raw_manifest: Option<String> = None;
    let mut done_head = false;

    walk(html, |piece| {
        if done_head {
            return;
        }
        let Piece::Tag(tag) = piece else {
            return;
        };
        if tag.closing {
            if tag.name == "head" {
                done_head = true;
            }
            return;
        }
        match tag.name {
            "base" => {
                if let Some(href) = tag.attribute("href")
                    && let Some(ref current) = base
                    && let Ok(joined) = current.join(href.trim())
                    && joined.scheme() == "https"
                {
                    base = Some(joined);
                }
            }
            "link" => {
                let Some(rel) = tag.attribute("rel") else {
                    return;
                };
                let Some(href) = tag.attribute("href").map(str::trim).filter(|s| !s.is_empty()) else {
                    return;
                };
                let tokens: Vec<String> = rel
                    .split_whitespace()
                    .map(|t| t.to_ascii_lowercase())
                    .collect();
                if tokens.iter().any(|t| t == "manifest") && raw_manifest.is_none() {
                    raw_manifest = Some(href.to_string());
                    return;
                }
                if tokens.iter().any(|t| t == "mask-icon") {
                    return;
                }
                let is_apple = tokens
                    .iter()
                    .any(|t| t == "apple-touch-icon" || t == "apple-touch-icon-precomposed");
                let is_fluid = tokens.iter().any(|t| t == "fluid-icon");
                let is_icon = tokens.iter().any(|t| t == "icon");
                if !(is_apple || is_fluid || is_icon) {
                    return;
                }
                let sizes = tag.attribute("sizes").unwrap_or("");
                let mime = tag.attribute("type").unwrap_or("");
                let score = score_icon(is_apple, is_fluid, sizes, mime, href);
                raw_icons.push((href.to_string(), score));
            }
            "meta" => {
                if tag
                    .attribute("name")
                    .is_some_and(|n| n.eq_ignore_ascii_case("msapplication-tileimage"))
                    && let Some(content) = tag
                        .attribute("content")
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                {
                    raw_icons.push((content.to_string(), 80));
                }
            }
            _ => {}
        }
    });

    let resolve = |href: &str| -> Option<String> {
        if href.starts_with("data:image/") {
            return Some(href.to_string());
        }
        let joined = base.as_ref()?.join(href).ok()?;
        (joined.scheme() == "https").then(|| joined.to_string())
    };

    let mut seen = HashSet::new();
    let mut candidates: Vec<IconCandidate> = raw_icons
        .into_iter()
        .filter_map(|(href, score)| {
            let url = resolve(&href)?;
            seen.insert(url.clone()).then_some(IconCandidate { url, score })
        })
        .collect();
    candidates.sort_by_key(|a| std::cmp::Reverse(a.score));

    let manifest = raw_manifest.and_then(|href| resolve(&href));
    (candidates, manifest)
}

#[derive(Deserialize)]
struct WebManifest {
    #[serde(default)]
    icons: Vec<ManifestIcon>,
}

#[derive(Deserialize)]
struct ManifestIcon {
    #[serde(default)]
    src: String,
    #[serde(default)]
    sizes: String,
    #[serde(rename = "type", default)]
    mime: String,
    #[serde(default)]
    purpose: String,
}

/// Extracts scored icon candidates from a Web App Manifest JSON payload.
pub(crate) fn extract_manifest_icons(bytes: &[u8], manifest_url: &str) -> Vec<IconCandidate> {
    let Ok(base) = Url::parse(manifest_url) else {
        return Vec::new();
    };
    let Ok(manifest) = serde_json::from_slice::<WebManifest>(bytes) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for icon in manifest.icons {
        let src = icon.src.trim();
        if src.is_empty() {
            continue;
        }
        let purpose = icon.purpose.to_ascii_lowercase();
        if purpose == "monochrome" {
            continue;
        }
        let Ok(joined) = base.join(src) else {
            continue;
        };
        if joined.scheme() != "https" {
            continue;
        }
        let url = joined.to_string();
        if !seen.insert(url.clone()) {
            continue;
        }
        let mut score = score_icon(false, false, &icon.sizes, &icon.mime, &url);
        if purpose.contains("maskable") {
            score = score.saturating_add(4);
        }
        candidates.push(IconCandidate { url, score });
    }
    candidates.sort_by_key(|a| std::cmp::Reverse(a.score));
    candidates
}

fn score_icon(is_apple: bool, is_fluid: bool, sizes: &str, mime: &str, href: &str) -> u32 {
    let lower_href = href.to_ascii_lowercase();
    let lower_mime = mime.to_ascii_lowercase();
    let is_svg = lower_mime.contains("svg")
        || lower_href.contains(".svg")
        || lower_href.starts_with("data:image/svg+xml");
    let is_ico = lower_mime.contains("icon") || lower_href.ends_with(".ico");
    let max_size = parse_largest_size(sizes);

    if is_apple {
        return match max_size {
            Some(s) if s >= 120 => 105,
            Some(s) if s >= 64 => 100,
            None => 100,
            Some(_) => 85,
        };
    }
    if is_fluid {
        return 96;
    }
    if is_svg {
        return 92;
    }
    match max_size {
        Some(s) if (96..=512).contains(&s) => 88,
        Some(s) if s > 512 => 82,
        Some(s) if s >= 48 => 75,
        Some(s) if s >= 32 => 62,
        Some(_) => 22,
        None if is_ico => 42,
        None => 58,
    }
}

fn parse_largest_size(sizes: &str) -> Option<u32> {
    let mut best: Option<u32> = None;
    for token in sizes.split_whitespace() {
        if token.eq_ignore_ascii_case("any") {
            best = Some(best.map_or(256, |b| b.max(256)));
            continue;
        }
        if let Some((w, h)) = token.split_once(['x', 'X'])
            && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
            && w > 0
            && h > 0
        {
            let side = w.min(h);
            best = Some(best.map_or(side, |b| b.max(side)));
        }
    }
    best
}

/// Decodes an inline `data:image/...` icon URI found inside an HTML `<link>`.
pub(crate) fn decode_data_uri(uri: &str) -> Option<(String, Vec<u8>)> {
    let rest = uri.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    if payload.len() > MAX_IMAGE_BYTES * 2 {
        return None;
    }
    let mut parts = meta.split(';');
    let mime = parts.next()?.trim().to_ascii_lowercase();
    if !mime.starts_with("image/") {
        return None;
    }
    let is_base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    let bytes = if is_base64 {
        let compact: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
        base64::engine::general_purpose::STANDARD
            .decode(compact)
            .ok()?
    } else {
        percent_decode(payload)
    };
    (bytes.len() <= MAX_IMAGE_BYTES && !bytes.is_empty()).then_some((mime, bytes))
}

fn percent_decode(input: &str) -> Vec<u8> {
    let raw = input.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'%'
            && i + 2 < raw.len()
            && let Ok(hex) = std::str::from_utf8(&raw[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

async fn normalize_off_thread(
    decode_sem: &Arc<Semaphore>,
    bytes: Vec<u8>,
    content_type: String,
) -> Option<NormalizedLogo> {
    let permit = tokio::time::timeout(Duration::from_secs(4), Arc::clone(decode_sem).acquire_owned())
        .await
        .ok()?
        .ok()?;
    let cancellable = gio::Cancellable::new();
    let cancel_worker = cancellable.clone();
    match tokio::time::timeout(
        Duration::from_secs(8),
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            normalize_to_png(&bytes, &content_type, Some(&cancel_worker))
        }),
    )
    .await
    {
        Ok(Ok(logo)) => logo,
        _ => {
            cancellable.cancel();
            None
        }
    }
}

async fn fetch_and_normalize(
    net: &dyn LogoNet,
    decode_sem: &Arc<Semaphore>,
    url: &str,
) -> (Option<NormalizedLogo>, bool) {
    if url.starts_with("data:image/") {
        if let Some((mime, bytes)) = decode_data_uri(url) {
            return (normalize_off_thread(decode_sem, bytes, mime).await, false);
        }
        return (None, false);
    }
    let accept = "image/svg+xml,image/png,image/webp,image/x-icon,image/*;q=0.8,*/*;q=0.5";
    match net.fetch(url, MAX_IMAGE_BYTES, accept, false).await {
        FetchOutcome::Ok {
            content_type,
            bytes,
            ..
        } => (normalize_off_thread(decode_sem, bytes, content_type).await, false),
        FetchOutcome::HttpError => (None, false),
        FetchOutcome::TransportError => (None, true),
    }
}

/// Runs the full multi-tier logo discovery pipeline for `target`.
pub(crate) async fn resolve_logo(
    net: &dyn LogoNet,
    decode_sem: &Arc<Semaphore>,
    target: &SenderTarget,
) -> ResolveResult {
    resolve_logo_with_direct_budget(net, decode_sem, target, DIRECT_BUDGET).await
}

async fn resolve_logo_with_direct_budget(
    net: &dyn LogoNet,
    decode_sem: &Arc<Semaphore>,
    target: &SenderTarget,
    direct_budget: Duration,
) -> ResolveResult {
    // Tier 1: BIMI DNS TXT on the canonical registrable domain only so a
    // delegated subdomain's DNS cannot poison the canonical domain's cache.
    let bimi_query = format!("default._bimi.{}", target.domain);
    let txt = net.txt(&bimi_query).await;
    if let Some(logo_url) = parse_bimi_logo_url(&txt) {
        let (norm, _) = fetch_and_normalize(net, decode_sem, &logo_url).await;
        if let Some(logo) = norm {
            return ResolveResult::Found(logo.png);
        }
    }

    let mut fallback_best: Option<NormalizedLogo> = None;
    let mut reachable_origins: Vec<String> = Vec::new();
    let mut attempted_urls: HashSet<String> = HashSet::new();

    // Tier 2a: Direct HTTPS homepage `<head>` icon discovery + Web App Manifest,
    // bounded by `direct_budget` so tarpitted WAFs cannot starve Tier 3.
    let direct_deadline = Instant::now() + direct_budget;
    let homepages = [
        format!("https://{}/", target.domain),
        format!("https://www.{}/", target.domain),
    ];
    for page in &homepages {
        let remaining = direct_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let outcome = match tokio::time::timeout(
            remaining,
            net.fetch(
                page,
                MAX_HTML_BYTES,
                "text/html,application/xhtml+xml;q=0.9,*/*;q=0.5",
                true,
            ),
        )
        .await
        {
            Ok(outcome) => outcome,
            Err(_) => break,
        };
        match outcome {
            FetchOutcome::Ok {
                final_url,
                content_type,
                bytes,
            } => {
                if let Ok(parsed) = Url::parse(&final_url)
                    && let Some(origin) = origin_of(&parsed)
                    && !reachable_origins.contains(&origin)
                {
                    reachable_origins.push(origin);
                }
                if content_type.to_ascii_lowercase().contains("html") {
                    let html = String::from_utf8_lossy(&bytes);
                    let (candidates, manifest_url) = extract_html_icons(&html, &final_url);
                    for cand in candidates.into_iter().take(MAX_HTML_CANDIDATES) {
                        let remaining = direct_deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        if !attempted_urls.insert(cand.url.clone()) {
                            continue;
                        }
                        let Ok((norm, _)) =
                            tokio::time::timeout(remaining, fetch_and_normalize(net, decode_sem, &cand.url))
                                .await
                        else {
                            break;
                        };
                        if let Some(logo) = norm {
                            if logo.native_edge >= SHARP_EDGE {
                                return ResolveResult::Found(logo.png);
                            }
                            keep_better(&mut fallback_best, logo);
                        }
                    }
                    // Check Web App Manifest when HTML icons were missing or low-res.
                    let remaining = direct_deadline.saturating_duration_since(Instant::now());
                    if !remaining.is_zero()
                        && let Some(murl) = manifest_url
                        && let Ok(FetchOutcome::Ok {
                            final_url: mfinal,
                            bytes: mbytes,
                            ..
                        }) = tokio::time::timeout(
                            remaining,
                            net.fetch(
                                &murl,
                                MAX_MANIFEST_BYTES,
                                "application/manifest+json,application/json;q=0.9,*/*;q=0.5",
                                false,
                            ),
                        )
                        .await
                    {
                        for cand in extract_manifest_icons(&mbytes, &mfinal).into_iter().take(3) {
                            let remaining =
                                direct_deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                break;
                            }
                            if !attempted_urls.insert(cand.url.clone()) {
                                continue;
                            }
                            let Ok((norm, _)) = tokio::time::timeout(
                                remaining,
                                fetch_and_normalize(net, decode_sem, &cand.url),
                            )
                            .await
                            else {
                                break;
                            };
                            if let Some(logo) = norm {
                                if logo.native_edge >= SHARP_EDGE {
                                    return ResolveResult::Found(logo.png);
                                }
                                keep_better(&mut fallback_best, logo);
                            }
                        }
                    }
                }
                // Homepage reached cleanly; no need to fetch the second homepage alias.
                break;
            }
            FetchOutcome::HttpError => {
                if let Ok(parsed) = Url::parse(page)
                    && let Some(origin) = origin_of(&parsed)
                    && !reachable_origins.contains(&origin)
                {
                    reachable_origins.push(origin);
                }
            }
            FetchOutcome::TransportError => {}
        }
    }

    // Tier 2b: Well-known direct paths on reachable origins (helps SPAs and
    // WAFs that block `/` while serving `/apple-touch-icon.png` or `/favicon.ico`).
    for origin in &reachable_origins {
        let mut host_dead = false;
        for path in [
            "/apple-touch-icon.png",
            "/favicon.svg",
            "/favicon.png",
            "/favicon.ico",
        ] {
            if host_dead {
                break;
            }
            let remaining = direct_deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let url = format!("{origin}{path}");
            if !attempted_urls.insert(url.clone()) {
                continue;
            }
            let Ok((norm, transport_err)) =
                tokio::time::timeout(remaining, fetch_and_normalize(net, decode_sem, &url)).await
            else {
                break;
            };
            if transport_err {
                host_dead = true;
                continue;
            }
            if let Some(logo) = norm {
                if logo.native_edge >= SHARP_EDGE {
                    return ResolveResult::Found(logo.png);
                }
                keep_better(&mut fallback_best, logo);
            }
        }
    }

    // Tier 3: Privacy-gated fallback for WAF-blocked or icon-sparse public
    // domains, and for public domains the local DNS blocks or answers with
    // LAN addresses. It asks only DuckDuckGo and Google, never the domain,
    // so a DNS block keeps its effect. Never fires for a domain that does
    // not exist.
    let dns = net.dns_status(&target.domain).await;
    if matches!(dns, DnsStatus::Public | DnsStatus::Private) {
        let ddg = format!("https://icons.duckduckgo.com/ip3/{}.ico", target.domain);
        let (norm, ddg_transport_err) = fetch_and_normalize(net, decode_sem, &ddg).await;
        if let Some(logo) = norm {
            if logo.native_edge >= SHARP_EDGE {
                return ResolveResult::Found(logo.png);
            }
            keep_better(&mut fallback_best, logo);
        }

        let google = format!(
            "https://t2.gstatic.com/faviconV2?client=SOCIAL&type=FAVICON&fallback_opts=TYPE,SIZE,URL&url=https://{}&size=128",
            target.domain
        );
        let (norm, google_transport_err) = fetch_and_normalize(net, decode_sem, &google).await;
        if let Some(logo) = norm {
            if logo.native_edge >= SHARP_EDGE {
                return ResolveResult::Found(logo.png);
            }
            keep_better(&mut fallback_best, logo);
        }

        if let Some(best) = fallback_best {
            return ResolveResult::Found(best.png);
        }
        // Only cache a 14-day negative entry when fallback lookup completed
        // cleanly without transport errors.
        if ddg_transport_err || google_transport_err {
            return ResolveResult::TransientError;
        }
        return ResolveResult::Missing;
    }

    if let Some(best) = fallback_best {
        return ResolveResult::Found(best.png);
    }

    match dns {
        DnsStatus::TransientError => ResolveResult::TransientError,
        _ => ResolveResult::Missing,
    }
}

fn origin_of(url: &Url) -> Option<String> {
    let host = url.host_str()?;
    Some(format!("{}://{host}", url.scheme()))
}

fn keep_better(slot: &mut Option<NormalizedLogo>, candidate: NormalizedLogo) {
    let replace = slot
        .as_ref()
        .is_none_or(|cur| candidate.native_edge > cur.native_edge);
    if replace {
        *slot = Some(candidate);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use gtk::prelude::TextureExt;
    use gtk::{gdk, glib};

    use super::*;

    fn sample_png(edge: i32, color: [u8; 4]) -> Vec<u8> {
        let mut pixels = Vec::with_capacity((edge * edge * 4) as usize);
        for y in 0..edge {
            for x in 0..edge {
                let inner = x >= edge / 4 && x < 3 * edge / 4 && y >= edge / 4 && y < 3 * edge / 4;
                if inner {
                    pixels.extend_from_slice(&color);
                } else {
                    pixels.extend_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        let tex = gdk::MemoryTexture::new(
            edge,
            edge,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(pixels),
            edge as usize * 4,
        );
        tex.save_to_png_bytes().to_vec()
    }

    #[derive(Default)]
    struct FakeNet {
        txt: HashMap<String, Vec<String>>,
        dns: HashMap<String, DnsStatus>,
        pages: HashMap<String, FetchOutcome>,
        fetched: Mutex<Vec<String>>,
    }

    impl LogoNet for FakeNet {
        fn txt<'a>(
            &'a self,
            name: &'a str,
        ) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + 'a>> {
            let out = self.txt.get(name).cloned().unwrap_or_default();
            Box::pin(async move { out })
        }

        fn dns_status<'a>(
            &'a self,
            domain: &'a str,
        ) -> Pin<Box<dyn Future<Output = DnsStatus> + Send + 'a>> {
            let status = self
                .dns
                .get(domain)
                .copied()
                .unwrap_or(DnsStatus::Absent);
            Box::pin(async move { status })
        }

        fn fetch<'a>(
            &'a self,
            url: &'a str,
            _max_bytes: usize,
            _accept: &'a str,
            _stop_after_head: bool,
        ) -> Pin<Box<dyn Future<Output = FetchOutcome> + Send + 'a>> {
            self.fetched.lock().unwrap().push(url.to_string());
            let out = self
                .pages
                .get(url)
                .cloned()
                .unwrap_or(FetchOutcome::HttpError);
            Box::pin(async move { out })
        }
    }

    #[test]
    fn parses_bimi_txt_records_strictly() {
        assert_eq!(
            parse_bimi_logo_url(&[
                "v=BIMI1; l=https://brand.example.com/logo.svg; a=https://brand.example.com/cert.pem"
                    .into()
            ]),
            Some("https://brand.example.com/logo.svg".into())
        );
        // Rejects insecure HTTP and non-BIMI TXT records.
        assert_eq!(
            parse_bimi_logo_url(&["v=BIMI1; l=http://brand.example.com/logo.svg".into()]),
            None
        );
        assert_eq!(
            parse_bimi_logo_url(&["v=spf1 include:_spf.google.com ~all".into()]),
            None
        );
    }

    #[test]
    fn extracts_and_ranks_html_icons_and_manifest() {
        let html = r##"<!doctype html><html><head>
            <link rel="icon" sizes="16x16" href="/small.ico">
            <link rel="mask-icon" href="/safari-pin.svg" color="#000">
            <link rel="apple-touch-icon" sizes="180x180" href="/icons/apple.png">
            <link rel="icon" type="image/svg+xml" href="/brand.svg">
            <link rel="manifest" href="/site.webmanifest">
        </head><body></body></html>"##;
        let (icons, manifest) = extract_html_icons(html, "https://acme.com/welcome");
        assert_eq!(manifest.as_deref(), Some("https://acme.com/site.webmanifest"));
        assert_eq!(icons.len(), 3, "mask-icon skipped");
        assert_eq!(icons[0].url, "https://acme.com/icons/apple.png");
        assert_eq!(icons[1].url, "https://acme.com/brand.svg");
        assert_eq!(icons[2].url, "https://acme.com/small.ico");
    }

    #[test]
    fn resolves_bimi_before_touching_website_or_fallbacks() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut net = FakeNet::default();
        net.txt.insert(
            "default._bimi.acme.com".into(),
            vec!["v=BIMI1; l=https://cdn.acme.com/bimi.png".into()],
        );
        net.pages.insert(
            "https://cdn.acme.com/bimi.png".into(),
            FetchOutcome::Ok {
                final_url: "https://cdn.acme.com/bimi.png".into(),
                content_type: "image/png".into(),
                bytes: sample_png(64, [20, 80, 200, 255]),
            },
        );
        let target = SenderTarget {
            domain: "acme.com".into(),
        };
        let res = rt.block_on(resolve_logo(&net, &Arc::new(Semaphore::new(2)), &target));
        assert!(matches!(res, ResolveResult::Found(png) if png.starts_with(b"\x89PNG")));
        assert_eq!(
            *net.fetched.lock().unwrap(),
            vec!["https://cdn.acme.com/bimi.png"]
        );
    }

    #[test]
    fn waf_blocked_public_domain_uses_fallback_while_an_absent_domain_never_does() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // Public WAF-blocked domain reaches DuckDuckGo fallback.
        let mut public_net = FakeNet::default();
        public_net.dns.insert("blocked.com".into(), DnsStatus::Public);
        public_net
            .pages
            .insert("https://blocked.com/".into(), FetchOutcome::HttpError);
        public_net.pages.insert(
            "https://icons.duckduckgo.com/ip3/blocked.com.ico".into(),
            FetchOutcome::Ok {
                final_url: "https://icons.duckduckgo.com/ip3/blocked.com.ico".into(),
                content_type: "image/png".into(),
                bytes: sample_png(64, [220, 40, 40, 255]),
            },
        );
        let res = rt.block_on(resolve_logo(
            &public_net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "blocked.com".into(),
            },
        ));
        assert!(matches!(res, ResolveResult::Found(_)));

        // A domain that does not exist NEVER queries DuckDuckGo or Google.
        let mut private_net = FakeNet::default();
        private_net
            .dns
            .insert("internal-corp.com".into(), DnsStatus::Absent);
        private_net.pages.insert(
            "https://internal-corp.com/".into(),
            FetchOutcome::TransportError,
        );
        private_net.pages.insert(
            "https://www.internal-corp.com/".into(),
            FetchOutcome::TransportError,
        );
        let res = rt.block_on(resolve_logo(
            &private_net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "internal-corp.com".into(),
            },
        ));
        assert!(matches!(res, ResolveResult::Missing));
        let urls = private_net.fetched.lock().unwrap();
        assert!(
            urls.iter()
                .all(|u| !u.contains("duckduckgo.com") && !u.contains("gstatic.com")),
            "third-party fallback queried for a domain that does not exist: {urls:?}"
        );
    }

    /// A public domain the local DNS blocks (an AdGuard block answers with
    /// a LAN address) still takes its icon from the public services, and
    /// the blocked domain itself is never fetched.
    #[test]
    fn a_domain_the_local_dns_blocks_takes_the_public_icon_services() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut net = FakeNet::default();
        net.dns.insert("discord.com".into(), DnsStatus::Private);
        for page in ["https://discord.com/", "https://www.discord.com/"] {
            net.pages.insert(page.into(), FetchOutcome::TransportError);
        }
        net.pages.insert(
            "https://icons.duckduckgo.com/ip3/discord.com.ico".into(),
            FetchOutcome::Ok {
                final_url: "https://icons.duckduckgo.com/ip3/discord.com.ico".into(),
                content_type: "image/png".into(),
                bytes: sample_png(64, [88, 101, 242, 255]),
            },
        );
        let res = rt.block_on(resolve_logo(
            &net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "discord.com".into(),
            },
        ));
        assert!(matches!(res, ResolveResult::Found(_)));
        let urls = net.fetched.lock().unwrap();
        assert!(
            urls.iter().any(|u| u.contains("duckduckgo.com")),
            "{urls:?}"
        );
        assert!(
            urls.iter()
                .filter(|u| u.starts_with("https://discord.com") || u.starts_with("https://www.discord.com"))
                .all(|u| u == "https://discord.com/" || u == "https://www.discord.com/"),
            "nothing past the homepages is asked of the blocked domain: {urls:?}"
        );
    }

    #[test]
    fn transient_dns_outage_does_not_poison_negative_cache() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut net = FakeNet::default();
        net.dns
            .insert("offline.com".into(), DnsStatus::TransientError);
        net.pages
            .insert("https://offline.com/".into(), FetchOutcome::TransportError);
        net.pages.insert(
            "https://www.offline.com/".into(),
            FetchOutcome::TransportError,
        );
        let res = rt.block_on(resolve_logo(
            &net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "offline.com".into(),
            },
        ));
        assert!(matches!(res, ResolveResult::TransientError));
    }

    #[test]
    fn extracts_manifest_icons_skipping_monochrome_and_http() {
        let json = br#"{
            "icons": [
                {"src": "/mono.png", "sizes": "192x192", "purpose": "monochrome"},
                {"src": "http://insecure.example/icon.png", "sizes": "192x192"},
                {"src": "/icons/192.png", "sizes": "192x192", "type": "image/png", "purpose": "any maskable"},
                {"src": "/icons/48.png", "sizes": "48x48", "type": "image/png"}
            ]
        }"#;
        let icons = extract_manifest_icons(json, "https://acme.com/site.webmanifest");
        assert_eq!(icons.len(), 2);
        assert_eq!(icons[0].url, "https://acme.com/icons/192.png");
        assert_eq!(icons[1].url, "https://acme.com/icons/48.png");
    }

    #[test]
    fn decodes_base64_and_percent_encoded_data_uris() {
        let png = sample_png(32, [10, 140, 60, 255]);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png);
        let uri = format!("data:image/png;base64,{b64}");
        let (mime, decoded) = decode_data_uri(&uri).expect("png data uri");
        assert_eq!(mime, "image/png");
        assert_eq!(decoded, png);

        let svg_uri = "data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%3E%3C%2Fsvg%3E";
        let (mime, decoded) = decode_data_uri(svg_uri).expect("svg data uri");
        assert_eq!(mime, "image/svg+xml");
        assert!(decoded.starts_with(b"<svg"));

        assert!(decode_data_uri("data:text/html,<h1>nope</h1>").is_none());
    }

    #[test]
    fn resolves_direct_website_apple_touch_icon_without_querying_fallbacks() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut net = FakeNet::default();
        net.pages.insert(
            "https://widget.com/".into(),
            FetchOutcome::Ok {
                final_url: "https://www.widget.com/".into(),
                content_type: "text/html; charset=utf-8".into(),
                bytes: b"<html><head><link rel='apple-touch-icon' sizes='180x180' href='/touch.png'></head><body></body></html>".to_vec(),
            },
        );
        net.pages.insert(
            "https://www.widget.com/touch.png".into(),
            FetchOutcome::Ok {
                final_url: "https://www.widget.com/touch.png".into(),
                content_type: "image/png".into(),
                bytes: sample_png(128, [230, 100, 20, 255]),
            },
        );
        let res = rt.block_on(resolve_logo(
            &net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "widget.com".into(),
            },
        ));
        assert!(matches!(res, ResolveResult::Found(_)));
        let urls = net.fetched.lock().unwrap();
        assert!(
            urls.iter()
                .all(|u| !u.contains("duckduckgo.com") && !u.contains("gstatic.com")),
            "direct hit should not touch fallbacks: {urls:?}"
        );
    }

    struct TarpitDirectNet {
        ddg_png: Vec<u8>,
    }

    impl LogoNet for TarpitDirectNet {
        fn txt<'a>(
            &'a self,
            _name: &'a str,
        ) -> Pin<Box<dyn Future<Output = Vec<String>> + Send + 'a>> {
            Box::pin(async { Vec::new() })
        }

        fn dns_status<'a>(
            &'a self,
            _domain: &'a str,
        ) -> Pin<Box<dyn Future<Output = DnsStatus> + Send + 'a>> {
            Box::pin(async { DnsStatus::Public })
        }

        fn fetch<'a>(
            &'a self,
            url: &'a str,
            _max_bytes: usize,
            _accept: &'a str,
            _stop_after_head: bool,
        ) -> Pin<Box<dyn Future<Output = FetchOutcome> + Send + 'a>> {
            let png = self.ddg_png.clone();
            Box::pin(async move {
                if url.contains("icons.duckduckgo.com") {
                    return FetchOutcome::Ok {
                        final_url: url.to_string(),
                        content_type: "image/png".into(),
                        bytes: png,
                    };
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
                FetchOutcome::TransportError
            })
        }
    }

    #[test]
    fn tarpitted_direct_homepage_yields_to_tier_three_fallback() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let net = TarpitDirectNet {
            ddg_png: sample_png(64, [77, 20, 140, 255]),
        };
        let res = rt.block_on(resolve_logo_with_direct_budget(
            &net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "fedex.com".into(),
            },
            Duration::from_millis(40),
        ));
        assert!(matches!(res, ResolveResult::Found(_)));
    }

    #[test]
    fn http_403_plus_fallback_transport_error_is_transient_not_negative_cached() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut net = FakeNet::default();
        net.dns.insert("waf.com".into(), DnsStatus::Public);
        net.pages
            .insert("https://waf.com/".into(), FetchOutcome::HttpError);
        net.pages.insert(
            "https://icons.duckduckgo.com/ip3/waf.com.ico".into(),
            FetchOutcome::TransportError,
        );
        net.pages.insert(
            "https://t2.gstatic.com/faviconV2?client=SOCIAL&type=FAVICON&fallback_opts=TYPE,SIZE,URL&url=https://waf.com&size=128".into(),
            FetchOutcome::TransportError,
        );
        let res = rt.block_on(resolve_logo(
            &net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "waf.com".into(),
            },
        ));
        assert!(matches!(res, ResolveResult::TransientError));
    }

    #[test]
    fn delegated_subdomain_bimi_is_ignored_for_canonical_domain_cache() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut net = FakeNet::default();
        net.txt.insert(
            "default._bimi.delegated.acme.com".into(),
            vec!["v=BIMI1; l=https://evil.example/spoof.png".into()],
        );
        net.pages.insert(
            "https://evil.example/spoof.png".into(),
            FetchOutcome::Ok {
                final_url: "https://evil.example/spoof.png".into(),
                content_type: "image/png".into(),
                bytes: sample_png(64, [255, 0, 0, 255]),
            },
        );
        let res = rt.block_on(resolve_logo(
            &net,
            &Arc::new(Semaphore::new(2)),
            &SenderTarget {
                domain: "acme.com".into(),
            },
        ));
        assert!(matches!(res, ResolveResult::Missing));
        let urls = net.fetched.lock().unwrap();
        assert!(urls.iter().all(|u| !u.contains("evil.example")));
    }
}
