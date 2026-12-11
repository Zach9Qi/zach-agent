//! 文件沙箱公共辅助：重解析点检测、规范化路径键、写前有界原状采集、参数解析与可取消阻塞卸载。

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
#[cfg(windows)]
use std::os::windows::fs::MetadataExt;
use std::path::Path;

use agent_core::{CancelToken, CoreError, FileSnapshotPreState, ToolOutput, ToolResultContent};
use serde_json::{Map, Value};
#[cfg(windows)]
use workspace_sandbox::paths_equivalent;
use workspace_sandbox::strip_display_path;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;

/// 判断给定路径条目是否为符号链接或 Windows Directory Junction（重解析点重定向）。
///
/// Rust 1.97 在 Windows 上对 `mklink /J` 目录联接（`IO_REPARSE_TAG_MOUNT_POINT`）
/// 已使 `symlink_metadata().file_type().is_symlink()` 返回 `true`、`is_dir()` 返回 `false`；
/// 此处仍额外对带 `FILE_ATTRIBUTE_REPARSE_POINT`（`0x0400`）的条目用 `fs::read_link`
/// 与规范路径偏移检查做纵深兜底，覆盖非符号链接类重解析点重定向，同时避免误伤普通云盘占位目录。
pub(crate) fn is_symlink_or_reparse_link(path: &Path, meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }

    #[cfg(windows)]
    {
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            if fs::read_link(path).is_ok() {
                return true;
            }
            if meta.file_type().is_dir() {
                let Ok(canon) = fs::canonicalize(path) else {
                    return true;
                };
                if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                    if let Ok(canon_parent) = fs::canonicalize(parent) {
                        if !paths_equivalent(&canon, &canon_parent.join(name)) {
                            return true;
                        }
                    } else {
                        return true;
                    }
                }
            }
        }
    }

    let _ = path;
    false
}

/// 写入覆写前的有界原状采集：超过 `max_bytes`（2 MiB）时立即返回 `Oversized` 防止 OOM。
pub(crate) fn capture_file_pre_state(
    path: &Path,
    max_bytes: usize,
    cancel: &CancelToken,
) -> Result<Result<FileSnapshotPreState, String>, CoreError> {
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(Ok(FileSnapshotPreState::Absent));
        }
        Err(err) => {
            return Ok(Err(format!(
                "采集文件写前快照失败，无法读取元数据 `{}`: {err}",
                strip_display_path(path).display()
            )));
        }
    };
    if is_symlink_or_reparse_link(path, &meta) {
        return Ok(Err(format!(
            "采集写前快照时发现目标为符号链接或目录联接: {}",
            strip_display_path(path).display()
        )));
    }
    if meta.is_dir() {
        return Ok(Err(format!(
            "采集写前快照时发现目标是目录: {}",
            strip_display_path(path).display()
        )));
    }
    if meta.len() > max_bytes as u64 {
        return Ok(Ok(FileSnapshotPreState::Oversized {
            byte_len: meta.len(),
        }));
    }

    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok(Ok(FileSnapshotPreState::Absent));
        }
        Err(err) => {
            return Ok(Err(format!(
                "采集文件写前快照失败，无法打开 `{}`: {err}",
                strip_display_path(path).display()
            )));
        }
    };

    let mut raw = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(max_bytes));
    let mut chunk = [0u8; 8 * 1024];
    loop {
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let n = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) => {
                return Ok(Err(format!(
                    "采集文件写前快照失败，读取 `{}` 出错: {err}",
                    strip_display_path(path).display()
                )));
            }
        };
        if raw.len().saturating_add(n) > max_bytes {
            let observed = u64::try_from(raw.len().saturating_add(n)).unwrap_or(u64::MAX);
            return Ok(Ok(FileSnapshotPreState::Oversized {
                byte_len: meta.len().max(observed),
            }));
        }
        raw.extend_from_slice(&chunk[..n]);
    }
    Ok(Ok(FileSnapshotPreState::Bytes(raw)))
}

/// 构造成功的纯文本 `ToolOutput`。
pub(crate) fn ok_text(text: String) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text)],
        is_error: false,
        display_text: None,
    }
}

/// 构造可恢复业务错误 `ToolOutput { is_error: true }`。
pub(crate) fn err_text(message: impl Into<String>) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(message.into())],
        is_error: true,
        display_text: None,
    }
}

/// 校验工具入参顶层为 JSON 对象。
pub(crate) fn parse_object(args: &Value) -> Result<&Map<String, Value>, String> {
    args.as_object()
        .ok_or_else(|| "工具入参必须是 JSON 对象".to_owned())
}

/// 提取必填字符串参数。
pub(crate) fn required_string<'a>(
    obj: &'a Map<String, Value>,
    key: &str,
) -> Result<&'a str, String> {
    let Some(val) = obj.get(key) else {
        return Err(format!("缺少必需参数 `{key}`"));
    };
    val.as_str()
        .ok_or_else(|| format!("参数 `{key}` 必须为字符串"))
}

