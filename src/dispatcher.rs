//! Decides what to do with incoming notifications (popup, sound, broadcast, UnifiedPush, downloads),
//! renders desktop notifications and handles their actions.
//! Ported from `msg/NotificationDispatcher.kt`, `msg/NotificationService.kt` and the connection alert
//! logic in `service/SubscriberService.kt`.

use crate::app::{App, UiEvent};
use crate::db::*;
use crate::notifier::{Popup, Urgency};
use crate::repository::INSISTENT_MAX_PRIORITY_ENABLED;
use crate::strings::{tr, trf};
use crate::util::*;
use std::sync::Arc;

pub const CONNECTION_ALERT_KEY: i64 = -2587;
const CONNECTION_ALERT_SNOOZE_SHORT_HOURS: i64 = 1;
const CONNECTION_ALERT_SNOOZE_LONG_HOURS: i64 = 8;
const ONE_HOUR_MILLIS: i64 = 3_600_000;

pub const ACTION_VIEW: &str = "view";
pub const ACTION_HTTP: &str = "http";
pub const ACTION_BROADCAST: &str = "broadcast";
pub const ACTION_COPY: &str = "copy";

/// Handles a notification received via a live connection (JSON stream / WebSocket).
pub fn on_notification_received(app: &Arc<App>, s: &Subscription, n: Notification) {
    let s = s.clone();
    let app = app.clone();
    app.clone().spawn(async move {
        let repo = &app.repository;
        match n.event.as_str() {
            EVENT_MESSAGE_CLEAR => {
                if !n.sequence_id.is_empty() {
                    repo.mark_as_read_by_sequence_id(s.id, &n.sequence_id);
                }
                repo.update_last_notification_id(s.id, &n.id);
                dispatch(&app, &s, &n).await;
            }
            EVENT_MESSAGE_DELETE => {
                if !n.sequence_id.is_empty() {
                    repo.mark_as_deleted_by_sequence_id(s.id, &n.sequence_id);
                }
                repo.update_last_notification_id(s.id, &n.id);
                dispatch(&app, &s, &n).await;
            }
            EVENT_MESSAGE if repo.add_notification(&n) => {
                dispatch(&app, &s, &n).await;
            }
            _ => {}
        }
    });
}

pub fn maybe_show_connection_alert_bg(app: &Arc<App>) {
    let app = app.clone();
    app.clone()
        .spawn(async move { maybe_show_connection_alert(&app).await });
}

pub fn maybe_auto_dismiss_connection_alert(app: &Arc<App>) {
    let any_disconnected = app
        .repository
        .get_connection_details()
        .values()
        .any(|d| d.disconnected_since > 0);
    if !any_disconnected {
        let app = app.clone();
        app.clone()
            .spawn(async move { app.notifier.cancel(CONNECTION_ALERT_KEY).await });
    }
}

fn is_subscription_muted(app: &App, s: &Subscription) -> bool {
    app.repository.is_global_muted() || is_muted(s.muted_until)
}

/// Shows/cancels popups, sends broadcasts, distributes to UnifiedPush and downloads attachments/icons.
pub async fn dispatch(app: &Arc<App>, s: &Subscription, n: &Notification) {
    log::debug!(
        "Dispatching notification {} for subscription {}",
        n.id,
        s.id
    );
    let repo = &app.repository;
    let muted = is_subscription_muted(app, s);
    let is_message = n.event == EVENT_MESSAGE;
    let cancel = n.event == EVENT_MESSAGE_CLEAR || n.event == EVENT_MESSAGE_DELETE;
    let notify = s.up_app_id.is_none() && is_message && {
        let priority = if n.priority > 0 { n.priority } else { 3 };
        let min_priority = if s.min_priority > 0 {
            s.min_priority
        } else {
            repo.get_min_priority()
        };
        let detail_visible = repo.detail_view_subscription_id() == n.subscription_id
            && crate::ui::is_window_active();
        priority >= min_priority && !detail_visible && !muted
    };
    let broadcast = s.up_app_id.is_none() && is_message && repo.get_broadcast_enabled();
    let distribute = s.up_app_id.is_some() && is_message;
    if cancel {
        app.notifier.cancel(n.notification_id as i64).await;
    } else if notify {
        display(app, s, n, false).await;
    }
    if broadcast {
        crate::broadcast::send_message(app, s, n, muted).await;
    }
    if distribute && let (Some(app_id), Some(token)) = (&s.up_app_id, &s.up_connector_token) {
        crate::unifiedpush::send_message(app, app_id, token, &n.id, decode_bytes_message(n)).await;
    }
    let download_attachment = should_download_attachment(app, n);
    let download_icon = is_message && n.icon.as_ref().is_some_and(|i| i.has_valid_url());
    if download_attachment || download_icon {
        crate::download::enqueue(app, &n.id, false, download_attachment, download_icon);
    }
}

