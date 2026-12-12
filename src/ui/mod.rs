//! UI controller: binds the Slint UI to the repository and services.

mod add;
mod detail;
mod dialogs;
mod main_list;
mod publish;
mod settings;
mod share;

use crate::MainWindow;
use crate::app::{App, UiEvent};
use crate::strings::{tr, trf};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

static WINDOW_ACTIVE: AtomicBool = AtomicBool::new(false);

/// True if the main window is visible and focused (no popups for the open topic then).
pub fn is_window_active() -> bool {
    WINDOW_ACTIVE.load(Ordering::Relaxed)
}

/// Copies text to the clipboard (must be called on any thread; uses arboard).
pub fn copy_to_clipboard(text: &str) {
    let text = text.to_string();
    // Clipboard ownership on X11/Wayland requires a living owner; keep it in a background thread briefly
    std::thread::spawn(move || match arboard::Clipboard::new() {
        Ok(mut c) => {
            #[cfg(target_os = "linux")]
            {
                use arboard::SetExtLinux;
                let _ = c
                    .set()
                    .wait_until(std::time::Instant::now() + std::time::Duration::from_secs(60))
                    .text(text);
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = c.set_text(text);
            }
        }
        Err(e) => log::warn!("Clipboard unavailable: {e}"),
    });
}

/// What the "back" navigation should do, and which settings sub-screen is shown.
#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Main,
    Detail(i64),
    Settings(settings::SettingsScreen),
    Share,
}

/// Pending confirmation dialog action
pub type AlertAction = Box<dyn FnOnce(&Rc<Ui>, bool)>;
/// Pending list dialog action
pub type ListAction = Box<dyn FnOnce(&Rc<Ui>, usize)>;
/// Toast action button handler
pub type ToastAction = Box<dyn FnOnce(&Rc<Ui>)>;

pub struct Ui {
    pub app: Arc<App>,
    pub window: MainWindow,
    pub tray: RefCell<Option<std::sync::Arc<crate::tray::Tray>>>,
    tray_state: RefCell<Option<String>>,
    tray_dark: std::cell::Cell<bool>,
    pub stack: RefCell<Vec<Screen>>,
    pub alert_action: RefCell<Option<AlertAction>>,
    pub list_action: RefCell<Option<ListAction>>,
    pub mute_target: RefCell<Option<i64>>, // None = global, Some(id) = subscription
    pub main: main_list::State,
    pub detail: detail::State,
    pub add: add::State,
    pub publish: publish::State,
    pub share: share::State,
    pub dialogs: dialogs::State,
    toast_timer: slint::Timer,
    toast_action: RefCell<Option<ToastAction>>,
    tick_timer: slint::Timer,
    language_version: RefCell<i32>,
}

/// Characters missing from Roboto fall back to the system UI / sans-serif fonts, where text fonts like DejaVu Sans
/// cover many emojis (☀ ⚠ ⚙ ✔ ❄ …) as black outline symbols. Like Android, put the color emoji font first in that
/// fallback chain so these look the same as in the Android app.
fn prefer_color_emoji_font() {
    use slint::fontique_012::fontique::GenericFamily;
    let mut collection = slint::fontique_012::shared_collection();
    let emoji: Vec<_> = collection.generic_families(GenericFamily::Emoji).collect();
    if emoji.is_empty() {
        log::debug!("No emoji font found");
        return;
    }
    for generic in [GenericFamily::SystemUi, GenericFamily::SansSerif] {
        let rest: Vec<_> = collection
            .generic_families(generic)
            .filter(|f| !emoji.contains(f))
            .collect();
        collection.set_generic_families(generic, emoji.iter().copied().chain(rest));
    }
}

