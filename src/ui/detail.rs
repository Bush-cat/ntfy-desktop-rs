//! Detail screen: notification list of a subscription. Ported from `ui/DetailActivity.kt`
//! and `ui/DetailAdapter.kt`.

use super::{Screen, Ui, menu_entry, menu_entry_if, model, set_rows};
use crate::db::*;
use crate::strings::{tr, trf};
use crate::util::*;
use crate::{ActionButton, DetailStore, NotificationItem};
use rand::Rng;
use rand::seq::SliceRandom;
use slint::{ComponentHandle, Model, SharedString};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

const IMAGE_PREVIEW_MAX_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Default)]
pub struct State {
    pub selected: RefCell<BTreeSet<String>>,
    query: RefCell<String>,
    last_mute_check: RefCell<i64>,
    /// IDs shown in the list, to detect inserts at the top
    shown: RefCell<Vec<String>>,
}

fn current_id(ui: &Ui) -> Option<i64> {
    match ui.current() {
        Some(Screen::Detail(id)) => Some(id),
        _ => None,
    }
}

pub fn init(ui: &Rc<Ui>) {
    let s = ui.window.global::<DetailStore>();
    let w = ui.weak();
    s.on_back(move || {
        if let Some(ui) = w.upgrade() {
            ui.back();
        }
    });
    let w = ui.weak();
    s.on_item_clicked(move |id| {
        if let Some(ui) = w.upgrade() {
            on_item_clicked(&ui, &id);
        }
    });
    let w = ui.weak();
    s.on_item_begin_select(move |id| {
        if let Some(ui) = w.upgrade() {
            toggle_selection(&ui, &id);
        }
    });
    let w = ui.weak();
    s.on_item_menu(move |id, action| {
        if let Some(ui) = w.upgrade() {
            on_item_menu(&ui, &id, &action);
        }
    });
    let w = ui.weak();
    s.on_item_action(move |id, action| {
        if let Some(ui) = w.upgrade() {
            on_item_action(&ui, &id, &action);
        }
    });
    let w = ui.weak();
    s.on_image_clicked(move |id| {
        if let Some(ui) = w.upgrade() {
            let Some(n) = ui.app.repository.get_notification(&id) else {
                return;
            };
            let Some(uri) = n.attachment.and_then(|a| a.content_uri) else {
                return;
            };
            if let Some(img) = super::cached_image(&uri, 4096) {
                let g = ui.window.global::<crate::AppState>();
                g.set_viewer_image(img);
                g.set_viewer_visible(true);
            }
        }
    });
    let w = ui.weak();
    s.on_delete_item(move |id| {
        if let Some(ui) = w.upgrade() {
            ui.app.repository.mark_as_deleted(&id);
            let id = id.to_string();
            ui.toast_with_action(
                tr("detail_item_snack_deleted"),
                &tr("detail_item_snack_undo"),
                Some(Box::new(move |ui: &Rc<Ui>| {
                    ui.app.repository.undelete_notification(&id)
                })),
            );
        }
    });
    let w = ui.weak();
    s.on_menu(move |id| {
        if let Some(ui) = w.upgrade() {
            on_menu(&ui, &id);
        }
    });
    let w = ui.weak();
    s.on_search_changed(move |q| {
        if let Some(ui) = w.upgrade() {
            *ui.detail.query.borrow_mut() = q.to_string();
            refresh(&ui);
        }
    });
    let w = ui.weak();
    s.on_publish(move |text| {
        if let Some(ui) = w.upgrade() {
            publish_message_bar(&ui, text.to_string());
        }
    });
    let w = ui.weak();
    s.on_expand(move |text| {
        if let Some(ui) = w.upgrade()
            && let Some(id) = current_id(&ui)
        {
            super::publish::open(&ui, id, text.to_string());
        }
    });
    let w = ui.weak();
    s.on_refresh(move || {
        if let Some(ui) = w.upgrade() {
            refresh_poll(&ui);
        }
    });
    let w = ui.weak();
    s.on_clear_selection(move || {
        if let Some(ui) = w.upgrade() {
            clear_selection(&ui);
        }
    });
    let w = ui.weak();
    s.on_copy_selected(move || {
        if let Some(ui) = w.upgrade() {
            let ids: Vec<String> = ui.detail.selected.borrow().iter().cloned().collect();
            let items = ui.window.global::<DetailStore>().get_items();
            // Keep display order (newest first)
            let ordered: Vec<String> = items
                .iter()
                .map(|i| i.id.to_string())
                .filter(|id| ids.contains(id))
                .collect();
            let content = ordered
                .iter()
                .filter_map(|id| ui.app.repository.get_notification(id))
                .map(|n| decode_message(&n))
                .collect::<Vec<_>>()
                .join("\n\n");
            super::copy_to_clipboard(&content);
            ui.toast(tr("common_copied_to_clipboard"));
            clear_selection(&ui);
        }
    });
    let w = ui.weak();
    s.on_delete_selected(move || {
        if let Some(ui) = w.upgrade() {
            ui.alert(
                "",
                &tr("detail_action_mode_delete_dialog_message"),
                &tr("detail_action_mode_delete_dialog_permanently_delete"),
                &tr("detail_action_mode_delete_dialog_cancel"),
                true,
                |ui, ok| {
                    if ok {
                        let ids: Vec<String> =
                            ui.detail.selected.borrow().iter().cloned().collect();
                        for id in ids {
                            ui.app.repository.mark_as_deleted(&id);
                        }
                    }
                    clear_selection(ui);
                },
            );
        }
    });
}

