//! Maps tag aliases (e.g. "warning") to emojis, using the gemoji database.

use std::collections::HashMap;
use std::sync::LazyLock;

static EMOJIS: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
    #[derive(serde::Deserialize)]
    struct Entry {
        emoji: Option<String>,
        #[serde(default)]
        aliases: Vec<String>,
    }
    let entries: Vec<Entry> =
        serde_json::from_str(include_str!("../assets/emoji.json")).unwrap_or_default();
    let mut map = HashMap::new();
    for e in entries {
        if let Some(emoji) = e.emoji {
            for alias in e.aliases {
                map.insert(alias, emoji.clone());
            }
        }
    }
    map
});

/// Returns the emoji for an alias like "warning" or ":warning:".
pub fn for_alias(alias: &str) -> Option<&'static str> {
    if alias.is_empty() {
        return None;
    }
    let a = alias.strip_prefix(':').unwrap_or(alias);
    let a = a.strip_suffix(':').unwrap_or(a);
    EMOJIS.get(a).map(|s| s.as_str())
}

#[cfg(test)]
mod tests {
    #[test]
    fn lookup() {
        assert_eq!(super::for_alias("warning"), Some("⚠️"));
        assert_eq!(super::for_alias(":tada:"), Some("🎉"));
        assert_eq!(super::for_alias(":"), None);
        assert_eq!(super::for_alias("this-is-a-tag"), None);
    }
}
