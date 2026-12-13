//! 桌面端原生图片选图框与受控路径读图桥接。
//!
//! 仅承担 `tauri_plugin_dialog` 模态选图回调与 `read_image_files` 路径入参桥接；
//! 全部路径安全边界、链接防穿透与图元校验均委托 `ChatRuntime::intake_image_files` 执行。

use std::path::PathBuf;

use agent_runtime::{
    ChatRuntime, IpcError, PickImageFilesInput, PickedImageFilesDto, ReadImageFilesInput,
};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_dialog::{DialogExt, FilePath};

const PICKER_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif"];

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

/// 读取原生拖放事件传入的本地图片路径列表并委托 `agent-runtime` 执行安全校验。
pub async fn read_image_files_from_paths<R: Runtime>(
    app: &AppHandle<R>,
    input: ReadImageFilesInput,
) -> Result<PickedImageFilesDto, IpcError> {
    validate_pick_max_count(input.max_count)?;
    if input.paths.is_empty() {
        return Ok(PickedImageFilesDto::default());
    }
    let paths: Vec<PathBuf> = input.paths.into_iter().map(PathBuf::from).collect();
    intake_paths_blocking(app, paths, input.max_count).await
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use agent_core::{CoreError, CredentialStore, SecretString};
    use agent_runtime::{ChatRuntime, IpcErrorCode, ReadImageFilesInput};
    use tauri::Manager;

    use super::{read_image_files_from_paths, validate_pick_max_count};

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

    #[tokio::test]
    async fn read_image_files_from_paths_validates_max_count_empty_and_safe_paths() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let temp_dir = std::env::temp_dir().join(format!("zach-agent-read-img-{nanos}"));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let png_path = temp_dir.join("shot.png");
        std::fs::write(&png_path, png_header_bytes()).unwrap();

        let app = tauri::test::mock_app();
        let runtime = ChatRuntime::new(temp_dir.clone(), Arc::new(DummyCreds)).unwrap();
        app.manage(runtime);

        let err = read_image_files_from_paths(
            app.handle(),
            ReadImageFilesInput {
                paths: vec![png_path.to_string_lossy().into_owned()],
                max_count: Some(0),
            },
        )
        .await
        .unwrap_err();
        assert_eq!(err.code, IpcErrorCode::InvalidInput);

        let empty = read_image_files_from_paths(
            app.handle(),
            ReadImageFilesInput {
                paths: Vec::new(),
                max_count: None,
            },
        )
        .await
        .unwrap();
        assert!(empty.files.is_empty());
        assert_eq!(empty.rejected_count, 0);

        let picked = read_image_files_from_paths(
            app.handle(),
            ReadImageFilesInput {
                paths: vec![
                    png_path.to_string_lossy().into_owned(),
                    "relative/shot.png".to_owned(),
                ],
                max_count: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(picked.files.len(), 1);
        assert_eq!(picked.files[0].media_type, "image/png");
        assert_eq!((picked.files[0].width, picked.files[0].height), (2, 3));
        assert_eq!(picked.rejected_count, 1);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
