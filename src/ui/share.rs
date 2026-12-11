//! Share screen: publish text or files to a topic (from `ntfy-desktop-rs --share-file`, drag & drop or the file manager).
//! Ported from `ui/ShareActivity.kt`.

use super::{Screen, Ui, model};
use crate::ShareStore;
use crate::ShareSuggestion;
use crate::api::PublishParams;
use crate::strings::{tr, trf};
use crate::util::*;
use slint::{ComponentHandle, SharedString};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Default)]
pub struct State {
    file: RefCell<Option<PathBuf>>,
}

pub fn init(ui: &Rc<Ui>) {
    let s = ui.window.global::<ShareStore>();
    let w = ui.weak();
    s.on_changed(move || {
        if let Some(ui) = w.upgrade() {
            validate(&ui);
        }
    });
    let w = ui.weak();
    s.on_back(move || {
        if let Some(ui) = w.upgrade() {
            ui.back();
        }
    });
    let w = ui.weak();
    s.on_pick_file(move || {
        if let Some(ui) = w.upgrade() {
            ui.run(super::pick_file(tr("share_pick_file"), vec![]), |ui, p| {
                if let Some(p) = p {
                    set_file(ui, p);
                }
            });
        }
    });
    let w = ui.weak();
    s.on_suggestion_clicked(move |topic_url| {
        if let Some(ui) = w.upgrade() {
            let Some((base, topic)) = split_topic_url(&topic_url) else {
                return;
            };
            let s = ui.window.global::<ShareStore>();
            s.set_topic(topic.into());
            if base == ui.app.repository.effective_default_base_url() {
                s.set_use_another(false);
            } else {
                s.set_use_another(true);
                s.set_base_url(base.into());
            }
            validate(&ui);
        }
    });
    let w = ui.weak();
    s.on_send(move || {
        if let Some(ui) = w.upgrade() {
            send(&ui);
        }
    });
}

