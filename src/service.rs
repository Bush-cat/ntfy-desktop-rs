//! The subscriber service keeps one connection per base URL open for all "instant" subscriptions,
//! using either the JSON stream or WebSockets. Ported from `service/*.kt`.

use crate::api::{SINCE_NONE, parse_with_topic};
use crate::app::App;
use crate::db::{Notification, Subscription};
use crate::repository::{
    CONNECTION_PROTOCOL_WS, ConnectionError, ConnectionErrorKind, ConnectionState,
};
use crate::util::{java_hash_code, now_millis, topic_url, topic_url_ws};
use futures_util::{SinkExt, StreamExt};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

const RETRY_SECONDS: [u64; 8] = [5, 10, 15, 20, 30, 45, 60, 120];
const WS_PING_INTERVAL: Duration = Duration::from_secs(180);
const WS_PONG_TIMEOUT: Duration = Duration::from_secs(30);

/// Changes in any of these fields force a reconnect.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConnectionId {
    pub base_url: String,
    pub topics_to_subscription_ids: BTreeMap<String, i64>,
    pub connection_protocol: String,
    pub credentials_hash: i32,
    pub headers_hash: i32,
    pub trusted_certs_hash: u64,
    pub client_cert_hash: u64,
    pub force_reconnect_version: i64,
}

pub struct SubscriberService {
    app: Arc<App>,
    connections: Mutex<HashMap<ConnectionId, JoinHandle<()>>>,
}

fn hash_of<T: std::hash::Hash>(t: &T) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

impl SubscriberService {
    pub fn new(app: Arc<App>) -> Arc<Self> {
        Arc::new(Self {
            app,
            connections: Mutex::new(HashMap::new()),
        })
    }

    /// Watches for subscription/network changes and refreshes connections.
    pub fn start(self: &Arc<Self>) {
        let this = self.clone();
        let mut changes = self.app.repository.subscribe_subscription_changes();
        let mut network = self.app.network.subscribe();
        self.app.runtime.spawn(async move {
            this.refresh().await;
            loop {
                tokio::select! {
                    r = changes.changed() => if r.is_err() { break },
                    r = network.changed() => if r.is_err() { break },
                }
                // Coalesce bursts of changes
                tokio::time::sleep(Duration::from_millis(300)).await;
                changes.mark_unchanged();
                this.refresh().await;
            }
        });
    }

