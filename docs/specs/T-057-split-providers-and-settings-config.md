---
status: todo
updated: 2026-12-07
task: T-057
---

# T-057 拆分 connection.json 为 providers.json 与 settings.json

## 目标
服务商配置与通用运行偏好分别存放在 `app_config_dir/providers.json` 与 `app_config_dir/settings.json`，改步数上限不再与服务商配置共用文件和写锁，任一文件损坏只回退它自己的默认值。

## 范围
- 做：
  - 按 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 1 节落地模块：新增 `src-tauri/src/config_store.rs`（三个文件名常量、`ConfigPaths`、`write_json_atomic`）；`config.rs` 更名为 `provider_config.rs`，`ConnectionStoreConfig` 更名为 `ProviderStoreConfig` 并去掉 `maxSteps`；新增 `src-tauri/src/settings_config.rs`（`AppSettingsConfig`、`validate_max_steps`、加载与原子保存）；`policy_config.rs` 删除 `derive_policy_path_from_config`。
  - `ChatRuntime::new` / `with_components` 改收 `app_config_dir` 目录；字段更名为 `providers_*` 并新增 `settings_*`；`with_policy_path` 保留；`with_max_steps` 改写内存 `AppSettingsConfig`；`lib.rs` 的 `.setup` 传 `app_config_dir()?`，公开导出随之更名。
  - `RuntimeStatusDto.maxSteps` 改读 `settings` 快照；`set_max_steps` 只写 `settings.json`；`send_message` 前置阶段各读一次两份快照。
  - 现有 38 处测试注入改为传目录；新增两个文件的单测与集成测试。
- 不做：
  - 任何 IPC、DTO、前端改动（`RuntimeStatusDto` 形状不变，`maxSteps` 仍在其中）。
  - Profile 形状变化、服务商预设（[T-058](T-058-provider-presets-contract.md)）。
  - 读取、迁移或删除旧 `connection.json`。
  - `policy.json` 的形状与语义。

## 行为规格
- 给定 `app_config_dir` 为空目录，当启动运行时，那么服务商配置为默认单条 Anthropic 配置，`maxSteps` 为 `null`，三个文件都不被创建，直到首次写入。
- 给定 `app_config_dir` 只有旧 `connection.json`（含 `maxSteps: 25` 与多个 Profile），当启动运行时，那么服务商配置为默认值、`maxSteps` 为 `null`；`connection.json` 内容与修改时间不变，目录中仍存在该文件。
- 给定调用 `set_max_steps({ maxSteps: 40 })`，那么 `settings.json` 内容为 `{ "maxSteps": 40 }`，`providers.json` 不被创建或修改；同目录无残留临时文件。
- 给定调用 `save_provider_profile` 成功，那么只写 `providers.json`，其中不含 `maxSteps` 键；`settings.json` 不被创建或修改。
- 给定 `settings.json` 为 `{ "maxSteps": 25 }`，当重启运行时，那么 `get_runtime_status` 返回 `maxSteps: 25`。
- 给定 `settings.json` 为 `{ "maxSteps": 5000 }`，当加载时，那么 `maxSteps` 归 `null`，不报错。
- 给定 `settings.json` 损坏、含未知字段或不是对象，当加载时，那么回退 `{ maxSteps: null }`，服务商配置不受影响。
- 给定 `providers.json` 损坏，当加载时，那么服务商配置回退默认，`settings.json` 中的 `maxSteps` 保留。
- 给定 `providers.json` 含 `maxSteps` 键，当加载时，那么按未知字段处理，整文件回退默认。
- 给定 `ChatRuntime::with_components(dir, ..)`，那么三份路径分别为 `dir/providers.json`、`dir/settings.json`、`dir/policy.json`；之后调用 `with_policy_path(p)` 只替换策略路径。
- 给定 `set_max_steps` 与 `save_provider_profile` 并发执行，那么两者都成功，两份文件各自为写入后的值。
- 给定运行进行中调用 `set_max_steps`，那么进行中的运行仍按启动时读取的 `maxSteps` 执行，下一轮起用新值。
- 给定 `set_max_steps({ maxSteps: 0 })` 或 `1001`，那么返回 `INVALID_INPUT`，`settings.json` 不变。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `settings_config.rs` 单测：默认值、越界归 `null`、损坏/未知字段回退、原子写后同目录只剩目标文件 | `cargo test -p zach-agent --lib settings_config` |
| A2 | `provider_config.rs` 与 `config_store.rs` 单测：`ProviderStoreConfig` 不接受 `maxSteps`、损坏回退、`ConfigPaths::in_dir` 三份路径、原子写无残留 | `cargo test -p zach-agent --lib provider_config` 与 `cargo test -p zach-agent --lib config_store` |
| A3 | 集成测试：旧 `connection.json` 被忽略且原样保留、`set_max_steps` 只写 `settings.json`、`save_provider_profile` 只写 `providers.json`、重启后 `maxSteps` 来自 `settings.json`、单文件损坏不影响另一文件、并发写两文件均成功、运行中改步数不影响当前运行 | `cargo test -p zach-agent --test providers_and_policy` |
| A4 | 既有集成测试改为目录注入后全部通过 | `cargo test -p zach-agent --tests` |
| A5 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 契约与理由见 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 1 节；被取代的旧描述见 [ADR-0013](../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md) 第 2、3 节与 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md) 决策 7。
- `config.rs` 用 `git mv` 改名为 `provider_config.rs` 后再改内容，保持重命名检测，减少评审 diff。
- `providers_write_lock` 与 `settings_write_lock` 是两把独立的 `tokio::sync::Mutex`，任何命令都不同时持有两把，避免锁序问题。
- `build_runtime_status_dto` 读两份快照组装；`ChatRuntime` 的 `Debug` 输出改为显示三份路径。
- 体量预估：生产代码约 350 行（含从 `config.rs` 移出的 `write_json_atomic` 与 `validate_max_steps`），测试约 300 行，合计约 650 行，文件约 14 个。
- 风险 `high`：持久化文件布局与运行时配置读写路径变更。

## 待澄清
（无；人类已于 2026-12-07 决定拆分为 `providers.json` 与 `settings.json`、不迁移不读取不删除旧 `connection.json`。）
