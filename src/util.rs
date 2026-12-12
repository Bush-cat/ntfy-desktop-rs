//! Assorted helpers, ported from `util/Util.kt`.

use crate::db::{Action, Attachment, Notification, Subscription};
use crate::strings::{tr, trf};
use base64::Engine;
use chrono::{DateTime, Local, TimeZone};
use rand::Rng;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

pub const APP_BASE_URL: &str = "https://ntfy.sh";
pub const APP_NAME: &str = "ntfy";
pub const APP_ID: &str = "ntfy-desktop-rs";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DOCS_URL: &str = "https://ntfy.sh/docs";
pub const REPORT_BUG_URL: &str = "https://github.com/binwiederhier/ntfy/issues";
pub const REPORT_DESKTOP_BUG_URL: &str = "https://github.com/Bush-cat/ntfy-desktop-rs/issues";
pub const ANDROID_APP_MIME_TYPE: &str = "application/vnd.android.package-archive";

pub const PRIORITY_MIN: i32 = 1;
pub const PRIORITY_LOW: i32 = 2;
pub const PRIORITY_DEFAULT: i32 = 3;
pub const PRIORITY_HIGH: i32 = 4;
pub const PRIORITY_MAX: i32 = 5;
pub const ALL_PRIORITIES: [i32; 5] = [1, 2, 3, 4, 5];

pub const MESSAGE_ENCODING_BASE64: &str = "base64";

pub fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

pub fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn topic_url(base_url: &str, topic: &str) -> String {
    format!("{base_url}/{topic}")
}
pub fn topic_url_up(base_url: &str, topic: &str) -> String {
    format!("{base_url}/{topic}?up=1")
}
pub fn topic_url_json(base_url: &str, topic: &str, since: &str) -> String {
    format!("{}/json?since={since}", topic_url(base_url, topic))
}
pub fn topic_url_ws(base_url: &str, topic: &str, since: &str) -> String {
    format!("{}/ws?since={since}", topic_url(base_url, topic))
}
pub fn topic_url_auth(base_url: &str, topic: &str) -> String {
    format!("{}/auth", topic_url(base_url, topic))
}
pub fn topic_url_json_poll(base_url: &str, topic: &str, since: &str) -> String {
    format!("{}/json?poll=1&since={since}", topic_url(base_url, topic))
}
pub fn topic_short_url(base_url: &str, topic: &str) -> String {
    short_url(&topic_url(base_url, topic))
}

pub fn short_url(url: &str) -> String {
    url.replace("http://", "").replace("https://", "")
}

pub fn display_name(app_base_url: &str, s: &Subscription) -> String {
    if let Some(name) = &s.display_name {
        name.clone()
    } else if s.base_url == app_base_url {
        s.topic.clone()
    } else {
        topic_short_url(&s.base_url, &s.topic)
    }
}

/// Returns `scheme://host[:port]` (port omitted if 80/443), or "" if the URL is invalid.
pub fn extract_base_url(url: &str) -> String {
    let Ok(u) = url::Url::parse(url) else {
        return String::new();
    };
    let Some(host) = u.host_str() else {
        return String::new();
    };
    match u.port() {
        Some(p) if p != 80 && p != 443 => format!("{}://{}:{}", u.scheme(), host, p),
        _ => format!("{}://{}", u.scheme(), host),
    }
}

pub fn split_topic_url(topic_url: &str) -> Option<(String, String)> {
    let idx = topic_url.rfind('/')?;
    Some((
        topic_url[..idx].to_string(),
        topic_url[idx + 1..].to_string(),
    ))
}

pub fn valid_topic(topic: &str) -> bool {
    static RE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^[-_A-Za-z0-9]{1,64}$").unwrap());
    RE.is_match(topic)
}

pub fn valid_url(url: &str) -> bool {
    static RE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^https?://\S+$").unwrap());
    RE.is_match(url)
}

/// Valid base URL: http(s), parseable, no path.
pub fn valid_base_url(url: &str) -> bool {
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return false;
    }
    match url::Url::parse(url) {
        Ok(u) => {
            u.host_str().is_some()
                && u.path_segments()
                    .map(|mut s| s.all(|p| p.is_empty()))
                    .unwrap_or(true)
        }
        Err(_) => false,
    }
}

pub fn normalize_base_url(url: &str) -> String {
    url.trim_end_matches('/').to_string()
}

pub fn local_time(timestamp_secs: i64) -> DateTime<Local> {
    Local
        .timestamp_opt(timestamp_secs, 0)
        .single()
        .unwrap_or_else(Local::now)
}

