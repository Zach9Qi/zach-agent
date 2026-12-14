//! 三段式协议无关系统提示词 IR（ADR-0032 第 1 节）。

use serde::{Deserialize, Serialize};

/// 三段式系统提示词与可选协议缓存路由键。
///
/// - `static_blocks`：跨会话不变的全局静态内核（L0）；
/// - `session_blocks`：会话级稳定上下文（L1 预设/画像/全局规则/技能索引 + L2 已信任工作区资产）；
/// - `dynamic_tail`：轮次动态尾部（L3 日期/审批模式/工作区状态/显式技能提示），绝不打前缀缓存断点；
/// - `cache_key`：可选缓存路由键（用于 OpenAI Responses `prompt_cache_key`），不参与正文 token 计数与指纹。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPrompt {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub static_blocks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_blocks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dynamic_tail: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_key: Option<String>,
}

fn join_non_blank_blocks(blocks: &[String]) -> Option<String> {
    let mut out = String::new();
    for block in blocks {
        if block.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(block);
    }
    (!out.is_empty()).then_some(out)
}

impl SystemPrompt {
    /// 将单段纯文本系统提示词包装为 `static_blocks`（空串或纯空白返回空 `SystemPrompt`）。
    #[must_use]
    pub fn from_plain(text: impl Into<String>) -> Self {
        let text = text.into();
        if text.trim().is_empty() {
            Self::default()
        } else {
            Self {
                static_blocks: vec![text],
                session_blocks: Vec::new(),
                dynamic_tail: Vec::new(),
                cache_key: None,
            }
        }
    }

    /// 三段过滤空白块后是否均无有效内容（`cache_key` 不计入正文非空性）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.static_blocks.iter().all(|b| b.trim().is_empty())
            && self.session_blocks.iter().all(|b| b.trim().is_empty())
            && self.dynamic_tail.iter().all(|b| b.trim().is_empty())
    }

    /// 过滤空白块后按 `static_blocks -> session_blocks -> dynamic_tail` 以 `\n\n` 确定性拼接。
    #[must_use]
    pub fn flatten_text(&self) -> String {
        let mut out = String::new();
        for block in self
            .static_blocks
            .iter()
            .chain(self.session_blocks.iter())
            .chain(self.dynamic_tail.iter())
        {
            if block.trim().is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(block);
        }
        out
    }

    /// 合并 `static_blocks` 中的非空白块（以 `\n\n` 连接）。
    #[must_use]
    pub fn static_text(&self) -> Option<String> {
        join_non_blank_blocks(&self.static_blocks)
    }

    /// 合并 `session_blocks` 中的非空白块（以 `\n\n` 连接）。
    #[must_use]
    pub fn session_text(&self) -> Option<String> {
        join_non_blank_blocks(&self.session_blocks)
    }

    /// 合并 `dynamic_tail` 中的非空白块（以 `\n\n` 连接）。
    #[must_use]
    pub fn dynamic_text(&self) -> Option<String> {
        join_non_blank_blocks(&self.dynamic_tail)
    }

    /// 返回去除首尾空白后的非空缓存路由键；为空或纯空白时返回 `None`。
    #[must_use]
    pub fn normalized_cache_key(&self) -> Option<&str> {
        self.cache_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
    }
}