fn should_download_attachment(app: &App, n: &Notification) -> bool {
    let Some(a) = &n.attachment else { return false };
    if n.event != EVENT_MESSAGE {
        return false;
    }
    if a.expires.is_some_and(|e| e < now_secs()) {
        log::debug!(
            "Attachment already expired at {:?}, not downloading",
            a.expires
        );
        return false;
    }
    match app.repository.get_auto_download_max_size() {
        crate::repository::AUTO_DOWNLOAD_ALWAYS => true,
        crate::repository::AUTO_DOWNLOAD_NEVER => false,
        max => a.size.is_none_or(|s| s <= max),
    }
}

/// Updates a popup if it is currently showing (e.g. download progress, action result).
pub async fn update(app: &Arc<App>, s: &Subscription, n: &Notification) {
    if app.notifier.is_showing(n.notification_id as i64) {
        display(app, s, n, true).await;
    }
}

fn format_message_with_attachment_infos(n: &Notification) -> String {
    let raw = format_message(n);
    let message = if n.is_markdown() {
        crate::markdown::to_plain_text(&raw)
    } else {
        raw
    };
    let Some(a) = &n.attachment else {
        return message;
    };
    let infos = match a.size {
        Some(size) => format!("{}, {}", a.name, format_bytes(size, 1)),
        None => a.name.clone(),
    };
    match a.progress {
        0..=99 => trf(
            "notification_popup_file_downloading",
            &[&infos, &a.progress, &message],
        ),
        ATTACHMENT_PROGRESS_DONE => trf(
            "notification_popup_file_download_successful",
            &[&message, &infos],
        ),
        ATTACHMENT_PROGRESS_FAILED => trf(
            "notification_popup_file_download_failed",
            &[&message, &infos],
        ),
        _ => trf("notification_popup_file", &[&message, &infos]),
    }
}

