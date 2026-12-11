//! Central data access: database, preferences and in-memory connection state.
//! Ported from `db/Repository.kt`.

use crate::db::*;
use crate::prefs::Prefs;
use crate::util::{now_millis, now_secs, valid_url};
use anyhow::Result;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use tokio::sync::watch;

pub const MIN_PRIORITY_USE_GLOBAL: i32 = 0;
pub const MIN_PRIORITY_ANY: i32 = 1;

pub const MUTED_UNTIL_SHOW_ALL: i64 = 0;

pub const AUTO_DOWNLOAD_NEVER: i64 = 0;
pub const AUTO_DOWNLOAD_ALWAYS: i64 = 1;
pub const AUTO_DOWNLOAD_DEFAULT: i64 = 1024 * 1024;

const ONE_DAY_SECONDS: i64 = 24 * 60 * 60;
pub const AUTO_DELETE_USE_GLOBAL: i64 = -1;
pub const AUTO_DELETE_NEVER: i64 = 0;
pub const AUTO_DELETE_DEFAULT_SECONDS: i64 = 30 * ONE_DAY_SECONDS;

pub const INSISTENT_MAX_PRIORITY_USE_GLOBAL: i32 = -1;
pub const INSISTENT_MAX_PRIORITY_ENABLED: i32 = 1;

pub const CONNECTION_ALERT_NEVER: i64 = 0;

pub const CONNECTION_PROTOCOL_JSONHTTP: &str = "jsonhttp";
pub const CONNECTION_PROTOCOL_WS: &str = "ws";

pub const WEBSOCKET_REMIND_TIME_ALWAYS: i64 = 1;
pub const WEBSOCKET_REMIND_TIME_NEVER: i64 = i64::MAX;

pub const DARK_MODE_SYSTEM: i64 = -1;
pub const DARK_MODE_LIGHT: i64 = 1;
pub const DARK_MODE_DARK: i64 = 2;

const LAST_TOPICS_COUNT: usize = 3;

