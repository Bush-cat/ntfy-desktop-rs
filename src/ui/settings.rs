//! Settings screens (global settings, subscription settings, users, custom headers, certificates)
//! and their dialogs. Ported from `ui/SettingsActivity.kt`, `ui/DetailSettingsActivity.kt`,
//! `ui/UserFragment.kt`, `ui/CustomHeaderFragment.kt`, `ui/DefaultServerFragment.kt`,
//! `ui/CertificateSettingsFragment.kt`, `ui/TrustedCertificateFragment.kt` and `ui/ClientCertificateFragment.kt`.

use super::dialogs::{Form, FormController, action, field, info, open_form};
use super::{Screen, Ui};
use crate::certs::{CertInfo, format_cert_date};
use crate::db::{CustomHeader, Subscription, User};
use crate::repository::*;
use crate::strings::{array, array_values, tr, trf};
use crate::util::*;
use crate::{PrefRow, PrefStore};
use slint::ComponentHandle;
use std::rc::Rc;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
pub enum SettingsScreen {
    Main,
    Users,
    CustomHeaders,
    Certificates,
    Subscription(i64),
}

fn cat(title: String) -> PrefRow {
    PrefRow {
        key: "".into(),
        kind: 0,
        title: title.into(),
        enabled: true,
        ..Default::default()
    }
}

fn item(key: &str, title: String, summary: String) -> PrefRow {
    PrefRow {
        key: key.into(),
        kind: 1,
        title: title.into(),
        summary: summary.into(),
        enabled: true,
        ..Default::default()
    }
}

fn switch(key: &str, title: String, summary: String, checked: bool) -> PrefRow {
    PrefRow {
        key: key.into(),
        kind: 2,
        title: title.into(),
        summary: summary.into(),
        checked,
        enabled: true,
        ..Default::default()
    }
}

fn on_off(prefix: &str, enabled: bool) -> String {
    tr(&format!(
        "{prefix}_{}",
        if enabled { "enabled" } else { "disabled" }
    ))
}

pub fn init(ui: &Rc<Ui>) {
    let s = ui.window.global::<PrefStore>();
    let w = ui.weak();
    s.on_back(move || {
        if let Some(ui) = w.upgrade() {
            ui.back();
        }
    });
    let w = ui.weak();
    s.on_clicked(move |key| {
        if let Some(ui) = w.upgrade()
            && let Some(Screen::Settings(screen)) = ui.current()
        {
            clicked(&ui, &screen, &key);
        }
    });
    let w = ui.weak();
    s.on_toggled(move |key, v| {
        if let Some(ui) = w.upgrade()
            && let Some(Screen::Settings(screen)) = ui.current()
        {
            toggled(&ui, &screen, &key, v);
            refresh(&ui, &screen);
        }
    });
}

pub fn show(ui: &Rc<Ui>, screen: SettingsScreen) {
    if screen == SettingsScreen::Main {
        crate::logs::add_scrub_terms_from(&ui.app.repository);
    }
    refresh(ui, &screen);
}

pub fn refresh(ui: &Rc<Ui>, screen: &SettingsScreen) {
    let (title, rows) = match screen {
        SettingsScreen::Main => (tr("settings_title"), main_rows(ui)),
        SettingsScreen::Users => (tr("settings_general_users_title"), user_rows(ui)),
        SettingsScreen::CustomHeaders => (
            tr("settings_advanced_custom_headers_title"),
            header_rows(ui),
        ),
        SettingsScreen::Certificates => (
            tr("settings_advanced_certificates_title"),
            certificate_rows(ui),
        ),
        SettingsScreen::Subscription(id) => match ui.app.repository.get_subscription(*id) {
            Some(s) => (display_name(APP_BASE_URL, &s), subscription_rows(ui, &s)),
            None => {
                ui.back();
                return;
            }
        },
    };
    let store = ui.window.global::<PrefStore>();
    store.set_title(title.into());
    super::set_rows(store.get_rows(), rows, |m| store.set_rows(m));
}

const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ar", "العربية"),
    ("bg", "Български"),
    ("ca", "Català"),
    ("cs", "Čeština"),
    ("da", "Dansk"),
    ("de", "Deutsch"),
    ("el", "Ελληνικά"),
    ("es", "Español"),
    ("et", "Eesti"),
    ("fa", "فارسی"),
    ("fi", "Suomi"),
    ("fr", "Français"),
    ("gl", "Galego"),
    ("hi", "हिन्दी"),
    ("hr", "Hrvatski"),
    ("hu", "Magyar"),
    ("in", "Bahasa Indonesia"),
    ("it", "Italiano"),
    ("iw", "עברית"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("lt", "Lietuvių"),
    ("lv", "Latviešu"),
    ("nb-NO", "Norsk bokmål"),
    ("nl", "Nederlands"),
    ("pl", "Polski"),
    ("pt", "Português"),
    ("pt-BR", "Português (Brasil)"),
    ("ro", "Română"),
    ("ru", "Русский"),
    ("sk", "Slovenčina"),
    ("sl", "Slovenščina"),
    ("sv", "Svenska"),
    ("ta", "தமிழ்"),
    ("th", "ไทย"),
    ("tr", "Türkçe"),
    ("uk", "Українська"),
    ("uz", "Oʻzbekcha"),
    ("vi", "Tiếng Việt"),
    ("zh-CN", "简体中文"),
    ("zh-TW", "繁體中文"),
];

static FLAGS: LazyLock<String> = LazyLock::new(|| {
    use rand::seq::SliceRandom;
    let mut flags = vec![
        "🇧🇬", "🇨🇿", "🇩🇪", "🇪🇸", "🇪🇪", "🇫🇮", "🇫🇷", "🇮🇩", "🇮🇱", "🇮🇳", "🇮🇹", "🇯🇵", "🇰🇷", "🇳🇱", "🇳🇴",
        "🇵🇱", "🇵🇹", "🇧🇷", "🇷🇴", "🇷🇺", "🇸🇪", "🇸🇰", "🇹🇷", "🇹🇼", "🇺🇦", "🇺🇿", "🇻🇳", "🇨🇳",
    ];
    flags.shuffle(&mut rand::rng());
    flags[..3].join(" ")
});

fn languages() -> Vec<(&'static str, &'static str)> {
    let available = crate::strings::available_locales();
    LANGUAGES
        .iter()
        .copied()
        .filter(|(code, _)| *code == "en" || available.contains(code))
        .collect()
}

fn muted_until_value_summary(t: i64) -> String {
    muted_until_summary(t)
}

fn min_priority_summary(p: i32) -> String {
    match p {
        1 => tr("settings_notifications_min_priority_summary_any"),
        5 => tr("settings_notifications_min_priority_summary_max"),
        p => trf(
            "settings_notifications_min_priority_summary_x_or_higher",
            &[&p, &to_priority_string(p)],
        ),
    }
}

fn auto_download_summary(v: i64) -> String {
    match v {
        AUTO_DOWNLOAD_NEVER => tr("settings_notifications_auto_download_summary_never"),
        AUTO_DOWNLOAD_ALWAYS => tr("settings_notifications_auto_download_summary_always"),
        v => trf(
            "settings_notifications_auto_download_summary_smaller_than_x",
            &[&format_bytes(v, 0)],
        ),
    }
}

fn auto_delete_summary(v: i64) -> String {
    let key = match v {
        0 => "never",
        86400 => "one_day",
        259200 => "three_days",
        604800 => "one_week",
        7776000 => "three_months",
        _ => "one_month",
    };
    tr(&format!("settings_notifications_auto_delete_summary_{key}"))
}