    pub async fn refresh(&self) {
        let repo = &self.app.repository;
        let mut connections = self.connections.lock().await;

        if !self.app.network_available() {
            log::debug!("No network available, closing all connections and waiting for network");
            for (_, handle) in connections.drain() {
                handle.abort();
            }
            return;
        }

        let protocol = repo.get_connection_protocol();
        // There is no Firebase on Linux, so every subscription is delivered via a live connection
        let instant: Vec<Subscription> = repo.get_subscriptions();
        let mut by_base_url: BTreeMap<String, Vec<&Subscription>> = BTreeMap::new();
        for s in &instant {
            by_base_url.entry(s.base_url.clone()).or_default().push(s);
        }
        let desired: HashSet<ConnectionId> = by_base_url
            .into_iter()
            .map(|(base_url, subs)| {
                let credentials_hash = repo
                    .get_user(&base_url)
                    .map(|u| java_hash_code(&format!("{}:{}", u.username, u.password)))
                    .unwrap_or(0);
                let mut headers: Vec<String> = repo
                    .get_custom_headers_for(&base_url)
                    .iter()
                    .map(|h| format!("{}:{}", h.name, h.value))
                    .collect();
                headers.sort();
                ConnectionId {
                    headers_hash: java_hash_code(&headers.join(",")),
                    trusted_certs_hash: repo
                        .get_trusted_certificate(&base_url)
                        .map(|c| hash_of(&c))
                        .unwrap_or(0),
                    client_cert_hash: repo
                        .get_client_certificate(&base_url)
                        .map(|c| hash_of(&c))
                        .unwrap_or(0),
                    force_reconnect_version: repo.get_connection_force_reconnect_version(&base_url),
                    topics_to_subscription_ids: subs
                        .iter()
                        .map(|s| (s.topic.clone(), s.id))
                        .collect(),
                    connection_protocol: protocol.clone(),
                    credentials_hash,
                    base_url,
                }
            })
            .collect();
        let active: HashSet<ConnectionId> = connections.keys().cloned().collect();
        if active == desired {
            return;
        }
        log::debug!(
            "Refreshing subscriptions: desired={}, active={}",
            desired.len(),
            active.len()
        );

        for id in active.difference(&desired) {
            if let Some(handle) = connections.remove(id) {
                log::debug!("[{}] Closing obsolete connection", id.base_url);
                handle.abort();
            }
        }
        // Base URLs that no longer have any connection are not applicable anymore
        let desired_urls: HashSet<&String> = desired.iter().map(|c| &c.base_url).collect();
        for id in active.difference(&desired) {
            if !desired_urls.contains(&id.base_url) {
                repo.update_connection_details(
                    &id.base_url,
                    ConnectionState::NotApplicable,
                    None,
                    0,
                );
            }
        }
        for id in desired.difference(&active) {
            let app = self.app.clone();
            let cid = id.clone();
            let handle = if id.connection_protocol == CONNECTION_PROTOCOL_WS {
                self.app
                    .runtime
                    .spawn(async move { ws_connection(app, cid).await })
            } else {
                self.app
                    .runtime
                    .spawn(async move { json_connection(app, cid).await })
            };
            connections.insert(id.clone(), handle);
        }
    }

    pub async fn stop(&self) {
        for (_, h) in self.connections.lock().await.drain() {
            h.abort();
        }
    }
}

fn retry_seconds(error_count: usize) -> u64 {
    RETRY_SECONDS
        .get(error_count.saturating_sub(1))
        .copied()
        .unwrap_or(*RETRY_SECONDS.last().unwrap())
}

/// Normal connection drops (EOF, resets) are not shown as errors in the UI.
fn is_connection_broken(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        if let Some(io) = c.downcast_ref::<std::io::Error>() {
            return matches!(
                io.kind(),
                std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::BrokenPipe
            );
        }
        let s = c.to_string();
        s.contains("connection closed before message completed")
            || s.contains("stream error received")
            || s.contains("Connection reset without closing handshake")
            || s.contains("end of file before message length reached")
    })
}

fn is_connection_refused(e: &anyhow::Error) -> bool {
    e.chain().any(|c| {
        c.downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionRefused)
            || c.to_string().contains("Connection refused")
    })
}

#[derive(Debug, thiserror::Error)]
#[error("User not authorized, HTTP {0}: {1}")]
struct NotAuthorized(u16, String);

#[derive(Debug, thiserror::Error)]
#[error("WebSocket upgrade failed with HTTP {0}: {1}")]
struct WebSocketNotSupported(u16, String);

pub fn classify_error(e: &anyhow::Error) -> ConnectionError {
    let kind = if is_connection_refused(e) {
        ConnectionErrorKind::ConnectionRefused
    } else if e
        .chain()
        .any(|c| c.downcast_ref::<WebSocketNotSupported>().is_some())
    {
        ConnectionErrorKind::WebSocketNotSupported
    } else if e
        .chain()
        .any(|c| c.downcast_ref::<NotAuthorized>().is_some())
    {
        ConnectionErrorKind::NotAuthorized
    } else {
        ConnectionErrorKind::Other
    };
    ConnectionError {
        kind,
        message: e.to_string(),
        details: format!("{e:?}"),
    }
}

