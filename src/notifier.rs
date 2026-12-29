//! Desktop notifications via the freedesktop `org.freedesktop.Notifications` D-Bus interface.
//! Popups are keyed by the ntfy notification ID, so updates replace the existing popup.

use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use zbus::zvariant::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    Low = 0,
    Normal = 1,
    Critical = 2,
}

#[derive(Debug, Clone)]
pub struct Popup {
    /// ntfy-side ID (e.g. derived notification ID); used for replacing/cancelling
    pub key: i64,
    pub summary: String,
    pub body: String,
    /// Local image path (icon or attachment preview)
    pub image: Option<String>,
    pub urgency: Urgency,
    /// (action key, label)
    pub actions: Vec<(String, String)>,
    pub silent: bool,
    pub resident: bool,
    /// Category hint, e.g. "im.received"
    pub category: Option<String>,
    /// Only show if not already showing (connection alert)
    pub timeout_ms: i32,
}

/// Callback invoked when the user clicks an action: (ntfy key, action key). "default" = body click.
pub type ActionHandler = Arc<dyn Fn(i64, String) + Send + Sync>;
/// Callback invoked when a popup is closed (reason 2 = dismissed by user)
pub type CloseHandler = Arc<dyn Fn(i64, u32) + Send + Sync>;

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    fn close_notification(&self, id: u32) -> zbus::Result<()>;

    fn get_capabilities(&self) -> zbus::Result<Vec<String>>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action_key: String) -> zbus::Result<()>;

    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;
}

#[derive(Default)]
struct State {
    /// ntfy key -> server notification id
    by_key: HashMap<i64, u32>,
    by_id: HashMap<u32, i64>,
    capabilities: Vec<String>,
}

pub struct Notifier {
    proxy: tokio::sync::OnceCell<Option<NotificationsProxy<'static>>>,
    state: Arc<Mutex<State>>,
}

impl Notifier {
    pub fn new() -> Self {
        Self {
            proxy: tokio::sync::OnceCell::new(),
            state: Arc::new(Mutex::new(State::default())),
        }
    }

    /// Connects to the notification server and starts listening for action/close signals.
    pub async fn init(
        &self,
        conn: &zbus::Connection,
        on_action: ActionHandler,
        on_close: CloseHandler,
    ) {
        let state = self.state.clone();
        let proxy = self
            .proxy
            .get_or_init(|| async {
                match NotificationsProxy::new(conn).await {
                    Ok(p) => Some(p),
                    Err(e) => {
                        log::warn!("Cannot connect to notification server: {e}");
                        None
                    }
                }
            })
            .await
            .clone();
        let Some(proxy) = proxy else { return };
        if let Ok(caps) = proxy.get_capabilities().await {
            log::debug!("Notification server capabilities: {caps:?}");
            state.lock().capabilities = caps;
        }
        use futures_util::StreamExt;
        if let Ok(mut actions) = proxy.receive_action_invoked().await {
            let state = state.clone();
            tokio::spawn(async move {
                while let Some(sig) = actions.next().await {
                    if let Ok(args) = sig.args() {
                        let key = state.lock().by_id.get(&args.id).copied();
                        if let Some(key) = key {
                            on_action(key, args.action_key.to_string());
                        }
                    }
                }
            });
        }
        if let Ok(mut closed) = proxy.receive_notification_closed().await {
            tokio::spawn(async move {
                while let Some(sig) = closed.next().await {
                    if let Ok(args) = sig.args() {
                        let key = {
                            let mut s = state.lock();
                            let key = s.by_id.remove(&args.id);
                            if let Some(k) = key
                                && s.by_key.get(&k) == Some(&args.id)
                            {
                                s.by_key.remove(&k);
                            }
                            key
                        };
                        if let Some(k) = key {
                            on_close(k, args.reason);
                        }
                    }
                }
            });
        }
    }

    pub fn has_capability(&self, cap: &str) -> bool {
        self.state.lock().capabilities.iter().any(|c| c == cap)
    }

