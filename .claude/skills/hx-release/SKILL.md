---
name: hx-release
description: 准备发布 PR（版本号、CHANGELOG）。只有人类明确要求发布某个版本时才使用。
disable-model-invocation: true
---

# 准备发布

代理只准备，不发布。打 tag、gh release、publish 都会被钩子拦截。完整流程见 docs/runbooks/release.md。

1. 确认 main 上所有计划内的任务都是 done，`hx verify --full` 通过。
2. `git switch -c release/vX.Y.Z`
3. 三处版本号改成一致：package.json、src-tauri/tauri.conf.json、src-tauri/Cargo.toml。
4. CHANGELOG.md 增加 `## X.Y.Z` 段落：用 `git log --format=%s <上个tag>..HEAD` 整理，按“新增 / 修复 / 变更”分组，每条带任务号。只写真实发生的改动。
5. 提交 `chore(release): 准备 vX.Y.Z`，`hx verify --full`，推分支、开 PR。
6. 在进度日志里写明“等待人类运行 release-check 并打 tag”，然后结束。