pub fn clear_selection(ui: &Rc<Ui>) {
    ui.detail.selected.borrow_mut().clear();
    refresh(ui);
}

fn toggle_selection(ui: &Rc<Ui>, id: &str) {
    {
        let mut sel = ui.detail.selected.borrow_mut();
        if !sel.remove(id) {
            sel.insert(id.to_string());
        }
    }
    refresh(ui);
}

pub fn on_enter(ui: &Rc<Ui>, id: i64) {
    ui.detail.selected.borrow_mut().clear();
    ui.detail.query.borrow_mut().clear();
    ui.detail.shown.borrow_mut().clear();
    let s = ui.window.global::<DetailStore>();
    s.set_search_active(false);
    s.set_search_text("".into());
    s.set_message_bar_text("".into());
    s.set_subscription_id(id as i32);
    ui.app.repository.set_detail_view_subscription_id(id);
    on_resume(ui);
}

/// Window shown/focused while on the detail screen: cancel popups, stop insistent sound.
pub fn on_resume(ui: &Rc<Ui>) {
    let Some(id) = current_id(ui) else { return };
    ui.app.repository.set_detail_view_subscription_id(id);
    crate::dispatcher::stop_insistent_sound(&ui.app);
    let keys: Vec<i64> = ui
        .app
        .repository
        .get_notifications_for(id, "")
        .iter()
        .filter(|n| n.notification_id != 0)
        .map(|n| n.notification_id as i64)
        .collect();
    let app = ui.app.clone();
    app.clone().spawn(async move {
        for k in keys {
            app.notifier.cancel(k).await;
        }
    });
}

pub fn on_leave(ui: &Rc<Ui>, id: i64) {
    ui.app.repository.mark_all_as_read(id);
    ui.app.repository.set_detail_view_subscription_id(0);
}

fn attachment_info(a: &Attachment, exists: bool) -> String {
    let now = now_secs();
    let expired = a.expires.is_some_and(|e| e < now);
    let expires = a.expires.filter(|e| *e > now);
    let mut infos = Vec::new();
    if let Some(size) = a.size {
        infos.push(format_bytes(size, 1));
    }
    let pick = |base: &str| -> String {
        if expired {
            tr(&format!("{base}_expired"))
        } else if let Some(e) = expires {
            trf(&format!("{base}_expires_x"), &[&format_date_short(e)])
        } else {
            tr(base)
        }
    };
    if !exists {
        match a.progress {
            ATTACHMENT_PROGRESS_NONE => {
                infos.push(pick("detail_item_download_info_not_downloaded"))
            }
            0..=99 => infos.push(trf(
                "detail_item_download_info_downloading_x_percent",
                &[&a.progress],
            )),
            ATTACHMENT_PROGRESS_DONE | ATTACHMENT_PROGRESS_DELETED => {
                infos.push(pick("detail_item_download_info_deleted"))
            }
            ATTACHMENT_PROGRESS_FAILED => {
                infos.push(pick("detail_item_download_info_download_failed"))
            }
            _ => {}
        }
    }
    if infos.is_empty() {
        a.name.clone()
    } else {
        format!("{}\n{}", a.name, infos.join(", "))
    }
}

