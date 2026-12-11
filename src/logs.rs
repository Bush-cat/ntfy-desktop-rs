//! Logging: prints to stderr and optionally records into the database so that
//! logs can be exported (optionally scrubbed). Ported from `util/Log.kt`.

use crate::db::LogEntry;
use crate::repository::Repository;
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

const ENTRIES_MAX: i64 = 1000;
const PRUNE_EVERY: usize = 100;
const IGNORE_TERMS: &[&str] = &["ntfy.sh"];
const REPLACE_TERMS: &[&str] = &[
    "banana",
    "kiwi",
    "lemon",
    "coconut",
    "avocado",
    "orange",
    "apple",
    "peach",
    "pineapple",
    "dragonfruit",
    "durian",
    "starfruit",
];

pub const LEVEL_DEBUG: i32 = 3;
pub const LEVEL_INFO: i32 = 4;
pub const LEVEL_WARN: i32 = 5;
pub const LEVEL_ERROR: i32 = 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TermType {
    Domain,
    Username,
    Password,
    Term,
}

struct ReplaceTerm {
    term_type: TermType,
    replacement: String,
}

struct Logger {
    repository: OnceLock<Arc<Repository>>,
    record: AtomicBool,
    count: AtomicUsize,
    scrub_num: AtomicUsize,
    scrub_terms: Mutex<Vec<(String, ReplaceTerm)>>,
    stderr_level: log::LevelFilter,
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

fn logger() -> &'static Logger {
    LOGGER.get_or_init(|| {
        let stderr_level = match std::env::var("NTFY_LOG")
            .or_else(|_| std::env::var("RUST_LOG"))
            .as_deref()
        {
            Ok("trace") => log::LevelFilter::Trace,
            Ok("debug") => log::LevelFilter::Debug,
            Ok("warn") => log::LevelFilter::Warn,
            Ok("error") => log::LevelFilter::Error,
            Ok("off") => log::LevelFilter::Off,
            _ => log::LevelFilter::Info,
        };
        Logger {
            repository: OnceLock::new(),
            record: AtomicBool::new(false),
            count: AtomicUsize::new(0),
            scrub_num: AtomicUsize::new(0),
            scrub_terms: Mutex::new(Vec::new()),
            stderr_level,
        }
    })
}

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().starts_with("ntfy_desktop_rs")
            && (metadata.level() <= self.stderr_level || self.record.load(Ordering::Relaxed))
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let tag = record
            .target()
            .strip_prefix("ntfy::")
            .unwrap_or(record.target());
        let message = record.args().to_string();
        if record.level() <= self.stderr_level {
            eprintln!(
                "{} {:5} {tag}: {message}",
                chrono::Local::now().format("%H:%M:%S%.3f"),
                record.level()
            );
        }
        if self.record.load(Ordering::Relaxed)
            && let Some(repo) = self.repository.get()
        {
            let level = match record.level() {
                log::Level::Error => LEVEL_ERROR,
                log::Level::Warn => LEVEL_WARN,
                log::Level::Info => LEVEL_INFO,
                _ => LEVEL_DEBUG,
            };
            let (message, exception) = match message.split_once("\nException:\n") {
                Some((m, e)) => (m.to_string(), Some(e.to_string())),
                None => (message, None),
            };
            let entry = LogEntry {
                id: 0,
                timestamp: crate::util::now_millis(),
                tag: tag.to_string(),
                level,
                message,
                exception,
            };
            let _ = repo.db.insert_log(&entry);
            if self.count.fetch_add(1, Ordering::Relaxed) + 1 >= PRUNE_EVERY {
                let _ = repo.db.prune_logs(ENTRIES_MAX);
                self.count.store(0, Ordering::Relaxed);
            }
        }
    }

    fn flush(&self) {}
}

pub fn init() {
    let l = logger();
    let _ = log::set_logger(l);
    log::set_max_level(log::LevelFilter::Debug);
}

pub fn attach_repository(repository: Arc<Repository>) {
    let record = repository.get_record_logs();
    let _ = logger().repository.set(repository);
    set_record(record);
}

pub fn set_record(enable: bool) {
    if !enable {
        log::debug!("Disabled log recording");
    }
    logger().record.store(enable, Ordering::Relaxed);
    if enable {
        log::debug!("Enabled log recording");
    }
}

pub fn get_record() -> bool {
    logger().record.load(Ordering::Relaxed)
}

pub fn delete_all() {
    if let Some(repo) = logger().repository.get() {
        let _ = repo.db.delete_logs();
    }
    log::debug!("Log was truncated");
}

