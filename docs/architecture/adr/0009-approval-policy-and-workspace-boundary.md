---
status: superseded
updated: 2026-12-12
---

# ADR-0009 审批策略引擎规则模型与工作区路径边界安全契约

## 背景

[T-020](../../specs/T-020-approval-policy.md)（审批策略引擎）、`T-027`（文件沙箱工具，原预留 `T-021`）、`T-022`（受控终端工具）、`T-023`（流内审批卡）与 `T-024`（默认安全策略设置）共享安全策略规则优先级、工作区路径边界判定语义与高危命令拦截基线。必须在 `T-020` 落地前冻结跨模块契约，避免工具层与挂钩层安全口径分裂或出现路径穿越绕过。

## 决策

### 1. 与 `agent-core` 既有原语对接（不改微内核）

- `crates/approval-policy/` 中的策略引擎实现 `agent_core::Hook::before_tool(&self, call: &ToolCallContext) -> BoxFuture<'_, Result<ToolHookDecision, CoreError>>`，直接接入 `AgentRuntime::with_hooks(...)`。
- 策略引擎输出 `ToolHookDecision::Allow`、`ToolHookDecision::RequireApproval { reason, risk_level }` 或 `ToolHookDecision::Deny { reason }`；`RequireApproval` 由 `AgentRuntime` 转为 `ApprovalRequest` 交由 `ApprovalHandler`（默认使用 `agent_core::ApprovalBroker`）挂起等待 `ApprovalDecision::Approve` 或 `ApprovalDecision::Deny { reason }`（详见 [ADR-0007](0007-protocol-agnostic-ir-and-plugin-spi.md)）。
- 引擎同时暴露纯同步领域判定接口（工作区路径校验器与命令分类器），供 `T-027`（原 `T-021`）与 `T-022` 在 `Tool::execute` 内部做纵深防御复核。运行期会话级内存“始终允许”规则层与本引擎的协作边界及 Rust 侧高风险拦截见 [ADR-0012](0012-builtin-tools-session-workspace-and-in-stream-approval.md) 第 4 节。

### 2. 规则模型与裁决优先级（`deny > ask > allow`，默认回退 `ask`）

- 策略由规则集合与默认动作构成。每条规则声明 `effect`（`Allow` / `Ask { risk_level: RiskLevel }` / `Deny`）、匹配目标（`tool_name`、工作区边界条件 `InsideWorkspace | OutsideWorkspace | Any`、路径模式或命令模式）与 `reason`。
- 对单次 `ToolCallContext` 评估时汇总全部命中规则与内置安全基线，严格按以下优先级收敛：
  1. 任意命中项为 `Deny` → 最终裁决为 `ToolHookDecision::Deny`；
  2. 否则任意命中项为 `Ask` → 最终裁决为 `ToolHookDecision::RequireApproval`（`risk_level` 取所有命中 `Ask` 条目的最大值）；
  3. 否则若至少命中一条 `Allow` 且路径/命令安全检查均通过 → 最终裁决为 `ToolHookDecision::Allow`；
  4. 无任何规则命中 → **默认回退 `RequireApproval { risk_level: RiskLevel::Medium, .. }`（失败安全默认 `ask`）**。
- **复合命令两级拆解与评估规则**：终端类工具的命令入参按以下三步评估，各阶段结果统一按 `deny > ask > allow` 合并：
  1. **原始命令级基线**：拆解前先对原始命令检测跨分号/管道/后台符的高危特征（如 Fork 炸弹 `:(){ :|:& };:`）；
  2. **语句/子命令拆解与管道级基线**：按引号与反斜杠转义感知沿语句边界 `&&`、`||`、`;`、未加引号的独立 `&`（显式排除 `2>&1`、`>&`、`<&`、`&>`、`&>>` 等重定向符）、`\n` 拆分管道语句，并递归提取反引号（`` `...` ``）与 `$(...)` 嵌套子命令；在按 `|` 拆分前，先对每条完整管道语句运行管道级高危基线（如 `curl`/`wget`/`iwr` 经 `|` 直连 `sh`/`bash`/`zsh`/`pwsh`/`iex`）；
  3. **简单命令拆解与规则评估**：再将每条管道语句沿未加引号的 `|` 拆分为独立简单命令，逐一运行单命令高危基线与策略规则匹配。
  存在未闭合引号或无法安全拆解的命令替换构造时，禁止落入 `Allow`（最低 `RequireApproval(RiskLevel::High)`）。

### 3. 工作区路径边界防御语义（跨 Windows / Unix）

