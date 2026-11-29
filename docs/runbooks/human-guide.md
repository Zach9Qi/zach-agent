---
status: active
updated: 2026-11-29
---

# 人类指南

你的角色是产品负责人兼最后一道闸门，不是代码审查员。日常只需要看一个文件：`harness/state/inbox.md`（或运行 `hx inbox`）。

## 一次性初始化
1. 安装 git 钩子并生成子代理：`python harness/bin/hx.py setup`
2. 在 GitHub 建仓并推送 main，然后在仓库设置里：
   - **分支保护（main）**：必须通过 PR 合并；必需检查选 `verify (ubuntu-latest)`、`verify (windows-latest)`；必须经过 Code Owners 审查；禁止强推；允许 auto-merge。
   - **标签**：建 `harness-approved` 和 `human-approved` 两个标签。只有你会加这两个标签。
   - **CODEOWNERS**：把 `.github/CODEOWNERS` 里的占位用户名换成你的 GitHub 用户名。
3. 填写 `docs/product/vision.md`。

## 日常
| 事情 | 频率 | 做法 |
|---|---|---|
| 处理收件箱 | 每天一次 | `hx inbox`，逐条处理后在 inbox.md 里把 `[ ]` 改成 `[x]` |
| 批准需要人类拍板的 spec | 收件箱提示时 | 读 spec，同意就在自己的终端运行 `$env:HX_HUMAN=1; python harness/bin/hx.py task approve T-xxx` |
| 高风险 PR | 收件箱提示时 | 看 PR 描述里的“人类关注点”和审查记录，同意就加 `human-approved` 标签 |
| 抽查低风险 PR | 每周一个 | 按 docs/quality/review-rubric.md 独立看一遍；发现漏审就记入 harness-backlog |
| 调整方向 | 按需 | 改 vision.md，然后让 planner 重新拆任务 |
| 发布 | 按里程碑 | 见 release.md |

## harness 模式（改规则本身）
harness 受保护，代理平时改不了。要改的时候：
1. 看 docs/exec-plans/harness-backlog.md 里代理提的建议。
2. 在自己的终端用解锁变量启动 CLI，例如 PowerShell：`$env:HX_UNLOCK_HARNESS=1; claude`。
3. 让代理实施改动，跑 `hx verify --full`，开 PR，你加 `harness-approved` 标签后合并。
4. 关掉这个会话。之后的会话不带解锁变量，自动恢复保护。

## 启动工作
- 交互式：在仓库里打开 Claude Code 或 `agy`，说“继续下一个任务”。SessionStart 钩子会注入启动简报。
- 无人值守：见 autonomous-loop.md，例如 `python harness/bin/hx.py loop --cli claude --reviewer agy`。

## 什么时候要警惕
- events.log 里频繁出现 `stop_without_receipt`：代理在绕过收尾门禁。
- 同一类审查意见反复出现：应该把它变成 lint。
- 收件箱里熔断（blocked）的任务越积越多：通常是 spec 太大或太含糊，回到 vision 和 spec 层面解决，而不是在代码层面推。
