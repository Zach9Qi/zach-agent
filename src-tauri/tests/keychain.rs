//! T-011 钥匙串凭据存储的行为测试。
//!
//! 业务路径全部通过注入的内存/故障驱动覆盖，不依赖 D-Bus 守护进程，也不写宿主机钥匙串；
//! 真实 `OsKeychainDriver` 借 keyring 自带的 mock 凭据后端验证接线与错误映射。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once, mpsc};
use std::time::Duration;

use agent_core::{CoreError, CredentialStore, SecretString};
use zach_agent_lib::{
    DEFAULT_SERVICE_NAME, KeychainCredentialStore, KeychainDriver, OsKeychainDriver,
};

use super::common::{FaultDriver, MemoryDriver};

/// 测试里故意让底层错误回显的“明文”，用于断言脱敏。
const LEAKY_SECRET: &str = "sk-ant-LEAK-0123456789abcdef";

fn memory_store() -> (KeychainCredentialStore, Arc<MemoryDriver>) {
    let driver = Arc::new(MemoryDriver::default());
    let store = KeychainCredentialStore::with_driver("zach-agent-test", driver.clone());
    (store, driver)
}

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("构建 tokio 运行时失败")
        .block_on(future)
}

/// （变体名，构造该变体错误的工厂）。
type ErrorCase = (&'static str, fn() -> keyring::Error);

fn leaky_errors() -> Vec<ErrorCase> {
    vec![
        ("PlatformFailure", || {
            keyring::Error::PlatformFailure(format!("os said: {LEAKY_SECRET}").into())
        }),
        ("NoStorageAccess", || {
            keyring::Error::NoStorageAccess(format!("locked, value={LEAKY_SECRET}").into())
        }),
        ("Ambiguous", || {
            let builder = keyring::mock::default_credential_builder();
            let first = builder
                .build(None, "svc", LEAKY_SECRET)
                .expect("构造 mock 凭据失败");
            let second = builder
                .build(None, "svc", LEAKY_SECRET)
                .expect("构造 mock 凭据失败");
            keyring::Error::Ambiguous(vec![first, second])
        }),
        ("TooLong", || {
            keyring::Error::TooLong(LEAKY_SECRET.to_owned(), 2560)
        }),
        ("Invalid", || {
            keyring::Error::Invalid(LEAKY_SECRET.to_owned(), format!("bad {LEAKY_SECRET}"))
        }),
        ("BadEncoding", || {
            keyring::Error::BadEncoding(LEAKY_SECRET.as_bytes().to_vec())
        }),
    ]
}

/// 断言文本里既不含完整明文，也不含其任意 8 字符片段。
fn assert_redacted(text: &str, context: &str) {
    let chars: Vec<char> = LEAKY_SECRET.chars().collect();
    for window in chars.windows(8) {
        let fragment: String = window.iter().collect();
        assert!(
            !text.contains(&fragment),
            "{context} 泄露了密钥片段 `{fragment}`：{text}"
        );
    }
}

#[test]
fn crud_round_trip() {
    let (store, _) = memory_store();
    block_on(async {
        assert_eq!(store.get_secret("anthropic").await, Ok(None));
        store
            .set_secret("anthropic", SecretString::new("sk-ant-test-123"))
            .await
            .unwrap();
        let secret = store.get_secret("anthropic").await.unwrap().unwrap();
        assert_eq!(secret.expose(), "sk-ant-test-123");
        store
            .set_secret("anthropic", SecretString::new("sk-ant-test-456"))
            .await
            .unwrap();
        let secret = store.get_secret("anthropic").await.unwrap().unwrap();
        assert_eq!(secret.expose(), "sk-ant-test-456", "再次写入应覆盖旧值");
    });
}

#[test]
fn keys_are_isolated_by_service_and_key() {
    let driver = Arc::new(MemoryDriver::default());
    let a = KeychainCredentialStore::with_driver("svc-a", driver.clone());
    let b = KeychainCredentialStore::with_driver("svc-b", driver);
    block_on(async {
        a.set_secret("anthropic", "sk-a".into()).await.unwrap();
        assert_eq!(b.get_secret("anthropic").await, Ok(None));
        assert_eq!(a.get_secret("openai").await, Ok(None));
    });
}

#[test]
fn delete_is_idempotent() {
    let (store, _) = memory_store();
    block_on(async {
        store.set_secret("anthropic", "sk-1".into()).await.unwrap();
        assert_eq!(store.delete_secret("anthropic").await, Ok(()));
        assert_eq!(store.get_secret("anthropic").await, Ok(None));
        assert_eq!(store.delete_secret("anthropic").await, Ok(()));
    });
}

#[test]
fn invalid_keys_are_rejected_without_touching_backend() {
    let (store, driver) = memory_store();
    block_on(async {
        for key in ["", "   ", "\t\n", "anth\0ropic"] {
            assert!(
                matches!(
                    store.get_secret(key).await,
                    Err(CoreError::InvalidInput { .. })
                ),
                "get_secret 应拒绝 {key:?}"
            );
            assert!(
                matches!(
                    store.set_secret(key, "sk-valid".into()).await,
                    Err(CoreError::InvalidInput { .. })
                ),
                "set_secret 应拒绝 {key:?}"
            );
            assert!(
                matches!(
                    store.delete_secret(key).await,
                    Err(CoreError::InvalidInput { .. })
                ),
                "delete_secret 应拒绝 {key:?}"
            );
        }
    });
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn blank_secrets_are_rejected_without_touching_backend() {
    let (store, driver) = memory_store();
    block_on(async {
        for secret in ["", "  ", "\n\t"] {
            assert!(
                matches!(
                    store.set_secret("anthropic", secret.into()).await,
                    Err(CoreError::InvalidInput { .. })
                ),
                "set_secret 应拒绝空白密钥 {secret:?}"
            );
        }
    });
    assert_eq!(driver.calls.load(Ordering::SeqCst), 0);
}

#[test]
fn every_backend_error_maps_to_redacted_credential_error() {
    for (name, make) in leaky_errors() {
        let driver = Arc::new(FaultDriver::new(make));
        let store = KeychainCredentialStore::with_driver("zach-agent-test", driver.clone());
        let results = block_on(async {
            vec![
                store.get_secret("anthropic").await.map(|_| ()),
                store.set_secret("anthropic", LEAKY_SECRET.into()).await,
                store.delete_secret("anthropic").await,
            ]
        });
        assert_eq!(driver.calls.load(Ordering::SeqCst), 3, "{name}");
        for result in results {
            let err = result.expect_err(name);
            let CoreError::Credential { message } = &err else {
                panic!("{name} 应映射为 CoreError::Credential，实际 {err:?}");
            };
            assert!(!message.trim().is_empty(), "{name} 的错误消息不应为空");
            assert_redacted(message, name);
            assert_redacted(&err.to_string(), name);
            assert_redacted(&format!("{err:?}"), name);
        }
        assert_redacted(&format!("{store:?}"), name);
    }
}

#[test]
fn store_debug_does_not_expose_secrets() {
    let (store, _) = memory_store();
    block_on(async {
        store
            .set_secret("anthropic", LEAKY_SECRET.into())
            .await
            .unwrap();
    });
    let debug = format!("{store:?}");
    assert!(debug.contains("KeychainCredentialStore"), "{debug}");
    assert!(debug.contains("zach-agent-test"), "{debug}");
    assert_redacted(&debug, "Store Debug");
}

/// 读取时同步阻塞、直到测试放行的驱动，用来证明阻塞调用被卸载出异步执行器。
struct GatedDriver {
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl KeychainDriver for GatedDriver {
    fn get_password(&self, _: &str, _: &str) -> keyring::Result<String> {
        if let Some(tx) = self.entered.lock().expect("测试驱动锁中毒").take() {
            let _ = tx.send(());
        }
        // 超时只为在实现错误（阻塞执行器）时让测试以断言失败结束，而不是死锁。
        let _ = self
            .release
            .lock()
            .expect("测试驱动锁中毒")
            .recv_timeout(Duration::from_secs(2));
        std::thread::sleep(Duration::from_millis(100));
        Ok("sk-gated".to_owned())
    }

    fn set_password(&self, _: &str, _: &str, _: &str) -> keyring::Result<()> {
        Ok(())
    }

    fn delete_credential(&self, _: &str, _: &str) -> keyring::Result<()> {
        Ok(())
    }
}

#[test]
fn blocking_backend_calls_do_not_block_the_async_executor() {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let driver = Arc::new(GatedDriver {
        entered: Mutex::new(Some(entered_tx)),
        release: Mutex::new(release_rx),
    });
    let store: Arc<dyn CredentialStore> = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-test",
        driver,
    ));

    // 单线程运行时：若读取在执行器线程上同步阻塞，下面的就绪任务就无法在放行前完成。
    block_on(async move {
        let reader = {
            let store = Arc::clone(&store);
            tokio::spawn(async move { store.get_secret("anthropic").await })
        };
        entered_rx.await.expect("驱动应进入阻塞读取");
        let ready = tokio::spawn(async { 42 }).await.unwrap();
        assert_eq!(ready, 42);
        assert!(!reader.is_finished(), "阻塞读取应仍在后台线程中进行");
        release_tx.send(()).unwrap();
        let secret = reader.await.unwrap().unwrap().unwrap();
        assert_eq!(secret.expose(), "sk-gated");
    });
}

#[test]
fn store_is_usable_as_shared_trait_object() {
    let (store, _) = memory_store();
    let shared: Arc<dyn CredentialStore> = Arc::new(store);
    block_on(async {
        shared
            .set_secret("openai", "sk-openai".into())
            .await
            .unwrap();
        let secret = shared.get_secret("openai").await.unwrap().unwrap();
        assert_eq!(secret.expose(), "sk-openai");
        shared.delete_secret("openai").await.unwrap();
        assert_eq!(shared.get_secret("openai").await, Ok(None));
    });
}

fn install_mock_keyring() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        keyring::set_default_credential_builder(keyring::mock::default_credential_builder());
    });
}