fn item_menu(n: &Notification, exists: bool) -> Vec<crate::MenuEntry> {
    let mut entries = Vec::new();
    if let Some(a) = &n.attachment {
        let expired = a.expires.is_some_and(|e| e < now_secs());
        let in_progress = (0..=99).contains(&a.progress);
        if exists {
            entries.push(menu_entry("open", tr("detail_item_menu_open")));
            entries.push(menu_entry("save", tr("detail_item_menu_save_file")));
            entries.push(menu_entry("delete", tr("detail_item_menu_delete")));
        }
        if !exists && !expired && !in_progress {
            entries.push(menu_entry("download", tr("detail_item_menu_download")));
        }
        if in_progress {
            entries.push(menu_entry("cancel", tr("detail_item_menu_cancel")));
        }
        if !expired {
            entries.push(menu_entry("copy_url", tr("detail_item_menu_copy_url")));
        }
    }
    if !n.click.is_empty() {
        entries.push(menu_entry(
            "copy_contents",
            tr("detail_item_menu_copy_contents"),
        ));
    }
    entries
}

thread_local! {
    static STYLED: RefCell<std::collections::HashMap<(String, bool), slint::StyledText>> = RefCell::new(Default::default());
}

/// Markdown conversion is relatively expensive; cache it per message text.
fn cached_styled_text(text: &str, markdown: bool) -> slint::StyledText {
    STYLED.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > 5000 {
            c.clear();
        }
        c.entry((text.to_string(), markdown))
            .or_insert_with(|| crate::markdown::styled_text(text, markdown))
            .clone()
    })
}

fn notification_item(n: &Notification, selected: bool) -> NotificationItem {
    let unmatched = unmatched_tags(&split_tags(&n.tags));
    let message = maybe_append_action_errors(&format_message(n), n);
    let attachment_exists = n
        .attachment
        .as_ref()
        .and_then(|a| file_size(a.content_uri.as_deref()))
        .is_some();
    let image = n.attachment.as_ref().and_then(|a| {
        let size = file_size(a.content_uri.as_deref())?;
        if supported_image(a.type_.as_deref()) && size <= IMAGE_PREVIEW_MAX_BYTES {
            super::cached_image(a.content_uri.as_deref()?, 1200)
        } else {
            None
        }
    });
    let icon = n.icon.as_ref().and_then(|i| {
        let uri = i.content_uri.as_deref()?;
        if file_size(Some(uri))? <= IMAGE_PREVIEW_MAX_BYTES {
            super::cached_image(uri, 96)
        } else {
            None
        }
    });
    let actions: Vec<ActionButton> = n
        .actions
        .iter()
        .flatten()
        .take(3)
        .map(|a| ActionButton {
            id: a.id.clone().into(),
            label: format_action_label(a).into(),
        })
        .collect();
    NotificationItem {
        id: n.id.clone().into(),
        date: format_date_short(n.timestamp).into(),
        priority: n.priority,
        is_new: n.notification_id != 0,
        title: if n.title.is_empty() {
            SharedString::new()
        } else {
            format_title(n).into()
        },
        message: cached_styled_text(&message, n.is_markdown()),
        plain_message: message.into(),
        tags: if unmatched.is_empty() {
            SharedString::new()
        } else {
            trf("detail_item_tags", &[&unmatched.join(", ")]).into()
        },
        has_icon: icon.is_some(),
        icon: icon.unwrap_or_default(),
        has_image: image.is_some(),
        image: image.unwrap_or_default(),
        has_box: n.attachment.is_some()
            && !n.attachment.as_ref().is_some_and(|a| {
                supported_image(a.type_.as_deref())
                    && attachment_exists
                    && file_size(a.content_uri.as_deref())
                        .is_some_and(|s| s <= IMAGE_PREVIEW_MAX_BYTES)
            }),
        box_icon: mime_type_to_icon(n.attachment.as_ref().and_then(|a| a.type_.as_deref())).into(),
        box_info: n
            .attachment
            .as_ref()
            .map(|a| attachment_info(a, attachment_exists))
            .unwrap_or_default()
            .into(),
        actions: model(actions),
        menu: model(item_menu(n, attachment_exists)),
        selected,
    }
}

