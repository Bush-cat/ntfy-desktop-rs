//! UnifiedPush distributor for Linux (D-Bus spec v1 and v2).
//! See https://unifiedpush.org/developers/spec/dbus/
//!
//! ntfy registers `org.unifiedpush.Distributor.ntfy` on the session bus and exports
//! `/org/unifiedpush/Distributor` with `org.unifiedpush.Distributor1` and `org.unifiedpush.Distributor2`.
//! Each registration becomes a subscription on the default server with a random "up..." topic.

use crate::app::App;
use crate::db::Subscription;
use crate::repository::*;
use crate::util::*;
use std::collections::HashMap;
use std::sync::{Arc, Weak};
use zbus::zvariant::{OwnedValue, Value};

pub const DISTRIBUTOR_BUS_NAME: &str = "org.unifiedpush.Distributor.ntfy";
pub const DISTRIBUTOR_PATH: &str = "/org/unifiedpush/Distributor";
const CONNECTOR_PATH: &str = "/org/unifiedpush/Connector";
const TOPIC_RANDOM_LENGTH: usize = 32; // >= 160 bits of entropy, as recommended by the D-Bus spec

const REGISTRATION_SUCCEEDED: &str = "REGISTRATION_SUCCEEDED";
const REGISTRATION_FAILED: &str = "REGISTRATION_FAILED";