fn connection_alert_summary(v: i64) -> String {
    let key = match v {
        300 => "five_minutes",
        900 => "fifteen_minutes",
        3600 => "one_hour",
        10800 => "three_hours",
        43200 => "twelve_hours",
        _ => "never",
    };
    tr(&format!("settings_advanced_connection_alert_summary_{key}"))
}

fn main_rows(ui: &Ui) -> Vec<PrefRow> {
    let repo = &ui.app.repository;
    let mut rows = vec![
        cat(tr("settings_notifications_header")),
        item(
            "MutedUntil",
            tr("settings_notifications_muted_until_title"),
            muted_until_value_summary(repo.get_global_muted_until()),
        ),
        item(
            "MinPriority",
            tr("settings_notifications_min_priority_title"),
            min_priority_summary(repo.get_min_priority()),
        ),
        item(
            "AutoDownload",
            tr("settings_notifications_auto_download_title"),
            auto_download_summary(repo.get_auto_download_max_size()),
        ),
        item(
            "AutoDelete",
            tr("settings_notifications_auto_delete_title"),
            auto_delete_summary(repo.get_auto_delete_seconds()),
        ),
        switch(
            "InsistentMaxPriority",
            tr("settings_notifications_insistent_max_priority_title"),
            on_off(
                "settings_notifications_insistent_max_priority_summary",
                repo.get_insistent_max_priority_enabled(),
            ),
            repo.get_insistent_max_priority_enabled(),
        ),
        item(
            "ChannelPrefs",
            tr("settings_desktop_notification_settings_title"),
            tr("settings_desktop_notification_settings_summary"),
        ),
        cat(tr("settings_general_header")),
        item(
            "DefaultBaseURL",
            tr("settings_general_default_base_url_title"),
            repo.get_default_base_url().unwrap_or_else(|| {
                trf(
                    "settings_general_default_base_url_default_summary",
                    &[&APP_BASE_URL],
                )
            }),
        ),
        item(
            "ManageUsers",
            tr("settings_general_users_title"),
            tr("settings_general_users_summary"),
        ),
        item(
            "Language",
            format!("{} {}", tr("settings_general_language_title"), *FLAGS),
            {
                let lang = repo.get_language();
                if lang.is_empty() {
                    tr("settings_general_language_summary_system")
                } else {
                    languages()
                        .iter()
                        .find(|(c, _)| *c == lang)
                        .map(|(_, n)| n.to_string())
                        .unwrap_or(lang)
                }
            },
        ),
        cat(tr("settings_appearance_header")),
        item(
            "DarkMode",
            tr("settings_general_dark_mode_title"),
            match repo.get_dark_mode() {
                DARK_MODE_LIGHT => tr("settings_general_dark_mode_summary_light"),
                DARK_MODE_DARK => tr("settings_general_dark_mode_summary_dark"),
                _ => tr("settings_general_dark_mode_summary_system"),
            },
        ),
        switch(
            "MessageBarEnabled",
            tr("settings_general_message_bar_title"),
            on_off(
                "settings_general_message_bar_summary",
                repo.get_message_bar_enabled(),
            ),
            repo.get_message_bar_enabled(),
        ),
        cat(tr("settings_desktop_header")),
        switch(
            "CloseToTray",
            tr("settings_desktop_close_to_tray_title"),
            on_off(
                "settings_desktop_close_to_tray_summary",
                repo.get_close_to_tray(),
            ),
            repo.get_close_to_tray(),
        ),
        switch(
            "Autostart",
            tr("settings_desktop_autostart_title"),
            on_off(
                "settings_desktop_autostart_summary",
                crate::autostart::is_enabled(),
            ),
            crate::autostart::is_enabled(),
        ),
        switch(
            "StartMinimized",
            tr("settings_desktop_start_minimized_title"),
            on_off(
                "settings_desktop_start_minimized_summary",
                repo.get_start_minimized(),
            ),
            repo.get_start_minimized(),
        ),
        cat(tr("settings_backup_restore_header")),
        item(
            "Backup",
            tr("settings_backup_restore_backup_title"),
            tr("settings_backup_restore_backup_summary"),
        ),
        item(
            "Restore",
            tr("settings_backup_restore_restore_title"),
            tr("settings_backup_restore_restore_summary"),
        ),
        cat(tr("settings_advanced_header")),
        item(
            "ConnectionAlert",
            tr("settings_advanced_connection_alert_title"),
            connection_alert_summary(repo.get_connection_alert_seconds()),
        ),
        item(
            "ConnectionProtocol",
            tr("settings_advanced_connection_protocol_title"),
            if repo.get_connection_protocol() == CONNECTION_PROTOCOL_WS {
                tr("settings_advanced_connection_protocol_summary_ws")
            } else {
                tr("settings_advanced_connection_protocol_summary_jsonhttp")
            },
        ),
        item(
            "CustomHeaders",
            tr("settings_advanced_custom_headers_title"),
            tr("settings_advanced_custom_headers_summary"),
        ),
        item(
            "ManageCertificates",
            tr("settings_advanced_certificates_title"),
            tr("settings_advanced_certificates_summary"),
        ),
        switch(
            "BroadcastEnabled",
            tr("settings_advanced_broadcast_title"),
            if repo.get_broadcast_enabled() {
                tr("settings_advanced_broadcast_summary_enabled_linux")
            } else {
                tr("settings_advanced_broadcast_summary_disabled_linux")
            },
            repo.get_broadcast_enabled(),
        ),
        switch(
            "UnifiedPushEnabled",
            tr("settings_advanced_unifiedpush_title"),
            if repo.get_unified_push_enabled() {
                tr("settings_advanced_unifiedpush_summary_enabled_linux")
            } else {
                tr("settings_advanced_unifiedpush_summary_disabled_linux")
            },
            repo.get_unified_push_enabled(),
        ),
        switch(
            "RecordLogs",
            tr("settings_advanced_record_logs_title"),
            on_off(
                "settings_advanced_record_logs_summary",
                crate::logs::get_record(),
            ),
            crate::logs::get_record(),
        ),
    ];
    if crate::logs::get_record() {
        rows.push(item(
            "ExportLogs",
            tr("settings_advanced_export_logs_title"),
            tr("settings_advanced_export_logs_summary"),
        ));
        rows.push(item(
            "ClearLogs",
            tr("settings_advanced_clear_logs_title"),
            tr("settings_advanced_clear_logs_summary"),
        ));
    }
    rows.push(cat(tr("settings_about_header")));
    rows.push(item(
        "Version",
        tr("settings_about_version_title"),
        trf(
            "settings_about_version_format",
            &[&VERSION, &"ntfy-desktop-rs"],
        ),
    ));
    rows
}

fn list_pref(
    ui: &Rc<Ui>,
    title_key: &str,
    entries_key: &str,
    values_key: &str,
    current: String,
    f: impl FnOnce(&Rc<Ui>, String) + 'static,
) {
    let entries = array(entries_key);
    let values = array_values(values_key);
    let selected = values.iter().position(|v| *v == current);
    ui.choose(&tr(title_key), entries, selected, move |ui, i| {
        if let Some(v) = values.get(i) {
            f(ui, v.clone());
        }
        if let Some(Screen::Settings(s)) = ui.current() {
            refresh(ui, &s);
        }
    });
}

