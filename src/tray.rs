//! System tray icon via the StatusNotifierItem D-Bus spec (KDE Plasma, and GNOME with the AppIndicator extension).
//!
//! The icon is monochrome like other tray icons: it is published as the themed icon name
//! `ntfy-desktop-rs-symbolic` (an SVG using the `ColorScheme-Text` class, which Plasma recolors to match
//! the panel), plus a pre-rendered pixmap in the panel's text color as fallback for hosts that do not
//! look up icon names (or when the icon is not installed, e.g. when running from the build directory).

use ksni::TrayMethods;
use std::sync::Arc;

pub const ICON_NAME: &str = "ntfy-desktop-rs-symbolic";
const SYMBOLIC_SVG: &str = include_str!("../packaging/icons/ntfy-desktop-rs-symbolic.svg");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    /// Show and raise the window; carries the XDG activation token from the tray host (Wayland)
    Show(Option<String>),
    ToggleMute,
    Settings,
    Quit,
}

#[derive(Clone, Default)]
pub struct Labels {
    pub show: String,
    pub mute: String,
    pub unmute: String,
    pub settings: String,
    pub quit: String,
}

struct NtfyTray {
    tooltip: String,
    muted: bool,
    labels: Labels,
    icon_dark_panel: bool,
    icon_theme_path: String,
    events: Arc<dyn Fn(TrayEvent) + Send + Sync>,
}

impl ksni::Tray for NtfyTray {
    fn id(&self) -> String {
        "ntfy-desktop-rs".into()
    }

    fn title(&self) -> String {
        "ntfy".into()
    }

    fn category(&self) -> ksni::Category {
        ksni::Category::Communications
    }

    fn icon_name(&self) -> String {
        ICON_NAME.into()
    }

    fn icon_theme_path(&self) -> String {
        self.icon_theme_path.clone()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        let color = if self.icon_dark_panel {
            [0xFC, 0xFC, 0xFC]
        } else {
            [0x23, 0x26, 0x29]
        };
        [16, 22, 24, 32, 48, 64]
            .iter()
            .filter_map(|s| render_symbolic(*s, color))
            .collect()
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: self.tooltip.clone(),
            icon_name: ICON_NAME.into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        (self.events)(TrayEvent::Show(activation_token()));
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        let item = |label: &str, icon: &str, event: TrayEvent| -> ksni::MenuItem<Self> {
            StandardItem {
                label: label.replace('_', "__"),
                icon_name: icon.into(),
                activate: Box::new(move |t: &mut Self| {
                    let event = match &event {
                        TrayEvent::Show(_) => TrayEvent::Show(activation_token()),
                        other => other.clone(),
                    };
                    (t.events)(event)
                }),
                ..Default::default()
            }
            .into()
        };
        vec![
            item(&self.labels.show, "window", TrayEvent::Show(None)),
            if self.muted {
                item(&self.labels.unmute, "notifications", TrayEvent::ToggleMute)
            } else {
                item(
                    &self.labels.mute,
                    "notifications-disabled",
                    TrayEvent::ToggleMute,
                )
            },
            item(&self.labels.settings, "configure", TrayEvent::Settings),
            ksni::MenuItem::Separator,
            item(&self.labels.quit, "application-exit", TrayEvent::Quit),
        ]
    }
}

/// The XDG activation token for the current tray click. The host may deliver it slightly after the
/// click event (KDE does), so wait briefly for it.
fn activation_token() -> Option<String> {
    for _ in 0..25 {
        if let Some(token) = ksni::current_xdg_activation_token() {
            return Some(token);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    None
}

/// Renders the symbolic SVG in the given color to an ARGB32 (network byte order) pixmap.
fn render_symbolic(size: u32, rgb: [u8; 3]) -> Option<ksni::Icon> {
    let svg = SYMBOLIC_SVG.replace(
        "#232629",
        &format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]),
    );
    let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for p in pixmap.pixels() {
        let c = p.demultiply();
        data.extend_from_slice(&[c.alpha(), c.red(), c.green(), c.blue()]);
    }
    Some(ksni::Icon {
        width: size as i32,
        height: size as i32,
        data,
    })
}

/// Directory containing `hicolor/.../ntfy-desktop-rs-symbolic.svg`, so the icon name also resolves when
/// running uninstalled. Writes the embedded SVG into the cache directory.
fn theme_path(cache_dir: &std::path::Path) -> String {
    let dir = cache_dir.join("icons-theme");
    let target = dir.join("hicolor/scalable/status");
    if std::fs::create_dir_all(&target).is_ok()
        && std::fs::write(target.join(format!("{ICON_NAME}.svg")), SYMBOLIC_SVG).is_ok()
    {
        return dir.to_string_lossy().to_string();
    }
    String::new()
}

pub struct Tray {
    handle: ksni::Handle<NtfyTray>,
}

impl Tray {
    pub async fn spawn(
        dark_panel: bool,
        labels: Labels,
        cache_dir: &std::path::Path,
        events: impl Fn(TrayEvent) + Send + Sync + 'static,
    ) -> Result<Self, ksni::Error> {
        let tray = NtfyTray {
            tooltip: "ntfy".into(),
            muted: false,
            labels,
            icon_dark_panel: dark_panel,
            icon_theme_path: theme_path(cache_dir),
            events: Arc::new(events),
        };
        // Our own well-known D-Bus name is already taken by the app; the tray gets a unique one
        let handle = tray.spawn().await?;
        Ok(Self { handle })
    }

    pub async fn update(&self, tooltip: String, muted: bool, labels: Labels, dark_panel: bool) {
        self.handle
            .update(move |t| {
                t.tooltip = tooltip;
                t.muted = muted;
                t.labels = labels;
                t.icon_dark_panel = dark_panel;
            })
            .await;
    }

    /// Removes the tray icon; waits for the D-Bus service to stop.
    pub async fn shutdown(&self) {
        self.handle.shutdown().await;
    }
}

/// Whether the panel uses a dark color scheme (for the fallback pixmap color).
/// Reads Plasma's color scheme; falls back to the freedesktop portal's color-scheme preference.
pub async fn panel_is_dark(conn: Option<&zbus::Connection>) -> bool {
    if let Some(dark) = kde_panel_is_dark() {
        return dark;
    }
    let Some(conn) = conn else { return false };
    let reply = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.freedesktop.appearance", "color-scheme"),
        )
        .await;
    // 1 = prefer dark
    reply
        .ok()
        .and_then(|r| r.body().deserialize::<zbus::zvariant::OwnedValue>().ok())
        .and_then(|v| u32::try_from(&v).ok())
        .is_some_and(|n| n == 1)
}

/// Parses `~/.config/kdeglobals` for the panel ("Header" or "Window") background color.
fn kde_panel_is_dark() -> Option<bool> {
    let path = directories::BaseDirs::new()?
        .config_dir()
        .join("kdeglobals");
    let text = std::fs::read_to_string(path).ok()?;
    let mut section = "";
    let mut header: Option<(u8, u8, u8)> = None;
    let mut window: Option<(u8, u8, u8)> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line;
            continue;
        }
        if let Some(v) = line.strip_prefix("BackgroundNormal=") {
            let parts: Vec<u8> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            if parts.len() >= 3 {
                let c = (parts[0], parts[1], parts[2]);
                match section {
                    "[Colors:Header]" => header = Some(c),
                    "[Colors:Window]" => window = Some(c),
                    _ => {}
                }
            }
        }
    }
    let (r, g, b) = header.or(window)?;
    let luminance = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
    Some(luminance < 128.0)
}
