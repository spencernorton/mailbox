//! Automatic company logo lookup and caching for sender pictures.
//!
//! Visible message-list rows, open conversation headers, and contact cards ask
//! [`SenderLogos`] for a sender's company picture when no saved contact photo
//! exists. Bundled marks answer synchronously; other company domains load from
//! `~/.cache/penguin-mail/sender-logos/` or resolve off the GTK thread via
//! BIMI DNS, direct HTTPS site icons, and a privacy-gated fallback, notifying
//! listeners when new logos arrive so visible rows redraw in place.

mod cache;
mod discover;
pub(crate) mod domain;
mod net;
mod render;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use gtk::{gdk, glib};
use tokio::sync::{Mutex, Notify, Semaphore};

use mailrs_client::core::Core;
use crate::recent::Recent;
use crate::ui::{sender_logo, texture};

use cache::{DiskCache, Lookup, now_secs};
use discover::{LogoNet, ResolveResult, resolve_logo};
use domain::SenderTarget;
use net::RealLogoNet;

/// Bytes of decoded company logo textures held in memory (~128 logos at 128 px).
const TEXTURE_BYTES: usize = 8 * 1024 * 1024;

/// Bytes of `data:image/png;base64,...` URIs held for open conversation headers.
const URI_BYTES: usize = 4 * 1024 * 1024;

/// Concurrent outbound company logo lookups so opening a large inbox never
/// spawns hundreds of simultaneous DNS/HTTPS requests.
const MAX_CONCURRENT_LOOKUPS: usize = 6;

/// Concurrent off-thread image decodes held for the full lifetime of each
/// blocking decode closure.
const MAX_CONCURRENT_DECODES: usize = 2;

/// Cap for in-memory domain metadata maps (`paths`, `missing`, `failed`) and for
/// lookups waiting their turn. A list draws about 200 rows at once and asks for
/// each row's logo that one time, so a lower cap would leave logos out.
const MAX_SESSION_ENTRIES: usize = 500;

/// In-memory negative cache expiry (matches disk negative cache TTL).
const MISSING_TTL: Duration = Duration::from_secs(14 * 24 * 60 * 60);

/// Overall wall-clock cap for resolving one domain across all tiers.
const PER_DOMAIN_BUDGET: Duration = Duration::from_secs(12);

/// Backoff after a transient network error before retrying the same domain.
const RETRY_BASE: Duration = Duration::from_secs(30);
const RETRY_MAX: Duration = Duration::from_secs(10 * 60);

type DomainListener = Box<dyn Fn(&[String]) -> bool>;

struct Resolver {
    cache: Mutex<DiskCache>,
    net: OnceLock<Option<RealLogoNet>>,
    semaphore: Semaphore,
    decode_sem: Arc<Semaphore>,
    generation: AtomicU64,
    cancel: Notify,
}

enum WorkerOutcome {
    Png { path: Option<PathBuf>, bytes: Vec<u8> },
    Missing,
    Failed,
    Cancelled,
}

struct State {
    textures: Recent<String, gdk::Texture>,
    uris: Recent<String, Rc<str>>,
    paths: HashMap<String, PathBuf>,
    missing: HashMap<String, Instant>,
    failed: HashMap<String, (Instant, u32)>,
    in_flight: HashSet<String>,
    queued: Vec<SenderTarget>,
    generation: u64,
    texture_listeners: Vec<DomainListener>,
    uri_listeners: Vec<DomainListener>,
}

/// App-wide automatic company logo cache and background resolver.
pub(crate) struct SenderLogos {
    core: Rc<Core>,
    resolver: Arc<Resolver>,
    enabled: Cell<bool>,
    online: Cell<bool>,
    state: Rc<RefCell<State>>,
}

