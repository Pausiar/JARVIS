//! Memoria persistente en SQLite: historial de conversación y hechos del usuario.

use crate::text::normalize;
use rusqlite::{params, Connection};
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

#[derive(Clone, Debug, Serialize)]
pub struct Fact {
    pub id: i64,
    pub content: String,
    pub created_at: String,
}

/// Máximo de hechos que `forget` borra de una vez; con más coincidencias la consulta
/// es demasiado vaga y no se borra nada.
pub const MAX_FORGET_MATCHES: usize = 3;

/// Palabras útiles de una consulta: normalizadas, de al menos 3 letras.
fn query_terms(query: &str) -> Vec<String> {
    normalize(query)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(|w| w.to_string())
        .collect()
}

/// Mensajes durante los que sigue contando el contenido externo o privado que
/// entró en la conversación.
pub const TAINT_SPAN: u32 = 10;

/// Marcas de una conversación: cuántos turnos les quedan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaintMarks {
    pub untrusted: u32,
    pub sensitive: u32,
}

pub struct Memory {
    conn: Mutex<Connection>,
}

/// Columnas añadidas después: fallan sin más si ya existen.
fn migrate(conn: &Connection) {
    for column in ["untrusted", "sensitive"] {
        let _ = conn.execute_batch(&format!(
            "ALTER TABLE messages ADD COLUMN {column} INTEGER NOT NULL DEFAULT 0;"
        ));
    }
}

