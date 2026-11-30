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

## 2026-11-30 09:46 · T-001 · agent
- 完成：搭建根 Cargo Workspace（agent-core 零 Tauri 依赖 + src-tauri 无边框壳，app_info 命令与最小 capability）、Vite8+React19+Tailwind4+Radix Slot 前端、ESLint/TS strict/Vitest、ADR-0002；已 submit（aa0edd7）
- 证据：提交前后 `hx verify --full` 均通过 11、失败 0、跳过 1（e2e 属 T-003）；`bun run test` 3 项通过（实现前因模块缺失失败）；`cargo test --workspace` agent-core 2 项 + app_info 3 项通过（实现前 E0432 失败）；向 agent-core 注入改名的 tauri-utils 依赖后清单测试失败；`bun run tauri dev` 编译 52.8s 后启动 zach-agent.exe，持续运行至 400s 超时无 panic，窗口内容未截图
- 下一步：跨模型审查：hx review run T-001 --cli agy；坑：typescript-eslint 不支持 TS7，靠 typescript=@typescript/typescript6 别名；tauri crate 与 @tauri-apps/api 次版本必须一致，rust-version 过低会让 cargo 选旧 tauri；npx tsc 会下载无关包，用 bun run typecheck

## 2026-11-30 09:49 · T-001 · agent
- 完成：运行 agy 跨模型审查失败：agy 未进入审查即报 unknown agent reviewer；登记 H-004（推测 mainAgent: false）与 H-005（命令守卫 heredoc 误报），3180cc5
- 证据：`hx review run T-001 --cli agy` exit=2，原始输出 status ERROR、0 turns、error: unknown agent reviewer；`agy agents` 列表为空；生成的 5 个代理定义均为 mainAgent: false
- 下一步：人类在 harness 模式修复 H-004 后重跑 hx review run T-001 --cli agy；同模型审查对 medium 风险会被拒收，不作替代

## 2026-11-30 10:19 · - · agy
- 完成：H-004 与 H-005：reviewer.agy 设 mainAgent: true 并同步，agy 循环去掉不支持的 --mode plan/auto；guard.py 改为按重定向、shell 写命令与 Python AST 写入目标判定并排除仓库外路径（57b2176）
- 证据：`agy agents` 输出 reviewer；`python -m unittest discover -s harness/tests` 31 项通过（新增 AgyLoopPolicyTest 2 项、GuardTest 2 项，实现前 4 项失败）；提交前后 `hx verify --full` 均通过 11、失败 0、跳过 1
- 下一步：关闭 harness 模式后重跑跨模型审查：python harness/bin/hx.py review run T-001 --cli agy，通过后执行 hx task done T-001

## 2026-11-30 10:54 · T-001 · agent
- 完成：agy 第二次审查跑完（request_changes，2 major 3 minor），hx 解析失败未记录；查清耗时与失败原因，登记 H-006 至 H-009（73acddc）
- 证据：原始输出 T-001-review-1796005894.log：1003 秒、response 为 4 个相同 JSON；agy 会话库 44 次模型调用、约 60 次工具调用，第 106/108/110 步为 call the finish tool 注入；审查包 84614 字符中 guard.py 占 29671
- 下一步：人类修 H-006 后重跑审查，或先按审查意见修 capability 缺 core:window:allow-internal-toggle-maximize、ESLint/tsconfig 漏查 .js 两个 major

## 2026-11-30 11:30 · - · agy
- 完成：修复 H-006 与 H-007：loop.extract_json 改为 raw_decode 扫描并逆序取最后一个含 verdict 对象（兼容 [stderr] 尾部）；reviewer.agy.tools 补入 finish 并统一输出提示词与同步代理定义；loop.build_pack 排除受保护路径正文 diff 并提示已排除文件（54f5506）
- 证据：python -m unittest discover -s harness/tests -v 34 项通过（新增 3 项，实现前 3 项失败）；gy agents 输出 reviewer；提交前后 hx verify --full 均通过 11、失败 0、跳过 1
- 下一步：关闭 harness 模式后运行 hx review run T-001 --cli agy（或先用 hx review record 录入上次审查结论再修复 T-001 的两个 major 问题）

## 2026-11-30 12:25 · - · agy
- 完成：登记 H-010（4 类累积型文件的归档与字符预算机械化方案）至 harness-backlog.md（1fad762）
- 证据：`hx verify --full` 提交前后均通过 11、失败 0、跳过 1；`docs/exec-plans/harness-backlog.md` 23 行
- 下一步：运行 hx review run T-001 --cli agy 完成跨模型审查，或待人类开启 harness 模式后实施 H-009 与 H-010

