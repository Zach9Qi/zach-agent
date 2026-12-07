---
status: done
updated: 2026-12-07
task: T-057
---

# T-057 拆分 connection.json 为 providers.json 与 settings.json，并阻断旧钥匙串条目继承

## 目标
服务商配置与通用运行偏好分别存放在 `app_config_dir/providers.json` 与 `app_config_dir/settings.json`，任一文件损坏只回退它自己的默认值；忽略旧 `connection.json` 后，默认配置与新建配置都不会继承旧钥匙串条目。

## 范围
- 做：
  - 按 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 1 节落地模块：新增 `src-tauri/src/config_store.rs`（三个文件名常量、`ConfigPaths`、`write_json_atomic`）；`config.rs` 用 `git mv` 更名为 `provider_config.rs`，`ConnectionStoreConfig` 更名为 `ProviderStoreConfig` 并去掉 `maxSteps`；新增 `src-tauri/src/settings_config.rs`；`policy_config.rs` 删除 `derive_policy_path_from_config`。
  - `ChatRuntime::new` / `with_components` 改收 `app_config_dir` 目录；字段更名为 `providers_*` 并新增 `settings_*`；`with_policy_path` 保留；`with_max_steps` 改写内存 `AppSettingsConfig`；`lib.rs` 的 `.setup` 传 `app_config_dir()?`，公开导出随之更名。
  - `RuntimeStatusDto.maxSteps` 改读 `settings` 快照；`set_max_steps` 只写 `settings.json`；`send_message` 前置阶段各读一次两份快照。
  - 旧钥匙串条目阻断（ADR-0021 第 1 节）：`DEFAULT_PROFILE_ID` 改为 `"anthropic"`；`save_provider_profile` 新建即清。
  - 现有 25 处 `with_components` 测试调用改为传目录；新增两个文件的单测与集成测试。
- 不做：
  - 任何 IPC、DTO、前端改动（`RuntimeStatusDto` 形状不变）。
  - Profile 形状变化、服务商预设（[T-058](T-058-provider-presets-contract.md)）。
  - 读取、迁移或删除旧 `connection.json`；清理旧钥匙串孤儿条目。
  - `policy.json` 的形状与语义。
- 删除的行为与对应断言（供 `tests-integrity` 与审查核对）：
  - 删除 `ConnectionStoreConfig.maxSteps` 与 `connection.json` 读写路径（无断言净减少）：
    - `src-tauri/src/provider_config.rs`（原 `config.rs` 第 849、893、906、961–971 行）：原 `maxSteps` 单测断言移出并迁入 `src-tauri/src/settings_config.rs` 单测，同时在 `provider_config.rs` 补测 `providers.json` 含 `maxSteps` 按未知字段回退默认。
    - `src-tauri/tests/chat_bridge.rs`（第 505、514 行）与 `src-tauri/tests/providers_and_policy.rs`（第 1604–1618 行）：原检查 `connection.json` 落盘的断言目标改写为 `providers.json` / `settings.json`，并新增旧 `connection.json` 被忽略且原样保留、旧钥匙串条目阻断等集成测试。

## 行为规格
文件拆分
- 给定 `app_config_dir` 为空目录，当启动运行时，那么服务商配置为默认单条 Anthropic 配置（`id == "anthropic"`），`maxSteps` 为 `null`，三个文件都不被创建，直到首次写入。
- 给定 `app_config_dir` 只有旧 `connection.json`（含 `maxSteps: 25` 与多个 Profile），当启动运行时，那么服务商配置为默认值、`maxSteps` 为 `null`；`connection.json` 内容与修改时间不变，目录中仍存在该文件。
- 给定调用 `set_max_steps({ maxSteps: 40 })`，那么 `settings.json` 内容为 `{ "maxSteps": 40 }`，`providers.json` 不被创建或修改；同目录无残留临时文件。
- 给定调用 `save_provider_profile` 成功，那么只写 `providers.json`，其中不含 `maxSteps` 键；`settings.json` 不被创建或修改。
- 给定 `settings.json` 为 `{ "maxSteps": 25 }`，当重启运行时，那么 `get_runtime_status` 返回 `maxSteps: 25`。
- 给定 `settings.json` 为 `{ "maxSteps": 5000 }`，当加载时，那么 `maxSteps` 归 `null`，不报错。
- 给定 `settings.json` 损坏、含未知字段或不是对象，当加载时，那么回退 `{ maxSteps: null }`，服务商配置不受影响。
- 给定 `providers.json` 损坏或含 `maxSteps` 键，当加载时，那么服务商配置整文件回退默认，`settings.json` 中的 `maxSteps` 保留。
- 给定 `ChatRuntime::with_components(dir, ..)`，那么三份路径分别为 `dir/providers.json`、`dir/settings.json`、`dir/policy.json`；之后调用 `with_policy_path(p)` 只替换策略路径。
- 给定 `set_max_steps` 与 `save_provider_profile` 并发执行，那么两者都成功，两份文件各自为写入后的值。
- 给定运行进行中调用 `set_max_steps`，那么进行中的运行仍按启动时读取的 `maxSteps` 执行，下一轮起用新值。
- 给定 `set_max_steps({ maxSteps: 0 })` 或 `1001`，那么返回 `INVALID_INPUT`，`settings.json` 不变。

