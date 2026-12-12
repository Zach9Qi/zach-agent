//! 独立可构造的真 PTY 终端无头编排服务 [`TerminalOrchestrator`] 与 `ChatRuntime` 薄转发（ADR-0026 第 3～4 节、ADR-0029 第 1 节）。

mod forward;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::{Arc, Mutex};

use agent_core::{CancelSource, CancelToken, lock_unpoisoned};
use runtime_dto::{
    IpcError, TerminalAttachInput, TerminalCloseInput, TerminalCreateInput, TerminalResizeInput,
    TerminalSessionDto, TerminalShellPreferenceDto, TerminalSnapshotDto, TerminalWriteInput,
};
use terminal_pty::{
    CreateSessionOptions, HostShellProbe, MAX_INPUT_WRITE_BYTES, PtyManager, ResolvedShell,
    SanitizerConfig, ShellPreference, ShellProbe, resolve_shell,
};

use crate::dto_convert::{
    shell_preference_from_dto, terminal_session_to_dto, terminal_snapshot_to_dto,
};

use self::forward::{
    map_pty_error, resolve_create_cwd, run_attach_forwarder, run_registry_watcher,
    validate_terminal_id,
};
use super::{ChatRuntime, TerminalRegistrySink, TerminalStreamSink};

struct TerminalWatchCancellation {
    global: CancelSource,
    active_watcher: Option<CancelSource>,
}

impl TerminalWatchCancellation {
    fn new() -> Self {
        Self {
            global: CancelSource::new(),
            active_watcher: None,
        }
    }
}

/// 独立可构造的真 PTY 终端编排服务：收口 `ShellProbe`、`PtyManager` 与全局/单代 watcher 取消态。
///
/// 可脱离完整 [`ChatRuntime`] 独立构造复用（供测试、无头 CLI 或其他宿主按需注入 `ShellProbe` 与 `PtyManager`），
/// 并在 `Drop` 时自动回收全部活跃 PTY 会话与后台转发/监听任务。
pub struct TerminalOrchestrator {
    shell_probe: Arc<dyn ShellProbe>,
    pty: Arc<PtyManager>,
    watch_cancel: Mutex<TerminalWatchCancellation>,
}

impl Default for TerminalOrchestrator {
    fn default() -> Self {
        Self::new(Arc::new(HostShellProbe), Arc::new(PtyManager::new()))
    }
}

impl fmt::Debug for TerminalOrchestrator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalOrchestrator")
            .field("session_count", &self.pty.list_sessions().len())
            .finish_non_exhaustive()
    }
}

impl TerminalOrchestrator {
    /// 使用外部注入的 `ShellProbe` 与 `PtyManager` 构造独立终端编排服务。
    #[must_use]
    pub fn new(shell_probe: Arc<dyn ShellProbe>, pty: Arc<PtyManager>) -> Self {
        Self {
            shell_probe,
            pty,
            watch_cancel: Mutex::new(TerminalWatchCancellation::new()),
        }
    }

    pub fn set_shell_probe(&mut self, probe: Arc<dyn ShellProbe>) {
        self.shell_probe = probe;
    }

    pub fn set_pty_manager(&mut self, pty: Arc<PtyManager>) {
        self.pty = pty;
    }

    #[must_use]
    pub fn shell_probe(&self) -> &Arc<dyn ShellProbe> {
        &self.shell_probe
    }

    #[must_use]
    pub fn pty(&self) -> &Arc<PtyManager> {
        &self.pty
    }

    /// 供每轮开始或创建终端时按当前偏好快照解析一次 shell（不可用时按自动回退，放入阻塞线程池执行）。
    pub async fn resolve_turn_shell_snapshot(
        &self,
        preference: Option<TerminalShellPreferenceDto>,
    ) -> Result<Option<ResolvedShell>, IpcError> {
        let pref = preference.map_or(ShellPreference::Auto, shell_preference_from_dto);
        let probe = Arc::clone(&self.shell_probe);
        tokio::task::spawn_blocking(move || resolve_shell(pref, probe.as_ref()).resolved)
            .await
            .map_err(|_| IpcError::internal_error("探测受控终端 shell 后台任务异常终止"))
    }

    fn watch_cancel_token(&self) -> CancelToken {
        lock_unpoisoned(&self.watch_cancel).global.token()
    }