fn suggestions(ui: &Ui) -> Vec<String> {
    let repo = &ui.app.repository;
    let mut out: Vec<String> = repo.get_last_share_topics().into_iter().rev().collect();
    for s in repo
        .get_subscriptions()
        .into_iter()
        .filter(|s| s.up_app_id.is_none())
    {
        let u = topic_url(&s.base_url, &s.topic);
        if !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

pub fn open(ui: &Rc<Ui>, text: Option<String>, file: Option<PathBuf>) {
    let s = ui.window.global::<ShareStore>();
    let suggestions = suggestions(ui);
    let default_base = ui.app.repository.effective_default_base_url();
    let mut base_urls: Vec<String> = suggestions
        .iter()
        .filter_map(|t| split_topic_url(t).map(|(b, _)| b))
        .collect();
    base_urls.sort();
    base_urls.dedup();
    base_urls.retain(|b| *b != default_base);
    s.set_suggestions(model(
        suggestions
            .iter()
            .map(|t| ShareSuggestion {
                label: short_url(t).into(),
                value: t.clone().into(),
            })
            .collect(),
    ));
    s.set_base_urls(model(base_urls.iter().map(SharedString::from).collect()));
    s.set_base_url_placeholder(default_base.clone().into());
    s.set_topic("".into());
    s.set_error("".into());
    s.set_busy(false);
    s.set_has_image(false);
    s.set_has_file(false);
    let first_base = suggestions
        .first()
        .and_then(|t| split_topic_url(t).map(|(b, _)| b));
    match first_base {
        Some(b) => {
            s.set_use_another(b != default_base);
            s.set_base_url(if b != default_base {
                b.into()
            } else {
                SharedString::new()
            });
        }
        None => {
            s.set_use_another(base_urls.len() == 1);
            s.set_base_url(base_urls.first().cloned().unwrap_or_default().into());
        }
    }
    ui.share.file.borrow_mut().take();
    s.set_content(text.clone().unwrap_or_default().into());
    if let Some(f) = file {
        set_file(ui, f);
        if text.is_none() {
            let s = ui.window.global::<ShareStore>();
            if !s.get_has_image() {
                s.set_content(tr("share_content_file_text").into());
            }
        }
    }
    if ui.current() == Some(Screen::Share) {
        validate(ui);
    } else {
        ui.navigate(Screen::Share);
        validate(ui);
    }
}

fn set_file(ui: &Rc<Ui>, path: PathBuf) {
    let s = ui.window.global::<ShareStore>();
    let mime = mime_guess::from_path(&path).first().map(|m| m.to_string());
    match std::fs::metadata(&path) {
        Ok(m) => {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if supported_image(mime.as_deref()) {
                if let Some(img) = super::image_from_path(&path, 1200) {
                    s.set_image(img);
                    s.set_has_image(true);
                    if s.get_content().is_empty()
                        || s.get_content() == tr("share_content_file_text").as_str()
                    {
                        s.set_content(tr("share_content_image_text").into());
                    }
                } else {
                    s.set_error(trf("share_content_image_error", &[&"decoding failed"]).into());
                }
            } else {
                s.set_has_image(false);
                if s.get_content().is_empty() {
                    s.set_content(tr("share_content_file_text").into());
                }
            }
            s.set_has_file(true);
            s.set_file_icon(mime_type_to_icon(mime.as_deref()).into());
            s.set_file_info(format!("{name}\n{}", format_bytes(m.len() as i64, 1)).into());
            *ui.share.file.borrow_mut() = Some(path);
        }
        Err(e) => s.set_error(trf("share_content_file_error", &[&e.to_string()]).into()),
    }
    validate(ui);
}

fn base_url(ui: &Ui) -> String {
    let s = ui.window.global::<ShareStore>();
    if s.get_use_another() {
        normalize_base_url(s.get_base_url().trim())
    } else {
        ui.app.repository.effective_default_base_url()
    }
}

fn validate(ui: &Rc<Ui>) {
    let s = ui.window.global::<ShareStore>();
    let content_ok = !s.get_content().is_empty() || ui.share.file.borrow().is_some();
    let topic = s.get_topic().to_string();
    let ok = if s.get_use_another() {
        content_ok && valid_topic(&topic) && valid_url(&base_url(ui))
    } else {
        content_ok && valid_topic(&topic)
    };
    s.set_can_send(ok);
}

fn send(ui: &Rc<Ui>) {
    let s = ui.window.global::<ShareStore>();
    if !s.get_can_send() || s.get_busy() {
        return;
    }
    let base = base_url(ui);
    let topic = s.get_topic().to_string();
    let message = s.get_content().to_string();
    let file = ui.share.file.borrow().clone();
    s.set_busy(true);
    s.set_error("".into());
    let app = ui.app.clone();
    let (b, t) = (base.clone(), topic.clone());
    ui.run(
        async move {
            let user = app.repository.get_user(&b);
            let (body, filename) = match &file {
                Some(path) => {
                    let data = tokio::fs::read(path).await?;
                    let len = data.len() as u64;
                    let mime = mime_guess::from_path(path).first().map(|m| m.to_string());
                    (
                        Some(crate::api::PublishBody {
                            body: data.into(),
                            content_type: mime,
                            content_length: Some(len),
                        }),
                        path.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default(),
                    )
                }
                None => (None, String::new()),
            };
            let p = PublishParams {
                message,
                priority: 3,
                filename,
                ..Default::default()
            };
            app.api.publish(&b, &t, user, p, body).await
        },
        move |ui, r| {
            let s = ui.window.global::<ShareStore>();
            s.set_busy(false);
            match r {
                Ok(()) => {
                    ui.app
                        .repository
                        .add_last_share_topic(&topic_url(&base, &topic));
                    ui.toast(tr("share_successful"));
                    ui.back();
                }
                Err(e) => s.set_error(
                    crate::api::publish_error_message(&e, "detail_test_message_error").into(),
                ),
            }
        },
    );
}
