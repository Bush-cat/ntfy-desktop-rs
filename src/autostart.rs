//! XDG autostart entry and desktop integration helpers.

use std::path::PathBuf;

fn autostart_file() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|d| {
        d.config_dir()
            .join("autostart")
            .join(format!("{}.desktop", crate::util::APP_ID))
    })
}

pub fn is_enabled() -> bool {
    autostart_file().is_some_and(|f| f.exists())
}

pub fn set_enabled(enabled: bool) -> anyhow::Result<()> {
    let file =
        autostart_file().ok_or_else(|| anyhow::anyhow!("cannot determine config directory"))?;
    if enabled {
        // In an AppImage the binary lives in a temporary mount, so start the AppImage file itself. Otherwise prefer
        // the installed command so the entry survives package upgrades, and fall back to this binary.
        let exec = if let Some(appimage) = std::env::var_os("APPIMAGE") {
            appimage.to_string_lossy().to_string()
        } else if std::path::Path::new("/usr/bin/ntfy-desktop-rs").exists() {
            "/usr/bin/ntfy-desktop-rs".to_string()
        } else {
            std::env::current_exe()?.to_string_lossy().to_string()
        };
        let contents = format!(
            "[Desktop Entry]\nType=Application\nName=ntfy\nComment=Push notifications from ntfy\nExec=\"{exec}\" --minimized\n\
             Icon={}\nTerminal=false\nX-GNOME-Autostart-enabled=true\nX-KDE-autostart-after=panel\n",
            crate::util::APP_ID
        );
        std::fs::create_dir_all(file.parent().unwrap())?;
        std::fs::write(&file, contents)?;
    } else if file.exists() {
        std::fs::remove_file(&file)?;
    }
    Ok(())
}

/// Opens the desktop's notification settings (KDE, GNOME, or generic).
pub fn open_notification_settings() {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .to_uppercase();
    let candidates: &[&[&str]] = if desktop.contains("KDE") {
        &[
            &["systemsettings", "kcm_notifications"],
            &["kcmshell6", "kcm_notifications"],
            &["kcmshell5", "kcm_notifications"],
        ]
    } else if desktop.contains("GNOME") || desktop.contains("UNITY") {
        &[&["gnome-control-center", "notifications"]]
    } else if desktop.contains("XFCE") {
        &[&["xfce4-notifyd-config"]]
    } else {
        &[
            &["systemsettings", "kcm_notifications"],
            &["gnome-control-center", "notifications"],
        ]
    };
    for c in candidates {
        if std::process::Command::new(c[0])
            .args(&c[1..])
            .spawn()
            .is_ok()
        {
            return;
        }
    }
    log::warn!("Cannot open notification settings for desktop {desktop}");
}
