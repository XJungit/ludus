//! Rolling JSON-lines log with stable event IDs and operation IDs.
//! Diagnostics are written locally only; the log is never uploaded automatically.

use chrono::{Local, SecondsFormat};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

const MAX_LOG_BYTES: u64 = 1_500_000;
const MAX_FILES: usize = 4;

static WRITE_LOCK: Mutex<()> = Mutex::new(());
static OP_COUNTER: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static CURRENT_OPERATION: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn begin_operation(kind: &str) -> String {
    let counter = OP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let id = format!(
        "{}-{}-{}-{}",
        kind,
        Local::now().format("%Y%m%d%H%M%S"),
        std::process::id(),
        counter
    );
    CURRENT_OPERATION.with(|cell| *cell.borrow_mut() = Some(id.clone()));
    event("info", "operation.start", Some(&id), kind, &[]);
    id
}

pub fn end_operation(ok: bool, message: &str) {
    let id = CURRENT_OPERATION.with(|cell| cell.borrow().clone());
    event(
        if ok { "info" } else { "error" },
        "operation.end",
        id.as_deref(),
        message,
        &[("ok", Value::Bool(ok))],
    );
    CURRENT_OPERATION.with(|cell| *cell.borrow_mut() = None);
}

pub fn current_operation() -> Option<String> {
    CURRENT_OPERATION.with(|cell| cell.borrow().clone())
}

fn rotate_if_needed(path: &std::path::Path) {
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size < MAX_LOG_BYTES {
        return;
    }
    for index in (1..MAX_FILES).rev() {
        let from = path.with_extension(format!("log.{index}"));
        let to = path.with_extension(format!("log.{}", index + 1));
        if from.exists() {
            let _ = fs::rename(&from, &to);
        }
    }
    let _ = fs::rename(path, path.with_extension("log.1"));
}

/// Append one JSON line. Logging must never break an operation, so I/O errors are ignored.
pub fn event(
    level: &str,
    event_id: &str,
    operation_id: Option<&str>,
    message: &str,
    fields: &[(&str, Value)],
) {
    let now = Local::now().to_rfc3339_opts(SecondsFormat::Millis, false);
    let mut object = serde_json::Map::new();
    object.insert("ts".into(), Value::String(now));
    object.insert("level".into(), Value::String(level.to_string()));
    object.insert("event".into(), Value::String(event_id.to_string()));
    let current = current_operation();
    if let Some(op) = operation_id.or(current.as_deref()) {
        object.insert("op".into(), Value::String(op.to_string()));
    }
    object.insert("msg".into(), Value::String(message.to_string()));
    for (key, value) in fields {
        object.insert((*key).to_string(), value.clone());
    }
    let line = Value::Object(object).to_string();
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dir = crate::config::logs_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("ludus.log");
    rotate_if_needed(&path);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "{line}");
    }
}

pub fn info(event_id: &str, message: &str) {
    event("info", event_id, None, message, &[]);
}

pub fn warn(event_id: &str, message: &str) {
    event("warn", event_id, None, message, &[]);
}

pub fn error(event_id: &str, message: &str) {
    event("error", event_id, None, message, &[]);
}

/// Tail of the current log file, oldest line first (used by diagnostic export).
pub fn recent_lines(max_bytes: usize, max_lines: usize) -> Vec<String> {
    let path = crate::config::logs_dir().join("ludus.log");
    let Ok(mut file) = fs::File::open(&path) else {
        return Vec::new();
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes as u64);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return Vec::new();
    }
    let mut bytes = Vec::new();
    if file.read_to_end(&mut bytes).is_err() {
        return Vec::new();
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        lines.remove(0);
    }
    lines
        .into_iter()
        .rev()
        .take(max_lines)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|s| s.to_string())
        .collect()
}

/// Version and basic environment fields useful in diagnostics.
pub fn app_info() -> Value {
    json!({
        "version": crate::config::app_version(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
    })
}