async fn display(app: &Arc<App>, s: &Subscription, n: &Notification, update: bool) {
    let repo = &app.repository;
    let title = format_title_for(app.app_base_url(), s, n);
    let insistent = n.priority == PRIORITY_MAX
        && (repo.get_insistent_max_priority_enabled()
            || s.insistent == INSISTENT_MAX_PRIORITY_ENABLED);
    let message = maybe_append_action_errors(&format_message_with_attachment_infos(n), n);
    let attachment_path = n.attachment.as_ref().and_then(|a| {
        if supported_image(a.type_.as_deref()) && file_size(a.content_uri.as_deref()).is_some() {
            a.content_uri.as_deref().and_then(path_from_uri)
        } else {
            None
        }
    });
    let icon_path = n
        .icon
        .as_ref()
        .and_then(|i| i.content_uri.as_deref())
        .filter(|u| file_size(Some(u)).is_some())
        .or(s.icon.as_deref().filter(|u| file_size(Some(u)).is_some()))
        .and_then(path_from_uri);
    let image = attachment_path
        .or(icon_path)
        .map(|p| p.to_string_lossy().to_string());

    let mut actions: Vec<(String, String)> =
        vec![("default".into(), tr("notification_popup_action_open"))];
    if let Some(a) = &n.attachment {
        let exists = file_size(a.content_uri.as_deref()).is_some();
        if exists && can_open_attachment(Some(a)) {
            actions.push(("open-file".into(), tr("notification_popup_action_open")));
        }
        if exists {
            actions.push(("browse".into(), tr("notification_popup_action_browse")));
        }
        if !exists
            && matches!(
                a.progress,
                ATTACHMENT_PROGRESS_NONE | ATTACHMENT_PROGRESS_FAILED
            )
        {
            actions.push(("download".into(), tr("notification_popup_action_download")));
        }
        if !exists && (0..=99).contains(&a.progress) {
            actions.push(("cancel".into(), tr("notification_popup_action_cancel")));
        }
    }
    for action in n.actions.iter().flatten() {
        let label = if action.action.to_lowercase() == ACTION_VIEW {
            action.label.clone()
        } else {
            format_action_label(action)
        };
        actions.push((format!("action:{}", action.id), label));
    }

    let urgency = match n.priority {
        PRIORITY_MIN | PRIORITY_LOW => Urgency::Low,
        PRIORITY_MAX => Urgency::Critical,
        _ => Urgency::Normal,
    };
    let silent = update || insistent || n.priority <= PRIORITY_LOW;
    let popup = Popup {
        key: n.notification_id as i64,
        summary: title,
        body: message,
        image,
        urgency,
        actions,
        silent: true, // we play sounds ourselves, so behavior is consistent across desktops
        resident: insistent,
        category: Some("im.received".into()),
        timeout_ms: if insistent { 0 } else { -1 },
    };
    app.notifier.show(popup).await;
    if !silent {
        crate::sound::play_notification_sound();
    }
    if insistent && !update {
        let mut guard = app.insistent.lock();
        if let Some(old) = guard.take() {
            old.stop();
        }
        log::debug!("Playing insistent alarm");
        *guard = Some(crate::sound::Looper::start());
    }
}

pub fn stop_insistent_sound(app: &App) {
    if let Some(l) = app.insistent.lock().take() {
        log::debug!("Stopping insistent ring");
        l.stop();
    }
}

/// Handles a click on a desktop notification (body or action button).
pub fn on_popup_action(app: &Arc<App>, key: i64, action: String) {
    stop_insistent_sound(app);
    if key == CONNECTION_ALERT_KEY {
        on_connection_alert_action(app, &action);
        return;
    }
    let app = app.clone();
    app.clone().spawn(async move {
        let Some(n) = find_notification_by_popup_key(&app, key) else {
            if action == "default" {
                app.send_ui(UiEvent::ShowMainWindow);
            }
            return;
        };
        let Some(s) = app.repository.get_subscription(n.subscription_id) else {
            return;
        };
        match action.as_str() {
            "default" => {
                if !n.click.is_empty() {
                    open_url(&app, &n.click);
                } else {
                    app.send_ui(UiEvent::OpenSubscription(s.id));
                }
            }
            "open-file" => {
                if let Some(p) = n
                    .attachment
                    .as_ref()
                    .and_then(|a| a.content_uri.as_deref())
                    .and_then(path_from_uri)
                {
                    let _ = open::that_detached(p);
                }
            }
            "browse" => {
                let _ = open::that_detached(app.paths.attachments_dir());
            }
            "download" => crate::download::enqueue(&app, &n.id, true, true, false),
            "cancel" => crate::download::cancel(&app, &n.id),
            a if a.starts_with("action:") => {
                let id = &a["action:".len()..];
                if let Some(action) = n.actions.iter().flatten().find(|x| x.id == id).cloned() {
                    if action.action.to_lowercase() == ACTION_VIEW {
                        if let Some(url) = &action.url {
                            open_url(&app, url);
                        }
                        if action.clear == Some(true) {
                            app.notifier.cancel(n.notification_id as i64).await;
                            app.repository
                                .mark_as_read_by_sequence_id(s.id, &n.sequence_id);
                        }
                    } else {
                        run_user_action(&app, &n.id, &action.id).await;
                    }
                }
            }
            _ => {}
        }
    });
}