    /// 为新一次 `watch_status` 订阅签发“单代替换取消令牌 + 全局关闭取消令牌”，
    /// 并在锁外先取消上一代活跃 watcher，防止前端重挂载或重复订阅时旧任务在后台堆积。
    fn begin_status_watch(&self) -> (CancelToken, CancelToken) {
        let next = CancelSource::new();
        let watcher_token = next.token();
        let (prev_watcher, shutdown_token) = {
            let mut state = lock_unpoisoned(&self.watch_cancel);
            let prev = state.active_watcher.replace(next);
            let shutdown = state.global.token();
            (prev, shutdown)
        };
        if let Some(prev) = prev_watcher {
            prev.cancel();
        }
        (watcher_token, shutdown_token)
    }

    /// 显式关闭全部活跃 PTY 会话并取消全部状态监听与流转发任务（供 `RunEvent::Exit` 与 `Drop` 复用）。
    pub fn shutdown(&self) {
        self.pty.shutdown_all();
        let (prev_global, prev_watcher) = {
            let mut state = lock_unpoisoned(&self.watch_cancel);
            let prev_global = std::mem::replace(&mut state.global, CancelSource::new());
            let prev_watcher = state.active_watcher.take();
            (prev_global, prev_watcher)
        };
        if let Some(watcher) = prev_watcher {
            watcher.cancel();
        }
        prev_global.cancel();
    }

    /// 创建全局人类交互终端：严检 `cwd` 有效性并规范化路径，默认优先落到调用方传入目录或用户主目录（ADR-0026 第 3 节）。
    pub async fn create_session(
        &self,
        input: TerminalCreateInput,
        shell_preference: Option<TerminalShellPreferenceDto>,
    ) -> Result<TerminalSessionDto, IpcError> {
        if input.cols == Some(0) || input.rows == Some(0) {
            return Err(IpcError::invalid_input("终端列数与行数必须大于 0"));
        }

        let explicit_cwd = input.cwd;
        let resolved_cwd =
            tokio::task::spawn_blocking(move || resolve_create_cwd(explicit_cwd.as_deref()))
                .await
                .map_err(|err| {
                    IpcError::internal_error(format!("校验终端工作目录后台任务异常中止: {err}"))
                })??;

        let Some(shell) = self.resolve_turn_shell_snapshot(shell_preference).await? else {
            return Err(IpcError::internal_error("当前系统未检测到可用的终端 shell"));
        };

        let pty = Arc::clone(&self.pty);
        let opts = CreateSessionOptions {
            shell,
            cwd: resolved_cwd,
            cols: input.cols,
            rows: input.rows,
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        };
        let meta = tokio::task::spawn_blocking(move || pty.create_session(opts))
            .await
            .map_err(|err| IpcError::internal_error(format!("启动终端后台任务异常中止: {err}")))?
            .map_err(map_pty_error)?;

        Ok(terminal_session_to_dto(meta))
    }

    /// 原子登记终端输出订阅并截取 `seq` 快照，随后后台严格仅转发 `event.seq > snapshot.seq` 的有序事件，
    /// 并监听运行时全局关闭取消令牌，确保退出时转发任务立即干净中止。
    pub async fn attach(
        &self,
        input: TerminalAttachInput,
        sink: Arc<dyn TerminalStreamSink>,
    ) -> Result<TerminalSnapshotDto, IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        let shutdown = self.watch_cancel_token();
        let (snapshot, rx) = self.pty.attach(&input.terminal_id).map_err(map_pty_error)?;
        let snapshot_seq = snapshot.seq;

        tokio::task::spawn(run_attach_forwarder(rx, snapshot_seq, sink, shutdown));

