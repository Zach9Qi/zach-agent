#![cfg(test)]
//! 配置持久化与钥匙串原子性、单模型覆写校验、费用计算优先级及压缩账单投影测试。

use std::sync::Arc;

use agent_core::{CredentialStore, SecretString, SessionRecord};

use crate::dto::{
    DeleteProviderProfileInput, IpcErrorCode, ProviderPresetIdDto, ReasoningEffortDto,
    SaveProviderProfileInput, SetActiveModelInput, SetMaxStepsInput, SetReasoningEffortInput,
};

use super::{MapCredentials, TempTestDir, build_test_runtime};

#[tokio::test]
async fn persist_connection_store_keeps_five_config_ops_and_keychain_atomicity_consistent() {
    let dir = TempTestDir::new("persist-store");
    let creds = MapCredentials::with_key("profile:p1", "sk-initial");
    let runtime = build_test_runtime(&dir, Arc::clone(&creds) as Arc<dyn CredentialStore>);

    // 1) save_provider_profile
    let st = runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "p1".into(),
            name: "主力".into(),
            preset: ProviderPresetIdDto::Openai,
            custom: None,
            max_output_tokens: None,
            synced_models: vec!["gpt-5".into(), "gpt-5-mini".into()],
            custom_models: vec![],
            api_key: Some(SecretString::new("sk-saved-1")),
            clear_api_key: false,
            model_overrides: Default::default(),
        })
        .await
        .expect("保存配置失败");
    assert_eq!(st.active_profile_id.as_deref(), Some("p1"));
    assert_eq!(st.active_model.as_deref(), Some("gpt-5"));

    // 2) set_active_model
    let st = runtime
        .set_active_model(SetActiveModelInput {
            profile_id: "p1".into(),
            model: "gpt-5-mini".into(),
        })
        .await
        .expect("切换模型失败");
    assert_eq!(st.active_model.as_deref(), Some("gpt-5-mini"));

    // 3) set_reasoning_effort（全局通用思考档位，只写 settings.json）
    let st = runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .expect("设置推理强度失败");
    assert_eq!(st.reasoning_effort, Some(ReasoningEffortDto::High));

    // 4) set_max_steps
    let st = runtime
        .set_max_steps(SetMaxStepsInput {
            max_steps: Some(24),
        })
        .await
        .expect("设置最大步数失败");
    assert_eq!(st.max_steps, Some(24));

    // 5) delete_provider_profile：钥匙串删除失败时绝不修改磁盘与内存状态；恢复后正常删除。
    creds.set_fail_delete(true);
    let err = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p1".into(),
        })
        .await
        .expect_err("钥匙串失败应返回 CREDENTIAL_ERROR");
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert!(
        runtime
            .get_runtime_status()
            .await
            .profiles
            .iter()
            .any(|p| p.id == "p1"),
        "钥匙串删除失败时不得移除磁盘/内存中的 p1"
    );

    creds.set_fail_delete(false);
    let st = runtime
        .delete_provider_profile(DeleteProviderProfileInput {
            profile_id: "p1".into(),
        })
        .await
        .expect("删除配置失败");
    assert!(!st.profiles.iter().any(|p| p.id == "p1"));
    assert_eq!(st.max_steps, Some(24));

    // 重载磁盘确认持久化一致。
    let reloaded = build_test_runtime(&dir, creds);
    let reloaded_status = reloaded.get_runtime_status().await;
    assert!(!reloaded_status.profiles.iter().any(|p| p.id == "p1"));
    assert_eq!(reloaded_status.max_steps, Some(24));
}

fn build_openai_override_save_input(
    id: &str,
    name: &str,
    api_key: Option<&str>,
    _preferred: Option<&str>,
    model_overrides: std::collections::BTreeMap<String, crate::dto::ModelOverrideDto>,
) -> SaveProviderProfileInput {
    SaveProviderProfileInput {
        id: id.into(),
        name: name.into(),
        preset: ProviderPresetIdDto::Openai,
        custom: None,
        max_output_tokens: None,
        synced_models: vec!["custom-llm".into(), "gpt-5".into()],
        custom_models: vec![],
        api_key: api_key.map(SecretString::new),
        clear_api_key: false,
        model_overrides,
    }
}