/// Popup was dismissed: stop insistent sound (like Android's delete intent).
pub fn on_popup_closed(app: &Arc<App>, key: i64, reason: u32) {
    if reason == 2 {
        stop_insistent_sound(app);
        if key == CONNECTION_ALERT_KEY {
            on_connection_alert_action(app, "dismiss");
        }
    }
}

fn find_notification_by_popup_key(app: &App, key: i64) -> Option<Notification> {
    // Popup keys are derived notification IDs; search the most recent notifications
    app.repository
        .get_notifications()
        .into_iter()
        .filter(|n| n.notification_id as i64 == key)
        .max_by_key(|n| n.timestamp)
}

pub fn open_url(app: &App, url: &str) {
    if let Err(e) = open::that_detached(url) {
        log::warn!("Unable to open URL {url}: {e}");
        app.toast(trf("detail_item_cannot_open_url", &[&e.to_string()]));
    }
}

/// Executes an "http", "broadcast" or "copy" user action. Ported from `msg/UserActionWorker.kt`.
pub async fn run_user_action(app: &Arc<App>, notification_id: &str, action_id: &str) {
    let repo = &app.repository;
    let Some(mut n) = repo.get_notification(notification_id) else {
        return;
    };
    let Some(s) = repo.get_subscription(n.subscription_id) else {
        return;
    };
    let Some(mut action) = n
        .actions
        .iter()
        .flatten()
        .find(|a| a.id == action_id)
        .cloned()
    else {
        return;
    };
    log::debug!(
        "Executing action {} for notification {}",
        action.action,
        n.id
    );

    async fn save(
        app: &Arc<App>,
        s: &Subscription,
        n: &mut Notification,
        new_action: Action,
        original_clear: bool,
    ) {
        let clear = new_action.progress == Some(ACTION_PROGRESS_SUCCESS) && original_clear;
        if let Some(actions) = n.actions.as_mut() {
            for a in actions.iter_mut() {
                if a.id == new_action.id {
                    *a = new_action.clone();
                }
            }
        }
        app.repository.update_notification(n);
        if clear {
            app.notifier.cancel(n.notification_id as i64).await;
            app.repository
                .mark_as_read_by_sequence_id(s.id, &n.sequence_id);
        } else {
            update(app, s, n).await;
        }
    }

    let original_clear = action.clear == Some(true);
    let result: anyhow::Result<()> = async {
        match action.action.to_lowercase().as_str() {
            ACTION_COPY => {
                if let Some(v) = &action.value {
                    crate::ui::copy_to_clipboard(v);
                    app.toast(tr("common_copied_to_clipboard"));
                    if original_clear {
                        app.notifier.cancel(n.notification_id as i64).await;
                        repo.mark_as_read_by_sequence_id(s.id, &n.sequence_id);
                    }
                }
            }
            ACTION_BROADCAST => {
                crate::broadcast::send_user_action(app, &action).await;
                if original_clear {
                    app.notifier.cancel(n.notification_id as i64).await;
                    repo.mark_as_read_by_sequence_id(s.id, &n.sequence_id);
                }
            }
            ACTION_HTTP => {
                action = Action {
                    progress: Some(ACTION_PROGRESS_ONGOING),
                    error: None,
                    ..action.clone()
                };
                save(app, &s, &mut n, action.clone(), original_clear).await;
                let Some(url) = action.url.clone() else {
                    return Ok(());
                };
                let method = action
                    .method
                    .clone()
                    .unwrap_or_else(|| "POST".into())
                    .to_uppercase();
                let body = action.body.clone().or_else(|| {
                    if method == "GET" || method == "HEAD" {
                        None
                    } else {
                        Some(String::new())
                    }
                });
                let client = crate::http::default_client(repo, &extract_base_url(&url));
                let mut req = client.request(reqwest::Method::from_bytes(method.as_bytes())?, &url);
                for (k, v) in action.headers.iter().flatten() {
                    req = req.header(k, v);
                }
                if let Some(b) = body {
                    req = req.body(b);
                }
                log::debug!("Executing HTTP request: {method} {url}");
                let response = req.send().await?;
                if !response.status().is_success() {
                    anyhow::bail!("HTTP {}", response.status().as_u16());
                }
                action = Action {
                    progress: Some(ACTION_PROGRESS_SUCCESS),
                    error: None,
                    ..action.clone()
                };
                save(app, &s, &mut n, action.clone(), original_clear).await;
            }
            _ => {}
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        log::warn!("Error executing action: {e:#}");
        let failed = Action {
            progress: Some(ACTION_PROGRESS_FAILED),
            error: Some(trf(
                "notification_popup_user_action_failed",
                &[&action.label, &crate::api::root_message(&e)],
            )),
            ..action.clone()
        };
        save(app, &s, &mut n, failed, original_clear).await;
    }
}

async fn maybe_show_connection_alert(app: &Arc<App>) {
    let repo = &app.repository;
    let threshold = repo.get_connection_alert_seconds();
    if threshold <= 0 || !app.network_available() {
        return;
    }
    let now = now_millis();
    if repo.get_connection_alert_snooze_until_time() > now {
        return;
    }
    let disconnected: Vec<String> = repo
        .get_connection_details()
        .into_iter()
        .filter(|(_, d)| d.disconnected_since > 0 && now - d.disconnected_since >= threshold * 1000)
        .map(|(u, _)| u)
        .collect();
    if disconnected.is_empty() || app.notifier.is_showing(CONNECTION_ALERT_KEY) {
        return;
    }
    let minutes = threshold / 60;
    let text = if disconnected.len() == 1 {
        trf(
            "connection_alert_text_one",
            &[&short_url(&disconnected[0]), &minutes],
        )
    } else {
        trf(
            "connection_alert_text_multiple",
            &[&disconnected.len(), &minutes],
        )
    };
    log::debug!("Showing connection alert notification");
    app.notifier
        .show(Popup {
            key: CONNECTION_ALERT_KEY,
            summary: tr("connection_alert_title"),
            body: text,
            image: None,
            urgency: Urgency::Normal,
            actions: vec![
                ("default".into(), tr("notification_popup_action_open")),
                (
                    "snooze-short".into(),
                    trf(
                        "connection_alert_action_snooze",
                        &[&CONNECTION_ALERT_SNOOZE_SHORT_HOURS],
                    ),
                ),
                (
                    "snooze-long".into(),
                    trf(
                        "connection_alert_action_snooze",
                        &[&CONNECTION_ALERT_SNOOZE_LONG_HOURS],
                    ),
                ),
                ("never".into(), tr("connection_alert_action_never")),
            ],
            silent: false,
            resident: true,
            category: Some("network.disconnected".into()),
            timeout_ms: 0,
        })
        .await;
}

fn on_connection_alert_action(app: &Arc<App>, action: &str) {
    let repo = &app.repository;
    match action {
        "default" => {
            app.send_ui(UiEvent::ShowMainWindow);
            return;
        }
        "dismiss" | "snooze-short" => {
            repo.set_connection_alert_snooze_until_time(
                now_millis() + CONNECTION_ALERT_SNOOZE_SHORT_HOURS * ONE_HOUR_MILLIS,
            );
            app.toast(trf(
                "connection_alert_snoozed_toast",
                &[&CONNECTION_ALERT_SNOOZE_SHORT_HOURS],
            ));
        }
        "snooze-long" => {
            repo.set_connection_alert_snooze_until_time(
                now_millis() + CONNECTION_ALERT_SNOOZE_LONG_HOURS * ONE_HOUR_MILLIS,
            );
            app.toast(trf(
                "connection_alert_snoozed_toast",
                &[&CONNECTION_ALERT_SNOOZE_LONG_HOURS],
            ));
        }
        "never" => repo.set_connection_alert_seconds(crate::repository::CONNECTION_ALERT_NEVER),
        _ => return,
    }
    let app = app.clone();
    app.clone()
        .spawn(async move { app.notifier.cancel(CONNECTION_ALERT_KEY).await });
}
