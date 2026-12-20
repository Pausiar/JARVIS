//! Herramientas de memoria a largo plazo.

use crate::memory::Memory;
use crate::text::truncate_chars;

pub fn remember(memory: &Memory, content: &str) -> Result<String, String> {
    let content = content.trim();
    if content.is_empty() {
        return Err("No hay nada que recordar".into());
    }
    if memory.remember(content) {
        Ok("Lo recordaré, señor.".into())
    } else {
        Ok("Ya lo tenía presente, señor.".into())
    }
}

pub fn recall(memory: &Memory, query: &str) -> Result<String, String> {
    let facts = memory.recall(query, 10);
    if facts.is_empty() {
        return Ok(if query.trim().is_empty() {
            "Todavía no tengo nada guardado en memoria, señor.".into()
        } else {
            format!("No tengo nada guardado sobre «{query}», señor.")
        });
    }
    let list: Vec<String> = facts
        .iter()
        .map(|f| format!("- {}", truncate_chars(&f.content, 240)))
        .collect();
    Ok(list.join("\n"))
}

pub fn forget(memory: &Memory, query: &str) -> Result<String, String> {
    let n = memory.forget(query);
    if n == 0 {
        Ok(format!("No encontré nada que coincida con «{query}»."))
    } else {
        Ok(format!("He olvidado {n} elemento(s) de la memoria."))
    }
}
