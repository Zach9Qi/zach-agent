//! 桌面端原生图片选图框与窗口拖放订阅桥接。
//!
//! 仅承担 `tauri_plugin_dialog` 模态选图回调桥接、`WindowEvent::DragDrop` 监听与 `Channel<ImageDropEventDto>`
//! 状态管理；全部路径安全边界、链接防穿透与图元校验均委托 `ChatRuntime::intake_image_files` 执行。

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use agent_runtime::{
    ChatRuntime, ImageDropEventDto, IpcError, PickImageFilesInput, PickedImageFilesDto,
};
use tauri::ipc::Channel;
use tauri::{AppHandle, DragDropEvent, Manager, Runtime};
use tauri_plugin_dialog::{DialogExt, FilePath};

const PICKER_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];

/// 单槽管理窗口拖放订阅通道，重订阅时覆盖旧通道且不泄漏监听。
#[derive(Default)]
pub struct ImageDropSubscription {
    channel: Mutex<Option<Channel<ImageDropEventDto>>>,
}

impl ImageDropSubscription {
    fn lock_channel(&self) -> MutexGuard<'_, Option<Channel<ImageDropEventDto>>> {
        match self.channel.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub fn subscribe(&self, channel: Channel<ImageDropEventDto>) {
        *self.lock_channel() = Some(channel);
    }

    #[must_use]
    pub fn has_listener(&self) -> bool {
        self.lock_channel().is_some()
    }

    pub fn emit(&self, event: ImageDropEventDto) {
        let mut guard = self.lock_channel();
        let Some(channel) = guard.as_ref() else {
            return;
        };
        if channel.send(event).is_err() {
            *guard = None;
        }
    }
}

/// 在拉起原生文件选择框之前先校验 `maxCount` 下限。
pub fn validate_pick_max_count(max_count: Option<u32>) -> Result<(), IpcError> {
    if matches!(max_count, Some(0)) {
        return Err(IpcError::invalid_input("maxCount 必须至少为 1"));
    }
    Ok(())
}

async fn intake_paths_blocking<R: Runtime>(
    app: &AppHandle<R>,
    paths: Vec<PathBuf>,
    max_count: Option<u32>,
) -> Result<PickedImageFilesDto, IpcError> {
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(runtime) = handle.try_state::<ChatRuntime>() else {
            return Err(IpcError::internal_error("桌面运行时尚未就绪"));
        };
        runtime.intake_image_files(&paths, max_count)
    })
    .await
    .map_err(|err| IpcError::internal_error(format!("图片安全读取任务失败：{err}")))?
}

/// 打开原生系统多选图片对话框并将选中本地文件经 `agent-runtime` 校验读取。
pub async fn pick_image_files_via_dialog<R: Runtime>(
    app: &AppHandle<R>,
    input: PickImageFilesInput,
) -> Result<PickedImageFilesDto, IpcError> {
    validate_pick_max_count(input.max_count)?;

    let (tx, mut rx) = tauri::async_runtime::channel::<Option<Vec<FilePath>>>(1);
    app.dialog()
        .file()
        .add_filter("图片文件", PICKER_IMAGE_EXTENSIONS)
        .pick_files(move |selected| {
            drop(tx.try_send(selected));
        });

    let Some(Some(selected_paths)) = rx.recv().await else {
        return Ok(PickedImageFilesDto::default());
    };

    let mut local_paths = Vec::with_capacity(selected_paths.len());
    let mut non_local_errors = Vec::new();
    for file_path in selected_paths {
        match file_path.into_path() {
            Ok(path) => local_paths.push(path),
            Err(_) => non_local_errors.push("仅支持本地磁盘图片文件".to_owned()),
        }
    }

    let non_local_rejected = u32::try_from(non_local_errors.len()).unwrap_or(u32::MAX);
    if local_paths.is_empty() {
        return Ok(PickedImageFilesDto {
            files: Vec::new(),
            rejected_count: non_local_rejected,
            errors: non_local_errors,
        });
    }

    let mut picked = intake_paths_blocking(app, local_paths, input.max_count).await?;
    picked.rejected_count = picked.rejected_count.saturating_add(non_local_rejected);
    picked.errors.extend(non_local_errors);
    Ok(picked)
}

