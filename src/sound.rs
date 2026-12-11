//! Notification sounds via the desktop sound theme (canberra / PipeWire / PulseAudio tools).

use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

const NOTIFICATION_SOUND: &str = "message-new-instant";
const ALARM_SOUND: &str = "alarm-clock-elapsed";

fn which(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|p| p.join(cmd).is_file()))
        .unwrap_or(false)
}

fn sound_file(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = directories::BaseDirs::new() {
        dirs.push(d.data_dir().join("sounds"));
    }
    let data_dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(
        data_dirs
            .split(':')
            .map(|d| PathBuf::from(d).join("sounds")),
    );
    for theme in ["ocean", "freedesktop"] {
        for d in &dirs {
            for ext in ["oga", "ogg", "wav"] {
                let p = d.join(theme).join("stereo").join(format!("{name}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn spawn_sound(name: &str) -> Option<Child> {
    let quiet = |c: &mut Command| {
        c.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
    };
    if which("canberra-gtk-play") {
        let mut c = Command::new("canberra-gtk-play");
        c.args(["-i", name, "-d", "ntfy"]);
        quiet(&mut c);
        if let Ok(child) = c.spawn() {
            return Some(child);
        }
    }
    let file = sound_file(name)?;
    for player in ["pw-play", "paplay"] {
        if which(player) {
            let mut c = Command::new(player);
            c.arg(&file);
            quiet(&mut c);
            if let Ok(child) = c.spawn() {
                return Some(child);
            }
        }
    }
    None
}

/// Plays the default notification sound once (non-blocking).
pub fn play_notification_sound() {
    std::thread::spawn(|| {
        if let Some(mut c) = spawn_sound(NOTIFICATION_SOUND) {
            let _ = c.wait();
        }
    });
}

/// Plays the alarm sound in a loop until dropped / stopped.
pub struct Looper {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    child: std::sync::Arc<parking_lot::Mutex<Option<Child>>>,
}

impl Looper {
    pub fn start() -> Self {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let child = std::sync::Arc::new(parking_lot::Mutex::new(None::<Child>));
        let (s, c) = (stop.clone(), child.clone());
        std::thread::spawn(move || {
            let mut failures = 0;
            while !s.load(std::sync::atomic::Ordering::Relaxed) && failures < 3 {
                let Some(proc) = spawn_sound(ALARM_SOUND) else {
                    failures += 1;
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    continue;
                };
                *c.lock() = Some(proc);
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    let mut guard = c.lock();
                    match guard.as_mut() {
                        Some(p) => match p.try_wait() {
                            Ok(Some(_)) | Err(_) => break,
                            Ok(None) => {}
                        },
                        None => break,
                    }
                }
                *c.lock() = None;
            }
        });
        Self { stop, child }
    }

    pub fn stop(&self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Looper {
    fn drop(&mut self) {
        self.stop();
    }
}
