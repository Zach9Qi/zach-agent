---
status: active
updated: 2026-11-30
---

# 人类指南

你的角色是产品负责人兼最后一道闸门。日常入口是 GitHub 上的 PR 列表和 [docs/specs/README.md](../specs/README.md) 的任务表。

## 一次性初始化
1. 安装 git 钩子并生成子代理：`python harness/bin/hx.py setup`
2. 在 GitHub 建仓并推送 main，然后在仓库设置里：
   - **分支保护（main）**：必须通过 PR 合并；必需检查选 `verify (ubuntu-latest)`、`verify (windows-latest)`；必须经过 Code Owners 审查；禁止强推；允许 auto-merge。
   - **CODEOWNERS**：把 `.github/CODEOWNERS` 里的占位用户名换成你的 GitHub 用户名。
3. 填写 `docs/product/vision.md`。

## 日常
| 事情 | 频率 | 做法 |
|---|---|---|
| 合并 PR | 有 PR 时 | CI 全绿后看 PR 描述里的证据和“人类关注点”，同意就合并 |
| 处理 blocked 任务 | 任务表出现 blocked 时 | 读 spec 的“待澄清”，在 spec 里写下决定，把状态改回 todo |
| 抽查 PR | 每周一个 | 按 docs/quality/review-rubric.md 独立看一遍；发现漏审就记入 harness-backlog |
| 调整方向 | 按需 | 改 vision.md，然后让 planner 重新拆任务 |
| 发布 | 按里程碑 | 见 release.md |

## 改 harness 本身
代理可以直接改 AGENTS.md、CLAUDE.md、harness/、.claude/、.agents/、.githooks/、.github/，本地不再自锁（见 ADR-0004）。代价是这些路径的改动要你在 PR 里亲自看：
- 删弱门禁（pre-commit、pre-push、ci.yml 里少了命令）、放宽 policy.json 的规则、往 harness/test-waivers.json 加豁免，都要有 PR 描述里的理由。
- harness 自测（`python -m unittest discover -s harness/tests`）在 pre-push 和 CI 里跑，`NativeGatesTest` 会在三处门禁缺少关键命令时失败。

## 启动工作
在仓库里打开 Claude Code 或 `agy`，说“做任务表里的下一个任务”。

## 什么时候要警惕
- PR 改了测试文件且断言变少，或新增了测试豁免。
- 同一类审查意见反复出现：应该把它变成 lint。
- 任务表里 blocked 的任务越积越多：通常是 spec 太大或太含糊，回到 vision 和 spec 层面解决，而不是在代码层面推。