impl Ui {
    pub fn new(app: Arc<App>) -> Result<Rc<Self>, slint::PlatformError> {
        let window = MainWindow::new()?;
        // The Wayland app_id / X11 WM_CLASS must match the desktop file (ntfy-desktop-rs.desktop), otherwise the
        // compositor cannot find our icon and shows a generic one. Needs an existing Slint context and must
        // happen before the window is shown.
        if let Err(e) = slint::set_xdg_app_id(crate::util::APP_ID) {
            log::warn!("Cannot set app id: {e}");
        }
        prefer_color_emoji_font();
        let ui = Rc::new(Self {
            app,
            window,
            tray: RefCell::new(None),
            tray_state: RefCell::new(None),
            tray_dark: std::cell::Cell::new(false),
            stack: RefCell::new(vec![Screen::Main]),
            alert_action: RefCell::new(None),
            list_action: RefCell::new(None),
            mute_target: RefCell::new(None),
            main: Default::default(),
            detail: Default::default(),
            add: Default::default(),
            publish: Default::default(),
            share: Default::default(),
            dialogs: Default::default(),
            toast_timer: slint::Timer::default(),
            toast_action: RefCell::new(None),
            tick_timer: slint::Timer::default(),
            language_version: RefCell::new(0),
        });
        ui.init();
        Ok(ui)
    }

    pub fn weak(self: &Rc<Self>) -> std::rc::Weak<Self> {
        Rc::downgrade(self)
    }

