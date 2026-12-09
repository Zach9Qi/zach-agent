//! 受控终端 shell 探测查询与偏好保存（ADR-0022 第 1、2、5、7 节）。

use std::sync::Arc;

use tool_terminal::{
    ResolvedShell, ShellKind, ShellPreference, ShellProbe, list_shell_options, resolve_shell,
    resolve_shell_from_options,
};

use crate::dto::{
    IpcError, SetTerminalShellInput, TerminalShellOptionDto, TerminalShellPreferenceDto,
    TerminalShellsDto,
};
use crate::settings_config::{save_settings_config_atomic, validate_app_settings_config};

use super::ChatRuntime;

fn build_shells_dto_and_effective_kind(
    selected: Option<TerminalShellPreferenceDto>,
    probe: &(impl ShellProbe + ?Sized),
) -> (TerminalShellsDto, Option<ShellKind>) {
    let options = list_shell_options(probe);
    let pref = selected.map_or(ShellPreference::Auto, ShellPreference::from);
    let resolution = resolve_shell_from_options(pref, probe.is_windows(), &options);
    let effective_kind = resolution.resolved.as_ref().map(|r| r.kind);
    let dto = TerminalShellsDto {
        selected,
        effective: resolution
            .resolved
            .as_ref()
            .map(TerminalShellOptionDto::from_resolved),
        selected_unavailable: resolution.selected_unavailable,
        options: options
            .iter()
            .map(TerminalShellOptionDto::from_shell_option)
            .collect(),
    };
    (dto, effective_kind)
}

impl ChatRuntime {
    /// 重新探测当前平台候选 shell 并结合 `settings.json` 偏好返回当前生效结果（不缓存、不写盘，放入阻塞线程池执行避免阻塞主线程）。
    pub async fn get_terminal_shells(&self) -> Result<TerminalShellsDto, IpcError> {
        let selected = self.settings_snapshot().terminal_shell;
        let probe = Arc::clone(&self.shell_probe);
        tauri::async_runtime::spawn_blocking(move || {
            build_shells_dto_and_effective_kind(selected, probe.as_ref()).0
        })
        .await
        .map_err(|_| IpcError::internal_error("探测受控终端 shell 后台任务异常终止"))
    }

    /// 校验并原子保存受控终端 shell 偏好（`settings.json`）：
    /// - 不属于当前平台或当前未探测到的偏好返回 `INVALID_INPUT`，不写盘、不清会话规则；
    /// - `shell: null` 恢复自动总是允许；
    /// - 写盘成功且切换前后 `effective` 的 `ShellKind` 不同时调用 `SessionApprovalStore::clear_all()`。
    pub async fn set_terminal_shell(
        &self,
        input: SetTerminalShellInput,
    ) -> Result<TerminalShellsDto, IpcError> {
        let _write_guard = self.settings_write_lock.lock().await;

        let mut next_settings = self.settings_snapshot();
        let prev_pref = next_settings
            .terminal_shell
            .map_or(ShellPreference::Auto, ShellPreference::from);
        let probe_before = Arc::clone(&self.shell_probe);
        let (windows, options_before, prev_effective_kind) =
            tauri::async_runtime::spawn_blocking(move || {
                let windows = probe_before.is_windows();
                let options = list_shell_options(probe_before.as_ref());
                let prev_kind = resolve_shell_from_options(prev_pref, windows, &options)
                    .resolved
                    .map(|r| r.kind);
                (windows, options, prev_kind)
            })
            .await
            .map_err(|_| IpcError::internal_error("探测受控终端 shell 后台任务异常终止"))?;

        if let Some(selected_dto) = input.shell {
            let target_pref = ShellPreference::from(selected_dto);
            if !target_pref.is_for_platform(windows) {
                return Err(IpcError::invalid_input(format!(
                    "所选终端 shell「{}」不适用于当前操作系统",
                    selected_dto.display_name()
                )));
            }
            let available = target_pref.kind().is_some_and(|kind| {
                options_before
                    .iter()
                    .any(|opt| opt.kind == kind && opt.available)
            });
            if !available {
                return Err(IpcError::invalid_input(format!(
                    "当前系统未检测到可用的「{}」",
                    selected_dto.display_name()
                )));
            }
        }

        next_settings.terminal_shell = input.shell;
        let validated = validate_app_settings_config(&next_settings)?;

        let path = self.settings_path.clone();
        let for_disk = validated.clone();
        tauri::async_runtime::spawn_blocking(move || save_settings_config_atomic(&path, &for_disk))
            .await
            .map_err(|_| IpcError::internal_error("保存运行偏好配置后台任务异常终止"))??;

        {
            let mut guard = self
                .settings
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = validated;
        }

        let probe_after = Arc::clone(&self.shell_probe);
        let selected_after = input.shell;
        let (dto, next_effective_kind) = tauri::async_runtime::spawn_blocking(move || {
            build_shells_dto_and_effective_kind(selected_after, probe_after.as_ref())
        })
        .await
        .map_err(|_| IpcError::internal_error("探测受控终端 shell 后台任务异常终止"))?;

        if prev_effective_kind != next_effective_kind {
            self.session_approvals.clear_all();
        }
        Ok(dto)
    }

    /// 供每轮开始时按本轮偏好快照解析一次 shell（不可用时按自动回退，不改写 `settings.json`，放入阻塞线程池执行）。
    pub(super) async fn resolve_turn_shell_snapshot(
        &self,
        preference: Option<TerminalShellPreferenceDto>,
    ) -> Result<Option<ResolvedShell>, IpcError> {
        let pref = preference.map_or(ShellPreference::Auto, ShellPreference::from);
        let probe = Arc::clone(&self.shell_probe);
        tauri::async_runtime::spawn_blocking(move || resolve_shell(pref, probe.as_ref()).resolved)
            .await
            .map_err(|_| IpcError::internal_error("探测受控终端 shell 后台任务异常终止"))
    }
}