fn clicked(ui: &Rc<Ui>, screen: &SettingsScreen, key: &str) {
    match screen {
        SettingsScreen::Main => clicked_main(ui, key),
        SettingsScreen::Users => match key {
            "add" => open_form(ui, Box::new(UserForm::new(ui, None))),
            k => {
                if let Some(u) = ui.app.repository.get_user(k) {
                    open_form(ui, Box::new(UserForm::new(ui, Some(u))));
                }
            }
        },
        SettingsScreen::CustomHeaders => match key {
            "add" => open_form(ui, Box::new(HeaderForm::new(None))),
            k => {
                if let Some((base, name)) = k.split_once('\n')
                    && let Some(h) = ui
                        .app
                        .repository
                        .get_custom_headers_for(base)
                        .into_iter()
                        .find(|h| h.name == name)
                {
                    open_form(ui, Box::new(HeaderForm::new(Some(h))));
                }
            }
        },
        SettingsScreen::Certificates => clicked_certificates(ui, key),
        SettingsScreen::Subscription(id) => clicked_subscription(ui, *id, key),
    }
}

fn clicked_main(ui: &Rc<Ui>, key: &str) {
    let repo = ui.app.repository.clone();
    match key {
        "MutedUntil" => list_pref(
            ui,
            "settings_notifications_muted_until_title",
            "settings_notifications_muted_until_entries",
            "settings_notifications_muted_until_values",
            repo.get_global_muted_until().to_string(),
            |ui, v| {
                let t = muted_until_from_choice(v.parse().unwrap_or(0));
                ui.app.repository.set_global_muted_until(t);
            },
        ),
        "MinPriority" => list_pref(
            ui,
            "settings_notifications_min_priority_title",
            "settings_notifications_min_priority_entries",
            "settings_notifications_min_priority_values",
            repo.get_min_priority().to_string(),
            |ui, v| ui.app.repository.set_min_priority(v.parse().unwrap_or(1)),
        ),
        "AutoDownload" => list_pref(
            ui,
            "settings_notifications_auto_download_title",
            "settings_notifications_auto_download_entries",
            "settings_notifications_auto_download_values",
            repo.get_auto_download_max_size().to_string(),
            |ui, v| {
                ui.app
                    .repository
                    .set_auto_download_max_size(v.parse().unwrap_or(AUTO_DOWNLOAD_DEFAULT))
            },
        ),
        "AutoDelete" => list_pref(
            ui,
            "settings_notifications_auto_delete_title",
            "settings_notifications_auto_delete_entries",
            "settings_notifications_auto_delete_values",
            repo.get_auto_delete_seconds().to_string(),
            |ui, v| {
                ui.app
                    .repository
                    .set_auto_delete_seconds(v.parse().unwrap_or(AUTO_DELETE_DEFAULT_SECONDS))
            },
        ),
        "ChannelPrefs" => crate::autostart::open_notification_settings(),
        "DefaultBaseURL" => open_form(
            ui,
            Box::new(DefaultServerForm {
                url: repo.get_default_base_url().unwrap_or_default(),
            }),
        ),
        "ManageUsers" => ui.navigate(Screen::Settings(SettingsScreen::Users)),
        "Language" => {
            let langs = languages();
            let mut entries = vec![tr("settings_general_language_system_default")];
            entries.extend(langs.iter().map(|(_, n)| n.to_string()));
            let current = repo.get_language();
            let selected = if current.is_empty() {
                Some(0)
            } else {
                langs.iter().position(|(c, _)| *c == current).map(|i| i + 1)
            };
            ui.choose(
                &tr("settings_general_language_title"),
                entries,
                selected,
                move |ui, i| {
                    let tag = if i == 0 {
                        String::new()
                    } else {
                        langs
                            .get(i - 1)
                            .map(|(c, _)| c.to_string())
                            .unwrap_or_default()
                    };
                    ui.app.repository.set_language(&tag);
                    ui.apply_language();
                },
            );
        }
        "DarkMode" => list_pref(
            ui,
            "settings_general_dark_mode_title",
            "settings_general_dark_mode_entries",
            "settings_general_dark_mode_values",
            repo.get_dark_mode().to_string(),
            |ui, v| {
                ui.app
                    .repository
                    .set_dark_mode(v.parse().unwrap_or(DARK_MODE_SYSTEM));
                ui.apply_theme();
            },
        ),
        "Backup" => {
            let entries = array("settings_backup_restore_backup_entries");
            ui.choose(
                &tr("settings_backup_restore_backup_title"),
                entries,
                None,
                |ui, i| {
                    let kind = match i {
                        0 => crate::backup::BackupKind::Everything,
                        1 => crate::backup::BackupKind::EverythingNoUsers,
                        _ => crate::backup::BackupKind::SettingsOnly,
                    };
                    let repo = ui.app.repository.clone();
                    ui.run(
                        async move {
                            let path = super::save_file(
                                tr("settings_backup_restore_backup_title"),
                                kind.file_name(),
                            )
                            .await?;
                            Some(
                                crate::backup::create_backup(&repo, kind)
                                    .and_then(|json| Ok(std::fs::write(path, json)?)),
                            )
                        },
                        |ui, r| match r {
                            Some(Ok(())) => {
                                ui.toast(tr("settings_backup_restore_backup_successful"))
                            }
                            Some(Err(e)) => ui.toast(trf(
                                "settings_backup_restore_backup_failed",
                                &[&e.to_string()],
                            )),
                            None => {}
                        },
                    );
                },
            );
        }
        "Restore" => {
            let repo = ui.app.repository.clone();
            ui.run(
                async move {
                    let path = super::pick_file(
                        tr("settings_backup_restore_restore_title"),
                        vec![
                            (
                                tr("settings_backup_restore_file_filter"),
                                vec!["json".into()],
                            ),
                            (tr("file_dialog_all_files"), vec!["*".into()]),
                        ],
                    )
                    .await?;
                    Some(
                        std::fs::read_to_string(path)
                            .map_err(anyhow::Error::from)
                            .and_then(|s| crate::backup::restore(&repo, &s)),
                    )
                },
                |ui, r| match r {
                    Some(Ok(())) => {
                        ui.toast(tr("settings_backup_restore_restore_successful"));
                        ui.apply_theme();
                        ui.refresh();
                    }
                    Some(Err(e)) => ui.toast(trf(
                        "settings_backup_restore_restore_failed",
                        &[&e.to_string()],
                    )),
                    None => {}
                },
            );
        }
        "ConnectionAlert" => list_pref(
            ui,
            "settings_advanced_connection_alert_title",
            "settings_advanced_connection_alert_entries",
            "settings_advanced_connection_alert_values",
            repo.get_connection_alert_seconds().to_string(),
            |ui, v| {
                ui.app
                    .repository
                    .set_connection_alert_seconds(v.parse().unwrap_or(0))
            },
        ),
        "ConnectionProtocol" => list_pref(
            ui,
            "settings_advanced_connection_protocol_title",
            "settings_advanced_connection_protocol_entries",
            "settings_advanced_connection_protocol_values",
            repo.get_connection_protocol(),
            |ui, v| ui.app.repository.set_connection_protocol(&v),
        ),
        "CustomHeaders" => ui.navigate(Screen::Settings(SettingsScreen::CustomHeaders)),
        "ManageCertificates" => ui.navigate(Screen::Settings(SettingsScreen::Certificates)),
        "ExportLogs" => {
            let entries = array("settings_advanced_export_logs_entries");
            let values = array_values("settings_advanced_export_logs_values");
            ui.choose(
                &tr("settings_advanced_export_logs_title"),
                entries,
                None,
                move |ui, i| {
                    let v = values.get(i).cloned().unwrap_or_default();
                    export_logs(ui, &v);
                },
            );
        }
        "ClearLogs" => {
            crate::logs::delete_all();
            ui.toast(tr("settings_advanced_clear_logs_deleted_toast"));
        }
        "Version" => {
            let v = trf(
                "settings_about_version_format",
                &[&VERSION, &"ntfy-desktop-rs"],
            );
            super::copy_to_clipboard(&v);
            ui.toast(tr("common_copied_to_clipboard"));
        }
        _ => {}
    }
}

