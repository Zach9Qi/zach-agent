//! 非敏感连接配置管理与原子落盘（`connection.json`）。
//!
//! 约束：本模块结构体与落盘 JSON 严禁包含任何 API 密钥或凭据字段；
//! 写入时先确保父目录存在，并在同一父目录创建临时文件刷盘后 `rename` 原子替换。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use provider_anthropic::AnthropicConfig;
use serde::{Deserialize, Serialize};

use crate::dto::{AuthModeDto, IpcError};

/// 默认模型提供方标识。
pub const DEFAULT_PROVIDER: &str = "anthropic";

/// 默认模型名称。
pub const DEFAULT_MODEL: &str = "claude-sonnet-4-5";

/// 非敏感连接配置文件名（存放于 `app_config_dir` 下）。
pub const CONNECTION_CONFIG_FILENAME: &str = "connection.json";

/// 落盘至 `connection.json` 的非敏感连接配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConnectionConfig {
    pub provider: String,
    pub model: String,
    pub base_url: String,
    pub auth_mode: AuthModeDto,
}

impl Default for ConnectionConfig {
    fn default() -> Self {
        let anthropic = AnthropicConfig::default();
        Self {
            provider: anthropic.provider_id,
            model: DEFAULT_MODEL.to_owned(),
            base_url: anthropic.base_url,
            auth_mode: AuthModeDto::from(anthropic.auth_mode),
        }
    }
}

impl ConnectionConfig {
    /// 基于当前非敏感配置快照构造 `AnthropicConfig`。
    #[must_use]
    pub fn to_anthropic_config(&self) -> AnthropicConfig {
        AnthropicConfig {
            provider_id: self.provider.clone(),
            base_url: self.base_url.clone(),
            credential_key: DEFAULT_PROVIDER.to_owned(),
            auth_mode: self.auth_mode.into(),
            ..AnthropicConfig::default()
        }
    }
}

/// 校验并归一化模型名称（去除首尾空白，拒绝空串与控制字符）。
pub fn validate_model(raw: &str) -> Result<String, IpcError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("模型名称不能为空"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("模型名称不能包含控制字符"));
    }
    Ok(trimmed.to_owned())
}

/// 校验并归一化 `baseUrl`：仅允许 `http://` 或 `https://`，须含有效 host，严禁内嵌凭据段与查询/片段。
pub fn validate_base_url(raw: &str) -> Result<String, IpcError> {
    if raw.chars().any(char::is_control) {
        return Err(IpcError::invalid_input("Base URL 不能包含控制字符"));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(IpcError::invalid_input("Base URL 不能为空"));
    }
    if trimmed.contains('\\') {
        return Err(IpcError::invalid_input("Base URL 不能包含反斜杠"));
    }
    // 显式校验 `scheme://authority` 形态：WHATWG `Url::parse` 会静默接受 `https:host`、
    // 折叠 `https:///v1` 为 host=`v1`，并把 `https://@host` 规范为空用户名，必须先拦住。
    let Some((_, after_scheme)) = trimmed.split_once("://") else {
        return Err(IpcError::invalid_input(
            "Base URL 仅允许使用 http:// 或 https:// 协议",
        ));
    };
    if after_scheme.starts_with('/') || after_scheme.starts_with('\\') {
        return Err(IpcError::invalid_input("Base URL 必须包含有效主机名"));
    }
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    if authority.trim().is_empty() {
        return Err(IpcError::invalid_input("Base URL 必须包含有效主机名"));
    }
    if authority.contains('@') {
        return Err(IpcError::invalid_input(
            "Base URL 不允许内嵌 user:pass@ 凭据信息",
        ));
    }

    let parsed =
        tauri::Url::parse(trimmed).map_err(|_| IpcError::invalid_input("Base URL 格式不合法"))?;

    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(IpcError::invalid_input(
            "Base URL 仅允许使用 http:// 或 https:// 协议",
        ));
    }
    if !parsed.has_host() || parsed.host_str().is_none_or(|h| h.trim().is_empty()) {
        return Err(IpcError::invalid_input("Base URL 必须包含有效主机名"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(IpcError::invalid_input(
            "Base URL 不允许内嵌 user:pass@ 凭据信息",
        ));
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(IpcError::invalid_input("Base URL 不能包含查询参数或片段"));
    }

    Ok(trimmed.trim_end_matches('/').to_owned())
}

/// 校验完整连接配置并返回归一化副本。
pub fn validate_connection_config(config: &ConnectionConfig) -> Result<ConnectionConfig, IpcError> {
    if config.provider != DEFAULT_PROVIDER {
        return Err(IpcError::invalid_input(format!(
            "当前仅支持 `{DEFAULT_PROVIDER}` 提供方"
        )));
    }
    let model = validate_model(&config.model)?;
    let base_url = validate_base_url(&config.base_url)?;
    Ok(ConnectionConfig {
        provider: DEFAULT_PROVIDER.to_owned(),
        model,
        base_url,
        auth_mode: config.auth_mode,
    })
}

/// 从磁盘加载 `connection.json`；文件不存在、损坏或不符合校验规则时回退到默认值。
#[must_use]
pub fn load_connection_config_or_default(path: &Path) -> ConnectionConfig {
    let Ok(text) = fs::read_to_string(path) else {
        return ConnectionConfig::default();
    };
    let Ok(parsed) = serde_json::from_str::<ConnectionConfig>(&text) else {
        return ConnectionConfig::default();
    };
    validate_connection_config(&parsed).unwrap_or_default()
}

/// 在目标文件同一父目录下写临时文件、刷盘后 `rename` 原子替换 `connection.json`。
pub fn save_connection_config_atomic(
    path: &Path,
    config: &ConnectionConfig,
) -> Result<(), IpcError> {
    let validated = validate_connection_config(config)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|err| {
        IpcError::storage_error(format!("创建配置目录 `{}` 失败：{err}", parent.display()))
    })?;

    let payload = serde_json::to_vec_pretty(&validated)
        .map_err(|err| IpcError::internal_error(format!("序列化连接配置失败：{err}")))?;

    let (tmp_path, mut tmp_file) = create_unique_temp_file(parent)?;
    let write_res = (|| -> std::io::Result<()> {
        tmp_file.write_all(&payload)?;
        tmp_file.write_all(b"\n")?;
        tmp_file.sync_all()?;
        Ok(())
    })();
    // Windows 上 rename 目标前必须先关闭临时文件句柄，否则会触发共享冲突。
    drop(tmp_file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(IpcError::storage_error(format!(
            "写入连接配置临时文件失败：{err}"
        )));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(IpcError::storage_error(format!(
            "原子替换连接配置文件失败：{err}"
        )));
    }
    Ok(())
}

