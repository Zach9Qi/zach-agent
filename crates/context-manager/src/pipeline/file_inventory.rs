//! 第 2 层确定性文件清单抽取：合并前序检查点并按读写/变更语义归类，已改文件从只读列表移除。

use std::collections::BTreeSet;

use agent_core::{CompactionRecord, ContentBlock, StoredMessage};

/// 从待压缩消息区间提取工具涉及路径，并与前序检查点合并归类返回 `(read_files, modified_files)`。
pub(super) fn collect_file_inventory(
    to_summarize: &[StoredMessage],
    prev: Option<&CompactionRecord>,
) -> (Vec<String>, Vec<String>) {
    let mut read_set: BTreeSet<String> = prev
        .map(|cp| cp.details.read_files.iter().cloned().collect())
        .unwrap_or_default();
    let mut modified_set: BTreeSet<String> = prev
        .map(|cp| cp.details.modified_files.iter().cloned().collect())
        .unwrap_or_default();

    for stored in to_summarize {
        for block in &stored.message.content {
            if let ContentBlock::ToolUse { name, input, .. } = block
                && let Some(path) = input
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                match name.as_str() {
                    "file_read" | "file_list" => {
                        read_set.insert(path.to_owned());
                    }
                    "file_write" | "file_edit" => {
                        modified_set.insert(path.to_owned());
                    }
                    _ => {}
                }
            }
        }
    }

    // 同一文件若已被写入或编辑，则从只读清单移除以保证分类互斥。
    read_set.retain(|path| !modified_set.contains(path));

    (
        read_set.into_iter().collect(),
        modified_set.into_iter().collect(),
    )
}
