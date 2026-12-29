//! ntfy-desktop-rs: subscribe to ntfy topics and receive desktop notifications.

slint::include_modules!();

mod activation;
mod api;
mod app;
mod autostart;
mod backup;
mod broadcast;
mod certs;
mod db;
mod dispatcher;
mod download;
mod emoji;
mod http;
mod logs;
mod markdown;
mod notifier;
mod prefs;
mod repository;
mod service;
mod sound;
mod strings;
mod tray;
mod ui;
mod unifiedpush;
mod util;

use app::{App, Paths, UiEvent};
use std::sync::Arc;
use std::time::Duration;

const POLL_INTERVAL: Duration = Duration::from_secs(60 * 60);
const DELETE_INTERVAL: Duration = Duration::from_secs(8 * 60 * 60);

struct Args {
    minimized: bool,
    url: Option<String>,
    share_text: Option<String>,
    share_file: Option<std::path::PathBuf>,
    quit: bool,
    publish: Option<(String, String)>,
}

fn usage() -> ! {
    println!(
        "ntfy-desktop-rs {} - Desktop client for ntfy.sh\n\n\
         Usage: ntfy-desktop-rs [OPTIONS] [URL]\n\n\
         Arguments:\n  [URL]                 Subscribe to / open a topic (ntfy://host/topic or https://host/topic)\n\n\
         Options:\n  \
         -m, --minimized       Start hidden in the system tray\n  \
         --share-text <TEXT>   Open the share screen with text\n  \
         --share-file <FILE>   Open the share screen with a file\n  \
         --publish <TOPIC_URL> <MESSAGE>  Publish a message and exit\n  \
         --quit                Quit a running instance\n  \
         -h, --help            Print help\n  \
         -V, --version         Print version",
        util::VERSION
    );
    std::process::exit(0)
}

fn parse_args() -> Args {
    let mut args = Args {
        minimized: false,
        url: None,
        share_text: None,
        share_file: None,
        quit: false,
        publish: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-h" | "--help" => usage(),
            "-V" | "--version" => {
                println!("ntfy-desktop-rs {}", util::VERSION);
                std::process::exit(0);
            }
            "-m" | "--minimized" | "--hidden" => args.minimized = true,
            "--quit" => args.quit = true,
            "--share-text" => args.share_text = it.next(),
            "--share-file" => {
                args.share_file = it
                    .next()
                    .map(|f| std::path::absolute(f).unwrap_or_default())
            }
            "--publish" => {
                if let (Some(t), Some(m)) = (it.next(), it.next()) {
                    args.publish = Some((t, m));
                }
            }
            s if s.starts_with("file://") => {
                args.share_file = util::path_from_uri(s);
            }
            s if !s.starts_with('-') => args.url = Some(s.to_string()),
            other => {
                eprintln!("Unknown option {other}");
                usage();
            }
        }
    }
    args
}

#[zbus::proxy(
    interface = "ntfy.desktop.rs.App",
    default_service = "ntfy.desktop.rs",
    default_path = "/ntfy/desktop/rs"
)]
trait RunningApp {
    fn show(&self) -> zbus::Result<()>;
    fn open_url(&self, url: &str) -> zbus::Result<()>;
    fn share(&self, text: &str, file: &str) -> zbus::Result<()>;
    fn quit(&self) -> zbus::Result<()>;
}

