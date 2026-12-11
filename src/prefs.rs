//! A tiny persistent key/value store, the equivalent of Android's SharedPreferences.

use parking_lot::Mutex;
use serde_json::{Map, Value};
use std::path::PathBuf;

pub struct Prefs {
    path: Option<PathBuf>,
    values: Mutex<Map<String, Value>>,
}

impl Prefs {
    pub fn open(path: PathBuf) -> Self {
        let values = std::fs::read_to_string(&path)
            .ok()
            .and_then(|s| serde_json::from_str::<Map<String, Value>>(&s).ok())
            .unwrap_or_default();
        Self {
            path: Some(path),
            values: Mutex::new(values),
        }
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            path: None,
            values: Mutex::new(Map::new()),
        }
    }

    fn save(&self, values: &Map<String, Value>) {
        let Some(path) = &self.path else { return };
        let tmp = path.with_extension("json.tmp");
        if let Ok(s) = serde_json::to_string_pretty(values)
            && std::fs::write(&tmp, s).is_ok()
        {
            let _ = std::fs::rename(&tmp, path);
        }
    }

    pub fn get_i64(&self, key: &str, default: i64) -> i64 {
        self.values
            .lock()
            .get(key)
            .and_then(Value::as_i64)
            .unwrap_or(default)
    }

    pub fn get_bool(&self, key: &str, default: bool) -> bool {
        self.values
            .lock()
            .get(key)
            .and_then(Value::as_bool)
            .unwrap_or(default)
    }

    pub fn get_string(&self, key: &str) -> Option<String> {
        self.values
            .lock()
            .get(key)
            .and_then(Value::as_str)
            .map(String::from)
    }

    pub fn set(&self, key: &str, value: impl Into<Value>) {
        let mut v = self.values.lock();
        v.insert(key.to_string(), value.into());
        self.save(&v);
    }

    pub fn remove(&self, key: &str) {
        let mut v = self.values.lock();
        if v.remove(key).is_some() {
            self.save(&v);
        }
    }
}
