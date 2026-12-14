//! 受控只读 `attachment://` 协议与 `<db_parent>/attachments/` 托管根目录（ADR-0031）。

use std::borrow::Cow;
use std::fs;
use std::path::{Path, PathBuf};

use tauri::http::header::{CACHE_CONTROL, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS};
use tauri::http::{Method, Request, Response, StatusCode, Uri};

const CACHE_CONTROL_IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// 托管在 Tauri 状态中的附件物理根目录（固定绑定 SQLite 父目录下的 `attachments/`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentRoot(PathBuf);

impl AttachmentRoot {
    #[must_use]
    pub fn from_db_path(db_path: &Path) -> Self {
        let base = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        Self(base.join("attachments"))
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.0
    }
}

pub(crate) fn is_windows_reparse_point(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn parse_attachment_filename(uri: &Uri) -> Option<(&str, &'static str)> {
    if uri.query().is_some() {
        return None;
    }
    let raw = uri.to_string();
    if raw.contains('?') || raw.contains('#') {
        return None;
    }
    let valid_origin = matches!(
        (uri.scheme_str(), uri.authority().map(|a| a.as_str())),
        (Some("attachment"), Some("localhost")) | (Some("http"), Some("attachment.localhost"))
    );
    if !valid_origin {
        return None;
    }
    let filename = uri.path().strip_prefix('/')?;
    let (hex, ext) = filename.split_once('.')?;
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let content_type = match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        _ => return None,
    };
    Some((filename, content_type))
}

fn not_found_response() -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(CACHE_CONTROL, "no-store")
        .body(Cow::Borrowed(b"Not Found" as &[u8]))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(b"Not Found" as &[u8])))
}

