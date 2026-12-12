//! 协议认证模式与 OpenAI Chat 系统提示词角色转换辅助。

use provider_anthropic::AuthMode;
use provider_openai_chat::SystemRole;
use runtime_config::OpenAiChatSystemRole;
use runtime_dto::AuthModeDto;

#[must_use]
pub(crate) const fn auth_mode_from_dto(value: AuthModeDto) -> AuthMode {
    match value {
        AuthModeDto::ApiKey => AuthMode::ApiKey,
        AuthModeDto::Bearer => AuthMode::Bearer,
    }
}

#[must_use]
pub(crate) const fn system_role_from_config(value: OpenAiChatSystemRole) -> SystemRole {
    match value {
        OpenAiChatSystemRole::Developer => SystemRole::Developer,
        OpenAiChatSystemRole::System => SystemRole::System,
    }
}
