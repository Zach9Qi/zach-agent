//! 受控图片导出宿主桥接：剪贴板延迟装配与原图另存为系统对话框。

use std::borrow::Cow;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use agent_core::ImageFormat;
use agent_runtime::{
    ChatRuntime, CopyImageInput, DecodedRgbaImage, IpcError, SaveImageAck, SaveImageInput,
    build_suggested_image_filename,
};
use arboard::{Clipboard, ImageData};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_dialog::{DialogExt, FilePath};

use crate::attachment_protocol::is_windows_reparse_point;

static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

trait RgbaClipboardHandle: Send {
    fn write_rgba(&mut self, img: &DecodedRgbaImage) -> Result<(), String>;
}

struct ArboardClipboardHandle(Clipboard);

impl RgbaClipboardHandle for ArboardClipboardHandle {
    fn write_rgba(&mut self, img: &DecodedRgbaImage) -> Result<(), String> {
        let data = ImageData {
            width: img.width,
            height: img.height,
            bytes: Cow::Borrowed(&img.rgba_bytes),
        };
        self.0.set_image(data).map_err(|err| err.to_string())
    }
}

/// 延迟初始化的系统剪贴板状态：无头 CI 不触碰显示服务，桌面运行期由互斥锁串行写入。
#[derive(Default)]
pub struct SystemClipboard {
    inner: Arc<Mutex<Option<Box<dyn RgbaClipboardHandle>>>>,
}

impl SystemClipboard {
    async fn set_rgba_image(&self, img: DecodedRgbaImage) -> Result<(), IpcError> {
        let state = Arc::clone(&self.inner);
        tauri::async_runtime::spawn_blocking(move || {
            Self::write_with_factory(&state, &img, || {
                Clipboard::new()
                    .map(|cb| Box::new(ArboardClipboardHandle(cb)) as Box<dyn RgbaClipboardHandle>)
                    .map_err(|err| err.to_string())
            })
        })
        .await
        .map_err(|err| IpcError::internal_error(format!("剪贴板后台任务失败：{err}")))?
    }

    fn write_with_factory<F>(
        state: &Mutex<Option<Box<dyn RgbaClipboardHandle>>>,
        img: &DecodedRgbaImage,
        factory: F,
    ) -> Result<(), IpcError>
    where
        F: FnOnce() -> Result<Box<dyn RgbaClipboardHandle>, String>,
    {
        let mut guard = state.lock().unwrap_or_else(|err| err.into_inner());
        if guard.is_none() {
            let handle = factory()
                .map_err(|err| IpcError::internal_error(format!("初始化系统剪贴板失败：{err}")))?;
            *guard = Some(handle);
        }
        let Some(handle) = guard.as_mut() else {
            return Err(IpcError::internal_error("系统剪贴板句柄未就绪"));
        };
        if let Err(err) = handle.write_rgba(img) {
            *guard = None;
            return Err(IpcError::internal_error(format!(
                "写入系统剪贴板失败：{err}"
            )));
        }
        Ok(())
    }

    /// 在应用退出事件期间显式释放剪贴板句柄（兼顾 Linux X11/Wayland 所有权生命周期）。
    pub fn clear_for_exit(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        drop(guard.take());
    }
}