旧钥匙串条目阻断
- 给定 `app_config_dir` 有旧 `connection.json`，且钥匙串有 `provider-profile:anthropic-default` 条目，当启动并调用 `get_runtime_status` 时，那么 `profiles[0].id == "anthropic"` 且 `apiKeyConfigured == false`。
- 给定钥匙串有 `provider-profile:anthropic-1` 条目、当前配置列表不含 `anthropic-1`，当调用 `save_provider_profile` 新建 `id: "anthropic-1"` 且不传 `apiKey` 时，那么保存成功后该钥匙串条目已删除，返回的该配置 `apiKeyConfigured == false`。
- 给定同上但钥匙串删除失败（`FaultDriver`），那么返回 `CREDENTIAL_ERROR`，`providers.json` 不存在（未被创建）。
- 给定新建 `id` 且传了 `apiKey`，那么直接覆盖写入该条目，不先删除；返回 `apiKeyConfigured == true`。
- 给定编辑已存在的 `id` 且未传 `apiKey`、未传 `clearApiKey`，那么钥匙串条目保持不变。

## 验收项
| id | 描述 | 检查命令 |
|---|---|---|
| A1 | `settings_config.rs` 单测：默认值、越界归 `null`、损坏/未知字段回退、原子写后同目录只剩目标文件 | `cargo test -p zach-agent --lib settings_config` |
| A2 | `provider_config.rs` 与 `config_store.rs` 单测：`ProviderStoreConfig` 不接受 `maxSteps`、损坏回退、默认 ID 为 `anthropic`、`ConfigPaths::in_dir` 三份路径、原子写无残留 | `cargo test -p zach-agent --lib provider_config` 与 `cargo test -p zach-agent --lib config_store` |
| A3 | 集成测试：旧 `connection.json` 被忽略且原样保留；预置旧 `connection.json` 与 `provider-profile:anthropic-default` 后启动，`profiles[0].id == "anthropic"` 且 `apiKeyConfigured == false`；预置 `provider-profile:anthropic-1` 后新建 `anthropic-1` 不传 `apiKey`，条目被删且 `apiKeyConfigured == false`；删除失败（`FaultDriver`）返回 `CREDENTIAL_ERROR` 且 `providers.json` 不存在；`set_max_steps` 只写 `settings.json`；`save_provider_profile` 只写 `providers.json`；重启后 `maxSteps` 来自 `settings.json`；单文件损坏不影响另一文件；并发写两文件均成功；运行中改步数不影响当前运行 | `cargo test -p zach-agent --test providers_and_policy` |
| A4 | 既有集成测试改为目录注入后全部通过 | `cargo test -p zach-agent --tests` |
| A5 | 全工作区门禁全绿 | `python harness/bin/hx.py gate` |

## 设计要点
- 契约与理由见 [ADR-0021](../architecture/adr/0021-config-file-split-and-provider-presets.md) 第 1 节；被取代的旧描述见 [ADR-0013](../architecture/adr/0013-multi-profile-providers-and-persistent-policy.md) 第 2、3 节与 [ADR-0014](../architecture/adr/0014-reasoning-effort-and-unbounded-steps.md) 决策 7。
- 本任务完成后 Profile 仍是旧形状（顶层 `protocol` / `baseUrl` 等），只是存放在 `providers.json`；形状变化在 T-058。默认配置与新建即清必须在本任务落地，否则 T-057 合入到 T-058 合入之间，旧 `provider-profile:anthropic-default` 的中转密钥会发往 `api.anthropic.com`，旧 `anthropic-1` 的密钥会被同名新配置继承。
- 新建即清的判定以加写锁后重读的快照为准（列表中不存在该 `id`），删除放在全部校验之后、写盘之前；删除失败直接返回，不写盘。
- `providers_write_lock` 与 `settings_write_lock` 是两把独立的 `tokio::sync::Mutex`，任何命令都不同时持有两把。
- `src-tauri/src/runtime/profile_ops.rs` 改动后控制在约 625 行（`save_provider_profile` 约 120 行），守住 `src-tauri/tests/layering.rs`（`runtime_and_dto_split_size_budget`）的 650 行/文件与 150 行/函数预算。
- 文件清单（15 个）：
  - 生产（9 个）：`src-tauri/src/config_store.rs`（新）、`config.rs` → `provider_config.rs`、`settings_config.rs`（新）、`policy_config.rs`、`lib.rs`、`commands.rs`、`runtime/mod.rs`、`runtime/profile_ops.rs`、`runtime/turn_runner.rs`。
  - 测试（6 个）：`src-tauri/src/runtime/tests.rs`、`src-tauri/tests/approval_workspace.rs`、`chat_bridge.rs`、`context_budget.rs`、`ipc_contract.rs`、`providers_and_policy.rs`。
- 体量预估：生产代码约 380 行（新模块约 170，含移出的 `write_json_atomic` 与 `validate_max_steps`；运行时与命令改动约 150；默认 ID 与新建即清约 60）；测试约 380 行（25 处注入与 13 处旧符号改写约 80，新增单测与集成测试约 300）；合计约 760 行。
- 风险 `high`：持久化文件布局、运行时配置读写路径与钥匙串边界变更。

## 待澄清
（无；人类已于 2026-12-07 决定拆分为 `providers.json` 与 `settings.json`、不迁移不读取不删除旧 `connection.json`。）