- 引擎在初始化时规范化 `workspace_root`（及可选额外授权目录列表）。对注册为路径受控的工具入参（支持自定义参数键清单及常见默认键如 `path`、`file_path`、`target_path`、`cwd`、`dir`、`directory`、`from`、`to`、`source`、`destination`），缺失必需路径、非字符串、空串或包含 `\0` 字节一律返回无效拒绝（`Deny`）。
- **Windows 路径边界专项规则**：
  - 拒绝驱动器相对路径（如 `C:foo`，避免依赖进程盘符当前目录）；
  - 拦截 UNC 网络路径（`\\server\share\...`、`\\?\UNC\...`）与设备命名空间路径（`\\.\...`），禁止当作工作区相对路径或自动放行；
  - 比较前缀前统一剥离规范化的 `\\?\` 逐字长路径前缀（保留 `\\?\UNC\` 拦截判定），并在 Windows 盘符路径上执行盘符与路径分量 ASCII 大小写不敏感前缀匹配。
- **相对路径、`..` 穿越与符号链接逃逸**：
  - 相对路径一律相对于 `workspace_root` 解析，禁止依赖进程 CWD；
  - 若目标已存在，调用 `fs::canonicalize` 展开全部符号链接与 `..` 分量后判定是否位于 `workspace_root` 内；
  - 若目标表现为悬空符号链接（`symlink_metadata` 存在但 `canonicalize` 失败），判定为不安全/越界（不放行 `Allow`）；
  - **不存在目标文件的祖先回溯解析**：当目标路径尚不存在（如准备创建新文件或父目录），从目标向上回溯至**最深已存在祖先目录**执行 `fs::canonicalize` 并验证其位于 `workspace_root` 内，同时核对尚未创建的尾部路径分量不包含 `..`（`ParentDir`）、根路径或盘符前缀，封堵“区内软链接指向区外 + 在该软链接下创建新文件”的逃逸手法。
- 越界路径最低裁决为 `RequireApproval { risk_level: RiskLevel::High, .. }`（命中禁用路径或设备路径时为 `Deny`），即使配置了宽松工具级 `Allow` 规则亦不得自动放行。

### 4. 内置高危命令默认 `Deny` 基线

- 内置基线默认启用，无需用户额外配置即默认拒绝下列高危命令类别：
  - 指向系统根目录、盘符根目录、家目录或跨工作区父目录的递归/强制删除（如 `rm -rf /`、`rm -rf /*`、`rm -rf ~`、`rm -rf ..`、`del /s`、`rd /s`、`Remove-Item -Recurse` 作用于根或家目录）；
  - 磁盘格式化、分区或裸设备写入（`mkfs*`、`format`、`fdisk`、`diskpart`、`dd` 写入 `/dev/*` 或 `\\.\*`）；
  - 系统关机或重启（`shutdown`、`reboot`、`halt`、`poweroff`、`init 0`/`init 6`）；
  - Fork 炸弹与自毁指令（`:(){ :|:& };:`）；
  - 远程脚本直连管道执行（`curl ... | sh/bash/zsh/pwsh`、`wget ... | sh/bash`、`iwr ... | iex`）；
  - 提权与根目录破坏性权限变更（`sudo`、`su`、`doas`、`runas`、`chmod -R 777 /`、`chown -R ... /`）；
  - 编码混淆脚本执行（如 `powershell -EncodedCommand` / `-enc`）。

## 备选方案与放弃原因

- **仅做词法路径标准化（`Path::components` 折叠 `..`）而不做文件系统解析**：无法防御工作区内软链接或 NTFS Junction 指向工作区外部目录的逃逸。
- **仅在 `Tool::execute` 内各自检查而不实现 `Hook::before_tool`**：绕过 `AgentRuntime` 的 `ApprovalRequested` / `ApprovalResolved` 生命周期事件与 `ApprovalBroker` 挂起机制，破坏流内审批交互（`T-023`）。
- **整条命令做正则匹配而不拆分复合语句**：会被 `echo ok && rm -rf /` 类命令注入轻易绕过。

## 后果（好的和坏的）

- **好**：安全策略规则模型、路径边界防御与高危命令基线在单一 crate 冻结测试，供 `T-027`（原 `T-021`）、`T-022`～`T-024` 直接复用。
- **坏**：路径校验依赖同步文件系统元数据查询（`canonicalize` / `symlink_metadata`），应在工具与策略边界调用而非高频内循环重复调用。

## 如何机械地守住这个决策

- `T-020` 单测与集成测试校验优先级冲突（`deny > ask > allow`、默认回退 `ask`）、两级复合命令拆解与单 `&` 绕过拦截（同时放行 `2>&1` 等合法重定向）、高危基线（含 Fork 炸弹与跨管道远程脚本）、相对/绝对/`..`/软链接/悬空软链接/不存在目标最深祖先逃逸、Windows 盘符/大小写/UNC/长路径前缀，以及挂载 `AgentRuntime` + `ApprovalBroker` 的真实端到端审批流转。
- [T-020](../../specs/T-020-approval-policy.md) 验收通过后将本 ADR 状态改为 `accepted`。
