---
status: active
updated: 2026-12-10
---

# harness 改进清单

代理对 harness（钩子守卫、机械检查、git 钩子、CI、模板、子代理 prompt）的改进建议写在这里。里程碑中途只修阻塞性 bug，其余改进记入本表，里程碑结束时统一处理并单独开 PR。

每条写清：现象（附 PR、CI 运行或命令输出里的证据）、建议的机械化方案，以及**替换/删除什么**（写不出来默认只记录不实施）。同一问题出现两次以上才值得改 harness。

已修复条目归档于 [completed/harness-changelog.md](completed/harness-changelog.md)（下一可用编号：`H-050`）。

| 编号 | 现象 | 证据 | 建议 | 替换/删除 | 状态 |
|---|---|---|---|---|---|
| H-036 | `harness/eslint/design-guard.js` 按独立 token 校验，无法阻止在 `bg-surface-sidebar` 子树内误用 `bg-danger-soft`（T-018 审查遗留 `gate_gap`） | 2026-12-02 PR #37 / T-018 审查 `efcd505e` R1 `gate_gap`；现 `design-guard.js` 尚未覆盖该组合 | 在 `design-guard.js` 或前端设计结构测试中补充侧栏子树内 `bg-danger-soft` 组合禁用检查并配正反用例 | 待定（里程碑结束时复核） | todo |
| H-039 | 前端交互 hook 的关键分支删掉一行后所有用例仍通过，门禁无从发现（`use-stick-to-bottom.ts` 的 `lastTop = top` 与暂停期防误闪 `return;`；T-050 拆分后的 `src/app/hooks/` 跨 hook 桥接与异步失败分支） | 2026-12-06 T-042 审查 R1 `gate_gap`（作者对 5 处关键行手工删行复核均失败）；2026-12-06 T-043 审查 R1 `gate_gap`（新用例漏调 `clampScrollTop` 致 `handleResize` 暂停期 `return;` 变异逃逸，同类第 2 次出现）；2026-12-07 T-050 审查 R1 `gate_gap`（`src/app/hooks/` 跨 hook 桥接与异步失败分支变异逃逸） | 2026-12-06 已先落地三项低成本防线：`use-stick-to-bottom.test.tsx` 默认启用持久化 `clampScrollTop`、`reviewer.md` 必查清单单列 `src/lib/ui/` 交互 hook 删行推演、`e2e/layout-invariants.ts` 公共几何不变量断言；余留项：M1 收尾评估对 `src/lib/ui/` 与 `src/app/hooks/` 接入定向变异测试（如 Stryker） | 里程碑结束评估是否补定向变异测试 | todo |
| H-040 | `design-guard` 只扫 TSX 里的 class token 形态渐变，`src/**/*.css`（含新增 `@utility`）里的 `gradient(` 无人看管，“全站唯一渐变”只能靠结构测试守 | 2026-12-06 T-044 审查 R1 M2：`composer-fade` 落地后，任何人往 `styles.css` 再写一条渐变，`hx gate` 不响 | design-guard 增加 CSS 规则：`src/**/*.css` 中除 `@utility <name>` 块内的单条 `linear-gradient` 外禁止 `gradient(`，配正反用例 | 无（`src/test/design-tokens.test.ts` 的 T-044 结构测试已先兜住当前唯一渐变，待机械化后把该断言收敛到规则上） | todo |
| H-043 | 带 `data-tauri-drag-region` 的非交互容器内，子元素漏挂该属性时按住子元素无法拖动窗口，单测与门禁均不报 | 2026-12-07 T-055 审查 R1 minor `gate_gap`（`SessionCacheIndicator` 百分比子 span 漏挂，作者修复并补断言） | 结构测试或 `design-guard` 规则：挂 `data-tauri-drag-region` 的非交互元素，其非交互后代也须挂载 | 无（首次出现，先只记录） | todo |
| H-045 | 前端 UI 重设计后，被替换控件遗留的导出常量/辅助函数若仅剩单测引用或零生产引用，当前 ESLint 与 `hx gate` 不会拦截 | 2026-12-08 T-063 审查 R1 minor `gate_gap`（`provider-profile-draft.ts` 遗留死导出 `INCLUDE_USAGE_OPTIONS` 与 `formatProfileSummary`） | 里程碑收尾评估在 ESLint 或 `hx` 静态检查中为 `src/features/` 增补未在生产源码引用的死导出检查（如 `knip` 或定向脚本） | 无（首次出现，先只记录，里程碑结束统一评估） | todo |
| H-047 | 新增 Rust 集成测试单函数超过 200 行（串行堆叠多场景的“多幕剧”）时，`hx check tests` 不会提醒按场景拆分为聚焦小测试 | 2026-12-09 T-068 审查 R1 两条 minor `gate_gap`（`providers_and_policy.rs:5676` 364 行、`approval_workspace.rs:1828` 340 行） | 里程碑收尾评估在 `harness/bin/lib/checks.py` 的 `tests` 检查中对新增超 200 行测试函数发出软提醒（与 `testing-strategy.md` 第四节对齐） | 无（首次出现，先只记录，里程碑结束统一评估） | todo |
| H-049 | `hx check arch`（`harness/bin/lib/arch.py`）仅限制 Rust 生产有效行数与 `too_many_lines`，未限制单个生产源文件尾部内联 `#[cfg(test)]` 行数（现存 12 个文件内联 524～987 行测试），`T-074` 迁出后易回弹 | 2026-12-10 全仓审计与 `T-074` 立项审查 R1 minor `gate_gap`（`tool-fs/src/lib.rs` 生产 86 行、内联测试 987 行占 92%） | 在 `harness/bin/lib/arch.py` 评估补充 Rust 生产源文件内联 `#[cfg(test)]` ≤ 250 行棘轮检查（配合 `T-074`/`T-075` 迁出完成后收紧） | 待定（随 Wave 0 PR-02 或 Wave 3 评估落地） | todo |