pub fn refresh(ui: &Rc<Ui>) {
    let Some(id) = current_id(ui) else { return };
    let repo = &ui.app.repository;
    let Some(sub) = repo.get_subscription(id) else {
        // Subscription was deleted
        ui.navigate(Screen::Main);
        return;
    };
    let store = ui.window.global::<DetailStore>();
    let query = ui.detail.query.borrow().clone();
    let notifications = repo.get_notifications_for(id, &query);
    let selected: BTreeSet<String> = ui
        .detail
        .selected
        .borrow()
        .iter()
        .filter(|s| notifications.iter().any(|n| &n.id == *s))
        .cloned()
        .collect();
    *ui.detail.selected.borrow_mut() = selected.clone();
    let rows: Vec<NotificationItem> = notifications
        .iter()
        .map(|n| notification_item(n, selected.contains(&n.id)))
        .collect();
    let ids: Vec<String> = notifications.iter().map(|n| n.id.clone()).collect();
    set_rows(store.get_items(), rows, |m| store.set_items(m));
    *ui.detail.shown.borrow_mut() = ids;

    store.set_empty(notifications.is_empty());
    store.set_selection_count(selected.len() as i32);
    store.set_title(display_name(APP_BASE_URL, &sub).into());
    store.set_unifiedpush(sub.up_app_id.is_some());
    store.set_muted_mode(match sub.muted_until {
        0 => 0,
        1 => 1,
        _ => 2,
    });
    if sub.muted_until > 1 {
        store.set_muted_text(
            trf(
                "detail_menu_notifications_disabled_until",
                &[&format_date_short(sub.muted_until)],
            )
            .into(),
        );
    }
    store.set_connection_error(repo.get_connection_details_for(&sub.base_url).has_error());
    store.set_message_bar_enabled(repo.get_message_bar_enabled());
    let example = trf(
        "detail_how_to_example",
        &[&topic_short_url(&sub.base_url, &sub.topic)],
    );
    store.set_how_to_example(crate::markdown::styled_text_raw(
        &crate::strings::html_to_markdown(&example),
    ));
    store.set_overflow(model(vec![
        menu_entry("refresh", tr("main_menu_refresh")),
        menu_entry("settings", tr("detail_menu_settings")),
        menu_entry("copy_url", tr("detail_menu_copy_url")),
        menu_entry("clear", tr("detail_menu_clear")),
        menu_entry("test", tr("detail_menu_test")),
        menu_entry_if("unsubscribe", tr("detail_menu_unsubscribe"), true),
    ]));
    // Cancel popups for notifications that still have them while we're looking at them
    if super::is_window_active() {
        let keys: Vec<i64> = notifications
            .iter()
            .filter(|n| n.notification_id != 0)
            .map(|n| n.notification_id as i64)
            .collect();
        if !keys.is_empty() {
            let app = ui.app.clone();
            app.clone().spawn(async move {
                for k in keys {
                    if app.notifier.is_showing(k) {
                        app.notifier.cancel(k).await;
                    }
                }
            });
        }
    }
}

pub fn tick(ui: &Rc<Ui>) {
    let Some(id) = current_id(ui) else { return };
    let now = now_secs();
    if now - *ui.detail.last_mute_check.borrow() < 60 {
        return;
    }
    *ui.detail.last_mute_check.borrow_mut() = now;
    if let Some(s) = ui.app.repository.get_subscription(id)
        && s.muted_until > 1
        && now > s.muted_until
    {
        let _ = ui.app.repository.update_subscription(&Subscription {
            muted_until: 0,
            ..s
        });
    }
}

fn on_item_clicked(ui: &Rc<Ui>, id: &str) {
    if !ui.detail.selected.borrow().is_empty() {
        toggle_selection(ui, id);
        return;
    }
    let Some(n) = ui.app.repository.get_notification(id) else {
        return;
    };
    if !n.click.is_empty() {
        ui.open_link(&n.click);
    } else {
        super::copy_to_clipboard(&decode_message(&n));
        ui.toast(tr("common_copied_to_clipboard"));
    }
}

