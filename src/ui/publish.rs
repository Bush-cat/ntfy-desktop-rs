//! Publish dialog. Ported from `ui/PublishFragment.kt`.

use super::Ui;
use crate::api::PublishParams;
use crate::strings::{tr, trf};
use crate::util::*;
use crate::{DetailStore, PublishStore};
use futures_util::StreamExt;
use slint::ComponentHandle;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub struct State {
    subscription_id: RefCell<i64>,
    file: RefCell<Option<(PathBuf, u64, String)>>,
    task: RefCell<Option<tokio::task::AbortHandle>>,
    progress_timer: slint::Timer,
}

pub fn init(ui: &Rc<Ui>) {
    let s = ui.window.global::<PublishStore>();
    let w = ui.weak();
    s.on_close(move || {
        if let Some(ui) = w.upgrade() {
            let s = ui.window.global::<PublishStore>();
            if s.get_busy() {
                if let Some(t) = ui.publish.task.borrow_mut().take() {
                    t.abort();
                }
                ui.publish.progress_timer.stop();
                s.set_busy(false);
                ui.toast(tr("publish_dialog_upload_cancelled"));
            } else {
                s.set_visible(false);
            }
        }
    });
    let w = ui.weak();
    s.on_pick_file(move || {
        if let Some(ui) = w.upgrade() {
            ui.run(
                super::pick_file(tr("publish_dialog_chip_attach_file"), vec![]),
                |ui, p| match p {
                    Some(path) => set_file(ui, path),
                    None => ui
                        .window
                        .global::<PublishStore>()
                        .set_chip_attach_file(false),
                },
            );
        }
    });
    let w = ui.weak();
    s.on_clear_file(move || {
        if let Some(ui) = w.upgrade() {
            ui.publish.file.borrow_mut().take();
            let s = ui.window.global::<PublishStore>();
            s.set_has_file(false);
            s.set_file_name("".into());
        }
    });
    let w = ui.weak();
    s.on_submit(move || {
        if let Some(ui) = w.upgrade() {
            submit(&ui);
        }
    });
}

pub fn open(ui: &Rc<Ui>, subscription_id: i64, message: String) {
    let Some(sub) = ui.app.repository.get_subscription(subscription_id) else {
        return;
    };
    *ui.publish.subscription_id.borrow_mut() = subscription_id;
    ui.publish.file.borrow_mut().take();
    let s = ui.window.global::<PublishStore>();
    s.set_title(trf("publish_dialog_title", &[&display_name(APP_BASE_URL, &sub)]).into());
    s.set_message(message.into());
    for f in [
        PublishStore::set_msg_title,
        PublishStore::set_tags,
        PublishStore::set_click,
        PublishStore::set_email,
        PublishStore::set_delay,
        PublishStore::set_attach_url,
        PublishStore::set_filename,
        PublishStore::set_call,
        PublishStore::set_file_name,
        PublishStore::set_error,
        PublishStore::set_progress_text,
    ] {
        f(&s, "".into());
    }
    for f in [
        PublishStore::set_chip_markdown,
        PublishStore::set_chip_title,
        PublishStore::set_chip_tags,
        PublishStore::set_chip_priority,
        PublishStore::set_chip_click,
        PublishStore::set_chip_email,
        PublishStore::set_chip_delay,
        PublishStore::set_chip_attach_url,
        PublishStore::set_chip_attach_file,
        PublishStore::set_chip_call,
        PublishStore::set_has_file,
        PublishStore::set_busy,
    ] {
        f(&s, false);
    }
    s.set_priority(3);
    s.set_progress(-1.0);
    s.set_docs_visible(true);
    s.set_visible(true);
}

/// Opens the publish dialog with a file attached (drag & drop / share).
pub fn open_with_file(ui: &Rc<Ui>, subscription_id: i64, path: PathBuf) {
    open(ui, subscription_id, String::new());
    ui.window
        .global::<PublishStore>()
        .set_chip_attach_file(true);
    set_file(ui, path);
}

fn set_file(ui: &Rc<Ui>, path: PathBuf) {
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    let mime = mime_guess::from_path(&path)
        .first()
        .map(|m| m.to_string())
        .unwrap_or_else(|| "application/octet-stream".into());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let s = ui.window.global::<PublishStore>();
    s.set_has_file(true);
    s.set_file_name(name.into());
    s.set_file_size(format_bytes(size as i64, 1).into());
    s.set_file_icon(mime_type_to_icon(Some(&mime)).into());
    *ui.publish.file.borrow_mut() = Some((path, size, mime));
}

