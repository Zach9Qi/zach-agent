# 进度日志

只能用 `hx log` 追加。超过保留条数的旧条目自动移到 archive/。

## 2026-11-29 21:07 · - · claude
- 完成：搭建 harness：hx、钩子、子代理、skills、docs、git 钩子、CI；受保护文件暂存在 .harness-staging/
- 证据：`hx verify --full` 通过 4 项、失败 1 项（agents-sync：生成的子代理文件尚未安装）、跳过 7 项；暂存副本 `hx verify --fast` 5 项通过，自测 17 项通过
- 下一步：人类运行 `python .harness-staging/install.py`，然后运行 `hx verify --full` 确认全绿，再提交初始版本；之后开始 T-001

## 2026-11-30 00:03 · - · agy
- 完成：定稿产品愿景 vision.md，同步更新架构总览与 T-001~T-003 规格（Bun + Tailwind CSS + Radix UI + Rust 微内核 Workspace），登记 H-003
- 证据：python harness/bin/hx.py verify --full 通过 5 项、失败 0 项、跳过 7 项
- 下一步：人类解锁执行 H-003（门禁与 CI 切换至 Bun 与 Cargo Workspace）并配置远端后开始 T-001

## 2026-11-30 09:10 · - · agent
- 完成：H-003：门禁、CI、权限、审查包排除项、AGENTS.md、evaluator 与 T-001~T-003 验收命令切换为 Bun + 根 Cargo Workspace（cb17bd5）；slop.exclude 按人类决定只加锁文件，crates/* 并入 debug-leftover
- 证据：`python -m unittest discover -s harness/tests` 27 项通过（新增 ToolchainPolicyTest 8 项，实现前 9 项失败）；提交前后 `hx verify --full` 均通过 5、失败 0、跳过 7
- 下一步：开始 T-001（bun 工程骨架 + 根 Workspace）；GitHub 建仓与分支保护仍在收件箱