    fn init(self: &Rc<Self>) {
        let w = &self.window;
        w.global::<crate::T>()
            .on_translate(|key, _| translate(&key).into());
        w.global::<crate::T>().on_translate_styled(|key, _| {
            let raw = tr(&key);
            let raw = if key == "detail_how_to_link" || key == "main_how_to_link" {
                linkify_how_to(&raw)
            } else {
                raw
            };
            crate::markdown::styled_text_raw(&crate::strings::html_to_markdown(&raw))
        });
        self.apply_theme();

        let weak = self.weak();
        w.global::<crate::AppState>().on_link_clicked(move |url| {
            if let Some(ui) = weak.upgrade() {
                ui.open_link(&url);
            }
        });
        let weak = self.weak();
        w.global::<crate::AppState>()
            .on_toast_action_clicked(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.window
                        .global::<crate::AppState>()
                        .set_toast_visible(false);
                    if let Some(a) = ui.toast_action.borrow_mut().take() {
                        a(&ui);
                    }
                }
            });
        let weak = self.weak();
        w.global::<crate::AppState>()
            .on_key_pressed(move |key, ctrl, _shift| {
                weak.upgrade().is_some_and(|ui| ui.on_key(&key, ctrl))
            });

        let weak = self.weak();
        w.window().on_close_requested(move || {
            let Some(ui) = weak.upgrade() else {
                return slint::CloseRequestResponse::HideWindow;
            };
            ui.on_window_hidden();
            let size = ui
                .window
                .window()
                .size()
                .to_logical(ui.window.window().scale_factor());
            ui.app.repository.set_window_size(size.width, size.height);
            if ui.app.repository.get_close_to_tray() && ui.has_tray() {
                slint::CloseRequestResponse::HideWindow
            } else {
                let _ = slint::quit_event_loop();
                slint::CloseRequestResponse::HideWindow
            }
        });

        // Drag & drop files from the file manager: publish to the open topic, or share
        {
            use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
            let weak = self.weak();
            self.window.window().on_winit_window_event(move |_, event| {
                if let WindowEvent::DroppedFile(path) = event {
                    if let Some(ui) = weak.upgrade() {
                        let path = path.clone();
                        let weak = ui.weak();
                        // Defer: we're inside the winit event handler
                        slint::Timer::single_shot(
                            std::time::Duration::from_millis(10),
                            move || {
                                if let Some(ui) = weak.upgrade() {
                                    ui.on_file_dropped(path);
                                }
                            },
                        );
                    }
                    return EventResult::PreventDefault;
                }
                EventResult::Propagate
            });
        }

        dialogs::init(self);
        main_list::init(self);
        detail::init(self);
        settings::init(self);
        add::init(self);
        publish::init(self);
        share::init(self);
        self.init_tray();

        // Refresh UI on data changes (debounced on the UI thread)
        let mut rx = self.app.repository.subscribe_changes();
        let weak = self.window.as_weak();
        self.app.spawn(async move {
            while rx.changed().await.is_ok() {
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                rx.mark_unchanged();
                let _ = weak.upgrade_in_event_loop(|w| {
                    UI.with(|ui| {
                        if let Some(ui) = ui.borrow().as_ref() {
                            ui.refresh();
                        }
                    });
                    let _ = w;
                });
            }
        });

        // Periodic tick: countdowns, mute expiry, focus tracking
        let weak = self.weak();
        self.tick_timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_secs(1),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.tick();
                }
            },
        );
        self.refresh();
    }

    pub fn apply_theme(&self) {
        let mode = self.app.repository.get_dark_mode();
        self.window.global::<crate::Theme>().set_mode(match mode {
            1 => 1,
            2 => 2,
            _ => 0,
        });
    }

    /// Re-applies the language (all bound strings are re-evaluated).
    pub fn apply_language(self: &Rc<Self>) {
        crate::strings::select_locale(&self.app.repository.get_language());
        let v = {
            let mut v = self.language_version.borrow_mut();
            *v += 1;
            *v
        };
        self.window.global::<crate::T>().set_version(v);
        self.update_tray();
        self.refresh();
    }

    fn tray_labels() -> crate::tray::Labels {
        crate::tray::Labels {
            show: tr("tray_show"),
            mute: tr("tray_mute"),
            unmute: tr("tray_unmute"),
            settings: tr("main_menu_settings_title"),
            quit: tr("main_menu_quit"),
        }
    }

    fn init_tray(self: &Rc<Self>) {
        let app = self.app.clone();
        let cache = self.app.paths.cache_dir.clone();
        let labels = Self::tray_labels();
        self.run(
            async move {
                let dark = crate::tray::panel_is_dark(app.dbus.get()).await;
                let sink = app.clone();
                let r = crate::tray::Tray::spawn(dark, labels, &cache, move |e| {
                    sink.send_ui(UiEvent::Tray(e))
                })
                .await;
                (r, dark)
            },
            |ui, (r, dark)| match r {
                Ok(tray) => {
                    *ui.tray.borrow_mut() = Some(std::sync::Arc::new(tray));
                    *ui.tray_state.borrow_mut() = None;
                    ui.tray_dark.set(dark);
                    ui.update_tray();
                }
                Err(e) => {
                    log::warn!("System tray not available: {e}");
                    // Without a tray there is no way to get the window back, so make sure it is visible
                    ui.show_window();
                }
            },
        );
    }

    fn on_tray_event(self: &Rc<Self>, e: crate::tray::TrayEvent) {
        use crate::tray::TrayEvent;
        match e {
            TrayEvent::Show(token) => self.raise_window(token.as_deref()),
            TrayEvent::ToggleMute => {
                let repo = &self.app.repository;
                if repo.get_global_muted_until() == 0 {
                    repo.set_global_muted_until(1);
                    self.toast(tr("notification_dialog_muted_forever_toast_message"));
                } else {
                    repo.set_global_muted_until(0);
                    self.toast(tr("notification_dialog_enabled_toast_message"));
                }
                self.refresh();
            }
            TrayEvent::Settings => {
                self.show_window();
                self.navigate(Screen::Settings(settings::SettingsScreen::Main));
            }
            TrayEvent::Quit => {
                let _ = slint::quit_event_loop();
            }
        }
    }

    pub fn has_tray(&self) -> bool {
        self.tray.borrow().is_some()
    }

    pub fn update_tray(&self) {
        let Some(tray) = self.tray.borrow().clone() else {
            return;
        };
        let muted = self.app.repository.get_global_muted_until() != 0;
        let new: i64 = self
            .app
            .repository
            .get_subscriptions()
            .iter()
            .filter(|s| s.up_app_id.is_none())
            .map(|s| s.new_count)
            .sum();
        let tip = if new > 0 {
            format!("ntfy – {}", trf("tray_tooltip_new", &[&new]))
        } else {
            "ntfy".to_string()
        };
        let labels = Self::tray_labels();
        let key = format!(
            "{tip}|{muted}|{}|{}|{}",
            labels.show,
            labels.mute,
            self.tray_dark.get()
        );
        if self.tray_state.borrow().as_deref() == Some(key.as_str()) {
            return;
        }
        *self.tray_state.borrow_mut() = Some(key);
        let dark = self.tray_dark.get();
        self.app
            .spawn(async move { tray.update(tip, muted, labels, dark).await });
    }

    pub fn show_window(self: &Rc<Self>) {
        let _ = self.window.show();
        use slint::winit_030::WinitWindowAccessor;
        self.window.window().with_winit_window(|w| {
            w.set_minimized(false);
            w.focus_window();
        });
        self.on_window_shown();
    }

    /// Shows the window and brings it to the front, also when it is minimized or behind other windows.
    /// On Wayland this needs an XDG activation token from the user action (e.g. the tray click).
    pub fn raise_window(self: &Rc<Self>, token: Option<&str>) {
        let was_visible = self.window.window().is_visible();
        self.show_window();
        if !was_visible {
            return; // newly mapped windows are focused by the compositor
        }
        // Re-mapping the window makes the compositor treat it as new: it is unminimized, raised and focused.
        let _ = self.window.hide();
        let _ = self.window.show();
        // Additionally pass the activation token from the tray host, for compositors that require one
        // to focus an existing window.
        if let Some(token) = token {
            use slint::winit_030::WinitWindowAccessor;
            self.window
                .window()
                .with_winit_window(|w| crate::activation::activate(w, token));
        }
    }

    fn on_window_shown(self: &Rc<Self>) {
        if let Some(Screen::Detail(id)) = self.current() {
            self.app.repository.set_detail_view_subscription_id(id);
            detail::on_resume(self);
        }
    }

    fn on_window_hidden(self: &Rc<Self>) {
        WINDOW_ACTIVE.store(false, Ordering::Relaxed);
        if let Some(Screen::Detail(id)) = self.current() {
            self.app.repository.mark_all_as_read(id);
            self.app.repository.set_detail_view_subscription_id(0);
        }
    }

    fn tick(self: &Rc<Self>) {
        use slint::winit_030::WinitWindowAccessor;
        let active = self.window.window().is_visible()
            && self
                .window
                .window()
                .with_winit_window(|w| w.has_focus())
                .unwrap_or(false);
        let was = WINDOW_ACTIVE.swap(active, Ordering::Relaxed);
        if active
            && !was
            && let Some(Screen::Detail(_)) = self.current()
        {
            detail::on_resume(self);
        }
        // Follow panel light/dark changes for the fallback tray pixmap (named icons are recolored by Plasma)
        if self.has_tray() && crate::util::now_secs() % 10 == 0 {
            let app = self.app.clone();
            self.run(
                async move { crate::tray::panel_is_dark(app.dbus.get()).await },
                |ui, dark| {
                    if dark != ui.tray_dark.get() {
                        ui.tray_dark.set(dark);
                        ui.update_tray();
                    }
                },
            );
        }
        dialogs::tick(self);
        main_list::tick(self);
        detail::tick(self);
    }

    pub fn current(&self) -> Option<Screen> {
        self.stack.borrow().last().cloned()
    }

    pub fn navigate(self: &Rc<Self>, screen: Screen) {
        self.leave_current();
        if let Screen::Settings(_) = &screen {
            // Settings screens stack on top of whatever is shown
        }
        if screen == Screen::Main {
            self.stack.borrow_mut().truncate(1);
        } else {
            self.stack.borrow_mut().push(screen);
        }
        self.enter_current();
    }

    /// Replaces the stack top (used when switching between topics)
    pub fn replace_top(self: &Rc<Self>, screen: Screen) {
        self.leave_current();
        {
            let mut s = self.stack.borrow_mut();
            if s.len() > 1 {
                s.pop();
            }
            s.push(screen);
        }
        self.enter_current();
    }

    pub fn back(self: &Rc<Self>) {
        if self.stack.borrow().len() <= 1 {
            return;
        }
        self.leave_current();
        self.stack.borrow_mut().pop();
        self.enter_current();
    }

    fn leave_current(self: &Rc<Self>) {
        if let Some(Screen::Detail(id)) = self.current() {
            detail::on_leave(self, id);
        }
    }

    fn enter_current(self: &Rc<Self>) {
        let page = match self.current().unwrap_or(Screen::Main) {
            Screen::Main => "main",
            Screen::Detail(id) => {
                detail::on_enter(self, id);
                "detail"
            }
            Screen::Settings(s) => {
                settings::show(self, s);
                "settings"
            }
            Screen::Share => "share",
        };
        self.window
            .global::<crate::AppState>()
            .set_page(page.into());
        self.refresh();
    }

    /// Refreshes whatever is visible.
    pub fn refresh(self: &Rc<Self>) {
        main_list::refresh(self);
        match self.current() {
            Some(Screen::Detail(_)) => detail::refresh(self),
            Some(Screen::Settings(s)) => settings::refresh(self, &s),
            _ => {}
        }
        dialogs::refresh(self);
        self.update_tray();
    }

    pub fn toast(self: &Rc<Self>, msg: impl Into<String>) {
        self.toast_with_action(msg, "", None);
    }

    pub fn toast_with_action(
        self: &Rc<Self>,
        msg: impl Into<String>,
        action: &str,
        f: Option<ToastAction>,
    ) {
        let msg = msg.into();
        if msg.is_empty() {
            return;
        }
        let g = self.window.global::<crate::AppState>();
        g.set_toast_text(msg.into());
        g.set_toast_action(action.into());
        g.set_toast_visible(true);
        *self.toast_action.borrow_mut() = f;
        let weak = self.weak();
        self.toast_timer.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(3500),
            move || {
                if let Some(ui) = weak.upgrade() {
                    ui.window
                        .global::<crate::AppState>()
                        .set_toast_visible(false);
                    ui.toast_action.borrow_mut().take();
                }
            },
        );
    }

    pub fn alert(
        self: &Rc<Self>,
        title: &str,
        message: &str,
        confirm: &str,
        cancel: &str,
        danger: bool,
        f: impl FnOnce(&Rc<Ui>, bool) + 'static,
    ) {
        let d = self.window.global::<crate::Dialogs>();
        d.set_alert_title(title.into());
        d.set_alert_message(message.into());
        d.set_alert_confirm(confirm.into());
        d.set_alert_cancel(cancel.into());
        d.set_alert_danger(danger);
        d.set_alert_mono(false);
        *self.alert_action.borrow_mut() = Some(Box::new(f));
        d.set_alert_visible(true);
    }

    pub fn choose(
        self: &Rc<Self>,
        title: &str,
        entries: Vec<String>,
        selected: Option<usize>,
        f: impl FnOnce(&Rc<Ui>, usize) + 'static,
    ) {
        let d = self.window.global::<crate::Dialogs>();
        d.set_list_title(title.into());
        d.set_list_entries(model(entries.into_iter().map(SharedString::from).collect()));
        d.set_list_selected(selected.map(|s| s as i32).unwrap_or(-1));
        *self.list_action.borrow_mut() = Some(Box::new(f));
        d.set_list_visible(true);
    }

    pub fn open_link(self: &Rc<Self>, url: &str) {
        crate::dispatcher::open_url(&self.app, url);
    }

    /// Runs a future on the tokio runtime and delivers the result to the UI thread.
    pub fn run<T: Send + 'static>(
        self: &Rc<Self>,
        fut: impl std::future::Future<Output = T> + Send + 'static,
        then: impl FnOnce(&Rc<Ui>, T) + 'static,
    ) {
        let weak = self.window.as_weak();
        let then = SendWrapper(Some(Box::new(then) as Box<dyn FnOnce(&Rc<Ui>, T)>));
        self.app.spawn(async move {
            let result = fut.await;
            let _ = weak.upgrade_in_event_loop(move |_| {
                let mut then = then;
                UI.with(|ui| {
                    if let (Some(ui), Some(f)) = (ui.borrow().as_ref(), then.0.take()) {
                        f(ui, result);
                    }
                });
            });
        });
    }

    fn on_file_dropped(self: &Rc<Self>, path: std::path::PathBuf) {
        log::debug!("File dropped: {}", path.display());
        match self.current() {
            Some(Screen::Detail(id))
                if !self.window.global::<crate::PublishStore>().get_visible() =>
            {
                publish::open_with_file(self, id, path);
            }
            _ => share::open(self, None, Some(path)),
        }
    }

    fn on_key(self: &Rc<Self>, key: &str, ctrl: bool) -> bool {
        if key == "\u{1b}" {
            match self.current() {
                Some(Screen::Main) | None => {
                    if self.main.selected.borrow().is_empty() {
                        return false;
                    }
                    main_list::clear_selection(self);
                }
                Some(Screen::Detail(_)) => {
                    if !self.detail.selected.borrow().is_empty() {
                        detail::clear_selection(self);
                    } else {
                        self.back();
                    }
                }
                _ => self.back(),
            }
            return true;
        }
        if ctrl {
            match key {
                "n" if self.current() == Some(Screen::Main) => {
                    add::open(self);
                    true
                }
                "r" => {
                    match self.current() {
                        Some(Screen::Main) => main_list::refresh_all(self),
                        Some(Screen::Detail(_)) => detail::refresh_poll(self),
                        _ => {}
                    }
                    true
                }
                "f" if matches!(self.current(), Some(Screen::Detail(_))) => {
                    self.window
                        .global::<crate::DetailStore>()
                        .set_search_active(true);
                    true
                }
                "," => {
                    self.navigate(Screen::Settings(settings::SettingsScreen::Main));
                    true
                }
                "q" => {
                    let _ = slint::quit_event_loop();
                    true
                }
                _ => false,
            }
        } else {
            false
        }
    }

    /// Handles events from background tasks.
    pub fn handle_event(self: &Rc<Self>, e: UiEvent) {
        match e {
            UiEvent::Toast(msg) => self.toast(msg),
            UiEvent::ShowMainWindow => self.show_window(),
            UiEvent::OpenSubscription(id) => {
                self.show_window();
                main_list::open_subscription(self, id);
            }
            UiEvent::OpenLink(url) => {
                self.show_window();
                main_list::open_deep_link(self, &url);
            }
            UiEvent::Share { text, file } => {
                self.show_window();
                share::open(self, text, file);
            }
            UiEvent::Quit => {
                let _ = slint::quit_event_loop();
            }
            UiEvent::Tray(e) => self.on_tray_event(e),
        }
    }
}

