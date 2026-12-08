---
status: done
updated: 2026-12-08
task: T-064
---

# T-064 设置行控件宽度阶梯、TextField 原语与宽度门禁

## 目标
设置页与设置对话框里同组的输入框、下拉框、“输入框 + 按钮”组合等宽并且右缘对齐。`Select` 不再按选中文字缩窄，之后新增的控件也没法再手写出参差的宽度。

## 范围
- 做：
  - `docs/design/patterns.md` 第 7 节补“行内控件宽度”三档（field 240px / compact / fill）与 `TextField` 原语条目，`anti-patterns.md` 第 1 节补“原生表单控件”。
  - 新增 `src/lib/ui/control-width.ts`，以及 `src/lib/ui/text-field.tsx`（`TextField`、`FieldCluster`）。`Select` 去掉 `className`，宽度固定取 field 档。
  - 迁移设置域全部手写输入框：服务商对话框、规则对话框、手动添加模型、单轮步数上限、禁止访问路径。删除 `PROVIDER_FIELD_CLASS`、`PROVIDER_INLINE_FIELD_CLASS`、`RULE_FIELD_CLASS` 三份重复样式串。
  - `design-guard` 新增两类拦截：全站原生 `<select>`，以及 `SettingsRow` 控件槽里的原生文本 `<input>` / `<textarea>`。正反样例写在 `src/test/design-guard.test.ts`。
  - `e2e/layout-invariants.ts` 新增 `assertSettingsControlWidths`，接入新建自定义服务商、编辑服务商、添加规则三个对话框。
- 不做：带图标与清空按钮的搜索框（侧栏、模型广场、模型筛选）、会话重命名输入框与聊天输入舱。它们各有独立形态，不进宽度阶梯。

## 行为规格
- 给定设置对话框里同时有 `Select`、文本输入框和“输入框 + 按钮”组合，那么三者渲染宽度都是 240px（误差 1px）且右缘对齐。
- 给定 `Select` 的选中项文字很短（如 `Anthropic`），那么触发器宽度仍是 240px，不按文字收缩。
- 给定单轮步数上限这类与开关、按钮同排的短数字，那么输入框取 compact 档（`w-24`），不参与 240px 断言。
- 当有人在 `SettingsRow` 的 `control` 渲染函数里写原生文本 `<input>` / `<textarea>`，或在任意位置写原生 `<select>`，那么 `bun run lint` 报 `design/design-guard` 错误，并指向 `TextField` / `Select`。checkbox / radio 等非文本 input、控件槽外的原生输入框不报。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `TextField` / `FieldCluster` / `Select` 宽度档位与 `data-control-width` 标记 | `bunx vitest run src/lib/ui/text-field.test.tsx src/lib/ui/settings-group.test.tsx` |
| A2 | `design-guard` 原生表单控件规则正反样例，且真实源码零报错 | `bunx vitest run src/test/design-guard.test.ts` |
| A3 | 三个设置对话框 field 档控件 240px、右缘对齐，行内无未挂档位的文本输入与下拉框；亮/暗双模式截图核验 | `bunx playwright test e2e/settings-providers-policy.spec.ts` |
| A4 | 全量门禁 | `python harness/bin/hx.py gate` |

## 设计要点
- 宽度档位只在 `control-width.ts` 定义一次。`TextField` 与 `Select` 不收 `className`，由 TypeScript 挡住调用点自带宽度类；控件槽里的原生输入由 `design-guard` 挡；包一层 div 手写宽度这类组件层管不到的情况，由 E2E 几何断言兜底。
- 原语用 `data-control-width` 标记所在档位，E2E 据此找出 field 档控件逐个测宽，同时揪出行内没挂档位的文本输入和下拉框。
- 已人工复核断言有效：去掉 `Select` 的 field 宽度类后，T-060 用例因宽度偏差 157px 失败。

## 待澄清
无。
