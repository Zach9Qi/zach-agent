---
status: active
updated: 2026-11-29
---

# 发布

代理负责准备，人类负责按下按钮。打 tag、`gh release`、publish 都被钩子拦截。签名密钥只在人类手里（GitHub Secrets 或本机钥匙串）。

## 代理：准备发布 PR
1. 从 main 拉分支 `release/vX.Y.Z`。
2. 统一版本号：package.json、src-tauri/tauri.conf.json、src-tauri/Cargo.toml 三处一致（语义化版本：有破坏性变更升主版本，新功能升次版本，只修 bug 升修订号）。
3. 在 CHANGELOG.md 加 `## X.Y.Z` 段落，按“新增 / 修复 / 变更”分组，每条引用任务号。从提交信息整理，不要编造。
4. 提交 `chore(release): 准备 vX.Y.Z`，开 PR，在 `hx inbox` 请求人类发布。

## 人类：发布
1. 合并发布 PR，切到 main 并拉取最新代码。
2. `python harness/bin/hx.py release-check`：检查分支、工作区、版本一致性、CHANGELOG，并跑 `verify --full`。
3. 通过后：`git tag vX.Y.Z`，然后 `git push origin vX.Y.Z`。
4. 打包与签名由带 tag 触发的发布工作流完成（后续任务建立，需要签名证书，属于 high 风险任务）。

## 回滚
出问题时由人类发布上一个版本的修订版，不删除已发布的 tag。
