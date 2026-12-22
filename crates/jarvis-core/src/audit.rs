//! Registro de auditoría: una línea JSON por decisión o ejecución en
//! `data/logs/audit-AAAA-MM.jsonl`. Los argumentos se guardan sin secretos.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use jarvis_safety::redact::redact;
use serde::Serialize;
use serde_json::Value;

use crate::text::truncate_chars;

/// Máximo de caracteres por texto guardado (se recorta tras redactar).
const MAX_TEXT: usize = 2000;

#[derive(Serialize)]
pub(crate) struct Record<'a> {
    pub time: String,
    pub turn: u64,
    pub origin: &'a str,
    pub tool: &'a str,
    pub args: Value,
    pub decision: &'a str,
    pub rule: &'a str,
    pub approver: &'a str,
    /// «intento», «ok», «error: …», «bloqueado», «denegado»…
    pub result: String,
    pub duration_ms: u64,
}

pub(crate) struct AuditLog {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl AuditLog {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            lock: Mutex::new(()),
        }
    }

    pub fn write(&self, mut record: Record<'_>) -> std::io::Result<()> {
        record.args = scrub(&record.args);
        record.result = clean(&record.result);
        let mut line = serde_json::to_string(&record)?;
        line.push('\n');
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        fs::create_dir_all(&self.dir)?;
        let name = format!("audit-{}.jsonl", chrono::Local::now().format("%Y-%m"));
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(name))?;
        file.write_all(line.as_bytes())?;
        file.flush()
    }
}

fn clean(s: &str) -> String {
    truncate_chars(&redact(s), MAX_TEXT)
}

/// Redacta cada texto; las claves con nombre de secreto se ocultan enteras.
fn scrub(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(clean(s)),
        Value::Array(a) => Value::Array(a.iter().map(scrub).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| {
                    let key = k.to_ascii_lowercase();
                    let secret = ["password", "token", "secret", "api_key", "apikey"]
                        .iter()
                        .any(|s| key.contains(s));
                    let v = if secret {
                        Value::String("[redactado]".into())
                    } else {
                        scrub(v)
                    };
                    (k.clone(), v)
                })
                .collect(),
        ),
        other => other.clone(),
    }
}
