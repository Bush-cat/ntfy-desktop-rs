//! Main screen: subscription list, global mute, banners, refresh. Ported from `ui/MainActivity.kt`
//! and `ui/MainAdapter.kt`.

use super::{Screen, Ui, menu_entry, menu_entry_if, model, set_rows};
use crate::db::Subscription;
use crate::repository::*;
use crate::strings::{tr, trf};
use crate::util::*;
use crate::{MainStore, SubscriptionItem};
use slint::{ComponentHandle, Model};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

#[derive(Default)]
pub struct State {
    pub selected: RefCell<BTreeSet<i64>>,
    last_mute_check: RefCell<i64>,
}

pub fn init(ui: &Rc<Ui>) {
    let s = ui.window.global::<MainStore>();
    let w = ui.weak();
    s.on_open(move |id| {
        if let Some(ui) = w.upgrade() {
            open_subscription(&ui, id as i64);
        }
    });
    let w = ui.weak();
    s.on_begin_select(move |id| {
        if let Some(ui) = w.upgrade() {
            ui.main.selected.borrow_mut().insert(id as i64);
            refresh(&ui);
        }
    });
    let w = ui.weak();
    s.on_toggle_select(move |id| {
        if let Some(ui) = w.upgrade() {
            let id = id as i64;
            {
                let mut sel = ui.main.selected.borrow_mut();
                if !sel.remove(&id) {
                    sel.insert(id);
                }
            }
            refresh(&ui);
        }
    });
    let w = ui.weak();
    s.on_clear_selection(move || {
        if let Some(ui) = w.upgrade() {
            clear_selection(&ui);
        }
    });
    let w = ui.weak();
    s.on_delete_selected(move || {
        if let Some(ui) = w.upgrade() {
            ui.alert(
                "",
                &tr("main_action_mode_delete_dialog_message"),
                &tr("main_action_mode_delete_dialog_permanently_delete"),
                &tr("main_action_mode_delete_dialog_cancel"),
                true,
                |ui, ok| {
                    if ok {
                        let ids: Vec<i64> = ui.main.selected.borrow().iter().copied().collect();
                        for id in ids {
                            remove_subscription(ui, id);
                        }
                    }
                    clear_selection(ui);
                },
            );
        }
    });
    let w = ui.weak();
    s.on_add(move || {
        if let Some(ui) = w.upgrade() {
            super::add::open(&ui);
        }
    });
    let w = ui.weak();
    s.on_refresh(move || {
        if let Some(ui) = w.upgrade() {
            refresh_all(&ui);
        }
    });
    let w = ui.weak();
    s.on_menu(move |id| {
        if let Some(ui) = w.upgrade() {
            on_menu(&ui, &id);
        }
    });
    let w = ui.weak();
    s.on_banner_button(move |i| {
        if let Some(ui) = w.upgrade() {
            let repo = &ui.app.repository;
            match i {
                0 => repo.set_websocket_remind_time(now_millis() + 86_400_000),
                1 => repo.set_websocket_remind_time(WEBSOCKET_REMIND_TIME_NEVER),
                _ => repo.set_connection_protocol(CONNECTION_PROTOCOL_WS),
            }
            refresh(&ui);
        }
    });
    s.set_how_to_link(crate::markdown::styled_text_raw(
        &crate::strings::html_to_markdown(
            &tr("main_how_to_link")
                .replacen("ntfy.sh", "<a href=\"https://ntfy.sh\">ntfy.sh</a>", 1)
                .replacen("docs", "<a href=\"https://ntfy.sh/docs\">docs</a>", 1),
        ),
    ));
}

pub fn clear_selection(ui: &Rc<Ui>) {
    ui.main.selected.borrow_mut().clear();
    refresh(ui);
}

