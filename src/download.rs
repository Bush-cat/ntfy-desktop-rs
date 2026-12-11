//! Attachment and icon downloads. Ported from `msg/DownloadManager.kt`,
//! `msg/DownloadAttachmentWorker.kt` and `msg/DownloadIconWorker.kt`.

use crate::app::App;
use crate::db::*;
use crate::repository::{AUTO_DOWNLOAD_ALWAYS, AUTO_DOWNLOAD_NEVER};
use crate::strings::trf;
use crate::util::*;
use anyhow::{Result, anyhow};
use futures_util::StreamExt;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncWriteExt;

const PROGRESS_INTERVAL: Duration = Duration::from_millis(800);
const ICON_MAX_CACHE: Duration = Duration::from_secs(24 * 60 * 60);
const ICON_MAX_SIZE_BYTES: i64 = 5 * 1024 * 1024;
const ICON_DEFAULT_MAX_SIZE_BYTES: i64 = 300 * 1024;

/// Queues attachment and/or icon downloads (ignored if one is already running for this notification).
pub fn enqueue(
    app: &Arc<App>,
    notification_id: &str,
    user_action: bool,
    attachment: bool,
    icon: bool,
) {
    let key = notification_id.to_string();
    let mut downloads = app.downloads.lock();
    if downloads.get(&key).is_some_and(|h| !h.is_finished()) {
        log::debug!("Download for {key} already in progress");
        return;
    }
    let app2 = app.clone();
    let id = key.clone();
    let handle = app.spawn(async move {
        if attachment && let Err(e) = download_attachment(&app2, &id, user_action).await {
            log::warn!("Attachment download for {id} failed: {e:#}");
        }
        if icon && let Err(e) = download_icon(&app2, &id).await {
            log::warn!("Icon download for {id} failed: {e:#}");
        }
        app2.downloads.lock().remove(&id);
    });
    downloads.insert(key, handle.abort_handle());
}

/// Cancels a running attachment download, resetting its progress.
pub fn cancel(app: &Arc<App>, notification_id: &str) {
    if let Some(h) = app.downloads.lock().remove(notification_id) {
        h.abort();
    }
    let Some(mut n) = app.repository.get_notification(notification_id) else {
        return;
    };
    if let Some(a) = n.attachment.as_mut()
        && a.content_uri.is_none()
    {
        a.progress = ATTACHMENT_PROGRESS_NONE;
        let path = app.paths.attachments_dir().join(partial_name(&n.id));
        let _ = std::fs::remove_file(path);
        save(app, &n);
    }
    let _ = &mut n;
}

fn partial_name(id: &str) -> String {
    format!(".{id}.part")
}

fn save(app: &Arc<App>, n: &Notification) {
    app.repository.update_notification(n);
    if let Some(s) = app.repository.get_subscription(n.subscription_id) {
        let (app, n) = (app.clone(), n.clone());
        app.clone()
            .spawn(async move { crate::dispatcher::update(&app, &s, &n).await });
    }
}

fn request(app: &App, url: &str, long: bool) -> reqwest::RequestBuilder {
    let base = extract_base_url(url);
    let user = app.repository.get_user(&base);
    let headers =
        crate::http::request_headers(user.as_ref(), &app.repository.get_custom_headers_for(&base));
    let client = if long {
        crate::http::long_call_client(&app.repository, &base)
    } else {
        crate::http::default_client(&app.repository, &base)
    };
    client.get(url).headers(headers)
}

async fn download_attachment(
    app: &Arc<App>,
    notification_id: &str,
    user_action: bool,
) -> Result<()> {
    let Some(mut n) = app.repository.get_notification(notification_id) else {
        return Ok(());
    };
    let Some(attachment) = n.attachment.clone() else {
        return Ok(());
    };
    log::debug!("Downloading attachment from {}", attachment.url);
    let dir = app.paths.attachments_dir();
    tokio::fs::create_dir_all(&dir).await?;
    let partial = dir.join(partial_name(&n.id));

    let result: Result<()> = async {
        let response = request(app, &attachment.url, true).send().await?;
        if !response.status().is_success() {
            return Err(anyhow!(
                "Unexpected response: {}",
                response.status().as_u16()
            ));
        }
        let size = response
            .content_length()
            .map(|s| s as i64)
            .or(attachment.size);
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(String::from)
            .or_else(|| {
                mime_guess::from_path(&attachment.url)
                    .first()
                    .map(|m| m.to_string())
            })
            .or(attachment.type_.clone());
        if let Some(a) = n.attachment.as_mut() {
            a.size = size;
            a.type_ = content_type;
        }
        save(app, &n);

        let max = app.repository.get_auto_download_max_size();
        if !user_action {
            if max == AUTO_DOWNLOAD_NEVER {
                return Ok(());
            }
            if max != AUTO_DOWNLOAD_ALWAYS && size.is_some_and(|s| s > max) {
                log::debug!("Attachment size {size:?} exceeds max auto-download size {max}");
                return Ok(());
            }
        }
        let limit = if user_action || max == AUTO_DOWNLOAD_ALWAYS {
            None
        } else {
            Some(max)
        };

        let mut file = tokio::fs::File::create(&partial).await?;
        let mut stream = response.bytes_stream();
        let mut copied: i64 = 0;
        let mut last = Instant::now() - PROGRESS_INTERVAL;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if last.elapsed() >= PROGRESS_INTERVAL {
                let progress = match size {
                    Some(s) if s > 0 => ((copied as f64 / s as f64) * 100.0) as i32,
                    _ => ATTACHMENT_PROGRESS_INDETERMINATE,
                };
                if let Some(a) = n.attachment.as_mut() {
                    a.progress = progress.min(99);
                }
                save(app, &n);
                last = Instant::now();
            }
            if limit.is_some_and(|l| copied + chunk.len() as i64 > l) {
                return Err(anyhow!("Attachment is longer than max download size."));
            }
            file.write_all(&chunk).await?;
            copied += chunk.len() as i64;
        }
        file.flush().await?;
        drop(file);
        let target = ensure_safe_new_file(&dir, &attachment.name)?;
        tokio::fs::rename(&partial, &target).await?;
        log::debug!("Attachment download done: {}", target.display());
        if let Some(a) = n.attachment.as_mut() {
            a.size = Some(copied);
            a.content_uri = Some(file_uri(&target));
            a.progress = ATTACHMENT_PROGRESS_DONE;
        }
        save(app, &n);
        Ok(())
    }
    .await;

    if let Err(e) = &result {
        let _ = tokio::fs::remove_file(&partial).await;
        if let Some(a) = n.attachment.as_mut() {
            a.progress = ATTACHMENT_PROGRESS_FAILED;
        }
        save(app, &n);
        app.toast(trf(
            "detail_item_download_failed",
            &[&crate::api::root_message(e)],
        ));
    }
    result
}

