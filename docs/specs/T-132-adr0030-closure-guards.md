---
status: done
updated: 2026-12-13
task: T-132
---

# T-132：ADR-0030 收尾：受保护路径相对复核、微裁剪字节数与机械守卫补齐

依据 [ADR-0030](../architecture/adr/0030-multimodal-image-attachments-and-retention.md)；前置 [T-131](T-131-tool-image-externalization-hydration-zero-base64.md)。

## 目标

对照 ADR-0030 逐条审计 `T-129`～`T-131` 合并后的实现，补齐仍与决策不符的行为缺口，并恢复 PR #246 测试瘦身后失效的机械守卫，使 ADR“如何机械地守住这个决策”一节的每条路径都真实存在且可执行。

## 范围

- 做：
  - `agent-runtime` `image_intake.rs`/`image_hydration.rs`：`LocalFile` 水化把读图时刻记录的相对 `display_path` 作为追加拦截提示，会话工作区切换或规范路径无法回推相对路径时仍按工作区内语义复核 `protected_paths`（只追加拦截，绝对路径或含空/`.`/`..` 片段的提示不参与；仅 Windows 把 `\` 视为分隔符并拒绝 `:`，Unix 上二者作为合法文件名字符原样匹配）。
  - `context-manager` `micro_prune.rs`：旧步 `ToolImageRef` 折叠占位补齐字节数（`<w>x<h> <bytes>B`），与 ADR“路径/文件名/尺寸/字节数”一致。
  - `agent-core` `build_user_message_with_attachment_records` 与 `NoopStorage` 空附件回注分支：原子用户附件落盘同样拒绝内联 `Base64`，与 `append_messages` 边界一致。
  - 测试与守卫：`agent-core/tests/layering.rs` 新增图片上限常量唯一来源扫描；`memory_storage_parity` 新增与 SQLite 同场景的 LRU 先 `tool` 后 `user`、运行中避让与序号不碰撞对拍；`provider-openai-chat` 新增并行多工具多图聚合单条 `user` 用例；清理测试名中残留的 retention 字样。
  - 文档：ADR-0030 机械守卫路径改为现存文件；执行计划补 Wave 7/7b 并保持 `status: active`，待 Wave 7b（UI PR）合并后移入 `completed/`。
- 不做：
  - 时间轴 `Attachment` 工具图“展开后才懒加载”属纯 UI，单独 `low` PR 交付。
  - 非 `read` 工具的通用图片预览、仅凭 `referencedAttachmentIds` 无文本发送：ADR 未要求，暂不实现。

## 行为规格

1. 给定会话 `protected_paths = ["secrets/**"]`，工具读图记录 `LocalFile { display_path: "secrets/leak.png" }`；当会话工作区已切换到其他目录或为空时再次水化，那么该图降级为 `local image cleaned up or missing` 占位，普通图（含绝对展示路径）仍正常水化。
2. 给定更早步的 `ToolImageRef::LocalFile { byte_size: 4096, .. }`，当第 1 层微裁剪折叠它时，那么占位文本同时包含展示路径、`800x600` 与 `4096B`。
3. 给定 `persist_user_message_with_attachments` 的消息构造回调产出 `ContentBlock::Image(Base64)`，那么返回 `CoreError::InvalidInput` 且不写库。
4. 任一 crate 在 `src/` 中重新定义 `MAX_IMAGE_FILE_BYTES` 或 `MAX_TOTAL_ATTACHMENT_BYTES`，`agent-core` 结构测试失败并提示改为 `use agent_core::...`。

## 验收项

| id | 描述 | 检查命令 |
|---|---|---|
| A1 | 常量唯一来源扫描、原子用户附件拒绝 Base64 | `cargo test -p agent-core --test integration` |
| A2 | 工作区切换后相对 `display_path` 复核、内存 LRU 对拍 | `cargo test -p agent-runtime --lib -- image_intake_and_hydration memory_storage_parity` |
| A3 | 微裁剪占位含字节数、OpenAI Chat 多图聚合 | `cargo test -p context-manager -p provider-openai-chat` |
| A4 | 全仓门禁 | `python harness/bin/hx.py gate` |

## 设计要点

- 相对 `display_path` 提示只用于 fail-closed 追加拦截：即使历史消息被篡改也只能让更多图片被拒，不能放宽规范路径上的既有校验。
- 常量唯一来源扫描复用 `layering.rs` 现有的注释/字面量剥离词法器，不新增依赖，也不回到宿主二进制里做源码扫描。

## 待澄清

无。