fn on_menu(ui: &Rc<Ui>, id: &str) {
    let repo = &ui.app.repository;
    match id {
        "connection_error" => super::dialogs::open_connection_error(ui, None),
        "notifications_enabled" => {
            *ui.mute_target.borrow_mut() = None;
            ui.window.global::<crate::Dialogs>().set_mute_visible(true);
        }
        "notifications_disabled_until" | "notifications_disabled_forever" => {
            set_global_muted_until(ui, MUTED_UNTIL_SHOW_ALL);
        }
        "refresh" => refresh_all(ui),
        "settings" => ui.navigate(Screen::Settings(super::settings::SettingsScreen::Main)),
        "docs" => ui.open_link(DOCS_URL),
        "report_bug" => ui.open_link(REPORT_BUG_URL),
        "report_desktop_bug" => ui.open_link(REPORT_DESKTOP_BUG_URL),
        "quit" => {
            let _ = slint::quit_event_loop();
        }
        _ => {}
    }
    let _ = repo;
}

pub fn mute_toast(ui: &Rc<Ui>, muted_until: i64) {
    let msg = match muted_until {
        0 => tr("notification_dialog_enabled_toast_message"),
        1 => tr("notification_dialog_muted_forever_toast_message"),
        t => trf(
            "notification_dialog_muted_until_toast_message",
            &[&format_date_short(t)],
        ),
    };
    ui.toast(msg);
}

pub fn set_global_muted_until(ui: &Rc<Ui>, t: i64) {
    ui.app.repository.set_global_muted_until(t);
    mute_toast(ui, t);
    refresh(ui);
}

pub fn subscription_item(ui: &Ui, s: &Subscription, selected: bool) -> SubscriptionItem {
    let repo = &ui.app.repository;
    let is_up = s.up_app_id.is_some();
    let details = repo.get_connection_details_for(&s.base_url);
    let mut status = if is_up {
        trf(
            "main_item_status_unified_push",
            &[&s.up_app_id.clone().unwrap_or_default()],
        )
    } else if s.total_count == 1 {
        trf("main_item_status_text_one", &[&s.total_count])
    } else {
        trf("main_item_status_text_not_one", &[&s.total_count])
    };
    if details.state == ConnectionState::Connecting {
        status = format!("{status}, {}", tr("main_item_status_reconnecting"));
    }
    let global = repo.get_global_muted_until();
    let muted_forever = (s.muted_until == 1 || global == 1) && !is_up;
    let muted_until = !muted_forever && (s.muted_until > 1 || global > 1) && !is_up;
    let icon = s.icon.as_deref().and_then(|u| super::cached_image(u, 96));
    SubscriptionItem {
        id: s.id as i32,
        name: display_name(APP_BASE_URL, s).into(),
        status: status.into(),
        date: format_last_active(s.last_active).into(),
        new_count: if is_up || s.new_count == 0 {
            "".into()
        } else if s.new_count <= 99 {
            s.new_count.to_string().into()
        } else {
            "99+".into()
        },
        // Instant delivery is always on for Linux (like the F-Droid flavor), so the bolt is not shown
        instant: false,
        muted_until,
        muted_forever,
        error: details.has_error(),
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        selected,
    }
}

