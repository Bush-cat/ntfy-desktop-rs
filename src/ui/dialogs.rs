//! Generic dialogs: list chooser, alerts, mute, form dialogs (users, headers, default server,
//! certificates) and the connection error dialog.

use super::{Ui, model};
use crate::repository::ConnectionErrorKind;
use crate::strings::{tr, trf};
use crate::util::*;
use crate::{Dialogs, FormField, InfoRow, MenuEntry};
use slint::{ComponentHandle, SharedString};
use std::cell::RefCell;
use std::rc::Rc;

/// Form dialog definition: Rust owns the field values and re-renders the form on every edit.
#[derive(Default)]
pub struct Form {
    pub title: String,
    pub description: String,
    pub fields: Vec<FormField>,
    pub infos: Vec<InfoRow>,
    pub warning: String,
    pub banner: Option<(String, String)>,
    pub actions: Vec<MenuEntry>,
    pub overflow: Vec<MenuEntry>,
    pub error: String,
    pub back_arrow: bool,
    pub busy: bool,
}

pub fn field(key: &str, label: String, text: &str) -> FormField {
    FormField {
        key: key.into(),
        label: label.into(),
        placeholder: SharedString::new(),
        text: text.into(),
        password: false,
        error: SharedString::new(),
        enabled: true,
    }
}

pub fn info(label: String, value: String, mono: bool) -> InfoRow {
    InfoRow {
        label: label.into(),
        value: value.into(),
        mono,
    }
}

pub fn action(id: &str, title: String, visible: bool, enabled: bool) -> MenuEntry {
    MenuEntry {
        id: id.into(),
        title: title.into(),
        icon: Default::default(),
        visible,
        enabled,
    }
}

/// Controller for a form dialog
pub trait FormController {
    /// Builds the form from current values
    fn render(&self, ui: &Rc<Ui>) -> Form;
    /// A field was edited
    fn edited(&mut self, ui: &Rc<Ui>, key: &str, value: &str);
    /// A toolbar action was clicked; return true to close
    fn action(&mut self, ui: &Rc<Ui>, id: &str) -> bool;
    /// The close/back icon was clicked; return true to close
    fn close(&mut self, _ui: &Rc<Ui>) -> bool {
        true
    }
}

#[derive(Default)]
pub struct State {
    form: RefCell<Option<Box<dyn FormController>>>,
    conn_filter: RefCell<Option<String>>,
    conn_selected: RefCell<String>,
}

