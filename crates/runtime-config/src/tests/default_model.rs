use std::collections::BTreeMap;
use std::fs;

use runtime_dto::{DefaultModelModeDto, IpcErrorCode, ProviderPresetIdDto};
use serde_json::json;

use crate::default_model::{
    apply_default_model_to_store, reconcile_store_after_profiles_change, resolve_default_model,
};
use crate::model_refs::ModelRefConfig;
use crate::provider_config::{
    ProviderProfileConfig, ProviderStoreConfig, load_provider_store_or_default,
    save_provider_store_atomic, validate_provider_store_config,
};

fn make_profile(id: &str, synced: &[&str], custom: &[&str]) -> ProviderProfileConfig {
    ProviderProfileConfig {
        id: id.into(),
        name: id.into(),
        preset: ProviderPresetIdDto::Anthropic,
        custom: None,
        max_output_tokens: None,
        synced_models: synced.iter().map(|s| (*s).to_owned()).collect(),
        custom_models: custom.iter().map(|s| (*s).to_owned()).collect(),
        model_overrides: BTreeMap::new(),
    }
}

#[test]
fn validates_default_model_invariants_and_sanitizes_invalid_manual_on_load() {
    let dir = std::env::temp_dir().join(format!(
        "zach-agent-default-model-cfg-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("providers.json");

    let p1 = make_profile("p1", &["m1", "m2"], &[]);
    let p2 = make_profile("p2", &["m3"], &[]);

    // recent 模式禁止附带 defaultModel。
    let bad_recent = ProviderStoreConfig {
        default_model_mode: DefaultModelModeDto::Recent,
        default_model: Some(ModelRefConfig {
            profile_id: "p1".into(),
            model: "m1".into(),
        }),
        profiles: vec![p1.clone()],
        ..Default::default()
    };
    assert_eq!(
        validate_provider_store_config(&bad_recent)
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    // manual 模式悬空目标在写校验期拒绝，但 manual + None（已失效态）允许落盘。
    let bad_manual = ProviderStoreConfig {
        default_model_mode: DefaultModelModeDto::Manual,
        default_model: Some(ModelRefConfig {
            profile_id: "p1".into(),
            model: "gone".into(),
        }),
        profiles: vec![p1.clone()],
        ..Default::default()
    };
    assert_eq!(
        validate_provider_store_config(&bad_manual)
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );

    let invalidated_manual = ProviderStoreConfig {
        active_profile_id: None,
        active_model: None,
        default_model_mode: DefaultModelModeDto::Manual,
        default_model: None,
        profiles: vec![p1.clone()],
        ..Default::default()
    };
    save_provider_store_atomic(&path, &invalidated_manual).unwrap();
    assert_eq!(load_provider_store_or_default(&path), invalidated_manual);

    // 加载期清洗：manual 目标缺失或为空时仅清空 defaultModel / active，保留有效 profiles。
    for raw in [
        json!({
            "activeProfileId": "gone",
            "activeModel": "m-gone",
            "defaultModelMode": "manual",
            "defaultModel": { "profileId": "gone", "model": "m-gone" },
            "profiles": [p1, p2]
        }),
        json!({
            "activeProfileId": "p1",
            "activeModel": "m1",
            "defaultModelMode": "manual",
            "defaultModel": null,
            "profiles": [p1, p2]
        }),
        json!({
            "activeProfileId": "p2",
            "activeModel": "m3",
            "defaultModelMode": "manual",
            "defaultModel": { "profileId": "p1", "model": "removed-model" },
            "profiles": [p1, p2]
        }),
    ] {
        fs::write(&path, raw.to_string()).unwrap();
        let loaded = load_provider_store_or_default(&path);
        assert_eq!(loaded.default_model_mode, DefaultModelModeDto::Manual);
        assert_eq!(loaded.default_model, None);
        assert_eq!(loaded.active_profile_id, None);
        assert_eq!(loaded.active_model, None);
        assert_eq!(loaded.profiles.len(), 2, "有效 profiles 必须保留：{raw}");
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn resolve_apply_and_reconcile_follow_recent_and_manual_policies() {
    let p1 = make_profile("p1", &["m1", "m2"], &[]);
    let p2 = make_profile("p2", &["m3"], &[]);

    // 1. recent 优先取 recent_models[0]，无记录回落活跃模型，再回落首个可用模型。
    let mut store = ProviderStoreConfig {
        active_profile_id: Some("p1".into()),
        active_model: Some("m1".into()),
        default_model_mode: DefaultModelModeDto::Recent,
        default_model: None,
        recent_models: vec![ModelRefConfig {
            profile_id: "p2".into(),
            model: "m3".into(),
        }],
        profiles: vec![p1.clone(), p2.clone()],
        ..Default::default()
    };
    assert_eq!(
        resolve_default_model(&store),
        (Some("p2".into()), Some("m3".into()))
    );
    assert!(apply_default_model_to_store(&mut store));
    assert!(
        !apply_default_model_to_store(&mut store),
        "无变更返回 false"
    );

    // 2. manual 失效后恒返回 (None, None)，禁止静默回退。
    let manual_invalid = ProviderStoreConfig {
        active_profile_id: Some("p2".into()),
        active_model: Some("m3".into()),
        default_model_mode: DefaultModelModeDto::Manual,
        default_model: None,
        recent_models: vec![ModelRefConfig {
            profile_id: "p2".into(),
            model: "m3".into(),
        }],
        profiles: vec![p1.clone(), p2.clone()],
        ..Default::default()
    };
    assert_eq!(resolve_default_model(&manual_invalid), (None, None));

    // 3. reconcile：manual 目标被删除时清空 defaultModel 与活跃模型且不跳选 p2。
    let mut manual_store = ProviderStoreConfig {
        active_profile_id: Some("p2".into()),
        active_model: Some("m3".into()),
        default_model_mode: DefaultModelModeDto::Manual,
        default_model: Some(ModelRefConfig {
            profile_id: "p1".into(),
            model: "m1".into(),
        }),
        profiles: vec![p2.clone()],
        ..Default::default()
    };
    reconcile_store_after_profiles_change(&mut manual_store, None);
    assert_eq!(manual_store.default_model_mode, DefaultModelModeDto::Manual);
    assert_eq!(manual_store.default_model, None);
    assert_eq!(manual_store.active_profile_id, None);
    assert_eq!(manual_store.active_model, None);

    // 3b. reconcile：manual 默认模型仍有效、临时激活的另一模型被删除/移除时回落到指定默认模型；
    //     已失效态（default_model = None）下临时激活模型被删除时仍收敛为 (None, None) 不静默跳选。
    let mut manual_recover_store = ProviderStoreConfig {
        active_profile_id: Some("p2".into()),
        active_model: Some("m3".into()),
        default_model_mode: DefaultModelModeDto::Manual,
        default_model: Some(ModelRefConfig {
            profile_id: "p1".into(),
            model: "m1".into(),
        }),
        profiles: vec![p1.clone()],
        ..Default::default()
    };
    reconcile_store_after_profiles_change(&mut manual_recover_store, None);
    assert_eq!(
        manual_recover_store.default_model_mode,
        DefaultModelModeDto::Manual
    );
    assert_eq!(
        manual_recover_store.default_model,
        Some(ModelRefConfig {
            profile_id: "p1".into(),
            model: "m1".into(),
        })
    );
    assert_eq!(
        manual_recover_store.active_profile_id.as_deref(),
        Some("p1")
    );
    assert_eq!(manual_recover_store.active_model.as_deref(), Some("m1"));

    let mut manual_invalidated_active_gone = ProviderStoreConfig {
        active_profile_id: Some("p2".into()),
        active_model: Some("m3".into()),
        default_model_mode: DefaultModelModeDto::Manual,
        default_model: None,
        profiles: vec![p1.clone()],
        ..Default::default()
    };
    reconcile_store_after_profiles_change(&mut manual_invalidated_active_gone, None);
    assert_eq!(manual_invalidated_active_gone.active_profile_id, None);
    assert_eq!(manual_invalidated_active_gone.active_model, None);

    // 4. reconcile：recent 模式下活跃模型消失时先收敛 recent_models 再取队首。
    let mut recent_store = ProviderStoreConfig {
        active_profile_id: Some("p1".into()),
        active_model: Some("m1".into()),
        default_model_mode: DefaultModelModeDto::Recent,
        recent_models: vec![
            ModelRefConfig {
                profile_id: "p1".into(),
                model: "m1".into(),
            },
            ModelRefConfig {
                profile_id: "p2".into(),
                model: "m3".into(),
            },
        ],
        profiles: vec![make_profile("p1", &["m2"], &[]), p2],
        ..Default::default()
    };
    reconcile_store_after_profiles_change(&mut recent_store, Some("p1"));
    assert_eq!(recent_store.active_profile_id.as_deref(), Some("p2"));
    assert_eq!(recent_store.active_model.as_deref(), Some("m3"));
}