/// Connects to the session bus and claims our names. Returns None if another instance is running
/// (after forwarding the request to it).
async fn setup_dbus(app: &Arc<App>, args: &Args) -> Result<Option<zbus::Connection>, ()> {
    let conn = match zbus::Connection::session().await {
        Ok(c) => c,
        Err(e) => {
            log::error!("Cannot connect to session bus: {e}");
            return Ok(None);
        }
    };
    let flags = zbus::fdo::RequestNameFlags::DoNotQueue.into();
    match conn
        .request_name_with_flags(broadcast::BUS_NAME, flags)
        .await
    {
        Ok(zbus::fdo::RequestNameReply::PrimaryOwner)
        | Ok(zbus::fdo::RequestNameReply::AlreadyOwner) => {}
        _ => {
            log::info!("ntfy is already running, forwarding request");
            if let Ok(p) = RunningAppProxy::new(&conn).await {
                let r = if args.quit {
                    p.quit().await
                } else if let Some(url) = &args.url {
                    p.open_url(url).await
                } else if args.share_text.is_some() || args.share_file.is_some() {
                    p.share(
                        args.share_text.as_deref().unwrap_or(""),
                        &args
                            .share_file
                            .as_ref()
                            .map(|f| f.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    )
                    .await
                } else {
                    p.show().await
                };
                if let Err(e) = r {
                    eprintln!("Cannot reach running instance: {e}");
                }
            }
            return Err(());
        }
    }
    let os = conn.object_server();
    let _ = os
        .at(
            broadcast::OBJECT_PATH,
            broadcast::AppInterface {
                app: Arc::downgrade(app),
            },
        )
        .await;
    let _ = os
        .at(
            unifiedpush::DISTRIBUTOR_PATH,
            unifiedpush::Distributor1 {
                app: Arc::downgrade(app),
            },
        )
        .await;
    let _ = os
        .at(
            unifiedpush::DISTRIBUTOR_PATH,
            unifiedpush::Distributor2 {
                app: Arc::downgrade(app),
            },
        )
        .await;
    if let Err(e) = conn
        .request_name_with_flags(unifiedpush::DISTRIBUTOR_BUS_NAME, flags)
        .await
    {
        log::warn!("Cannot register UnifiedPush distributor name: {e}");
    }
    Ok(Some(conn))
}

#[zbus::proxy(
    interface = "org.freedesktop.NetworkManager",
    default_service = "org.freedesktop.NetworkManager",
    default_path = "/org/freedesktop/NetworkManager"
)]
trait NetworkManager {
    #[zbus(property)]
    fn state(&self) -> zbus::Result<u32>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login1 {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

fn force_reconnect_all(app: &App) {
    let mut urls: Vec<String> = app
        .repository
        .get_subscriptions()
        .into_iter()
        .map(|s| s.base_url)
        .collect();
    urls.sort();
    urls.dedup();
    for u in urls {
        app.repository
            .increment_connection_force_reconnect_version(&u);
    }
}

/// Watches NetworkManager connectivity and system resume to force reconnects, like Android's network callback.
async fn monitor_network(app: Arc<App>) {
    use futures_util::StreamExt;
    let Ok(system) = zbus::Connection::system().await else {
        log::debug!("No system bus; network monitoring disabled");
        return;
    };
    if let Ok(login) = Login1Proxy::new(&system).await
        && let Ok(mut sleep) = login.receive_prepare_for_sleep().await
    {
        let app = app.clone();
        tokio::spawn(async move {
            while let Some(sig) = sleep.next().await {
                if let Ok(args) = sig.args()
                    && !args.start
                {
                    log::info!("System resumed from sleep; forcing reconnect of all connections");
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    force_reconnect_all(&app);
                }
            }
        });
    }
    let Ok(nm) = NetworkManagerProxy::new(&system).await else {
        return;
    };
    // NM_STATE_CONNECTED_LOCAL = 50, SITE = 60, GLOBAL = 70; we accept local networks (LAN servers)
    let online = |s: u32| s >= 50 || s == 0;
    if let Ok(s) = nm.state().await {
        app.network.send_replace(online(s));
    }
    let mut changes = nm.receive_state_changed().await;
    while let Some(c) = changes.next().await {
        if let Ok(s) = c.get().await {
            let now = online(s);
            let before = app.network.send_replace(now);
            log::info!("Network state changed ({s}); available = {now}");
            if now && !before {
                force_reconnect_all(&app);
            }
            app.repository.notify_changed();
        }
    }
}

fn main() {
    logs::init();
    certs::install_default_provider();
    let args = parse_args();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .expect("tokio runtime");
    let paths = Paths::new();
    let db = match db::Database::open(&paths.data_dir.join("ntfy.db")) {
        Ok(db) => db,
        Err(e) => {
            eprintln!("Cannot open database: {e}");
            std::process::exit(1);
        }
    };
    let prefs = prefs::Prefs::open(paths.config_dir.join("settings.json"));
    let repository = repository::Repository::new(db, prefs);
    strings::select_locale(&repository.get_language());

    if let Some((topic_url, message)) = &args.publish {
        let Some((base, topic)) = util::split_topic_url(topic_url) else {
            eprintln!("Invalid topic URL {topic_url}");
            std::process::exit(1);
        };
        let api = api::Api::new(repository.clone());
        let user = repository.get_user(&base);
        let r = runtime.block_on(api.publish(
            &base,
            &topic,
            user,
            api::PublishParams {
                message: message.clone(),
                priority: 3,
                ..Default::default()
            },
            None,
        ));
        if let Err(e) = r {
            eprintln!(
                "{}",
                api::publish_error_message(&e, "publish_dialog_error_sending")
            );
            std::process::exit(1);
        }
        return;
    }

    let app = App::new(runtime.handle().clone(), repository.clone(), paths);
    logs::attach_repository(repository.clone());
    log::info!("Starting ntfy {}", util::VERSION);

    let dbus = runtime.block_on(setup_dbus(&app, &args));
    let dbus = match dbus {
        Err(()) => return, // forwarded to running instance
        Ok(c) => c,
    };
    if args.quit {
        return;
    }
    if let Some(conn) = &dbus {
        let _ = app.dbus.set(conn.clone());
        let a1 = app.clone();
        let a2 = app.clone();
        runtime.block_on(app.notifier.init(
            conn,
            Arc::new(move |key, action| dispatcher::on_popup_action(&a1, key, action)),
            Arc::new(move |key, reason| dispatcher::on_popup_closed(&a2, key, reason)),
        ));
    }

    // Background services
    runtime.spawn(monitor_network(app.clone()));
    let service = service::SubscriberService::new(app.clone());
    service.start();
    {
        let app = app.clone();
        runtime.spawn(async move {
            let mut poll = tokio::time::interval(POLL_INTERVAL);
            let mut delete = tokio::time::interval(DELETE_INTERVAL);
            loop {
                tokio::select! {
                    _ = poll.tick() => {
                        // Catch messages for non-instant subscriptions and anything missed during reconnects
                        for s in app.repository.get_subscriptions() {
                            match api::poll_and_store(&app.api, &app.repository, &s).await {
                                Ok(new) => for n in &new { dispatcher::dispatch(&app, &s, n).await; },
                                Err(e) => log::debug!("Poll failed for {}: {e:#}", util::topic_short_url(&s.base_url, &s.topic)),
                            }
                        }
                    }
                    _ = delete.tick() => download::delete_expired(&app).await,
                }
            }
        });
    }

    let ui = match ui::Ui::new(app.clone()) {
        Ok(ui) => ui,
        Err(e) => {
            eprintln!("Cannot create window: {e}");
            std::process::exit(1);
        }
    };
    ui::UI.with(|u| *u.borrow_mut() = Some(ui.clone()));
    if dbus.is_none() {
        ui.toast(strings::tr("error_dbus_unavailable"));
    }
    let window_weak = slint::ComponentHandle::as_weak(&ui.window);
    app.set_ui_sink(move |e| {
        let _ = window_weak.upgrade_in_event_loop(move |_| {
            ui::UI.with(|u| {
                if let Some(ui) = u.borrow().as_ref() {
                    ui.handle_event(e);
                }
            });
        });
    });

    let (w, h) = repository.get_window_size();
    ui.window.window().set_size(slint::LogicalSize::new(w, h));
    let start_hidden = args.minimized || (repository.get_start_minimized() && args.url.is_none());
    // The tray is created asynchronously; if it fails, init_tray shows the window
    if !start_hidden {
        ui.show_window();
    }
    if let Some(url) = args.url {
        app.send_ui(UiEvent::OpenLink(url));
    } else if args.share_text.is_some() || args.share_file.is_some() {
        app.send_ui(UiEvent::Share {
            text: args.share_text,
            file: args.share_file,
        });
    }

    if let Err(e) = slint::run_event_loop_until_quit() {
        eprintln!("Event loop error: {e}");
    }
    log::info!("Shutting down");
    let size = ui
        .window
        .window()
        .size()
        .to_logical(ui.window.window().scale_factor());
    if ui.window.window().is_visible() {
        repository.set_window_size(size.width, size.height);
    }
    if let Some(screen) = ui.current()
        && let ui::Screen::Detail(id) = screen
    {
        repository.mark_all_as_read(id);
    }
    let tray = ui.tray.borrow().clone();
    if let Some(tray) = tray {
        let _ = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(1), tray.shutdown()).await
        });
    }
    runtime.block_on(service.stop());
    let _ = runtime.block_on(async {
        tokio::time::timeout(Duration::from_secs(1), app.notifier.cancel_all()).await
    });
    ui::UI.with(|u| u.borrow_mut().take());
    // zbus objects must be dropped inside the tokio runtime context
    let _guard = runtime.enter();
    drop(ui);
    drop(dbus);
    drop(service);
    drop(app);
    drop(_guard);
    runtime.shutdown_timeout(Duration::from_secs(1));
}