fn export_logs(ui: &Rc<Ui>, kind: &str) {
    let scrubbed = kind.ends_with("scrubbed");
    crate::logs::add_scrub_terms_from(&ui.app.repository);
    let text = crate::logs::get_formatted(&ui.app.repository, scrubbed);
    let show_scrub_dialog = |ui: &Rc<Ui>, title: String| {
        let terms = crate::logs::get_scrub_terms();
        let message = if terms.is_empty() {
            tr("settings_advanced_export_logs_scrub_dialog_empty")
        } else {
            let lines = terms
                .iter()
                .map(|(a, b)| format!("{a} -> {b}"))
                .collect::<Vec<_>>()
                .join("\n");
            trf("settings_advanced_export_logs_scrub_dialog_text", &[&lines])
        };
        ui.alert(
            &title,
            &message,
            &tr("settings_advanced_export_logs_scrub_dialog_button_ok"),
            "",
            false,
            |_, _| {},
        );
    };
    if kind.starts_with("copy") {
        super::copy_to_clipboard(&text);
        if scrubbed {
            show_scrub_dialog(ui, tr("settings_advanced_export_logs_copied_logs"));
        } else {
            ui.toast(tr("settings_advanced_export_logs_copied_logs"));
        }
        return;
    }
    if text.len() > 100 * 1024 {
        ui.toast(tr("settings_advanced_export_logs_uploading"));
    }
    let repo = ui.app.repository.clone();
    ui.run(
        async move {
            let client = crate::http::long_call_client(&repo, "https://nopaste.net");
            let response = client
                .put("https://nopaste.net/?f=json")
                .body(text)
                .send()
                .await?;
            if !response.status().is_success() {
                anyhow::bail!("Unexpected response {}", response.status().as_u16());
            }
            let body = response.text().await?;
            if body.trim().is_empty() {
                anyhow::bail!("Return body is empty");
            }
            #[derive(serde::Deserialize)]
            struct R {
                url: String,
            }
            Ok(serde_json::from_str::<R>(&body)?.url)
        },
        move |ui, r: anyhow::Result<String>| match r {
            Ok(url) => {
                super::copy_to_clipboard(&url);
                if scrubbed {
                    show_scrub_dialog(ui, tr("settings_advanced_export_logs_copied_url"));
                } else {
                    ui.toast(tr("settings_advanced_export_logs_copied_url"));
                }
            }
            Err(e) => ui.toast(trf(
                "settings_advanced_export_logs_error_uploading",
                &[&e.to_string()],
            )),
        },
    );
}

fn toggled(ui: &Rc<Ui>, screen: &SettingsScreen, key: &str, v: bool) {
    let repo = &ui.app.repository;
    if let SettingsScreen::Subscription(id) = screen {
        let Some(s) = repo.get_subscription(*id) else {
            return;
        };
        match key {
            "SubscriptionInstant" => {
                let _ = repo.update_subscription(&Subscription { instant: v, ..s });
            }
            "SubscriptionDedicatedChannels" => {
                let _ = repo.update_subscription(&Subscription {
                    dedicated_channels: v,
                    ..s
                });
            }
            _ => {}
        }
        return;
    }
    match key {
        "InsistentMaxPriority" => repo.set_insistent_max_priority_enabled(v),
        "MessageBarEnabled" => repo.set_message_bar_enabled(v),
        "CloseToTray" => repo.set_close_to_tray(v),
        "StartMinimized" => repo.set_start_minimized(v),
        "Autostart" => {
            if let Err(e) = crate::autostart::set_enabled(v) {
                ui.toast(e.to_string());
            }
            repo.set_autostart(v);
        }
        "BroadcastEnabled" => repo.set_broadcast_enabled(v),
        "UnifiedPushEnabled" => repo.set_unified_push_enabled(v),
        "RecordLogs" => {
            crate::logs::add_scrub_terms_from(repo);
            repo.set_record_logs_enabled(v);
            crate::logs::set_record(v);
        }
        _ => {}
    }
}

// Subscription settings (DetailSettingsActivity)

fn subscription_rows(ui: &Ui, s: &Subscription) -> Vec<PrefRow> {
    let repo = &ui.app.repository;
    let mut rows = Vec::new();
    let global_suffix = |use_global: bool, text: String| {
        if use_global {
            format!("{text} ({})", tr("detail_settings_global_setting_suffix"))
        } else {
            text
        }
    };
    if s.up_app_id.is_none() {
        rows.push(cat(tr("settings_notifications_header")));
        rows.push(item(
            "SubscriptionMutedUntil",
            tr("settings_notifications_muted_until_title"),
            muted_until_summary(s.muted_until),
        ));
        let use_global = s.min_priority == MIN_PRIORITY_USE_GLOBAL;
        let p = if use_global {
            repo.get_min_priority()
        } else {
            s.min_priority
        };
        rows.push(item(
            "SubscriptionMinPriority",
            tr("settings_notifications_min_priority_title"),
            global_suffix(use_global, min_priority_summary(p)),
        ));
        let use_global = s.auto_delete == AUTO_DELETE_USE_GLOBAL;
        let d = if use_global {
            repo.get_auto_delete_seconds()
        } else {
            s.auto_delete
        };
        rows.push(item(
            "SubscriptionAutoDelete",
            tr("settings_notifications_auto_delete_title"),
            global_suffix(use_global, auto_delete_summary(d)),
        ));
        let use_global = s.insistent == INSISTENT_MAX_PRIORITY_USE_GLOBAL;
        let enabled = if use_global {
            repo.get_insistent_max_priority_enabled()
        } else {
            s.insistent == INSISTENT_MAX_PRIORITY_ENABLED
        };
        rows.push(item(
            "SubscriptionInsistentMaxPriority",
            tr("settings_notifications_insistent_max_priority_title"),
            global_suffix(
                use_global,
                on_off(
                    "settings_notifications_insistent_max_priority_summary",
                    enabled,
                ),
            ),
        ));
        rows.push(cat(tr("detail_settings_appearance_header")));
        let icon = s.icon.as_deref().and_then(|u| super::cached_image(u, 96));
        match icon {
            Some(img) => rows.push(PrefRow {
                icon: img,
                has_icon: true,
                ..item(
                    "SubscriptionIconRemove",
                    tr("detail_settings_appearance_icon_remove_title"),
                    tr("detail_settings_appearance_icon_remove_summary"),
                )
            }),
            None => rows.push(item(
                "SubscriptionIconSet",
                tr("detail_settings_appearance_icon_set_title"),
                tr("detail_settings_appearance_icon_set_summary"),
            )),
        }
    } else {
        rows.push(cat(tr("detail_settings_appearance_header")));
    }
    rows.push(item(
        "SubscriptionDisplayName",
        tr("detail_settings_appearance_display_name_title"),
        s.display_name.clone().unwrap_or_else(|| {
            trf(
                "detail_settings_appearance_display_name_default_summary",
                &[&display_name(APP_BASE_URL, s)],
            )
        }),
    ));
    rows.push(cat(tr("detail_settings_about_header")));
    rows.push(item(
        "SubscriptionTopicURL",
        tr("detail_settings_about_topic_url_title"),
        topic_short_url(&s.base_url, &s.topic),
    ));
    rows
}

