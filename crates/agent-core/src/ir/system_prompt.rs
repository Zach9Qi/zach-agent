//! 双段不可变系统提示词 IR 与协议无关缓存控制策略（ADR-0032、ADR-0033）。

use serde::{Deserialize, Serialize};

/// 提示词前缀缓存保留时长档位（ADR-0033 第 2 节）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromptCacheTtl {
    /// 协议默认策略：Anthropic 使用默认 5 分钟 TTL；OpenAI 支持免费 24h 模型自动 24h，其余走官方默认。
    #[default]
    Default,
    /// 延长缓存保留：Anthropic 启用 `1h` TTL（写价 2x）；OpenAI 付费长保留族系（`gpt-5.6+` / `gpt-6*`）启用 `12h`。
    Extended,
}

/// 单次模型请求的提示词缓存控制策略（ADR-0033 第 2 节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum PromptCachePolicy {
    /// 启用前缀缓存（Anthropic 自动缓存 + 系统断点；OpenAI 路由键与模型安全保留策略）。
    Enabled {
        #[serde(default)]
        ttl: PromptCacheTtl,
    },
    /// 显式禁用缓存写入与路由键（用于一次性冷启动摘要等永不复用的调用，避免 1.25x 写溢价）。
    Disabled,
}

impl Default for PromptCachePolicy {
    fn default() -> Self {
        Self::Enabled {
            ttl: PromptCacheTtl::Default,
        }
    }
}

impl PromptCachePolicy {
    /// 构造默认 TTL 启用的缓存策略。
    #[must_use]
    pub const fn enabled_default() -> Self {
        Self::Enabled {
            ttl: PromptCacheTtl::Default,
        }
    }

    /// 构造延长 TTL 启用的缓存策略。
    #[must_use]
    pub const fn enabled_extended() -> Self {
        Self::Enabled {
            ttl: PromptCacheTtl::Extended,
        }
    }

    /// 根据布尔开关返回对应启用策略（`false -> Default`，`true -> Extended`）。
    #[must_use]
    pub const fn from_extended_ttl(extended: bool) -> Self {
        if extended {
            Self::enabled_extended()
        } else {
            Self::enabled_default()
        }
    }

    /// 启用时返回目标 TTL 档位，禁用时返回 `None`。
    #[must_use]
    pub const fn enabled_ttl(self) -> Option<PromptCacheTtl> {
        match self {
            Self::Enabled { ttl } => Some(ttl),
            Self::Disabled => None,
        }
    }
}

/// 双段不可变系统提示词与可选协议缓存路由键（ADR-0033 第 1 节）。
///
/// - `static_blocks`：跨会话不变的全局静态内核（L0）；
/// - `session_blocks`：会话级稳定上下文（L1 预设/画像/全局规则/技能索引 + L2 已信任工作区规则 + `<workspace_context>`）；
/// - `cache_key`：可选缓存路由键（用于 OpenAI Responses 与官方 Chat 的 `prompt_cache_key`），不参与正文 token 计数与指纹；
/// - 轮次级动态上下文（本地日期、审批模式、显式技能点名）严禁进入本结构，改由 `ContentBlock::RuntimeContext` 增量随 `Role::User` 消息附着。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemPrompt {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub static_blocks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_blocks: Vec<String>,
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
                cache_key: None,
            }
        }
    }

    /// 两段过滤空白块后是否均无有效内容（`cache_key` 不计入正文非空性）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.static_blocks.iter().all(|b| b.trim().is_empty())
            && self.session_blocks.iter().all(|b| b.trim().is_empty())
    }

    /// 过滤空白块后按 `static_blocks -> session_blocks` 以 `\n\n` 确定性拼接。
    #[must_use]
    pub fn flatten_text(&self) -> String {
        let mut out = String::new();
        for block in self.static_blocks.iter().chain(self.session_blocks.iter()) {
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

    /// 返回去除首尾空白后的非空缓存路由键；为空或纯空白时返回 `None`。
    #[must_use]
    pub fn normalized_cache_key(&self) -> Option<&str> {
        self.cache_key
            .as_deref()
            .map(str::trim)
            .filter(|k| !k.is_empty())
    }
}