fn on_item_menu(ui: &Rc<Ui>, id: &str, action: &str) {
    let repo = &ui.app.repository;
    let Some(n) = repo.get_notification(id) else {
        return;
    };
    let attachment = n.attachment.clone();
    match action {
        "no-options" => ui.toast(tr("detail_item_cannot_download")),
        "open" => {
            let Some(a) = attachment else { return };
            if !can_open_attachment(Some(&a)) {
                ui.toast(tr("detail_item_cannot_open_apk"));
                return;
            }
            if let Some(p) = a.content_uri.as_deref().and_then(path_from_uri)
                && let Err(e) = open::that_detached(&p)
            {
                ui.toast(trf("detail_item_cannot_open", &[&e.to_string()]));
            }
        }
        "save" => {
            let Some(a) = attachment else { return };
            let Some(src) = a.content_uri.as_deref().and_then(path_from_uri) else {
                return;
            };
            let name = a.name.clone();
            ui.run(
                async move {
                    let target = super::save_file(tr("detail_item_menu_save_file"), name).await?;
                    Some(std::fs::copy(&src, &target).map(|_| target))
                },
                |ui, r| match r {
                    Some(Ok(p)) => ui.toast(
                        trf(
                            "detail_item_saved_successfully",
                            &[&p.file_name()
                                .map(|f| f.to_string_lossy().to_string())
                                .unwrap_or_default()],
                        )
                        .replace(
                            "\"Downloads\"",
                            &format!(
                                "\"{}\"",
                                p.parent()
                                    .map(|d| d.display().to_string())
                                    .unwrap_or_default()
                            ),
                        ),
                    ),
                    Some(Err(e)) => ui.toast(trf("detail_item_cannot_save", &[&e.to_string()])),
                    None => {}
                },
            );
        }
        "delete" => {
            let Some(mut a) = attachment else { return };
            if let Some(p) = a.content_uri.as_deref().and_then(path_from_uri) {
                if let Err(e) = std::fs::remove_file(&p) {
                    ui.toast(trf("detail_item_cannot_delete", &[&e.to_string()]));
                    return;
                }
                super::IMAGES.with(|c| c.invalidate(a.content_uri.as_deref().unwrap_or_default()));
            }
            a.content_uri = None;
            a.progress = ATTACHMENT_PROGRESS_DELETED;
            repo.update_notification(&Notification {
                attachment: Some(a),
                ..n
            });
        }
        "download" => crate::download::enqueue(&ui.app, &n.id, true, true, false),
        "cancel" => crate::download::cancel(&ui.app, &n.id),
        "copy_url" => {
            if let Some(a) = attachment {
                super::copy_to_clipboard(&a.url);
                ui.toast(tr("common_copied_to_clipboard"));
            }
        }
        "copy_contents" => {
            super::copy_to_clipboard(&decode_message(&n));
            ui.toast(tr("common_copied_to_clipboard"));
        }
        _ => {}
    }
}

fn on_item_action(ui: &Rc<Ui>, notification_id: &str, action_id: &str) {
    let Some(n) = ui.app.repository.get_notification(notification_id) else {
        return;
    };
    let Some(action) = n
        .actions
        .iter()
        .flatten()
        .find(|a| a.id == action_id)
        .cloned()
    else {
        return;
    };
    match action.action.to_lowercase().as_str() {
        crate::dispatcher::ACTION_VIEW => {
            if let Some(url) = &action.url {
                ui.open_link(url);
            }
        }
        crate::dispatcher::ACTION_COPY => {
            if let Some(v) = &action.value {
                super::copy_to_clipboard(v);
                ui.toast(tr("common_copied_to_clipboard"));
            }
        }
        _ => {
            let app = ui.app.clone();
            let (nid, aid) = (notification_id.to_string(), action_id.to_string());
            app.clone()
                .spawn(async move { crate::dispatcher::run_user_action(&app, &nid, &aid).await });
        }
    }
}

fn on_menu(ui: &Rc<Ui>, id: &str) {
    let Some(sub_id) = current_id(ui) else { return };
    let repo = &ui.app.repository;
    let Some(sub) = repo.get_subscription(sub_id) else {
        return;
    };
    match id {
        "connection_error" => super::dialogs::open_connection_error(ui, Some(sub.base_url.clone())),
        "notifications_enabled" => {
            *ui.mute_target.borrow_mut() = Some(sub_id);
            ui.window.global::<crate::Dialogs>().set_mute_visible(true);
        }
        "notifications_disabled_until" | "notifications_disabled_forever" => {
            set_muted_until(ui, sub_id, 0);
        }
        "refresh" => refresh_poll(ui),
        "settings" => ui.navigate(Screen::Settings(
            super::settings::SettingsScreen::Subscription(sub_id),
        )),
        "copy_url" => {
            super::copy_to_clipboard(&topic_url(&sub.base_url, &sub.topic));
            ui.toast(tr("common_copied_to_clipboard"));
        }
        "clear" => ui.alert(
            "",
            &tr("detail_clear_dialog_message"),
            &tr("detail_clear_dialog_permanently_delete"),
            &tr("detail_clear_dialog_cancel"),
            true,
            move |ui, ok| {
                if ok {
                    ui.app.repository.mark_all_as_deleted(sub_id);
                }
            },
        ),
        "test" => send_test(ui, &sub),
        "unsubscribe" => ui.alert(
            "",
            &tr("detail_delete_dialog_message"),
            &tr("detail_delete_dialog_permanently_delete"),
            &tr("detail_delete_dialog_cancel"),
            true,
            move |ui, ok| {
                if ok {
                    super::main_list::remove_subscription(ui, sub_id);
                    ui.navigate(Screen::Main);
                }
            },
        ),
        _ => {}
    }
}