#[tokio::test]
async fn save_provider_profile_round_trips_and_validates_model_overrides() {
    use std::collections::BTreeMap;

    use crate::dto::{FlatModelPricingDto, ModelOverrideDto};
    use crate::model_overrides::ModelOverrideConfig;

    let dir = TempTestDir::new("roundtrip-model-overrides");
    let providers_path = dir.path().join(crate::PROVIDERS_CONFIG_FILENAME);
    let runtime = build_test_runtime(&dir, Arc::new(MapCredentials::default()));

    let expected_override = ModelOverrideDto {
        context_window: Some(160_000),
        max_output_tokens: Some(8_192),
        pricing: Some(FlatModelPricingDto {
            input_per_million: 1.5,
            output_per_million: 6.0,
            cache_read_per_million: Some(0.15),
            cache_write_per_million: None,
        }),
    };
    let raw_override = expected_override.clone();

    // 1. 新建 Profile 时校验归一化 modelOverrides 并返回 resolvedModels。
    let status = runtime
        .save_provider_profile(build_openai_override_save_input(
            "prof-existing",
            "初始配置",
            Some("sk-initial-key"),
            Some("custom-llm"),
            BTreeMap::from([(" custom-llm ".to_owned(), raw_override)]),
        ))
        .await
        .expect("带 modelOverrides 保存配置应成功");

    let expected_dto = BTreeMap::from([("custom-llm".to_owned(), expected_override.clone())]);
    let expected_cfg = BTreeMap::from([(
        "custom-llm".to_owned(),
        ModelOverrideConfig::from(&expected_override),
    )]);
    let profile_dto = status
        .profiles
        .iter()
        .find(|p| p.id == "prof-existing")
        .expect("应返回新建配置");
    assert_eq!(profile_dto.model_overrides, expected_dto);
    assert_eq!(
        profile_dto.resolved_models["custom-llm"].context_window,
        160_000
    );
    assert_eq!(
        profile_dto.resolved_models["custom-llm"].max_output_tokens,
        Some(8_192)
    );
    assert_eq!(profile_dto.resolved_models["gpt-5"].context_window, 400_000);
    assert!(profile_dto.resolved_models["gpt-5"].pricing.is_some());
    assert_eq!(
        crate::load_provider_store_or_default(&providers_path)
            .find_profile("prof-existing")
            .unwrap()
            .model_overrides,
        expected_cfg
    );

    // 2. 非法窗口值必须被拒绝且不改写磁盘。
    for bad_window in [1_023u64, 10_000_001u64] {
        let bad = BTreeMap::from([(
            "custom-llm".to_owned(),
            ModelOverrideDto {
                context_window: Some(bad_window),
                ..ModelOverrideDto::default()
            },
        )]);
        let err = runtime
            .save_provider_profile(build_openai_override_save_input(
                "prof-existing",
                "新名称",
                None,
                Some("custom-llm"),
                bad,
            ))
            .await
            .expect_err("越界窗口覆写应被拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
    }
    assert_eq!(
        crate::load_provider_store_or_default(&providers_path)
            .find_profile("prof-existing")
            .unwrap()
            .model_overrides,
        expected_cfg
    );

    // 3. 更新为仅改窗口覆写时仍继承目录定价，新建另一 Profile 不影响既有覆写。
    let updated_entry = ModelOverrideDto {
        context_window: Some(256_000),
        ..ModelOverrideDto::default()
    };
    let updated_dto = BTreeMap::from([("gpt-5".to_owned(), updated_entry.clone())]);
    let updated_cfg = BTreeMap::from([(
        "gpt-5".to_owned(),
        ModelOverrideConfig::from(&updated_entry),
    )]);
    let updated_status = runtime
        .save_provider_profile(build_openai_override_save_input(
            "prof-existing",
            "新名称",
            Some("sk-updated-key"),
            Some("gpt-5"),
            updated_dto.clone(),
        ))
        .await
        .expect("更新 modelOverrides 应成功");
    let updated_profile = updated_status
        .profiles
        .iter()
        .find(|p| p.id == "prof-existing")
        .unwrap();
    assert_eq!(updated_profile.model_overrides, updated_dto);
    assert_eq!(
        updated_profile.resolved_models["gpt-5"].context_window,
        256_000
    );
    assert!(updated_profile.resolved_models["gpt-5"].pricing.is_some());

    runtime
        .save_provider_profile(build_openai_override_save_input(
            "prof-new",
            "新建配置",
            Some("sk-new-key"),
            None,
            BTreeMap::new(),
        ))
        .await
        .expect("新建 Profile 应成功");
    let reloaded = crate::load_provider_store_or_default(&providers_path);
    assert_eq!(
        reloaded
            .find_profile("prof-existing")
            .unwrap()
            .model_overrides,
        updated_cfg
    );
    assert!(
        reloaded
            .find_profile("prof-new")
            .unwrap()
            .model_overrides
            .is_empty()
    );
}

#[test]
fn runtime_cost_calculator_precedence_free_cache_tiers_and_unpriced() {
    use std::collections::BTreeMap;

    use agent_core::{CostCalculator, TokenUsage};

    use super::super::cost_support::RuntimeCostCalculator;
    use crate::model_catalog::{calculate_step_cost_micro_usd, embedded_catalog};
    use crate::model_overrides::{FlatModelPricingConfig, ModelOverrideConfig};

    let (catalog_model, catalog_spec) = embedded_catalog()
        .catalog()
        .presets
        .get("anthropic")
        .expect("anthropic 目录存在")
        .iter()
        .find(|(_, spec)| spec.pricing.is_some())
        .expect("anthropic 目录至少含 1 个带定价模型");
    let catalog_pricing = catalog_spec.pricing.as_ref().unwrap();

    let mut overrides = BTreeMap::new();
    overrides.insert(
        "custom-alias".to_owned(),
        ModelOverrideConfig {
            context_window: None,
            max_output_tokens: None,
            pricing: Some(FlatModelPricingConfig {
                input_per_million: 10.0,
                output_per_million: 20.0,
                cache_read_per_million: Some(1.0),
                cache_write_per_million: Some(5.0),
            }),
        },
    );
    overrides.insert(
        "eff-only".to_owned(),
        ModelOverrideConfig {
            context_window: None,
            max_output_tokens: None,
            pricing: Some(FlatModelPricingConfig {
                input_per_million: 2.0,
                output_per_million: 4.0,
                cache_read_per_million: None,
                cache_write_per_million: None,
            }),
        },
    );
    overrides.insert(
        "free-tier-model".to_owned(),
        ModelOverrideConfig {
            context_window: None,
            max_output_tokens: None,
            pricing: Some(FlatModelPricingConfig {
                input_per_million: 0.0,
                output_per_million: 0.0,
                cache_read_per_million: None,
                cache_write_per_million: None,
            }),
        },
    );
    overrides.insert(
        catalog_model.clone(),
        ModelOverrideConfig {
            context_window: Some(128_000),
            max_output_tokens: None,
            pricing: None,
        },
    );

    let calc = RuntimeCostCalculator::new(overrides);

    // 1. L1 request_model 覆写（custom-alias）即使上游返回目录中存在的真实模型，仍优先取 L1 定价；
    //    且 input_tokens 已含 cache_read + cache_creation：
    //    uncached = 1000 - 400 - 100 = 500; cost = 500*10 + 400*1 + 100*5 + 50*20 = 6900
    let usage_with_cache = TokenUsage {
        input_tokens: 1_000,
        output_tokens: 50,
        cache_read_tokens: Some(400),
        cache_creation_tokens: Some(100),
        reasoning_tokens: Some(10),
        total_tokens: Some(1_050),
    };
    assert_eq!(
        calc.calculate_cost_micro_usd("custom-alias", Some(catalog_model), &usage_with_cache),
        Some(6_900)
    );

    // 2. effective_model 自身有 L1 定价时优先于 request_model L1/目录（如 before_model/上游路由到 eff-only）
    assert_eq!(
        calc.calculate_cost_micro_usd(
            "custom-alias",
            Some("eff-only"),
            &TokenUsage {
                input_tokens: 100,
                output_tokens: 50,
                ..TokenUsage::default()
            }
        ),
        Some(400)
    );

    // 3. 免费 $0 模型返回 Some(0)，严格区分于未知模型的 None
    assert_eq!(
        calc.calculate_cost_micro_usd("free-tier-model", None, &usage_with_cache),
        Some(0)
    );
    assert_eq!(
        calc.calculate_cost_micro_usd("unknown-no-catalog-model", Some("  "), &usage_with_cache),
        None
    );

    // 4. 仅覆写 context_window 的 L1（pricing=None）继续沿用目录 L2/L3 单价，并与 calculate_step_cost_micro_usd 精确一致
    let expected_catalog = calculate_step_cost_micro_usd(catalog_pricing, &usage_with_cache);
    assert!(expected_catalog.is_some());
    assert_eq!(
        calc.calculate_cost_micro_usd(catalog_model, Some(catalog_model), &usage_with_cache),
        expected_catalog
    );

    // 5. 纯目录回退（无 L1 定价覆写）：
    // (a) request_model 命中目录且 effective_model 为未入目录内部部署名时，回退 request_model 目录单价
    // (b) request_model 为未配置覆写的新别名且 effective_model 命中目录时，命中 effective_model 目录单价
    let calc_no_override = RuntimeCostCalculator::new(BTreeMap::new());
    assert_eq!(
        calc_no_override.calculate_cost_micro_usd(
            catalog_model,
            Some("internal-deploy-unknown"),
            &usage_with_cache,
        ),
        expected_catalog
    );
    assert_eq!(
        calc_no_override.calculate_cost_micro_usd(
            "unconfigured-alias",
            Some(catalog_model),
            &usage_with_cache,
        ),
        expected_catalog
    );
}

#[test]
fn session_projection_compaction_only_cost_summary_and_unpriced_compactions() {
    use agent_core::{CompactionDetails, CompactionRecord, CompactionTriggerKind, TokenUsage};

    use crate::dto::SessionCostSummaryDto;
    use crate::session_projection::project_session_detail_with_context;

    let session = SessionRecord {
        id: "s-cmp-proj".into(),
        title: "仅压缩计费投影".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        approval_mode: agent_core::ApprovalMode::default(),
        preset_id: None,
        created_at_ms: 1_000,
        updated_at_ms: 2_000,
    };
    let mk_cmp = |id: &str, cost: Option<u64>, with_usage: bool| CompactionRecord {
        id: id.into(),
        session_id: "s-cmp-proj".into(),
        anchor_turn_seq: 0,
        source_max_seq: 1,
        first_kept_seq: 2,
        summary_text: "摘要".into(),
        details: CompactionDetails {
            trigger_kind: CompactionTriggerKind::Manual,
            model: Some("claude-sonnet-4-5".into()),
            tokens_before: 10_000,
            tokens_after: 2_000,
            usage: with_usage.then_some(TokenUsage {
                input_tokens: 100,
                output_tokens: 20,
                ..TokenUsage::default()
            }),
            cost_micro_usd: cost,
            read_files: Vec::new(),
            modified_files: Vec::new(),
            focus_prompt: None,
            active_skill_ids: Vec::new(),
        },
        created_at_ms: 1_500,
    };

    // 1. 无步骤，仅 1 条压缩带收费（550）：必须输出 costSummary（pricedSteps=0, pricedCompactions=1）与 session.costMicroUsd
    let detail_paid = project_session_detail_with_context(
        session.clone(),
        &[],
        &[],
        &[],
        std::slice::from_ref(&mk_cmp("c-paid", Some(550), true)),
        None,
        false,
    );
    assert_eq!(detail_paid.session.cost_micro_usd, Some(550));
    assert_eq!(
        detail_paid.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 550,
            priced_steps: 0,
            unpriced_steps: 0,
            priced_compactions: 1,
            unpriced_compactions: 0,
        })
    );

    // 2. 仅 1 条 $0 免费压缩：保留 Some(0)，不退化为 None
    let detail_free = project_session_detail_with_context(
        session.clone(),
        &[],
        &[],
        &[],
        std::slice::from_ref(&mk_cmp("c-free", Some(0), true)),
        None,
        false,
    );
    assert_eq!(detail_free.session.cost_micro_usd, Some(0));
    assert_eq!(
        detail_free.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 0,
            priced_steps: 0,
            unpriced_steps: 0,
            priced_compactions: 1,
            unpriced_compactions: 0,
        })
    );

    // 3. 混合已定价压缩 + usage=Some 无费用压缩（计入 unpriced_compactions） + usage=None 非模型压缩（不计入）
    let detail_mixed = project_session_detail_with_context(
        session.clone(),
        &[],
        &[],
        &[],
        &[
            mk_cmp("c-paid", Some(550), true),
            mk_cmp("c-unpriced-model", None, true),
            mk_cmp("c-non-model", None, false),
        ],
        None,
        false,
    );
    assert_eq!(detail_mixed.session.cost_micro_usd, Some(550));
    assert_eq!(
        detail_mixed.cost_summary,
        Some(SessionCostSummaryDto {
            total_micro_usd: 550,
            priced_steps: 0,
            unpriced_steps: 0,
            priced_compactions: 1,
            unpriced_compactions: 1,
        })
    );

    // 4. 全未定价压缩（即使含 usage=Some）无任何已定价记录时，仍返回 None
    let detail_unpriced_only = project_session_detail_with_context(
        session,
        &[],
        &[],
        &[],
        std::slice::from_ref(&mk_cmp("c-only-unpriced", None, true)),
        None,
        false,
    );
    assert_eq!(detail_unpriced_only.session.cost_micro_usd, None);
    assert_eq!(detail_unpriced_only.cost_summary, None);
}