#[test]
fn os_driver_maps_missing_entry_through_real_keyring_entry() {
    // keyring 的 mock 后端每个 Entry 独立、互不持久，因此只验证未命中路径与接线，不写宿主机钥匙串。
    install_mock_keyring();
    let store = KeychainCredentialStore::with_driver("zach-agent-test", Arc::new(OsKeychainDriver));
    block_on(async {
        assert_eq!(store.get_secret("anthropic").await, Ok(None));
        assert_eq!(store.delete_secret("anthropic").await, Ok(()));
        assert_eq!(
            store.set_secret("anthropic", "sk-mock".into()).await,
            Ok(())
        );
    });
}

/// keyring 在未开平台特性时会静默把 `default` 换成非持久的 mock：写入成功却读不回。
/// 这里只构造 builder、不读写宿主机钥匙串，也不受 `set_default_credential_builder` 影响。
#[test]
fn platform_backend_is_persistent_not_mock() {
    use keyring::credential::CredentialPersistence;
    let builder = keyring::default::default_credential_builder();
    assert!(
        matches!(builder.persistence(), CredentialPersistence::UntilDelete),
        "当前平台的 keyring 默认后端不是持久化存储：检查 src-tauri/Cargo.toml 的 target 特性"
    );
}

/// 写入时阻塞直到放行、并记录调用顺序的驱动，用来验证取消后的写入与后续操作串行落地。
struct OrderedDriver {
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<mpsc::Receiver<()>>,
    log: Mutex<Vec<&'static str>>,
}