pub fn set_muted_until(ui: &Rc<Ui>, sub_id: i64, t: i64) {
    let repo = &ui.app.repository;
    if let Some(s) = repo.get_subscription(sub_id) {
        let _ = repo.update_subscription(&Subscription {
            muted_until: t,
            ..s
        });
    }
    super::main_list::mute_toast(ui, t);
}

fn send_test(ui: &Rc<Ui>, sub: &Subscription) {
    let app = ui.app.clone();
    let sub = sub.clone();
    let mut rng = rand::rng();
    let mut tags = vec![
        "warning",
        "skull",
        "success",
        "triangular_flag_on_post",
        "de",
        "dog",
        "rotating_light",
        "cat",
        "bike",
        "backup",
        "rsync",
        "de-server1",
        "this-is-a-tag",
    ];
    tags.shuffle(&mut rng);
    let count = rng.random_range(0..4);
    let priority = rng.random_range(1..=5);
    let title = if rng.random_bool(0.5) {
        tr("detail_test_title")
    } else {
        String::new()
    };
    let message = trf("detail_test_message_desktop", &[&priority]);
    let p = crate::api::PublishParams {
        message,
        title,
        priority,
        tags: tags.into_iter().take(count).map(String::from).collect(),
        ..Default::default()
    };
    ui.run(
        async move {
            let user = app.repository.get_user(&sub.base_url);
            app.api
                .publish(&sub.base_url, &sub.topic, user, p, None)
                .await
        },
        |ui, r| {
            if let Err(e) = r {
                ui.toast(crate::api::publish_error_message(
                    &e,
                    "detail_test_message_error",
                ));
            }
        },
    );
}

fn publish_message_bar(ui: &Rc<Ui>, message: String) {
    let Some(id) = current_id(ui) else { return };
    let Some(sub) = ui.app.repository.get_subscription(id) else {
        return;
    };
    let store = ui.window.global::<DetailStore>();
    if store.get_publishing() {
        return;
    }
    store.set_publishing(true);
    let app = ui.app.clone();
    ui.run(
        async move {
            let user = app.repository.get_user(&sub.base_url);
            let p = crate::api::PublishParams {
                message,
                priority: 3,
                ..Default::default()
            };
            app.api
                .publish(&sub.base_url, &sub.topic, user, p, None)
                .await
        },
        |ui, r| {
            let store = ui.window.global::<DetailStore>();
            store.set_publishing(false);
            match r {
                Ok(()) => store.set_message_bar_text("".into()),
                Err(e) => {
                    log::warn!("Failed to publish message: {e:#}");
                    ui.toast(crate::api::publish_error_message(
                        &e,
                        "publish_dialog_error_sending",
                    ));
                }
            }
        },
    );
}

pub fn refresh_poll(ui: &Rc<Ui>) {
    let Some(id) = current_id(ui) else { return };
    let store = ui.window.global::<DetailStore>();
    if store.get_refreshing() {
        return;
    }
    store.set_refreshing(true);
    let app = ui.app.clone();
    ui.run(
        async move {
            let Some(s) = app.repository.get_subscription(id) else {
                return String::new();
            };
            match crate::api::poll_and_store(&app.api, &app.repository, &s).await {
                Ok(new) if new.is_empty() => tr("refresh_message_no_results"),
                Ok(new) => trf("refresh_message_result", &[&new.len()]),
                Err(e) => {
                    log::error!("Error fetching notifications: {e:#}");
                    trf(
                        "refresh_message_error_one",
                        &[&crate::api::root_message(&e)],
                    )
                }
            }
        },
        |ui, msg| {
            ui.window.global::<DetailStore>().set_refreshing(false);
            ui.toast(msg);
        },
    );
}

#[allow(dead_code)]
fn _m(m: slint::ModelRc<NotificationItem>) -> usize {
    m.row_count()
}