#[derive(Default)]
struct FaultyCredentials {
    entries: std::sync::Mutex<std::collections::HashMap<String, SecretString>>,
    fail_get: std::sync::Mutex<bool>,
    fail_set: std::sync::Mutex<bool>,
    fail_delete: std::sync::Mutex<bool>,
}

impl CredentialStore for FaultyCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<Option<SecretString>, agent_core::CoreError>> {
        if *self.fail_get.lock().expect("锁中毒") {
            return Box::pin(async {
                Err(agent_core::CoreError::Credential {
                    message: "模拟钥匙串读取失败".into(),
                })
            });
        }
        let val = self.entries.lock().expect("锁中毒").get(key).cloned();
        Box::pin(async move { Ok(val) })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        if *self.fail_set.lock().expect("锁中毒") {
            return Box::pin(async {
                Err(agent_core::CoreError::Credential {
                    message: "模拟钥匙串写入失败".into(),
                })
            });
        }
        self.entries
            .lock()
            .expect("锁中毒")
            .insert(key.to_owned(), secret);
        Box::pin(async { Ok(()) })
    }

    fn delete_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> agent_core::BoxFuture<'a, Result<(), agent_core::CoreError>> {
        if *self.fail_delete.lock().expect("锁中毒") {
            return Box::pin(async {
                Err(agent_core::CoreError::Credential {
                    message: "模拟钥匙串删除失败".into(),
                })
            });
        }
        self.entries.lock().expect("锁中毒").remove(key);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn save_provider_profile_credential_failures_rollback_and_status_degrades_gracefully() {
    let dir = TempTestDir::new("cred-rollback-degrade");
    let providers_path = dir.path().join(crate::PROVIDERS_CONFIG_FILENAME);
    let cred_key = crate::provider_config::profile_credential_key("p1");
    let creds = Arc::new(FaultyCredentials::default());
    let runtime = build_test_runtime(&dir, Arc::clone(&creds) as Arc<dyn CredentialStore>);

    runtime
        .save_provider_profile(build_openai_override_save_input(
            "p1",
            "初始配置",
            Some("sk-first"),
            Some("gpt-5"),
            Default::default(),
        ))
        .await
        .expect("初次保存配置应成功");

    // 1. set_secret 失败：返回 CREDENTIAL_ERROR，且磁盘/内存状态与原密钥保持不变。
    *creds.fail_set.lock().unwrap() = true;
    let err = runtime
        .save_provider_profile(build_openai_override_save_input(
            "p1",
            "不应落盘的新名字",
            Some("sk-second"),
            Some("gpt-5"),
            Default::default(),
        ))
        .await
        .expect_err("set_secret 失败必须阻断写盘");
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert_eq!(
        crate::load_provider_store_or_default(&providers_path)
            .find_profile("p1")
            .unwrap()
            .name,
        "初始配置"
    );
    assert_eq!(
        creds
            .entries
            .lock()
            .unwrap()
            .get(&cred_key)
            .map(|s| s.expose()),
        Some("sk-first")
    );
    *creds.fail_set.lock().unwrap() = false;

    // 2. clear_api_key=true 但 delete_secret 失败：绝不清除原凭据或改盘；恢复后可成功清除。
    *creds.fail_delete.lock().unwrap() = true;
    let mut clear_input = build_openai_override_save_input(
        "p1",
        "等待清空密钥",
        None,
        Some("gpt-5"),
        Default::default(),
    );
    clear_input.clear_api_key = true;
    let err = runtime
        .save_provider_profile(clear_input.clone())
        .await
        .expect_err("delete_secret 失败时绝不得改写配置");
    assert_eq!(err.code, IpcErrorCode::CredentialError);
    assert_eq!(
        crate::load_provider_store_or_default(&providers_path)
            .find_profile("p1")
            .unwrap()
            .name,
        "初始配置"
    );

    *creds.fail_delete.lock().unwrap() = false;
    let cleared = runtime
        .save_provider_profile(clear_input)
        .await
        .expect("恢复 delete_secret 后 clearApiKey 应成功");
    assert!(
        !cleared
            .profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .api_key_configured
    );

    // 3. 重新写入有效密钥后，读取报错或读到纯空白密钥时 status 静默降级为 apiKeyConfigured=false。
    runtime
        .save_provider_profile(build_openai_override_save_input(
            "p1",
            "恢复密钥",
            Some("sk-live"),
            Some("gpt-5"),
            Default::default(),
        ))
        .await
        .expect("恢复有效密钥失败");
    *creds.fail_get.lock().unwrap() = true;
    let degraded = runtime.get_runtime_status().await;
    assert!(
        !degraded
            .profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .api_key_configured,
        "钥匙串读取失败时 status 应静默降级为未配置而非 panic"
    );
    *creds.fail_get.lock().unwrap() = false;
    creds
        .entries
        .lock()
        .unwrap()
        .insert(cred_key, SecretString::new("  \t\n "));
    let blank_status = runtime.get_runtime_status().await;
    assert!(
        !blank_status
            .profiles
            .iter()
            .find(|p| p.id == "p1")
            .unwrap()
            .api_key_configured,
        "纯空白密钥在状态DTO中不得误报为已配置"
    );
}

