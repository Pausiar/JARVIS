//! Herramientas de archivos (locales, sin red).
//!
//! Todas trabajan sobre la ruta normalizada por [`platform::resolve_path`],
//! nunca sobre el texto recibido.

use super::platform::resolve_path;
use crate::text::normalize;
use jarvis_safety::KnownDirs;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Caracteres por página de `file_read` (el agente recorta a partir de 5000).
const PAGE_CHARS: usize = 4000;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn next_id() -> String {
    format!(
        "{}_{}_{}",
        chrono::Local::now().format("%Y%m%d_%H%M%S"),
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

pub fn file_read(dirs: &KnownDirs, path: &str, offset: usize) -> Result<String, String> {
    let path = resolve_path(path, dirs)?;
    let meta =
        fs::metadata(&path).map_err(|e| format!("No se pudo abrir '{}': {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("'{}' no es un archivo", path.display()));
    }
    if meta.len() > 5 * 1024 * 1024 {
        return Err(format!(
            "El archivo es demasiado grande ({:.1} MB). Máximo 5 MB.",
            meta.len() as f64 / 1024.0 / 1024.0
        ));
    }
    let bytes = fs::read(&path).map_err(|e| format!("Error leyendo '{}': {e}", path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let total = text.chars().count();
    if offset == 0 && total <= PAGE_CHARS {
        return Ok(text.into_owned());
    }
    if offset >= total {
        return Err(format!("El archivo solo tiene {total} caracteres."));
    }
    let page: String = text.chars().skip(offset).take(PAGE_CHARS).collect();
    let end = offset + page.chars().count();
    let more = if end < total {
        format!("; continúa con offset={end}")
    } else {
        "; fin del archivo".to_string()
    };
    Ok(format!(
        "[caracteres {offset}-{end} de {total}{more}]\n{page}"
    ))
}

/// Copia de seguridad de un archivo antes de sustituirlo.
pub fn backup(backups: &Path, file: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(backups)
        .map_err(|e| format!("No se pudo crear la carpeta de copias: {e}"))?;
    let name = file.file_name().ok_or("Ruta sin nombre de archivo")?;
    let target = backups.join(format!("{}_{}", next_id(), name.to_string_lossy()));
    fs::copy(file, &target)
        .map_err(|e| format!("No se pudo hacer copia de seguridad; no se ha cambiado nada: {e}"))?;
    Ok(target)
}

/// Escribe en un temporal de la misma carpeta y lo renombra sobre el destino.
pub fn file_write(
    dirs: &KnownDirs,
    backups: &Path,
    path: &str,
    content: &str,
) -> Result<String, String> {
    let mut path = resolve_path(path, dirs)?;
    let fail = |p: &Path, e: std::io::Error| format!("No se pudo escribir '{}': {e}", p.display());
    let parent = path
        .parent()
        .ok_or("La ruta no tiene carpeta")?
        .to_path_buf();
    fs::create_dir_all(&parent)
        .map_err(|e| format!("No se pudo crear la carpeta '{}': {e}", parent.display()))?;

    let mut saved = None;
    let mut permissions = None;
    if path.exists() {
        // Se escribe en el destino real, sin sustituir el enlace.
        if fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink()) {
            path = fs::canonicalize(&path).map_err(|e| fail(&path, e))?;
        }
        let meta = fs::metadata(&path).map_err(|e| fail(&path, e))?;
        if !meta.is_file() {
            return Err(format!("'{}' no es un archivo", path.display()));
        }
        if meta.permissions().readonly() {
            return Err(format!("'{}' es de solo lectura", path.display()));
        }
        permissions = Some(meta.permissions());
        saved = Some(backup(backups, &path)?);
    }

    let temp = path.with_file_name(format!(".jarvis-tmp-{}", next_id()));
    let written = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        f.write_all(content.as_bytes())?;
        f.sync_all()?;
        drop(f);
        if let Some(p) = permissions {
            fs::set_permissions(&temp, p)?;
        }
        fs::rename(&temp, &path)
    })();
    if let Err(e) = written {
        // Solo se borra el temporal creado aquí.
        let _ = fs::remove_file(&temp);
        return Err(fail(&path, e));
    }
    let note = saved
        .map(|b| format!(" La versión anterior está en {}.", b.display()))
        .unwrap_or_default();
    Ok(format!(
        "Archivo escrito: {} ({} caracteres).{note}",
        path.display(),
        content.chars().count()
    ))
}

/// Envía a la Papelera de reciclaje. Nunca borra de forma permanente.
pub fn file_delete(dirs: &KnownDirs, path: &str) -> Result<String, String> {
    let path = resolve_path(path, dirs)?;
    if fs::symlink_metadata(&path).is_err() {
        return Err(format!("La ruta '{}' no existe", path.display()));
    }
    trash::delete(&path)
        .map_err(|e| format!("No se pudo enviar '{}' a la Papelera: {e}", path.display()))?;
    Ok(format!("Enviado a la Papelera: {}.", path.display()))
}

fn final_destination(from: &Path, to: PathBuf) -> Result<PathBuf, String> {
    if to.is_dir() {
        let name = from.file_name().ok_or("El origen no tiene nombre")?;
        Ok(to.join(name))
    } else {
        Ok(to)
    }
}

/// Ruta final de un `file_move` (dentro de `to` si es una carpeta). La política
/// debe evaluar esta ruta, no `to`.
pub fn move_destination(dirs: &KnownDirs, from: &str, to: &str) -> Result<String, String> {
    let from = resolve_path(from, dirs)?;
    let to = resolve_path(to, dirs)?;
    Ok(final_destination(&from, to)?.display().to_string())
}

pub fn file_move(dirs: &KnownDirs, backups: &Path, from: &str, to: &str) -> Result<String, String> {
    let from = resolve_path(from, dirs)?;
    let meta = fs::symlink_metadata(&from)
        .map_err(|e| format!("No se pudo abrir '{}': {e}", from.display()))?;
    let target = final_destination(&from, resolve_path(to, dirs)?)?;
    if target == from {
        return Err("El origen y el destino son el mismo".into());
    }
    let mut saved = None;
    if let Ok(existing) = fs::symlink_metadata(&target) {
        if existing.is_dir() || meta.is_dir() {
            return Err(format!(
                "Ya existe '{}'; no se sobrescribe",
                target.display()
            ));
        }
        saved = Some(backup(backups, &target)?);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("No se pudo crear la carpeta '{}': {e}", parent.display()))?;
    }
    let fail = |e: std::io::Error| format!("No se pudo mover '{}': {e}", from.display());
    match fs::rename(&from, &target) {
        Ok(()) => {}
        // Otra unidad: copiar y enviar el original a la Papelera.
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices && meta.is_file() => {
            fs::copy(&from, &target).map_err(fail)?;
            trash::delete(&from).map_err(|e| {
                format!(
                    "Copiado a '{}', pero el original sigue en '{}': {e}",
                    target.display(),
                    from.display()
                )
            })?;
        }
        Err(e) => return Err(fail(e)),
    }
    let note = saved
        .map(|b| format!(" El archivo sustituido está en {}.", b.display()))
        .unwrap_or_default();
    Ok(format!(
        "Movido {} a {}.{note}",
        from.display(),
        target.display()
    ))
}

pub fn file_list(dirs: &KnownDirs, path: &str) -> Result<String, String> {
    let path = resolve_path(path, dirs)?;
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
        Ok(format!(
            "Contenido de {}:\n{}",
            path.display(),
            lines.join("\n")
        ))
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

pub fn file_search(dirs: &KnownDirs, name: &str, base: Option<&str>) -> Result<String, String> {
    let query = normalize(name);
    if query.is_empty() {
        return Err("Indica parte del nombre del archivo a buscar".into());
    }
    let root = match base {
        Some(p) if !p.trim().is_empty() => resolve_path(p, dirs)?,
        _ => resolve_path("~", dirs)?,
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

pub fn open_path(dirs: &KnownDirs, path: &str) -> Result<String, String> {
    let path = resolve_path(path, dirs)?;
    if !path.exists() {
        return Err(format!("La ruta '{}' no existe", path.display()));
    }
    let s = path.display().to_string();
    super::system::open_local_path(&s)?;
    Ok(format!("Abierto: {s}"))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::tools::platform::path_facts;

    struct Temp(PathBuf);
    impl Temp {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("jarvis_{tag}_{}", next_id()));
            fs::create_dir_all(&dir).unwrap();
            Self(fs::canonicalize(dir).unwrap())
        }
        fn dirs(&self) -> KnownDirs {
            let s = self.0.display().to_string();
            KnownDirs {
                home: s.clone(),
                base: s,
                ..KnownDirs::default()
            }
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn write_backs_up_and_pages() {
        let t = Temp::new("write");
        let (dirs, backups) = (t.dirs(), t.0.join("backups"));
        file_write(&dirs, &backups, "nota.txt", "  uno\n").unwrap();
        assert!(!backups.exists());
        file_write(&dirs, &backups, "~/nota.txt", "dos").unwrap();
        assert_eq!(file_read(&dirs, "nota.txt", 0).unwrap(), "dos");
        let old = fs::read_dir(&backups).unwrap().next().unwrap().unwrap();
        assert_eq!(fs::read_to_string(old.path()).unwrap(), "  uno\n");
        assert!(!fs::read_dir(&t.0).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("tmp")));

        file_write(&dirs, &backups, "largo.txt", &"á".repeat(9000)).unwrap();
        let first = file_read(&dirs, "largo.txt", 0).unwrap();
        assert!(first.contains("offset=4000") && first.chars().count() < 4500);
        assert!(file_read(&dirs, "largo.txt", 8000)
            .unwrap()
            .contains("fin del archivo"));
    }

    #[test]
    fn move_into_folder_and_over_file() {
        let t = Temp::new("move");
        let (dirs, backups) = (t.dirs(), t.0.join("backups"));
        fs::create_dir(t.0.join("dest")).unwrap();
        fs::write(t.0.join("a.txt"), "nuevo").unwrap();
        fs::write(t.0.join("dest/a.txt"), "viejo").unwrap();
        let expected = t.0.join("dest/a.txt").display().to_string();
        assert_eq!(move_destination(&dirs, "a.txt", "dest").unwrap(), expected);
        file_move(&dirs, &backups, "a.txt", "dest").unwrap();
        assert!(!t.0.join("a.txt").exists());
        assert_eq!(fs::read_to_string(t.0.join("dest/a.txt")).unwrap(), "nuevo");
        let old = fs::read_dir(&backups).unwrap().next().unwrap().unwrap();
        assert_eq!(fs::read_to_string(old.path()).unwrap(), "viejo");
    }

    #[test]
    fn facts_follow_symlinks_and_count() {
        use std::os::unix::fs::symlink;
        let t = Temp::new("facts");
        let dirs = t.dirs();
        fs::create_dir(t.0.join("real")).unwrap();
        symlink(t.0.join("real"), t.0.join("enlace")).unwrap();
        symlink(t.0.join("no_hay"), t.0.join("roto")).unwrap();

        let f = path_facts("enlace/nuevo/x.txt", &dirs);
        assert!(!f.exists);
        assert_eq!(f.arg, "enlace/nuevo/x.txt");
        assert_eq!(
            f.real.unwrap(),
            t.0.join("real/nuevo/x.txt").display().to_string()
        );
        let f = path_facts("enlace", &dirs);
        assert!(f.exists && f.is_dir);
        assert_eq!(f.real.unwrap(), t.0.join("real").display().to_string());
        let f = path_facts("roto", &dirs);
        assert!(f.exists && f.real.is_none());

        for i in 0..600 {
            fs::write(t.0.join("real").join(i.to_string()), "").unwrap();
        }
        assert_eq!(path_facts("real", &dirs).items, 501);
    }
}