async fn download_icon(app: &Arc<App>, notification_id: &str) -> Result<()> {
    let Some(mut n) = app.repository.get_notification(notification_id) else {
        return Ok(());
    };
    let Some(url) = n
        .icon
        .as_ref()
        .and_then(|i| i.url.clone())
        .filter(|u| !u.is_empty())
    else {
        return Ok(());
    };
    let dir = app.paths.icons_dir();
    tokio::fs::create_dir_all(&dir).await?;
    let file = dir.join(sha256_hex(&url));
    let fresh = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age < ICON_MAX_CACHE);
    if !fresh {
        let max = match app.repository.get_auto_download_max_size() {
            AUTO_DOWNLOAD_NEVER | AUTO_DOWNLOAD_ALWAYS => ICON_DEFAULT_MAX_SIZE_BYTES,
            m => m.min(ICON_MAX_SIZE_BYTES),
        };
        log::debug!("Downloading icon from {url}");
        let result: Result<bool> = async {
            let response = request(app, &url, false).send().await?;
            if !response.status().is_success() {
                return Err(anyhow!(
                    "Unexpected response: {}",
                    response.status().as_u16()
                ));
            }
            if response.content_length().is_some_and(|l| l as i64 > max) {
                log::debug!("Icon too large, not downloading");
                return Ok(false);
            }
            let mut out = tokio::fs::File::create(&file).await?;
            let mut stream = response.bytes_stream();
            let mut copied = 0i64;
            while let Some(chunk) = stream.next().await {
                let chunk = chunk?;
                if copied + chunk.len() as i64 > max {
                    return Err(anyhow!("Icon is longer than max download size"));
                }
                out.write_all(&chunk).await?;
                copied += chunk.len() as i64;
            }
            out.flush().await?;
            Ok(true)
        }
        .await;
        match result {
            Ok(true) => {}
            Ok(false) => return Ok(()),
            Err(e) => {
                let _ = tokio::fs::remove_file(&file).await;
                return Err(e);
            }
        }
    }
    if let Some(i) = n.icon.as_mut() {
        i.content_uri = Some(file_uri(&file));
    }
    save(app, &n);
    Ok(())
}

/// Periodic cleanup: deletes attachments of deleted notifications, unused icons and expired
/// notifications. Ported from `work/DeleteWorker.kt`.
pub async fn delete_expired(app: &Arc<App>) {
    const HARD_DELETE_AFTER_SECONDS: i64 = 4 * 30 * 24 * 60 * 60;
    let repo = &app.repository;
    // Icons
    let active: std::collections::HashSet<String> = repo
        .db
        .list_active_icon_uris()
        .unwrap_or_default()
        .into_iter()
        .collect();
    if let Ok(entries) = std::fs::read_dir(app.paths.icons_dir()) {
        for e in entries.flatten() {
            let uri = file_uri(&e.path());
            if !active.contains(&uri) {
                log::debug!("Deleting unused icon {}", e.path().display());
                let _ = std::fs::remove_file(e.path());
                let _ = repo.db.clear_icon_uri(&uri);
            }
        }
    }
    // Attachments
    for mut n in repo.db.list_deleted_with_attachments().unwrap_or_default() {
        if let Some(a) = n.attachment.as_mut() {
            if let Some(p) = a.content_uri.as_deref().and_then(path_from_uri) {
                log::debug!(
                    "Deleting attachment for notification {}: {}",
                    n.id,
                    p.display()
                );
                let _ = std::fs::remove_file(p);
            }
            a.content_uri = None;
            a.progress = ATTACHMENT_PROGRESS_DELETED;
        }
        let _ = repo.db.update_notification(&n);
    }
    // Notifications
    for s in repo.get_subscriptions() {
        let delete_after = if s.auto_delete == crate::repository::AUTO_DELETE_USE_GLOBAL {
            repo.get_auto_delete_seconds()
        } else {
            s.auto_delete
        };
        if delete_after == crate::repository::AUTO_DELETE_NEVER {
            continue;
        }
        let _ = repo
            .db
            .mark_as_deleted_if_older_than(s.id, now_secs() - delete_after);
        let _ = repo
            .db
            .remove_notifications_if_older_than(s.id, now_secs() - HARD_DELETE_AFTER_SECONDS);
    }
    repo.notify_changed();
}
