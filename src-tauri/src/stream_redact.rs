//! 工具实时增量输出的行级缓冲与脱敏薄适配（见 ADR-0015 第 5 节、ADR-0020 第 1 节）。
//!
//! 全部行缓冲与跨行 PEM/未闭合敏感引号状态机均由 `security_redact::LineRedactor` 提供，
//! 本模块仅将其绑定到 `(tool_use_id, agent_core::ToolOutputChannel)` 键类型。

use agent_core::ToolOutputChannel;
use security_redact::LineRedactor;

pub use security_redact::{MAX_STREAM_LINE_BYTES, OVERLONG_LINE_PLACEHOLDER};

/// 按 `(tool_use_id, channel)` 维护的行缓冲与跨行结构脱敏器（纯同步，不持有 `Channel`）。
#[derive(Debug, Default)]
pub struct ToolOutputLineRedactor {
    inner: LineRedactor<(String, ToolOutputChannel)>,
}

impl ToolOutputLineRedactor {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 喂入一段增量文本，返回已脱敏且可立即下发的完整行列表；未结束的残行留在缓冲中。
    pub fn push(
        &mut self,
        tool_use_id: &str,
        channel: ToolOutputChannel,
        chunk: &str,
    ) -> Vec<String> {
        self.inner.push((tool_use_id.to_owned(), channel), chunk)
    }

    /// 单个工具调用结束：清空其 `stdout`/`stderr` 缓冲与抑制态，不补发残行。
    pub fn finish_tool(&mut self, tool_use_id: &str) {
        self.inner
            .remove(&(tool_use_id.to_owned(), ToolOutputChannel::Stdout));
        self.inner
            .remove(&(tool_use_id.to_owned(), ToolOutputChannel::Stderr));
    }

    /// 运行结束、取消或失败：清空本次运行的全部缓冲与抑制态。
    pub fn clear_all(&mut self) {
        self.inner.clear_all();
    }
}
