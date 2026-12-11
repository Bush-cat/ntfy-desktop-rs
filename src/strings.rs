//! Localized strings, generated at build time from the Android `strings.xml` files in `i18n/`.

use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::LazyLock;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/strings.rs"));
}

struct Tables {
    locale: String,
    selected: Option<HashMap<&'static str, &'static str>>,
    fallback: HashMap<&'static str, &'static str>,
}

static TABLES: LazyLock<RwLock<Tables>> = LazyLock::new(|| {
    let fallback = generated::LOCALES
        .iter()
        .find(|(l, _)| l.is_empty())
        .map(|(_, t)| t.iter().copied().collect())
        .unwrap_or_default();
    RwLock::new(Tables {
        locale: String::new(),
        selected: None,
        fallback,
    })
});

/// All locales for which translations exist (Android style, e.g. "de", "pt-BR", "zh-CN").
pub fn available_locales() -> Vec<&'static str> {
    generated::LOCALES
        .iter()
        .map(|(l, _)| *l)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Selects the language. `tag` may be empty (system default), a language
/// code like "de", or a full tag like "pt-BR" / "pt_BR.UTF-8".
pub fn select_locale(tag: &str) {
    let tag = if tag.is_empty() {
        system_locale()
    } else {
        tag.to_string()
    };
    let resolved = resolve(&tag);
    let mut t = TABLES.write();
    t.selected = resolved.and_then(|l| {
        generated::LOCALES
            .iter()
            .find(|(x, _)| *x == l)
            .map(|(_, tbl)| tbl.iter().copied().collect())
    });
    t.locale = resolved.unwrap_or("en").to_string();
}

/// The currently active locale code ("en" if untranslated).
pub fn current_locale() -> String {
    TABLES.read().locale.clone()
}

/// The system locale as a BCP-47-ish tag (e.g. "de-DE"), derived from LC_ALL/LC_MESSAGES/LANG.
pub fn system_locale() -> String {
    for var in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
        if let Ok(v) = std::env::var(var) {
            let v = v
                .split(':')
                .next()
                .unwrap_or("")
                .split('.')
                .next()
                .unwrap_or("")
                .replace('_', "-");
            if !v.is_empty() && v != "C" && v != "POSIX" {
                return v;
            }
        }
    }
    "en".to_string()
}

fn resolve(tag: &str) -> Option<&'static str> {
    let tag = tag.replace('_', "-");
    let lower = tag.to_lowercase();
    let mut lang = lower.split('-').next().unwrap_or("").to_string();
    // Android uses legacy codes for some languages
    lang = match lang.as_str() {
        "he" => "iw".into(),
        "id" => "in".into(),
        "nb" | "no" => "nb-NO".into(),
        other => other.into(),
    };
    let locales = available_locales();
    if let Some(l) = locales.iter().find(|l| l.to_lowercase() == lower) {
        return Some(l);
    }
    if lower.starts_with("zh") {
        let tw = lower.contains("tw") || lower.contains("hant") || lower.contains("hk");
        return locales
            .iter()
            .copied()
            .find(|l| *l == if tw { "zh-TW" } else { "zh-CN" });
    }
    locales
        .iter()
        .copied()
        .find(|l| l.to_lowercase() == lang.to_lowercase())
}

/// Returns the localized string for `key`, falling back to English, then the key itself.
pub fn tr(key: &str) -> String {
    let t = TABLES.read();
    if let Some(s) = t.selected.as_ref().and_then(|m| m.get(key)) {
        return (*s).to_string();
    }
    t.fallback
        .get(key)
        .map(|s| s.to_string())
        .unwrap_or_else(|| key.to_string())
}

/// Like `tr`, but replaces Android style format specifiers (`%1$s`, `%2$d`, `%s`, `%%`) with `args`.
pub fn trf(key: &str, args: &[&dyn std::fmt::Display]) -> String {
    format_android(&tr(key), args)
}

