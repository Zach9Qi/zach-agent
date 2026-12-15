//! HTTP `Retry-After` 与主流模型网关限流重置头解析（ADR-0034 第 1 节）。
//!
//! - [`parse_retry_after_ms`]：用于 `CoreError::Provider.retry_after_ms`，完整保留 >60s 的上游等待时长
//!   （仅做 24 小时防溢出封顶），由上层 `RetryPolicy` 统一执行 60s 封顶快败裁决；
//! - [`parse_retry_after`]：保留给非流式 `list_models` GET 短重试使用（300s 封顶）。

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::header::{HeaderMap, RETRY_AFTER};

/// `Retry-After` 供 `list_models` 短重试使用的最大允许等待秒数（300 秒封顶）。
pub const MAX_RETRY_AFTER_SECS: u64 = 300;

/// 传输层保留上游 `retry_after_ms` 的防溢出安全上限（24 小时，远大于 60s 快败阈值）。
pub const MAX_PARSED_RETRY_AFTER_MS: u64 = 24 * 60 * 60 * 1_000;

/// 解析 HTTP `Retry-After` 秒数头（支持非负整数与有限浮点数，封顶 [`MAX_RETRY_AFTER_SECS`]）。
#[must_use]
pub fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let raw = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(Duration::from_secs(secs.min(MAX_RETRY_AFTER_SECS)));
    }
    if let Ok(secs_f) = raw.parse::<f64>()
        && secs_f.is_finite()
        && secs_f >= 0.0
    {
        return Some(Duration::from_secs_f64(
            secs_f.min(MAX_RETRY_AFTER_SECS as f64),
        ));
    }
    None
}

/// 解析响应头中的重试等待毫秒数（覆盖 `retry-after-ms`、`retry-after`、OpenAI `x-ratelimit-reset-*`
/// 与 Anthropic `anthropic-ratelimit-*-reset`），不在传输层提前截断至 60s。
#[must_use]
pub fn parse_retry_after_ms(headers: &HeaderMap) -> Option<u64> {
    parse_retry_after_ms_at(headers, SystemTime::now())
}