#[tokio::test]
async fn single_secret_credential_store_and_verified_load_paths() {
    use super::super::context_support::SingleSecretCredentialStore;

    let isolated =
        SingleSecretCredentialStore::new("profile:p1".into(), SecretString::new("sk-iso-999"));
    let dbg = format!("{isolated:?}");
    assert!(dbg.contains("profile:p1"), "{dbg}");
    assert!(dbg.contains("[REDACTED]"), "{dbg}");
    assert!(!dbg.contains("sk-iso-999"), "{dbg}");
    assert_eq!(
        isolated
            .get_secret("profile:p1")
            .await
            .unwrap()
            .unwrap()
            .expose(),
        "sk-iso-999"
    );
    assert_eq!(isolated.get_secret("profile:other").await.unwrap(), None);
    assert!(matches!(
        isolated.set_secret("profile:p1", "sk-x".into()).await,
        Err(agent_core::CoreError::Credential { .. })
    ));
    assert!(matches!(
        isolated.delete_secret("profile:p1").await,
        Err(agent_core::CoreError::Credential { .. })
    ));

    let dir = TempTestDir::new("verified-load-creds");
    let cred_key = crate::provider_config::profile_credential_key("p1");
    let creds = Arc::new(FaultyCredentials::default());
    let runtime = build_test_runtime(&dir, Arc::clone(&creds) as Arc<dyn CredentialStore>);
    runtime
        .save_provider_profile(build_openai_override_save_input(
            "p1",
            "校验配置",
            Some("sk-verified-1"),
            Some("gpt-5"),
            Default::default(),
        ))
        .await
        .expect("保存配置失败");
    let conn =
        crate::load_provider_store_or_default(&dir.path().join(crate::PROVIDERS_CONFIG_FILENAME))
            .find_profile("p1")
            .unwrap()
            .resolve()
            .unwrap();

    // 1. 正常密钥返回隔离 SingleSecretCredentialStore
    let loaded = runtime
        .load_verified_profile_credentials("p1", "校验配置", &cred_key, &conn, "conflict")
        .await
        .expect("有效密钥应返回隔离凭据存储");
    assert_eq!(
        loaded
            .get_secret(&cred_key)
            .await
            .unwrap()
            .unwrap()
            .expose(),
        "sk-verified-1"
    );
    assert_eq!(loaded.get_secret("other").await.unwrap(), None);

    // 2. 钥匙串错误透传为 CREDENTIAL_ERROR
    *creds.fail_get.lock().unwrap() = true;
    let cred_err = runtime
        .load_verified_profile_credentials("p1", "校验配置", &cred_key, &conn, "conflict")
        .await
        .err()
        .expect("读取故障应返回 CREDENTIAL_ERROR");
    assert_eq!(cred_err.code, IpcErrorCode::CredentialError);
    *creds.fail_get.lock().unwrap() = false;

    // 3. 空白密钥与缺失条目均返回 MISSING_API_KEY
    creds
        .entries
        .lock()
        .unwrap()
        .insert(cred_key.clone(), SecretString::new("   "));
    let blank_err = runtime
        .load_verified_profile_credentials("p1", "校验配置", &cred_key, &conn, "conflict")
        .await
        .err()
        .expect("纯空白密钥应视为缺失");
    assert_eq!(blank_err.code, IpcErrorCode::MissingApiKey);

    creds.entries.lock().unwrap().remove(&cred_key);
    let missing_err = runtime
        .load_verified_profile_credentials("p1", "校验配置", &cred_key, &conn, "conflict")
        .await
        .err()
        .expect("空条目应返回 MISSING_API_KEY");
    assert_eq!(missing_err.code, IpcErrorCode::MissingApiKey);
}

