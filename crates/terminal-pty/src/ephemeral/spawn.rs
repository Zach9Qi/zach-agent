//! 一次性 PTY 命令参数校验、环境构造与同步启动装配。

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use agent_core::ignore_cleanup_err;
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::sync::{mpsc, oneshot};

use crate::env::{PtyEnvProfile, build_pty_env};
use crate::integration::build_ephemeral_launch_plan;
use crate::process::{PtyProcessHandle, cleanup_failed_spawn};
use crate::screen::VirtualScreen;
use crate::types::{
    DEFAULT_PTY_COLS, DEFAULT_PTY_ROWS, EphemeralCommandOptions, MAX_EPHEMERAL_COMMAND_UTF16_UNITS,
    PtyError,
};

use super::guard::{EphemeralRuntime, SpawnSlot};
use super::io::start_ephemeral_io_threads;

const MIN_PTY_COLS: u16 = 20;
const MAX_PTY_COLS: u16 = 500;
const MIN_PTY_ROWS: u16 = 5;
const MAX_PTY_ROWS: u16 = 200;

pub(super) struct SpawnedEphemeral {
    pub(super) rt: Arc<EphemeralRuntime>,
    pub(super) done_rx: oneshot::Receiver<i32>,
}

pub(super) fn validate_ephemeral_options(opts: &EphemeralCommandOptions) -> Result<(), PtyError> {
    if opts.command.trim().is_empty() || opts.command.contains('\0') {
        return Err(PtyError::InvalidInput(
            "命令为空或包含非法空字符".to_owned(),
        ));
    }
    let utf16_units = opts.command.encode_utf16().count();
    if utf16_units > MAX_EPHEMERAL_COMMAND_UTF16_UNITS {
        return Err(PtyError::InvalidInput(format!(
            "命令过长：{utf16_units} 个 UTF-16 码元，超过上限 {MAX_EPHEMERAL_COMMAND_UTF16_UNITS}，请拆分命令或改写为脚本文件后执行"
        )));
    }
    let cwd_lossy = opts.cwd.to_string_lossy();
    if cwd_lossy.is_empty() || cwd_lossy.contains('\0') {
        return Err(PtyError::InvalidInput(
            "工作目录 cwd 非法或包含空字符".to_owned(),
        ));
    }
    if !opts.cwd.is_dir() {
        return Err(PtyError::InvalidInput(format!(
            "工作目录不存在或不是目录：`{}`",
            opts.cwd.display()
        )));
    }
    Ok(())
}

pub(super) fn spawn_ephemeral_runtime(
    opts: EphemeralCommandOptions,
    delta_tx: Option<mpsc::Sender<String>>,
    slot: Arc<SpawnSlot>,
) -> Result<Option<SpawnedEphemeral>, PtyError> {
    if slot.is_aborted() {
        return Ok(None);
    }

    let cols = opts
        .cols
        .unwrap_or(DEFAULT_PTY_COLS)
        .clamp(MIN_PTY_COLS, MAX_PTY_COLS);
    let rows = opts
        .rows
        .unwrap_or(DEFAULT_PTY_ROWS)
        .clamp(MIN_PTY_ROWS, MAX_PTY_ROWS);

    let plan = build_ephemeral_launch_plan(opts.shell.kind, &opts.command);
    let raw_env: Vec<_> = opts
        .base_env
        .unwrap_or_else(|| std::env::vars_os().collect());
    let mut clean_env = build_pty_env(PtyEnvProfile::EphemeralCommand, &opts.shell, raw_env);
    clean_env.retain(|(k, _)| {
        !plan.extra_env.iter().any(|(ek, _)| {
            k.to_string_lossy()
                .eq_ignore_ascii_case(&ek.to_string_lossy())
        })
    });
    clean_env.extend(plan.extra_env);

    let pair = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| PtyError::Io(format!("打开 PTY 失败: {err}")))?;

    if slot.is_aborted() {
        return Ok(None);
    }

    let mut cmd = CommandBuilder::new(&opts.shell.path);
    cmd.args(&plan.args);
    cmd.cwd(&opts.cwd);
    cmd.env_clear();
    for (k, v) in clean_env {
        cmd.env(k, v);
    }

    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|err| PtyError::Io(format!("启动终端子进程失败: {err}")))?;
    drop(pair.slave);

    let proc_handle = PtyProcessHandle::from_child(child.as_ref(), &opts.shell.path);
    if slot.is_aborted() {
        cleanup_failed_spawn(proc_handle, child, pair.master);
        return Ok(None);
    }

    let reader = match pair.master.try_clone_reader() {
        Ok(reader) => reader,
        Err(err) => {
            cleanup_failed_spawn(proc_handle, child, pair.master);
            return Err(PtyError::Io(format!("克隆 PTY 读句柄失败: {err}")));
        }
    };
    let writer = match pair.master.take_writer() {
        Ok(writer) => writer,
        Err(err) => {
            drop(reader);
            cleanup_failed_spawn(proc_handle, child, pair.master);
            return Err(PtyError::Io(format!("获取 PTY 写句柄失败: {err}")));
        }
    };

    let rt = Arc::new(EphemeralRuntime {
        screen: Mutex::new(VirtualScreen::new(cols, rows)),
        writer: Mutex::new(Some(writer)),
        master: Mutex::new(Some(pair.master)),
        process: Mutex::new(Some(proc_handle)),
        closing: AtomicBool::new(false),
        threads: Mutex::new(Vec::new()),
    });

    let (done_tx, done_rx) = oneshot::channel();
    start_ephemeral_io_threads(&rt, reader, child, opts.sanitizer, delta_tx, done_tx);
    if let Err(orphaned_rt) = slot.install_or_abort(Arc::clone(&rt)) {
        orphaned_rt.terminate_and_close_blocking(true);
        for handle in orphaned_rt.take_threads() {
            ignore_cleanup_err(handle.join());
        }
        return Ok(None);
    }
    Ok(Some(SpawnedEphemeral { rt, done_rx }))
}