impl SenderLogos {
    /// Creates a company logo resolver backed by `cache_dir`.
    /// When `enabled` is `false` (for example in `--demo` or when turned off in
    /// Preferences), only bundled offline marks are served and zero disk or
    /// network work is performed.
    pub(crate) fn new(cache_dir: PathBuf, core: Rc<Core>, enabled: bool) -> Rc<Self> {
        let online = true;
        Rc::new(SenderLogos {
            core,
            resolver: Arc::new(Resolver {
                cache: Mutex::new(DiskCache::new(cache_dir)),
                net: OnceLock::new(),
                semaphore: Semaphore::new(MAX_CONCURRENT_LOOKUPS),
                decode_sem: Arc::new(Semaphore::new(MAX_CONCURRENT_DECODES)),
                generation: AtomicU64::new(0),
                cancel: Notify::new(),
            }),
            enabled: Cell::new(enabled),
            online: Cell::new(online),
            state: Rc::new(RefCell::new(State {
                textures: Recent::new(TEXTURE_BYTES),
                uris: Recent::new(URI_BYTES),
                paths: HashMap::new(),
                missing: HashMap::new(),
                failed: HashMap::new(),
                in_flight: HashSet::new(),
                queued: Vec::new(),
                generation: 0,
                texture_listeners: Vec::new(),
                uri_listeners: Vec::new(),
            })),
        })
    }

    /// Updates whether automatic company logo lookup is enabled.
    /// Turning the preference off immediately cancels queued semaphore waiters
    /// and in-flight worker tasks and skips new disk writes once observed.
    pub(crate) fn set_enabled(&self, enabled: bool) {
        if self.enabled.replace(enabled) == enabled {
            return;
        }
        let next_gen = self.resolver.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.resolver.cancel.notify_waiters();
        let mut state = self.state.borrow_mut();
        state.generation = next_gen;
        state.queued.clear();
        state.in_flight.clear();
        state.failed.clear();
        if !enabled {
            state.textures.clear();
            state.uris.clear();
            state.paths.clear();
            state.missing.clear();
        }
    }

    /// Tracks network availability so offline sessions still serve cached disk
    /// logos while skipping outbound fetches until connectivity returns.
    pub(crate) fn set_online(&self, online: bool) {
        let was_online = self.online.replace(online);
        if online && !was_online {
            self.state.borrow_mut().failed.clear();
        }
    }

    /// Company logo texture for `address`, if ready in memory or bundled.
    /// Otherwise schedules a deduplicated background load/lookup and notifies
    /// [`Self::on_texture`] when it arrives.
    pub(crate) fn texture(self: &Rc<Self>, address: &str) -> Option<gdk::Texture> {
        if let Some(bundled) = sender_logo::texture(address) {
            return Some(bundled);
        }
        if !self.enabled.get() {
            return None;
        }
        let target = domain::target(address)?;
        {
            let mut state = self.state.borrow_mut();
            if let Some(tex) = state.textures.get(&target.domain) {
                return Some(tex);
            }
        }
        self.enqueue(target);
        None
    }

    /// The logo of the company at `domain`, for a place that knows the company
    /// and no address of it. One that is not ready arrives as
    /// [`Self::texture`]'s does.
    pub(crate) fn of_company(self: &Rc<Self>, domain: &str) -> Option<gdk::Texture> {
        self.texture(&format!("mail@{domain}"))
    }

    /// Company logo `data:image/png;base64,...` URI for conversation headers.
    pub(crate) fn uri(self: &Rc<Self>, address: &str) -> Option<Rc<str>> {
        if let Some(bundled) = sender_logo::uri(address) {
            return Some(bundled);
        }
        if !self.enabled.get() {
            return None;
        }
        let target = domain::target(address)?;
        {
            let mut state = self.state.borrow_mut();
            if let Some(uri) = state.uris.get(&target.domain) {
                return Some(uri);
            }
        }
        self.enqueue(target);
        None
    }

