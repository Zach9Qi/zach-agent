//! 凭据脱敏字符串原语。

use std::fmt;

use serde::Deserialize;

/// 承载敏感凭据的字符串包装，避免经日志、Trace 或序列化意外泄露明文。
///
/// 有意不衍生 `Serialize`，防止被直接序列化进持久化记录或前端响应。
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct SecretString {
    inner: String,
}

impl SecretString {
    /// 从明文构造 `SecretString`。
    #[must_use]
    pub fn new(secret: impl Into<String>) -> Self {
        Self {
            inner: secret.into(),
        }
    }

    /// 显式暴露内部明文，仅应在拼装认证头或写入钥匙串的瞬间调用。
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.inner
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        // 借助 `String::into_bytes` 原地复用堆缓冲并用安全 `Vec::fill(0)` 清零，
        // `black_box` 阻止编译器将死存储清零优化掉。
        let mut bytes = std::mem::take(&mut self.inner).into_bytes();
        let cap = bytes.capacity();
        bytes.resize(cap, 0);
        bytes.fill(0);
        std::hint::black_box(bytes.as_mut_slice());
    }
}
