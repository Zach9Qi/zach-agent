#![cfg(test)]
//! `crates/agent-runtime/src/runtime` 单元测试入口与共享测试夹具。

mod approval_and_locks;
mod config_and_cost;
mod image_budget_and_scaling;
mod image_cache_and_snapshot;
mod image_intake_and_hydration;
mod memory_storage_parity;
mod slot_guards;
mod snapshot_and_rewind;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::{BoxFuture, CoreError, CredentialStore, SecretString};

use crate::dto::ChatStreamEnvelope;

use super::{ChatRuntime, StreamSink};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(tag: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zach-agent-t048-{tag}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("创建临时测试目录失败");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[derive(Default)]
struct MapCredentials {
    entries: Mutex<HashMap<String, SecretString>>,
    fail_delete: Mutex<bool>,
}

impl MapCredentials {
    fn with_key(key: &str, value: &str) -> Arc<Self> {
        let store = Self::default();
        store
            .entries
            .lock()
            .expect("锁中毒")
            .insert(key.to_owned(), SecretString::new(value));
        Arc::new(store)
    }

    fn set_fail_delete(&self, fail: bool) {
        *self.fail_delete.lock().expect("锁中毒") = fail;
    }
}

impl CredentialStore for MapCredentials {
    fn get_secret<'a>(
        &'a self,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<SecretString>, CoreError>> {
        let val = self.entries.lock().expect("锁中毒").get(key).cloned();
        Box::pin(async move { Ok(val) })
    }

    fn set_secret<'a>(
        &'a self,
        key: &'a str,
        secret: SecretString,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        self.entries
            .lock()
            .expect("锁中毒")
            .insert(key.to_owned(), secret);
        Box::pin(async { Ok(()) })
    }

    fn delete_secret<'a>(&'a self, key: &'a str) -> BoxFuture<'a, Result<(), CoreError>> {
        if *self.fail_delete.lock().expect("锁中毒") {
            return Box::pin(async {
                Err(CoreError::Credential {
                    message: "模拟钥匙串删除失败".into(),
                })
            });
        }
        self.entries.lock().expect("锁中毒").remove(key);
        Box::pin(async { Ok(()) })
    }
}

fn build_test_runtime(dir: &TempTestDir, creds: Arc<dyn CredentialStore>) -> ChatRuntime {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 HTTP 客户端失败");
    ChatRuntime::with_components(dir.path().to_path_buf(), creds, client)
        .expect("构造测试 ChatRuntime 失败")
}

struct VecStreamSink(Arc<Mutex<Vec<ChatStreamEnvelope>>>);

impl StreamSink for VecStreamSink {
    fn send(&self, envelope: ChatStreamEnvelope) -> Result<(), String> {
        self.0.lock().expect("锁中毒").push(envelope);
        Ok(())
    }
}

fn collect_channel() -> (Arc<dyn StreamSink>, Arc<Mutex<Vec<ChatStreamEnvelope>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink: Arc<dyn StreamSink> = Arc::new(VecStreamSink(Arc::clone(&events)));
    (sink, events)
}