fn clicked_subscription(ui: &Rc<Ui>, id: i64, key: &str) {
    let repo = ui.app.repository.clone();
    let Some(s) = repo.get_subscription(id) else {
        return;
    };
    let save = move |ui: &Rc<Ui>, f: &dyn Fn(Subscription) -> Subscription| {
        if let Some(s) = ui.app.repository.get_subscription(id) {
            let _ = ui.app.repository.update_subscription(&f(s));
        }
    };
    match key {
        "SubscriptionMutedUntil" => list_pref(
            ui,
            "settings_notifications_muted_until_title",
            "settings_notifications_muted_until_entries",
            "settings_notifications_muted_until_values",
            s.muted_until.to_string(),
            move |ui, v| {
                let t = muted_until_from_choice(v.parse().unwrap_or(0));
                save(ui, &|s| Subscription {
                    muted_until: t,
                    ..s
                });
            },
        ),
        "SubscriptionMinPriority" => list_pref(
            ui,
            "settings_notifications_min_priority_title",
            "detail_settings_notifications_min_priority_entries",
            "detail_settings_notifications_min_priority_values",
            s.min_priority.to_string(),
            move |ui, v| {
                let p = v.parse().unwrap_or(0);
                save(ui, &|s| Subscription {
                    min_priority: p,
                    ..s
                });
            },
        ),
        "SubscriptionAutoDelete" => list_pref(
            ui,
            "settings_notifications_auto_delete_title",
            "detail_settings_notifications_auto_delete_entries",
            "detail_settings_notifications_auto_delete_values",
            s.auto_delete.to_string(),
            move |ui, v| {
                let d = v.parse().unwrap_or(-1);
                save(ui, &|s| Subscription {
                    auto_delete: d,
                    ..s
                });
            },
        ),
        "SubscriptionInsistentMaxPriority" => list_pref(
            ui,
            "settings_notifications_insistent_max_priority_title",
            "detail_settings_notifications_insistent_max_priority_entries",
            "detail_settings_notifications_insistent_max_priority_values",
            s.insistent.to_string(),
            move |ui, v| {
                let i = v.parse().unwrap_or(-1);
                save(ui, &|s| Subscription { insistent: i, ..s });
            },
        ),
        "SubscriptionIconSet" => {
            let dir = ui.app.paths.subscription_icons_dir();
            ui.run(
                async move {
                    let path = super::pick_file(
                        tr("detail_settings_icon_choose_title"),
                        vec![(
                            tr("file_dialog_images"),
                            vec![
                                "png".into(),
                                "jpg".into(),
                                "jpeg".into(),
                                "gif".into(),
                                "webp".into(),
                            ],
                        )],
                    )
                    .await?;
                    Some(save_subscription_icon(&path, &dir, id))
                },
                move |ui, r| match r {
                    Some(Ok(uri)) => {
                        super::IMAGES.with(|c| c.invalidate(&uri));
                        ui.app.repository.update_subscription_icon(id, Some(&uri));
                    }
                    Some(Err(e)) => ui.toast(trf(
                        "detail_settings_appearance_icon_error_saving",
                        &[&e.to_string()],
                    )),
                    None => {}
                },
            );
        }
        "SubscriptionIconRemove" => {
            if let Some(uri) = &s.icon {
                if let Some(p) = path_from_uri(uri) {
                    let _ = std::fs::remove_file(p);
                }
                super::IMAGES.with(|c| c.invalidate(uri));
            }
            repo.update_subscription_icon(id, None);
        }
        "SubscriptionDisplayName" => open_form(
            ui,
            Box::new(DisplayNameForm {
                id,
                name: s.display_name.clone().unwrap_or_default(),
            }),
        ),
        "SubscriptionTopicURL" => {
            super::copy_to_clipboard(&topic_short_url(&s.base_url, &s.topic));
            ui.toast(tr("common_copied_to_clipboard"));
        }
        _ => {}
    }
}

fn save_subscription_icon(
    path: &std::path::Path,
    dir: &std::path::Path,
    id: i64,
) -> anyhow::Result<String> {
    const MAX_SIZE: u64 = 4 * 1024 * 1024;
    const MAX_DIM: u32 = 2048;
    let mime = mime_guess::from_path(path).first().map(|m| m.to_string());
    if !supported_image(mime.as_deref()) {
        anyhow::bail!("unknown image type or not supported");
    }
    if std::fs::metadata(path)?.len() > MAX_SIZE {
        anyhow::bail!("image too large, max supported is 4MB");
    }
    let (w, h) = image::image_dimensions(path)?;
    if w > MAX_DIM || h > MAX_DIM {
        anyhow::bail!("image exceeds max dimensions of 2048x2048");
    }
    std::fs::create_dir_all(dir)?;
    let target = dir.join(id.to_string());
    std::fs::copy(path, &target)?;
    Ok(file_uri(&target))
}

struct DisplayNameForm {
    id: i64,
    name: String,
}

impl FormController for DisplayNameForm {
    fn render(&self, ui: &Rc<Ui>) -> Form {
        let s = ui
            .app
            .repository
            .get_subscription(self.id)
            .unwrap_or_default();
        Form {
            title: tr("detail_settings_appearance_display_name_title"),
            description: trf(
                "detail_settings_appearance_display_name_message",
                &[&topic_short_url(&s.base_url, &s.topic)],
            ),
            fields: vec![field(
                "name",
                tr("detail_settings_appearance_display_name_title"),
                &self.name,
            )],
            actions: vec![action("save", tr("common_button_save"), true, true)],
            ..Default::default()
        }
    }
    fn edited(&mut self, _: &Rc<Ui>, _: &str, value: &str) {
        self.name = value.to_string();
    }
    fn action(&mut self, ui: &Rc<Ui>, _: &str) -> bool {
        let name = self.name.trim();
        if let Some(s) = ui.app.repository.get_subscription(self.id) {
            let _ = ui.app.repository.update_subscription(&Subscription {
                display_name: if name.is_empty() {
                    None
                } else {
                    Some(name.to_string())
                },
                ..s
            });
        }
        true
    }
}

// Users

fn user_rows(ui: &Ui) -> Vec<PrefRow> {
    let repo = &ui.app.repository;
    let users = repo.get_users();
    let subs = repo.get_subscriptions();
    let mut rows = Vec::new();
    let mut base_urls: Vec<String> = Vec::new();
    for u in &users {
        if !base_urls.contains(&u.base_url) {
            base_urls.push(u.base_url.clone());
        }
    }
    for base in &base_urls {
        rows.push(cat(short_url(base)));
        for u in users.iter().filter(|u| &u.base_url == base) {
            let topics: Vec<String> = subs
                .iter()
                .filter(|s| &s.base_url == base)
                .map(|s| s.topic.clone())
                .collect();
            let summary = match topics.len() {
                0 => tr("settings_general_users_prefs_user_not_used"),
                1 => trf(
                    "settings_general_users_prefs_user_used_by_one",
                    &[&topics[0]],
                ),
                _ => trf(
                    "settings_general_users_prefs_user_used_by_many",
                    &[&topics.join(", ")],
                ),
            };
            rows.push(item(&u.base_url, u.username.clone(), summary));
        }
    }
    rows.push(cat(tr("settings_general_users_prefs_user_add")));
    rows.push(item(
        "add",
        tr("settings_general_users_prefs_user_add_title"),
        tr("settings_general_users_prefs_user_add_summary"),
    ));
    rows
}

struct UserForm {
    existing: Option<User>,
    base_url: String,
    username: String,
    password: String,
    used_base_urls: Vec<String>,
}

impl UserForm {
    fn new(ui: &Ui, existing: Option<User>) -> Self {
        Self {
            base_url: String::new(),
            username: existing
                .as_ref()
                .map(|u| u.username.clone())
                .unwrap_or_default(),
            password: String::new(),
            used_base_urls: ui
                .app
                .repository
                .get_users()
                .into_iter()
                .map(|u| u.base_url)
                .collect(),
            existing,
        }
    }
}

