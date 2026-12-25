//! Bounded, private on-disk cache for normalized company logos and negative
//! lookup entries (`~/.cache/penguin-mail/sender-logos/`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::domain::cache_stem;

/// Cached logos stay valid for 30 days before rechecking.
const FOUND_TTL_SECS: i64 = 30 * 24 * 60 * 60;

/// Domains with no usable logo are negatively cached for 14 days so scrolling
/// or restarting never re-queries them.
const MISSING_TTL_SECS: i64 = 14 * 24 * 60 * 60;

/// The lookup rules a negative entry was decided under. A "missing" entry
/// from older rules is looked up again once: rules 1 let a public domain the
/// local DNS blocks take the public icon services, which rules 0 skipped.
const LOOKUP_RULES: u32 = 1;

/// The rules a stored logo was fitted to its circle under. One fitted under
/// older rules is fitted again when it is read: rules 1 let an app icon with
/// rounded corners fill the circle.
const FRAMING_RULES: u32 = 1;

/// Maximum domains kept in the on-disk cache (~3 MB at ~6 KB per 128 px PNG).
const MAX_ENTRIES: usize = 500;

const INDEX_FILE: &str = "index.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum EntryKind {
    Found,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CacheEntry {
    pub kind: EntryKind,
    pub checked_at: i64,
    /// [`FRAMING_RULES`] when the logo was fitted; 0 for entries written
    /// before the field existed.
    #[serde(default)]
    framing: u32,
    /// [`LOOKUP_RULES`] when the entry was decided; 0 for entries written
    /// before the field existed.
    #[serde(default)]
    rules: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct DiskIndex {
    #[serde(default)]
    entries: HashMap<String, CacheEntry>,
}

/// What the on-disk cache already knows for a domain.
pub(crate) enum Lookup {
    /// Fresh PNG bytes on disk, ready to decode in-process.
    Hit { path: PathBuf, bytes: Vec<u8> },
    /// Fresh negative-cache entry (no network lookup needed).
    Missing,
    /// Needs a background lookup.
    StaleOrAbsent,
}

/// Manages `<cache_dir>/index.json` and atomic `<sha256>.png` files.
pub(crate) struct DiskCache {
    dir: PathBuf,
    loaded: bool,
    index: DiskIndex,
}

impl DiskCache {
    pub(crate) fn new(dir: PathBuf) -> Self {
        DiskCache {
            dir,
            loaded: false,
            index: DiskIndex::default(),
        }
    }

    pub(crate) fn path_for(&self, domain: &str) -> PathBuf {
        self.dir.join(format!("{}.png", cache_stem(domain)))
    }

    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let path = self.dir.join(INDEX_FILE);
        if let Ok(bytes) = std::fs::read(&path)
            && let Ok(parsed) = serde_json::from_slice::<DiskIndex>(&bytes)
        {
            self.index = parsed;
        }
    }

    pub(crate) fn get(&mut self, domain: &str, now_secs: i64) -> Lookup {
        self.ensure_loaded();
        let Some(entry) = self.index.entries.get(domain).cloned() else {
            return Lookup::StaleOrAbsent;
        };
        let age = now_secs.saturating_sub(entry.checked_at);
        match entry.kind {
            EntryKind::Found if age < FOUND_TTL_SECS => {
                let path = self.path_for(domain);
                match std::fs::read(&path) {
                    Ok(mut bytes) if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {
                        if entry.framing < FRAMING_RULES {
                            if let Some(updated) = super::render::reframe_cached_png(&bytes) {
                                if write_atomic(&path, &updated).is_err() {
                                    return Lookup::Hit { path, bytes };
                                }
                                bytes = updated;
                            }
                            self.index.entries.insert(
                                domain.to_owned(),
                                CacheEntry {
                                    framing: FRAMING_RULES,
                                    ..entry
                                },
                            );
                            self.save_index();
                        }
                        Lookup::Hit { path, bytes }
                    }
                    _ => Lookup::StaleOrAbsent,
                }
            }
            EntryKind::Missing if age < MISSING_TTL_SECS && entry.rules >= LOOKUP_RULES => {
                Lookup::Missing
            }
            _ => Lookup::StaleOrAbsent,
        }
    }

    pub(crate) fn store_found(
        &mut self,
        domain: &str,
        png: &[u8],
        now_secs: i64,
    ) -> Option<PathBuf> {
        self.ensure_loaded();
        if mailrs_sync::config::private_dir(&self.dir).is_err() {
            return None;
        }
        let path = self.path_for(domain);
        if write_atomic(&path, png).is_err() {
            return None;
        }
        self.index.entries.insert(
            domain.to_string(),
            CacheEntry {
                kind: EntryKind::Found,
                framing: FRAMING_RULES,
                checked_at: now_secs,
                rules: LOOKUP_RULES,
            },
        );
        self.prune_if_needed();
        self.save_index();
        Some(path)
    }

    pub(crate) fn store_missing(&mut self, domain: &str, now_secs: i64) {
        self.ensure_loaded();
        if mailrs_sync::config::private_dir(&self.dir).is_err() {
            return;
        }
        let _ = std::fs::remove_file(self.path_for(domain));
        self.index.entries.insert(
            domain.to_string(),
            CacheEntry {
                kind: EntryKind::Missing,
                framing: FRAMING_RULES,
                checked_at: now_secs,
                rules: LOOKUP_RULES,
            },
        );
        self.prune_if_needed();
        self.save_index();
    }

    fn prune_if_needed(&mut self) {
        if self.index.entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut by_age: Vec<(String, i64)> = self
            .index
            .entries
            .iter()
            .map(|(dom, e)| (dom.clone(), e.checked_at))
            .collect();
        by_age.sort_by_key(|(_, checked_at)| *checked_at);
        let remove = self.index.entries.len().saturating_sub(MAX_ENTRIES);
        for (dom, _) in by_age.into_iter().take(remove) {
            self.index.entries.remove(&dom);
            let _ = std::fs::remove_file(self.path_for(&dom));
        }
    }

    fn save_index(&self) {
        if let Ok(json) = serde_json::to_vec(&self.index) {
            let _ = write_atomic(&self.dir.join(INDEX_FILE), &json);
        }
    }
}

