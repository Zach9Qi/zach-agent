//! 主窗口导航拦截：WebView 内的 `<a href>` 与脚本跳转只允许留在应用自身来源，
//! 外部链接一律交给前端 `src/services/opener.ts` 经 opener 插件在系统浏览器中打开。

use tauri::Url;

/// 生产态应用来源：macOS/Linux 为 `tauri://localhost`，Windows 为 `http(s)://tauri.localhost`
/// （`https` 对应 `useHttpsScheme`）。端口为 `None` 表示 URL 未写端口或写的是协议默认端口。
const PRODUCTION_ORIGINS: &[(&str, &str, Option<u16>)] = &[
    ("tauri", "localhost", None),
    ("http", "tauri.localhost", None),
    ("https", "tauri.localhost", None),
];

/// 开发态 `tauri.conf.json` 的 `devUrl`，只在 debug 构建放行。
const DEV_ORIGIN: (&str, &str, Option<u16>) = ("http", "127.0.0.1", Some(1420));

/// 判断导航目标是否属于应用自身来源。按 (scheme, host, port) 三元组精确比较，
/// 不做前缀匹配，因此 `tauri.localhost.evil.com`、`127.0.0.1:1420@evil.com` 都不会放行。
pub fn is_app_navigation(url: &Url) -> bool {
    matches_app_origin(url, cfg!(debug_assertions))
}

fn matches_app_origin(url: &Url, allow_dev_origin: bool) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let origin = (url.scheme(), host, url.port());
    PRODUCTION_ORIGINS.contains(&origin) || (allow_dev_origin && origin == DEV_ORIGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> Url {
        Url::parse(raw).unwrap_or_else(|err| panic!("测试样例 {raw} 解析失败：{err}"))
    }

    #[test]
    fn production_origins_are_allowed() {
        for raw in [
            "tauri://localhost/",
            "http://tauri.localhost/",
            "https://tauri.localhost/x",
            "https://tauri.localhost:443/settings?tab=general#top",
        ] {
            assert!(is_app_navigation(&parse(raw)), "应放行应用来源：{raw}");
            assert!(
                matches_app_origin(&parse(raw), false),
                "release 构建同样放行生产来源：{raw}"
            );
        }
    }

    #[test]
    fn dev_origin_is_allowed_only_in_debug_builds() {
        let dev = parse("http://127.0.0.1:1420/");
        assert_eq!(is_app_navigation(&dev), cfg!(debug_assertions));
        assert!(matches_app_origin(&dev, true));
        assert!(
            !matches_app_origin(&dev, false),
            "release 构建不得放行 devUrl"
        );
    }

    #[test]
    fn external_and_lookalike_origins_are_rejected() {
        for raw in [
            "https://example.com/",
            "http://tauri.localhost.evil.com/",
            "http://127.0.0.1:1420@evil.com/",
            "http://127.0.0.1:1421/",
            "http://localhost:1420/",
            "http://tauri.localhost:8080/",
            "https://127.0.0.1:1420/",
            "tauri://evil.com/",
            "file:///C:/Windows/System32/drivers/etc/hosts",
            "data:text/html,hi",
            "javascript:alert(1)",
            "about:blank",
        ] {
            let url = parse(raw);
            assert!(!is_app_navigation(&url), "应拒绝外部或仿冒来源：{raw}");
            assert!(
                !matches_app_origin(&url, true),
                "即便 debug 放行 devUrl 也应拒绝：{raw}"
            );
        }
    }
}