fn submit(ui: &Rc<Ui>) {
    let s = ui.window.global::<PublishStore>();
    if s.get_busy() {
        return;
    }
    let Some(sub) = ui
        .app
        .repository
        .get_subscription(*ui.publish.subscription_id.borrow())
    else {
        return;
    };
    let take = |checked: bool, v: slint::SharedString| {
        if checked {
            v.to_string()
        } else {
            String::new()
        }
    };
    let file = if s.get_chip_attach_file() {
        ui.publish.file.borrow().clone()
    } else {
        None
    };
    let params = PublishParams {
        message: s.get_message().to_string(),
        title: take(s.get_chip_title(), s.get_msg_title()),
        priority: if s.get_chip_priority() {
            s.get_priority()
        } else {
            3
        },
        tags: if s.get_chip_tags() {
            s.get_tags()
                .split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        } else {
            vec![]
        },
        delay: take(s.get_chip_delay(), s.get_delay()),
        filename: if file.is_some() {
            s.get_file_name().to_string()
        } else {
            take(s.get_chip_attach_url(), s.get_filename())
        },
        click: take(s.get_chip_click(), s.get_click()),
        attach: if file.is_some() {
            String::new()
        } else {
            take(s.get_chip_attach_url(), s.get_attach_url())
        },
        email: take(s.get_chip_email(), s.get_email()),
        call: take(s.get_chip_call(), s.get_call()),
        markdown: s.get_chip_markdown(),
    };
    s.set_busy(true);
    s.set_error("".into());
    let written = Arc::new(AtomicU64::new(0));
    let total = file.as_ref().map(|f| f.1).unwrap_or(0);
    if file.is_some() {
        s.set_progress(0.0);
        update_progress(ui, 0, total);
        let w = ui.weak();
        let wr = written.clone();
        ui.publish.progress_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(200),
            move || {
                if let Some(ui) = w.upgrade() {
                    update_progress(&ui, wr.load(Ordering::Relaxed), total);
                }
            },
        );
    } else {
        s.set_progress(-1.0);
    }
    let app = ui.app.clone();
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone().spawn(async move {
        let user = app.repository.get_user(&sub.base_url);
        let body = match file {
            Some((path, size, mime)) => {
                let f = match tokio::fs::File::open(&path).await {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = tx.send(Err(e.into()));
                        return;
                    }
                };
                let stream = tokio_util_stream(f).map(move |chunk| {
                    if let Ok(c) = &chunk {
                        written.fetch_add(c.len() as u64, Ordering::Relaxed);
                    }
                    chunk
                });
                Some(crate::api::PublishBody {
                    body: reqwest::Body::wrap_stream(stream),
                    content_type: Some(mime),
                    content_length: Some(size),
                })
            }
            None => None,
        };
        let r = app
            .api
            .publish(&sub.base_url, &sub.topic, user, params, body)
            .await;
        let _ = tx.send(r);
    });
    *ui.publish.task.borrow_mut() = Some(handle.abort_handle());
    ui.run(async move { rx.await.ok() }, |ui, r| {
        ui.publish.progress_timer.stop();
        ui.publish.task.borrow_mut().take();
        let s = ui.window.global::<PublishStore>();
        let Some(r) = r else { return }; // cancelled
        s.set_busy(false);
        match r {
            Ok(()) => {
                ui.toast(tr("publish_dialog_message_published"));
                ui.window
                    .global::<DetailStore>()
                    .set_message_bar_text("".into());
                s.set_visible(false);
            }
            Err(e) => {
                log::warn!("Failed to publish message: {e:#}");
                s.set_error(
                    crate::api::publish_error_message(&e, "publish_dialog_error_sending").into(),
                );
            }
        }
    });
}

fn update_progress(ui: &Rc<Ui>, written: u64, total: u64) {
    let s = ui.window.global::<PublishStore>();
    let percent = (written * 100).checked_div(total).unwrap_or(0);
    s.set_progress(if total > 0 {
        written as f32 / total as f32
    } else {
        0.0
    });
    s.set_progress_text(
        trf(
            "publish_dialog_uploading",
            &[
                &format!("{percent}%"),
                &format_bytes(written as i64, 1),
                &format_bytes(total as i64, 1),
            ],
        )
        .into(),
    );
}

/// Reads a file as a stream of byte chunks.
fn tokio_util_stream(
    f: tokio::fs::File,
) -> impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static {
    use tokio::io::AsyncReadExt;
    futures_util::stream::unfold(Some(f), |state| async move {
        let mut f = state?;
        let mut buf = vec![0u8; 64 * 1024];
        match f.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((Ok(buf), Some(f)))
            }
            Err(e) => Some((Err(e), None)),
        }
    })
}