        Ok(terminal_snapshot_to_dto(snapshot))
    }

    /// 订阅终端注册表状态推送流（先订后拍防漏事件），新订阅先取消上一代 watcher，
    /// 转发 `terminal-pty` 事件驱动广播（含 `awaiting_input`）并在 `Lagged` 时自动全量对齐。
    pub async fn watch_status(
        &self,
        sink: Arc<dyn TerminalRegistrySink>,
    ) -> Result<Vec<TerminalSessionDto>, IpcError> {
        let pty = Arc::clone(&self.pty);
        let (watcher_cancel, shutdown_cancel) = self.begin_status_watch();
        let rx = pty.subscribe_registry();
        let initial_metas = pty.list_sessions();
        let initial_dtos: Vec<TerminalSessionDto> = initial_metas
            .iter()
            .cloned()
            .map(terminal_session_to_dto)
            .collect();

        tokio::task::spawn(run_registry_watcher(
            pty,
            rx,
            initial_metas,
            sink,
            watcher_cancel,
            shutdown_cancel,
        ));

        Ok(initial_dtos)
    }

    /// 人类 UI 独占原始击键写入（上限 16 KiB，直写 PTY master，严禁落盘或写日志）。
    pub async fn write_input(&self, input: TerminalWriteInput) -> Result<(), IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        if input.data.len() > MAX_INPUT_WRITE_BYTES {
            return Err(IpcError::invalid_input(format!(
                "单次终端输入超过上限 {MAX_INPUT_WRITE_BYTES} 字节"
            )));
        }
        let pty = Arc::clone(&self.pty);
        let terminal_id = input.terminal_id;
        let bytes = input.data.into_bytes();
        tokio::task::spawn_blocking(move || pty.write_input(&terminal_id, &bytes))
            .await
            .map_err(|err| IpcError::internal_error(format!("写入终端后台任务异常中止: {err}")))?
            .map_err(map_pty_error)
    }

    /// 同步调整终端 PTY 与 `vt100` 虚拟屏行列尺寸（拒绝 0 行/列）。
    pub async fn resize(&self, input: TerminalResizeInput) -> Result<(), IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        if input.cols == 0 || input.rows == 0 {
            return Err(IpcError::invalid_input("终端列数与行数必须大于 0"));
        }
        let pty = Arc::clone(&self.pty);
        let terminal_id = input.terminal_id;
        let cols = input.cols;
        let rows = input.rows;
        tokio::task::spawn_blocking(move || pty.resize(&terminal_id, cols, rows))
            .await
            .map_err(|err| {
                IpcError::internal_error(format!("调整终端尺寸后台任务异常中止: {err}"))
            })?
            .map_err(map_pty_error)
    }

    /// 关闭单个终端会话并回收其完整子进程树。
    pub async fn close_session(&self, input: TerminalCloseInput) -> Result<(), IpcError> {
        validate_terminal_id(&input.terminal_id)?;
        let pty = Arc::clone(&self.pty);
        let terminal_id = input.terminal_id;
        tokio::task::spawn_blocking(move || pty.close_session(&terminal_id))
            .await
            .map_err(|err| IpcError::internal_error(format!("关闭终端后台任务异常中止: {err}")))?
            .map_err(map_pty_error)
    }

    /// 列举全部全局用户终端会话元数据。
    pub fn list_sessions(&self) -> Result<Vec<TerminalSessionDto>, IpcError> {
        Ok(self
            .pty
            .list_sessions()
            .into_iter()
            .map(terminal_session_to_dto)
            .collect())
    }
}

impl Drop for TerminalOrchestrator {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl ChatRuntime {
    /// 创建全局人类交互终端（读取当前 `settings.json` 的 shell 偏好后薄转发至 [`TerminalOrchestrator`]）。
    pub async fn terminal_create(
        &self,
        input: TerminalCreateInput,
    ) -> Result<TerminalSessionDto, IpcError> {
        let terminal_shell_pref = self.config.settings_snapshot().terminal_shell;
        self.terminals
            .create_session(input, terminal_shell_pref)
            .await
    }

    /// 原子登记终端输出订阅并截取 `seq` 快照（薄转发至 [`TerminalOrchestrator`]）。
    pub async fn terminal_attach(
        &self,
        input: TerminalAttachInput,
        sink: Arc<dyn TerminalStreamSink>,
    ) -> Result<TerminalSnapshotDto, IpcError> {
        self.terminals.attach(input, sink).await
    }

    /// 订阅终端注册表状态推送流（薄转发至 [`TerminalOrchestrator`]）。
    pub async fn terminal_watch_status(
        &self,
        sink: Arc<dyn TerminalRegistrySink>,
    ) -> Result<Vec<TerminalSessionDto>, IpcError> {
        self.terminals.watch_status(sink).await
    }

    /// 人类 UI 独占原始击键写入（薄转发至 [`TerminalOrchestrator`]）。
    pub async fn terminal_write_input(&self, input: TerminalWriteInput) -> Result<(), IpcError> {
        self.terminals.write_input(input).await
    }

    /// 同步调整终端 PTY 与 `vt100` 虚拟屏行列尺寸（薄转发至 [`TerminalOrchestrator`]）。
    pub async fn terminal_resize(&self, input: TerminalResizeInput) -> Result<(), IpcError> {
        self.terminals.resize(input).await
    }

    /// 关闭单个终端会话并回收其完整子进程树（薄转发至 [`TerminalOrchestrator`]）。
    pub async fn terminal_close(&self, input: TerminalCloseInput) -> Result<(), IpcError> {
        self.terminals.close_session(input).await
    }

    /// 列举全部全局用户终端会话元数据（薄转发至 [`TerminalOrchestrator`]）。
    pub fn terminal_list_sessions(&self) -> Result<Vec<TerminalSessionDto>, IpcError> {
        self.terminals.list_sessions()
    }
}