fn chrono_locale() -> chrono::Locale {
    let loc = crate::strings::current_locale();
    let sys = crate::strings::system_locale().replace('-', "_");
    let candidates = [
        sys.clone(),
        loc.replace('-', "_"),
        format!("{0}_{1}", loc, loc.to_uppercase()),
    ];
    for c in candidates {
        if let Ok(l) = chrono::Locale::try_from(c.as_str())
            && (c.starts_with(loc.split('-').next().unwrap_or("en")) || loc == "en")
        {
            return l;
        }
    }
    chrono::Locale::en_US
}

fn locale_time_format() -> &'static str {
    let loc = chrono_locale();
    let t_fmt = pure_rust_locales::locale_match!(loc => LC_TIME::T_FMT);
    if t_fmt.contains("%p") || t_fmt.contains("%r") || t_fmt.contains("%I") {
        "%-I:%M %p"
    } else {
        "%H:%M"
    }
}

/// Locale-aware short date (e.g. 11/18/21 or 18.11.21)
pub fn format_date_only(timestamp_secs: i64) -> String {
    let loc = chrono_locale();
    local_time(timestamp_secs)
        .format_localized("%x", loc)
        .to_string()
}

/// Locale-aware short time (e.g. 9:42 AM or 09:42)
pub fn format_time_only(timestamp_secs: i64) -> String {
    let loc = chrono_locale();
    local_time(timestamp_secs)
        .format_localized(locale_time_format(), loc)
        .to_string()
}

/// Locale-aware short date + time, like Java's DateFormat SHORT/SHORT.
pub fn format_date_short(timestamp_secs: i64) -> String {
    format!(
        "{} {}",
        format_date_only(timestamp_secs),
        format_time_only(timestamp_secs)
    )
}

/// Date for the main list: time if today, "yesterday" if < 24h, else date.
pub fn format_last_active(last_active: i64) -> String {
    if last_active == 0 {
        return String::new();
    }
    let date = format_date_only(last_active);
    let same_day = date == format_date_only(now_secs());
    let more_than_one_day = now_secs() - last_active > 24 * 60 * 60;
    if same_day {
        format_time_only(last_active)
    } else if !more_than_one_day {
        tr("main_item_date_yesterday")
    } else {
        date
    }
}

pub fn to_priority(priority: Option<i32>) -> i32 {
    match priority {
        Some(p) if ALL_PRIORITIES.contains(&p) => p,
        _ => PRIORITY_DEFAULT,
    }
}

pub fn to_priority_string(priority: i32) -> String {
    match priority {
        PRIORITY_MIN => tr("settings_notifications_priority_min"),
        PRIORITY_LOW => tr("settings_notifications_priority_low"),
        PRIORITY_HIGH => tr("settings_notifications_priority_high"),
        PRIORITY_MAX => tr("settings_notifications_priority_max"),
        _ => tr("settings_notifications_priority_default"),
    }
}

pub fn join_tags(tags: &Option<Vec<String>>) -> String {
    tags.as_ref().map(|t| t.join(",")).unwrap_or_default()
}

pub fn join_tags_map(tags: &[String]) -> String {
    tags.iter()
        .enumerate()
        .map(|(i, t)| format!("{}={}", i + 1, t))
        .collect::<Vec<_>>()
        .join(",")
}

pub fn split_tags(tags: &str) -> Vec<String> {
    if tags.is_empty() {
        Vec::new()
    } else {
        tags.split(',').map(String::from).collect()
    }
}

pub fn to_emojis(tags: &[String]) -> Vec<String> {
    tags.iter()
        .filter_map(|t| crate::emoji::for_alias(t))
        .map(String::from)
        .collect()
}

pub fn unmatched_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .filter(|t| crate::emoji::for_alias(t).is_none())
        .cloned()
        .collect()
}

/// Prepends emojis to the message if the title is empty.
pub fn format_message(n: &Notification) -> String {
    if !n.title.is_empty() {
        return decode_message(n);
    }
    let emojis = to_emojis(&split_tags(&n.tags));
    if emojis.is_empty() {
        decode_message(n)
    } else {
        format!("{} {}", emojis.join(""), decode_message(n))
    }
}

pub fn decode_message(n: &Notification) -> String {
    if n.encoding == MESSAGE_ENCODING_BASE64 {
        match base64_decode_lenient(&n.message) {
            Some(b) => String::from_utf8_lossy(&b).to_string(),
            None => format!("{}(invalid base64)", n.message),
        }
    } else {
        n.message.clone()
    }
}

