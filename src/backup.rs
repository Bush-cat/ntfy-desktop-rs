//! Backup and restore, compatible with the Android app's JSON format ("ntfy2586", version 1).
//! Ported from `backup/Backuper.kt`.

use crate::db;
use crate::repository::*;
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FILE_MAGIC: &str = "ntfy2586";
const FILE_VERSION: i32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupFile {
    magic: String,
    version: i32,
    settings: Option<Settings>,
    subscriptions: Option<Vec<Subscription>>,
    notifications: Option<Vec<Notification>>,
    users: Option<Vec<User>>,
    #[serde(default)]
    trusted_certificates: Option<Vec<TrustedCertificateBackup>>,
    #[serde(default)]
    client_certificates: Option<Vec<ClientCertificateBackup>>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    min_priority: Option<i32>,
    auto_download_max_size: Option<i64>,
    auto_delete_seconds: Option<i64>,
    dark_mode: Option<i64>,
    dynamic_colors: Option<bool>,
    connection_protocol: Option<String>,
    broadcast_enabled: Option<bool>,
    record_logs: Option<bool>,
    default_base_url: Option<String>,
    muted_until: Option<i64>,
    connection_alert_seconds: Option<i64>,
    last_shared_topics: Option<Vec<String>>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Subscription {
    id: i64,
    base_url: String,
    topic: String,
    instant: bool,
    #[serde(default)]
    dedicated_channels: bool,
    #[serde(default)]
    muted_until: i64,
    min_priority: Option<i32>,
    auto_delete: Option<i64>,
    insistent: Option<i32>,
    last_notification_id: Option<String>,
    icon: Option<String>,
    up_app_id: Option<String>,
    up_connector_token: Option<String>,
    display_name: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Notification {
    id: String,
    subscription_id: i64,
    timestamp: i64,
    #[serde(rename = "sequence_id")]
    sequence_id: Option<String>,
    #[serde(default)]
    title: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    content_type: String,
    #[serde(default)]
    encoding: String,
    #[serde(default = "default_priority")]
    priority: i32,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    click: String,
    icon: Option<Icon>,
    actions: Option<Vec<Action>>,
    attachment: Option<Attachment>,
    #[serde(default)]
    deleted: bool,
}

fn default_priority() -> i32 {
    3
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Action {
    id: String,
    action: String,
    label: String,
    clear: Option<bool>,
    url: Option<String>,
    method: Option<String>,
    headers: Option<BTreeMap<String, String>>,
    body: Option<String>,
    intent: Option<String>,
    extras: Option<BTreeMap<String, String>>,
    #[serde(default)]
    value: Option<String>,
    progress: Option<i32>,
    error: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    name: String,
    #[serde(rename = "type")]
    type_: Option<String>,
    size: Option<i64>,
    expires: Option<i64>,
    url: String,
    content_uri: Option<String>,
    progress: i32,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Icon {
    url: Option<String>,
    content_uri: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    base_url: String,
    username: String,
    password: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrustedCertificateBackup {
    base_url: String,
    pem: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientCertificateBackup {
    base_url: String,
    p12_base64: String,
    password: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Everything,
    EverythingNoUsers,
    SettingsOnly,
}

impl BackupKind {
    pub fn file_name(self) -> String {
        let ts = chrono::Local::now().format("%y%m%d-%H%M");
        match self {
            BackupKind::Everything => format!("ntfy-backup-{ts}.json"),
            BackupKind::EverythingNoUsers => format!("ntfy-backup-no-users-{ts}.json"),
            BackupKind::SettingsOnly => format!("ntfy-settings-{ts}.json"),
        }
    }
}

fn create_settings(repo: &Repository) -> Settings {
    // Android dark mode values: -1 = system, 1 = light, 2 = dark (same as ours)
    Settings {
        min_priority: Some(repo.get_min_priority()),
        auto_download_max_size: Some(repo.get_auto_download_max_size()),
        auto_delete_seconds: Some(repo.get_auto_delete_seconds()),
        dark_mode: Some(repo.get_dark_mode()),
        dynamic_colors: Some(false),
        connection_protocol: Some(repo.get_connection_protocol()),
        broadcast_enabled: Some(repo.get_broadcast_enabled()),
        record_logs: Some(repo.get_record_logs()),
        default_base_url: Some(repo.get_default_base_url().unwrap_or_default()),
        muted_until: Some(repo.get_global_muted_until()),
        connection_alert_seconds: Some(repo.get_connection_alert_seconds()),
        last_shared_topics: Some(repo.get_last_share_topics()),
    }
}

pub fn settings_as_string(repo: &Repository) -> String {
    serde_json::to_string_pretty(&create_settings(repo)).unwrap_or_default()
}

pub fn create_backup(repo: &Repository, kind: BackupKind) -> Result<String> {
    let with_subscriptions = kind != BackupKind::SettingsOnly;
    let with_users = kind == BackupKind::Everything;
    let file = BackupFile {
        magic: FILE_MAGIC.into(),
        version: FILE_VERSION,
        settings: Some(create_settings(repo)),
        subscriptions: with_subscriptions.then(|| {
            repo.get_subscriptions()
                .into_iter()
                .map(|s| Subscription {
                    id: s.id,
                    base_url: s.base_url,
                    topic: s.topic,
                    instant: s.instant,
                    dedicated_channels: s.dedicated_channels,
                    muted_until: s.muted_until,
                    min_priority: Some(s.min_priority),
                    auto_delete: Some(s.auto_delete),
                    insistent: Some(s.insistent),
                    last_notification_id: s.last_notification_id,
                    icon: s.icon,
                    up_app_id: s.up_app_id,
                    up_connector_token: s.up_connector_token,
                    display_name: s.display_name,
                })
                .collect()
        }),
        notifications: with_subscriptions.then(|| {
            repo.get_notifications()
                .into_iter()
                .map(|n| Notification {
                    id: n.id,
                    subscription_id: n.subscription_id,
                    timestamp: n.timestamp,
                    sequence_id: Some(n.sequence_id),
                    title: n.title,
                    message: n.message,
                    content_type: n.content_type,
                    encoding: n.encoding,
                    priority: n.priority,
                    tags: n.tags,
                    click: n.click,
                    icon: n.icon.filter(|i| i.has_valid_url()).map(|i| Icon {
                        url: i.url,
                        content_uri: i.content_uri,
                    }),
                    actions: n.actions.map(|a| {
                        a.into_iter()
                            .map(|a| Action {
                                id: a.id,
                                action: a.action,
                                label: a.label,
                                clear: a.clear,
                                url: a.url,
                                method: a.method,
                                headers: a.headers,
                                body: a.body,
                                intent: a.intent,
                                extras: a.extras,
                                value: a.value,
                                progress: a.progress,
                                error: a.error,
                            })
                            .collect()
                    }),
                    attachment: n.attachment.map(|a| Attachment {
                        name: a.name,
                        type_: a.type_,
                        size: a.size,
                        expires: a.expires,
                        url: a.url,
                        content_uri: a.content_uri,
                        progress: a.progress,
                    }),
                    deleted: n.deleted,
                })
                .collect()
        }),
        users: with_users.then(|| {
            repo.get_users()
                .into_iter()
                .map(|u| User {
                    base_url: u.base_url,
                    username: u.username,
                    password: u.password,
                })
                .collect()
        }),
        trusted_certificates: Some(
            repo.get_trusted_certificates()
                .into_iter()
                .map(|c| TrustedCertificateBackup {
                    base_url: c.base_url,
                    pem: c.pem,
                })
                .collect(),
        ),
        client_certificates: Some(
            repo.get_client_certificates()
                .into_iter()
                .map(|c| ClientCertificateBackup {
                    base_url: c.base_url,
                    p12_base64: c.p12_base64,
                    password: c.password,
                })
                .collect(),
        ),
    };
    Ok(serde_json::to_string(&file)?)
}

#[derive(Debug, thiserror::Error)]
#[error("Invalid backup file format")]
pub struct InvalidBackupFile;

pub fn restore(repo: &Repository, json: &str) -> Result<()> {
    let file: BackupFile = serde_json::from_str(json)?;
    if file.magic != FILE_MAGIC {
        bail!(InvalidBackupFile);
    }
    if let Some(s) = file.settings {
        if let Some(v) = s.min_priority {
            repo.set_min_priority(v);
        }
        if let Some(v) = s.auto_download_max_size {
            repo.set_auto_download_max_size(v);
        }
        if let Some(v) = s.auto_delete_seconds {
            repo.set_auto_delete_seconds(v);
        }
        if let Some(v) = s.dark_mode {
            repo.set_dark_mode(v);
        }
        if let Some(v) = s.connection_protocol {
            repo.set_connection_protocol(&v);
        }
        if let Some(v) = s.broadcast_enabled {
            repo.set_broadcast_enabled(v);
        }
        if let Some(v) = s.record_logs {
            repo.set_record_logs_enabled(v);
            crate::logs::set_record(v);
        }
        if let Some(v) = s.default_base_url {
            repo.set_default_base_url(&v);
        }
        if let Some(v) = s.muted_until {
            repo.set_global_muted_until(v);
        }
        if let Some(v) = s.connection_alert_seconds {
            repo.set_connection_alert_seconds(v);
        }
        for t in s.last_shared_topics.unwrap_or_default() {
            repo.add_last_share_topic(&t);
        }
    }
    for s in file.subscriptions.unwrap_or_default() {
        let sub = db::Subscription {
            id: s.id,
            base_url: s.base_url,
            topic: s.topic,
            instant: s.instant,
            dedicated_channels: s.dedicated_channels,
            muted_until: s.muted_until,
            min_priority: s.min_priority.unwrap_or(MIN_PRIORITY_USE_GLOBAL),
            auto_delete: s.auto_delete.unwrap_or(AUTO_DELETE_USE_GLOBAL),
            insistent: s.insistent.unwrap_or(INSISTENT_MAX_PRIORITY_USE_GLOBAL),
            last_notification_id: s.last_notification_id,
            // Android content:// URIs are meaningless here
            icon: s
                .icon
                .filter(|i| i.starts_with("file://") || i.starts_with('/')),
            up_app_id: s.up_app_id,
            up_connector_token: s.up_connector_token,
            display_name: s.display_name,
            ..Default::default()
        };
        if let Err(e) = repo.add_subscription(&sub) {
            log::warn!(
                "Unable to restore subscription {} ({}): {e}. Ignoring.",
                sub.id,
                crate::util::topic_url(&sub.base_url, &sub.topic)
            );
        }
    }
    let local = |u: Option<String>| u.filter(|u| u.starts_with("file://") || u.starts_with('/'));
    for n in file.notifications.unwrap_or_default() {
        let attachment = n.attachment.map(|a| {
            let content_uri = local(a.content_uri);
            db::Attachment {
                progress: if content_uri.is_none() && a.progress == db::ATTACHMENT_PROGRESS_DONE {
                    db::ATTACHMENT_PROGRESS_NONE
                } else {
                    a.progress
                },
                name: a.name,
                type_: a.type_,
                size: a.size,
                expires: a.expires,
                url: a.url,
                content_uri,
            }
        });
        let notification = db::Notification {
            sequence_id: n.sequence_id.unwrap_or_else(|| n.id.clone()),
            id: n.id,
            subscription_id: n.subscription_id,
            timestamp: n.timestamp,
            title: n.title,
            message: n.message,
            content_type: n.content_type,
            encoding: n.encoding,
            notification_id: 0,
            priority: n.priority,
            tags: n.tags,
            click: n.click,
            icon: n
                .icon
                .filter(|i| i.url.as_deref().is_some_and(|u| !u.is_empty()))
                .map(|i| db::Icon {
                    url: i.url,
                    content_uri: local(i.content_uri),
                }),
            actions: n.actions.map(|a| {
                a.into_iter()
                    .map(|a| db::Action {
                        id: a.id,
                        action: a.action,
                        label: a.label,
                        clear: a.clear,
                        url: a.url,
                        method: a.method,
                        headers: a.headers,
                        body: a.body,
                        intent: a.intent,
                        extras: a.extras,
                        value: a.value,
                        progress: a.progress,
                        error: a.error,
                    })
                    .collect()
            }),
            attachment,
            deleted: n.deleted,
            event: db::EVENT_MESSAGE.into(),
        };
        if !repo.add_notification(&notification) {
            log::debug!(
                "Unable to restore notification {}. Ignoring.",
                notification.id
            );
        }
    }
    for u in file.users.unwrap_or_default() {
        let user = db::User {
            base_url: u.base_url,
            username: u.username,
            password: u.password,
        };
        if let Err(e) = repo.add_user(&user) {
            log::warn!(
                "Unable to restore user {} / {}: {e}. Ignoring.",
                user.base_url,
                user.username
            );
        }
    }
    for c in file.trusted_certificates.unwrap_or_default() {
        match crate::certs::parse_pem_certificate(&c.pem) {
            Ok(_) => {
                let _ = repo.add_trusted_certificate(&c.base_url, &c.pem);
            }
            Err(e) => log::warn!(
                "Unable to restore trusted certificate for {}: {e}. Ignoring.",
                c.base_url
            ),
        }
    }
    for c in file.client_certificates.unwrap_or_default() {
        let _ = repo.add_client_certificate(&c.base_url, &c.p12_base64, &c.password);
    }
    repo.notify_changed();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let repo = Repository::new(
            db::Database::open_in_memory().unwrap(),
            crate::prefs::Prefs::in_memory(),
        );
        repo.add_subscription(&db::Subscription {
            id: 5,
            base_url: "https://x.com".into(),
            topic: "t".into(),
            auto_delete: -1,
            insistent: -1,
            ..Default::default()
        })
        .unwrap();
        repo.add_user(&db::User {
            base_url: "https://x.com".into(),
            username: "u".into(),
            password: "p".into(),
        })
        .unwrap();
        repo.set_min_priority(3);
        let json = create_backup(&repo, BackupKind::Everything).unwrap();
        assert!(json.contains("\"magic\":\"ntfy2586\""));
        assert!(json.contains("\"baseUrl\":\"https://x.com\""));
        let repo2 = Repository::new(
            db::Database::open_in_memory().unwrap(),
            crate::prefs::Prefs::in_memory(),
        );
        restore(&repo2, &json).unwrap();
        assert_eq!(repo2.get_subscriptions().len(), 1);
        assert_eq!(repo2.get_users().len(), 1);
        assert_eq!(repo2.get_min_priority(), 3);
        assert!(restore(&repo2, r#"{"magic":"nope","version":1}"#).is_err());
    }
}