impl KeychainDriver for OrderedDriver {
    fn get_password(&self, _: &str, _: &str) -> keyring::Result<String> {
        self.log.lock().expect("测试驱动锁中毒").push("get");
        Err(keyring::Error::NoEntry)
    }

    fn set_password(&self, _: &str, _: &str, _: &str) -> keyring::Result<()> {
        if let Some(tx) = self.entered.lock().expect("测试驱动锁中毒").take() {
            let _ = tx.send(());
        }
        let _ = self
            .release
            .lock()
            .expect("测试驱动锁中毒")
            .recv_timeout(Duration::from_secs(2));
        self.log.lock().expect("测试驱动锁中毒").push("set");
        Ok(())
    }

    fn delete_credential(&self, _: &str, _: &str) -> keyring::Result<()> {
        self.log.lock().expect("测试驱动锁中毒").push("delete");
        Ok(())
    }
}

#[test]
fn cancelled_write_lands_before_next_operation() {
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let driver = Arc::new(OrderedDriver {
        entered: Mutex::new(Some(entered_tx)),
        release: Mutex::new(release_rx),
        log: Mutex::new(Vec::new()),
    });
    let store = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-test",
        driver.clone(),
    ));

    block_on(async move {
        let writer = {
            let store = Arc::clone(&store);
            tokio::spawn(async move { store.set_secret("anthropic", "sk-new".into()).await })
        };
        entered_rx.await.expect("驱动应进入阻塞写入");
        // 调用方放弃写入（如超时）：已提交给后端的写入不会被撤销。
        writer.abort();
        let deleter = {
            let store = Arc::clone(&store);
            tokio::spawn(async move { store.delete_secret("anthropic").await })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            driver.log.lock().unwrap().is_empty(),
            "后续删除不应越过仍在进行的写入：{:?}",
            driver.log.lock().unwrap()
        );
        release_tx.send(()).unwrap();
        assert_eq!(deleter.await.unwrap(), Ok(()));
        assert_eq!(*driver.log.lock().unwrap(), ["set", "delete"]);
    });
}