pub fn init(ui: &Rc<Ui>) {
    let d = ui.window.global::<Dialogs>();
    let w = ui.weak();
    d.on_list_chosen(move |i| {
        if let Some(ui) = w.upgrade() {
            ui.window.global::<Dialogs>().set_list_visible(false);
            if let Some(f) = ui.list_action.borrow_mut().take() {
                f(&ui, i as usize);
            }
        }
    });
    let w = ui.weak();
    d.on_list_cancel(move || {
        if let Some(ui) = w.upgrade() {
            ui.window.global::<Dialogs>().set_list_visible(false);
            ui.list_action.borrow_mut().take();
        }
    });
    let w = ui.weak();
    d.on_alert_result(move |ok| {
        if let Some(ui) = w.upgrade() {
            ui.window.global::<Dialogs>().set_alert_visible(false);
            if let Some(f) = ui.alert_action.borrow_mut().take() {
                f(&ui, ok);
            }
        }
    });
    let w = ui.weak();
    d.on_mute_chosen(move |i| {
        if let Some(ui) = w.upgrade() {
            ui.window.global::<Dialogs>().set_mute_visible(false);
            let minutes = [30, 60, 120, 480, 2, 1][i.clamp(0, 5) as usize];
            let t = muted_until_from_choice(minutes);
            match *ui.mute_target.borrow() {
                None => super::main_list::set_global_muted_until(&ui, t),
                Some(id) => super::detail::set_muted_until(&ui, id, t),
            }
        }
    });
    let w = ui.weak();
    d.on_form_edited(move |key, value| {
        if let Some(ui) = w.upgrade() {
            let mut c = ui.dialogs.form.borrow_mut().take();
            if let Some(c) = c.as_mut() {
                c.edited(&ui, &key, &value);
            }
            if ui.dialogs.form.borrow().is_none() {
                *ui.dialogs.form.borrow_mut() = c;
            }
            render_form(&ui, false);
        }
    });
    let w = ui.weak();
    d.on_form_action(move |id| {
        if let Some(ui) = w.upgrade() {
            let mut c = ui.dialogs.form.borrow_mut().take();
            let close = c.as_mut().is_some_and(|c| c.action(&ui, &id));
            if ui.dialogs.form.borrow().is_none() {
                *ui.dialogs.form.borrow_mut() = c;
            }
            if close {
                close_form(&ui);
            } else {
                render_form(&ui, true);
            }
        }
    });
    let w = ui.weak();
    d.on_form_close(move || {
        if let Some(ui) = w.upgrade() {
            let mut c = ui.dialogs.form.borrow_mut().take();
            let close = c.as_mut().is_none_or(|c| c.close(&ui));
            if ui.dialogs.form.borrow().is_none() {
                *ui.dialogs.form.borrow_mut() = c;
            }
            if close {
                close_form(&ui);
            } else {
                render_form(&ui, true);
            }
        }
    });

    let w = ui.weak();
    d.on_conn_close(move || {
        if let Some(ui) = w.upgrade() {
            ui.window.global::<Dialogs>().set_conn_visible(false);
        }
    });
    let w = ui.weak();
    d.on_conn_select(move |url| {
        if let Some(ui) = w.upgrade() {
            *ui.dialogs.conn_selected.borrow_mut() = url.to_string();
            render_connection_error(&ui);
        }
    });
    let w = ui.weak();
    d.on_conn_retry(move || {
        if let Some(ui) = w.upgrade() {
            for url in connection_error_urls(&ui) {
                ui.app
                    .repository
                    .increment_connection_force_reconnect_version(&url);
            }
        }
    });
    let w = ui.weak();
    d.on_conn_copy(move || {
        if let Some(ui) = w.upgrade() {
            let url = ui.dialogs.conn_selected.borrow().clone();
            let details = ui.app.repository.get_connection_details_for(&url);
            let (msg, stack) = details
                .error
                .map(|e| (e.message, e.details))
                .unwrap_or_default();
            let stack = if stack.is_empty() {
                "No stack trace available".to_string()
            } else {
                stack
            };
            super::copy_to_clipboard(&format!(
                "Server: {url}\nError: {msg}\n\nStack trace:\n{stack}"
            ));
            ui.toast(tr("common_copied_to_clipboard"));
        }
    });
}

/// Opens a form dialog driven by `controller`.
pub fn open_form(ui: &Rc<Ui>, controller: Box<dyn FormController>) {
    *ui.dialogs.form.borrow_mut() = Some(controller);
    render_form(ui, true);
    ui.window.global::<Dialogs>().set_form_visible(true);
}

pub fn close_form(ui: &Rc<Ui>) {
    ui.window.global::<Dialogs>().set_form_visible(false);
    ui.dialogs.form.borrow_mut().take();
    ui.refresh();
}