pub fn add_scrub_term(term: &str, term_type: TermType) {
    let l = logger();
    if term.is_empty() || IGNORE_TERMS.contains(&term) {
        return;
    }
    let mut terms = l.scrub_terms.lock();
    if terms.iter().any(|(t, _)| t == term) {
        return;
    }
    let replacement = if term_type == TermType::Password {
        "********".to_string()
    } else {
        let i = l.scrub_num.fetch_add(1, Ordering::Relaxed);
        let fruit = REPLACE_TERMS
            .get(i)
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("fruit{i}"));
        match term_type {
            TermType::Domain => format!("{fruit}.example.com"),
            TermType::Username => format!("{fruit}user"),
            _ => fruit,
        }
    };
    terms.push((
        term.to_string(),
        ReplaceTerm {
            term_type,
            replacement,
        },
    ));
}

/// Scrub terms (excluding passwords) as (original, replacement)
pub fn get_scrub_terms() -> Vec<(String, String)> {
    logger()
        .scrub_terms
        .lock()
        .iter()
        .filter(|(_, r)| r.term_type != TermType::Password)
        .map(|(t, r)| (t.clone(), r.replacement.clone()))
        .collect()
}

fn scrub(s: &str) -> String {
    let terms = logger().scrub_terms.lock();
    let mut out = s.to_string();
    for (t, r) in terms.iter() {
        out = out.replace(t.as_str(), &r.replacement);
    }
    out
}

/// Registers all subscription/user specific terms for scrubbing.
pub fn add_scrub_terms_from(repository: &Repository) {
    use crate::util::{short_url, split_topic_url};
    for s in repository.get_subscriptions() {
        add_scrub_term(&short_url(&s.base_url), TermType::Domain);
        add_scrub_term(&s.topic, TermType::Term);
    }
    for u in repository.get_users() {
        add_scrub_term(&short_url(&u.base_url), TermType::Domain);
        add_scrub_term(&u.username, TermType::Username);
        add_scrub_term(&u.password, TermType::Password);
    }
    for t in repository.get_last_share_topics() {
        if let Some((base, topic)) = split_topic_url(&t) {
            add_scrub_term(&short_url(&base), TermType::Domain);
            add_scrub_term(&topic, TermType::Term);
        }
    }
}

/// The log as text, with device info and settings prepended.
pub fn get_formatted(repository: &Repository, scrubbed: bool) -> String {
    let entries = repository.db.list_logs().unwrap_or_default();
    let settings = crate::backup::settings_as_string(repository);
    let mut logs = Vec::with_capacity(entries.len());
    for e in entries {
        let level = match e.level {
            LEVEL_DEBUG => "D",
            LEVEL_INFO => "I",
            LEVEL_WARN => "W",
            LEVEL_ERROR => "E",
            _ => "?",
        };
        let date = chrono::DateTime::from_timestamp_millis(e.timestamp)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S%.3f")
                    .to_string()
            })
            .unwrap_or_default();
        let mut message = e.message;
        if let Some(ex) = e.exception {
            message = format!("{message}\nException:\n{ex}");
        }
        let (tag, message) = if scrubbed {
            (e.tag, scrub(&message))
        } else {
            (e.tag, message)
        };
        logs.push(format!("{} {date} {level} {tag} {message}", e.timestamp));
    }
    let scrub_line = if scrubbed {
        "Server URLs (aside from ntfy.sh) and topics have been replaced with fruits 🍌🥝🍋🥥🥑🍊🍎🍑.\n"
    } else {
        ""
    };
    let settings = if scrubbed { scrub(&settings) } else { settings };
    let os = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("PRETTY_NAME="))
                .map(|l| l[12..].trim_matches('"').to_string())
        })
        .unwrap_or_else(|| std::env::consts::OS.to_string());
    let kernel = std::fs::read_to_string("/proc/sys/kernel/osrelease")
        .unwrap_or_default()
        .trim()
        .to_string();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let session = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
    format!(
        "This is a log of ntfy-desktop-rs. The log shows up to 1,000 entries.\n{scrub_line}\nDevice info:\n--\n\
         ntfy: {} (ntfy-desktop-rs)\nOS: {os}\nKernel: {kernel}\nDesktop: {desktop} ({session})\nArch: {}\n\n--\nSettings:\n{settings}\n\nLogs\n--\n\n{}",
        crate::util::VERSION,
        std::env::consts::ARCH,
        logs.join("\n")
    )
}