    /// Cached on-disk PNG path for `address` (for the contact card dialog).
    pub(crate) fn path(&self, address: &str) -> Option<PathBuf> {
        if !self.enabled.get() {
            return None;
        }
        let target = domain::target(address)?;
        self.state.borrow().paths.get(&target.domain).cloned()
    }

    /// Subscribes to canonical domains whose textures just arrived.
    pub(crate) fn on_texture(&self, listener: impl Fn(&[String]) -> bool + 'static) {
        self.state
            .borrow_mut()
            .texture_listeners
            .push(Box::new(listener));
    }

    /// Subscribes to canonical domains whose conversation-header URIs arrived.
    pub(crate) fn on_uri(&self, listener: impl Fn(&[String]) -> bool + 'static) {
        self.state
            .borrow_mut()
            .uri_listeners
            .push(Box::new(listener));
    }

    /// Whether `address` belongs to any canonical domain in `domains`.
    pub(crate) fn matches_domains(address: &str, domains: &[String]) -> bool {
        let Some(target) = domain::target(address) else {
            return false;
        };
        domains.iter().any(|d| d == &target.domain)
    }

    /// As if the logo of the company at `domain` had just been found.
    #[cfg(test)]
    pub(crate) fn arrive(&self, domain: &str, png: Vec<u8>) {
        let generation = self.state.borrow().generation;
        let found = WorkerOutcome::Png { path: None, bytes: png };
        finish_one(self, generation, domain.to_string(), found);
    }

    fn enqueue(self: &Rc<Self>, target: SenderTarget) {
        let mut state = self.state.borrow_mut();
        let now = Instant::now();
        if let Some(until) = state.missing.get(&target.domain).copied() {
            if now < until {
                return;
            }
            state.missing.remove(&target.domain);
        }
        if state.in_flight.contains(&target.domain) || state.in_flight.len() >= MAX_SESSION_ENTRIES
        {
            return;
        }
        if state
            .failed
            .get(&target.domain)
            .is_some_and(|(until, _)| now < *until)
        {
            return;
        }
        state.in_flight.insert(target.domain.clone());
        state.queued.push(target);
        if state.queued.len() == 1 {
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(drain_queued(weak));
        }
    }
}

async fn wait_cancelled(resolver: &Resolver, expected_gen: u64) {
    loop {
        let notified = resolver.cancel.notified();
        if resolver.generation.load(Ordering::Acquire) != expected_gen {
            return;
        }
        notified.await;
    }
}

async fn drain_queued(logos: Weak<SenderLogos>) {
    let Some(logos) = logos.upgrade() else {
        return;
    };
    let (batch, generation, online) = {
        let mut state = logos.state.borrow_mut();
        (
            std::mem::take(&mut state.queued),
            state.generation,
            logos.online.get(),
        )
    };
    for target in batch {
        let weak = Rc::downgrade(&logos);
        let core = Rc::clone(&logos.core);
        let resolver = Arc::clone(&logos.resolver);
        glib::spawn_future_local(async move {
            let domain = target.domain.clone();
            let outcome = core
                .call(async move {
                    Ok::<_, anyhow::Error>(
                        resolve_on_worker(&resolver, generation, target, online).await,
                    )
                })
                .await
                .unwrap_or(WorkerOutcome::Failed);
            let Some(logos) = weak.upgrade() else {
                return;
            };
            finish_one(&logos, generation, domain, outcome);
        });
    }
}