#[tokio::test]
async fn runtime_http_client_modes_and_tokio_retry_sleeper_wiring() {
    use std::time::{Duration, Instant};

    use agent_core::RetrySleeper;

    use super::super::state::TokioRetrySleeper;

    let dir_factory = TempTestDir::new("http-factory");
    let creds_factory = Arc::new(MapCredentials::default());
    let factory_runtime = crate::ChatRuntime::new(dir_factory.path().to_path_buf(), creds_factory)
        .expect("构造生产运行时失败");
    assert!(
        factory_runtime
            .orchestrator
            .http_client()
            .is_reconstructible(),
        "ChatRuntime::new 必须使用工厂重建模式 ResettableHttpClient"
    );
    factory_runtime.orchestrator.http_client().reset();
    assert_eq!(
        factory_runtime.orchestrator.http_client().reset_count(),
        1,
        "工厂模式 reset 应递增重建计数"
    );

    let dir_fixed = TempTestDir::new("http-fixed");
    let creds_fixed = Arc::new(MapCredentials::default());
    let fixed_runtime = build_test_runtime(&dir_fixed, creds_fixed);
    assert!(
        !fixed_runtime
            .orchestrator
            .http_client()
            .is_reconstructible(),
        "ChatRuntime::with_components 必须以 from_fixed_client 保护定制客户端"
    );
    fixed_runtime.orchestrator.http_client().reset();
    assert_eq!(
        fixed_runtime.orchestrator.http_client().reset_count(),
        0,
        "固定客户端模式 reset 不得重建覆写定制客户端"
    );

    // 验证 TokioRetrySleeper 真实异步休眠且可取消
    let sleeper = TokioRetrySleeper;
    let started = Instant::now();
    sleeper.sleep(Duration::from_millis(20)).await;
    assert!(
        started.elapsed() >= Duration::from_millis(10),
        "TokioRetrySleeper 应真实执行异步休眠"
    );
}
