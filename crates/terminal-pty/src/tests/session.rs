use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio::sync::mpsc::error::TryRecvError;

use crate::env::TerminalRole;
use crate::filter::SanitizerConfig;
use crate::session::TerminalSession;
use crate::shell::{ResolvedShell, ShellPreference, resolve_host_shell};
use crate::types::{CreateSessionOptions, TerminalRegistryEvent, TerminalStreamEvent};

fn resolve_test_shell() -> ResolvedShell {
    resolve_host_shell(ShellPreference::Auto)
        .resolved
        .expect("宿主必须至少探测到一个可用 shell")
}

fn make_user_opts(shell: ResolvedShell, cwd: &std::path::Path) -> CreateSessionOptions {
    CreateSessionOptions {
        role: TerminalRole::User,
        session_id: None,
        shell,
        cwd: cwd.to_path_buf(),
        cols: Some(80),
        rows: Some(24),
        sanitizer: SanitizerConfig::default(),
        base_env: None,
    }
}

#[tokio::test]
async fn attach_drains_subscribers_on_natural_exit_and_rejects_late_attach() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (registry_tx, _registry_rx) = broadcast::channel::<TerminalRegistryEvent>(32);
    let session = TerminalSession::spawn(
        "term_sub_exit".into(),
        make_user_opts(resolve_test_shell(), temp.path()),
        registry_tx,
    )
    .expect("创建测试 PTY 会话失败");

    let (_snapshot, mut rx) = session.attach();
    assert_eq!(
        session.subscriber_count(),
        1,
        "活跃会话 attach 必须登记订阅通道"
    );

    // 触发 shell 进程自然退出，不调用 close()，并保持 Arc<TerminalSession> 存活以直检 subscribers 排空。
    session.write_input(b"exit\r").expect("写入 exit 命令失败");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_exited = false;
    while Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(Some(TerminalStreamEvent::Exited { .. })) => {
                saw_exited = true;
                break;
            }
            Ok(Some(TerminalStreamEvent::Data { .. })) => continue,
            Ok(None) => break,
            Err(_) => continue,
        }
    }
    assert!(
        saw_exited,
        "自然退出后订阅通道必须收到 TerminalStreamEvent::Exited"
    );
    assert_eq!(
        session.subscriber_count(),
        0,
        "进程自然退出并派发 Exited 后必须立即排空 subscribers，防止转发任务滞留"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .expect("排空后 rx.recv 不得阻塞")
            .is_none(),
        "Exited 送达后原有订阅接收端必须立即收到 None 收敛退出"
    );

    // 对已 Exited 且仍持有 Arc 的会话再次 attach：不得追加订阅者，新接收端必须立即可见 Disconnected。
    let (_late_snapshot, mut late_rx) = session.attach();
    assert_eq!(
        session.subscriber_count(),
        0,
        "对已 Exited 会话调用 attach 不得向 subscribers 滞留通道"
    );
    assert!(
        matches!(late_rx.try_recv(), Err(TryRecvError::Disconnected)),
        "已 Exited 会话 attach 返回的接收端必须立即关闭"
    );

    session.close();
}

#[tokio::test]
async fn attach_clears_subscribers_on_explicit_close_and_rejects_attach_after_close() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (registry_tx, _registry_rx) = broadcast::channel::<TerminalRegistryEvent>(32);
    let session = TerminalSession::spawn(
        "term_sub_close".into(),
        make_user_opts(resolve_test_shell(), temp.path()),
        registry_tx,
    )
    .expect("创建测试 PTY 会话失败");

    let (_snapshot, mut rx) = session.attach();
    assert_eq!(
        session.subscriber_count(),
        1,
        "活跃会话 attach 必须登记订阅通道"
    );

    // 显式 close() 同时保持 Arc<TerminalSession> 存活，验证 close() 主动清空 subscribers 而非依赖 Drop。
    session.close();
    assert_eq!(
        session.subscriber_count(),
        0,
        "显式 close() 必须主动清空 subscribers，避免外部持有 Arc 时泄漏发送端"
    );

    let drain_deadline = Instant::now() + Duration::from_secs(2);
    let mut closed_cleanly = false;
    while Instant::now() < drain_deadline {
        match tokio::time::timeout(Duration::from_millis(200), rx.recv()).await {
            Ok(Some(_)) => continue,
            Ok(None) => {
                closed_cleanly = true;
                break;
            }
            Err(_) => break,
        }
    }
    assert!(
        closed_cleanly,
        "显式 close() 后原有订阅接收端必须排空并收到 None 收敛退出"
    );

    // 对已 closed 且仍持有 Arc 的会话再次 attach：不得追加订阅者，新接收端必须立即关闭。
    let (_closed_snapshot, mut closed_rx) = session.attach();
    assert_eq!(
        session.subscriber_count(),
        0,
        "对已 closed 会话调用 attach 不得向 subscribers 滞留通道"
    );
    assert!(
        matches!(closed_rx.try_recv(), Err(TryRecvError::Disconnected)),
        "已 closed 会话 attach 返回的接收端必须立即关闭"
    );
}