struct SendWrapper<T>(Option<T>);
unsafe impl<T> Send for SendWrapper<T> {}

thread_local! {
    pub static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
}

pub fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

/// Updates a VecModel in place if possible (keeps scroll position), else replaces it.
pub fn set_rows<T: Clone + PartialEq + 'static>(
    current: ModelRc<T>,
    rows: Vec<T>,
    set: impl FnOnce(ModelRc<T>),
) {
    if let Some(vm) = current.as_any().downcast_ref::<VecModel<T>>() {
        // Fast path: new rows were inserted at the top (new notification arrived)
        let old = vm.row_count();
        if rows.len() > old && old > 0 {
            let added = rows.len() - old;
            if vm.row_data(0).as_ref() == rows.get(added)
                && vm.row_data(old - 1).as_ref() == rows.last()
            {
                for (i, r) in rows.iter().take(added).enumerate() {
                    vm.insert(i, r.clone());
                }
                for (i, r) in rows.iter().enumerate().skip(added) {
                    if vm.row_data(i).as_ref() != Some(r) {
                        vm.set_row_data(i, r.clone());
                    }
                }
                return;
            }
        }
        for (i, r) in rows.iter().enumerate() {
            if i < old {
                if vm.row_data(i).as_ref() != Some(r) {
                    vm.set_row_data(i, r.clone());
                }
            } else {
                vm.push(r.clone());
            }
        }
        for _ in rows.len()..old {
            vm.remove(rows.len());
        }
        return;
    }
    set(model(rows));
}

