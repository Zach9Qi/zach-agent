//! T-012 对话桥接与最小运行时行为集成测试。
//!
//! 全程使用共享本地 HTTP/SSE mock server、内存/故障 `MockCredDriver` 与临时配置目录，
//! 零外网请求、不读写宿主机真实钥匙串与用户配置目录。

mod billing;
mod cancel_and_panics;
mod config_and_recovery;
mod delete_races;
mod image_attachments;
mod live_progress;
mod rewind;
mod streaming_and_errors;
mod support;
mod tools;
