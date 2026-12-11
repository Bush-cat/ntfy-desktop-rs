//! SQLite storage. The schema mirrors the Android Room database (version 18).

use anyhow::Result;
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const ATTACHMENT_PROGRESS_NONE: i32 = -1;
pub const ATTACHMENT_PROGRESS_INDETERMINATE: i32 = -2;
pub const ATTACHMENT_PROGRESS_FAILED: i32 = -3;
pub const ATTACHMENT_PROGRESS_DELETED: i32 = -4;
pub const ATTACHMENT_PROGRESS_DONE: i32 = 100;

pub const EVENT_MESSAGE: &str = "message";
pub const EVENT_MESSAGE_DELETE: &str = "message_delete";
pub const EVENT_MESSAGE_CLEAR: &str = "message_clear";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Subscription {
    pub id: i64,
    pub base_url: String,
    pub topic: String,
    pub instant: bool,
    pub muted_until: i64,
    pub min_priority: i32,
    pub auto_delete: i64,
    pub insistent: i32,
    pub last_notification_id: Option<String>,
    pub icon: Option<String>,
    pub up_app_id: Option<String>,
    pub up_connector_token: Option<String>,
    pub display_name: Option<String>,
    pub dedicated_channels: bool,
    // Not persisted
    pub total_count: i64,
    pub new_count: i64,
    pub last_active: i64,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Notification {
    pub id: String,
    pub subscription_id: i64,
    pub timestamp: i64,
    pub sequence_id: String,
    pub title: String,
    pub message: String,
    pub content_type: String,
    pub encoding: String,
    /// Desktop notification ID; 0 means "read" (no popup, no "new" marker)
    pub notification_id: i32,
    pub priority: i32,
    pub tags: String,
    pub click: String,
    pub icon: Option<Icon>,
    pub actions: Option<Vec<Action>>,
    pub attachment: Option<Attachment>,
    pub deleted: bool,
    /// In-memory event type (message, message_delete, message_clear)
    pub event: String,
}

impl Notification {
    pub fn is_markdown(&self) -> bool {
        self.content_type == "text/markdown"
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Attachment {
    pub name: String,
    pub type_: Option<String>,
    pub size: Option<i64>,
    pub expires: Option<i64>,
    pub url: String,
    /// After it's downloaded: the local file:// URI
    pub content_uri: Option<String>,
    pub progress: i32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Icon {
    pub url: Option<String>,
    pub content_uri: Option<String>,
}

impl Icon {
    pub fn has_valid_url(&self) -> bool {
        self.url.as_deref().is_some_and(|u| !u.is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Action {
    pub id: String,
    pub action: String,
    pub label: String,
    pub clear: Option<bool>,
    pub url: Option<String>,
    pub method: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub body: Option<String>,
    pub intent: Option<String>,
    pub extras: Option<BTreeMap<String, String>>,
    pub value: Option<String>,
    pub progress: Option<i32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct User {
    pub base_url: String,
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Default, Hash)]
pub struct TrustedCertificate {
    pub base_url: String,
    pub pem: String,
}

#[derive(Debug, Clone, PartialEq, Default, Hash)]
pub struct ClientCertificate {
    pub base_url: String,
    pub p12_base64: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CustomHeader {
    pub base_url: String,
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LogEntry {
    pub id: i64,
    pub timestamp: i64,
    pub tag: String,
    pub level: i32,
    pub message: String,
    pub exception: Option<String>,
}

const SCHEMA_VERSION: i32 = 18;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS Subscription (
  id INTEGER NOT NULL, baseUrl TEXT NOT NULL, topic TEXT NOT NULL, instant INTEGER NOT NULL DEFAULT('0'),
  mutedUntil INTEGER NOT NULL DEFAULT('0'), upAppId TEXT, upConnectorToken TEXT,
  minPriority INT NOT NULL DEFAULT (0), autoDelete INT NOT NULL DEFAULT (-1), icon TEXT,
  lastNotificationId TEXT, displayName TEXT, insistent INTEGER NOT NULL DEFAULT (-1),
  dedicatedChannels INTEGER NOT NULL DEFAULT (0), PRIMARY KEY(id));
CREATE UNIQUE INDEX IF NOT EXISTS index_Subscription_baseUrl_topic ON Subscription (baseUrl, topic);
CREATE UNIQUE INDEX IF NOT EXISTS index_Subscription_upConnectorToken ON Subscription (upConnectorToken);
CREATE TABLE IF NOT EXISTS Notification (
  id TEXT NOT NULL, subscriptionId INTEGER NOT NULL, timestamp INTEGER NOT NULL, title TEXT NOT NULL,
  message TEXT NOT NULL, notificationId INTEGER NOT NULL, priority INTEGER NOT NULL DEFAULT(3), tags TEXT NOT NULL,
  deleted INTEGER NOT NULL, click TEXT NOT NULL DEFAULT(''), attachment_name TEXT, attachment_type TEXT,
  attachment_size INT, attachment_expires INT, attachment_url TEXT, attachment_contentUri TEXT,
  attachment_progress INT, encoding TEXT NOT NULL DEFAULT(''), actions TEXT, icon_url TEXT, icon_contentUri TEXT,
  contentType TEXT NOT NULL DEFAULT (''), sequenceId TEXT NOT NULL DEFAULT '', PRIMARY KEY(id, subscriptionId));
CREATE TABLE IF NOT EXISTS Log (id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL, timestamp INT NOT NULL, tag TEXT NOT NULL,
  level INT NOT NULL, message TEXT NOT NULL, exception TEXT);
CREATE TABLE IF NOT EXISTS User (baseUrl TEXT NOT NULL, username TEXT NOT NULL, password TEXT NOT NULL, PRIMARY KEY(baseUrl));
CREATE TABLE IF NOT EXISTS CustomHeader (baseUrl TEXT NOT NULL, name TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(baseUrl, name));
CREATE TABLE IF NOT EXISTS TrustedCertificate (baseUrl TEXT NOT NULL, pem TEXT NOT NULL, PRIMARY KEY(baseUrl));
CREATE TABLE IF NOT EXISTS ClientCertificate (baseUrl TEXT NOT NULL, p12Base64 TEXT NOT NULL, password TEXT NOT NULL, PRIMARY KEY(baseUrl));
"#;

const SUBSCRIPTION_SELECT: &str = r#"
SELECT s.id, s.baseUrl, s.topic, s.instant, s.mutedUntil, s.minPriority, s.autoDelete, s.insistent,
  s.lastNotificationId, s.icon, s.upAppId, s.upConnectorToken, s.displayName, s.dedicatedChannels,
  COUNT(n.id) totalCount,
  COUNT(CASE n.notificationId WHEN 0 THEN NULL ELSE n.id END) newCount,
  IFNULL(MAX(n.timestamp),0) AS lastActive
FROM Subscription AS s
LEFT JOIN Notification AS n ON s.id=n.subscriptionId AND n.deleted != 1
"#;

pub struct Database {
    conn: Mutex<Connection>,
}

fn subscription_from_row(r: &Row) -> rusqlite::Result<Subscription> {
    Ok(Subscription {
        id: r.get(0)?,
        base_url: r.get(1)?,
        topic: r.get(2)?,
        instant: r.get(3)?,
        muted_until: r.get(4)?,
        min_priority: r.get(5)?,
        auto_delete: r.get(6)?,
        insistent: r.get(7)?,
        last_notification_id: r.get(8)?,
        icon: r.get(9)?,
        up_app_id: r.get(10)?,
        up_connector_token: r.get(11)?,
        display_name: r.get(12)?,
        dedicated_channels: r.get(13)?,
        total_count: r.get(14)?,
        new_count: r.get(15)?,
        last_active: r.get(16)?,
    })
}

const NOTIFICATION_COLUMNS: &str = "id, subscriptionId, timestamp, sequenceId, title, message, contentType, encoding, \
    notificationId, priority, tags, click, icon_url, icon_contentUri, actions, attachment_name, attachment_type, \
    attachment_size, attachment_expires, attachment_url, attachment_contentUri, attachment_progress, deleted";

fn notification_from_row(r: &Row) -> rusqlite::Result<Notification> {
    let icon_url: Option<String> = r.get(12)?;
    let icon_content_uri: Option<String> = r.get(13)?;
    let actions: Option<String> = r.get(14)?;
    let attachment_url: Option<String> = r.get(19)?;
    let attachment_name: Option<String> = r.get(15)?;
    let attachment = match (attachment_name, attachment_url) {
        (Some(name), Some(url)) => Some(Attachment {
            name,
            type_: r.get(16)?,
            size: r.get(17)?,
            expires: r.get(18)?,
            url,
            content_uri: r.get(20)?,
            progress: r
                .get::<_, Option<i32>>(21)?
                .unwrap_or(ATTACHMENT_PROGRESS_NONE),
        }),
        _ => None,
    };
    let icon = if icon_url.is_some() || icon_content_uri.is_some() {
        Some(Icon {
            url: icon_url,
            content_uri: icon_content_uri,
        })
    } else {
        None
    };
    Ok(Notification {
        id: r.get(0)?,
        subscription_id: r.get(1)?,
        timestamp: r.get(2)?,
        sequence_id: r.get(3)?,
        title: r.get(4)?,
        message: r.get(5)?,
        content_type: r.get(6)?,
        encoding: r.get(7)?,
        notification_id: r.get(8)?,
        priority: r.get(9)?,
        tags: r.get(10)?,
        click: r.get(11)?,
        icon,
        actions: actions.and_then(|a| {
            serde_json::from_str::<Option<Vec<Action>>>(&a)
                .ok()
                .flatten()
        }),
        attachment,
        deleted: r.get(22)?,
        event: EVENT_MESSAGE.to_string(),
    })
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "busy_timeout", 5000)?;
        let version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version > SCHEMA_VERSION {
            anyhow::bail!(
                "Database version {version} is newer than supported version {SCHEMA_VERSION}"
            );
        }
        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    // Subscriptions

    pub fn list_subscriptions(&self) -> Result<Vec<Subscription>> {
        let c = self.conn.lock();
        let sql = format!(
            "{SUBSCRIPTION_SELECT} GROUP BY s.id ORDER BY s.upAppId ASC, MAX(n.timestamp) DESC"
        );
        let mut stmt = c.prepare_cached(&sql)?;
        let rows = stmt.query_map([], subscription_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_subscription(&self, id: i64) -> Result<Option<Subscription>> {
        let c = self.conn.lock();
        let sql = format!("{SUBSCRIPTION_SELECT} WHERE s.id = ?1 GROUP BY s.id");
        Ok(c.query_row(&sql, [id], subscription_from_row).optional()?)
    }

    pub fn get_subscription_by_topic(
        &self,
        base_url: &str,
        topic: &str,
    ) -> Result<Option<Subscription>> {
        let c = self.conn.lock();
        let sql =
            format!("{SUBSCRIPTION_SELECT} WHERE s.baseUrl = ?1 AND s.topic = ?2 GROUP BY s.id");
        Ok(c.query_row(&sql, [base_url, topic], subscription_from_row)
            .optional()?)
    }

    pub fn get_subscription_by_connector_token(&self, token: &str) -> Result<Option<Subscription>> {
        let c = self.conn.lock();
        let sql = format!("{SUBSCRIPTION_SELECT} WHERE s.upConnectorToken = ?1 GROUP BY s.id");
        Ok(c.query_row(&sql, [token], subscription_from_row)
            .optional()?)
    }

    pub fn add_subscription(&self, s: &Subscription) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "INSERT INTO Subscription (id, baseUrl, topic, instant, mutedUntil, minPriority, autoDelete, insistent, \
             lastNotificationId, icon, upAppId, upConnectorToken, displayName, dedicatedChannels) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)",
            params![
                s.id, s.base_url, s.topic, s.instant, s.muted_until, s.min_priority, s.auto_delete, s.insistent,
                s.last_notification_id, s.icon, s.up_app_id, s.up_connector_token, s.display_name, s.dedicated_channels
            ],
        )?;
        Ok(())
    }

    pub fn update_subscription(&self, s: &Subscription) -> Result<()> {
        let c = self.conn.lock();
        c.execute(
            "UPDATE Subscription SET baseUrl=?2, topic=?3, instant=?4, mutedUntil=?5, minPriority=?6, autoDelete=?7, \
             insistent=?8, lastNotificationId=?9, icon=?10, upAppId=?11, upConnectorToken=?12, displayName=?13, \
             dedicatedChannels=?14 WHERE id=?1",
            params![
                s.id, s.base_url, s.topic, s.instant, s.muted_until, s.min_priority, s.auto_delete, s.insistent,
                s.last_notification_id, s.icon, s.up_app_id, s.up_connector_token, s.display_name, s.dedicated_channels
            ],
        )?;
        Ok(())
    }

    pub fn update_last_notification_id(&self, subscription_id: i64, id: &str) -> Result<()> {
        self.exec(
            "UPDATE Subscription SET lastNotificationId = ?2 WHERE id = ?1",
            params![subscription_id, id],
        )
    }

    pub fn update_subscription_icon(&self, subscription_id: i64, icon: Option<&str>) -> Result<()> {
        self.exec(
            "UPDATE Subscription SET icon = ?2 WHERE id = ?1",
            params![subscription_id, icon],
        )
    }

    /// The lastNotificationId of the subscription with the most recent notification, used as `since`.
    pub fn get_last_notification_id(&self, subscription_ids: &[i64]) -> Result<Option<String>> {
        if subscription_ids.is_empty() {
            return Ok(None);
        }
        let c = self.conn.lock();
        let placeholders = vec!["?"; subscription_ids.len()].join(",");
        let sql = format!(
            "SELECT s.lastNotificationId FROM Subscription AS s \
             LEFT JOIN Notification AS n ON s.id = n.subscriptionId AND n.deleted != 1 \
             WHERE s.id IN ({placeholders}) AND s.lastNotificationId IS NOT NULL \
             GROUP BY s.id ORDER BY MAX(n.timestamp) DESC LIMIT 1"
        );
        Ok(
            c.query_row(&sql, rusqlite::params_from_iter(subscription_ids), |r| {
                r.get(0)
            })
            .optional()?,
        )
    }

    pub fn remove_subscription(&self, id: i64) -> Result<()> {
        let c = self.conn.lock();
        c.execute("DELETE FROM Notification WHERE subscriptionId = ?1", [id])?;
        c.execute("DELETE FROM Subscription WHERE id = ?1", [id])?;
        Ok(())
    }

    // Notifications

    fn query_notifications(
        &self,
        where_clause: &str,
        p: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<Notification>> {
        let c = self.conn.lock();
        let sql = format!("SELECT {NOTIFICATION_COLUMNS} FROM Notification {where_clause}");
        let mut stmt = c.prepare_cached(&sql)?;
        let rows = stmt.query_map(p, notification_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_notifications(&self) -> Result<Vec<Notification>> {
        self.query_notifications("", &[])
    }

    pub fn list_notifications_for(
        &self,
        subscription_id: i64,
        query: &str,
    ) -> Result<Vec<Notification>> {
        if query.trim().is_empty() {
            self.query_notifications(
                "WHERE subscriptionId = ?1 AND deleted != 1 ORDER BY timestamp DESC",
                &[&subscription_id],
            )
        } else {
            self.query_notifications(
                "WHERE subscriptionId = ?1 AND deleted != 1 AND (title LIKE '%' || ?2 || '%' COLLATE NOCASE \
                 OR message LIKE '%' || ?2 || '%' COLLATE NOCASE OR tags LIKE '%' || ?2 || '%' COLLATE NOCASE) \
                 ORDER BY timestamp DESC",
                &[&subscription_id, &query],
            )
        }
    }

    pub fn list_deleted_with_attachments(&self) -> Result<Vec<Notification>> {
        self.query_notifications("WHERE deleted = 1 AND attachment_contentUri <> ''", &[])
    }

    pub fn list_active_icon_uris(&self) -> Result<Vec<String>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare(
            "SELECT DISTINCT icon_contentUri FROM Notification WHERE deleted != 1 AND icon_contentUri <> ''",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn clear_icon_uri(&self, uri: &str) -> Result<()> {
        self.exec(
            "UPDATE Notification SET icon_contentUri = null WHERE icon_contentUri = ?1",
            [uri],
        )
    }

    pub fn get_notification(&self, id: &str) -> Result<Option<Notification>> {
        Ok(self
            .query_notifications("WHERE id = ?1", &[&id])?
            .into_iter()
            .next())
    }

    /// INSERT OR IGNORE, like Room's OnConflictStrategy.IGNORE
    pub fn add_notification(&self, n: &Notification) -> Result<()> {
        let c = self.conn.lock();
        insert_notification(&c, n, "INSERT OR IGNORE")
    }

    pub fn update_notification(&self, n: &Notification) -> Result<()> {
        let c = self.conn.lock();
        let a = n.attachment.as_ref();
        let i = n.icon.as_ref();
        c.execute(
            "UPDATE OR IGNORE Notification SET timestamp=?3, sequenceId=?4, title=?5, message=?6, contentType=?7, \
             encoding=?8, notificationId=?9, priority=?10, tags=?11, click=?12, icon_url=?13, icon_contentUri=?14, \
             actions=?15, attachment_name=?16, attachment_type=?17, attachment_size=?18, attachment_expires=?19, \
             attachment_url=?20, attachment_contentUri=?21, attachment_progress=?22, deleted=?23 \
             WHERE id=?1 AND subscriptionId=?2",
            params![
                n.id, n.subscription_id, n.timestamp, n.sequence_id, n.title, n.message, n.content_type, n.encoding,
                n.notification_id, n.priority, n.tags, n.click,
                i.and_then(|i| i.url.clone()), i.and_then(|i| i.content_uri.clone()),
                actions_json(&n.actions),
                a.map(|a| a.name.clone()), a.and_then(|a| a.type_.clone()), a.and_then(|a| a.size),
                a.and_then(|a| a.expires), a.map(|a| a.url.clone()), a.and_then(|a| a.content_uri.clone()),
                a.map(|a| a.progress), n.deleted
            ],
        )?;
        Ok(())
    }

    pub fn mark_all_as_read(&self, subscription_id: i64) -> Result<()> {
        self.exec(
            "UPDATE Notification SET notificationId = 0 WHERE subscriptionId = ?1",
            [subscription_id],
        )
    }

    pub fn mark_as_read_by_sequence_id(
        &self,
        subscription_id: i64,
        sequence_id: &str,
    ) -> Result<()> {
        self.exec(
            "UPDATE Notification SET notificationId = 0 WHERE subscriptionId = ?1 AND sequenceId = ?2",
            params![subscription_id, sequence_id],
        )
    }

    pub fn mark_as_deleted(&self, id: &str) -> Result<()> {
        self.exec("UPDATE Notification SET deleted = 1 WHERE id = ?1", [id])
    }

    pub fn mark_as_deleted_by_sequence_id(
        &self,
        subscription_id: i64,
        sequence_id: &str,
    ) -> Result<()> {
        self.exec(
            "UPDATE Notification SET deleted = 1 WHERE subscriptionId = ?1 AND sequenceId = ?2",
            params![subscription_id, sequence_id],
        )
    }

    pub fn mark_all_as_deleted(&self, subscription_id: i64) -> Result<()> {
        self.exec(
            "UPDATE Notification SET deleted = 1 WHERE subscriptionId = ?1",
            [subscription_id],
        )
    }

    pub fn mark_as_deleted_if_older_than(&self, subscription_id: i64, ts: i64) -> Result<()> {
        self.exec(
            "UPDATE Notification SET deleted = 1 WHERE subscriptionId = ?1 AND timestamp < ?2",
            params![subscription_id, ts],
        )
    }

    pub fn undelete(&self, id: &str) -> Result<()> {
        self.exec("UPDATE Notification SET deleted = 0 WHERE id = ?1", [id])
    }

    pub fn remove_notifications_if_older_than(&self, subscription_id: i64, ts: i64) -> Result<()> {
        self.exec(
            "DELETE FROM Notification WHERE subscriptionId = ?1 AND timestamp < ?2",
            params![subscription_id, ts],
        )
    }

    // Users

    pub fn list_users(&self) -> Result<Vec<User>> {
        let c = self.conn.lock();
        let mut stmt =
            c.prepare("SELECT baseUrl, username, password FROM User ORDER BY username")?;
        let rows = stmt.query_map([], |r| {
            Ok(User {
                base_url: r.get(0)?,
                username: r.get(1)?,
                password: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_user(&self, base_url: &str) -> Result<Option<User>> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT baseUrl, username, password FROM User WHERE baseUrl = ?1",
            [base_url],
            |r| {
                Ok(User {
                    base_url: r.get(0)?,
                    username: r.get(1)?,
                    password: r.get(2)?,
                })
            },
        )
        .optional()?)
    }

    pub fn add_user(&self, u: &User) -> Result<()> {
        self.exec(
            "INSERT INTO User (baseUrl, username, password) VALUES (?1, ?2, ?3)",
            params![u.base_url, u.username, u.password],
        )
    }

    pub fn update_user(&self, u: &User) -> Result<()> {
        self.exec(
            "UPDATE User SET username = ?2, password = ?3 WHERE baseUrl = ?1",
            params![u.base_url, u.username, u.password],
        )
    }

    pub fn delete_user(&self, base_url: &str) -> Result<()> {
        self.exec("DELETE FROM User WHERE baseUrl = ?1", [base_url])
    }

    // Custom headers

    pub fn list_custom_headers(&self) -> Result<Vec<CustomHeader>> {
        let c = self.conn.lock();
        let mut stmt =
            c.prepare("SELECT baseUrl, name, value FROM CustomHeader ORDER BY baseUrl, name")?;
        let rows = stmt.query_map([], |r| {
            Ok(CustomHeader {
                base_url: r.get(0)?,
                name: r.get(1)?,
                value: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_custom_headers(&self, base_url: &str) -> Result<Vec<CustomHeader>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare_cached(
            "SELECT baseUrl, name, value FROM CustomHeader WHERE baseUrl = ?1 ORDER BY name",
        )?;
        let rows = stmt.query_map([base_url], |r| {
            Ok(CustomHeader {
                base_url: r.get(0)?,
                name: r.get(1)?,
                value: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_custom_header(&self, h: &CustomHeader) -> Result<()> {
        self.exec(
            "INSERT INTO CustomHeader (baseUrl, name, value) VALUES (?1, ?2, ?3)",
            params![h.base_url, h.name, h.value],
        )
    }

    pub fn delete_custom_header(&self, base_url: &str, name: &str) -> Result<()> {
        self.exec(
            "DELETE FROM CustomHeader WHERE baseUrl = ?1 AND name = ?2",
            params![base_url, name],
        )
    }

    // Certificates

    pub fn list_trusted_certificates(&self) -> Result<Vec<TrustedCertificate>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare("SELECT baseUrl, pem FROM TrustedCertificate")?;
        let rows = stmt.query_map([], |r| {
            Ok(TrustedCertificate {
                base_url: r.get(0)?,
                pem: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_trusted_certificate(&self, base_url: &str) -> Result<Option<TrustedCertificate>> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT baseUrl, pem FROM TrustedCertificate WHERE baseUrl = ?1",
            [base_url],
            |r| {
                Ok(TrustedCertificate {
                    base_url: r.get(0)?,
                    pem: r.get(1)?,
                })
            },
        )
        .optional()?)
    }

    pub fn add_trusted_certificate(&self, base_url: &str, pem: &str) -> Result<()> {
        self.exec(
            "INSERT OR REPLACE INTO TrustedCertificate (baseUrl, pem) VALUES (?1, ?2)",
            [base_url, pem],
        )
    }

    pub fn remove_trusted_certificate(&self, base_url: &str) -> Result<()> {
        self.exec(
            "DELETE FROM TrustedCertificate WHERE baseUrl = ?1",
            [base_url],
        )
    }

    pub fn list_client_certificates(&self) -> Result<Vec<ClientCertificate>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare("SELECT baseUrl, p12Base64, password FROM ClientCertificate")?;
        let rows = stmt.query_map([], |r| {
            Ok(ClientCertificate {
                base_url: r.get(0)?,
                p12_base64: r.get(1)?,
                password: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_client_certificate(&self, base_url: &str) -> Result<Option<ClientCertificate>> {
        let c = self.conn.lock();
        Ok(c.query_row(
            "SELECT baseUrl, p12Base64, password FROM ClientCertificate WHERE baseUrl = ?1",
            [base_url],
            |r| {
                Ok(ClientCertificate {
                    base_url: r.get(0)?,
                    p12_base64: r.get(1)?,
                    password: r.get(2)?,
                })
            },
        )
        .optional()?)
    }

    pub fn add_client_certificate(
        &self,
        base_url: &str,
        p12_base64: &str,
        password: &str,
    ) -> Result<()> {
        self.exec(
            "INSERT OR REPLACE INTO ClientCertificate (baseUrl, p12Base64, password) VALUES (?1, ?2, ?3)",
            [base_url, p12_base64, password],
        )
    }

    pub fn remove_client_certificate(&self, base_url: &str) -> Result<()> {
        self.exec(
            "DELETE FROM ClientCertificate WHERE baseUrl = ?1",
            [base_url],
        )
    }

    // Logs

    pub fn insert_log(&self, e: &LogEntry) -> Result<()> {
        self.exec(
            "INSERT INTO Log (timestamp, tag, level, message, exception) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![e.timestamp, e.tag, e.level, e.message, e.exception],
        )
    }

    pub fn prune_logs(&self, keep: i64) -> Result<()> {
        self.exec("DELETE FROM Log WHERE id NOT IN (SELECT id FROM Log ORDER BY timestamp DESC, id DESC LIMIT ?1)", [keep])
    }

    pub fn list_logs(&self) -> Result<Vec<LogEntry>> {
        let c = self.conn.lock();
        let mut stmt = c.prepare("SELECT id, timestamp, tag, level, message, exception FROM Log ORDER BY timestamp ASC, id ASC")?;
        let rows = stmt.query_map([], |r| {
            Ok(LogEntry {
                id: r.get(0)?,
                timestamp: r.get(1)?,
                tag: r.get(2)?,
                level: r.get(3)?,
                message: r.get(4)?,
                exception: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_logs(&self) -> Result<()> {
        self.exec("DELETE FROM Log", [])
    }

    fn exec<P: rusqlite::Params>(&self, sql: &str, p: P) -> Result<()> {
        self.conn.lock().execute(sql, p)?;
        Ok(())
    }
}

fn actions_json(actions: &Option<Vec<Action>>) -> String {
    serde_json::to_string(actions).unwrap_or_else(|_| "null".into())
}

fn insert_notification(c: &Connection, n: &Notification, verb: &str) -> Result<()> {
    let a = n.attachment.as_ref();
    let i = n.icon.as_ref();
    c.execute(
        &format!("{verb} INTO Notification ({NOTIFICATION_COLUMNS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)"),
        params![
            n.id, n.subscription_id, n.timestamp, n.sequence_id, n.title, n.message, n.content_type, n.encoding,
            n.notification_id, n.priority, n.tags, n.click,
            i.and_then(|i| i.url.clone()), i.and_then(|i| i.content_uri.clone()),
            actions_json(&n.actions),
            a.map(|a| a.name.clone()), a.and_then(|a| a.type_.clone()), a.and_then(|a| a.size),
            a.and_then(|a| a.expires), a.map(|a| a.url.clone()), a.and_then(|a| a.content_uri.clone()),
            a.map(|a| a.progress), n.deleted
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(id: i64, topic: &str) -> Subscription {
        Subscription {
            id,
            base_url: "https://ntfy.sh".into(),
            topic: topic.into(),
            instant: true,
            auto_delete: -1,
            insistent: -1,
            ..Default::default()
        }
    }

    #[test]
    fn roundtrip() {
        let db = Database::open_in_memory().unwrap();
        db.add_subscription(&sub(1, "a")).unwrap();
        db.add_subscription(&sub(2, "b")).unwrap();
        let n = Notification {
            id: "x1".into(),
            subscription_id: 1,
            timestamp: 100,
            sequence_id: "x1".into(),
            message: "hi".into(),
            notification_id: 5,
            priority: 4,
            actions: Some(vec![Action {
                id: "a1".into(),
                action: "view".into(),
                label: "Open".into(),
                ..Default::default()
            }]),
            attachment: Some(Attachment {
                name: "f.jpg".into(),
                url: "https://x/f.jpg".into(),
                progress: -1,
                ..Default::default()
            }),
            event: EVENT_MESSAGE.into(),
            ..Default::default()
        };
        db.add_notification(&n).unwrap();
        db.add_notification(&n).unwrap(); // ignored
        let subs = db.list_subscriptions().unwrap();
        assert_eq!(subs[0].id, 1);
        assert_eq!(subs[0].total_count, 1);
        assert_eq!(subs[0].new_count, 1);
        assert_eq!(subs[0].last_active, 100);
        let got = db.get_notification("x1").unwrap().unwrap();
        assert_eq!(got, n);
        assert_eq!(db.list_notifications_for(1, "HI").unwrap().len(), 1);
        db.mark_all_as_read(1).unwrap();
        assert_eq!(db.get_subscription(1).unwrap().unwrap().new_count, 0);
        db.update_last_notification_id(1, "x1").unwrap();
        assert_eq!(
            db.get_last_notification_id(&[1, 2]).unwrap().as_deref(),
            Some("x1")
        );
        db.remove_subscription(1).unwrap();
        assert!(db.get_notification("x1").unwrap().is_none());
    }
}
