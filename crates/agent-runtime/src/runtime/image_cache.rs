//! 进程级出站图片水化 LRU 缓存与同轮本地工具图片内存快照池（T-134 / ADR-0030）。
//!
//! - [`OutboundImageCache`]：跨会话、跨步、跨轮共享，按 `(blob_sha256, EncodeProfileKey)` 复用确定性编码产物；
//! - [`TurnLocalImageSnapshots`]：仅驻留单轮对话内存，按 `(tool_use_id, path)` 冻结 `read` 时刻本地图原字节，
//!   防同一步后续工具改盘/删盘或步内重试导致的状态漂移与前缀缓存失配。

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex};

use agent_core::{CapturedLocalImage, ImageFormat, LocalImageSnapshotRecorder, lock_unpoisoned};
use sha2::{Digest, Sha256};

use super::image_prepare::PreparedOutboundImage;

/// 出站编码档位版本号（编码算法发生变更时递增以隔离旧缓存）。
pub(crate) const OUTBOUND_ENCODE_PROFILE_VERSION: u16 = 1;
/// 进程级出站水化缓存默认内存上限（64 MiB）。
pub(crate) const DEFAULT_OUTBOUND_IMAGE_CACHE_MAX_BYTES: usize = 64 * 1024 * 1024;
/// 同轮本地工具图片内存快照默认上限（64 MiB）。
pub(crate) const DEFAULT_TURN_LOCAL_IMAGE_SNAPSHOT_MAX_BYTES: usize = 64 * 1024 * 1024;

/// 计算任意字节切片的小写十六进制 SHA-256 摘要（与 `storage-sqlite` 完全一致）。
#[must_use]
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0F)]));
    }
    out
}

/// 离散出站图片编码档位键（与连接/档位一一对应，脱离请求内动态图数或超额字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct EncodeProfileKey {
    pub version: u16,
    pub max_edge: u32,
    pub max_base64_bytes: usize,
}

impl EncodeProfileKey {
    #[must_use]
    pub(crate) const fn new(max_edge: u32, max_base64_bytes: usize) -> Self {
        Self {
            version: OUTBOUND_ENCODE_PROFILE_VERSION,
            max_edge,
            max_base64_bytes,
        }
    }
}

/// 出站水化缓存复合主键：原图内容哈希 + 离散编码档位。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct OutboundImageCacheKey {
    pub blob_sha256: String,
    pub profile: EncodeProfileKey,
}

struct OutboundCacheEntry {
    value: Arc<PreparedOutboundImage>,
    approx_bytes: usize,
    last_tick: u64,
}

struct OutboundCacheInner {
    entries: HashMap<OutboundImageCacheKey, OutboundCacheEntry>,
    lru: BTreeMap<u64, OutboundImageCacheKey>,
    total_bytes: usize,
    max_bytes: usize,
    next_tick: u64,
    #[cfg(test)]
    hits: u64,
    #[cfg(test)]
    misses: u64,
}

/// 进程级有界内存 LRU 出站水化缓存（挂于 `ChatRuntime` 跨步与跨轮复用）。
pub(crate) struct OutboundImageCache {
    inner: Mutex<OutboundCacheInner>,
}

impl Default for OutboundImageCache {
    fn default() -> Self {
        Self::with_max_bytes(DEFAULT_OUTBOUND_IMAGE_CACHE_MAX_BYTES)
    }
}

impl fmt::Debug for OutboundImageCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = lock_unpoisoned(&self.inner);
        f.debug_struct("OutboundImageCache")
            .field("entry_count", &guard.entries.len())
            .field("total_bytes", &guard.total_bytes)
            .field("max_bytes", &guard.max_bytes)
            .finish()
    }
}