mod keys {
    pub const MUTED_UNTIL: &str = "MutedUntil";
    pub const MIN_PRIORITY: &str = "MinPriority";
    pub const AUTO_DOWNLOAD: &str = "AutoDownload";
    pub const AUTO_DELETE: &str = "AutoDelete";
    pub const CONNECTION_PROTOCOL: &str = "ConnectionProtocol";
    pub const DARK_MODE: &str = "DarkMode";
    pub const LANGUAGE: &str = "Language";
    pub const BROADCAST_ENABLED: &str = "BroadcastEnabled";
    pub const UNIFIEDPUSH_ENABLED: &str = "UnifiedPushEnabled";
    pub const INSISTENT_MAX_PRIORITY: &str = "InsistentMaxPriority";
    pub const RECORD_LOGS: &str = "RecordLogs";
    pub const MESSAGE_BAR_ENABLED: &str = "MessageBarEnabled";
    pub const WEBSOCKET_REMIND_TIME: &str = "JsonStreamRemindTime";
    pub const UNIFIED_PUSH_BASE_URL: &str = "UnifiedPushBaseURL";
    pub const DEFAULT_BASE_URL: &str = "DefaultBaseURL";
    pub const CONNECTION_ALERT_SECONDS: &str = "ConnectionAlertSeconds";
    pub const CONNECTION_ALERT_SNOOZE_UNTIL: &str = "ConnectionAlertSnoozeUntilTime";
    pub const LAST_TOPICS: &str = "LastTopics";
    pub const CLOSE_TO_TRAY: &str = "CloseToTray";
    pub const START_MINIMIZED: &str = "StartMinimized";
    pub const AUTOSTART: &str = "Autostart";
    pub const WINDOW_WIDTH: &str = "WindowWidth";
    pub const WINDOW_HEIGHT: &str = "WindowHeight";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectionState {
    #[default]
    NotApplicable,
    Connecting,
    Connected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionErrorKind {
    ConnectionRefused,
    WebSocketNotSupported,
    NotAuthorized,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionError {
    pub kind: ConnectionErrorKind,
    pub message: String,
    pub details: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConnectionDetails {
    pub state: ConnectionState,
    pub error: Option<ConnectionError>,
    pub next_retry_time: i64,
    /// ms timestamp at which we left CONNECTED (0 = connected); drives the connection-lost alert
    pub disconnected_since: i64,
}

impl ConnectionDetails {
    pub fn has_error(&self) -> bool {
        self.error.is_some()
    }
}

pub struct Repository {
    pub db: Database,
    prefs: Prefs,
    connection_details: Mutex<HashMap<String, ConnectionDetails>>,
    force_reconnect_versions: Mutex<HashMap<String, i64>>,
    /// The subscription currently shown in the detail view (no popups for it)
    pub detail_view_subscription_id: AtomicI64,
    changes: watch::Sender<u64>,
    subscriptions_changed: watch::Sender<u64>,
}

impl Repository {
    pub fn new(db: Database, prefs: Prefs) -> Arc<Self> {
        Arc::new(Self {
            db,
            prefs,
            connection_details: Mutex::new(HashMap::new()),
            force_reconnect_versions: Mutex::new(HashMap::new()),
            detail_view_subscription_id: AtomicI64::new(0),
            changes: watch::channel(0).0,
            subscriptions_changed: watch::channel(0).0,
        })
    }

    /// Fires whenever any data shown in the UI changes.
    pub fn subscribe_changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Fires when the set of subscriptions (or their connection-relevant settings) changes.
    pub fn subscribe_subscription_changes(&self) -> watch::Receiver<u64> {
        self.subscriptions_changed.subscribe()
    }

    pub fn notify_changed(&self) {
        self.changes.send_modify(|v| *v += 1);
    }

    fn notify_subscriptions_changed(&self) {
        self.subscriptions_changed.send_modify(|v| *v += 1);
        self.notify_changed();
    }

    // Subscriptions

    pub fn get_subscriptions(&self) -> Vec<Subscription> {
        self.db.list_subscriptions().unwrap_or_else(|e| {
            log::warn!("Cannot list subscriptions: {e}");
            Vec::new()
        })
    }

    pub fn get_subscription(&self, id: i64) -> Option<Subscription> {
        self.db.get_subscription(id).ok().flatten()
    }

    pub fn get_subscription_by_topic(&self, base_url: &str, topic: &str) -> Option<Subscription> {
        self.db
            .get_subscription_by_topic(base_url, topic)
            .ok()
            .flatten()
    }

    pub fn get_subscription_by_connector_token(&self, token: &str) -> Option<Subscription> {
        self.db
            .get_subscription_by_connector_token(token)
            .ok()
            .flatten()
    }

    pub fn add_subscription(&self, s: &Subscription) -> Result<()> {
        self.db.add_subscription(s)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn update_subscription(&self, s: &Subscription) -> Result<()> {
        self.db.update_subscription(s)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn update_subscription_icon(&self, id: i64, icon: Option<&str>) {
        let _ = self.db.update_subscription_icon(id, icon);
        self.notify_changed();
    }

    pub fn remove_subscription(&self, s: &Subscription) -> Result<()> {
        self.db.remove_subscription(s.id)?;
        self.update_connection_details(&s.base_url, ConnectionState::NotApplicable, None, 0);
        self.notify_subscriptions_changed();
        Ok(())
    }

    // Notifications

    pub fn get_notifications(&self) -> Vec<Notification> {
        self.db.list_notifications().unwrap_or_default()
    }

    pub fn get_notifications_for(&self, subscription_id: i64, query: &str) -> Vec<Notification> {
        self.db
            .list_notifications_for(subscription_id, query)
            .unwrap_or_default()
    }

    pub fn get_notification(&self, id: &str) -> Option<Notification> {
        self.db.get_notification(id).ok().flatten()
    }

    /// Adds a notification. Returns false if it already existed or isn't a regular message.
    pub fn add_notification(&self, n: &Notification) -> bool {
        if n.event != EVENT_MESSAGE || self.get_notification(&n.id).is_some() {
            return false;
        }
        if !n.sequence_id.is_empty() {
            let _ = self
                .db
                .mark_as_deleted_by_sequence_id(n.subscription_id, &n.sequence_id);
        }
        let _ = self
            .db
            .update_last_notification_id(n.subscription_id, &n.id);
        let ok = self.db.add_notification(n).is_ok();
        self.notify_changed();
        ok
    }

    pub fn update_notification(&self, n: &Notification) {
        if let Err(e) = self.db.update_notification(n) {
            log::warn!("Cannot update notification {}: {e}", n.id);
        }
        self.notify_changed();
    }

    pub fn undelete_notification(&self, id: &str) {
        let _ = self.db.undelete(id);
        self.notify_changed();
    }

    pub fn mark_as_deleted(&self, id: &str) {
        let _ = self.db.mark_as_deleted(id);
        self.notify_changed();
    }

    pub fn mark_as_deleted_by_sequence_id(&self, subscription_id: i64, sequence_id: &str) {
        let _ = self
            .db
            .mark_as_deleted_by_sequence_id(subscription_id, sequence_id);
        self.notify_changed();
    }

    pub fn update_last_notification_id(&self, subscription_id: i64, id: &str) {
        let _ = self.db.update_last_notification_id(subscription_id, id);
    }

    pub fn get_last_notification_id(&self, ids: &[i64]) -> Option<String> {
        self.db.get_last_notification_id(ids).ok().flatten()
    }

    pub fn mark_all_as_deleted(&self, subscription_id: i64) {
        let _ = self.db.mark_all_as_deleted(subscription_id);
        self.notify_changed();
    }

    pub fn mark_all_as_read(&self, subscription_id: i64) {
        let _ = self.db.mark_all_as_read(subscription_id);
        self.notify_changed();
    }

    pub fn mark_as_read_by_sequence_id(&self, subscription_id: i64, sequence_id: &str) {
        let _ = self
            .db
            .mark_as_read_by_sequence_id(subscription_id, sequence_id);
        self.notify_changed();
    }

    // Users

    pub fn get_users(&self) -> Vec<User> {
        self.db.list_users().unwrap_or_default()
    }

    pub fn get_user(&self, base_url: &str) -> Option<User> {
        self.db.get_user(base_url).ok().flatten()
    }

    pub fn add_user(&self, u: &User) -> Result<()> {
        self.db.add_user(u)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn update_user(&self, u: &User) -> Result<()> {
        self.db.update_user(u)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn delete_user(&self, base_url: &str) {
        let _ = self.db.delete_user(base_url);
        self.notify_subscriptions_changed();
    }

    // Custom headers

    pub fn get_custom_headers(&self) -> Vec<CustomHeader> {
        self.db.list_custom_headers().unwrap_or_default()
    }

    pub fn get_custom_headers_for(&self, base_url: &str) -> Vec<CustomHeader> {
        self.db.get_custom_headers(base_url).unwrap_or_default()
    }

    pub fn add_custom_header(&self, h: &CustomHeader) -> Result<()> {
        self.db.add_custom_header(h)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn update_custom_header(&self, old: &CustomHeader, new: &CustomHeader) -> Result<()> {
        self.db.delete_custom_header(&old.base_url, &old.name)?;
        self.db.add_custom_header(new)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn delete_custom_header(&self, h: &CustomHeader) {
        let _ = self.db.delete_custom_header(&h.base_url, &h.name);
        self.notify_subscriptions_changed();
    }

    // Certificates

    pub fn get_trusted_certificates(&self) -> Vec<TrustedCertificate> {
        self.db.list_trusted_certificates().unwrap_or_default()
    }

    pub fn get_trusted_certificate(&self, base_url: &str) -> Option<TrustedCertificate> {
        self.db.get_trusted_certificate(base_url).ok().flatten()
    }

    pub fn add_trusted_certificate(&self, base_url: &str, pem: &str) -> Result<()> {
        self.db.add_trusted_certificate(base_url, pem)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn remove_trusted_certificate(&self, base_url: &str) {
        let _ = self.db.remove_trusted_certificate(base_url);
        self.notify_subscriptions_changed();
    }

    pub fn get_client_certificates(&self) -> Vec<ClientCertificate> {
        self.db.list_client_certificates().unwrap_or_default()
    }

    pub fn get_client_certificate(&self, base_url: &str) -> Option<ClientCertificate> {
        self.db.get_client_certificate(base_url).ok().flatten()
    }

    pub fn add_client_certificate(
        &self,
        base_url: &str,
        p12_base64: &str,
        password: &str,
    ) -> Result<()> {
        self.db
            .add_client_certificate(base_url, p12_base64, password)?;
        self.notify_subscriptions_changed();
        Ok(())
    }

    pub fn remove_client_certificate(&self, base_url: &str) {
        let _ = self.db.remove_client_certificate(base_url);
        self.notify_subscriptions_changed();
    }

    // Settings

    pub fn set_min_priority(&self, p: i32) {
        if p <= MIN_PRIORITY_ANY {
            self.prefs.remove(keys::MIN_PRIORITY)
        } else {
            self.prefs.set(keys::MIN_PRIORITY, p)
        }
    }
    pub fn get_min_priority(&self) -> i32 {
        self.prefs
            .get_i64(keys::MIN_PRIORITY, MIN_PRIORITY_ANY as i64) as i32
    }

    pub fn get_auto_download_max_size(&self) -> i64 {
        self.prefs
            .get_i64(keys::AUTO_DOWNLOAD, AUTO_DOWNLOAD_DEFAULT)
    }
    pub fn set_auto_download_max_size(&self, v: i64) {
        self.prefs.set(keys::AUTO_DOWNLOAD, v)
    }

    pub fn get_auto_delete_seconds(&self) -> i64 {
        self.prefs
            .get_i64(keys::AUTO_DELETE, AUTO_DELETE_DEFAULT_SECONDS)
    }
    pub fn set_auto_delete_seconds(&self, v: i64) {
        self.prefs.set(keys::AUTO_DELETE, v)
    }

    pub fn get_dark_mode(&self) -> i64 {
        self.prefs.get_i64(keys::DARK_MODE, DARK_MODE_SYSTEM)
    }
    pub fn set_dark_mode(&self, mode: i64) {
        if mode == DARK_MODE_SYSTEM {
            self.prefs.remove(keys::DARK_MODE)
        } else {
            self.prefs.set(keys::DARK_MODE, mode)
        }
        self.notify_changed();
    }

    /// Language tag, "" = system default
    pub fn get_language(&self) -> String {
        self.prefs.get_string(keys::LANGUAGE).unwrap_or_default()
    }
    pub fn set_language(&self, tag: &str) {
        if tag.is_empty() {
            self.prefs.remove(keys::LANGUAGE)
        } else {
            self.prefs.set(keys::LANGUAGE, tag)
        }
    }

    pub fn get_connection_protocol(&self) -> String {
        self.prefs
            .get_string(keys::CONNECTION_PROTOCOL)
            .unwrap_or_else(|| CONNECTION_PROTOCOL_JSONHTTP.into())
    }
    pub fn set_connection_protocol(&self, p: &str) {
        self.prefs.set(keys::CONNECTION_PROTOCOL, p);
        self.notify_subscriptions_changed();
    }

    pub fn get_broadcast_enabled(&self) -> bool {
        self.prefs.get_bool(keys::BROADCAST_ENABLED, true)
    }
    pub fn set_broadcast_enabled(&self, v: bool) {
        self.prefs.set(keys::BROADCAST_ENABLED, v)
    }

    pub fn get_unified_push_enabled(&self) -> bool {
        self.prefs.get_bool(keys::UNIFIEDPUSH_ENABLED, true)
    }
    pub fn set_unified_push_enabled(&self, v: bool) {
        self.prefs.set(keys::UNIFIEDPUSH_ENABLED, v)
    }

    pub fn get_insistent_max_priority_enabled(&self) -> bool {
        self.prefs.get_bool(keys::INSISTENT_MAX_PRIORITY, false)
    }
    pub fn set_insistent_max_priority_enabled(&self, v: bool) {
        self.prefs.set(keys::INSISTENT_MAX_PRIORITY, v)
    }

    pub fn get_record_logs(&self) -> bool {
        self.prefs.get_bool(keys::RECORD_LOGS, false)
    }
    pub fn set_record_logs_enabled(&self, v: bool) {
        self.prefs.set(keys::RECORD_LOGS, v)
    }

    pub fn get_message_bar_enabled(&self) -> bool {
        self.prefs.get_bool(keys::MESSAGE_BAR_ENABLED, true)
    }
    pub fn set_message_bar_enabled(&self, v: bool) {
        self.prefs.set(keys::MESSAGE_BAR_ENABLED, v);
        self.notify_changed();
    }

    pub fn get_websocket_remind_time(&self) -> i64 {
        self.prefs
            .get_i64(keys::WEBSOCKET_REMIND_TIME, WEBSOCKET_REMIND_TIME_ALWAYS)
    }
    pub fn set_websocket_remind_time(&self, t: i64) {
        self.prefs.set(keys::WEBSOCKET_REMIND_TIME, t);
        self.notify_changed();
    }

    pub fn get_connection_alert_seconds(&self) -> i64 {
        self.prefs
            .get_i64(keys::CONNECTION_ALERT_SECONDS, CONNECTION_ALERT_NEVER)
    }
    pub fn set_connection_alert_seconds(&self, s: i64) {
        self.prefs.set(keys::CONNECTION_ALERT_SECONDS, s);
        self.prefs.set(keys::CONNECTION_ALERT_SNOOZE_UNTIL, 0);
    }

    pub fn get_connection_alert_snooze_until_time(&self) -> i64 {
        self.prefs.get_i64(keys::CONNECTION_ALERT_SNOOZE_UNTIL, 0)
    }
    pub fn set_connection_alert_snooze_until_time(&self, t: i64) {
        self.prefs.set(keys::CONNECTION_ALERT_SNOOZE_UNTIL, t)
    }

    pub fn get_default_base_url(&self) -> Option<String> {
        self.prefs
            .get_string(keys::DEFAULT_BASE_URL)
            .or_else(|| self.prefs.get_string(keys::UNIFIED_PUSH_BASE_URL))
            .filter(|s| !s.is_empty())
    }
    pub fn set_default_base_url(&self, url: &str) {
        self.prefs.remove(keys::UNIFIED_PUSH_BASE_URL);
        if url.is_empty() {
            self.prefs.remove(keys::DEFAULT_BASE_URL)
        } else {
            self.prefs.set(keys::DEFAULT_BASE_URL, url)
        }
        self.notify_changed();
    }

    /// Default server: user setting or https://ntfy.sh
    pub fn effective_default_base_url(&self) -> String {
        self.get_default_base_url()
            .unwrap_or_else(|| crate::util::APP_BASE_URL.to_string())
    }

    pub fn is_global_muted(&self) -> bool {
        crate::util::is_muted(self.get_global_muted_until())
    }
    pub fn get_global_muted_until(&self) -> i64 {
        self.prefs.get_i64(keys::MUTED_UNTIL, 0)
    }
    pub fn set_global_muted_until(&self, t: i64) {
        self.prefs.set(keys::MUTED_UNTIL, t);
        self.notify_changed();
    }

    /// Resets the global "muted until" if it has expired. Returns true if it changed.
    pub fn check_global_muted_until(&self) -> bool {
        let t = self.get_global_muted_until();
        if t > 1 && now_secs() > t {
            self.set_global_muted_until(0);
            return true;
        }
        false
    }

    pub fn get_last_share_topics(&self) -> Vec<String> {
        self.prefs
            .get_string(keys::LAST_TOPICS)
            .unwrap_or_default()
            .split('\n')
            .filter(|t| valid_url(t))
            .map(String::from)
            .collect()
    }
    pub fn add_last_share_topic(&self, topic: &str) {
        let mut topics: Vec<String> = self
            .get_last_share_topics()
            .into_iter()
            .filter(|t| t != topic)
            .collect();
        topics.push(topic.to_string());
        let start = topics.len().saturating_sub(LAST_TOPICS_COUNT);
        self.prefs
            .set(keys::LAST_TOPICS, topics[start..].join("\n"));
    }

    // Desktop-specific settings

    pub fn get_close_to_tray(&self) -> bool {
        self.prefs.get_bool(keys::CLOSE_TO_TRAY, true)
    }
    pub fn set_close_to_tray(&self, v: bool) {
        self.prefs.set(keys::CLOSE_TO_TRAY, v)
    }
    pub fn get_start_minimized(&self) -> bool {
        self.prefs.get_bool(keys::START_MINIMIZED, false)
    }
    pub fn set_start_minimized(&self, v: bool) {
        self.prefs.set(keys::START_MINIMIZED, v)
    }
    pub fn set_autostart(&self, v: bool) {
        self.prefs.set(keys::AUTOSTART, v)
    }
    pub fn get_window_size(&self) -> (f32, f32) {
        (
            self.prefs.get_i64(keys::WINDOW_WIDTH, 420) as f32,
            self.prefs.get_i64(keys::WINDOW_HEIGHT, 760) as f32,
        )
    }
    pub fn set_window_size(&self, w: f32, h: f32) {
        if (w, h) != self.get_window_size() {
            self.prefs.set(keys::WINDOW_WIDTH, w as i64);
            self.prefs.set(keys::WINDOW_HEIGHT, h as i64);
        }
    }

    // Connection details

    pub fn update_connection_details(
        &self,
        base_url: &str,
        state: ConnectionState,
        error: Option<ConnectionError>,
        next_retry_time: i64,
    ) {
        let changed = {
            let mut map = self.connection_details.lock();
            let current = map.get(base_url).cloned();
            // Routine drops are reported without error, but must keep the disconnection clock running
            let disconnected_since = match state {
                ConnectionState::Connected | ConnectionState::NotApplicable => 0,
                _ => match &current {
                    Some(c) if c.disconnected_since > 0 => c.disconnected_since,
                    _ => now_millis(),
                },
            };
            let details = ConnectionDetails {
                state,
                error: error.clone(),
                next_retry_time,
                disconnected_since,
            };
            if current.as_ref() != Some(&details) {
                if state == ConnectionState::NotApplicable && error.is_none() {
                    map.remove(base_url);
                } else {
                    map.insert(base_url.to_string(), details);
                }
                true
            } else {
                false
            }
        };
        if changed {
            log::debug!(
                "Connection details updated for {base_url}: state={state:?}, error={:?}, nextRetry={next_retry_time}",
                error.as_ref().map(|e| &e.message)
            );
            self.notify_changed();
        }
    }

    pub fn get_connection_details(&self) -> HashMap<String, ConnectionDetails> {
        self.connection_details.lock().clone()
    }

    pub fn get_connection_details_for(&self, base_url: &str) -> ConnectionDetails {
        self.connection_details
            .lock()
            .get(base_url)
            .cloned()
            .unwrap_or_default()
    }

    pub fn get_connection_force_reconnect_version(&self, base_url: &str) -> i64 {
        self.force_reconnect_versions
            .lock()
            .get(base_url)
            .copied()
            .unwrap_or(0)
    }

    pub fn increment_connection_force_reconnect_version(&self, base_url: &str) {
        *self
            .force_reconnect_versions
            .lock()
            .entry(base_url.to_string())
            .or_insert(0) += 1;
        self.subscriptions_changed.send_modify(|v| *v += 1);
    }

    pub fn detail_view_subscription_id(&self) -> i64 {
        self.detail_view_subscription_id.load(Ordering::Relaxed)
    }

    pub fn set_detail_view_subscription_id(&self, id: i64) {
        self.detail_view_subscription_id
            .store(id, Ordering::Relaxed);
    }
}