pub fn refresh(ui: &Rc<Ui>) {
    let repo = &ui.app.repository;
    let subs = repo.get_subscriptions();
    let store = ui.window.global::<MainStore>();
    let selected = ui.main.selected.borrow().clone();
    // Drop selection of removed subscriptions
    let selected: BTreeSet<i64> = selected
        .into_iter()
        .filter(|id| subs.iter().any(|s| s.id == *id))
        .collect();
    *ui.main.selected.borrow_mut() = selected.clone();
    let rows: Vec<SubscriptionItem> = subs
        .iter()
        .map(|s| subscription_item(ui, s, selected.contains(&s.id)))
        .collect();
    set_rows(store.get_subscriptions(), rows, |m| {
        store.set_subscriptions(m)
    });
    store.set_selection_count(selected.len() as i32);

    let muted = repo.get_global_muted_until();
    store.set_muted_mode(match muted {
        0 => 0,
        1 => 1,
        _ => 2,
    });
    if muted > 1 {
        store.set_muted_text(
            trf(
                "main_menu_notifications_disabled_until",
                &[&format_date_short(muted)],
            )
            .into(),
        );
    }
    store.set_connection_error(
        repo.get_connection_details()
            .values()
            .any(|d| d.has_error()),
    );
    let self_hosted = subs.iter().any(|s| s.base_url != APP_BASE_URL);
    store.set_show_ws_banner(
        self_hosted
            && repo.get_websocket_remind_time() < now_millis()
            && repo.get_connection_protocol() != CONNECTION_PROTOCOL_WS,
    );
    store.set_show_no_network(!ui.app.network_available());
    store.set_overflow(model(vec![
        menu_entry("settings", tr("main_menu_settings_title")),
        menu_entry("docs", tr("main_menu_docs_title")),
        menu_entry("report_bug", tr("main_menu_report_bug_title")),
        menu_entry(
            "report_desktop_bug",
            tr("main_menu_report_desktop_bug_title"),
        ),
        menu_entry_if("quit", tr("main_menu_quit"), true),
    ]));

    for s in &subs {
        crate::logs::add_scrub_term(&short_url(&s.base_url), crate::logs::TermType::Domain);
        crate::logs::add_scrub_term(&s.topic, crate::logs::TermType::Term);
    }
}

pub fn tick(ui: &Rc<Ui>) {
    // Check "muted until" expiry once a minute
    let now = now_secs();
    if now - *ui.main.last_mute_check.borrow() < 60 {
        return;
    }
    *ui.main.last_mute_check.borrow_mut() = now;
    let repo = &ui.app.repository;
    let mut changed = repo.check_global_muted_until();
    for s in repo.get_subscriptions() {
        if s.muted_until > 1 && now > s.muted_until {
            let _ = repo.update_subscription(&Subscription {
                muted_until: 0,
                ..s
            });
            changed = true;
        }
    }
    if changed {
        ui.refresh();
    }
}

pub fn open_subscription(ui: &Rc<Ui>, id: i64) {
    if !ui.main.selected.borrow().is_empty() {
        let mut sel = ui.main.selected.borrow_mut();
        if !sel.remove(&id) {
            sel.insert(id);
        }
        drop(sel);
        refresh(ui);
        return;
    }
    let Some(s) = ui.app.repository.get_subscription(id) else {
        return;
    };
    if s.up_app_id.is_some() {
        ui.navigate(Screen::Settings(
            super::settings::SettingsScreen::Subscription(id),
        ));
        return;
    }
    match ui.current() {
        Some(Screen::Detail(_)) => ui.replace_top(Screen::Detail(id)),
        _ => {
            ui.navigate(Screen::Main);
            ui.navigate(Screen::Detail(id));
        }
    }
}

/// Removes a subscription (incl. UnifiedPush unregister and icon file).
pub fn remove_subscription(ui: &Rc<Ui>, id: i64) {
    let app = ui.app.clone();
    let Some(s) = app.repository.get_subscription(id) else {
        return;
    };
    app.clone().spawn(async move {
        if let (Some(app_id), Some(token)) = (&s.up_app_id, &s.up_connector_token) {
            crate::unifiedpush::send_unregistered(&app, app_id, token).await;
        }
        let _ = app.repository.remove_subscription(&s);
        if let Some(p) = s.icon.as_deref().and_then(path_from_uri) {
            let _ = std::fs::remove_file(p);
        }
    });
}

