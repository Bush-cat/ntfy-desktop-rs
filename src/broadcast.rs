//! Linux equivalent of Android broadcast intents (`msg/BroadcastService.kt`).
//!
//! The app owns the session bus name `ntfy.desktop.rs` and exports `/ntfy/desktop/rs` with the
//! interface `ntfy.desktop.rs.App`:
//!
//! - signal `MessageReceived(a{sv} message)`: emitted for every received message (if enabled in settings),
//!   with the same fields as the Android `io.heckel.ntfy.MESSAGE_RECEIVED` intent extras.
//! - signal `UserAction(s intent, a{ss} extras)`: emitted for "broadcast" user actions.
//! - method `SendMessage(a{sv} params)`: publishes a message (like the Android `SEND_MESSAGE` intent).
//! - method `Show()`, `OpenUrl(s)`, `Share(s text, s file)`: used for single-instance handling.

use crate::app::{App, UiEvent};
use crate::db::{Action, Notification, Subscription};
use crate::util::*;
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};

pub const BUS_NAME: &str = "ntfy.desktop.rs";
pub const OBJECT_PATH: &str = "/ntfy/desktop/rs";

pub struct AppInterface {
    pub app: Weak<App>,
}

fn get_string(params: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let v = params.get(key)?;
    if let Ok(s) = <&str>::try_from(v) {
        return Some(s.to_string());
    }
    if let Ok(i) = i32::try_from(v) {
        return Some(i.to_string());
    }
    if let Ok(i) = i64::try_from(v) {
        return Some(i.to_string());
    }
    if let Ok(i) = u32::try_from(v) {
        return Some(i.to_string());
    }
    None
}

#[zbus::interface(name = "ntfy.desktop.rs.App")]
impl AppInterface {
    /// Publishes a message. Keys: base_url (default https://ntfy.sh), topic, message, title, tags, priority, delay.
    async fn send_message(&self, params: HashMap<String, OwnedValue>) -> zbus::fdo::Result<()> {
        let Some(app) = self.app.upgrade() else {
            return Err(zbus::fdo::Error::Failed("shutting down".into()));
        };
        let base_url = get_string(&params, "base_url").unwrap_or_else(|| APP_BASE_URL.into());
        let topic = get_string(&params, "topic")
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("topic missing".into()))?;
        let message = get_string(&params, "message")
            .ok_or_else(|| zbus::fdo::Error::InvalidArgs("message missing".into()))?;
        let title = get_string(&params, "title").unwrap_or_default();
        let tags = get_string(&params, "tags").unwrap_or_default();
        let priority = match get_string(&params, "priority").as_deref() {
            Some("min" | "1") => 1,
            Some("low" | "2") => 2,
            Some("default" | "3") => 3,
            Some("high" | "4") => 4,
            Some("urgent" | "max" | "5") => 5,
            _ => 0,
        };
        let delay = get_string(&params, "delay").unwrap_or_default();
        log::debug!(
            "Publishing message via D-Bus to {}",
            topic_short_url(&base_url, &topic)
        );
        let user = app.repository.get_user(&base_url);
        let p = crate::api::PublishParams {
            message,
            title,
            priority,
            tags: split_tags(&tags),
            delay,
            ..Default::default()
        };
        app.api
            .publish(&base_url, &topic, user, p, None)
            .await
            .map_err(|e| {
                log::warn!("Unable to publish message: {e:#}");
                zbus::fdo::Error::Failed(e.to_string())
            })
    }

    /// Brings the main window to the front.
    async fn show(&self) {
        if let Some(app) = self.app.upgrade() {
            app.send_ui(UiEvent::ShowMainWindow);
        }
    }

    /// Opens a ntfy:// link or https://host/topic URL (subscribes if necessary).
    async fn open_url(&self, url: String) {
        if let Some(app) = self.app.upgrade() {
            app.send_ui(UiEvent::OpenLink(url));
        }
    }

    /// Opens the share screen with text and/or a file.
    async fn share(&self, text: String, file: String) {
        if let Some(app) = self.app.upgrade() {
            app.send_ui(UiEvent::Share {
                text: (!text.is_empty()).then_some(text),
                file: (!file.is_empty()).then(|| file.into()),
            });
        }
    }

    async fn quit(&self) {
        if let Some(app) = self.app.upgrade() {
            app.send_ui(UiEvent::Quit);
        }
    }

    #[zbus(signal)]
    async fn message_received(
        emitter: &SignalEmitter<'_>,
        message: HashMap<&str, Value<'_>>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn user_action(
        emitter: &SignalEmitter<'_>,
        intent: &str,
        extras: HashMap<String, String>,
    ) -> zbus::Result<()>;
}

async fn emitter(app: &App) -> Option<SignalEmitter<'static>> {
    let conn = app.dbus.get()?;
    SignalEmitter::new(conn, OBJECT_PATH)
        .ok()
        .map(|e| e.into_owned())
}

pub async fn send_message(app: &Arc<App>, s: &Subscription, n: &Notification, muted: bool) {
    let Some(emitter) = emitter(app).await else {
        return;
    };
    log::debug!("Sending message broadcast for notification {}", n.id);
    let tags = split_tags(&n.tags);
    let a = n.attachment.clone().unwrap_or_default();
    let mut m: HashMap<&str, Value<'_>> = HashMap::new();
    m.insert("id", Value::from(n.id.clone()));
    m.insert("base_url", Value::from(s.base_url.clone()));
    m.insert("topic", Value::from(s.topic.clone()));
    m.insert("time", Value::from(n.timestamp));
    m.insert("title", Value::from(n.title.clone()));
    m.insert("message", Value::from(decode_message(n)));
    m.insert("message_bytes", Value::from(decode_bytes_message(n)));
    m.insert("message_encoding", Value::from(n.encoding.clone()));
    m.insert("content_type", Value::from(n.content_type.clone()));
    m.insert("tags", Value::from(n.tags.clone()));
    m.insert("tags_map", Value::from(join_tags_map(&tags)));
    m.insert("priority", Value::from(n.priority));
    m.insert("click", Value::from(n.click.clone()));
    m.insert("muted", Value::from(muted));
    m.insert("muted_str", Value::from(muted.to_string()));
    m.insert("attachment_name", Value::from(a.name.clone()));
    m.insert(
        "attachment_type",
        Value::from(a.type_.clone().unwrap_or_default()),
    );
    m.insert("attachment_size", Value::from(a.size.unwrap_or(0)));
    m.insert("attachment_expires", Value::from(a.expires.unwrap_or(0)));
    m.insert("attachment_url", Value::from(a.url.clone()));
    if let Err(e) = AppInterface::message_received(&emitter, m).await {
        log::warn!("Failed to emit MessageReceived signal: {e}");
    }
}

pub async fn send_user_action(app: &Arc<App>, action: &Action) {
    let Some(emitter) = emitter(app).await else {
        return;
    };
    let intent = action
        .intent
        .clone()
        .unwrap_or_else(|| "io.heckel.ntfy.USER_ACTION".into());
    let extras: HashMap<String, String> = action
        .extras
        .clone()
        .unwrap_or_default()
        .into_iter()
        .collect();
    log::debug!("Sending user action broadcast: {intent}");
    if let Err(e) = AppInterface::user_action(&emitter, &intent, extras).await {
        log::warn!("Failed to emit UserAction signal: {e}");
    }
}
