//! Herramientas de archivos (locales, sin red).

use crate::text::{normalize, truncate_chars};
use std::fs;
use std::path::{Path, PathBuf};

fn expand_home(path: &str) -> PathBuf {
    let p = path.trim().trim_matches('"');
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        if let Some(home) = user_home() {
            return home.join(rest);
        }
    }
    if p == "~" {
        if let Some(home) = user_home() {
            return home;
        }
    }
    PathBuf::from(p)
}

pub fn user_home() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

pub fn file_read(path: &str, max_chars: usize) -> Result<String, String> {
    let path = expand_home(path);
    let meta = fs::metadata(&path).map_err(|e| format!("No se pudo abrir '{}': {e}", path.display()))?;
    if meta.is_dir() {
        return Err(format!("'{}' es una carpeta, no un archivo", path.display()));
    }
    if meta.len() > 5 * 1024 * 1024 {
        return Err(format!(
            "El archivo es demasiado grande ({:.1} MB). Máximo 5 MB.",
            meta.len() as f64 / 1024.0 / 1024.0
        ));
    }
    let bytes = fs::read(&path).map_err(|e| format!("Error leyendo '{}': {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(truncate_chars(&text, max_chars.clamp(200, 40000)))
}

pub fn file_write(path: &str, content: &str) -> Result<String, String> {
    let path = expand_home(path);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("No se pudo crear la carpeta '{}': {e}", parent.display()))?;
        }
    }
    fs::write(&path, content)
        .map_err(|e| format!("No se pudo escribir '{}': {e}", path.display()))?;
    Ok(format!(
        "Archivo escrito: {} ({} caracteres).",
        path.display(),
        content.chars().count()
    ))
}

pub fn file_list(path: &str) -> Result<String, String> {
    let path = expand_home(path);
    let entries =
        fs::read_dir(&path).map_err(|e| format!("No se pudo listar '{}': {e}", path.display()))?;
    let mut lines: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let meta = entry.metadata().ok();
        if meta.as_ref().map(|m| m.is_dir()).unwrap_or(false) {
            lines.push(format!("[dir]  {name}"));
        } else {
            let size = meta.map(|m| m.len()).unwrap_or(0);
            lines.push(format!("[file] {name} ({})", human_size(size)));
        }
        if lines.len() >= 300 {
            lines.push("… (lista truncada)".into());
            break;
        }
    }
    lines.sort();
    if lines.is_empty() {
        Ok(format!("La carpeta '{}' está vacía.", path.display()))
    } else {
        Ok(format!("Contenido de {}:\n{}", path.display(), lines.join("\n")))
    }
}

fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else if bytes < 1024 * 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", bytes as f64 / 1024.0 / 1024.0 / 1024.0)
    }
}

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    "appdata",
    "$recycle.bin",
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    ".cache",
    "venv",
    ".venv",
    "__pycache__",
];

pub fn file_search(name: &str, base: Option<&str>) -> Result<String, String> {
    let query = normalize(name);
    if query.is_empty() {
        return Err("Indica parte del nombre del archivo a buscar".into());
    }
    let root = match base {
        Some(p) if !p.trim().is_empty() => expand_home(p),
        _ => user_home().ok_or("No se pudo determinar la carpeta de usuario")?,
    };
    if !root.exists() {
        return Err(format!("La carpeta '{}' no existe", root.display()));
    }
    let mut results: Vec<PathBuf> = Vec::new();
    walk(&root, &query, 0, &mut results);
    if results.is_empty() {
        Ok(format!(
            "No se encontraron archivos con '{}' en {}.",
            name,
            root.display()
        ))
    } else {
        let total = results.len();
        results.truncate(40);
        let list: Vec<String> = results.iter().map(|p| p.display().to_string()).collect();
        Ok(format!(
            "{} resultado(s) para '{}':\n{}{}",
            total,
            name,
            list.join("\n"),
            if total > 40 { "\n… y más" } else { "" }
        ))
    }
}

fn walk(dir: &Path, query: &str, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 6 || out.len() >= 60 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= 60 {
            return;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = normalize(&name);
        let path = entry.path();
        let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if name.starts_with('.') || SKIP_DIRS.contains(&lower.as_str()) {
                continue;
            }
            walk(&path, query, depth + 1, out);
        } else if lower.contains(query) {
            out.push(path);
        }
    }
}

pub fn open_path(path: &str) -> Result<String, String> {
    let path = expand_home(path);
    if !path.exists() {
        return Err(format!("La ruta '{}' no existe", path.display()));
    }
    let s = path.display().to_string();
    super::system::open_local_path(&s)?;
    Ok(format!("Abierto: {s}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_read_list_roundtrip() {
        let dir = std::env::temp_dir().join(format!("jarvis_test_{}", std::process::id()));
        let file = dir.join("nota.txt");
        let p = file.to_string_lossy().to_string();
        file_write(&p, "hola jarvis").unwrap();
        let content = file_read(&p, 1000).unwrap();
        assert_eq!(content, "hola jarvis");
        let list = file_list(&dir.to_string_lossy()).unwrap();
        assert!(list.contains("nota.txt"));
        let _ = fs::remove_dir_all(&dir);
    }
}