impl Memory {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now','localtime'))
             );
             CREATE TABLE IF NOT EXISTS facts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                content TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL DEFAULT (datetime('now','localtime'))
             );
             CREATE INDEX IF NOT EXISTS idx_messages_id ON messages(id);",
        )?;
        migrate(&conn);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// En memoria (para tests).
    pub fn open_in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "CREATE TABLE messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                role TEXT NOT NULL,
                content TEXT NOT NULL,
                created_at TEXT NOT NULL DEFAULT (datetime('now','localtime'))
             );
             CREATE TABLE facts (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                content TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL DEFAULT (datetime('now','localtime'))
             );",
        )?;
        migrate(&conn);
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn save_message(&self, role: &str, content: &str) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO messages (role, content) VALUES (?1, ?2)",
            params![role, content],
        );
    }

    /// Guarda un mensaje junto con las marcas de la conversación.
    pub fn save_marked(&self, role: &str, content: &str, marks: TaintMarks) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "INSERT INTO messages (role, content, untrusted, sensitive) VALUES (?1, ?2, ?3, ?4)",
            params![role, content, marks.untrusted, marks.sensitive],
        );
    }

    /// Marcas vigentes en los últimos `limit` mensajes.
    pub fn recent_marks(&self, limit: usize) -> TaintMarks {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT IFNULL(MAX(untrusted), 0), IFNULL(MAX(sensitive), 0) FROM
             (SELECT untrusted, sensitive FROM messages ORDER BY id DESC LIMIT ?1)",
            params![limit as i64],
            |r| {
                Ok(TaintMarks {
                    untrusted: r.get(0)?,
                    sensitive: r.get(1)?,
                })
            },
        )
        // Si no se puede leer, se asume lo peor.
        .unwrap_or(TaintMarks {
            untrusted: TAINT_SPAN,
            sensitive: TAINT_SPAN,
        })
    }

    /// Últimos `limit` mensajes en orden cronológico.
    pub fn recent_messages(&self, limit: usize) -> Vec<(String, String)> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            match conn.prepare("SELECT role, content FROM messages ORDER BY id DESC LIMIT ?1") {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        });
        let mut out: Vec<(String, String)> = match rows {
            Ok(r) => r.flatten().collect(),
            Err(_) => return Vec::new(),
        };
        out.reverse();
        out
    }

    pub fn clear_history(&self) {
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute("DELETE FROM messages", []);
    }

    /// Guarda un hecho. Devuelve `true` si era nuevo.
    pub fn remember(&self, content: &str) -> bool {
        let content = content.trim();
        if content.is_empty() {
            return false;
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO facts (content) VALUES (?1)",
            params![content],
        )
        .map(|n| n > 0)
        .unwrap_or(false)
    }

    pub fn facts(&self, limit: usize) -> Vec<Fact> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = match conn
            .prepare("SELECT id, content, created_at FROM facts ORDER BY id DESC LIMIT ?1")
        {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        let rows = stmt.query_map(params![limit as i64], |row| {
            Ok(Fact {
                id: row.get(0)?,
                content: row.get(1)?,
                created_at: row.get(2)?,
            })
        });
        let mut out: Vec<Fact> = match rows {
            Ok(r) => r.flatten().collect(),
            Err(_) => return Vec::new(),
        };
        out.reverse();
        out
    }

    /// Busca hechos por palabras clave (sin distinguir acentos ni mayúsculas).
    pub fn recall(&self, query: &str, limit: usize) -> Vec<Fact> {
        let terms = query_terms(query);
        let all = self.facts(500);
        if terms.is_empty() {
            let mut all = all;
            all.reverse();
            all.truncate(limit);
            return all;
        }
        let mut scored: Vec<(usize, Fact)> = all
            .into_iter()
            .filter_map(|f| {
                let norm = normalize(&f.content);
                let score = terms.iter().filter(|t| norm.contains(t.as_str())).count();
                if score > 0 {
                    Some((score, f))
                } else {
                    None
                }
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.id.cmp(&a.1.id)));
        scored.into_iter().take(limit).map(|(_, f)| f).collect()
    }

    /// Hechos que coinciden con TODAS las palabras de la consulta. Una consulta sin
    /// palabras útiles (todas de menos de 3 letras) no coincide con nada.
    pub fn forget_candidates(&self, query: &str) -> Vec<Fact> {
        let terms = query_terms(query);
        if terms.is_empty() {
            return Vec::new();
        }
        self.facts(100_000)
            .into_iter()
            .filter(|f| {
                let norm = normalize(&f.content);
                terms.iter().all(|t| norm.contains(t.as_str()))
            })
            .collect()
    }

    /// Olvida los hechos que coincidan con la consulta. Devuelve cuántos borró.
    /// Si la consulta no es concreta (0 coincidencias o más de `MAX_FORGET_MATCHES`),
    /// no borra nada y devuelve 0.
    pub fn forget(&self, query: &str) -> usize {
        let matches = self.forget_candidates(query);
        if matches.is_empty() || matches.len() > MAX_FORGET_MATCHES {
            return 0;
        }
        let conn = self.conn.lock().unwrap();
        let mut removed = 0;
        for f in matches {
            removed += conn
                .execute("DELETE FROM facts WHERE id = ?1", params![f.id])
                .unwrap_or(0);
        }
        removed
    }

    pub fn message_count(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
            .unwrap_or(0)
    }

    pub fn fact_count(&self) -> i64 {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT COUNT(*) FROM facts", [], |r| r.get(0))
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_roundtrip() {
        let m = Memory::open_in_memory().unwrap();
        m.save_message("user", "hola");
        m.save_message("assistant", "buenos días");
        m.save_message("user", "qué hora es");
        let recent = m.recent_messages(2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].1, "buenos días");
        assert_eq!(recent[1].1, "qué hora es");
        assert_eq!(m.message_count(), 3);
    }

    #[test]
    fn facts_remember_recall_forget() {
        let m = Memory::open_in_memory().unwrap();
        assert!(m.remember("Mi color favorito es el azul"));
        assert!(!m.remember("Mi color favorito es el azul"));
        assert!(m.remember("Trabajo con Rust y Python"));
        let found = m.recall("cuál es mi color favorito", 5);
        assert_eq!(found.len(), 1);
        assert!(found[0].content.contains("azul"));
        assert_eq!(m.recall("rust", 5).len(), 1);
        assert_eq!(m.fact_count(), 2);
        assert_eq!(m.forget("color favorito"), 1);
        assert_eq!(m.fact_count(), 1);
    }
}
