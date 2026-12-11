//! ntfy server API: message parsing, publish, poll, subscribe and auth checks.
//! Ported from `msg/ApiService.kt`, `msg/Message.kt` and `msg/NotificationParser.kt`.

use crate::db::*;
use crate::repository::Repository;
use crate::util::*;
use anyhow::{Result, anyhow};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::Arc;

pub const SINCE_ALL: &str = "all";
pub const SINCE_NONE: &str = "none";

#[derive(Debug, Deserialize)]
pub struct Message {
    pub id: String,
    #[serde(default)]
    pub time: i64,
    pub sequence_id: Option<String>,
    pub event: String,
    #[serde(default)]
    pub topic: String,
    pub priority: Option<i32>,
    pub tags: Option<Vec<String>>,
    pub click: Option<String>,
    pub icon: Option<String>,
    pub actions: Option<Vec<MessageAction>>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub content_type: Option<String>,
    pub encoding: Option<String>,
    pub attachment: Option<MessageAttachment>,
}

#[derive(Debug, Deserialize)]
pub struct MessageAttachment {
    pub name: String,
    #[serde(rename = "type")]
    pub type_: Option<String>,
    pub size: Option<i64>,
    pub expires: Option<i64>,
    pub url: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct MessageAction {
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
}

impl From<MessageAction> for Action {
    fn from(a: MessageAction) -> Self {
        Action {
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
            progress: None,
            error: None,
        }
    }
}

/// Parses a JSON line into (topic, notification). Returns None for irrelevant events (keepalive, open, ...).
pub fn parse_with_topic(
    line: &str,
    subscription_id: i64,
    base_url: &str,
) -> Option<(String, Notification)> {
    let m: Message = match serde_json::from_str(line) {
        Ok(m) => m,
        Err(e) => {
            log::debug!("Cannot parse message: {e}: {line}");
            return None;
        }
    };
    if ![EVENT_MESSAGE, EVENT_MESSAGE_DELETE, EVENT_MESSAGE_CLEAR].contains(&m.event.as_str()) {
        return None;
    }
    let attachment = m.attachment.and_then(|a| {
        a.url.map(|url| Attachment {
            name: a.name,
            type_: a.type_,
            size: a.size,
            expires: a.expires,
            url,
            content_uri: None,
            progress: ATTACHMENT_PROGRESS_NONE,
        })
    });
    let icon = m.icon.filter(|i| !i.is_empty()).map(|url| Icon {
        url: Some(url),
        content_uri: None,
    });
    let sequence_id = m.sequence_id.unwrap_or_else(|| m.id.clone());
    let notification = Notification {
        notification_id: derive_notification_id(base_url, &m.topic, &sequence_id),
        id: m.id,
        subscription_id,
        timestamp: m.time,
        sequence_id,
        title: m.title.unwrap_or_default(),
        message: m.message.unwrap_or_default(),
        content_type: m.content_type.unwrap_or_default(),
        encoding: m.encoding.unwrap_or_default(),
        priority: to_priority(m.priority),
        tags: join_tags(&m.tags),
        click: m.click.unwrap_or_default(),
        icon,
        actions: m.actions.map(|a| a.into_iter().map(Action::from).collect()),
        attachment,
        deleted: false,
        event: m.event,
    };
    Some((m.topic, notification))
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("Unauthorized")]
    Unauthorized(Option<User>),
    #[error("Entity too large")]
    EntityTooLarge,
    #[error("{error}")]
    Api { error: String, code: i64 },
}

/// Translates publish errors into the localized message shown to the user.
pub fn publish_error_message(e: &anyhow::Error, fallback_key: &str) -> String {
    use crate::strings::{tr, trf};
    match e.downcast_ref::<ApiError>() {
        Some(ApiError::Unauthorized(Some(u))) => trf(
            "detail_test_message_error_unauthorized_user",
            &[&u.username],
        ),
        Some(ApiError::Unauthorized(None)) => tr("detail_test_message_error_unauthorized_anon"),
        Some(ApiError::EntityTooLarge) => tr("detail_test_message_error_too_large"),
        Some(ApiError::Api { error, code }) if fallback_key == "publish_dialog_error_sending" => {
            trf("publish_dialog_error_server", &[error, code])
        }
        _ => trf(fallback_key, &[&root_message(e)]),
    }
}