fn save_dialog_filter(format: ImageFormat) -> (&'static str, &'static [&'static str]) {
    match format {
        ImageFormat::Png => ("PNG 图片", &["png"]),
        ImageFormat::Jpeg => ("JPG 图片", &["jpg", "jpeg"]),
        ImageFormat::Webp => ("WEBP 图片", &["webp"]),
        ImageFormat::Gif => ("GIF 图片", &["gif"]),
    }
}

/// 校验并解码图片原件为 RGBA8 后写入系统剪贴板。
pub async fn copy_image_to_clipboard<R: Runtime>(
    app: &AppHandle<R>,
    input: CopyImageInput,
) -> Result<(), IpcError> {
    let Some(runtime) = app.try_state::<ChatRuntime>() else {
        return Err(IpcError::internal_error("桌面运行时尚未就绪"));
    };
    let Some(clipboard) = app.try_state::<SystemClipboard>() else {
        return Err(IpcError::internal_error("系统剪贴板尚未就绪"));
    };
    let decoded = runtime
        .decode_attachment_for_clipboard(&input.source)
        .await?;
    clipboard.set_rgba_image(decoded).await
}

/// 先校验并读取原图字节，再拉起原生系统保存对话框原样落盘。
pub async fn save_image_via_dialog<R: Runtime>(
    app: &AppHandle<R>,
    input: SaveImageInput,
) -> Result<SaveImageAck, IpcError> {
    let Some(runtime) = app.try_state::<ChatRuntime>() else {
        return Err(IpcError::internal_error("桌面运行时尚未就绪"));
    };
    let verified = runtime.load_verified_attachment(&input.source).await?;
    let suggested =
        build_suggested_image_filename(input.suggested_name.as_deref(), verified.format);
    let (filter_label, filter_exts) = save_dialog_filter(verified.format);

    let (tx, mut rx) = tauri::async_runtime::channel::<Option<FilePath>>(1);
    app.dialog()
        .file()
        .add_filter(filter_label, filter_exts)
        .set_file_name(&suggested)
        .save_file(move |selected| {
            drop(tx.try_send(selected));
        });

    let Some(Some(file_path)) = rx.recv().await else {
        return Ok(SaveImageAck { saved: false });
    };
    let path = file_path
        .into_path()
        .map_err(|_| IpcError::invalid_input("仅支持保存到本地磁盘路径"))?;

    tauri::async_runtime::spawn_blocking(move || write_verified_image_file(&path, &verified.bytes))
        .await
        .map_err(|err| IpcError::internal_error(format!("保存图片后台任务失败：{err}")))??;

    Ok(SaveImageAck { saved: true })
}

fn write_verified_image_file(target: &Path, bytes: &[u8]) -> Result<(), IpcError> {
    let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return Err(IpcError::invalid_input("无效的保存目录"));
    };
    match fs::symlink_metadata(target) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || is_windows_reparse_point(&meta) {
                return Err(IpcError::invalid_input("拒绝写入符号链接或重解析点目标"));
            }
            if !meta.is_file() {
                return Err(IpcError::invalid_input("目标路径不是可写入的常规文件"));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => {
            return Err(IpcError::internal_error(format!(
                "检查保存目标路径失败：{err}"
            )));
        }
    }

    let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".zach-img-{}.{seq}.tmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, target)?;
        Ok(())
    })();

    if let Err(err) = write_res {
        drop(fs::remove_file(&tmp));
        return Err(IpcError::internal_error(format!("保存图片文件失败：{err}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use agent_core::ImageFormat;
    use agent_runtime::{DecodedRgbaImage, IpcErrorCode};
    use tauri::Manager;

    use super::{
        RgbaClipboardHandle, SystemClipboard, save_dialog_filter, write_verified_image_file,
    };

    struct MockClipboard {
        fail_next: bool,
        writes: Arc<AtomicUsize>,
        drops: Arc<AtomicUsize>,
    }

    impl Drop for MockClipboard {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl RgbaClipboardHandle for MockClipboard {
        fn write_rgba(&mut self, _img: &DecodedRgbaImage) -> Result<(), String> {
            if self.fail_next {
                return Err("模拟剪贴板断开".into());
            }
            self.writes.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zach-agent-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("创建临时测试目录失败");
        dir
    }

    #[test]
    fn clipboard_recovers_on_error_and_exit_event_releases_handle() {
        let state: Mutex<Option<Box<dyn RgbaClipboardHandle>>> = Mutex::new(None);
        let writes = Arc::new(AtomicUsize::new(0));
        let drops = Arc::new(AtomicUsize::new(0));
        let img = DecodedRgbaImage {
            width: 1,
            height: 1,
            rgba_bytes: vec![255, 0, 0, 255],
        };

        let first = SystemClipboard::write_with_factory(&state, &img, || {
            Ok(Box::new(MockClipboard {
                fail_next: true,
                writes: Arc::clone(&writes),
                drops: Arc::clone(&drops),
            }))
        });
        assert_eq!(first.unwrap_err().code, IpcErrorCode::InternalError);
        assert!(state.lock().unwrap().is_none(), "写入失败必须释放旧句柄");
        assert_eq!(drops.load(Ordering::SeqCst), 1);

        let sys = SystemClipboard::default();
        let second = SystemClipboard::write_with_factory(&sys.inner, &img, || {
            Ok(Box::new(MockClipboard {
                fail_next: false,
                writes: Arc::clone(&writes),
                drops: Arc::clone(&drops),
            }))
        });
        assert!(second.is_ok(), "应能重建剪贴板句柄并写入成功");
        assert_eq!(writes.load(Ordering::SeqCst), 1);
        assert_eq!(drops.load(Ordering::SeqCst), 1);

        let app = tauri::test::mock_app();
        app.manage(sys);
        crate::handle_run_event(app.handle(), &tauri::RunEvent::Exit);
        assert_eq!(
            drops.load(Ordering::SeqCst),
            2,
            "RunEvent::Exit 必须调用 clear_for_exit 并析构剪贴板句柄"
        );
        assert!(
            app.state::<SystemClipboard>()
                .inner
                .lock()
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn save_filter_includes_jpeg_and_write_handles_long_names_empty_parent_and_links() {
        assert_eq!(
            save_dialog_filter(ImageFormat::Jpeg),
            ("JPG 图片", &["jpg", "jpeg"][..])
        );

        let rel_err = write_verified_image_file(Path::new("orphan.png"), b"X")
            .expect_err("空父目录相对路径必须被拒绝");
        assert_eq!(rel_err.code, IpcErrorCode::InvalidInput);

        let dir = temp_dir("img-save");
        let target = dir.join("saved.png");
        write_verified_image_file(&target, b"PNG_EXACT_BYTES").expect("写入常规文件应成功");
        assert_eq!(std::fs::read(&target).unwrap(), b"PNG_EXACT_BYTES");

        write_verified_image_file(&target, b"OVERWRITTEN").expect("覆盖常规文件应成功");
        assert_eq!(std::fs::read(&target).unwrap(), b"OVERWRITTEN");

        let long_name = format!("{}.png", "a".repeat(180));
        let long_target = dir.join(long_name);
        write_verified_image_file(&long_target, b"LONG_OK")
            .expect("184 字节文件名不应因临时文件名超限失败");
        assert_eq!(std::fs::read(&long_target).unwrap(), b"LONG_OK");

        let real_dir = dir.join("real");
        std::fs::create_dir_all(&real_dir).unwrap();
        let link_target = dir.join("link.png");

        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &link_target.to_string_lossy(),
                    &real_dir.to_string_lossy(),
                ])
                .status()
                .unwrap();
            assert!(status.success());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&target, &link_target).unwrap();
        }

        let err = write_verified_image_file(&link_target, b"X")
            .expect_err("符号链接或重解析点目标必须被拒绝");
        assert_eq!(err.code, IpcErrorCode::InvalidInput);
        drop(std::fs::remove_dir_all(&dir));
    }
}