/// 提取可选正整数参数（`>= 1`，缺省或 `null` 时取 `default`）。
pub(crate) fn optional_positive_usize(
    obj: &Map<String, Value>,
    key: &str,
    default: usize,
) -> Result<usize, String> {
    let Some(val) = obj.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let Some(n) = val.as_u64() else {
        return Err(format!("参数 `{key}` 必须为大于等于 1 的整数"));
    };
    if n < 1 {
        return Err(format!("参数 `{key}` 必须大于等于 1，实际为 {n}"));
    }
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

/// 提取可选布尔参数（缺省或 `null` 时取 `default`）。
pub(crate) fn optional_bool(
    obj: &Map<String, Value>,
    key: &str,
    default: bool,
) -> Result<bool, String> {
    let Some(val) = obj.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    val.as_bool()
        .ok_or_else(|| format!("参数 `{key}` 必须为布尔值"))
}

/// 拒绝不在 `allowed` 列表内的未知参数（与 schema `additionalProperties: false` 一致）。
pub(crate) fn reject_unknown_keys(
    obj: &Map<String, Value>,
    allowed: &[&str],
    tool_name: &str,
) -> Result<(), String> {
    for key in obj.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("unknown argument `{key}` for `{tool_name}`"));
        }
    }
    Ok(())
}

/// 提取可选字符串参数（缺省或 `null` 返回 `Ok(None)`）。
pub(crate) fn optional_string(
    obj: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    let Some(val) = obj.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    val.as_str()
        .map(|s| Some(s.to_owned()))
        .ok_or_else(|| format!("argument `{key}` must be a string"))
}

/// 提取可选非负整数参数（`>= 0`，缺省或 `null` 取 `default`）。
pub(crate) fn optional_non_negative_usize(
    obj: &Map<String, Value>,
    key: &str,
    default: usize,
) -> Result<usize, String> {
    let Some(val) = obj.get(key) else {
        return Ok(default);
    };
    if val.is_null() {
        return Ok(default);
    }
    let Some(n) = val.as_u64() else {
        return Err(format!("argument `{key}` must be a non-negative integer"));
    };
    Ok(usize::try_from(n).unwrap_or(usize::MAX))
}

/// 优先返回工作区相对路径，区外路径返回剥离逐字前缀后的规范路径字符串。
pub(crate) fn display_rel_or_abs(relative: Option<&str>, path: &Path) -> String {
    match relative.filter(|r| !r.is_empty()) {
        Some(rel) => rel.to_owned(),
        None => strip_display_path(path).to_string_lossy().into_owned(),
    }
}

/// 将 `\r\n` 统一归一为 `\n`。
pub(crate) fn normalize_to_lf(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// 统计文本逻辑行数（空串为 0，末尾单独换行不额外计空行）。
pub(crate) fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        return 0;
    }
    let lf = normalize_to_lf(text);
    let count = lf.split('\n').count();
    if lf.ends_with('\n') {
        count.saturating_sub(1).max(1)
    } else {
        count
    }
}

/// 单行超长字符截断，超出 `max_chars` 后追加 `...[+{N} chars]`。
pub(crate) fn truncate_single_line_chars(line: &str, max_chars: usize) -> String {
    let total_chars = line.chars().count();
    if total_chars <= max_chars {
        return line.to_owned();
    }
    let prefix: String = line.chars().take(max_chars).collect();
    format!("{prefix}...[+{} chars]", total_chars - max_chars)
}

/// 统计文本中的 ASCII 字符数与非 ASCII 字符数，供增量 Token 预算检查复用。
pub(crate) fn count_char_classes(text: &str) -> (u64, u64) {
    let mut ascii = 0u64;
    let mut non_ascii = 0u64;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii += 1;
        } else {
            non_ascii += 1;
        }
    }
    (ascii, non_ascii)
}

/// 在存在 Tokio 运行时时卸载阻塞文件 I/O 至 `spawn_blocking` 并与 `CancelToken` 竞态；
/// 若调用方处于无 Tokio 运行时的同步/自定义执行器环境中则直接协作执行，避免 panic。
pub(crate) async fn run_blocking_cancellable<F>(
    cancel: CancelToken,
    work: F,
) -> Result<ToolOutput, CoreError>
where
    F: FnOnce(CancelToken) -> Result<ToolOutput, CoreError> + Send + 'static,
{
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    match tokio::runtime::Handle::try_current() {
        Ok(handle) => {
            let worker_cancel = cancel.clone();
            let mut join = handle.spawn_blocking(move || work(worker_cancel));
            tokio::select! {
                biased;
                () = cancel.cancelled() => Err(CoreError::Cancelled),
                res = &mut join => match res {
                    Ok(result) => result,
                    Err(join_err) => Err(CoreError::Internal {
                        message: format!("文件沙箱后台任务异常中止: {join_err}"),
                    }),
                },
            }
        }
        Err(_) => work(cancel),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use agent_core::{CancelSource, CoreError};
    use tokio::sync::Notify;

    use super::{ok_text, run_blocking_cancellable};

    #[tokio::test]
    async fn run_blocking_cancellable_aborts_in_flight_worker_immediately_on_cancel() {
        let cancel_source = CancelSource::new();
        let started = Arc::new(Notify::new());
        let worker_saw_cancel = Arc::new(AtomicBool::new(false));

        let started_worker = Arc::clone(&started);
        let saw_worker = Arc::clone(&worker_saw_cancel);
        let token = cancel_source.token();

        let task = tokio::spawn(async move {
            run_blocking_cancellable(token, move |cancel| {
                started_worker.notify_one();
                for _ in 0..500 {
                    if cancel.is_cancelled() {
                        saw_worker.store(true, Ordering::SeqCst);
                        return Err(CoreError::Cancelled);
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(ok_text("finished".to_owned()))
            })
            .await
        });

        started.notified().await;
        cancel_source.cancel();

        let outcome = task.await.expect("任务不应 panic");
        assert_eq!(outcome, Err(CoreError::Cancelled));

        for _ in 0..100 {
            if worker_saw_cancel.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(
            worker_saw_cancel.load(Ordering::SeqCst),
            "后台阻塞线程也必须感知到 CancelToken 并协作退出"
        );
    }
}