/// Translation for keys used in .slint files. `_md` keys are HTML strings converted to Markdown.
pub fn translate(key: &str) -> String {
    if let Some(base) = key.strip_suffix("_md") {
        let raw = tr(base);
        let raw = if base == "detail_how_to_link" || base == "main_how_to_link" {
            linkify_how_to(&raw)
        } else {
            raw
        };
        return crate::strings::html_to_markdown(&raw);
    }
    tr(key)
}

/// Android used autoLink for these; we add links for "ntfy.sh" and "docs".
fn linkify_how_to(s: &str) -> String {
    s.replacen("ntfy.sh", "<a href=\"https://ntfy.sh\">ntfy.sh</a>", 1)
        .replacen("docs", "<a href=\"https://ntfy.sh/docs\">docs</a>", 1)
}

pub fn image_from_path(path: &std::path::Path, max: u32) -> Option<slint::Image> {
    let img = image::open(path).ok()?;
    let img = if img.width() > max || img.height() > max {
        img.thumbnail(max, max)
    } else {
        img
    };
    let rgba = img.to_rgba8();
    let buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    );
    Some(slint::Image::from_rgba8(buffer))
}

/// Decodes images in the background with a small in-memory cache keyed by path.
pub struct ImageCache {
    cache: RefCell<std::collections::HashMap<(String, u32), Option<slint::Image>>>,
}