/// 将 `WindowEvent::DragDrop` 转为前端 `ImageDropEventDto` 并推送至当前订阅通道。
pub fn handle_window_drag_drop<R: Runtime>(app: &AppHandle<R>, event: &DragDropEvent) {
    match event {
        DragDropEvent::Enter { .. } => {
            if let Some(sub) = app.try_state::<ImageDropSubscription>() {
                sub.emit(ImageDropEventDto::Enter);
            }
        }
        DragDropEvent::Leave => {
            if let Some(sub) = app.try_state::<ImageDropSubscription>() {
                sub.emit(ImageDropEventDto::Leave);
            }
        }
        DragDropEvent::Over { .. } => {}
        DragDropEvent::Drop { paths, .. } => {
            let Some(sub) = app.try_state::<ImageDropSubscription>() else {
                return;
            };
            if !sub.has_listener() {
                return;
            }
            if paths.is_empty() {
                sub.emit(ImageDropEventDto::Drop {
                    files: Vec::new(),
                    rejected_count: 0,
                    errors: Vec::new(),
                });
                return;
            }
            let drop_paths = paths.clone();
            let app_handle = app.clone();
            drop(tauri::async_runtime::spawn(async move {
                let result = intake_paths_blocking(&app_handle, drop_paths.clone(), None).await;
                let Some(sub) = app_handle.try_state::<ImageDropSubscription>() else {
                    return;
                };
                let payload = match result {
                    Ok(picked) => ImageDropEventDto::Drop {
                        files: picked.files,
                        rejected_count: picked.rejected_count,
                        errors: picked.errors,
                    },
                    Err(err) => ImageDropEventDto::Drop {
                        files: Vec::new(),
                        rejected_count: u32::try_from(drop_paths.len()).unwrap_or(u32::MAX),
                        errors: vec![err.message],
                    },
                };
                sub.emit(payload);
            }));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use agent_core::{CoreError, CredentialStore, SecretString};
    use agent_runtime::{ChatRuntime, ImageDropEventDto};
    use tauri::ipc::{Channel, InvokeResponseBody};
    use tauri::{DragDropEvent, Manager, PhysicalPosition};

    use super::{ImageDropSubscription, handle_window_drag_drop, validate_pick_max_count};

    #[derive(Debug)]
    struct DummyCreds;

    impl CredentialStore for DummyCreds {
        fn get_secret<'a>(
            &'a self,
            _account: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<Option<SecretString>, CoreError>> + Send + 'a>>
        {
            Box::pin(async { Ok(None) })
        }

        fn set_secret<'a>(
            &'a self,
            _account: &'a str,
            _secret: SecretString,
        ) -> Pin<Box<dyn Future<Output = Result<(), CoreError>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn delete_secret<'a>(
            &'a self,
            _account: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<(), CoreError>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
    }

    fn png_header_bytes() -> Vec<u8> {
        let mut bytes = vec![
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x03, 8, 2, 0, 0, 0, 0, 0, 0, 0,
        ];
        bytes.extend_from_slice(&[0; 16]);
        bytes
    }

    #[test]
    fn validate_pick_max_count_rejects_zero_and_accepts_none_or_positive() {
        assert!(validate_pick_max_count(Some(0)).is_err());
        assert!(validate_pick_max_count(None).is_ok());
        assert!(validate_pick_max_count(Some(1)).is_ok());
    }

    #[test]
    fn image_drop_subscription_resubscribe_overwrites_old_channel_and_clears_failed_channel() {
        let sub = ImageDropSubscription::default();
        assert!(!sub.has_listener());

        let first_events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let first_sink = Arc::clone(&first_events);
        let ch1: Channel<ImageDropEventDto> = Channel::new(move |body| {
            if let InvokeResponseBody::Json(raw) = body {
                first_sink.lock().unwrap().push(raw);
            }
            Ok(())
        });

        let second_events: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let second_sink = Arc::clone(&second_events);
        let ch2: Channel<ImageDropEventDto> = Channel::new(move |body| {
            if let InvokeResponseBody::Json(raw) = body {
                second_sink.lock().unwrap().push(raw);
            }
            Ok(())
        });

        sub.subscribe(ch1);
        assert!(sub.has_listener());
        sub.emit(ImageDropEventDto::Enter);
        assert_eq!(first_events.lock().unwrap().len(), 1);

        // 重订阅必须覆盖旧通道，仅向新通道推送后续事件。
        sub.subscribe(ch2);
        sub.emit(ImageDropEventDto::Leave);
        assert_eq!(first_events.lock().unwrap().len(), 1);
        assert_eq!(second_events.lock().unwrap().len(), 1);
        assert!(second_events.lock().unwrap()[0].contains("\"leave\""));

        // 通道失效返回 Err 时应自动摘除监听，避免向关闭窗口重复发送。
        let failing: Channel<ImageDropEventDto> =
            Channel::new(|_| Err(tauri::Error::AssetNotFound("closed".into())));
        sub.subscribe(failing);
        sub.emit(ImageDropEventDto::Enter);
        assert!(!sub.has_listener());
    }

    #[test]
    fn handle_window_drag_drop_processes_enter_over_leave_and_validated_drop() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("zach-agent-drag-drop-{nanos}"));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let png_path = temp_dir.join("shot.png");
        std::fs::write(&png_path, png_header_bytes()).unwrap();
        let bad_path = PathBuf::from("relative/shot.png");

        let app = tauri::test::mock_app();
        let runtime = ChatRuntime::new(temp_dir.clone(), Arc::new(DummyCreds)).unwrap();
        app.manage(runtime);
        app.manage(ImageDropSubscription::default());

        let (tx, rx) = mpsc::channel::<String>();
        let ch: Channel<ImageDropEventDto> = Channel::new(move |body| {
            if let InvokeResponseBody::Json(raw) = body {
                let _ = tx.send(raw);
            }
            Ok(())
        });
        app.state::<ImageDropSubscription>().subscribe(ch);

        let pos = PhysicalPosition::new(10.0, 20.0);
        handle_window_drag_drop(
            app.handle(),
            &DragDropEvent::Enter {
                paths: vec![png_path.clone()],
                position: pos,
            },
        );
        handle_window_drag_drop(app.handle(), &DragDropEvent::Over { position: pos });
        handle_window_drag_drop(
            app.handle(),
            &DragDropEvent::Drop {
                paths: Vec::new(),
                position: pos,
            },
        );
        handle_window_drag_drop(
            app.handle(),
            &DragDropEvent::Drop {
                paths: vec![png_path, bad_path],
                position: pos,
            },
        );
        handle_window_drag_drop(app.handle(), &DragDropEvent::Leave);

        let mut received = Vec::new();
        for _ in 0..4 {
            received.push(rx.recv_timeout(Duration::from_secs(5)).unwrap());
        }
        assert!(received.iter().any(|r| r.contains("\"enter\"")));
        assert!(received.iter().any(|r| r.contains("\"leave\"")));
        assert!(
            received.iter().any(|r| r.contains("\"drop\"")
                && r.contains("shot.png")
                && r.contains("\"rejectedCount\":1")),
            "Drop 事件应经 agent-runtime 安全读取并返回 1 张合法图片 + 1 条拒绝：{received:?}"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