impl FormController for UserForm {
    fn render(&self, ui: &Rc<Ui>) -> Form {
        let editing = self.existing.is_some();
        let has_auth_header = ui
            .app
            .repository
            .get_custom_headers_for(&self.base_url)
            .iter()
            .any(|h| h.name.eq_ignore_ascii_case("authorization"));
        let valid = if editing {
            !self.username.is_empty()
        } else {
            valid_url(&self.base_url)
                && !self.used_base_urls.contains(&self.base_url)
                && !has_auth_header
                && !self.username.is_empty()
                && !self.password.is_empty()
        };
        let mut fields = Vec::new();
        if !editing {
            let mut f = field("base_url", tr("common_service_url"), &self.base_url);
            f.placeholder = tr("common_service_url_placeholder").into();
            if has_auth_header {
                f.error = tr("user_dialog_base_url_error_authorization_header_exists").into();
            }
            fields.push(f);
        }
        fields.push(field(
            "username",
            tr("user_dialog_username_hint"),
            &self.username,
        ));
        let mut p = field(
            "password",
            tr(if editing {
                "user_dialog_password_hint_edit"
            } else {
                "user_dialog_password_hint_add"
            }),
            &self.password,
        );
        p.password = true;
        fields.push(p);
        Form {
            title: tr(if editing {
                "user_dialog_title_edit"
            } else {
                "user_dialog_title_add"
            }),
            description: tr(if editing {
                "user_dialog_description_edit"
            } else {
                "user_dialog_description_add"
            }),
            fields,
            actions: vec![action(
                "save",
                tr(if editing {
                    "common_button_save"
                } else {
                    "user_dialog_button_add"
                }),
                true,
                valid,
            )],
            overflow: if editing {
                vec![action(
                    "delete",
                    tr("user_dialog_button_delete"),
                    true,
                    true,
                )]
            } else {
                vec![]
            },
            ..Default::default()
        }
    }
    fn edited(&mut self, _: &Rc<Ui>, key: &str, value: &str) {
        match key {
            "base_url" => self.base_url = value.to_string(),
            "username" => self.username = value.to_string(),
            "password" => self.password = value.to_string(),
            _ => {}
        }
    }
    fn action(&mut self, ui: &Rc<Ui>, id: &str) -> bool {
        let repo = &ui.app.repository;
        match (id, &self.existing) {
            ("delete", Some(u)) => repo.delete_user(&u.base_url),
            ("save", Some(u)) => {
                let password = if self.password.is_empty() {
                    u.password.clone()
                } else {
                    self.password.clone()
                };
                let _ = repo.update_user(&User {
                    base_url: u.base_url.clone(),
                    username: self.username.clone(),
                    password,
                });
            }
            ("save", None) => {
                let _ = repo.add_user(&User {
                    base_url: self.base_url.clone(),
                    username: self.username.clone(),
                    password: self.password.clone(),
                });
            }
            _ => return false,
        }
        true
    }
}

// Custom headers

fn header_rows(ui: &Ui) -> Vec<PrefRow> {
    let headers = ui.app.repository.get_custom_headers();
    let mut rows = Vec::new();
    let mut last = String::new();
    for h in &headers {
        if h.base_url != last {
            rows.push(cat(short_url(&h.base_url)));
            last = h.base_url.clone();
        }
        rows.push(item(
            &format!("{}\n{}", h.base_url, h.name),
            h.name.clone(),
            "••••••••".into(),
        ));
    }
    rows.push(cat(tr("settings_advanced_custom_headers_prefs_header_add")));
    rows.push(item(
        "add",
        tr("settings_advanced_custom_headers_prefs_header_add_title"),
        tr("settings_advanced_custom_headers_prefs_header_add_summary"),
    ));
    rows
}

struct HeaderForm {
    existing: Option<CustomHeader>,
    base_url: String,
    name: String,
    value: String,
}

impl HeaderForm {
    fn new(existing: Option<CustomHeader>) -> Self {
        Self {
            base_url: existing
                .as_ref()
                .map(|h| h.base_url.clone())
                .unwrap_or_default(),
            name: existing
                .as_ref()
                .map(|h| h.name.clone())
                .unwrap_or_default(),
            value: existing
                .as_ref()
                .map(|h| h.value.clone())
                .unwrap_or_default(),
            existing,
        }
    }

    fn name_error(&self, ui: &Ui) -> String {
        static RE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r"^[A-Za-z0-9][A-Za-z0-9\-]*[A-Za-z0-9]$|^[A-Za-z0-9]$").unwrap()
        });
        let name = self.name.trim();
        if name.is_empty() {
            return String::new();
        }
        if !RE.is_match(name) {
            return tr("custom_headers_dialog_error_invalid_name");
        }
        let lower = name.to_lowercase();
        if [
            "user-agent",
            "host",
            "connection",
            "upgrade",
            "accept-encoding",
        ]
        .contains(&lower.as_str())
            || lower.starts_with("sec-websocket-")
        {
            return tr("custom_headers_dialog_error_reserved_name");
        }
        let target = &self.base_url;
        if valid_url(target) {
            let duplicate = ui
                .app
                .repository
                .get_custom_headers_for(target)
                .iter()
                .any(|h| {
                    h.name.eq_ignore_ascii_case(name)
                        && !self
                            .existing
                            .as_ref()
                            .is_some_and(|e| e.base_url == h.base_url && e.name == h.name)
                });
            if duplicate {
                return tr("custom_headers_dialog_error_duplicate");
            }
            if lower == "authorization" && ui.app.repository.get_user(target).is_some() {
                return tr("custom_headers_dialog_error_user_exists");
            }
        }
        String::new()
    }
}

impl FormController for HeaderForm {
    fn render(&self, ui: &Rc<Ui>) -> Form {
        let editing = self.existing.is_some();
        let error = self.name_error(ui);
        let valid = (editing || valid_url(&self.base_url))
            && !self.name.trim().is_empty()
            && !self.value.trim().is_empty()
            && error.is_empty();
        let mut fields = Vec::new();
        if !editing {
            let mut f = field("base_url", tr("common_service_url"), &self.base_url);
            f.placeholder = tr("common_service_url_placeholder").into();
            fields.push(f);
        }
        let mut n = field("name", tr("custom_headers_dialog_name_hint"), &self.name);
        n.error = error.into();
        fields.push(n);
        fields.push(field(
            "value",
            tr("custom_headers_dialog_value_hint"),
            &self.value,
        ));
        Form {
            title: tr(if editing {
                "custom_headers_dialog_title_edit"
            } else {
                "custom_headers_dialog_title_add"
            }),
            description: tr(if editing {
                "custom_headers_dialog_description_edit"
            } else {
                "custom_headers_dialog_description_add"
            }),
            fields,
            actions: vec![action(
                "save",
                tr(if editing {
                    "common_button_save"
                } else {
                    "common_button_add"
                }),
                true,
                valid,
            )],
            overflow: if editing {
                vec![action("delete", tr("common_button_delete"), true, true)]
            } else {
                vec![]
            },
            ..Default::default()
        }
    }
    fn edited(&mut self, _: &Rc<Ui>, key: &str, value: &str) {
        match key {
            "base_url" => self.base_url = value.to_string(),
            "name" => self.name = value.to_string(),
            "value" => self.value = value.to_string(),
            _ => {}
        }
    }
    fn action(&mut self, ui: &Rc<Ui>, id: &str) -> bool {
        let repo = &ui.app.repository;
        let new = CustomHeader {
            base_url: self.base_url.clone(),
            name: self.name.trim().to_string(),
            value: self.value.trim().to_string(),
        };
        match (id, &self.existing) {
            ("delete", Some(h)) => repo.delete_custom_header(h),
            ("save", Some(h)) => {
                let _ = repo.update_custom_header(h, &new);
            }
            ("save", None) => {
                let _ = repo.add_custom_header(&new);
            }
            _ => return false,
        }
        true
    }
}