pub fn root_message(e: &anyhow::Error) -> String {
    let msgs: Vec<String> = e.chain().map(|c| c.to_string()).collect();
    // reqwest's top level message is generic ("error sending request for url"); add the cause
    if msgs.len() > 1 && msgs[0].starts_with("error sending request") {
        return msgs[msgs.len() - 1].clone();
    }
    msgs.first().cloned().unwrap_or_default()
}

#[derive(Default, Clone)]
pub struct PublishParams {
    pub message: String,
    pub title: String,
    pub priority: i32,
    pub tags: Vec<String>,
    pub delay: String,
    pub filename: String,
    pub click: String,
    pub attach: String,
    pub email: String,
    pub call: String,
    pub markdown: bool,
}

/// Optional file body for publishing
pub struct PublishBody {
    pub body: reqwest::Body,
    pub content_type: Option<String>,
    pub content_length: Option<u64>,
}

#[derive(Clone)]
pub struct Api {
    repository: Arc<Repository>,
}

impl Api {
    pub fn new(repository: Arc<Repository>) -> Self {
        Self { repository }
    }

    pub async fn publish(
        &self,
        base_url: &str,
        topic: &str,
        user: Option<User>,
        p: PublishParams,
        body: Option<PublishBody>,
    ) -> Result<()> {
        let url = topic_url(base_url, topic);
        let mut query = Vec::new();
        if ALL_PRIORITIES.contains(&p.priority) {
            query.push(format!("priority={}", p.priority));
        }
        if !p.tags.is_empty() {
            query.push(format!("tags={}", url_encode(&p.tags.join(","))));
        }
        for (k, v) in [
            ("title", &p.title),
            ("delay", &p.delay),
            ("filename", &p.filename),
            ("click", &p.click),
            ("attach", &p.attach),
            ("email", &p.email),
            ("call", &p.call),
        ] {
            if !v.is_empty() {
                query.push(format!("{k}={}", url_encode(v)));
            }
        }
        if p.markdown {
            query.push("markdown=true".into());
        }
        if body.is_some() {
            query.push(format!(
                "message={}",
                url_encode(&p.message.replace('\n', "\\n"))
            ));
        }
        let url_with_query = if query.is_empty() {
            url.clone()
        } else {
            format!("{url}?{}", query.join("&"))
        };
        let headers = crate::http::request_headers(
            user.as_ref(),
            &self.repository.get_custom_headers_for(base_url),
        );
        let client = crate::http::long_call_client(&self.repository, base_url);
        let mut req = client.put(&url_with_query).headers(headers);
        req = match body {
            Some(b) => {
                if let Some(ct) = b.content_type {
                    req = req.header(reqwest::header::CONTENT_TYPE, ct);
                }
                if let Some(len) = b.content_length {
                    req = req.header(reqwest::header::CONTENT_LENGTH, len);
                }
                req.body(b.body)
            }
            None => req.body(p.message.clone()),
        };
        log::debug!("Publishing to {url_with_query}");
        let response = req.send().await?;
        let status = response.status().as_u16();
        if status == 401 || status == 403 {
            return Err(ApiError::Unauthorized(user).into());
        } else if status == 413 {
            return Err(ApiError::EntityTooLarge.into());
        } else if !response.status().is_success() {
            #[derive(Deserialize)]
            struct ErrorResponse {
                code: Option<i64>,
                error: Option<String>,
            }
            let text = response.text().await.unwrap_or_default();
            if let Ok(ErrorResponse {
                code: Some(code),
                error: Some(error),
            }) = serde_json::from_str(&text)
            {
                return Err(ApiError::Api { error, code }.into());
            }
            return Err(anyhow!(
                "Unexpected response {status} when publishing to {url}"
            ));
        }
        log::debug!("Successfully published to {url}");
        Ok(())
    }