fn report_error(app: &Arc<App>, base_url: &str, e: &anyhow::Error, error_count: usize) -> u64 {
    let seconds = retry_seconds(error_count);
    let error = if is_connection_broken(e) {
        None
    } else {
        Some(classify_error(e))
    };
    let has_error = error.is_some();
    app.repository.update_connection_details(
        base_url,
        ConnectionState::Connecting,
        error,
        now_millis() + seconds as i64 * 1000,
    );
    if has_error {
        crate::dispatcher::maybe_show_connection_alert_bg(app);
    }
    log::warn!("[{base_url}] Connection failed: {e:#}. Retrying in {seconds}s ...");
    seconds
}

fn report_connected(app: &Arc<App>, base_url: &str) {
    app.repository
        .update_connection_details(base_url, ConnectionState::Connected, None, 0);
    crate::dispatcher::maybe_auto_dismiss_connection_alert(app);
}

fn handle_line(app: &Arc<App>, id: &ConnectionId, line: &str) {
    let Some((topic, notification)) = parse_with_topic(line, 0, &id.base_url) else {
        return;
    };
    let Some(subscription_id) = id.topics_to_subscription_ids.get(&topic) else {
        return;
    };
    let Some(subscription) = app.repository.get_subscription(*subscription_id) else {
        return;
    };
    let notification = Notification {
        subscription_id: subscription.id,
        ..notification
    };
    log::debug!(
        "[{}] Received notification {}",
        topic_url(&id.base_url, &topic),
        notification.id
    );
    crate::dispatcher::on_notification_received(app, &subscription, notification);
}

async fn json_connection(app: Arc<App>, id: ConnectionId) {
    let topics = id
        .topics_to_subscription_ids
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    let ids: Vec<i64> = id.topics_to_subscription_ids.values().copied().collect();
    let url = topic_url(&id.base_url, &topics);
    log::debug!("[{url}] Starting JSON stream connection");
    let mut error_count = 0usize;
    loop {
        let result: anyhow::Result<()> = async {
            let since = app
                .repository
                .get_last_notification_id(&ids)
                .unwrap_or_else(|| SINCE_NONE.into());
            let user = app.repository.get_user(&id.base_url);
            let headers = crate::http::request_headers(
                user.as_ref(),
                &app.repository.get_custom_headers_for(&id.base_url),
            );
            let client = crate::http::subscriber_client(&app.repository, &id.base_url);
            let response = client
                .get(crate::util::topic_url_json(&id.base_url, &topics, &since))
                .headers(headers)
                .send()
                .await?;
            let status = response.status();
            if status.as_u16() == 401 || status.as_u16() == 403 {
                return Err(NotAuthorized(
                    status.as_u16(),
                    status.canonical_reason().unwrap_or("").into(),
                )
                .into());
            }
            if !status.is_success() {
                anyhow::bail!("Unexpected response {} when subscribing", status.as_u16());
            }
            error_count = 0;
            report_connected(&app, &id.base_url);
            let mut stream = response.bytes_stream();
            let mut buf: Vec<u8> = Vec::new();
            while let Some(chunk) = stream.next().await {
                buf.extend_from_slice(&chunk?);
                while let Some(pos) = buf.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buf.drain(..=pos).collect();
                    let line = String::from_utf8_lossy(&line);
                    let line = line.trim();
                    if !line.is_empty() {
                        handle_line(&app, &id, line);
                    }
                }
            }
            log::debug!("[{url}] Connection closed cleanly");
            Ok(())
        }
        .await;
        let seconds = match result {
            Ok(()) => {
                // Clean close by server: reconnect quickly, but count it so we back off if it keeps happening
                error_count += 1;
                retry_seconds(error_count).min(5)
            }
            Err(e) => {
                error_count += 1;
                report_error(&app, &id.base_url, &e, error_count)
            }
        };
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}