pub fn refresh_all(ui: &Rc<Ui>) {
    let store = ui.window.global::<MainStore>();
    if store.get_refreshing() {
        return;
    }
    store.set_refreshing(true);
    let app = ui.app.clone();
    ui.run(
        async move {
            log::debug!("Polling for new notifications");
            let mut errors = 0;
            let mut first_error = String::new();
            let mut count = 0;
            for s in app.repository.get_subscriptions() {
                match crate::api::poll_and_store(&app.api, &app.repository, &s).await {
                    Ok(new) => {
                        count += new.len();
                        for n in &new {
                            crate::dispatcher::dispatch(&app, &s, n).await;
                        }
                    }
                    Err(e) => {
                        if first_error.is_empty() {
                            first_error = format!(
                                "{}: {}",
                                display_name(APP_BASE_URL, &s),
                                crate::api::root_message(&e)
                            );
                        }
                        errors += 1;
                    }
                }
            }
            if errors > 0 {
                trf("refresh_message_error", &[&errors, &first_error])
            } else if count == 0 {
                tr("refresh_message_no_results")
            } else {
                trf("refresh_message_result", &[&count])
            }
        },
        |ui, msg| {
            ui.window.global::<MainStore>().set_refreshing(false);
            ui.toast(msg);
        },
    );
}

/// Adds a subscription and opens it (shared by the add dialog and deep links).
pub fn subscribe(
    ui: &Rc<Ui>,
    base_url: &str,
    topic: &str,
    instant: bool,
    display_name: Option<String>,
) -> i64 {
    log::debug!(
        "Adding subscription {} (instant = {instant})",
        topic_short_url(base_url, topic)
    );
    let s = Subscription {
        id: random_subscription_id(),
        base_url: base_url.to_string(),
        topic: topic.to_string(),
        instant,
        min_priority: MIN_PRIORITY_USE_GLOBAL,
        auto_delete: AUTO_DELETE_USE_GLOBAL,
        insistent: INSISTENT_MAX_PRIORITY_USE_GLOBAL,
        display_name,
        last_active: now_secs(),
        ..Default::default()
    };
    if let Err(e) = ui.app.repository.add_subscription(&s) {
        log::warn!("Cannot add subscription: {e}");
        return 0;
    }
    // Fetch cached messages
    let app = ui.app.clone();
    let sub = s.clone();
    app.clone().spawn(async move {
        match crate::api::poll_and_store(&app.api, &app.repository, &sub).await {
            Ok(new) => {
                for n in new.iter().filter(|n| n.icon.is_some()) {
                    crate::download::enqueue(&app, &n.id, false, false, true);
                }
            }
            Err(e) => log::error!("Unable to fetch notifications: {e:#}"),
        }
    });
    s.id
}

/// Handles `ntfy://host/topic?secure=false&display=...` and `https://host/topic` links.
pub fn open_deep_link(ui: &Rc<Ui>, link: &str) {
    let Ok(url) = url::Url::parse(link) else {
        log::warn!("Invalid link {link}");
        return;
    };
    let segments: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    if segments.len() != 1 || url.host_str().is_none() {
        log::warn!("Invalid link {link}. Aborting.");
        return;
    }
    let topic = segments[0].to_string();
    let host = url.host_str().unwrap_or_default();
    let query: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
    let base_url = match url.scheme() {
        "ntfy" => {
            let secure = query.get("secure").map(|v| v != "false").unwrap_or(true);
            match (secure, url.port()) {
                (true, Some(p)) if p != 443 => format!("https://{host}:{p}"),
                (true, _) => format!("https://{host}"),
                (false, Some(p)) if p != 80 => format!("http://{host}:{p}"),
                (false, _) => format!("http://{host}"),
            }
        }
        _ => extract_base_url(link),
    };
    if !valid_topic(&topic) {
        return;
    }
    let existing = ui
        .app
        .repository
        .get_subscription_by_topic(&base_url, &topic);
    let id = match existing {
        Some(s) => s.id,
        None => {
            let id = subscribe(ui, &base_url, &topic, true, query.get("display").cloned());
            ui.toast(trf(
                "detail_deep_link_subscribed_toast_message",
                &[&topic_short_url(&base_url, &topic)],
            ));
            id
        }
    };
    if id != 0 {
        open_subscription(ui, id);
    }
}

#[allow(dead_code)]
fn _assert_model(m: slint::ModelRc<SubscriptionItem>) -> usize {
    m.row_count()
}