    pub async fn poll(&self, s: &Subscription) -> Result<Vec<Notification>> {
        let since = s.last_notification_id.as_deref().unwrap_or(SINCE_ALL);
        let url = topic_url_json_poll(&s.base_url, &s.topic, since);
        log::debug!("Polling topic {url}");
        let user = self.repository.get_user(&s.base_url);
        let headers = crate::http::request_headers(
            user.as_ref(),
            &self.repository.get_custom_headers_for(&s.base_url),
        );
        let response = crate::http::default_client(&self.repository, &s.base_url)
            .get(&url)
            .headers(headers)
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(anyhow!(
                "Unexpected response {} when polling topic {url}",
                response.status().as_u16()
            ));
        }
        let body = response.text().await?;
        Ok(body
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .filter_map(|l| parse_with_topic(l, s.id, &s.base_url).map(|(_, n)| n))
            .collect())
    }

    /// Checks read access. 404 for anonymous users counts as authorized (old servers).
    pub async fn check_auth(
        &self,
        base_url: &str,
        topic: &str,
        user: Option<&User>,
    ) -> Result<bool> {
        match user {
            None => log::debug!(
                "Checking anonymous read against {}",
                topic_url(base_url, topic)
            ),
            Some(u) => log::debug!(
                "Checking read access for user {} against {}",
                u.username,
                topic_url(base_url, topic)
            ),
        }
        let url = topic_url_auth(base_url, topic);
        let headers =
            crate::http::request_headers(user, &self.repository.get_custom_headers_for(base_url));
        let response = crate::http::default_client(&self.repository, base_url)
            .get(&url)
            .headers(headers)
            .send()
            .await?;
        let status = response.status().as_u16();
        if response.status().is_success() || (user.is_none() && status == 404) {
            Ok(true)
        } else if status == 401 || status == 403 {
            Ok(false)
        } else {
            Err(anyhow!("Unexpected server response {status}"))
        }
    }
}

/// Polls subscriptions and stores new notifications, collapsing sequences.
/// Ported from `msg/Poller.kt`.
pub async fn poll_and_store(
    api: &Api,
    repository: &Repository,
    s: &Subscription,
) -> Result<Vec<Notification>> {
    let notifications = api.poll(s).await?;
    // Keep only the latest notification per sequence ID
    let mut latest: Vec<Notification> = Vec::new();
    for n in notifications {
        let key = if n.sequence_id.is_empty() {
            n.id.clone()
        } else {
            n.sequence_id.clone()
        };
        match latest.iter_mut().find(|x| {
            (if x.sequence_id.is_empty() {
                &x.id
            } else {
                &x.sequence_id
            }) == &key
        }) {
            Some(existing) if existing.timestamp <= n.timestamp => *existing = n,
            Some(_) => {}
            None => latest.push(n),
        }
    }
    for n in latest
        .iter()
        .filter(|n| n.event == EVENT_MESSAGE_CLEAR || n.event == EVENT_MESSAGE_DELETE)
    {
        let seq = if n.sequence_id.is_empty() {
            &n.id
        } else {
            &n.sequence_id
        };
        if n.event == EVENT_MESSAGE_DELETE {
            repository.mark_as_deleted_by_sequence_id(s.id, seq);
        } else {
            repository.mark_as_read_by_sequence_id(s.id, seq);
        }
    }
    let mut added = Vec::new();
    for n in latest.into_iter().filter(|n| n.event == EVENT_MESSAGE) {
        if repository.add_notification(&n) {
            added.push(n);
        }
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let line = r#"{"id":"abc","time":1700000000,"event":"message","topic":"t","priority":5,"tags":["warning","x"],
            "title":"T","message":"M","actions":[{"id":"a","action":"view","label":"Open","url":"https://x"}],
            "attachment":{"name":"f.png","type":"image/png","size":100,"url":"https://x/f.png"}}"#;
        let (topic, n) = parse_with_topic(line, 7, "https://ntfy.sh").unwrap();
        assert_eq!(topic, "t");
        assert_eq!(n.subscription_id, 7);
        assert_eq!(n.sequence_id, "abc");
        assert_eq!(n.priority, 5);
        assert_eq!(n.tags, "warning,x");
        assert_eq!(n.actions.unwrap()[0].label, "Open");
        assert_eq!(n.attachment.unwrap().progress, ATTACHMENT_PROGRESS_NONE);
        assert!(n.notification_id > 0);
        assert!(
            parse_with_topic(
                r#"{"id":"k","time":1,"event":"keepalive","topic":"t"}"#,
                0,
                ""
            )
            .is_none()
        );
    }
}
