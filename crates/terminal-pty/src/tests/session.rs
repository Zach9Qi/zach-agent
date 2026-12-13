use std::time::{Duration, Instant};

use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio::sync::mpsc::error::TryRecvError;

use crate::filter::SanitizerConfig;
use crate::session::{AWAITING_INPUT_IDLE_THRESHOLD, TerminalSession};
use crate::shell::{ResolvedShell, ShellPreference, resolve_host_shell};
use crate::types::{CreateSessionOptions, TerminalRegistryEvent, TerminalStreamEvent};

fn resolve_test_shell() -> ResolvedShell {
    #[cfg(windows)]
    let pref = ShellPreference::WindowsPowerShell;
    #[cfg(not(windows))]
    let pref = ShellPreference::Auto;
    resolve_host_shell(pref)
        .resolved
        .expect("宿主必须至少探测到一个可用 shell")
}

fn make_user_opts(shell: ResolvedShell, cwd: &std::path::Path) -> CreateSessionOptions {
    CreateSessionOptions {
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
        AWAITING_INPUT_IDLE_THRESHOLD,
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
        AWAITING_INPUT_IDLE_THRESHOLD,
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

#[test]
fn slow_subscriber_is_evicted_when_bounded_channel_fills_without_blocking_healthy_subscriber() {
    use std::path::PathBuf;

    use crate::session::STREAM_SUBSCRIBER_CHANNEL_CAPACITY;
    use crate::shell::ShellKind;

    let (registry_tx, _registry_rx) = broadcast::channel::<TerminalRegistryEvent>(16);
    let session = TerminalSession::new_in_memory_for_test(
        "term_backpressure".into(),
        ResolvedShell::new(ShellKind::Bash, "/bin/bash"),
        PathBuf::from("/repo"),
        registry_tx,
    );

    let (_snap1, _stalled_rx) = session.attach();
    let (_snap2, mut healthy_rx) = session.attach();
    assert_eq!(session.subscriber_count(), 2);

    // 发送超过有界缓冲容量的批次，期间持续消费 healthy_rx，stalled_rx 不消费。
    for idx in 0..=STREAM_SUBSCRIBER_CHANNEL_CAPACITY {
        session.feed_raw_for_test(format!("line-{idx}\n").as_bytes());
        let ev = healthy_rx.try_recv().expect("健康订阅者应持续收到增量");
        assert!(matches!(ev, TerminalStreamEvent::Data { .. }));
    }

    assert_eq!(
        session.subscriber_count(),
        1,
        "僵死满缓冲订阅者必须被及时剔除，避免无界堆积内存"
    );
    session.feed_raw_for_test(b"after-eviction\n");
    assert!(
        matches!(
            healthy_rx.try_recv(),
            Ok(TerminalStreamEvent::Data { data, .. }) if data.contains("after-eviction")
        ),
        "剔除僵死订阅者后健康订阅者仍应正常接收后续增量"
    );
}

#[test]
fn new_output_clears_awaiting_input_and_emits_registry_update_immediately() {
    use std::path::PathBuf;

    use crate::shell::ShellKind;

    let (registry_tx, mut registry_rx) = broadcast::channel::<TerminalRegistryEvent>(16);
    let session = TerminalSession::new_in_memory_for_test(
        "term_awaiting_reset".into(),
        ResolvedShell::new(ShellKind::Bash, "/bin/bash"),
        PathBuf::from("/repo"),
        registry_tx,
    );

    session.simulate_running_awaiting_input_for_test();
    assert!(
        session.meta().awaiting_input,
        "空闲超时后的 Running 会话应处于 awaiting_input=true"
    );

    session.feed_raw_for_test(b"resumed output\n");
    assert!(
        !session.meta().awaiting_input,
        "新输出到来后 awaiting_input 必须立刻复位为 false"
    );
    let ev = registry_rx
        .try_recv()
        .expect("新输出复位 awaiting_input 时必须立即事件驱动广播 Updated");
    assert!(
        matches!(
            &ev,
            TerminalRegistryEvent::Updated { session }
                if session.terminal_id == "term_awaiting_reset" && !session.awaiting_input
        ),
        "广播事件应为 awaiting_input=false 的 Updated，实际：{ev:?}"
    );
}

#[tokio::test]
async fn pump_loop_emits_awaiting_input_after_idle_threshold_and_resets_on_new_output() {
    use std::path::PathBuf;
    use std::sync::{Arc, mpsc as std_mpsc};

    use crate::osc633::CommandState;
    use crate::shell::ShellKind;

    let (registry_tx, mut registry_rx) = broadcast::channel::<TerminalRegistryEvent>(32);
    let session = TerminalSession::new_in_memory_with_threshold_for_test(
        "term_pump_awaiting".into(),
        ResolvedShell::new(ShellKind::Bash, "/bin/bash"),
        PathBuf::from("/repo"),
        registry_tx,
        Duration::from_millis(45),
    );

    let (raw_tx, raw_rx) = std_mpsc::sync_channel::<Vec<u8>>(16);
    let (exit_tx, exit_rx) = std_mpsc::sync_channel::<i32>(1);
    let pump_sess = Arc::clone(&session);
    let pump_handle = std::thread::spawn(move || {
        pump_sess.run_pump_loop(raw_rx, exit_rx, SanitizerConfig::default());
    });

    // 1. 先在 Idle 态静默超过阈值，再仅发送 OSC 633;C（无显示输出）进入 Running：
    //    必须刷新 last_output_at，首个 Updated 的 awaiting_input 必须为 false，不得沿用空闲期旧时间瞬间误报。
    tokio::time::sleep(Duration::from_millis(65)).await;
    raw_tx.send(b"\x1b]633;C\x07".to_vec()).unwrap();
    let started = tokio::time::timeout(Duration::from_millis(500), registry_rx.recv())
        .await
        .expect("等待 CommandStart Updated 超时")
        .expect("广播通道不应关闭");
    assert!(matches!(
        &started,
        TerminalRegistryEvent::Updated { session }
            if matches!(session.command_state, CommandState::Running { .. })
                && !session.awaiting_input
    ));

    // 2. 静默满阈值（45ms）后，泵线程必须主动推送 awaiting_input=true，且只推一次不重复刷屏。
    let awaiting_ev = tokio::time::timeout(Duration::from_millis(500), registry_rx.recv())
        .await
        .expect("静默满阈值后泵线程必须主动广播 awaiting_input=true")
        .expect("广播通道不应关闭");
    assert!(matches!(
        &awaiting_ev,
        TerminalRegistryEvent::Updated { session }
            if session.terminal_id == "term_pump_awaiting"
                && matches!(session.command_state, CommandState::Running { .. })
                && session.awaiting_input
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(90), registry_rx.recv())
            .await
            .is_err(),
        "同一段静默期不得重复广播 awaiting_input=true"
    );

    // 3. 新输出到来后立刻广播 awaiting_input=false，再次静默满阈值后可再次触发 awaiting_input=true。
    raw_tx.send(b"more output\n".to_vec()).unwrap();
    let resumed_ev = tokio::time::timeout(Duration::from_millis(500), registry_rx.recv())
        .await
        .expect("新输出到来后必须广播 awaiting_input=false")
        .expect("广播通道不应关闭");
    assert!(matches!(
        &resumed_ev,
        TerminalRegistryEvent::Updated { session }
            if matches!(session.command_state, CommandState::Running { .. })
                && !session.awaiting_input
    ));

    let awaiting_again = tokio::time::timeout(Duration::from_millis(500), registry_rx.recv())
        .await
        .expect("复位后再次静默满阈值应重新广播 awaiting_input=true")
        .expect("广播通道不应关闭");
    assert!(matches!(
        &awaiting_again,
        TerminalRegistryEvent::Updated { session } if session.awaiting_input
    ));

    // 4. 收到 OSC 633;D 回到 Idle 后，后续静默不再触发 awaiting_input。
    raw_tx.send(b"\x1b]633;D;0\x07".to_vec()).unwrap();
    let idle_ev = tokio::time::timeout(Duration::from_millis(500), registry_rx.recv())
        .await
        .expect("CommandFinished 必须广播回到 Idle")
        .expect("广播通道不应关闭");
    assert!(matches!(
        &idle_ev,
        TerminalRegistryEvent::Updated { session }
            if matches!(session.command_state, CommandState::Idle) && !session.awaiting_input
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(90), registry_rx.recv())
            .await
            .is_err(),
        "离开 Running 后静默不得再广播 awaiting_input"
    );

    drop(raw_tx);
    exit_tx.send(0).unwrap();
    pump_handle.join().expect("pump 线程应正常退出");
}

#[tokio::test]
async fn pump_loop_does_not_emit_awaiting_input_after_close() {
    use std::path::PathBuf;
    use std::sync::{Arc, mpsc as std_mpsc};

    use crate::shell::ShellKind;

    let (registry_tx, mut registry_rx) = broadcast::channel::<TerminalRegistryEvent>(16);
    let session = TerminalSession::new_in_memory_with_threshold_for_test(
        "term_pump_close".into(),
        ResolvedShell::new(ShellKind::Bash, "/bin/bash"),
        PathBuf::from("/repo"),
        registry_tx,
        Duration::from_millis(60),
    );

    let (raw_tx, raw_rx) = std_mpsc::sync_channel::<Vec<u8>>(16);
    let (exit_tx, exit_rx) = std_mpsc::sync_channel::<i32>(1);
    let pump_sess = Arc::clone(&session);
    let pump_handle = std::thread::spawn(move || {
        pump_sess.run_pump_loop(raw_rx, exit_rx, SanitizerConfig::default());
    });

    raw_tx.send(b"\x1b]633;C\x07".to_vec()).unwrap();
    let _ = tokio::time::timeout(Duration::from_millis(500), registry_rx.recv())
        .await
        .expect("应收到进入 Running 的 Updated")
        .expect("广播通道不应关闭");

    // 静默尚未满阈值时关闭会话，但保持 raw_tx 存活并跨过阈值窗口（模拟真实 ConPTY 排空慢于阈值）：
    // 泵线程必须通过 closing/closed 防护阻断 awaiting_input=true 补发且不自旋卡死。
    session.close();
    let closed_ev = tokio::time::timeout(Duration::from_millis(500), registry_rx.recv())
        .await
        .expect("close() 必须发出 Closed 广播")
        .expect("广播通道不应关闭");
    assert!(matches!(
        closed_ev,
        TerminalRegistryEvent::Closed { ref terminal_id } if terminal_id == "term_pump_close"
    ));
    assert!(
        tokio::time::timeout(Duration::from_millis(110), registry_rx.recv())
            .await
            .is_err(),
        "会话关闭后跨过阈值窗口时绝不得补发 awaiting_input=true"
    );

    drop(raw_tx);
    exit_tx.send(0).unwrap();
    let join_res = tokio::time::timeout(
        Duration::from_secs(2),
        tokio::task::spawn_blocking(move || pump_handle.join()),
    )
    .await
    .expect("释放 raw_tx 后 pump 线程必须及时退出，不得空转卡死")
    .expect("spawn_blocking 不得取消");
    join_res.expect("pump 线程应正常退出");
}

#[test]
fn pty_manager_default_threshold_is_3s_and_custom_threshold_clamps_zero_to_1ms() {
    assert_eq!(
        AWAITING_INPUT_IDLE_THRESHOLD,
        Duration::from_secs(3),
        "生产默认 awaiting_input 静默阈值必须为 3 秒"
    );
    assert_eq!(
        crate::manager::PtyManager::new().awaiting_input_threshold(),
        Duration::from_secs(3)
    );
    assert_eq!(
        crate::manager::PtyManager::default().awaiting_input_threshold(),
        Duration::from_secs(3)
    );
    assert_eq!(
        crate::manager::PtyManager::with_awaiting_input_threshold(Duration::ZERO)
            .awaiting_input_threshold(),
        Duration::from_millis(1),
        "0ms 阈值必须钳位至 1ms，避免 recv_timeout 忙等"
    );
    assert_eq!(
        crate::manager::PtyManager::with_awaiting_input_threshold(Duration::from_millis(250))
            .awaiting_input_threshold(),
        Duration::from_millis(250)
    );
}