impl OutboundImageCache {
    #[must_use]
    pub(crate) fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(OutboundCacheInner {
                entries: HashMap::new(),
                lru: BTreeMap::new(),
                total_bytes: 0,
                max_bytes,
                next_tick: 1,
                #[cfg(test)]
                hits: 0,
                #[cfg(test)]
                misses: 0,
            }),
        }
    }

    pub(crate) fn get(&self, key: &OutboundImageCacheKey) -> Option<Arc<PreparedOutboundImage>> {
        let mut guard = lock_unpoisoned(&self.inner);
        let tick = guard.next_tick;
        let Some((old_tick, value)) = guard.entries.get_mut(key).map(|entry| {
            let prev = entry.last_tick;
            entry.last_tick = tick;
            (prev, Arc::clone(&entry.value))
        }) else {
            #[cfg(test)]
            {
                guard.misses = guard.misses.saturating_add(1);
            }
            return None;
        };
        guard.next_tick = tick.saturating_add(1);
        guard.lru.remove(&old_tick);
        guard.lru.insert(tick, key.clone());
        #[cfg(test)]
        {
            guard.hits = guard.hits.saturating_add(1);
        }
        Some(value)
    }

    pub(crate) fn insert(&self, key: OutboundImageCacheKey, value: PreparedOutboundImage) {
        let approx_bytes = value
            .base64_data
            .len()
            .saturating_add(value.media_type.len())
            .saturating_add(64);
        let mut guard = lock_unpoisoned(&self.inner);
        if guard.max_bytes == 0 || approx_bytes > guard.max_bytes {
            return;
        }
        if let Some(prev) = guard.entries.remove(&key) {
            guard.lru.remove(&prev.last_tick);
            guard.total_bytes = guard.total_bytes.saturating_sub(prev.approx_bytes);
        }
        while guard.total_bytes.saturating_add(approx_bytes) > guard.max_bytes {
            let Some((_, oldest_key)) = guard.lru.pop_first() else {
                break;
            };
            if let Some(evicted) = guard.entries.remove(&oldest_key) {
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted.approx_bytes);
            }
        }
        let tick = guard.next_tick;
        guard.next_tick = tick.saturating_add(1);
        guard.lru.insert(tick, key.clone());
        guard.entries.insert(
            key,
            OutboundCacheEntry {
                value: Arc::new(value),
                approx_bytes,
                last_tick: tick,
            },
        );
        guard.total_bytes = guard.total_bytes.saturating_add(approx_bytes);
    }

    #[cfg(test)]
    pub(crate) fn stats(&self) -> (usize, usize, u64, u64) {
        let guard = lock_unpoisoned(&self.inner);
        (
            guard.entries.len(),
            guard.total_bytes,
            guard.hits,
            guard.misses,
        )
    }
}

/// 同轮本地工具图片快照主键：绑定 `tool_use_id` 与工具引用路径，保证跨步重新 `read` 仍读盘面新值。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct LocalSnapshotKey {
    pub tool_use_id: String,
    pub path: String,
}

impl LocalSnapshotKey {
    #[must_use]
    pub(crate) fn new(tool_use_id: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            tool_use_id: tool_use_id.into(),
            path: path.into(),
        }
    }
}

/// 已捕获的同轮本地工具图片只读快照载荷（附原字节内容哈希，供关联 `OutboundImageCache`）。
#[derive(Clone)]
pub(crate) struct CapturedLocalSnapshot {
    pub(crate) canonical_path: String,
    pub(crate) sha256: String,
    pub(crate) format: ImageFormat,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) bytes: Arc<Vec<u8>>,
}

struct LocalSnapshotEntry {
    snapshot: CapturedLocalSnapshot,
    approx_bytes: usize,
    last_tick: u64,
}

struct LocalSnapshotsInner {
    entries: HashMap<LocalSnapshotKey, LocalSnapshotEntry>,
    lru: BTreeMap<u64, LocalSnapshotKey>,
    total_bytes: usize,
    max_bytes: usize,
    next_tick: u64,
}

/// 绑定单轮对话生命周期的有界内存本地图片快照池（不写磁盘、不入 `attachment_blobs`）。
pub(crate) struct TurnLocalImageSnapshots {
    inner: Mutex<LocalSnapshotsInner>,
}