// Default server

struct DefaultServerForm {
    url: String,
}

impl FormController for DefaultServerForm {
    fn render(&self, ui: &Rc<Ui>) -> Form {
        let error = if !self.url.is_empty() && !valid_base_url(&self.url) {
            tr("default_server_dialog_url_error_invalid")
        } else {
            String::new()
        };
        let mut f = field("url", tr("common_service_url"), &self.url);
        f.placeholder = tr("common_service_url_placeholder").into();
        f.error = error.clone().into();
        let has_current = ui.app.repository.get_default_base_url().is_some();
        Form {
            title: tr("settings_general_default_base_url_title"),
            description: tr("default_server_dialog_description"),
            fields: vec![f],
            actions: vec![action(
                "save",
                tr("common_button_save"),
                true,
                error.is_empty(),
            )],
            overflow: if has_current {
                vec![action(
                    "reset",
                    tr("common_button_reset_to_default"),
                    true,
                    true,
                )]
            } else {
                vec![]
            },
            ..Default::default()
        }
    }
    fn edited(&mut self, _: &Rc<Ui>, _: &str, value: &str) {
        self.url = value.to_string();
    }
    fn action(&mut self, ui: &Rc<Ui>, id: &str) -> bool {
        match id {
            "save" => ui
                .app
                .repository
                .set_default_base_url(&if self.url.is_empty() {
                    String::new()
                } else {
                    normalize_base_url(&self.url)
                }),
            "reset" => ui.app.repository.set_default_base_url(""),
            _ => return false,
        }
        true
    }
}

// Certificates

fn certificate_rows(ui: &Ui) -> Vec<PrefRow> {
    let repo = &ui.app.repository;
    let mut rows = vec![cat(tr("settings_advanced_certificates_trusted_header"))];
    for c in repo.get_trusted_certificates() {
        let Ok(info) =
            crate::certs::parse_pem_certificate(&c.pem).and_then(|d| CertInfo::from_der(&d))
        else {
            continue;
        };
        let summary = if info.is_valid_now() {
            trf(
                "settings_advanced_certificates_trusted_item_summary",
                &[
                    &info.issuer_cn(),
                    &format_cert_date(info.not_after),
                    &short_url(&c.base_url),
                ],
            )
        } else {
            trf(
                "settings_advanced_certificates_trusted_item_summary_expired",
                &[&info.issuer_cn(), &short_url(&c.base_url)],
            )
        };
        rows.push(item(
            &format!("trusted\n{}", c.base_url),
            info.subject_cn(),
            summary,
        ));
    }
    rows.push(item(
        "trusted_add",
        tr("settings_advanced_certificates_trusted_add_title"),
        tr("settings_advanced_certificates_trusted_add_summary"),
    ));
    rows.push(cat(tr("settings_advanced_certificates_client_header")));
    for c in repo.get_client_certificates() {
        let info = base64_decode_lenient(&c.p12_base64)
            .and_then(|p12| crate::certs::parse_pkcs12_certificate(&p12, &c.password).ok())
            .and_then(|d| CertInfo::from_der(&d).ok());
        let key = format!("client\n{}", c.base_url);
        match info {
            Some(info) => {
                let summary = if info.is_valid_now() {
                    trf(
                        "settings_advanced_certificates_client_item_summary",
                        &[
                            &info.issuer_cn(),
                            &format_cert_date(info.not_after),
                            &short_url(&c.base_url),
                        ],
                    )
                } else {
                    trf(
                        "settings_advanced_certificates_client_item_summary_expired",
                        &[&info.issuer_cn(), &short_url(&c.base_url)],
                    )
                };
                rows.push(item(&key, info.subject_cn(), summary));
            }
            None => rows.push(item(&key, short_url(&c.base_url), String::new())),
        }
    }
    rows.push(item(
        "client_add",
        tr("settings_advanced_certificates_client_add_title"),
        tr("settings_advanced_certificates_client_add_summary"),
    ));
    rows
}

fn clicked_certificates(ui: &Rc<Ui>, key: &str) {
    match key {
        "trusted_add" => ui.run(
            async {
                let path = super::pick_file(
                    tr("settings_advanced_certificates_trusted_add_title"),
                    vec![
                        (
                            tr("file_dialog_certificates"),
                            vec!["pem".into(), "crt".into(), "cer".into()],
                        ),
                        (tr("file_dialog_all_files"), vec!["*".into()]),
                    ],
                )
                .await?;
                let data = std::fs::read(&path).ok()?;
                // PEM, or DER as a fallback
                let text = String::from_utf8_lossy(&data);
                let der = if text.contains("-----BEGIN CERTIFICATE-----") {
                    crate::certs::parse_pem_certificate(&text).ok()
                } else {
                    CertInfo::from_der(&data).ok().map(|_| data.clone())
                };
                Some(der)
            },
            |ui, r| match r {
                Some(Some(der)) => open_form(ui, Box::new(TrustedCertForm::add(der))),
                Some(None) => ui.toast(tr("settings_advanced_certificates_error_invalid_cert")),
                None => {}
            },
        ),
        "client_add" => ui.run(
            async {
                let path = super::pick_file(
                    tr("settings_advanced_certificates_client_add_title"),
                    vec![
                        (tr("file_dialog_pkcs12"), vec!["p12".into(), "pfx".into()]),
                        (tr("file_dialog_all_files"), vec!["*".into()]),
                    ],
                )
                .await?;
                Some(std::fs::read(path).ok().filter(|d| !d.is_empty()))
            },
            |ui, r| match r {
                Some(Some(p12)) => open_form(ui, Box::new(ClientCertForm::add(p12))),
                Some(None) => ui.toast(tr("settings_advanced_certificates_error_invalid_p12")),
                None => {}
            },
        ),
        k => {
            if let Some(base) = k.strip_prefix("trusted\n") {
                if let Some(c) = ui.app.repository.get_trusted_certificate(base)
                    && let Ok(der) = crate::certs::parse_pem_certificate(&c.pem)
                {
                    open_form(ui, Box::new(TrustedCertForm::view(base.to_string(), der)));
                }
            } else if let Some(base) = k.strip_prefix("client\n")
                && let Some(c) = ui.app.repository.get_client_certificate(base)
            {
                open_form(ui, Box::new(ClientCertForm::view(c)));
            }
        }
    }
}

fn cert_infos(base_url: &str, der: &[u8]) -> Vec<crate::InfoRow> {
    let mut rows = vec![info(tr("common_service_url"), base_url.to_string(), false)];
    if let Ok(i) = CertInfo::from_der(der) {
        rows.push(info(
            tr("common_certificate_subject"),
            i.subject.clone(),
            false,
        ));
        rows.push(info(
            tr("common_certificate_issuer"),
            i.issuer.clone(),
            false,
        ));
        rows.push(info(
            tr("common_certificate_fingerprint"),
            i.fingerprint.clone(),
            true,
        ));
        rows.push(info(
            tr("common_certificate_valid_from"),
            format_cert_date(i.not_before),
            false,
        ));
        rows.push(info(
            tr("common_certificate_valid_until"),
            format_cert_date(i.not_after),
            false,
        ));
    }
    rows
}

fn validity_warning(der: &[u8]) -> String {
    match CertInfo::from_der(der) {
        Ok(i) if now_secs() > i.not_after => tr("trusted_certificate_dialog_expired_warning"),
        Ok(i) if now_secs() < i.not_before => {
            tr("trusted_certificate_dialog_not_yet_valid_warning")
        }
        _ => String::new(),
    }
}

#[derive(PartialEq)]
pub enum TrustedMode {
    Add,
    View,
    Unknown,
}

