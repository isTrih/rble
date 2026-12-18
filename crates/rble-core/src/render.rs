//! Shared presentation policy. No timers run in this layer.
#[derive(Clone, Copy, Default, Debug)]
pub struct Rendering {
    pub hidden: bool,
    pub minimized: bool,
    pub game: bool,
    pub reduced_motion: bool,
}
impl Rendering {
    pub fn suspended(self) -> bool {
        self.hidden || self.minimized
    }
    pub fn animate(self) -> bool {
        !self.suspended() && !self.game && !self.reduced_motion
    }
    pub fn asset<'a>(self, base: &'a str, animated: Option<&'a str>) -> &'a str {
        if self.animate() {
            animated.unwrap_or(base)
        } else {
            base
        }
    }
}

use std::{hash::Hash, num::NonZeroUsize};

/// Track the actual byte size of decoded surfaces including extra planes and
/// mip levels. Dropping the cached value releases the UI backend's handle.
pub struct TexturePool<K: Eq + Hash, V> {
    items: lru::LruCache<K, (usize, V)>,
    bytes: usize,
    limit: usize,
}
impl<K: Eq + Hash, V> Default for TexturePool<K, V> {
    fn default() -> Self {
        Self::new(64 * 1024 * 1024)
    }
}
impl<K: Eq + Hash, V> TexturePool<K, V> {
    pub fn new(limit: usize) -> Self {
        Self {
            items: lru::LruCache::new(NonZeroUsize::new(4096).unwrap()),
            bytes: 0,
            limit: limit.min(128 * 1024 * 1024),
        }
    }
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.items.get(key).map(|(_, v)| v)
    }
    pub fn used(&self) -> usize {
        self.bytes
    }
    pub fn put(&mut self, key: K, size: usize, value: V) -> bool {
        if size == 0 || size > self.limit {
            return false;
        }
        self.evict(&key);
        while self.bytes > self.limit - size {
            if let Some((_, (cost, _))) = self.items.pop_lru() {
                self.bytes -= cost;
            } else {
                break;
            }
        }
        if let Some((_, (cost, _))) = self.items.push(key, (size, value)) {
            self.bytes -= cost;
        }
        self.bytes += size;
        true
    }
    pub fn evict(&mut self, key: &K) {
        if let Some((cost, _)) = self.items.pop(key) {
            self.bytes -= cost;
        }
    }
    pub fn clear(&mut self) {
        self.items.clear();
        self.bytes = 0;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn freezes_and_evicts_to_a_hard_byte_limit() {
        let mut policy = Rendering::default();
        assert_eq!(policy.asset("base", Some("motion")), "motion");
        policy.game = true;
        assert_eq!(policy.asset("base", Some("motion")), "base");
        policy.game = false;
        policy.minimized = true;
        assert!(policy.suspended() && !policy.animate());
        let mut pool = TexturePool::new(1024);
        assert!(pool.put(1, 512, 1));
        assert!(pool.put(2, 512, 2));
        assert!(!pool.put(3, usize::MAX, 3));
        assert_eq!(pool.get(&1), Some(&1));
        assert!(pool.put(3, 512, 3));
        assert!(pool.get(&2).is_none());
        assert!(pool.put(3, 300, 4));
        assert_eq!(pool.used(), 812);
        pool.clear();
        assert_eq!(pool.used(), 0);
        assert!(!TexturePool::new(usize::MAX).put(1, 128 * 1024 * 1024 + 1, 1));
    }
}