pub fn decode_bytes_message(n: &Notification) -> Vec<u8> {
    if n.encoding == MESSAGE_ENCODING_BASE64 {
        base64_decode_lenient(&n.message).unwrap_or_else(|| n.message.as_bytes().to_vec())
    } else {
        n.message.as_bytes().to_vec()
    }
}

/// Like Android's Base64.DEFAULT decoder: ignores whitespace, accepts missing padding.
pub fn base64_decode_lenient(s: &str) -> Option<Vec<u8>> {
    let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let engine = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new()
            .with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    engine.decode(cleaned.as_bytes()).ok()
}

pub fn base64_encode(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub fn format_title_for(app_base_url: &str, s: &Subscription, n: &Notification) -> String {
    if !n.title.is_empty() {
        format_title(n)
    } else {
        display_name(app_base_url, s)
    }
}

pub fn format_title(n: &Notification) -> String {
    let emojis = to_emojis(&split_tags(&n.tags));
    if emojis.is_empty() {
        n.title.clone()
    } else {
        format!("{} {}", emojis.join(""), n.title)
    }
}

pub const ACTION_PROGRESS_ONGOING: i32 = 1;
pub const ACTION_PROGRESS_SUCCESS: i32 = 2;
pub const ACTION_PROGRESS_FAILED: i32 = 3;

pub fn format_action_label(a: &Action) -> String {
    match a.progress {
        Some(ACTION_PROGRESS_ONGOING) => format!("{} …", a.label),
        Some(ACTION_PROGRESS_SUCCESS) => format!("{} ✔️", a.label),
        Some(ACTION_PROGRESS_FAILED) => format!("{} ❌️", a.label),
        _ => a.label.clone(),
    }
}

pub fn maybe_append_action_errors(message: &str, n: &Notification) -> String {
    let errors: Vec<&str> = n
        .actions
        .iter()
        .flatten()
        .filter_map(|a| a.error.as_deref())
        .collect();
    if errors.is_empty() {
        message.to_string()
    } else {
        format!("{message}\n\n{}", errors.join("\n"))
    }
}

pub fn random_string(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..len)
        .map(|_| CHARS[rng.random_range(0..CHARS.len())] as char)
        .collect()
}

/// Random positive subscription ID between 0 and 100M (safe for JSON export).
pub fn random_subscription_id() -> i64 {
    rand::rng().random_range(1..100_000_000)
}

/// Formats bytes with binary units, e.g. "1.5 KB", "512 B".
pub fn format_bytes(bytes: i64, decimals: usize) -> String {
    let abs = bytes.unsigned_abs();
    if abs < 1024 {
        return format!("{bytes} B");
    }
    let units = ['K', 'M', 'G', 'T', 'P', 'E'];
    let mut value = abs as f64 / 1024.0;
    let mut i = 0;
    while value >= 1024.0 && i < units.len() - 1 {
        value /= 1024.0;
        i += 1;
    }
    let sign = if bytes < 0 { "-" } else { "" };
    format!("{sign}{value:.decimals$} {}B", units[i])
}

/// Icon name (in ui/icons) for an attachment MIME type.
pub fn mime_type_to_icon(mime: Option<&str>) -> &'static str {
    match mime {
        Some(m) if m.starts_with("image/") => "image",
        Some(m) if m.starts_with("video/") => "video",
        Some(m) if m.starts_with("audio/") => "audio",
        Some(ANDROID_APP_MIME_TYPE) => "app",
        _ => "document",
    }
}

pub fn supported_image(mime: Option<&str>) -> bool {
    matches!(
        mime,
        Some("image/jpeg" | "image/jpg" | "image/png" | "image/gif" | "image/webp")
    )
}

pub fn can_open_attachment(a: Option<&Attachment>) -> bool {
    a.and_then(|a| a.type_.as_deref()) != Some(ANDROID_APP_MIME_TYPE)
}

pub fn sha256_hex(s: &str) -> String {
    hex::encode(Sha256::digest(s.as_bytes()))
}

/// Java's String.hashCode() over UTF-16 code units.
pub fn java_hash_code(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(c as i32))
}

/// Stable, positive, non-zero notification ID (same algorithm as Android).
pub fn derive_notification_id(base_url: &str, topic: &str, sequence_id: &str) -> i32 {
    let hash = java_hash_code(&format!("{base_url}/{topic}/{sequence_id}"));
    if hash == 0 || hash == i32::MIN {
        1
    } else {
        hash.abs()
    }
}