async fn ws_connection(app: Arc<App>, id: ConnectionId) {
    use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest, http::HeaderValue};
    let topics = id
        .topics_to_subscription_ids
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    let ids: Vec<i64> = id.topics_to_subscription_ids.values().copied().collect();
    let short = crate::util::topic_short_url(&id.base_url, &topics);
    log::debug!("[{short}] Starting WebSocket connection");
    let mut error_count = 0usize;
    loop {
        let result: anyhow::Result<()> = async {
            let since = app.repository.get_last_notification_id(&ids).unwrap_or_else(|| SINCE_NONE.into());
            let http_url = topic_url_ws(&id.base_url, &topics, &since);
            let ws_url = if let Some(rest) = http_url.strip_prefix("https://") {
                format!("wss://{rest}")
            } else if let Some(rest) = http_url.strip_prefix("http://") {
                format!("ws://{rest}")
            } else {
                http_url.clone()
            };
            let mut request = ws_url.as_str().into_client_request()?;
            request.headers_mut().insert("User-Agent", HeaderValue::from_str(&crate::http::user_agent())?);
            let user = app.repository.get_user(&id.base_url);
            for (k, v) in crate::http::request_headers(user.as_ref(), &app.repository.get_custom_headers_for(&id.base_url)).iter() {
                if let Ok(v) = HeaderValue::from_bytes(v.as_bytes()) {
                    request.headers_mut().append(k.as_str().parse::<tokio_tungstenite::tungstenite::http::HeaderName>()?, v);
                }
            }
            let connector = tokio_tungstenite::Connector::Rustls(Arc::new(crate::certs::tls_config_http1(&app.repository, &id.base_url)));
            let connect = tokio_tungstenite::connect_async_tls_with_config(request, None, false, Some(connector));
            let (stream, _) = match tokio::time::timeout(Duration::from_secs(10), connect).await {
                Err(_) => anyhow::bail!("Timeout while connecting to {short}"),
                Ok(Err(tokio_tungstenite::tungstenite::Error::Http(response))) => {
                    let status = response.status();
                    let reason = status.canonical_reason().unwrap_or("").to_string();
                    if status.as_u16() == 401 || status.as_u16() == 403 {
                        return Err(NotAuthorized(status.as_u16(), reason).into());
                    }
                    return Err(WebSocketNotSupported(status.as_u16(), reason).into());
                }
                Ok(Err(e)) => return Err(e.into()),
                Ok(Ok(s)) => s,
            };
            error_count = 0;
            report_connected(&app, &id.base_url);
            let (mut write, mut read) = stream.split();
            let mut ping = tokio::time::interval(WS_PING_INTERVAL);
            ping.tick().await;
            let mut awaiting_pong: Option<tokio::time::Instant> = None;
            loop {
                let pong_deadline = awaiting_pong.map(|t| t + WS_PONG_TIMEOUT);
                tokio::select! {
                    msg = read.next() => {
                        match msg {
                            None => anyhow::bail!("WebSocket closed by server"),
                            Some(Err(e)) => return Err(e.into()),
                            Some(Ok(Message::Text(text))) => handle_line(&app, &id, text.as_str()),
                            Some(Ok(Message::Pong(_))) => awaiting_pong = None,
                            Some(Ok(Message::Close(_))) => anyhow::bail!("WebSocket closed by server"),
                            Some(Ok(_)) => {}
                        }
                    }
                    _ = ping.tick() => {
                        write.send(Message::Ping(Vec::new().into())).await?;
                        awaiting_pong.get_or_insert_with(tokio::time::Instant::now);
                    }
                    _ = async { match pong_deadline { Some(d) => tokio::time::sleep_until(d).await, None => std::future::pending().await } } => {
                        anyhow::bail!("WebSocket ping timed out");
                    }
                }
            }
        }
        .await;
        error_count += 1;
        let seconds = match result {
            Ok(()) => retry_seconds(error_count),
            Err(e) => report_error(&app, &id.base_url, &e, error_count),
        };
        tokio::time::sleep(Duration::from_secs(seconds)).await;
    }
}