/// Re-renders the form. If `full` is false, field texts are not reset (avoids cursor jumps).
pub fn render_form(ui: &Rc<Ui>, full: bool) {
    let form = match ui.dialogs.form.borrow().as_ref() {
        Some(c) => c.render(ui),
        None => return,
    };
    let d = ui.window.global::<Dialogs>();
    d.set_form_title(form.title.into());
    d.set_form_description(form.description.into());
    d.set_form_warning(form.warning.into());
    d.set_form_banner_title(
        form.banner
            .as_ref()
            .map(|b| b.0.clone())
            .unwrap_or_default()
            .into(),
    );
    d.set_form_banner_text(
        form.banner
            .as_ref()
            .map(|b| b.1.clone())
            .unwrap_or_default()
            .into(),
    );
    d.set_form_actions(model(form.actions));
    d.set_form_overflow(model(form.overflow));
    d.set_form_error(form.error.into());
    d.set_form_back_arrow(form.back_arrow);
    d.set_form_busy(form.busy);
    d.set_form_infos(model(form.infos));
    use slint::Model;
    let current = d.get_form_fields();
    let same_shape = current.row_count() == form.fields.len()
        && current
            .iter()
            .zip(form.fields.iter())
            .all(|(a, b)| a.key == b.key);
    if full || !same_shape {
        d.set_form_fields(model(form.fields));
    } else if let Some(vm) = current
        .as_any()
        .downcast_ref::<slint::VecModel<FormField>>()
    {
        // Update everything except the text, which the TextField owns while editing
        for (i, f) in form.fields.into_iter().enumerate() {
            let old = vm.row_data(i).unwrap();
            let new = FormField {
                text: old.text.clone(),
                ..f
            };
            if old != new {
                vm.set_row_data(i, new);
            }
        }
    }
}

// Connection error dialog

pub fn open_connection_error(ui: &Rc<Ui>, base_url: Option<String>) {
    *ui.dialogs.conn_filter.borrow_mut() = base_url;
    let urls = connection_error_urls(ui);
    let Some(first) = urls.first() else { return };
    *ui.dialogs.conn_selected.borrow_mut() = first.clone();
    render_connection_error(ui);
    ui.window.global::<Dialogs>().set_conn_visible(true);
}

fn connection_error_urls(ui: &Ui) -> Vec<String> {
    let filter = ui.dialogs.conn_filter.borrow().clone();
    let mut urls: Vec<String> = ui
        .app
        .repository
        .get_connection_details()
        .into_iter()
        .filter(|(u, d)| d.has_error() && filter.as_ref().is_none_or(|f| f == u))
        .map(|(u, _)| u)
        .collect();
    urls.sort();
    urls
}

fn render_connection_error(ui: &Rc<Ui>) {
    let d = ui.window.global::<Dialogs>();
    let urls = connection_error_urls(ui);
    if urls.is_empty() {
        d.set_conn_visible(false);
        return;
    }
    if !urls.contains(&ui.dialogs.conn_selected.borrow()) {
        *ui.dialogs.conn_selected.borrow_mut() = urls[0].clone();
    }
    let url = ui.dialogs.conn_selected.borrow().clone();
    d.set_conn_urls(model(urls.iter().map(SharedString::from).collect()));
    d.set_conn_url(url.clone().into());
    d.set_conn_message(trf("connection_error_dialog_message", &[&url]).into());
    let details = ui.app.repository.get_connection_details_for(&url);
    let countdown = if details.next_retry_time > 0 {
        let remaining = (details.next_retry_time - now_millis()) / 1000;
        if remaining > 0 {
            trf("connection_error_dialog_retry_countdown", &[&remaining])
        } else {
            tr("connection_error_dialog_retrying")
        }
    } else {
        String::new()
    };
    d.set_conn_countdown(countdown.into());
    match details.error {
        Some(e) => {
            let text = match e.kind {
                ConnectionErrorKind::ConnectionRefused => {
                    tr("connection_error_dialog_connection_refused")
                }
                ConnectionErrorKind::WebSocketNotSupported => {
                    tr("connection_error_dialog_websocket_not_supported")
                }
                ConnectionErrorKind::NotAuthorized => tr("connection_error_dialog_not_authorized"),
                ConnectionErrorKind::Other => e.message.clone(),
            };
            d.set_conn_error(text.into());
            d.set_conn_stack(e.details.into());
        }
        None => {
            d.set_conn_error("".into());
            d.set_conn_stack("".into());
        }
    }
}

pub fn tick(ui: &Rc<Ui>) {
    if ui.window.global::<Dialogs>().get_conn_visible() {
        render_connection_error(ui);
    }
}

pub fn refresh(ui: &Rc<Ui>) {
    if ui.window.global::<Dialogs>().get_conn_visible() {
        render_connection_error(ui);
    }
}
