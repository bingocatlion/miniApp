use std::collections::{HashMap, VecDeque};

use super::types::{AnimationCacheStats, AnimationPixelFormat, AnimationRenderFrame};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FrameCacheKey {
    pub asset_id: String,
    pub frame_index: u32,
    pub width: u32,
    pub height: u32,
    pub pixel_format: AnimationPixelFormat,
}

#[derive(Debug, Clone)]
struct FrameCacheEntry {
    frame: AnimationRenderFrame,
    bytes: usize,
}

#[derive(Debug)]
pub struct AnimationFrameCache {
    max_bytes: usize,
    current_bytes: usize,
    entries: HashMap<FrameCacheKey, FrameCacheEntry>,
    lru: VecDeque<FrameCacheKey>,
    hits: u64,
    misses: u64,
}

impl AnimationFrameCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            current_bytes: 0,
            entries: HashMap::new(),
            lru: VecDeque::new(),
            hits: 0,
            misses: 0,
        }
    }

    pub fn get(&mut self, key: &FrameCacheKey) -> Option<AnimationRenderFrame> {
        let frame = self.entries.get(key).map(|entry| entry.frame.clone());
        if frame.is_some() {
            self.hits += 1;
            self.touch(key);
        } else {
            self.misses += 1;
        }
        frame
    }

    pub fn insert(&mut self, key: FrameCacheKey, frame: AnimationRenderFrame) {
        let bytes = frame.byte_len();
        if bytes > self.max_bytes {
            return;
        }

        if let Some(existing) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(existing.bytes);
            self.remove_from_lru(&key);
        }

        self.current_bytes += bytes;
        self.entries
            .insert(key.clone(), FrameCacheEntry { frame, bytes });
        self.lru.push_back(key);
        self.evict_until_within_limit();
    }

    pub fn clear(&mut self) {
        self.current_bytes = 0;
        self.entries.clear();
        self.lru.clear();
    }

    pub fn stats(&self) -> AnimationCacheStats {
        AnimationCacheStats {
            frame_entries: self.entries.len(),
            frame_cache_bytes: self.current_bytes,
            frame_cache_hits: self.hits,
            frame_cache_misses: self.misses,
            ..AnimationCacheStats::default()
        }
    }

    fn touch(&mut self, key: &FrameCacheKey) {
        self.remove_from_lru(key);
        self.lru.push_back(key.clone());
    }

    fn remove_from_lru(&mut self, key: &FrameCacheKey) {
        self.lru.retain(|candidate| candidate != key);
    }

    fn evict_until_within_limit(&mut self) {
        while self.current_bytes > self.max_bytes {
            let Some(key) = self.lru.pop_front() else {
                break;
            };
            if let Some(entry) = self.entries.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(entry.bytes);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(asset_id: &str, frame_index: u32, bytes: usize) -> AnimationRenderFrame {
        AnimationRenderFrame {
            asset_id: asset_id.to_string(),
            frame_index,
            width: bytes as u32 / 4,
            height: 1,
            pixel_format: AnimationPixelFormat::Rgba8,
            bytes: vec![0; bytes],
        }
    }

    fn key(asset_id: &str, frame_index: u32, bytes: usize) -> FrameCacheKey {
        FrameCacheKey {
            asset_id: asset_id.to_string(),
            frame_index,
            width: bytes as u32 / 4,
            height: 1,
            pixel_format: AnimationPixelFormat::Rgba8,
        }
    }

    #[test]
    fn evicts_lru_frames_when_over_limit() {
        let mut cache = AnimationFrameCache::new(8);
        let key_a = key("a", 0, 4);
        let key_b = key("a", 1, 4);
        let key_c = key("a", 2, 4);

        cache.insert(key_a.clone(), frame("a", 0, 4));
        cache.insert(key_b.clone(), frame("a", 1, 4));
        assert!(cache.get(&key_a).is_some());
        cache.insert(key_c.clone(), frame("a", 2, 4));

        assert!(cache.get(&key_a).is_some());
        assert!(cache.get(&key_b).is_none());
        assert!(cache.get(&key_c).is_some());
    }
}