#[test]
fn default_store_uses_app_identifier_and_os_driver() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json");
    let conf: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(conf["identifier"].as_str(), Some(DEFAULT_SERVICE_NAME));

    let store = KeychainCredentialStore::new();
    let debug = format!("{store:?}");
    assert!(debug.contains(DEFAULT_SERVICE_NAME), "{debug}");
    assert_eq!(format!("{:?}", OsKeychainDriver), "OsKeychainDriver");
}

#[derive(Default)]
struct PanicOnceDriver {
    panicked: AtomicBool,
}

impl KeychainDriver for PanicOnceDriver {
    fn get_password(&self, _: &str, _: &str) -> keyring::Result<String> {
        if !self.panicked.swap(true, Ordering::SeqCst) {
            panic!("driver leaked secret panic {LEAKY_SECRET}");
        }
        Ok("sk-recovered".to_owned())
    }

    fn set_password(&self, _: &str, _: &str, _: &str) -> keyring::Result<()> {
        Ok(())
    }

    fn delete_credential(&self, _: &str, _: &str) -> keyring::Result<()> {
        Ok(())
    }
}

#[test]
fn driver_panic_maps_to_credential_error_without_blocking_subsequent_calls() {
    let store = KeychainCredentialStore::with_driver(
        "zach-agent-test",
        Arc::new(PanicOnceDriver::default()),
    );
    block_on(async move {
        let err = store
            .get_secret("anthropic")
            .await
            .expect_err("后台驱动 panic 应映射为 CoreError::Credential");
        match &err {
            CoreError::Credential { message } => {
                assert!(
                    message.contains("钥匙串后台任务异常终止"),
                    "缺少任务异常终止提示：{message}"
                );
                assert!(
                    !message.contains(LEAKY_SECRET),
                    "panic 不得回显明文：{message}"
                );
            }
            other => panic!("预期 CoreError::Credential，实际：{other:?}"),
        }
        // tokio::sync::OwnedMutexGuard 在 panic 栈展开时正常释放，后续读写不会死锁或中毒。
        store
            .set_secret("anthropic", "sk-next".into())
            .await
            .expect("panic 后的写入应正常完成");
        let recovered = store
            .get_secret("anthropic")
            .await
            .expect("panic 后的读取应正常完成")
            .expect("应返回恢复后的密钥");
        assert_eq!(recovered.expose(), "sk-recovered");
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GateOp {
    Set,
    Delete,
}

struct GatedOpDriver {
    gate_on: GateOp,
    entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<mpsc::Receiver<()>>,
    log: Mutex<Vec<&'static str>>,
}

impl KeychainDriver for GatedOpDriver {
    fn get_password(&self, _: &str, _: &str) -> keyring::Result<String> {
        self.log.lock().expect("测试驱动锁中毒").push("get");
        Ok("sk-after".to_owned())
    }

    fn set_password(&self, _: &str, _: &str, _: &str) -> keyring::Result<()> {
        if self.gate_on == GateOp::Set {
            if let Some(tx) = self.entered.lock().expect("测试驱动锁中毒").take() {
                let _ = tx.send(());
            }
            let _ = self
                .release
                .lock()
                .expect("测试驱动锁中毒")
                .recv_timeout(Duration::from_secs(2));
        }
        self.log.lock().expect("测试驱动锁中毒").push("set");
        Ok(())
    }

    fn delete_credential(&self, _: &str, _: &str) -> keyring::Result<()> {
        if self.gate_on == GateOp::Delete {
            if let Some(tx) = self.entered.lock().expect("测试驱动锁中毒").take() {
                let _ = tx.send(());
            }
            let _ = self
                .release
                .lock()
                .expect("测试驱动锁中毒")
                .recv_timeout(Duration::from_secs(2));
        }
        self.log.lock().expect("测试驱动锁中毒").push("delete");
        Ok(())
    }
}

#[test]
fn set_maps_no_entry_and_cloned_stores_offload_and_serialize_all_ops() {
    let fault = Arc::new(FaultDriver::new(|| keyring::Error::NoEntry));
    let no_entry_store = KeychainCredentialStore::with_driver("zach-agent-test", fault);
    block_on(async {
        let err = no_entry_store
            .set_secret("anthropic", "sk-v".into())
            .await
            .expect_err("set_password 返回 NoEntry 不得吞错");
        assert!(
            matches!(
                &err,
                CoreError::Credential { message }
                    if message.contains("写入凭据") && message.contains("钥匙串中没有该条目")
            ),
            "实际错误：{err:?}"
        );
    });

    // 验证 set_secret 与 delete_secret 同样卸载到 spawn_blocking，且多份 Clone 间严格按序串行。
    for gate_on in [GateOp::Set, GateOp::Delete] {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let driver = Arc::new(GatedOpDriver {
            gate_on,
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
            log: Mutex::new(Vec::new()),
        });
        let base = KeychainCredentialStore::with_driver("zach-agent-test", driver.clone());
        let clone_a = base.clone();
        let clone_b = base.clone();
        let clone_c = base.clone();

        block_on(async move {
            let first = tokio::spawn(async move {
                match gate_on {
                    GateOp::Set => clone_a.set_secret("k", "sk-one".into()).await,
                    GateOp::Delete => clone_a.delete_secret("k").await,
                }
            });
            entered_rx.await.expect("首个操作应进入阻塞后端");
            assert_eq!(tokio::spawn(async { 7 }).await.unwrap(), 7);
            assert!(!first.is_finished(), "写/删阻塞调用不应占住异步执行器");

            let second = tokio::spawn(async move {
                match gate_on {
                    GateOp::Set => clone_b.delete_secret("k").await,
                    GateOp::Delete => clone_b.set_secret("k", "sk-two".into()).await,
                }
            });
            let third = tokio::spawn(async move { clone_c.get_secret("k").await });

            tokio::time::sleep(Duration::from_millis(60)).await;
            assert!(
                driver.log.lock().unwrap().is_empty(),
                "后续 Clone 调用不应越过仍在执行的门控调用"
            );

            release_tx.send(()).unwrap();
            assert_eq!(first.await.unwrap(), Ok(()));
            assert_eq!(second.await.unwrap(), Ok(()));
            assert_eq!(third.await.unwrap().unwrap().unwrap().expose(), "sk-after");

            let expected = match gate_on {
                GateOp::Set => vec!["set", "delete", "get"],
                GateOp::Delete => vec!["delete", "set", "get"],
            };
            assert_eq!(*driver.log.lock().unwrap(), expected);
        });
    }
}