pub struct TrustedCertForm {
    mode: TrustedMode,
    page: u8,
    url: String,
    der: Vec<u8>,
    error: String,
    /// Called for UNKNOWN mode with the user's decision
    pub on_result: Option<super::AlertAction>,
}

impl TrustedCertForm {
    fn add(der: Vec<u8>) -> Self {
        Self {
            mode: TrustedMode::Add,
            page: 1,
            url: String::new(),
            der,
            error: String::new(),
            on_result: None,
        }
    }
    fn view(url: String, der: Vec<u8>) -> Self {
        Self {
            mode: TrustedMode::View,
            page: 2,
            url,
            der,
            error: String::new(),
            on_result: None,
        }
    }
    pub fn unknown(url: String, der: Vec<u8>, on_result: super::AlertAction) -> Self {
        Self {
            mode: TrustedMode::Unknown,
            page: 2,
            url,
            der,
            error: String::new(),
            on_result: Some(on_result),
        }
    }
}

impl FormController for TrustedCertForm {
    fn render(&self, _: &Rc<Ui>) -> Form {
        let title = tr(match self.mode {
            TrustedMode::Add => "trusted_certificate_dialog_title_add",
            TrustedMode::View => "trusted_certificate_dialog_title",
            TrustedMode::Unknown => "trusted_certificate_dialog_title_unknown",
        });
        if self.page == 1 {
            let mut f = field("url", tr("common_service_url"), &self.url);
            f.placeholder = tr("common_service_url_placeholder").into();
            return Form {
                title,
                description: tr("trusted_certificate_dialog_description_page1"),
                fields: vec![f],
                actions: vec![action(
                    "next",
                    tr("common_button_next"),
                    true,
                    valid_url(self.url.trim()),
                )],
                error: self.error.clone(),
                ..Default::default()
            };
        }
        Form {
            title,
            description: match self.mode {
                TrustedMode::Add => tr("trusted_certificate_dialog_description_add"),
                TrustedMode::View => tr("trusted_certificate_dialog_description_view"),
                TrustedMode::Unknown => String::new(),
            },
            banner: (self.mode == TrustedMode::Unknown).then(|| {
                (
                    tr("trusted_certificate_dialog_security_title"),
                    tr("trusted_certificate_dialog_security_description"),
                )
            }),
            infos: cert_infos(&self.url, &self.der),
            warning: validity_warning(&self.der),
            back_arrow: self.mode == TrustedMode::Add,
            actions: match self.mode {
                TrustedMode::View => vec![action("delete", tr("common_button_delete"), true, true)],
                _ => vec![action(
                    "trust",
                    tr("trusted_certificate_dialog_button_trust"),
                    true,
                    true,
                )],
            },
            ..Default::default()
        }
    }
    fn edited(&mut self, _: &Rc<Ui>, _: &str, value: &str) {
        self.url = value.to_string();
    }
    fn action(&mut self, ui: &Rc<Ui>, id: &str) -> bool {
        match id {
            "next" => {
                let url = self.url.trim().to_string();
                if !valid_url(&url) {
                    self.error = tr("trusted_certificate_dialog_error_invalid_url");
                    return false;
                }
                self.url = url;
                self.error.clear();
                self.page = 2;
                false
            }
            "trust" => {
                let pem = crate::certs::encode_certificate_to_pem(&self.der);
                let _ = ui.app.repository.add_trusted_certificate(&self.url, &pem);
                if self.mode == TrustedMode::Add {
                    ui.toast(tr("common_certificate_added_toast"));
                }
                if let Some(f) = self.on_result.take() {
                    f(ui, true);
                }
                true
            }
            "delete" => {
                ui.app.repository.remove_trusted_certificate(&self.url);
                ui.toast(tr("common_certificate_deleted_toast"));
                true
            }
            _ => false,
        }
    }
    fn close(&mut self, ui: &Rc<Ui>) -> bool {
        if self.mode == TrustedMode::Add && self.page == 2 {
            self.page = 1;
            return false;
        }
        if let Some(f) = self.on_result.take() {
            f(ui, false);
        }
        true
    }
}

struct ClientCertForm {
    view: bool,
    page: u8,
    url: String,
    password: String,
    p12: Vec<u8>,
    der: Vec<u8>,
    error: String,
}

impl ClientCertForm {
    fn add(p12: Vec<u8>) -> Self {
        Self {
            view: false,
            page: 1,
            url: String::new(),
            password: String::new(),
            p12,
            der: Vec::new(),
            error: String::new(),
        }
    }
    fn view(c: crate::db::ClientCertificate) -> Self {
        let p12 = base64_decode_lenient(&c.p12_base64).unwrap_or_default();
        let der = crate::certs::parse_pkcs12_certificate(&p12, &c.password).unwrap_or_default();
        Self {
            view: true,
            page: 2,
            url: c.base_url,
            password: c.password,
            p12,
            der,
            error: String::new(),
        }
    }
}

impl FormController for ClientCertForm {
    fn render(&self, _: &Rc<Ui>) -> Form {
        let title = tr(if self.view {
            "client_certificate_dialog_title"
        } else {
            "client_certificate_dialog_title_add"
        });
        if self.page == 1 {
            let mut u = field("url", tr("common_service_url"), &self.url);
            u.placeholder = tr("common_service_url_placeholder").into();
            let mut p = field(
                "password",
                tr("client_certificate_dialog_password_hint"),
                &self.password,
            );
            p.password = true;
            return Form {
                title,
                description: tr("client_certificate_dialog_description_page1"),
                fields: vec![u, p],
                actions: vec![action(
                    "next",
                    tr("common_button_next"),
                    true,
                    valid_url(self.url.trim()) && !self.password.is_empty(),
                )],
                error: self.error.clone(),
                ..Default::default()
            };
        }
        Form {
            title,
            description: if self.view {
                String::new()
            } else {
                tr("client_certificate_dialog_description_page2")
            },
            infos: if self.der.is_empty() {
                vec![info(tr("common_service_url"), self.url.clone(), false)]
            } else {
                cert_infos(&self.url, &self.der)
            },
            back_arrow: !self.view,
            actions: if self.view {
                vec![action("delete", tr("common_button_delete"), true, true)]
            } else {
                vec![action("save", tr("common_button_save"), true, true)]
            },
            ..Default::default()
        }
    }
    fn edited(&mut self, _: &Rc<Ui>, key: &str, value: &str) {
        match key {
            "url" => self.url = value.to_string(),
            "password" => self.password = value.to_string(),
            _ => {}
        }
    }
    fn action(&mut self, ui: &Rc<Ui>, id: &str) -> bool {
        match id {
            "next" => {
                let url = self.url.trim().to_string();
                if !valid_url(&url) {
                    self.error = tr("client_certificate_dialog_error_invalid_url");
                    return false;
                }
                match crate::certs::parse_pkcs12_certificate(&self.p12, &self.password) {
                    Ok(der) => {
                        self.der = der;
                        self.url = url;
                        self.error.clear();
                        self.page = 2;
                    }
                    Err(_) => self.error = tr("client_certificate_dialog_error_wrong_password"),
                }
                false
            }
            "save" => {
                let b64 = base64_encode(&self.p12);
                let _ = ui
                    .app
                    .repository
                    .add_client_certificate(&self.url, &b64, &self.password);
                ui.toast(tr("common_certificate_added_toast"));
                true
            }
            "delete" => {
                ui.app.repository.remove_client_certificate(&self.url);
                ui.toast(tr("common_certificate_deleted_toast"));
                true
            }
            _ => false,
        }
    }
    fn close(&mut self, _: &Rc<Ui>) -> bool {
        if !self.view && self.page == 2 {
            self.page = 1;
            return false;
        }
        true
    }
}