async fn resolve_on_worker(
    resolver: &Resolver,
    generation: u64,
    target: SenderTarget,
    online: bool,
) -> WorkerOutcome {
    if resolver.generation.load(Ordering::Acquire) != generation {
        return WorkerOutcome::Cancelled;
    }

    let now = now_secs();
    // Fast path: serve fresh cached PNG or negative cache from disk without
    // consuming a network semaphore permit.
    {
        let mut cache = resolver.cache.lock().await;
        if resolver.generation.load(Ordering::Acquire) != generation {
            return WorkerOutcome::Cancelled;
        }
        match cache.get(&target.domain, now) {
            Lookup::Hit { path, bytes } => return WorkerOutcome::Png { path: Some(path), bytes },
            Lookup::Missing => return WorkerOutcome::Missing,
            Lookup::StaleOrAbsent => {}
        }
    }

    if !online {
        return WorkerOutcome::Failed;
    }
    let net = resolver.net.get_or_init(|| match RealLogoNet::new() {
        Ok(net) => Some(net),
        Err(err) => {
            tracing::warn!(error = %err, "company logo network resolver unavailable");
            None
        }
    });
    let Some(ref net) = *net else {
        return WorkerOutcome::Failed;
    };

    let _permit = tokio::select! {
        biased;
        () = wait_cancelled(resolver, generation) => return WorkerOutcome::Cancelled,
        res = resolver.semaphore.acquire() => match res {
            Ok(permit) => permit,
            Err(_) => return WorkerOutcome::Failed,
        },
    };

    // Re-check disk cache in case another task populated the same domain.
    {
        let mut cache = resolver.cache.lock().await;
        if resolver.generation.load(Ordering::Acquire) != generation {
            return WorkerOutcome::Cancelled;
        }
        match cache.get(&target.domain, now_secs()) {
            Lookup::Hit { path, bytes } => return WorkerOutcome::Png { path: Some(path), bytes },
            Lookup::Missing => return WorkerOutcome::Missing,
            Lookup::StaleOrAbsent => {}
        }
    }

    let result = tokio::select! {
        biased;
        () = wait_cancelled(resolver, generation) => return WorkerOutcome::Cancelled,
        res = tokio::time::timeout(
            PER_DOMAIN_BUDGET,
            resolve_logo(net as &dyn LogoNet, &resolver.decode_sem, &target),
        ) => res.unwrap_or(ResolveResult::TransientError),
    };

    if resolver.generation.load(Ordering::Acquire) != generation {
        return WorkerOutcome::Cancelled;
    }

    let now = now_secs();
    let mut cache = resolver.cache.lock().await;
    if resolver.generation.load(Ordering::Acquire) != generation {
        return WorkerOutcome::Cancelled;
    }
    match result {
        ResolveResult::Found(png) => WorkerOutcome::Png {
            path: cache.store_found(&target.domain, &png, now),
            bytes: png,
        },
        ResolveResult::Missing => {
            cache.store_missing(&target.domain, now);
            WorkerOutcome::Missing
        }
        ResolveResult::TransientError => WorkerOutcome::Failed,
    }
}

fn trim_map_len<V>(map: &mut HashMap<String, V>, limit: usize) {
    if map.len() > limit {
        map.clear();
    }
}