pub(crate) fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_legacy_pngs_on_read_without_extending_freshness() {
        use crate::sender_logos::render::{LOGO_EDGE, normalize_to_png};
        use gtk::prelude::*;
        use gtk::{gdk, glib};

        let dir = tempfile::tempdir().unwrap();
        let mut cache = DiskCache::new(dir.path().to_owned());
        let domain = "example.org";
        let path = cache.path_for(domain);
        let rgba: Vec<u8> = (0..LOGO_EDGE * LOGO_EDGE)
            .flat_map(|i| {
                let (x, y) = (i % LOGO_EDGE, i / LOGO_EDGE);
                if (19..109).contains(&x)
                    && (19..109).contains(&y)
                    && !((38..90).contains(&x) && (52..76).contains(&y))
                {
                    [25, 92, 178, 255]
                } else {
                    [255; 4]
                }
            })
            .collect();
        let legacy = gdk::MemoryTexture::new(
            LOGO_EDGE as i32,
            LOGO_EDGE as i32,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(rgba),
            LOGO_EDGE * 4,
        )
        .save_to_png_bytes();
        std::fs::write(&path, &legacy).unwrap();
        std::fs::write(
            dir.path().join(INDEX_FILE),
            br#"{"entries":{"example.org":{"kind":"found","checked_at":1000,"framed":true}}}"#,
        )
        .unwrap();
        let expected = normalize_to_png(&legacy, "image/png", None).unwrap().png;
        assert_ne!(expected, legacy.as_ref());
        let Lookup::Hit { bytes, path: hit } = cache.get(domain, 2_000) else {
            panic!("lost cached logo")
        };
        assert_eq!(hit, path);
        assert_eq!(bytes, expected);
        assert_eq!(std::fs::read(path).unwrap(), expected);
        let mut reopened = DiskCache::new(dir.path().to_owned());
        assert!(
            matches!(reopened.get(domain, 3_000), Lookup::Hit { bytes, .. } if bytes == expected)
        );
        assert_eq!(reopened.index.entries[domain].framing, FRAMING_RULES);
        assert!(matches!(
            reopened.get(domain, 1_000 + FOUND_TTL_SECS),
            Lookup::StaleOrAbsent
        ));
    }

    #[test]
    fn caches_hits_and_misses_and_expires_after_ttl() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = DiskCache::new(dir.path().join("sender-logos"));
        let png = b"\x89PNG\r\n\x1a\nfake-png-payload";

        let path = cache.store_found("acme.com", png, 1_000).unwrap();
        assert!(path.exists());
        assert!(matches!(cache.get("acme.com", 2_000), Lookup::Hit { .. }));
        assert!(matches!(
            cache.get("acme.com", 1_000 + FOUND_TTL_SECS + 1),
            Lookup::StaleOrAbsent
        ));

        cache.store_missing("nope.com", 1_000);
        assert!(matches!(cache.get("nope.com", 2_000), Lookup::Missing));
        assert!(matches!(
            cache.get("nope.com", 1_000 + MISSING_TTL_SECS + 1),
            Lookup::StaleOrAbsent
        ));

        // Fresh instance reloads persisted index cleanly.
        let mut reloaded = DiskCache::new(dir.path().join("sender-logos"));
        assert!(matches!(reloaded.get("acme.com", 2_000), Lookup::Hit { .. }));
        assert!(matches!(reloaded.get("nope.com", 2_000), Lookup::Missing));
    }

    /// A "missing" entry decided under older lookup rules is looked up
    /// again, once, while one decided under the current rules stays.
    #[test]
    fn a_miss_from_older_lookup_rules_is_looked_up_again() {
        let dir = tempfile::tempdir().unwrap();
        let logos = dir.path().join("sender-logos");
        std::fs::create_dir_all(&logos).unwrap();
        std::fs::write(
            logos.join(INDEX_FILE),
            br#"{"entries":{"discord.com":{"kind":"missing","checked_at":1000}}}"#,
        )
        .unwrap();
        let mut cache = DiskCache::new(logos);
        assert!(matches!(
            cache.get("discord.com", 2_000),
            Lookup::StaleOrAbsent
        ));
        cache.store_missing("discord.com", 2_000);
        assert!(matches!(cache.get("discord.com", 3_000), Lookup::Missing));
    }
}