static REGISTER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[zbus::proxy(
    interface = "org.unifiedpush.Connector1",
    default_path = "/org/unifiedpush/Connector"
)]
trait Connector1 {
    #[zbus(no_reply)]
    fn message(&self, token: &str, message: &[u8], id: &str) -> zbus::Result<()>;
    #[zbus(no_reply)]
    fn new_endpoint(&self, token: &str, endpoint: &str) -> zbus::Result<()>;
    #[zbus(no_reply)]
    fn unregistered(&self, token: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.unifiedpush.Connector2",
    default_path = "/org/unifiedpush/Connector"
)]
trait Connector2 {
    #[zbus(no_reply)]
    fn message(&self, args: HashMap<&str, Value<'_>>) -> zbus::Result<()>;
    #[zbus(no_reply)]
    fn new_endpoint(&self, args: HashMap<&str, Value<'_>>) -> zbus::Result<()>;
    #[zbus(no_reply)]
    fn unregistered(&self, args: HashMap<&str, Value<'_>>) -> zbus::Result<()>;
}

/// Connectors register with v1 or v2; we remember which (in memory) to call back with the same version.
static V2_TOKENS: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);

fn is_v2(token: &str) -> bool {
    V2_TOKENS.lock().contains(token)
}

async fn connector_new_endpoint(
    conn: &zbus::Connection,
    app_id: &str,
    token: &str,
    endpoint: &str,
) {
    let r = if is_v2(token) {
        match Connector2Proxy::builder(conn).destination(app_id.to_string()) {
            Ok(b) => match b.path(CONNECTOR_PATH).unwrap().build().await {
                Ok(p) => {
                    let mut a = HashMap::new();
                    a.insert("token", Value::from(token));
                    a.insert("endpoint", Value::from(endpoint));
                    p.new_endpoint(a).await
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        }
    } else {
        match Connector1Proxy::builder(conn).destination(app_id.to_string()) {
            Ok(b) => match b.build().await {
                Ok(p) => p.new_endpoint(token, endpoint).await,
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        }
    };
    if let Err(e) = r {
        log::warn!("UnifiedPush: cannot send NewEndpoint to {app_id}: {e}");
    }
}

async fn connector_unregistered(conn: &zbus::Connection, app_id: &str, token: &str) {
    let r = if is_v2(token) {
        match Connector2Proxy::builder(conn).destination(app_id.to_string()) {
            Ok(b) => match b.build().await {
                Ok(p) => {
                    let mut a = HashMap::new();
                    a.insert("token", Value::from(token));
                    p.unregistered(a).await
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        }
    } else {
        match Connector1Proxy::builder(conn).destination(app_id.to_string()) {
            Ok(b) => match b.build().await {
                Ok(p) => p.unregistered(token).await,
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        }
    };
    if let Err(e) = r {
        log::warn!("UnifiedPush: cannot send Unregistered to {app_id}: {e}");
    }
}

/// Delivers a message to the registered app.
pub async fn send_message(app: &Arc<App>, app_id: &str, token: &str, id: &str, message: Vec<u8>) {
    let Some(conn) = app.dbus.get() else { return };
    log::debug!("UnifiedPush: delivering message to {app_id}");
    let r = if is_v2(token) {
        match Connector2Proxy::builder(conn).destination(app_id.to_string()) {
            Ok(b) => match b.build().await {
                Ok(p) => {
                    let mut a = HashMap::new();
                    a.insert("token", Value::from(token));
                    a.insert("message", Value::from(message));
                    a.insert("id", Value::from(id));
                    p.message(a).await
                }
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        }
    } else {
        match Connector1Proxy::builder(conn).destination(app_id.to_string()) {
            Ok(b) => match b.build().await {
                Ok(p) => p.message(token, &message, id).await,
                Err(e) => Err(e),
            },
            Err(e) => Err(e),
        }
    };
    if let Err(e) = r {
        log::warn!("UnifiedPush: cannot deliver message to {app_id}: {e}");
    }
}

/// Called when the user deletes a UnifiedPush subscription in the UI.
pub async fn send_unregistered(app: &Arc<App>, app_id: &str, token: &str) {
    if let Some(conn) = app.dbus.get() {
        connector_unregistered(conn, app_id, token).await;
    }
}

enum RegisterResult {
    Ok,
    Failed(&'static str),
}

async fn register(
    app: &Arc<App>,
    conn: &zbus::Connection,
    app_id: &str,
    token: &str,
) -> RegisterResult {
    let repo = &app.repository;
    if !repo.get_unified_push_enabled() {
        log::info!("UnifiedPush: disabled, refusing registration from {app_id}");
        return RegisterResult::Failed("ACTION_REQUIRED");
    }
    if app_id.is_empty() || token.is_empty() || token.len() > 100 {
        return RegisterResult::Failed("INTERNAL_ERROR");
    }
    let _guard = REGISTER_LOCK.lock().await;
    if let Some(existing) = repo.get_subscription_by_connector_token(token) {
        if existing.up_app_id.as_deref() == Some(app_id) {
            log::debug!("UnifiedPush: re-registration of {app_id}, sending existing endpoint");
            let endpoint = topic_url_up(&existing.base_url, &existing.topic);
            connector_new_endpoint(conn, app_id, token, &endpoint).await;
            return RegisterResult::Ok;
        }
        log::warn!("UnifiedPush: token already used by another app");
        return RegisterResult::Failed("INTERNAL_ERROR");
    }
    let base_url = repo.effective_default_base_url();
    let topic = format!("up{}", random_string(TOPIC_RANDOM_LENGTH));
    let s = Subscription {
        id: random_subscription_id(),
        base_url: base_url.clone(),
        topic: topic.clone(),
        instant: true,
        dedicated_channels: false,
        muted_until: 0,
        min_priority: MIN_PRIORITY_USE_GLOBAL,
        auto_delete: AUTO_DELETE_USE_GLOBAL,
        insistent: INSISTENT_MAX_PRIORITY_USE_GLOBAL,
        up_app_id: Some(app_id.to_string()),
        up_connector_token: Some(token.to_string()),
        last_active: now_secs(),
        ..Default::default()
    };
    if let Err(e) = repo.add_subscription(&s) {
        log::warn!("UnifiedPush: failed to add subscription: {e}");
        return RegisterResult::Failed("NETWORK");
    }
    crate::logs::add_scrub_term(&short_url(&base_url), crate::logs::TermType::Domain);
    crate::logs::add_scrub_term(&topic, crate::logs::TermType::Term);
    log::info!(
        "UnifiedPush: registered {app_id} at {}",
        topic_short_url(&base_url, &topic)
    );
    connector_new_endpoint(conn, app_id, token, &topic_url_up(&base_url, &topic)).await;
    RegisterResult::Ok
}

async fn unregister(app: &Arc<App>, conn: &zbus::Connection, token: &str) {
    let repo = &app.repository;
    let Some(s) = repo.get_subscription_by_connector_token(token) else {
        return;
    };
    log::info!("UnifiedPush: unregistering {:?}", s.up_app_id);
    let _ = repo.remove_subscription(&s);
    if let Some(app_id) = &s.up_app_id {
        connector_unregistered(conn, app_id, token).await;
    }
    V2_TOKENS.lock().remove(token);
}

pub struct Distributor1 {
    pub app: Weak<App>,
}

#[zbus::interface(name = "org.unifiedpush.Distributor1")]
impl Distributor1 {
    async fn register(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        service_name: String,
        token: String,
        _description: String,
    ) -> (String, String) {
        let Some(app) = self.app.upgrade() else {
            return (REGISTRATION_FAILED.into(), "INTERNAL_ERROR".into());
        };
        V2_TOKENS.lock().remove(&token);
        match register(&app, conn, &service_name, &token).await {
            RegisterResult::Ok => (REGISTRATION_SUCCEEDED.into(), String::new()),
            RegisterResult::Failed(r) => (REGISTRATION_FAILED.into(), r.into()),
        }
    }

    async fn unregister(&self, #[zbus(connection)] conn: &zbus::Connection, token: String) {
        if let Some(app) = self.app.upgrade() {
            unregister(&app, conn, &token).await;
        }
    }
}

pub struct Distributor2 {
    pub app: Weak<App>,
}

fn arg_str(args: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    args.get(key)
        .and_then(|v| <&str>::try_from(v).ok())
        .map(String::from)
}

#[zbus::interface(name = "org.unifiedpush.Distributor2")]
impl Distributor2 {
    async fn register(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        args: HashMap<String, OwnedValue>,
    ) -> HashMap<String, OwnedValue> {
        let mut res = HashMap::new();
        let fail = |res: &mut HashMap<String, OwnedValue>, reason: &str| {
            res.insert(
                "success".into(),
                OwnedValue::try_from(Value::from(REGISTRATION_FAILED)).unwrap(),
            );
            res.insert(
                "reason".into(),
                OwnedValue::try_from(Value::from(reason)).unwrap(),
            );
        };
        let (Some(service), Some(token)) = (arg_str(&args, "service"), arg_str(&args, "token"))
        else {
            fail(&mut res, "INTERNAL_ERROR");
            return res;
        };
        let Some(app) = self.app.upgrade() else {
            fail(&mut res, "INTERNAL_ERROR");
            return res;
        };
        V2_TOKENS.lock().insert(token.clone());
        match register(&app, conn, &service, &token).await {
            RegisterResult::Ok => {
                res.insert(
                    "success".into(),
                    OwnedValue::try_from(Value::from(REGISTRATION_SUCCEEDED)).unwrap(),
                );
            }
            RegisterResult::Failed(r) => fail(&mut res, r),
        }
        res
    }

    async fn unregister(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        args: HashMap<String, OwnedValue>,
    ) -> HashMap<String, OwnedValue> {
        if let (Some(app), Some(token)) = (self.app.upgrade(), arg_str(&args, "token")) {
            unregister(&app, conn, &token).await;
        }
        HashMap::new()
    }
}