impl Default for ImageCache {
    fn default() -> Self {
        Self {
            cache: RefCell::new(Default::default()),
        }
    }
}

impl ImageCache {
    pub fn get(&self, uri: &str, max: u32) -> Option<slint::Image> {
        let key = (uri.to_string(), max);
        if let Some(v) = self.cache.borrow().get(&key) {
            return v.clone();
        }
        let img = crate::util::path_from_uri(uri).and_then(|p| image_from_path(&p, max));
        let mut c = self.cache.borrow_mut();
        if c.len() > 300 {
            c.clear();
        }
        c.insert(key, img.clone());
        img
    }

    pub fn invalidate(&self, uri: &str) {
        self.cache.borrow_mut().retain(|(k, _), _| k != uri);
    }
}

thread_local! {
    pub static IMAGES: ImageCache = ImageCache::default();
}

pub fn cached_image(uri: &str, max: u32) -> Option<slint::Image> {
    IMAGES.with(|c| c.get(uri, max))
}

pub fn menu_entry(id: &str, title: impl Into<SharedString>) -> crate::MenuEntry {
    crate::MenuEntry {
        id: id.into(),
        title: title.into(),
        icon: Default::default(),
        visible: true,
        enabled: true,
    }
}

pub fn menu_entry_if(id: &str, title: impl Into<SharedString>, visible: bool) -> crate::MenuEntry {
    crate::MenuEntry {
        visible,
        ..menu_entry(id, title)
    }
}

/// Asks for a file to open via the desktop portal.
pub async fn pick_file(
    title: String,
    filters: Vec<(String, Vec<String>)>,
) -> Option<std::path::PathBuf> {
    let mut d = rfd::AsyncFileDialog::new().set_title(title);
    for (name, exts) in &filters {
        d = d.add_filter(name, exts);
    }
    d.pick_file().await.map(|f| f.path().to_path_buf())
}

/// Asks for a file to save via the desktop portal.
pub async fn save_file(title: String, name: String) -> Option<std::path::PathBuf> {
    rfd::AsyncFileDialog::new()
        .set_title(title)
        .set_file_name(name)
        .save_file()
        .await
        .map(|f| f.path().to_path_buf())
}
