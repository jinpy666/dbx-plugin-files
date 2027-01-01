//! Parent-directory mode cache for issue #97 permission inheritance.
//!
//! Every SFTP/FTP upload / mkdir can inherit the destination directory's
//! POSIX mode. Statting the parent per entry would double the rc round trips
//! of a batch upload, so modes are cached for a short TTL. A manual
//! `files/chmod` on a directory invalidates its own key so the next upload
//! sees the new mode immediately.
//!
//! The cached value is `Option<u32>`: FTP servers only report modes when they
//! advertise them (MLST UNIX.mode fact / ls-style LIST), and caching the
//! "unknown" outcome keeps a mode-less parent from being re-statted once per
//! uploaded file.

use std::collections::HashMap;
use std::time::{Duration, Instant};

/// TTL for a cached parent mode. Long enough to cover a folder upload,
/// short enough that out-of-band chmods are picked up soon.
pub const DEFAULT_TTL: Duration = Duration::from_secs(60);

/// Bound on retained entries; the oldest entry is evicted first.
pub const DEFAULT_MAX_ENTRIES: usize = 512;

/// Cache key: connection + gated parent remote. The unit separator cannot
/// appear in rclone remotes, so the two halves cannot collide.
pub fn mode_cache_key(connection_id: &str, parent_remote: &str) -> String {
    format!("{connection_id}\u{1f}{parent_remote}")
}

#[derive(Debug)]
pub struct ModeCache {
    entries: HashMap<String, (Option<u32>, Instant)>,
    ttl: Duration,
    max_entries: usize,
}

impl ModeCache {
    pub fn new(ttl: Duration, max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            ttl,
            max_entries: max_entries.max(1),
        }
    }

    /// Cached mode outcome for `key` (`Some(Some(mode))` = mode known,
    /// `Some(None)` = server reported none), or `None` once the TTL passed.
    pub fn get(&mut self, key: &str, now: Instant) -> Option<Option<u32>> {
        let (mode, inserted_at) = *self.entries.get(key)?;
        if now.saturating_duration_since(inserted_at) > self.ttl {
            self.entries.remove(key);
            return None;
        }
        Some(mode)
    }

    /// Store `mode` (or the lack of one), evicting the oldest entry when the
    /// map is full.
    pub fn insert(&mut self, key: String, mode: Option<u32>, now: Instant) {
        if self.entries.len() >= self.max_entries && !self.entries.contains_key(&key) {
            if let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, inserted_at))| *inserted_at)
                .map(|(key, _)| key.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        self.entries.insert(key, (mode, now));
    }

    /// Drop one key (manual chmod changed that directory's mode).
    pub fn invalidate(&mut self, key: &str) {
        self.entries.remove(key);
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

impl Default for ModeCache {
    fn default() -> Self {
        Self::new(DEFAULT_TTL, DEFAULT_MAX_ENTRIES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn returns_values_within_the_ttl_and_drops_them_after() {
        let mut cache = ModeCache::default();
        let now = Instant::now();
        cache.insert(mode_cache_key("conn-1", "dir"), Some(0o755), now);

        assert_eq!(
            cache.get(&mode_cache_key("conn-1", "dir"), now + Duration::from_secs(30)),
            Some(Some(0o755))
        );
        assert_eq!(
            cache.get(&mode_cache_key("conn-1", "dir"), now + Duration::from_secs(61)),
            None
        );
    }

    #[test]
    fn keys_separate_connections_and_parents() {
        let mut cache = ModeCache::default();
        let now = Instant::now();
        cache.insert(mode_cache_key("conn-1", "dir"), Some(0o755), now);
        assert_eq!(cache.get(&mode_cache_key("conn-2", "dir"), now), None);
        assert_eq!(cache.get(&mode_cache_key("conn-1", "other"), now), None);
    }

    #[test]
    fn invalidate_forces_a_refetch() {
        let mut cache = ModeCache::default();
        let now = Instant::now();
        let key = mode_cache_key("conn-1", "dir");
        cache.insert(key.clone(), Some(0o755), now);
        cache.invalidate(&key);
        assert_eq!(cache.get(&key, now), None);
    }

    #[test]
    fn evicts_the_oldest_entry_when_full() {
        let mut cache = ModeCache::new(Duration::from_secs(60), 2);
        let now = Instant::now();
        cache.insert("a".into(), Some(0o644), now);
        cache.insert("b".into(), Some(0o644), now + Duration::from_secs(1));
        cache.insert("c".into(), Some(0o644), now + Duration::from_secs(2));

        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get("a", now + Duration::from_secs(2)), None);
        assert!(cache.get("b", now + Duration::from_secs(2)).is_some());
        assert!(cache.get("c", now + Duration::from_secs(2)).is_some());
    }

    #[test]
    fn caches_a_reported_mode_absence_like_a_value() {
        // FTP parents on servers without mode reporting hit this path: the
        // unknown outcome is cached so a batch upload stats the parent once,
        // not once per file.
        let mut cache = ModeCache::default();
        let now = Instant::now();
        cache.insert(mode_cache_key("conn-1", "dir"), None, now);
        assert_eq!(
            cache.get(&mode_cache_key("conn-1", "dir"), now + Duration::from_secs(10)),
            Some(None)
        );
    }
}
