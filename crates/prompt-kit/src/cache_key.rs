//! 确定性 `PromptCacheKey`、工作区规范化身份与日期卫生辅助。

use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};
use workspace_sandbox::{canonicalize_workspace_root, snapshot_path_key, strip_display_path};

use crate::types::PromptCacheKey;

/// 基于生效 `preset_id` 与规范化 `workspace_root` 计算确定性 SHA-256 前缀缓存键。
#[must_use]
pub fn build_prompt_cache_key(
    effective_preset_id: Option<&str>,
    normalized_workspace_key: Option<&str>,
) -> PromptCacheKey {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    fn feed_opt(hasher: &mut Sha256, opt: Option<&str>) {
        match opt {
            Some(val) => {
                hasher.update([1u8]);
                hasher.update((val.len() as u64).to_le_bytes());
                hasher.update(val.as_bytes());
            }
            None => hasher.update([0u8]),
        }
    }

    let mut hasher = Sha256::new();
    hasher.update(b"zach-prompt-cache-v1");
    feed_opt(&mut hasher, effective_preset_id);
    feed_opt(&mut hasher, normalized_workspace_key);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(35);
    hex.push_str("pk-");
    for byte in &digest[..16] {
        hex.push(char::from(HEX[usize::from(byte >> 4)]));
        hex.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    PromptCacheKey(hex)
}

/// 返回 `(规范化展示路径, 大小写/分隔符归一缓存键)`；未信任工作区绝不触及磁盘。
pub(crate) fn normalize_workspace_identity(
    workspace_root: Option<&Path>,
    workspace_trusted: bool,
) -> (Option<String>, Option<String>) {
    let Some(root) = workspace_root else {
        return (None, None);
    };
    let raw = root.to_string_lossy();
    if raw.trim().is_empty() {
        return (None, None);
    }

    if workspace_trusted && let Ok(canon) = canonicalize_workspace_root(&raw) {
        let key = snapshot_path_key(Path::new(&canon));
        return (Some(canon), Some(key));
    }

    let stripped = strip_display_path(root);
    let cleaned = collapse_dot_components(&stripped);
    let display = cleaned.to_string_lossy().into_owned();
    let key = snapshot_path_key(&cleaned);
    (Some(display), Some(key))
}

fn collapse_dot_components(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    if out.as_os_str().is_empty() {
        path.to_path_buf()
    } else {
        out
    }
}

fn is_yyyy_mm_dd(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// 将显式或当前日期归一为精确到天的 `YYYY-MM-DD`，确保绝不把时分秒写进 `dynamic_tail`。
pub(crate) fn resolve_safe_date(explicit: Option<&str>) -> String {
    if let Some(raw) = explicit {
        let trimmed = raw.trim();
        if let Some(prefix) = trimmed.get(..10)
            && is_yyyy_mm_dd(prefix)
            && (trimmed.len() == 10 || matches!(trimmed.as_bytes()[10], b'T' | b' '))
        {
            return prefix.to_owned();
        }
    }
    format_utc_date(SystemTime::now())
}

fn format_utc_date(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let days = i64::try_from(secs / 86_400).unwrap_or(0);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u64::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::try_from(yoe).unwrap_or(0) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}")
}