    pub fn is_showing(&self, key: i64) -> bool {
        self.state.lock().by_key.contains_key(&key)
    }

    pub async fn show(&self, popup: Popup) {
        let Some(Some(proxy)) = self.proxy.get() else {
            log::debug!("No notification server, not showing {}", popup.summary);
            return;
        };
        let replaces = self
            .state
            .lock()
            .by_key
            .get(&popup.key)
            .copied()
            .unwrap_or(0);
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        // Plasma < 6.9 shows critical popups during Do Not Disturb even if popups are disabled for the app, and
        // these cannot be closed anymore (https://bugs.kde.org/show_bug.cgi?id=519592)
        let urgency = if popup.urgency == Urgency::Critical && plasma_popups_disabled() {
            Urgency::Normal
        } else {
            popup.urgency
        };
        hints.insert("urgency", Value::U8(urgency as u8));
        hints.insert("desktop-entry", Value::from(crate::util::APP_ID));
        if popup.silent {
            hints.insert("suppress-sound", Value::Bool(true));
        }
        if popup.resident {
            hints.insert("resident", Value::Bool(true));
        }
        if let Some(c) = &popup.category {
            hints.insert("category", Value::from(c.as_str()));
        }
        if let Some(img) = &popup.image {
            hints.insert("image-path", Value::from(img.as_str()));
        }
        let mut actions: Vec<&str> = Vec::new();
        for (k, l) in &popup.actions {
            actions.push(k);
            actions.push(l);
        }
        let body = if self.has_capability("body-markup") {
            escape_markup(&popup.body)
        } else {
            popup.body.clone()
        };
        match proxy
            .notify(
                crate::util::APP_NAME,
                replaces,
                crate::util::APP_ID,
                &popup.summary,
                &body,
                &actions,
                hints,
                popup.timeout_ms,
            )
            .await
        {
            Ok(id) => {
                let mut s = self.state.lock();
                if replaces != 0 && replaces != id {
                    s.by_id.remove(&replaces);
                }
                s.by_key.insert(popup.key, id);
                s.by_id.insert(id, popup.key);
            }
            Err(e) => log::warn!("Failed to show notification: {e}"),
        }
    }

    pub async fn cancel(&self, key: i64) {
        if key == 0 {
            return;
        }
        let id = self.state.lock().by_key.remove(&key);
        let Some(id) = id else { return };
        self.state.lock().by_id.remove(&id);
        if let Some(Some(proxy)) = self.proxy.get() {
            let _ = proxy.close_notification(id).await;
        }
    }

    /// Closes all popups that are still open.
    pub async fn cancel_all(&self) {
        let keys: Vec<i64> = self.state.lock().by_key.keys().copied().collect();
        for key in keys {
            self.cancel(key).await;
        }
    }
}

impl Default for Notifier {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether "Show popups" is turned off for ntfy in Plasma's notification settings.
fn plasma_popups_disabled() -> bool {
    directories::BaseDirs::new()
        .and_then(|d| std::fs::read_to_string(d.config_dir().join("plasmanotifyrc")).ok())
        .is_some_and(|c| popups_disabled_in(&c))
}

fn popups_disabled_in(config: &str) -> bool {
    let group = format!("[Applications][{}]", crate::util::APP_ID);
    config
        .lines()
        .map(str::trim)
        .skip_while(|l| *l != group)
        .skip(1)
        .take_while(|l| !l.starts_with('['))
        .any(|l| l == "ShowPopups=false")
}

fn escape_markup(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plasma_popup_setting() {
        let off = "[Applications][ntfy-desktop-rs]\nSeen=true\nShowPopups=false\n";
        let other =
            "[Applications][ntfy-desktop-rs]\nSeen=true\n\n[Applications][zen]\nShowPopups=false\n";
        assert!(popups_disabled_in(off));
        assert!(!popups_disabled_in(other));
        assert!(!popups_disabled_in(""));
    }
}