fn finish_one(logos: &SenderLogos, generation: u64, domain: String, outcome: WorkerOutcome) {
    let notify = {
        let mut state = logos.state.borrow_mut();
        if state.generation != generation {
            return;
        }
        state.in_flight.remove(&domain);
        match outcome {
            WorkerOutcome::Cancelled => None,
            WorkerOutcome::Png { path, bytes } => {
                // `bytes` is a normalized 128 x 128 PNG, so `texture::here`
                // decodes it in-process in microseconds without touching glycin.
                let uri: Rc<str> = Rc::from(format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(&bytes)
                ));
                let tex = texture::here(&glib::Bytes::from_owned(bytes));
                match tex {
                    Some(tex) => {
                        state.failed.remove(&domain);
                        state.textures.put(domain.clone(), tex);
                        state.uris.put(domain.clone(), uri);
                        if let Some(path) = path {
                            trim_map_len(&mut state.paths, MAX_SESSION_ENTRIES);
                            state.paths.insert(domain.clone(), path);
                        }
                        let tex_listeners = std::mem::take(&mut state.texture_listeners);
                        let uri_listeners = std::mem::take(&mut state.uri_listeners);
                        Some((tex_listeners, uri_listeners))
                    }
                    None => {
                        state.failed.remove(&domain);
                        let now = Instant::now();
                        state.missing.retain(|_, until| now < *until);
                        trim_map_len(&mut state.missing, MAX_SESSION_ENTRIES);
                        state.missing.insert(domain.clone(), now + MISSING_TTL);
                        None
                    }
                }
            }
            WorkerOutcome::Missing => {
                state.failed.remove(&domain);
                let now = Instant::now();
                state.missing.retain(|_, until| now < *until);
                trim_map_len(&mut state.missing, MAX_SESSION_ENTRIES);
                state.missing.insert(domain.clone(), now + MISSING_TTL);
                None
            }
            WorkerOutcome::Failed => {
                let now = Instant::now();
                let count = state.failed.get(&domain).map_or(0, |(_, n)| *n) + 1;
                if state.failed.len() >= MAX_SESSION_ENTRIES {
                    state.failed.retain(|k, (until, _)| k == &domain || now < *until);
                    trim_map_len(&mut state.failed, MAX_SESSION_ENTRIES);
                }
                let wait = RETRY_BASE
                    .saturating_mul(1 << (count - 1).min(8))
                    .min(RETRY_MAX);
                state.failed.insert(domain.clone(), (now + wait, count));
                None
            }
        }
    };

    if let Some((tex_listeners, uri_listeners)) = notify {
        let arrived = [domain];
        let kept_tex: Vec<DomainListener> = tex_listeners
            .into_iter()
            .filter(|f| f(&arrived))
            .collect();
        let kept_uri: Vec<DomainListener> = uri_listeners
            .into_iter()
            .filter(|f| f(&arrived))
            .collect();
        let mut state = logos.state.borrow_mut();
        let added_tex = std::mem::replace(&mut state.texture_listeners, kept_tex);
        state.texture_listeners.extend(added_tex);
        let added_uri = std::mem::replace(&mut state.uri_listeners, kept_uri);
        state.uri_listeners.extend(added_uri);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_domains_handles_subdomains_and_aliases() {
        let arrived = vec!["delta.com".to_string(), "facebook.com".to_string()];
        assert!(SenderLogos::matches_domains("orders@e.delta.com", &arrived));
        assert!(SenderLogos::matches_domains("notify@facebookmail.com", &arrived));
        assert!(!SenderLogos::matches_domains("friend@gmail.com", &arrived));
        assert!(!SenderLogos::matches_domains("billing@stripe.com", &arrived));
    }

    #[test]
    fn bundled_sender_logo_supplies_conversation_data_uri() {
        let uri = sender_logo::uri("notifications@mail.github.com").expect("github uri");
        assert!(uri.starts_with("data:image/png;base64,"));
        assert!(sender_logo::uri("me@gmail.com").is_none());
        assert!(sender_logo::uri("me@github.io").is_none());
    }

    #[test]
    fn disabling_cancels_semaphore_waiters_immediately() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let resolver = Arc::new(Resolver {
            cache: Mutex::new(DiskCache::new(dir.path().join("sender-logos"))),
            net: OnceLock::new(),
            semaphore: Semaphore::new(0), // zero permits forces waiter to block
            decode_sem: Arc::new(Semaphore::new(2)),
            generation: AtomicU64::new(1),
            cancel: Notify::new(),
        });
        let r2 = Arc::clone(&resolver);
        let outcome = rt.block_on(async move {
            let task = tokio::spawn(async move {
                resolve_on_worker(
                    &r2,
                    1,
                    SenderTarget {
                        domain: "acme.com".into(),
                    },
                    true,
                )
                .await
            });
            tokio::task::yield_now().await;
            resolver.generation.fetch_add(1, Ordering::AcqRel);
            resolver.cancel.notify_waiters();
            tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .expect("waiter should cancel promptly")
                .unwrap()
        });
        assert!(matches!(outcome, WorkerOutcome::Cancelled));
    }
}