/// Picks a non-existing file name in `dir` for `name`, sanitizing it first.
pub fn ensure_safe_new_file(dir: &Path, name: &str) -> anyhow::Result<PathBuf> {
    static RE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"[^-_.()\w]+").unwrap());
    let safe = RE.replace_all(name, "_").to_string();
    let safe = if safe.is_empty() {
        "file".to_string()
    } else {
        safe
    };
    let file = dir.join(&safe);
    if !file.exists() {
        return Ok(file);
    }
    let p = Path::new(&safe);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    for i in 1..=1000 {
        let candidate = if ext.is_empty() {
            format!("{stem} ({i})")
        } else {
            format!("{stem} ({i}).{ext}")
        };
        let f = dir.join(candidate);
        if !f.exists() {
            return Ok(f);
        }
    }
    anyhow::bail!("Cannot find safe file")
}

/// Size of the file at `path` if it exists and is non-empty.
pub fn file_size(path: Option<&str>) -> Option<u64> {
    let p = path_from_uri(path?)?;
    let m = std::fs::metadata(p).ok()?;
    if m.is_file() && m.len() > 0 {
        Some(m.len())
    } else {
        None
    }
}

/// Accepts plain paths and file:// URIs.
pub fn path_from_uri(uri: &str) -> Option<PathBuf> {
    if uri.is_empty() {
        return None;
    }
    if let Some(rest) = uri.strip_prefix("file://") {
        let decoded = percent_encoding::percent_decode_str(rest)
            .decode_utf8_lossy()
            .to_string();
        return Some(PathBuf::from(decoded));
    }
    if uri.starts_with('/') {
        return Some(PathBuf::from(uri));
    }
    None
}

pub fn file_uri(path: &Path) -> String {
    url::Url::from_file_path(path)
        .map(|u| u.to_string())
        .unwrap_or_else(|_| path.to_string_lossy().to_string())
}

pub fn url_encode(s: &str) -> String {
    // Matches java.net.URLEncoder (application/x-www-form-urlencoded)
    let mut out = String::new();
    for b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'*' | b'_' => {
                out.push(*b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Muted until -> human readable summary
pub fn muted_until_summary(muted_until: i64) -> String {
    match muted_until {
        0 => tr("settings_notifications_muted_until_show_all"),
        1 => tr("settings_notifications_muted_until_forever"),
        t => trf(
            "settings_notifications_muted_until_x",
            &[&format_date_short(t)],
        ),
    }
}

/// Computes the "muted until" timestamp from a list value (minutes, or the special values 0, 1, 2).
pub fn muted_until_from_choice(value: i64) -> i64 {
    match value {
        0 => 0,
        1 => 1,
        2 => {
            let tomorrow = Local::now()
                .date_naive()
                .succ_opt()
                .unwrap_or_else(|| Local::now().date_naive());
            let dt = tomorrow.and_hms_opt(8, 30, 0).unwrap();
            Local
                .from_local_datetime(&dt)
                .single()
                .map(|d| d.timestamp())
                .unwrap_or(now_secs() + 86400)
        }
        minutes => now_secs() + minutes * 60,
    }
}

pub fn is_muted(muted_until: i64) -> bool {
    muted_until == 1 || (muted_until > 1 && muted_until > now_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        assert!(valid_topic("phil_alerts-1"));
        assert!(!valid_topic("a b"));
        assert!(valid_url("https://ntfy.sh"));
        assert!(!valid_url("ntfy.sh"));
        assert!(valid_base_url("https://ntfy.sh/"));
        assert!(!valid_base_url("https://ntfy.sh/sub"));
        assert_eq!(
            extract_base_url("https://example.com:8080/a/b"),
            "https://example.com:8080"
        );
        assert_eq!(
            extract_base_url("https://example.com:443/a"),
            "https://example.com"
        );
        assert_eq!(short_url("https://ntfy.sh/x"), "ntfy.sh/x");
    }

    #[test]
    fn bytes() {
        assert_eq!(format_bytes(512, 1), "512 B");
        assert_eq!(format_bytes(1536, 1), "1.5 KB");
        assert_eq!(format_bytes(1048576, 0), "1 MB");
        assert_eq!(format_bytes(52428800, 0), "50 MB");
    }

    #[test]
    fn hash() {
        assert_eq!(java_hash_code("hello"), 99162322);
        assert!(derive_notification_id("https://ntfy.sh", "a", "b") > 0);
    }

    #[test]
    fn encode() {
        assert_eq!(url_encode("a b,c"), "a+b%2Cc");
    }
}
