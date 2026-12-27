//! Herramientas de memoria a largo plazo.

use crate::memory::{Memory, MAX_FORGET_MATCHES};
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

/// Olvida los recuerdos que coinciden con TODAS las palabras de `query`.
/// Si la consulta no coincide con nada o es demasiado vaga (más de
/// `MAX_FORGET_MATCHES` coincidencias), no borra nada y lo indica.
pub fn forget(memory: &Memory, query: &str) -> Result<String, String> {
    let query = query.trim();
    let candidates = memory.forget_candidates(query);
    if candidates.is_empty() {
        return Ok(format!(
            "No tengo nada guardado que coincida con «{query}», señor."
        ));
    }
    if candidates.len() > MAX_FORGET_MATCHES {
        let list: Vec<String> = candidates
            .iter()
            .take(10)
            .map(|f| format!("- {}", truncate_chars(&f.content, 240)))
            .collect();
        return Ok(format!(
            "Hay {} recuerdos que coinciden con «{query}». No he borrado ninguno; \
             dígame con más detalle cuál quiere olvidar:\n{}",
            candidates.len(),
            list.join("\n")
        ));
    }
    let n = memory.forget(query);
    Ok(format!("He olvidado {n} elemento(s) de la memoria."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forget_without_useful_terms_deletes_nothing() {
        let m = Memory::open_in_memory().unwrap();
        m.remember("Vivo en Madrid");
        m.remember("Trabajo con Rust");
        let msg = forget(&m, "yo").unwrap();
        assert!(msg.contains("No tengo nada"), "{msg}");
        assert_eq!(m.fact_count(), 2);
    }

    #[test]
    fn forget_too_vague_lists_and_deletes_nothing() {
        let m = Memory::open_in_memory().unwrap();
        for i in 0..5 {
            m.remember(&format!("Me gusta el café número {i}"));
        }
        let msg = forget(&m, "café").unwrap();
        assert!(msg.contains("No he borrado ninguno"), "{msg}");
        assert_eq!(m.fact_count(), 5);
    }
}