## 2026-11-30 13:04 · - · agy
- 完成：落地 H-009（Python 守卫临时目录求值与局部字面量追踪）与 H-010（doc_budgets 字符预算、task list 默认隐藏 done、task done 自动将 spec 标为 done、新增 hx archive 归档 4 类累积文件与 hx stats 窗口统计），同步子代理定义并归档 9 条已修复 H-xxx 与 2 条收件箱事项（a6d7122）
- 证据：python -m unittest discover -s harness/tests -v 39 项通过（新增 5 项，实现前 5 项失败）；hx archive 归档改进项 9 条、收件箱 2 条；hx verify --full 通过 11、失败 0、跳过 1
- 下一步：关闭 harness 模式后运行 hx review run T-001 --cli agy 完成 T-001 跨模型审查（或录入上次审查意见修复 capability 与 ESLint/tsconfig 两个 major 问题）

## 2026-11-30 13:33 · T-001 · agent
- 完成：修复首轮 agy 审查 2 major + 3 minor（capability 补 internal-toggle-maximize、ESLint/checkJs 覆盖 JS、关闭 vitest globals、tauri.conf 去 version、Button 默认 type=button），新增 button.test.tsx 与 config_contract.rs，同步 ADR-0002（7244ad5）；补录 aa0edd7 的 request_changes 审查后重新 submit，agy 第三次审查 approve，T-001 done
- 证据：新测试实现前 3 项失败（vitest 1 项、cargo config_contract 2 项）；提交前后 hx verify --full 通过 11、失败 0、跳过 1；hx review run T-001 --cli agy → approve，blocker 0 major 0 minor 1
- 下一步：T-002；遗留 minor：src/services/window.ts 函数未 async，非 Tauri 环境同步抛 TypeError 穿透 TitleBar 的 .catch，审查建议在 T-003 顺手处理

## 2026-11-30 13:36 · T-001 · agent
- 完成：登记 H-011：task done 内部自动提交时钩子 verify --fast 失败 2 项（FileNotFoundError docs/specs/T-001.md），手动重提 065f8dc 通过
- 证据：`hx githook pre-commit` 与手动 `git commit` 均通过 8/8；`hx verify --full` 通过 11、失败 0、跳过 1
- 下一步：T-002 分层规则机械检查；window.ts 未 async 的 minor 留给 T-003

## 2026-11-30 14:10 · - · agy
- 完成：更新 H-008 并登记 H-012、H-013（复审增量审查包、信任回执不重跑门禁、审查可观测与心跳、claude.review 补齐配置、作者提交前自检）至 harness-backlog.md（c09c4a0）
- 证据：提交前 hx verify --full 通过 11、失败 0、跳过 1；git commit pre-commit hx verify --fast 8 项通过；docs/exec-plans/harness-backlog.md 19 行
- 下一步：人类开启 harness 模式后实施 H-008、H-012、H-013，攒够 3-5 个任务实测数据后再评估是否调整 effort/模型档位与 major 边界；业务任务继续 T-002

## 2026-11-30 14:35 · - · agent
- 完成：PR #1 rebase 合入 main；落地 H-008（审查心跳与 metrics、hx stats 审查耗时）、H-012（复审增量审查包、记账文档排除）、H-013（信任回执、提交前自检、claude.review 补 --agent/--json-schema、done 跳过回执已覆盖门禁）（a2d11ab），开 PR #2
- 证据：新增自测 14 条实现前 13 条失败；unittest 53 项通过；提交前后 `hx verify --full` 通过 11、失败 0、跳过 1；真实 claude 审查调用去掉 $schema 后 rc 0 且解析出 verdict 与 num_turns
- 下一步：人类给 PR #2 加 harness-approved 后合并；之后业务任务继续 T-002；H-008 调 effort/模型档位待 3-5 个任务的 review_run 数据

## 2026-11-30 15:30 · T-002 · agent
- 完成：T-002 分层规则机械化完成：eslint-plugin-boundaries 前端分层与 Tauri IPC 限制（覆盖 src 下 8 种脚本扩展名），agent-core 依赖闭包与源码扫描、src-tauri commands 可见性结构测试，ADR-0003（47546c4、843e475）；agy 首轮 request_changes 2 major 2 minor 全部修复，复审 approve；task done 自动提交再次触发 H-011，手动提交 ce0369d
- 证据：前端修复前新增样例 7 条失败、Rust 6 条失败；修复后 bun run test 27 通过、cargo test layering 9+9 通过；注入 pub use commands::*、agent-core 加 tauri 依赖均被拦截后还原；提交前后 hx verify --full 通过 11、失败 0、跳过 1；复审 843e4750 A1/A2 met，minor 2
- 下一步：复审遗留 2 个 minor：code_only 不识别 r"..." 原始字符串与 '\'' 字符字面量；src/main.tsx -> test-support、app -> main.tsx 两条边报错插值为空。H-011 已第 2 次复现，待人类开启 harness 模式实施。task/T-002 分支未推送、未开 PR；下一个任务 T-003