/// 处理 `attachment://` 只读媒体请求：仅放行 `GET /{64位小写hex}.{png|jpg|webp|gif}`，
/// 非法、越权、符号链接或缺失一律返回零路径泄露的 `404`。
#[must_use]
pub fn handle_attachment_request(
    root_dir: Option<&Path>,
    request: &Request<Vec<u8>>,
) -> Response<Cow<'static, [u8]>> {
    if request.method() != Method::GET {
        return not_found_response();
    }
    let Some(root_dir) = root_dir else {
        return not_found_response();
    };
    let Some((filename, content_type)) = parse_attachment_filename(request.uri()) else {
        return not_found_response();
    };
    let target = root_dir.join(filename);
    let Ok(meta) = fs::symlink_metadata(&target) else {
        return not_found_response();
    };
    if !meta.file_type().is_file()
        || meta.file_type().is_symlink()
        || is_windows_reparse_point(&meta)
    {
        return not_found_response();
    }
    let Ok(bytes) = fs::read(&target) else {
        return not_found_response();
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, content_type)
        .header(CACHE_CONTROL, CACHE_CONTROL_IMMUTABLE)
        .header(X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| not_found_response())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::future::Future;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use agent_core::{CoreError, CredentialStore, SecretString};
    use agent_runtime::ChatRuntime;
    use storage_sqlite::SqliteStorage;
    use tauri::Manager;
    use tauri::http::{Method, Request, StatusCode};

    use super::*;

    const VALID_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn temp_dir(tag: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "zach-agent-proto-{tag}-{}-{id}",
            std::process::id()
        ))
    }

    fn make_req(method: Method, uri: &str) -> Request<Vec<u8>> {
        Request::builder()
            .method(method)
            .uri(uri)
            .body(Vec::new())
            .expect("构造测试 HTTP 请求失败")
    }

    fn get_resp(root: Option<&Path>, uri: &str) -> Response<Cow<'static, [u8]>> {
        handle_attachment_request(root, &make_req(Method::GET, uri))
    }

    fn hdr<'a>(
        resp: &'a Response<Cow<'static, [u8]>>,
        name: &tauri::http::HeaderName,
    ) -> Option<&'a str> {
        resp.headers().get(name).and_then(|v| v.to_str().ok())
    }

    fn assert_404_no_leak(resp: &Response<Cow<'static, [u8]>>, secret_root: &Path, case: &str) {
        assert_eq!(resp.status(), StatusCode::NOT_FOUND, "应返回 404：{case}");
        let body = String::from_utf8_lossy(resp.body());
        assert!(
            !body.contains(secret_root.to_string_lossy().as_ref()) && !body.contains("attachments"),
            "404 响应不得泄露物理路径：{case} -> {body}"
        );
        assert_eq!(hdr(resp, &X_CONTENT_TYPE_OPTIONS), Some("nosniff"));
    }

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

    #[test]
    fn attachment_protocol_serves_valid_get_with_immutable_headers_and_both_origins() {
        let root = temp_dir("ok");
        let db_path = root.join("data").join("zach-agent.sqlite");
        let _storage = SqliteStorage::open(&db_path).expect("打开 SQLite 失败");
        let att_root = AttachmentRoot::from_db_path(&db_path);
        assert_eq!(att_root.path(), root.join("data").join("attachments"));
        fs::create_dir_all(att_root.path()).expect("创建 attachments 目录失败");

        for (ext, mime) in [
            ("png", "image/png"),
            ("jpg", "image/jpeg"),
            ("webp", "image/webp"),
            ("gif", "image/gif"),
        ] {
            let payload = format!("payload-{ext}").into_bytes();
            fs::write(att_root.path().join(format!("{VALID_HEX}.{ext}")), &payload).unwrap();
            for url in [
                format!("attachment://localhost/{VALID_HEX}.{ext}"),
                format!("http://attachment.localhost/{VALID_HEX}.{ext}"),
            ] {
                let resp = get_resp(Some(att_root.path()), &url);
                assert_eq!(resp.status(), StatusCode::OK, "应放行：{url}");
                assert_eq!(resp.body().as_ref(), payload.as_slice());
                assert_eq!(hdr(&resp, &CONTENT_TYPE), Some(mime));
                assert_eq!(hdr(&resp, &CACHE_CONTROL), Some(CACHE_CONTROL_IMMUTABLE));
                assert_eq!(hdr(&resp, &X_CONTENT_TYPE_OPTIONS), Some("nosniff"));
            }
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn attachment_protocol_returns_404_for_invalid_methods_paths_queries_and_missing_files() {
        let root = temp_dir("deny");
        let att_dir = root.join("attachments");
        fs::create_dir_all(&att_dir).unwrap();
        let valid_file = att_dir.join(format!("{VALID_HEX}.png"));
        fs::write(&valid_file, b"png").unwrap();
        fs::write(att_dir.join(format!("{VALID_HEX}.svg")), b"<svg/>").unwrap();
        let dir_as_file = format!("{}0.png", &VALID_HEX[..63]);
        fs::create_dir_all(att_dir.join(&dir_as_file)).unwrap();

        for method in [Method::POST, Method::HEAD, Method::PUT, Method::DELETE] {
            let resp = handle_attachment_request(
                Some(&att_dir),
                &make_req(
                    method.clone(),
                    &format!("attachment://localhost/{VALID_HEX}.png"),
                ),
            );
            assert_404_no_leak(&resp, &att_dir, &format!("method={method}"));
        }

        let upper_hex = VALID_HEX.to_ascii_uppercase();
        let missing_hex = "f".repeat(64);
        let invalid_urls = [
            format!("attachment://localhost/{upper_hex}.png"),
            format!("attachment://localhost/{}.png", &VALID_HEX[..63]),
            format!("attachment://localhost/{VALID_HEX}a.png"),
            format!("attachment://localhost/{VALID_HEX}.svg"),
            format!("attachment://localhost/{VALID_HEX}.jpeg"),
            format!("attachment://localhost/{VALID_HEX}.PNG"),
            format!("attachment://localhost/{VALID_HEX}"),
            format!("attachment://localhost/{VALID_HEX}.png.exe"),
            format!("attachment://localhost/sub/{VALID_HEX}.png"),
            format!("attachment://localhost/../{VALID_HEX}.png"),
            format!("attachment://localhost/%2e%2e/{VALID_HEX}.png"),
            format!("attachment://localhost/%61{}.png", &VALID_HEX[1..]),
            format!("attachment://localhost/{VALID_HEX}.png?raw=1"),
            format!("attachment://localhost/{VALID_HEX}.png?"),
            format!("attachment://evil.com/{VALID_HEX}.png"),
            format!("https://attachment.localhost/{VALID_HEX}.png"),
            format!("http://attachment.localhost:8080/{VALID_HEX}.png"),
            format!("http://user@attachment.localhost/{VALID_HEX}.png"),
            format!("attachment://localhost/{missing_hex}.png"),
            format!("attachment://localhost/{dir_as_file}"),
        ];
        for url in invalid_urls {
            assert_404_no_leak(&get_resp(Some(&att_dir), &url), &att_dir, &url);
        }

        let no_root = get_resp(None, &format!("attachment://localhost/{VALID_HEX}.png"));
        assert_404_no_leak(&no_root, &att_dir, "missing root state");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn attachment_protocol_rejects_symlinks_and_reparse_points() {
        let root = temp_dir("symlink");
        let (att_dir, outside_dir) = (root.join("attachments"), root.join("outside"));
        fs::create_dir_all(&att_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();
        let outside_file = outside_dir.join("secret.png");
        fs::write(&outside_file, b"secret-bytes").unwrap();
        let check_404 = |hex: &str, case: &str| {
            let url = format!("attachment://localhost/{hex}.png");
            assert_404_no_leak(&get_resp(Some(&att_dir), &url), &att_dir, case);
        };

        #[cfg(unix)]
        {
            let link_hex = "a".repeat(64);
            std::os::unix::fs::symlink(&outside_file, att_dir.join(format!("{link_hex}.png")))
                .unwrap();
            check_404(&link_hex, "unix file symlink");
        }
        #[cfg(windows)]
        {
            let link_hex = "a".repeat(64);
            let link_path = att_dir.join(format!("{link_hex}.png"));
            match std::os::windows::fs::symlink_file(&outside_file, &link_path) {
                Ok(()) => {
                    let meta = fs::symlink_metadata(&link_path).unwrap();
                    assert!(meta.file_type().is_symlink() && is_windows_reparse_point(&meta));
                    check_404(&link_hex, "windows file symlink");
                }
                Err(err) if err.raw_os_error() == Some(1314) => {}
                Err(err) => panic!("创建 Windows 符号链接失败：{err}"),
            }
            let junc_hex = "b".repeat(64);
            let junc_path = att_dir.join(format!("{junc_hex}.png"));
            let out = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junc_path)
                .arg(&outside_dir)
                .output()
                .expect("执行 mklink /J 失败");
            assert!(out.status.success(), "mklink /J 失败：{out:?}");
            assert!(is_windows_reparse_point(
                &fs::symlink_metadata(&junc_path).unwrap()
            ));
            check_404(&junc_hex, "windows junction reparse point");
            let _ = fs::remove_dir(&junc_path);
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn configure_builder_preserves_managed_attachment_root_for_db_parent() {
        let root = temp_dir("builder");
        let cfg_dir = root.join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        let db_path = root.join("isolated-data").join("zach-agent.sqlite");
        let runtime = ChatRuntime::new(cfg_dir, Arc::new(DummyCreds)).unwrap();
        let app = crate::configure_builder(
            tauri::test::mock_builder().manage(AttachmentRoot::from_db_path(&db_path)),
            Some(runtime),
        )
        .build(tauri::generate_context!())
        .expect("构建 mock 应用失败");
        assert_eq!(
            app.state::<AttachmentRoot>().path(),
            root.join("isolated-data").join("attachments")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