fn create_unique_temp_file(parent: &Path) -> Result<(PathBuf, fs::File), IpcError> {
    static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..64 {
        let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{CONNECTION_CONFIG_FILENAME}.tmp.{pid}.{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(IpcError::storage_error(format!(
                    "创建连接配置临时文件失败：{err}"
                )));
            }
        }
    }
    Err(IpcError::storage_error("创建连接配置临时文件重试次数超限"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_validation_accepts_http_https_and_strips_trailing_slash() {
        assert_eq!(
            validate_base_url("https://api.anthropic.com").unwrap(),
            "https://api.anthropic.com"
        );
        assert_eq!(
            validate_base_url("http://127.0.0.1:8080/").unwrap(),
            "http://127.0.0.1:8080"
        );
        assert_eq!(
            validate_base_url("  https://gw.example.com/v1/  ").unwrap(),
            "https://gw.example.com/v1"
        );
    }

    #[test]
    fn base_url_validation_rejects_disallowed_schemes_empty_host_and_userinfo() {
        for bad in [
            "",
            "   ",
            "file:///etc/passwd",
            "ftp://example.com",
            "javascript:alert(1)",
            "http://",
            "https:///v1",
            "https://user:pass@api.example.com",
            "https://user@api.example.com",
            "https://:pass@api.example.com",
            "https://@api.example.com",
            "https://api.example.com?key=1",
            "https://api.example.com#frag",
            "https://api.example.com/v1\n/extra",
            "https://api\t.example.com",
            "https://api.example.com/v1\r",
            "https://api.example.com\\path",
        ] {
            let err = validate_base_url(bad).expect_err(&format!("应拒绝 {bad:?}"));
            assert_eq!(err.code, crate::dto::IpcErrorCode::InvalidInput);
        }
    }

    #[test]
    fn atomic_save_creates_parent_and_replaces_existing_file_without_tmp_leftover() {
        let dir =
            std::env::temp_dir().join(format!("zach-agent-config-unit-{}", std::process::id()));
        let path = dir.join("deep").join("connection.json");
        let _ = fs::remove_dir_all(&dir);

        let first = ConnectionConfig {
            model: "claude-sonnet-4-5".into(),
            base_url: "https://api.anthropic.com".into(),
            auth_mode: AuthModeDto::ApiKey,
            ..ConnectionConfig::default()
        };
        save_connection_config_atomic(&path, &first).unwrap();
        assert_eq!(load_connection_config_or_default(&path), first);

        let second = ConnectionConfig {
            model: "claude-opus-4-1".into(),
            base_url: "https://gateway.example.com".into(),
            auth_mode: AuthModeDto::Bearer,
            ..ConnectionConfig::default()
        };
        save_connection_config_atomic(&path, &second).unwrap();
        assert_eq!(load_connection_config_or_default(&path), second);

        let names: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["connection.json"]);
        let _ = fs::remove_dir_all(&dir);
    }
}