impl Default for TurnLocalImageSnapshots {
    fn default() -> Self {
        Self::with_max_bytes(DEFAULT_TURN_LOCAL_IMAGE_SNAPSHOT_MAX_BYTES)
    }
}

impl fmt::Debug for TurnLocalImageSnapshots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = lock_unpoisoned(&self.inner);
        f.debug_struct("TurnLocalImageSnapshots")
            .field("entry_count", &guard.entries.len())
            .field("total_bytes", &guard.total_bytes)
            .field("max_bytes", &guard.max_bytes)
            .finish()
    }
}

impl TurnLocalImageSnapshots {
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub(crate) fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            inner: Mutex::new(LocalSnapshotsInner {
                entries: HashMap::new(),
                lru: BTreeMap::new(),
                total_bytes: 0,
                max_bytes,
                next_tick: 1,
            }),
        }
    }

    pub(crate) fn get(&self, tool_use_id: &str, path: &str) -> Option<CapturedLocalSnapshot> {
        let key = LocalSnapshotKey::new(tool_use_id, path);
        let mut guard = lock_unpoisoned(&self.inner);
        let tick = guard.next_tick;
        let (old_tick, snapshot) = guard.entries.get_mut(&key).map(|entry| {
            let prev = entry.last_tick;
            entry.last_tick = tick;
            (prev, entry.snapshot.clone())
        })?;
        guard.next_tick = tick.saturating_add(1);
        guard.lru.remove(&old_tick);
        guard.lru.insert(tick, key);
        Some(snapshot)
    }

    /// 登记经校验的本地图片原字节并返回含 `sha256` 的共享快照（超出单轮上限时仍返回快照但不驻留池中）。
    pub(crate) fn insert_verified(
        &self,
        key: LocalSnapshotKey,
        canonical_path: String,
        format: ImageFormat,
        dimensions: (u32, u32),
        bytes: Vec<u8>,
    ) -> CapturedLocalSnapshot {
        let (width, height) = dimensions;
        let sha256 = sha256_hex(&bytes);
        let approx_bytes = bytes
            .len()
            .saturating_add(canonical_path.len())
            .saturating_add(64);
        let snapshot = CapturedLocalSnapshot {
            canonical_path,
            sha256,
            format,
            width,
            height,
            bytes: Arc::new(bytes),
        };
        let mut guard = lock_unpoisoned(&self.inner);
        if guard.max_bytes == 0 || approx_bytes > guard.max_bytes {
            return snapshot;
        }
        if let Some(prev) = guard.entries.remove(&key) {
            guard.lru.remove(&prev.last_tick);
            guard.total_bytes = guard.total_bytes.saturating_sub(prev.approx_bytes);
        }
        while guard.total_bytes.saturating_add(approx_bytes) > guard.max_bytes {
            let Some((_, oldest_key)) = guard.lru.pop_first() else {
                break;
            };
            if let Some(evicted) = guard.entries.remove(&oldest_key) {
                guard.total_bytes = guard.total_bytes.saturating_sub(evicted.approx_bytes);
            }
        }
        let tick = guard.next_tick;
        guard.next_tick = tick.saturating_add(1);
        guard.lru.insert(tick, key.clone());
        guard.entries.insert(
            key,
            LocalSnapshotEntry {
                snapshot: snapshot.clone(),
                approx_bytes,
                last_tick: tick,
            },
        );
        guard.total_bytes = guard.total_bytes.saturating_add(approx_bytes);
        snapshot
    }
}

impl LocalImageSnapshotRecorder for TurnLocalImageSnapshots {
    fn record_local_image(&self, snapshot: CapturedLocalImage) {
        let key = LocalSnapshotKey::new(snapshot.tool_use_id, snapshot.canonical_path.clone());
        let _ = self.insert_verified(
            key,
            snapshot.canonical_path,
            snapshot.format,
            (snapshot.width, snapshot.height),
            snapshot.bytes,
        );
    }
}
