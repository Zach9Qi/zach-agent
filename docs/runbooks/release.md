---
status: active
updated: 2026-12-03
---

# 发布

代理负责准备，人类负责按下按钮。代理不打 tag、不运行 `gh release`、不 publish（AGENTS.md 约定）。签名密钥只在人类手里（GitHub Secrets 或本机钥匙串）。

## 代理：准备发布 PR
1. 从 main 拉分支 `release/vX.Y.Z`。
2. 统一版本号：package.json、src-tauri/tauri.conf.json、src-tauri/Cargo.toml 三处一致（语义化版本：有破坏性变更升主版本，新功能升次版本，只修 bug 升修订号）。
3. 在 CHANGELOG.md 加 `## X.Y.Z` 段落，按“新增 / 修复 / 变更”分组，每条引用任务号。从提交信息整理，不要编造。
4. 首个正式版本的发布 PR 同步删除 AGENTS.md 的“发布前不做兼容”条款及 reviewer.md、review-rubric.md、planner.md 中的对应条目，并由人类决定此后的 Schema 迁移与 IPC 兼容策略（写 ADR）。
5. 提交 `chore(release): 准备 vX.Y.Z`，开 PR，在 PR 描述里请人类发布。

## 人类：发布
1. 合并发布 PR（CI 必须全绿），切到 main 并拉取最新代码。
2. 核对：`git status` 干净；三处版本号一致；CHANGELOG.md 有 `## X.Y.Z` 段落。
3. 通过后：`git tag vX.Y.Z`，然后 `git push origin vX.Y.Z`。
4. 打包与签名由带 tag 触发的发布工作流完成（后续任务建立，需要签名证书，属于 high 风险任务）。

## 回滚
出问题时由人类发布上一个版本的修订版，不删除已发布的 tag。
