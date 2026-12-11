//! Application-wide state shared between the UI thread and background tasks.

use crate::api::Api;
use crate::notifier::Notifier;
use crate::repository::Repository;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tokio::sync::watch;

/// Events sent from background tasks to the UI thread.
#[derive(Debug, Clone)]
pub enum UiEvent {
    Toast(String),
    ShowMainWindow,
    OpenSubscription(i64),
    /// Open a ntfy:// deep link or subscribe URL
    OpenLink(String),
    /// Open the share screen with a file path or text
    Share {
        text: Option<String>,
        file: Option<PathBuf>,
    },
    Quit,
    Tray(crate::tray::TrayEvent),
}

pub struct Paths {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
    pub cache_dir: PathBuf,
}

impl Paths {
    pub fn new() -> Self {
        let dirs = directories::ProjectDirs::from("io", "heckel", "ntfy")
            .expect("cannot determine home directory");
        let p = Self {
            data_dir: dirs.data_dir().to_path_buf(),
            config_dir: dirs.config_dir().to_path_buf(),
            cache_dir: dirs.cache_dir().to_path_buf(),
        };
        for d in [&p.data_dir, &p.config_dir, &p.cache_dir] {
            let _ = std::fs::create_dir_all(d);
        }
        p
    }

    pub fn attachments_dir(&self) -> PathBuf {
        self.cache_dir.join("attachments")
    }
    pub fn icons_dir(&self) -> PathBuf {
        self.cache_dir.join("icons")
    }
    pub fn subscription_icons_dir(&self) -> PathBuf {
        self.data_dir.join("subscriptionIcons")
    }
}

pub struct App {
    pub runtime: tokio::runtime::Handle,
    pub repository: Arc<Repository>,
    pub api: Api,
    pub notifier: Notifier,
    pub paths: Paths,
    pub network: watch::Sender<bool>,
    ui_sink: OnceLock<Box<dyn Fn(UiEvent) + Send + Sync>>,
    pub downloads: Mutex<std::collections::HashMap<String, tokio::task::AbortHandle>>,
    pub insistent: Mutex<Option<crate::sound::Looper>>,
    pub dbus: OnceLock<zbus::Connection>,
}

impl App {
    pub fn new(
        runtime: tokio::runtime::Handle,
        repository: Arc<Repository>,
        paths: Paths,
    ) -> Arc<Self> {
        Arc::new(Self {
            runtime,
            api: Api::new(repository.clone()),
            repository,
            notifier: Notifier::new(),
            paths,
            network: watch::channel(true).0,
            ui_sink: OnceLock::new(),
            downloads: Mutex::new(Default::default()),
            insistent: Mutex::new(None),
            dbus: OnceLock::new(),
        })
    }

    pub fn set_ui_sink(&self, f: impl Fn(UiEvent) + Send + Sync + 'static) {
        let _ = self.ui_sink.set(Box::new(f));
    }

    pub fn send_ui(&self, e: UiEvent) {
        match self.ui_sink.get() {
            Some(f) => f(e),
            None => log::debug!("UI not ready, dropping event {e:?}"),
        }
    }

    pub fn toast(&self, msg: impl Into<String>) {
        self.send_ui(UiEvent::Toast(msg.into()));
    }

    pub fn network_available(&self) -> bool {
        *self.network.borrow()
    }

    /// Spawns a background task on the tokio runtime.
    pub fn spawn<F>(&self, f: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        self.runtime.spawn(f)
    }

    pub fn app_base_url(&self) -> &'static str {
        crate::util::APP_BASE_URL
    }
}
