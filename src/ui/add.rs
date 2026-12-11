//! "Subscribe to topic" dialog with login page. Ported from `ui/AddFragment.kt`.

use super::Ui;
use crate::AddStore;
use crate::db::User;
use crate::strings::{tr, trf};
use crate::util::*;
use slint::{ComponentHandle, SharedString};
use std::cell::Cell;
use std::rc::Rc;

#[derive(Default)]
pub struct State {
    generation: Cell<u64>,
}

pub fn init(ui: &Rc<Ui>) {
    let s = ui.window.global::<AddStore>();
    let w = ui.weak();
    s.on_changed(move || {
        if let Some(ui) = w.upgrade() {
            validate(&ui);
        }
    });
    let w = ui.weak();
    s.on_submit(move || {
        if let Some(ui) = w.upgrade() {
            submit(&ui);
        }
    });
    let w = ui.weak();
    s.on_close(move || {
        if let Some(ui) = w.upgrade() {
            let s = ui.window.global::<AddStore>();
            if s.get_page() == 1 {
                // Back to subscribe page
                s.set_page(0);
                s.set_error("".into());
                s.set_busy(false);
                validate(&ui);
            } else {
                s.set_visible(false);
            }
        }
    });
}

fn base_urls(ui: &Ui) -> Vec<String> {
    let repo = &ui.app.repository;
    let default = repo.get_default_base_url();
    let mut urls: Vec<String> = repo
        .get_subscriptions()
        .into_iter()
        .map(|s| s.base_url)
        .filter(|u| u != APP_BASE_URL)
        .collect();
    if let Some(d) = &default {
        urls.retain(|u| u != d);
        urls.push(APP_BASE_URL.to_string());
    }
    urls.sort();
    urls.dedup();
    urls
}

pub fn open(ui: &Rc<Ui>) {
    let s = ui.window.global::<AddStore>();
    let urls = base_urls(ui);
    s.set_page(0);
    s.set_topic("".into());
    s.set_use_another(false);
    s.set_base_url(if urls.len() == 1 {
        urls[0].clone().into()
    } else {
        SharedString::new()
    });
    s.set_base_urls(super::model(
        urls.into_iter().map(SharedString::from).collect(),
    ));
    s.set_base_url_placeholder(ui.app.repository.effective_default_base_url().into());
    s.set_instant(true);
    s.set_username("".into());
    s.set_password("".into());
    s.set_error("".into());
    s.set_busy(false);
    s.set_foreground_description(
        trf(
            "add_dialog_foreground_description",
            &[&short_url(APP_BASE_URL)],
        )
        .into(),
    );
    validate(ui);
    s.set_visible(true);
}

fn effective_base_url(ui: &Ui) -> String {
    let s = ui.window.global::<AddStore>();
    if s.get_use_another() {
        normalize_base_url(s.get_base_url().trim())
    } else {
        ui.app.repository.effective_default_base_url()
    }
}

fn validate(ui: &Rc<Ui>) {
    let s = ui.window.global::<AddStore>();
    // On Linux there is no Firebase: all subscriptions use instant delivery
    s.set_instant_visible(false);
    s.set_foreground_visible(false);
    if s.get_page() == 1 {
        s.set_can_submit(!s.get_username().is_empty() && !s.get_password().is_empty());
        return;
    }
    let topic = s.get_topic().to_string();
    let base_url = effective_base_url(ui);
    let exists = ui
        .app
        .repository
        .get_subscription_by_topic(&base_url, &topic)
        .is_some();
    let reserved = ["docs", "static", "file"].contains(&topic.as_str());
    let valid = if s.get_use_another() {
        valid_topic(&topic) && valid_url(&base_url)
    } else {
        valid_topic(&topic)
    };
    s.set_can_submit(!exists && !reserved && valid);
}

fn submit(ui: &Rc<Ui>) {
    let s = ui.window.global::<AddStore>();
    if !s.get_can_submit() || s.get_busy() {
        return;
    }
    let topic = s.get_topic().to_string();
    let base_url = effective_base_url(ui);
    s.set_busy(true);
    s.set_error("".into());
    let generation = ui.add.generation.get() + 1;
    ui.add.generation.set(generation);

    if s.get_page() == 1 {
        let user = User {
            base_url: base_url.clone(),
            username: s.get_username().to_string(),
            password: s.get_password().to_string(),
        };
        let api = ui.app.api.clone();
        let u = user.clone();
        let (b, t) = (base_url.clone(), topic.clone());
        ui.run(
            async move { api.check_auth(&b, &t, Some(&u)).await },
            move |ui, r| {
                if ui.add.generation.get() != generation {
                    return;
                }
                let s = ui.window.global::<AddStore>();
                s.set_busy(false);
                match r {
                    Ok(true) => {
                        let _ = ui.app.repository.add_user(&user);
                        finish(ui, &base_url, &topic);
                    }
                    Ok(false) => s.set_error(
                        trf("add_dialog_login_error_not_authorized", &[&user.username]).into(),
                    ),
                    Err(e) => s.set_error(crate::api::root_message(&e).into()),
                }
            },
        );
        return;
    }
    check_and_subscribe(ui, base_url, topic, generation);
}

fn check_and_subscribe(ui: &Rc<Ui>, base_url: String, topic: String, generation: u64) {
    let user = ui.app.repository.get_user(&base_url);
    let api = ui.app.api.clone();
    let (b, t, u) = (base_url.clone(), topic.clone(), user.clone());
    ui.run(
        async move { api.check_auth(&b, &t, u.as_ref()).await },
        move |ui, r| {
            if ui.add.generation.get() != generation {
                return;
            }
            let s = ui.window.global::<AddStore>();
            match r {
                Ok(true) => {
                    s.set_busy(false);
                    finish(ui, &base_url, &topic);
                }
                Ok(false) => {
                    s.set_busy(false);
                    if let Some(u) = user {
                        s.set_error(
                            trf("add_dialog_login_error_not_authorized", &[&u.username]).into(),
                        );
                    } else {
                        s.set_page(1);
                        s.set_username("".into());
                        s.set_password("".into());
                        s.set_error("".into());
                        validate(ui);
                    }
                }
                Err(e) if crate::certs::is_certificate_error(&e) && base_url != APP_BASE_URL => {
                    let url = base_url.clone();
                    ui.run(
                        async move { crate::certs::fetch_server_certificate(&url).await },
                        move |ui, cert| {
                            let s = ui.window.global::<AddStore>();
                            let Some(der) = cert else {
                                s.set_busy(false);
                                s.set_error(tr("add_dialog_error_ssl_untrusted").into());
                                return;
                            };
                            let (b, t) = (base_url.clone(), topic.clone());
                            let form = super::settings::TrustedCertForm::unknown(
                                base_url.clone(),
                                der,
                                Box::new(move |ui, trusted| {
                                    if trusted {
                                        check_and_subscribe(ui, b, t, generation);
                                    } else {
                                        let s = ui.window.global::<AddStore>();
                                        s.set_busy(false);
                                        s.set_error(tr("add_dialog_error_ssl_untrusted").into());
                                    }
                                }),
                            );
                            super::dialogs::open_form(ui, Box::new(form));
                        },
                    );
                }
                Err(e) => {
                    s.set_busy(false);
                    s.set_error(crate::api::root_message(&e).into());
                }
            }
        },
    );
}

fn finish(ui: &Rc<Ui>, base_url: &str, topic: &str) {
    ui.window.global::<AddStore>().set_visible(false);
    let id = super::main_list::subscribe(ui, base_url, topic, true, None);
    if id != 0 {
        super::main_list::open_subscription(ui, id);
    }
}