pub(crate) fn parse_retry_after_ms_at(headers: &HeaderMap, now: SystemTime) -> Option<u64> {
    if let Some(raw) = header_str(headers, "retry-after-ms")
        && let Some(ms) = parse_non_negative_ms(raw)
    {
        return Some(ms.min(MAX_PARSED_RETRY_AFTER_MS));
    }

    if let Some(raw) = headers.get(RETRY_AFTER).and_then(|v| v.to_str().ok()) {
        let trimmed = raw.trim();
        if let Some(ms) = parse_non_negative_secs_as_ms(trimmed)
            .or_else(|| parse_http_date_delta_ms(trimmed, now))
        {
            return Some(ms.min(MAX_PARSED_RETRY_AFTER_MS));
        }
    }

    let mut reset_max: Option<u64> = None;
    for name in [
        "x-ratelimit-reset-requests",
        "x-ratelimit-reset-tokens",
        "anthropic-ratelimit-requests-reset",
        "anthropic-ratelimit-tokens-reset",
    ] {
        if let Some(raw) = header_str(headers, name)
            && let Some(ms) = parse_reset_header_ms(raw, now)
        {
            reset_max = Some(reset_max.map_or(ms, |prev| prev.max(ms)));
        }
    }
    reset_max.map(|ms| ms.min(MAX_PARSED_RETRY_AFTER_MS))
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn parse_non_negative_ms(raw: &str) -> Option<u64> {
    if let Ok(ms) = raw.parse::<u64>() {
        return Some(ms);
    }
    let val = raw.parse::<f64>().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    let clamped = val.ceil().min(MAX_PARSED_RETRY_AFTER_MS as f64);
    Some(clamped as u64)
}

fn parse_non_negative_secs_as_ms(raw: &str) -> Option<u64> {
    if let Ok(secs) = raw.parse::<u64>() {
        return Some(secs.saturating_mul(1_000));
    }
    let secs = raw.parse::<f64>().ok()?;
    if !secs.is_finite() || secs < 0.0 {
        return None;
    }
    let ms = (secs * 1_000.0).ceil();
    if !ms.is_finite() {
        return Some(MAX_PARSED_RETRY_AFTER_MS);
    }
    Some(ms.min(MAX_PARSED_RETRY_AFTER_MS as f64) as u64)
}

fn parse_reset_header_ms(raw: &str, now: SystemTime) -> Option<u64> {
    parse_go_duration_ms(raw)
        .or_else(|| parse_rfc3339_delta_ms(raw, now))
        .or_else(|| parse_non_negative_secs_as_ms(raw))
}

/// 解析 Go 风格持续时间（如 `"500ms"`、`"1.5s"`、`"2m30s"`、`"1h2m3s"`）。
fn parse_go_duration_ms(raw: &str) -> Option<u64> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() {
        return None;
    }
    let mut i = 0usize;
    let mut total_ms: f64 = 0.0;
    let mut parsed_any = false;
    while i < bytes.len() {
        let num_start = i;
        let mut seen_dot = false;
        while i < bytes.len() {
            let b = bytes[i];
            if b.is_ascii_digit() {
                i += 1;
            } else if b == b'.' && !seen_dot {
                seen_dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if i == num_start {
            return None;
        }
        let num: f64 = raw[num_start..i].parse().ok()?;
        if !num.is_finite() || num < 0.0 {
            return None;
        }
        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let unit = &raw[unit_start..i];
        let scale_ms = match unit {
            "ms" => 1.0,
            "s" => 1_000.0,
            "m" => 60_000.0,
            "h" => 3_600_000.0,
            _ => return None,
        };
        total_ms += num * scale_ms;
        parsed_any = true;
    }
    if !parsed_any || !total_ms.is_finite() {
        return None;
    }
    Some(total_ms.ceil().min(MAX_PARSED_RETRY_AFTER_MS as f64) as u64)
}

/// 解析 RFC 3339 时间戳（支持 `Z`/`z` 及 `+HH:MM`/`-HH:MM` 偏移）相对 `now` 的剩余毫秒。
fn parse_rfc3339_delta_ms(raw: &str, now: SystemTime) -> Option<u64> {
    let (body, offset_secs) = split_rfc3339_timezone(raw)?;
    let (date_part, time_part) = body.split_once('T').or_else(|| body.split_once('t'))?;
    let mut d = date_part.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: u32 = d.next()?.parse().ok()?;
    let day: u32 = d.next()?.parse().ok()?;
    if d.next().is_some() {
        return None;
    }
    let (hms, frac_ms) = match time_part.split_once('.') {
        Some((hms, frac)) => {
            let ms = parse_frac_millis(frac)?;
            (hms, ms)
        }
        None => (time_part, 0u64),
    };
    let mut t = hms.split(':');
    let hour: u32 = t.next()?.parse().ok()?;
    let minute: u32 = t.next()?.parse().ok()?;
    let second: u32 = t.next()?.parse().ok()?;
    if t.next().is_some() {
        return None;
    }
    let local_secs = utc_datetime_to_unix_secs(year, month, day, hour, minute, second)?;
    let utc_secs = i128::from(local_secs).checked_sub(i128::from(offset_secs))?;
    if utc_secs < 0 {
        return Some(0);
    }
    let target_secs = u64::try_from(utc_secs).ok()?;
    delta_from_unix_ms(target_secs.checked_mul(1_000)?.checked_add(frac_ms)?, now)
}

fn split_rfc3339_timezone(raw: &str) -> Option<(&str, i64)> {
    if let Some(body) = raw.strip_suffix('Z').or_else(|| raw.strip_suffix('z')) {
        return Some((body, 0));
    }
    if raw.len() < 6 || !raw.is_ascii() {
        return None;
    }
    let split_at = raw.len() - 6;
    let sign_byte = raw.as_bytes()[split_at];
    let sign: i64 = match sign_byte {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let tz = &raw[split_at + 1..];
    let (hh_str, mm_str) = tz.split_once(':')?;
    if hh_str.len() != 2 || mm_str.len() != 2 {
        return None;
    }
    let hh: i64 = hh_str.parse().ok()?;
    let mm: i64 = mm_str.parse().ok()?;
    if !(0..=23).contains(&hh) || !(0..=59).contains(&mm) {
        return None;
    }
    Some((&raw[..split_at], sign * (hh * 3_600 + mm * 60)))
}

/// 解析 RFC 7231 IMF-fixdate（如 `Wed, 21 Oct 2026 07:28:00 GMT`）相对 `now` 的剩余毫秒。
fn parse_http_date_delta_ms(raw: &str, now: SystemTime) -> Option<u64> {
    let (_, rest) = raw.split_once(',')?;
    let parts: Vec<&str> = rest.split_whitespace().collect();
    if parts.len() != 5 || !parts[4].eq_ignore_ascii_case("GMT") {
        return None;
    }
    let day: u32 = parts[0].parse().ok()?;
    let month: u32 = match parts[1] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[2].parse().ok()?;
    let mut t = parts[3].split(':');
    let hour: u32 = t.next()?.parse().ok()?;
    let minute: u32 = t.next()?.parse().ok()?;
    let second: u32 = t.next()?.parse().ok()?;
    if t.next().is_some() {
        return None;
    }
    let target_secs = utc_datetime_to_unix_secs(year, month, day, hour, minute, second)?;
    delta_from_unix_ms(target_secs.checked_mul(1_000)?, now)
}

fn parse_frac_millis(frac: &str) -> Option<u64> {
    if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut digits = [0u64; 3];
    for (idx, b) in frac.bytes().take(3).enumerate() {
        digits[idx] = u64::from(b - b'0');
    }
    Some(digits[0] * 100 + digits[1] * 10 + digits[2])
}

/// Howard Hinnant civil-from-days 逆算法，将合法 UTC 日期时间转为 Unix 秒。
fn utc_datetime_to_unix_secs(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<u64> {
    if !(1970..=9999).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    if days < 0 {
        return None;
    }
    let secs = (days as u64).checked_mul(86_400)?.checked_add(
        u64::from(hour) * 3_600 + u64::from(minute) * 60 + u64::from(second.min(59)),
    )?;
    Some(secs)
}

fn delta_from_unix_ms(target_ms: u64, now: SystemTime) -> Option<u64> {
    let now_ms = u64::try_from(now.duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()?;
    Some(target_ms.saturating_sub(now_ms))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use reqwest::header::{HeaderMap, HeaderName, HeaderValue, RETRY_AFTER};

    use super::{parse_retry_after, parse_retry_after_ms_at};

    #[test]
    fn parses_retry_after_ms_preserves_values_above_60s_and_reset_headers() {
        let now = UNIX_EPOCH + Duration::from_secs(1_765_792_800); // 2025-12-15T10:00:00Z

        let mut h = HeaderMap::new();
        h.insert(RETRY_AFTER, HeaderValue::from_static("120"));
        assert_eq!(parse_retry_after_ms_at(&h, now), Some(120_000));
        assert_eq!(parse_retry_after(&h), Some(Duration::from_secs(120)));

        // retry-after-ms 优先于 retry-after
        h.insert(
            HeaderName::from_static("retry-after-ms"),
            HeaderValue::from_static("95000"),
        );
        assert_eq!(parse_retry_after_ms_at(&h, now), Some(95_000));

        // OpenAI Go duration 限流重置头
        let mut h_go = HeaderMap::new();
        h_go.insert(
            HeaderName::from_static("x-ratelimit-reset-requests"),
            HeaderValue::from_static("1m30s"),
        );
        h_go.insert(
            HeaderName::from_static("x-ratelimit-reset-tokens"),
            HeaderValue::from_static("500ms"),
        );
        assert_eq!(parse_retry_after_ms_at(&h_go, now), Some(90_000));

        // Anthropic RFC3339 限流重置头（支持 Z 与 +HH:MM 偏移，均比 now 晚 75 秒）
        let mut h_ant = HeaderMap::new();
        h_ant.insert(
            HeaderName::from_static("anthropic-ratelimit-requests-reset"),
            HeaderValue::from_static("2025-12-15T10:01:15Z"),
        );
        assert_eq!(parse_retry_after_ms_at(&h_ant, now), Some(75_000));
        h_ant.insert(
            HeaderName::from_static("anthropic-ratelimit-requests-reset"),
            HeaderValue::from_static("2025-12-15T18:01:15+08:00"),
        );
        assert_eq!(parse_retry_after_ms_at(&h_ant, now), Some(75_000));

        // RFC 7231 HTTP-date Retry-After（比 now 晚 90 秒）
        let mut h_date = HeaderMap::new();
        h_date.insert(
            RETRY_AFTER,
            HeaderValue::from_static("Mon, 15 Dec 2025 10:01:30 GMT"),
        );
        assert_eq!(parse_retry_after_ms_at(&h_date, now), Some(90_000));
    }
}
