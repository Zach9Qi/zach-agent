---
name: hx-implement
description: 实现一个任务的完整流程（红绿 TDD、提交、验证、提交审查）。开始写某个 T-xxx 任务的代码时使用。
---

# 实现一个任务

## 0. 准备
- `hx task start T-xxx --cli <claude|agy>`
- `git switch -c task/T-xxx`（已存在就 `git switch task/T-xxx`）
- 读 spec 和验收项（`hx task show T-xxx`）。把每个验收项和行为规格对应到一个或多个测试，列在草稿里。

## 1. 红：先写失败的测试
- 先写测试，再运行，**确认它因为“功能不存在/不正确”而失败**，而不是因为语法错误或导入错误。
- 测试断言行为结果，不断言实现细节。至少覆盖一条错误路径。
- 自检：把将来的实现里一个条件取反，这个测试会失败吗？不会就重写。

## 2. 绿：最小实现
- 只写让测试通过所需的代码，不做 spec 以外的事。
- 遵守分层（docs/architecture/overview.md）：前端只有 services 层调用 `invoke`；Rust 的 domain 不依赖 tauri。
- 新增 Tauri command：在 capability 里最小授权，并在 Rust 侧校验所有入参。

## 3. 重构
- 测试保持绿的前提下清理重复和命名。不改测试的断言。

## 4. 验证与提交
```
hx verify --fast                    # 每个小步
git add -A && git commit            # 中文约定式提交，带 Task: T-xxx
hx verify --full                    # 提交后，回执必须是干净工作区
```
- 门禁失败：读错误信息（它写了怎么修），修实现。不要改门禁、不要跳过测试、不要 `--no-verify`。
- 同一个失败修了两次还不行：停下来，`hx log` 写清现象和尝试，必要时 `hx task block`。

## 5. 提交审查
- 对照完成的定义（AGENTS.md）逐项确认。
- 提交前自检（与 harness/agents/reviewer.md 必查清单对齐，审查员会逐项查）：
  1. 测试是否真的约束了行为：把实现里一个条件取反，测试会失败吗？只有 `toBeDefined` 之类的断言不算。
  2. 错误路径与边界：空值、超长、非法输入、IO/网络失败、取消、重复调用各有处理或测试。
  3. 并发与异步：没有漏掉的 await、未清理的事件监听，Rust 侧不在主线程阻塞或长时间持锁。
  4. Tauri 安全：新增 command 在 capability 里最小授权，前端传入的路径、命令、URL 在 Rust 侧校验。
  5. spec 对照：每个验收项有对应证据；没有 spec 之外的改动、死代码或被吞掉的错误。
- 涉及 UI 或跨前后端：让 evaluator 子代理实际跑一遍验收项。
- 更新受影响的文档（spec 的状态、架构总览、ADR）。
- `hx task submit T-xxx`，然后 `hx log`。
- 审查：`hx review run T-xxx --cli <另一个模型>`。通过后 `hx task done T-xxx`；被要求修改就回到第 1 步处理每条 blocker/major。
