---
status: active
updated: 2026-12-15
---

# 任务规格

这张表就是当前活跃任务表。每个任务一份 spec，文件名 `T-xxx-短名.md`，模板在 harness/templates/spec.md，验收项写在 spec 里。

任务状态只写在各 spec 的 frontmatter `status` 中（`todo / doing / blocked / done`）。验收通过准备提 PR 时，在同一 PR 内把对应 spec 的 frontmatter `status` 改为 `done`；卡住时改成 `blocked` 并在 spec 的“待澄清”写明原因。按表中顺序取第一个 frontmatter 为 `todo` 且依赖已完成的任务。

里程碑收尾时只将已完成条目归档至 `archive-M*.md` 子索引，不移动原 `T-xxx-*.md` 文件，以保持 ADR 与跨文档链接稳定（下一可用编号：`T-165`）。

| 任务 | 规格 | 风险 | 依赖 |
|---|---|---|---|
| T-115 | [Harness 门禁补洞、Python 自测提速与里程碑归档](T-115-harness-guards-and-archive.md) | harness | - |
| T-116 | [前端流式渲染与设置页懒挂性能修复、容错兜底、H-064 对比度与测试补盲](T-116-frontend-perf-and-test-gaps.md) | medium | - |
| T-117 | [前端与 E2E 冗余测试瘦身、Vitest 提速、关闭 H-064 守卫与测试治理计划收口](T-117-frontend-e2e-test-slimming.md) | medium | T-116 |
| T-118 | [真实 Tauri 窗口端到端冒烟基建与 Windows 先行闭环（D-001）](T-118-real-tauri-window-smoke.md) | medium | - |
| T-119 | [后端精确上下文遥测口径、跨轮模型名与上下文指纹契约](T-119-exact-context-telemetry.md) | high | - |
| T-120 | [上下文 UI 仅展示准确态、移除来源标签与估算分类、移除弹窗手动压缩](T-120-context-ui-exact-only.md) | medium | T-119 |
| T-121 | [输入舱拆分、`/` 斜杠命令说明菜单与结构化命令输入态](T-121-composer-slash-command-menu.md) | medium | - |
| T-122 | [图片存储生命周期、纯 Rust 魔数校验与 Schema v11 内容寻址契约](T-122-image-storage-and-lifecycle.md) | high | - |
| T-123 | [视觉模型能力目录（supportsVision）与附件保留期设置契约](T-123-vision-catalog-and-retention-config.md) | high | - |
| T-124 | [多图交错锚点水化、持久化跨压缩回注、视觉守卫与受控 IPC 契约](T-124-image-anchoring-rehydration-and-ipc.md) | high | T-122, T-123 |
| T-125 | [多模态输入舱、双向 `#N` 引用灯箱与保留期设置界面](T-125-chat-image-composer-and-reference-ui.md) | medium | T-124 |
| T-126 | [上下文六模块估算拆分、等比归一化与 IPC 契约](T-126-context-module-breakdown-contract.md) | high | T-119 |
| T-127 | [上下文六模块估算分布浮层 UI 与运行态精确上下文保持](T-127-context-module-breakdown-ui.md) | medium | T-126 |
| T-128 | [单步模型返回后精确上下文遥测 SPI 与实时补发](T-128-post-model-exact-context-telemetry.md) | high | T-126, T-127 |
| T-129 | [工具读图魔数校验、OpenAI 工具图编码与第 1 层微裁剪](T-129-tool-read-magic-openai-and-micro-prune.md) | high | - |
| T-130 | [移除按天保留期设置、Schema v12 统一媒体底座与缺失态适配](T-130-remove-retention-ttl-and-schema-v12.md) | high | T-129 |
| T-131 | [工具图外置、全链路水化与 SQLite/ToolOutputDto 零 Base64](T-131-tool-image-externalization-hydration-zero-base64.md) | high | T-130 |
| T-132 | [ADR-0030 收尾：受保护路径相对复核、微裁剪字节数与机械守卫补齐](T-132-adr0030-closure-guards.md) | high | T-131 |
| T-133 | [图片协议预算、服务端缩放/GIF 归一、视觉兜底与按尺寸估算](T-133-image-budget-scaling-and-fallback.md) | high | T-132 |
| T-134 | [图片同轮快照、跨步水化缓存与 Prompt Cache 前缀稳定性](T-134-image-snapshot-hydration-cache-and-prefix-stability.md) | high | T-133 |
| T-135 | [精简回退图片同轮快照、跨步水化缓存与两档离散压小](T-135-revert-image-snapshot-cache-and-tiers.md) | high | - |
| T-136 | [清除流前拒图重试与静默淘汰，收敛按需发送处理与统一估算尺寸](T-136-revert-image-budget-scaling-and-fallback.md) | high | T-135 |
| T-137 | [前端前置减负：移除跨轮 `#N` 引用与标签，保留 EXIF 缩放与后缀同步](T-137-ui-remove-cross-turn-refs-and-filename-labels.md) | medium | - |
| T-138 | [`attachment://` 受控协议、原生拖放与 `read_image_files` 替换](T-138-attachment-protocol-and-minimal-drag-drop.md) | high | - |
| T-139 | [工具读图单轨外置、`image_intake` 瘦身与工具详情直连 `attachment://`](T-139-single-track-tool-images-and-timeline-view.md) | high | T-136, T-138 |
| T-140 | [运行时移除跨轮回注与单条消息局部编号精准水化](T-140-runtime-per-message-image-hydration.md) | high | T-137, T-139 |
| T-141 | [`ImageRef` 增补 `sha256`、淘汰 `get_attachment_data` 与全量切流 `attachment://`](T-141-attachment-url-cutover-and-drop-get-data.md) | high | T-137, T-138, T-139, T-140 |
| T-142 | [SQLite Schema v13、`ImageRef` 删旧字段、`Storage` SPI 收口与全链路去 `filename`](T-142-schema-v13-dedup-storage-and-filename-removal.md) | high | T-141 |
| T-143 | [原件直入库零大图往返、20 MiB 契约、移除前端缩放与验证收尾](T-143-raw-blob-intake-and-final-validation.md) | high | T-142 |
| T-144 | [输入舱行内图片引用胶囊、`#` 待发选图菜单与极简灯箱去底栏](T-144-composer-image-chips-and-lightbox-cleanup.md) | medium | T-143 |
| T-145 | [图片原件受控复制剪贴板与另存为宿主能力及 IPC 契约](T-145-image-copy-save-ipc.md) | high | T-143 |
| T-146 | [图片预览灯箱顶栏复制与下载按钮 UI](T-146-lightbox-copy-download-ui.md) | medium | T-144, T-145 |
| T-147 | [默认模型与默认思考等级配置契约、运行时策略与 IPC](T-147-default-model-and-reasoning-effort-contract.md) | high | - |
| T-148 | [模型广场「默认模型与思考」设置 UI、弹窗解耦与对话重置连线](T-148-default-model-and-reasoning-effort-ui.md) | medium | T-147 |
| T-149 | [三段 `SystemPrompt` IR、三协议缓存适配与 SQLite Schema v14 会话预设底座](T-149-system-prompt-ir-provider-cache-and-schema-v14.md) | high | - |
| T-150 | [`WorkspaceContentTrust` 与 `settings.json` 配置契约、`commands/` 拆分及信任 IPC](T-150-workspace-content-trust-config-ipc-and-commands-split.md) | high | - |
| T-151 | [新建纯 Rust `crates/prompt-kit`（L0 内核、内置代码助手、画像/规则发现与三段编译器）](T-151-prompt-kit-core-presets-rules-and-compiler.md) | high | T-149 |
| T-152 | [外部目录首次一次性信任 `Dialog` 与「安全与权限」信任态管理 UI](T-152-workspace-content-trust-dialog-and-security-ui.md) | medium | T-150 |
| T-153 | [`agent-runtime` P1 提示词冻结编译接线、第 7 域 `prompts` IPC 与预览契约](T-153-runtime-prompt-wiring-prompts-ipc-and-preview.md) | high | T-150, T-151 |
| T-154 | [输入舱轻量预设胶囊与上下文 Popover 生效提示词/诊断只读检视（P1 垂直切片收官）](T-154-composer-preset-switcher-and-prompt-preview-ui.md) | medium | T-152, T-153 |
| T-155 | [`crates/prompt-kit` 标准 `SKILL.md`/`zach.yaml` 发现解析、受控只读工具与 `SkillToolRestrictionHook`](T-155-prompt-kit-skills-discovery-tools-and-restriction-hook.md) | high | T-151 |
| T-156 | [`agent-runtime` 技能工具装配、`explicitSkills` 契约与 `context-manager` 压缩期活跃技能重注](T-156-runtime-skills-assembly-and-compaction-reinjection.md) | high | T-153, T-155 |
| T-157 | [步骤时间轴与过程叙事流接入 `load_skill` / `read_skill_resource` 技能展示行 UI](T-157-timeline-skill-loading-and-resource-rows-ui.md) | medium | T-156 |
| T-158 | [`crates/prompt-kit` 快捷模板引擎、本地资产原子读写与技能目录安全导入](T-158-prompt-kit-templates-asset-store-and-skill-import.md) | high | T-155 |
| T-159 | [P3 后端/IPC 接线（资产快照、强类型 CRUD、技能目录导入与目录打开 6 命令）](T-159-runtime-prompt-assets-crud-and-import-ipc.md) | high | T-156, T-158 |
| T-160 | [输入舱 `/` 菜单三分组（系统命令 / 快捷模板 / 技能）、模板展开与显式技能调用 UI](T-160-composer-slash-three-group-menu-and-templates-ui.md) | medium | T-159 |
| T-161 | [设置页第 5 分类「指令与技能」壳层、全站搜索与「预设与画像」「规则」前两子视图 UI](T-161-settings-prompts-category-presets-and-rules-ui.md) | medium | T-154, T-159 |
| T-162 | [设置页「技能」「快捷模板」后两子视图、双模式 E2E 验收与 ADR-0032 归档收尾](T-162-settings-skills-templates-e2e-and-adr0032-closure.md) | medium | T-157, T-160, T-161 |
| T-163 | [Prompt Caching 根本重构：双段不可变系统前缀、增量 RuntimeContext、Forked 压缩与三协议缓存策略](T-163-prompt-caching-core-refactor.md) | high | T-162 |
| T-164 | [生效提示词预览升级（双段不可变前缀 + 轮次动态上下文）与延长缓存保留设置 UI](T-164-prompt-preview-and-extended-cache-ttl-ui.md) | medium | T-163 |

## 已归档索引
- [M1（含工程骨架与设计系统，T-001～T-034，共 33 项）](archive-M1.md)
- [M1.5（含 M1 体验增强、全仓架构重组与模型广场打磨，T-035～T-066，共 32 项）](archive-M1.5.md)
- [M2 前置（终端 shell 选择、会话回退、全仓治理、上下文管理与三栏内置终端，T-067～T-092，共 26 项）](archive-M2-pre.md)
- [M2 核心（内置终端、工具集、计费、安全测试治理、审批重构与契约代码生成，T-093～T-114，共 22 项）](archive-M2-core.md)