pub fn format_android(template: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;
    let mut next_arg = 0;
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        if i + 1 < chars.len() && chars[i + 1] == '%' {
            out.push('%');
            i += 2;
            continue;
        }
        // %[n$][flags/width/precision]conv
        let mut j = i + 1;
        let mut index: Option<usize> = None;
        let start_digits = j;
        while j < chars.len() && chars[j].is_ascii_digit() {
            j += 1;
        }
        if j < chars.len() && chars[j] == '$' && j > start_digits {
            index = chars[start_digits..j]
                .iter()
                .collect::<String>()
                .parse::<usize>()
                .ok()
                .map(|n| n - 1);
            j += 1;
        } else {
            j = i + 1;
        }
        while j < chars.len() && (chars[j].is_ascii_digit() || chars[j] == '.' || chars[j] == '-') {
            j += 1;
        }
        if j < chars.len() && chars[j].is_ascii_alphabetic() {
            let idx = index.unwrap_or_else(|| {
                let n = next_arg;
                next_arg += 1;
                n
            });
            if let Some(a) = args.get(idx) {
                out.push_str(&a.to_string());
            }
            i = j + 1;
        } else {
            out.push('%');
            i += 1;
        }
    }
    out
}

/// A string array from `values.xml`, with `@string/...` references resolved.
pub fn array(key: &str) -> Vec<String> {
    generated::ARRAYS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, items)| {
            items
                .iter()
                .map(|s| {
                    s.strip_prefix("@string/")
                        .map(tr)
                        .unwrap_or_else(|| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Raw (unresolved) values of a string array, e.g. the numeric values of a list preference.
pub fn array_values(key: &str) -> Vec<String> {
    generated::ARRAYS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, items)| items.iter().map(|s| s.to_string()).collect())
        .unwrap_or_default()
}

/// Converts the simple HTML used in some string resources (<a href>, <br/>, <tt>, <b>) to the Markdown
/// subset understood by StyledText. Text segments are escaped, markup is converted.
pub fn html_to_markdown(s: &str) -> String {
    static TOKEN: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?s)<a\s+href="([^"]*)"\s*>(.*?)</a>|<tt>(.*?)</tt>|<b>(.*?)</b>|<br\s*/?>|</?[a-zA-Z][^>]*>"#).unwrap()
    });
    let esc = crate::markdown::escape;
    let mut out = String::new();
    let mut last = 0;
    for c in TOKEN.captures_iter(s) {
        let m = c.get(0).unwrap();
        out.push_str(&esc(&s[last..m.start()]));
        if let (Some(href), Some(text)) = (c.get(1), c.get(2)) {
            out.push_str(&format!(
                "[{}]({})",
                esc(text.as_str()),
                href.as_str().replace(' ', "%20").replace(')', "%29")
            ));
        } else if let Some(code) = c.get(3) {
            out.push_str(&format!("`{}`", code.as_str().replace('`', "'")));
        } else if let Some(bold) = c.get(4) {
            out.push_str(&format!("**{}**", esc(bold.as_str())));
        } else if m.as_str().starts_with("<br") {
            out.push('\n');
        }
        last = m.end();
    }
    out.push_str(&esc(&s[last..]));
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(format_android("a %1$s b %2$d%%", &[&"x", &5]), "a x b 5%");
        assert_eq!(format_android("%s and %s", &[&1, &2]), "1 and 2");
        assert_eq!(format_android("Snooze %1$dh", &[&8]), "Snooze 8h");
    }

    #[test]
    fn lookup() {
        select_locale("en");
        assert_eq!(tr("main_action_bar_title"), "Subscribed topics");
        select_locale("de_DE.UTF-8");
        assert_eq!(current_locale(), "de");
        assert_ne!(tr("main_action_bar_title"), "Subscribed topics");
        select_locale("pt_BR");
        assert_eq!(current_locale(), "pt-BR");
        assert!(!array("settings_notifications_muted_until_entries").is_empty());
        let md = html_to_markdown(
            r#"Refer to the <a href="https://docs.ntfy.sh/publish/">documentation</a>."#,
        );
        assert_eq!(
            md,
            "Refer to the [documentation](https://docs.ntfy.sh/publish/)\\."
        );
        assert!(slint::StyledText::from_markdown(&md).is_ok());
    }
}
