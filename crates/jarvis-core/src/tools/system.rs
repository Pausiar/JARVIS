//! Herramientas de control del sistema: apps, ventanas, volumen, teclado,
//! ratón, portapapeles, capturas, OCR y métricas.

use super::ocr::OcrLine;
use super::platform;
use crate::config::Paths;
use crate::text::{normalize, truncate_chars};
use jarvis_safety::{ClickTarget, KnownDirs};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub(crate) fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Falta el parámetro '{key}'"))
}

/// Contenido a escribir o copiar: sin recortar y admitiendo vacío.
pub(crate) fn arg_raw(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .ok_or_else(|| format!("Falta el parámetro '{key}'"))
}

// ─────────────────────────────────────────────────────────────────────
// Aplicaciones
// ─────────────────────────────────────────────────────────────────────

const APP_ALIASES: &[(&str, &str)] = &[
    ("chrome", "chrome"),
    ("google chrome", "chrome"),
    ("navegador", "chrome"),
    ("edge", "msedge"),
    ("microsoft edge", "msedge"),
    ("firefox", "firefox"),
    ("notepad", "notepad"),
    ("bloc de notas", "notepad"),
    ("calculadora", "calc"),
    ("calculator", "calc"),
    ("explorador", "explorer"),
    ("explorador de archivos", "explorer"),
    ("explorer", "explorer"),
    ("terminal", "wt"),
    ("windows terminal", "wt"),
    ("cmd", "cmd"),
    ("simbolo del sistema", "cmd"),
    ("powershell", "powershell"),
    ("vscode", "code"),
    ("vs code", "code"),
    ("visual studio code", "code"),
    ("spotify", "spotify"),
    ("discord", "discord"),
    ("steam", "steam"),
    ("word", "winword"),
    ("excel", "excel"),
    ("powerpoint", "powerpnt"),
    ("paint", "mspaint"),
    ("configuracion", "ms-settings:"),
    ("settings", "ms-settings:"),
    ("administrador de tareas", "taskmgr"),
    ("task manager", "taskmgr"),
    ("panel de control", "control"),
    ("intellij", "idea64.exe"),
    ("intellij idea", "idea64.exe"),
    ("opera", "opera"),
    ("opera gx", "opera"),
    ("whatsapp", "whatsapp"),
    ("telegram", "telegram"),
];

/// Abre un archivo, acceso directo o URL con ShellExecuteW: el destino nunca
/// pasa por un intérprete de comandos.
#[cfg(windows)]
fn shell_open(target: &str) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let verb = HSTRING::from("open");
    let file = HSTRING::from(target);
    let h = unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        ShellExecuteW(
            None,
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    let code = h.0 as isize;
    if code > 32 {
        Ok(())
    } else {
        Err(format!(
            "Windows no pudo iniciar '{target}' (código {code})"
        ))
    }
}

#[cfg(not(windows))]
fn shell_open(target: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("No se pudo abrir '{target}': {e}"))
}

fn shortcut_ignored(stem: &str) -> bool {
    const BAD: &[&str] = &[
        "uninstall",
        "desinstalar",
        "readme",
        "release notes",
        "notas de la version",
        "website",
        "sitio web",
        "help",
        "ayuda",
        "documentation",
        "documentacion",
    ];
    BAD.iter().any(|b| stem.contains(b))
}

fn start_menu_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for var in ["APPDATA", "ProgramData"] {
        if let Some(base) = std::env::var_os(var) {
            let root = PathBuf::from(base)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs");
            if root.is_dir() {
                roots.push(root);
            }
        }
    }
    roots
}

fn walk_shortcuts(dir: &PathBuf, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_shortcuts(&path, depth + 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let ext = ext.to_lowercase();
            if matches!(ext.as_str(), "lnk" | "url" | "exe" | "appref-ms") {
                out.push(path);
            }
        }
    }
}

/// Busca un acceso directo del menú Inicio cuyo nombre coincida con la consulta.
/// Prefiere coincidencia exacta y, si no, la más corta que la contenga.
fn find_start_menu_app(roots: &[PathBuf], key: &str) -> Option<PathBuf> {
    if key.is_empty() {
        return None;
    }
    let mut files = Vec::new();
    for root in roots {
        walk_shortcuts(root, 0, &mut files);
    }
    let mut best: Option<(u8, usize, PathBuf)> = None;
    for path in files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let s = normalize(stem);
        if s.is_empty() || shortcut_ignored(&s) {
            continue;
        }
        let rank = if s == key {
            0u8
        } else if s.starts_with(key) || (s.len() >= 4 && key.starts_with(&s)) {
            1
        } else if s.contains(key) {
            2
        } else {
            continue;
        };
        let score = (rank, s.len());
        let better = match &best {
            None => true,
            Some((b_rank, b_len, _)) => score < (*b_rank, *b_len),
        };
        if better {
            best = Some((rank, s.len(), path));
        }
    }
    best.map(|(_, _, p)| p)
}

fn walk_exes(dir: &PathBuf, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 2 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk_exes(&path, depth + 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("exe") {
                out.push(path);
            }
        }
    }
}

fn exe_ignored(stem: &str) -> bool {
    const BAD: &[&str] = &[
        "unins",
        "uninstall",
        "update",
        "updater",
        "setup",
        "install",
        "crash",
        "reporter",
        "helper",
        "service",
    ];
    BAD.iter().any(|b| stem.contains(b))
}

/// El ejecutable debe llamarse como lo pedido: no vale cualquier `.exe` que
/// esté en una carpeta que coincida.
fn exe_rank(stem: &str, key: &str) -> Option<u8> {
    let compact = |s: &str| s.replace([' ', '-', '_'], "");
    let (s, k) = (compact(stem), compact(key));
    if s.is_empty() || k.is_empty() {
        None
    } else if s == k {
        Some(0)
    } else if (k.len() >= 3 && s.starts_with(&k)) || (s.len() >= 4 && k.starts_with(&s)) {
        Some(1)
    } else {
        None
    }
}

fn find_exe_in(roots: &[PathBuf], key: &str) -> Option<PathBuf> {
    if key.is_empty() {
        return None;
    }
    for root in roots {
        let Ok(entries) = std::fs::read_dir(root) else {
            continue;
        };
        let mut best: Option<(u8, usize, PathBuf)> = None;
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(dir_name) = dir.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let dn = normalize(dir_name);
            let relevant =
                !dn.is_empty() && (dn.contains(key) || (dn.len() >= 3 && key.starts_with(&dn)));
            if !relevant {
                continue;
            }
            let mut exes = Vec::new();
            walk_exes(&dir, 0, &mut exes);
            for exe in exes {
                let Some(stem) = exe.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let s = normalize(stem);
                if exe_ignored(&s) {
                    continue;
                }
                let Some(rank) = exe_rank(&s, key) else {
                    continue;
                };
                if best
                    .as_ref()
                    .is_none_or(|(r, l, _)| (rank, s.len()) < (*r, *l))
                {
                    best = Some((rank, s.len(), exe));
                }
            }
        }
        if let Some((_, _, p)) = best {
            return Some(p);
        }
    }
    None
}

/// Busca la aplicación instalada en carpetas habituales (Programs, LocalAppData,
/// Program Files...). Cubre instaladores como Discord (`app-1.x\Discord.exe`).
fn find_installed_app(key: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in [
        "LOCALAPPDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "APPDATA",
    ] {
        if let Some(base) = std::env::var_os(var) {
            roots.push(PathBuf::from(base));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.insert(1, PathBuf::from(local).join("Programs"));
    }
    find_exe_in(&roots, key)
}

/// Último recurso: aplicaciones registradas en el menú Inicio (incluye apps de
/// Microsoft Store) mediante `Get-StartApps`. Devuelve nombre y AppID.
#[cfg(windows)]
fn find_start_app_id(key: &str) -> Option<(String, String)> {
    let mut cmd = std::process::Command::new(super::shell::powershell_exe());
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; Get-StartApps | ConvertTo-Json -Compress",
    ]);
    let out =
        super::shell::run_with_timeout(cmd, std::time::Duration::from_secs(10), &|| false).ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let value: Value = serde_json::from_str(text.trim()).ok()?;
    let items: Vec<&Value> = match &value {
        Value::Array(a) => a.iter().collect(),
        Value::Object(_) => vec![&value],
        _ => return None,
    };
    let mut best: Option<(u8, usize, String, String)> = None;
    for item in items {
        let Some(name) = item.get("Name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(id) = item.get("AppID").and_then(|v| v.as_str()) else {
            continue;
        };
        let s = normalize(name);
        if s.is_empty() || id.is_empty() || shortcut_ignored(&s) {
            continue;
        }
        let rank = if s == key {
            0u8
        } else if s.starts_with(key) || (s.len() >= 4 && key.starts_with(&s)) {
            1
        } else if s.contains(key) {
            2
        } else {
            continue;
        };
        if best.as_ref().is_none_or(|b| (rank, s.len()) < (b.0, b.1)) {
            best = Some((rank, s.len(), name.to_string(), id.to_string()));
        }
    }
    best.map(|(_, _, name, id)| (name, id))
}

/// Ejecutable registrado en `App Paths`, en la carpeta de Windows o en el `PATH`.
#[cfg(windows)]
fn find_executable(command: &str) -> Option<PathBuf> {
    use windows::core::HSTRING;
    use windows::Win32::System::Registry::{
        RegGetValueW, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ,
    };
    let file = if command.ends_with(".exe") {
        command.to_string()
    } else {
        format!("{command}.exe")
    };
    let key = HSTRING::from(format!(
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{file}"
    ));
    for hive in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                hive,
                &key,
                None,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        if status.is_ok() {
            let len = (size as usize / 2).saturating_sub(1);
            let value = String::from_utf16_lossy(&buf[..len]);
            let path = PathBuf::from(value.trim_matches('"'));
            if path.is_absolute() && path.is_file() {
                return Some(path);
            }
        }
    }
    let root = std::env::var_os("SystemRoot").map(PathBuf::from);
    let mut folders: Vec<PathBuf> = root
        .iter()
        .flat_map(|r| [r.join("System32"), r.clone()])
        .collect();
    if let Some(path) = std::env::var_os("PATH") {
        folders.extend(std::env::split_paths(&path).filter(|p| p.is_absolute()));
    }
    folders
        .into_iter()
        .map(|d| d.join(&file))
        // Los alias de la Store son enlaces que `is_file` no puede seguir.
        .find(|p| std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir()))
}

#[cfg(not(windows))]
fn find_executable(_command: &str) -> Option<PathBuf> {
    None
}

/// Programa al que apunta un acceso directo `.lnk`.
#[cfg(windows)]
fn shortcut_target(lnk: &Path) -> Option<String> {
    use windows::core::{Interface, HSTRING};
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        link.cast::<IPersistFile>()
            .ok()?
            .Load(&HSTRING::from(lnk.as_os_str()), STGM_READ)
            .ok()?;
        let mut buf = [0u16; 1024];
        let mut data = WIN32_FIND_DATAW::default();
        link.GetPath(&mut buf, &mut data, 0).ok()?;
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        (len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
    }
}

#[cfg(not(windows))]
fn shortcut_target(_lnk: &Path) -> Option<String> {
    None
}

/// Aplicación ya localizada, antes de abrirla.
#[derive(Clone, Debug)]
pub(crate) struct AppTarget {
    /// Nombre pedido.
    pub name: String,
    /// Lo que se abrirá (ruta, URI o `shell:AppsFolder\...`).
    pub target: String,
    /// Lo que debe juzgar la política: el programa tras un acceso directo, la
    /// ruta real o el nombre visible de una app de la Store.
    pub resolved: String,
}

impl AppTarget {
    fn file(name: &str, path: &Path) -> Self {
        let target = path.display().to_string();
        let is_lnk = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
        let resolved = is_lnk
            .then(|| shortcut_target(path))
            .flatten()
            .unwrap_or_else(|| target.clone());
        Self {
            name: name.to_string(),
            target,
            resolved,
        }
    }
}

/// Localiza una aplicación sin abrir nada.
pub(crate) fn resolve_app(name: &str) -> Result<AppTarget, String> {
    let query = name.trim().trim_matches('"');
    if query.is_empty() {
        return Err("Nombre de aplicación vacío".into());
    }
    let key = normalize(query);
    let alias = APP_ALIASES.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);

    if let Some(uri) = alias.filter(|a| a.ends_with(':')) {
        return Ok(AppTarget {
            name: query.to_string(),
            target: uri.to_string(),
            resolved: uri.to_string(),
        });
    }

    // Ruta directa: solo absoluta y local.
    let direct = PathBuf::from(query);
    if direct.is_absolute()
        && !jarvis_safety::paths::is_unc(query, &KnownDirs::default())
        && direct.exists()
    {
        let real = platform_real(&direct);
        return Ok(AppTarget::file(query, &real));
    }

    if let Some(exe) = alias.and_then(find_executable) {
        return Ok(AppTarget::file(query, &exe));
    }

    let stem = alias.map(|a| a.trim_end_matches(".exe"));
    let keys: Vec<&str> = std::iter::once(key.as_str()).chain(stem).collect();
    let roots = start_menu_roots();
    if let Some(lnk) = keys.iter().find_map(|k| find_start_menu_app(&roots, k)) {
        return Ok(AppTarget::file(query, &lnk));
    }
    if let Some(exe) = keys.iter().find_map(|k| find_installed_app(k)) {
        return Ok(AppTarget::file(query, &exe));
    }
    #[cfg(windows)]
    if let Some((display, id)) = find_start_app_id(&key) {
        return Ok(AppTarget {
            name: query.to_string(),
            target: format!(r"shell:AppsFolder\{id}"),
            resolved: display,
        });
    }

    Err(format!(
        "No se encontró la aplicación '{query}'. No se abrió nada. Comprueba el nombre o instálala."
    ))
}

fn platform_real(path: &Path) -> PathBuf {
    let facts = platform::path_facts(&path.display().to_string(), &KnownDirs::default());
    facts
        .real
        .map(PathBuf::from)
        .unwrap_or_else(|| path.to_path_buf())
}

/// Abre la aplicación y espera hasta 5 s a que aparezca una ventana.
pub(crate) fn launch(app: &AppTarget) -> Result<String, String> {
    let before = platform::foreground().map(|w| w.hwnd);
    shell_open(&app.target)?;
    if cfg!(not(windows)) {
        return Ok(format!("Aplicación iniciada: {}.", app.name));
    }
    let start = std::time::Instant::now();
    while start.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(100));
        if let Some(w) = platform::foreground() {
            if !w.is_self && Some(w.hwnd) != before && !w.title.is_empty() {
                return Ok(format!(
                    "Aplicación iniciada: {}. Ventana activa: {} ({}).",
                    app.name, w.title, w.process
                ));
            }
        }
    }
    Ok(format!(
        "Se ha pedido abrir {}, pero en 5 s no ha aparecido ninguna ventana nueva en primer plano. Compruébalo antes de escribir.",
        app.name
    ))
}

// ─────────────────────────────────────────────────────────────────────
// Ventanas (Windows)
// ─────────────────────────────────────────────────────────────────────

#[cfg(windows)]
pub(crate) fn list_windows_text() -> Result<String, String> {
    let wins: Vec<_> = platform::top_windows()
        .into_iter()
        .filter(|w| !w.own)
        .collect();
    if wins.is_empty() {
        return Ok("No hay ventanas visibles.".into());
    }
    let mut titles: Vec<String> = wins.into_iter().map(|w| w.title).collect();
    titles.sort();
    titles.dedup();
    titles.truncate(40);
    Ok(titles
        .into_iter()
        .map(|t| format!("- {t}"))
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(not(windows))]
pub(crate) fn list_windows_text() -> Result<String, String> {
    Err("Gestión de ventanas solo disponible en Windows".into())
}

#[cfg(windows)]
pub(crate) fn focus_window(query: &str) -> Result<String, String> {
    let wins: Vec<_> = platform::top_windows()
        .into_iter()
        .filter(|w| !w.own)
        .collect();
    let q = normalize(query);
    let terms: Vec<&str> = q.split_whitespace().collect();
    if terms.is_empty() {
        return Err("Título de ventana vacío".into());
    }
    let found = wins
        .iter()
        .filter(|w| {
            let t = normalize(&w.title);
            terms.iter().all(|term| t.contains(term))
        })
        .min_by_key(|w| w.title.len());

    let Some(w) = found else {
        let sample: Vec<&str> = wins.iter().take(15).map(|w| w.title.as_str()).collect();
        return Err(format!(
            "No se encontró ninguna ventana que coincida con '{}'. Ventanas abiertas: {}",
            query,
            truncate_chars(&sample.join(" | "), 600)
        ));
    };
    platform::restore_window(w.hwnd)
        .map_err(|e| format!("No se pudo enfocar '{}': {e}", w.title))?;
    Ok(format!("Ventana enfocada: {}.", w.title))
}

#[cfg(not(windows))]
pub(crate) fn focus_window(_query: &str) -> Result<String, String> {
    Err("Gestión de ventanas solo disponible en Windows".into())
}

#[cfg(windows)]
pub(crate) fn window_action(action: &str) -> Result<String, String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        ShowWindow, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    };
    let (flag, label) = match action.to_lowercase().as_str() {
        "minimize" => (SW_MINIMIZE, "Ventana minimizada"),
        "maximize" => (SW_MAXIMIZE, "Ventana maximizada"),
        "restore" => (SW_RESTORE, "Ventana restaurada"),
        other => return Err(format!("Acción de ventana desconocida: {other}")),
    };
    let window = platform::ensure_external_foreground()?;
    unsafe {
        let _ = ShowWindow(HWND(window.hwnd as *mut core::ffi::c_void), flag);
    }
    Ok(format!("{label}: {}.", window.title))
}

#[cfg(not(windows))]
pub(crate) fn window_action(_action: &str) -> Result<String, String> {
    Err("Gestión de ventanas solo disponible en Windows".into())
}

// ─────────────────────────────────────────────────────────────────────
// Teclado / ratón (enigo, multiplataforma)
// ─────────────────────────────────────────────────────────────────────

fn new_enigo() -> Result<enigo::Enigo, String> {
    use enigo::{Enigo, Settings};
    Enigo::new(&Settings::default())
        .map_err(|e| format!("No se pudo inicializar la entrada simulada: {e}"))
}

/// Caracteres que se envían de una vez; entre envíos se puede detener.
const CHUNK_CHARS: usize = 20;

/// Ventana que recibirá la entrada (nunca la de JARVIS).
fn input_window() -> Result<Option<isize>, String> {
    #[cfg(windows)]
    {
        platform::ensure_external_foreground().map(|w| Some(w.hwnd))
    }
    #[cfg(not(windows))]
    {
        Ok(None)
    }
}

#[derive(Debug, PartialEq)]
enum Piece {
    Text(String),
    Enter,
    Tab,
}

/// Trocea el texto; cada salto de línea (`\r\n`, `\r` o `\n`) es un solo Intro.
fn split_typing(text: &str) -> Vec<Piece> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = Vec::new();
    let mut chunk = String::new();
    for c in text.chars() {
        if c == '\n' || c == '\t' {
            if !chunk.is_empty() {
                out.push(Piece::Text(std::mem::take(&mut chunk)));
            }
            out.push(if c == '\n' { Piece::Enter } else { Piece::Tab });
        } else if c != '\0' {
            chunk.push(c);
            if chunk.chars().count() == CHUNK_CHARS {
                out.push(Piece::Text(std::mem::take(&mut chunk)));
            }
        }
    }
    if !chunk.is_empty() {
        out.push(Piece::Text(chunk));
    }
    out
}

pub(crate) fn type_text(text: &str, stop: &dyn Fn() -> bool) -> Result<String, String> {
    use enigo::{Direction, Key, Keyboard};
    let window = input_window()?;
    let mut e = new_enigo()?;
    let mut typed = 0;
    for piece in split_typing(text) {
        if stop() {
            return Err(format!("Detenido tras escribir {typed} caracteres."));
        }
        let moved = window.is_some() && platform::foreground().map(|w| w.hwnd) != window;
        if moved {
            return Err(format!(
                "La ventana activa ha cambiado; dejé de escribir tras {typed} caracteres."
            ));
        }
        let (result, n) = match &piece {
            // De uno en uno: el Bloc de notas de Windows 11 repite el último
            // carácter si le llega el bloque entero de golpe.
            Piece::Text(t) => (
                t.chars().try_for_each(|c| {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                    e.text(c.encode_utf8(&mut [0; 4]))
                }),
                t.chars().count(),
            ),
            Piece::Enter => (e.key(Key::Return, Direction::Click), 1),
            Piece::Tab => (e.key(Key::Tab, Direction::Click), 1),
        };
        result.map_err(|err| format!("Error al escribir: {err}"))?;
        typed += n;
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    Ok(format!("Texto escrito ({typed} caracteres)."))
}

fn map_key(token: &str) -> Result<enigo::Key, String> {
    use enigo::Key;
    let key = match token {
        "ctrl" | "control" => Key::Control,
        "shift" => Key::Shift,
        "alt" => Key::Alt,
        "win" | "meta" | "windows" => Key::Meta,
        "enter" | "return" => Key::Return,
        "tab" => Key::Tab,
        "esc" | "escape" => Key::Escape,
        "space" => Key::Space,
        "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete,
        "insert" | "ins" => Key::Insert,
        "up" | "arrowup" => Key::UpArrow,
        "down" | "arrowdown" => Key::DownArrow,
        "left" | "arrowleft" => Key::LeftArrow,
        "right" | "arrowright" => Key::RightArrow,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown,
        "capslock" => Key::CapsLock,
        "printscreen" | "prtsc" => Key::PrintScr,
        "f1" => Key::F1,
        "f2" => Key::F2,
        "f3" => Key::F3,
        "f4" => Key::F4,
        "f5" => Key::F5,
        "f6" => Key::F6,
        "f7" => Key::F7,
        "f8" => Key::F8,
        "f9" => Key::F9,
        "f10" => Key::F10,
        "f11" => Key::F11,
        "f12" => Key::F12,
        other => {
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => Key::Unicode(c),
                _ => return Err(format!("Tecla no reconocida: '{other}'")),
            }
        }
    };
    Ok(key)
}

pub(crate) fn press_keys(combo: &str) -> Result<String, String> {
    use enigo::{Direction, Keyboard};
    let parts: Vec<String> = combo
        .split('+')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("Indica al menos una tecla".into());
    }
    let keys: Vec<enigo::Key> = parts.iter().map(|p| map_key(p)).collect::<Result<_, _>>()?;
    input_window()?;
    let mut e = new_enigo()?;
    let (mods, last) = keys.split_at(keys.len() - 1);
    for m in mods {
        e.key(*m, Direction::Press)
            .map_err(|err| format!("Error de teclado: {err}"))?;
    }
    let main = last[0];
    let res = e.key(main, Direction::Click);
    for m in mods.iter().rev() {
        let _ = e.key(*m, Direction::Release);
    }
    res.map_err(|err| format!("Error de teclado: {err}"))?;
    Ok(format!("Teclas pulsadas: {combo}."))
}

pub(crate) fn scroll(direction: &str, amount: i32) -> Result<String, String> {
    use enigo::{Axis, Mouse};
    let amount = amount.clamp(1, 30);
    let delta = match direction.to_lowercase().as_str() {
        "up" => -amount,
        "down" => amount,
        other => return Err(format!("Dirección de scroll desconocida: {other}")),
    };
    input_window()?;
    let mut e = new_enigo()?;
    e.scroll(delta, Axis::Vertical)
        .map_err(|err| format!("Error de scroll: {err}"))?;
    Ok(format!("Scroll hacia {direction} ({amount})."))
}

/// Trazos `[x1,y1,x2,y2,...]` en 0..1000, limitados en número.
fn parse_strokes(args: &serde_json::Value) -> Result<Vec<Vec<(i32, i32)>>, String> {
    let bad = || "strokes debe ser una lista de trazos [x1,y1,x2,y2,...] de 0 a 1000".to_string();
    let list = args
        .get("strokes")
        .and_then(|v| v.as_array())
        .ok_or_else(bad)?;
    let mut strokes = Vec::new();
    let mut total = 0;
    for stroke in list.iter().take(60) {
        let numbers = stroke.as_array().ok_or_else(bad)?;
        if numbers.len() < 4 || numbers.len() % 2 != 0 {
            return Err(bad());
        }
        let mut points = Vec::new();
        for pair in numbers.chunks(2) {
            let value = |v: &serde_json::Value| v.as_f64().map(|n| n.clamp(0.0, 1000.0) as i32);
            points.push((
                value(&pair[0]).ok_or_else(bad)?,
                value(&pair[1]).ok_or_else(bad)?,
            ));
        }
        total += points.len();
        if total > 600 {
            break;
        }
        strokes.push(points);
    }
    if strokes.is_empty() {
        return Err(bad());
    }
    Ok(strokes)
}

/// Arrastra el ratón dentro de la ventana activa, en un cuadrado central.
pub(crate) fn draw(args: &serde_json::Value, stop: &dyn Fn() -> bool) -> Result<String, String> {
    use enigo::{Button, Coordinate, Direction, Mouse};
    let strokes = parse_strokes(args)?;
    let window = input_window()?.ok_or("Solo disponible en Windows")?;
    let (left, top, right, bottom) =
        platform::window_rect(window).ok_or("No se pudo medir la ventana")?;
    let (w, h) = (right - left, bottom - top);
    // Fuera quedan la cinta de herramientas, los deslizadores y la barra de estado.
    let side = (w * 84 / 100).min(h * 64 / 100);
    let origin = (left + (w - side) / 2, top + h * 55 / 100 - side / 2);
    let screen = |(x, y): (i32, i32)| (origin.0 + x * side / 1000, origin.1 + y * side / 1000);
    let mut e = new_enigo()?;
    let err = |err: enigo::InputError| format!("No se pudo arrastrar: {err}");
    let check = |(x, y): (i32, i32)| {
        if stop() {
            return Err("Detenido mientras dibujaba.".to_string());
        }
        if platform::window_at(x, y).map(|w| w.hwnd) != Some(window) {
            return Err("Otra ventana tapa el lienzo; dejé de dibujar.".to_string());
        }
        Ok(())
    };
    for stroke in &strokes {
        let mut from = screen(stroke[0]);
        check(from)?;
        e.move_mouse(from.0, from.1, Coordinate::Abs).map_err(err)?;
        std::thread::sleep(std::time::Duration::from_millis(20));
        e.button(Button::Left, Direction::Press).map_err(err)?;
        // El botón se suelta pase lo que pase.
        let drawn: Result<(), String> = stroke[1..].iter().try_for_each(|&point| {
            let to = screen(point);
            check(to)?;
            let steps = ((to.0 - from.0).abs().max((to.1 - from.1).abs()) / 12).max(1);
            for i in 1..=steps {
                e.move_mouse(
                    from.0 + (to.0 - from.0) * i / steps,
                    from.1 + (to.1 - from.1) * i / steps,
                    Coordinate::Abs,
                )
                .map_err(err)?;
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
            from = to;
            Ok(())
        });
        e.button(Button::Left, Direction::Release).map_err(err)?;
        drawn?;
    }
    Ok(format!("Dibujados {} trazos.", strokes.len()))
}

pub(crate) fn media_key(action: &str) -> Result<String, String> {
    use enigo::{Direction, Key, Keyboard};
    let (key, label) = match action.to_lowercase().as_str() {
        "play_pause" | "playpause" | "play" | "pause" => (Key::MediaPlayPause, "reproducir/pausa"),
        "next" | "next_track" | "siguiente" => (Key::MediaNextTrack, "siguiente"),
        "prev" | "previous" | "prev_track" | "anterior" => (Key::MediaPrevTrack, "anterior"),
        "stop" | "detener" => (Key::MediaStop, "detener"),
        other => return Err(format!("Acción multimedia desconocida: {other}")),
    };
    let mut e = new_enigo()?;
    e.key(key, Direction::Click)
        .map_err(|err| format!("Error multimedia: {err}"))?;
    Ok(format!("Tecla multimedia enviada: {label}."))
}

// ─────────────────────────────────────────────────────────────────────
// Volumen (Core Audio, Windows)
// ─────────────────────────────────────────────────────────────────────

#[cfg(windows)]
pub(crate) fn volume(action: &str, value: Option<i64>) -> Result<String, String> {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                .map_err(|e| format!("Audio no disponible: {e}"))?;
        let device = enumerator
            .GetDefaultAudioEndpoint(eRender, eConsole)
            .map_err(|e| format!("Sin dispositivo de salida: {e}"))?;
        let endpoint: IAudioEndpointVolume = device
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("No se pudo abrir el volumen: {e}"))?;
        let current = endpoint
            .GetMasterVolumeLevelScalar()
            .map_err(|e| format!("No se pudo leer el volumen: {e}"))?;
        let muted = endpoint.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        let set_level = |level: f32| {
            endpoint
                .SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())
                .map_err(|e| format!("No se pudo cambiar el volumen: {e}"))
        };
        let unmute = || {
            if muted {
                let _ = endpoint.SetMute(false, std::ptr::null());
            }
        };
        match action.to_lowercase().as_str() {
            "set" => {
                let v = value.ok_or("Falta 'value' (0-100) para la acción 'set'")?;
                let v = v.clamp(0, 100);
                set_level(v as f32 / 100.0)?;
                unmute();
                Ok(format!("Volumen al {v}%."))
            }
            "up" => {
                let step = value.unwrap_or(10).clamp(1, 100) as f32 / 100.0;
                let new = (current + step).min(1.0);
                set_level(new)?;
                unmute();
                Ok(format!("Volumen al {}%.", (new * 100.0).round() as i32))
            }
            "down" => {
                let step = value.unwrap_or(10).clamp(1, 100) as f32 / 100.0;
                let new = (current - step).max(0.0);
                set_level(new)?;
                unmute();
                Ok(format!("Volumen al {}%.", (new * 100.0).round() as i32))
            }
            "mute" => {
                endpoint
                    .SetMute(true, std::ptr::null())
                    .map_err(|e| format!("No se pudo silenciar: {e}"))?;
                Ok("Sistema silenciado.".into())
            }
            "unmute" => {
                endpoint
                    .SetMute(false, std::ptr::null())
                    .map_err(|e| format!("No se pudo activar el sonido: {e}"))?;
                Ok("Sonido activado.".into())
            }
            "get" => Ok(format!(
                "Volumen al {}%{}.",
                (current * 100.0).round() as i32,
                if muted { " (silenciado)" } else { "" }
            )),
            other => Err(format!("Acción de volumen desconocida: '{other}'")),
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn volume(_action: &str, _value: Option<i64>) -> Result<String, String> {
    Err("Control de volumen solo disponible en Windows".into())
}

// ─────────────────────────────────────────────────────────────────────
// Portapapeles
// ─────────────────────────────────────────────────────────────────────

pub(crate) fn clipboard_read() -> Result<String, String> {
    let mut cb =
        arboard::Clipboard::new().map_err(|e| format!("Portapapeles no disponible: {e}"))?;
    match cb.get_text() {
        Ok(text) if !text.trim().is_empty() => Ok(truncate_chars(&text, 8000)),
        Ok(_) => Ok("El portapapeles está vacío.".into()),
        Err(e) => Err(format!("No hay texto en el portapapeles: {e}")),
    }
}

pub(crate) fn clipboard_write(text: &str) -> Result<String, String> {
    let mut cb =
        arboard::Clipboard::new().map_err(|e| format!("Portapapeles no disponible: {e}"))?;
    cb.set_text(text.to_string())
        .map_err(|e| format!("No se pudo copiar: {e}"))?;
    Ok(format!(
        "Copiado al portapapeles ({} caracteres).",
        text.chars().count()
    ))
}

// ─────────────────────────────────────────────────────────────────────
// Capturas de pantalla y OCR
// ─────────────────────────────────────────────────────────────────────

fn primary_monitor() -> Result<xcap::Monitor, String> {
    let monitors =
        xcap::Monitor::all().map_err(|e| format!("No se pudo enumerar monitores: {e}"))?;
    let primary = monitors.iter().find(|m| m.is_primary().unwrap_or(false));
    primary
        .or_else(|| monitors.first())
        .cloned()
        .ok_or_else(|| "No se encontró ningún monitor".to_string())
}

pub(crate) fn screenshot(
    paths: &Paths,
    dirs: &KnownDirs,
    custom_path: Option<&str>,
) -> Result<String, String> {
    let custom = match custom_path {
        Some(p) if !p.trim().is_empty() => Some(platform::resolve_path(p, dirs)?),
        _ => None,
    };
    platform::exclude_own_windows_from_capture();
    let monitor = primary_monitor()?;
    let img = monitor
        .capture_image()
        .map_err(|e| format!("Captura fallida: {e}"))?;
    let path = custom.unwrap_or_else(|| {
        let name = format!(
            "captura_{}.png",
            chrono::Local::now().format("%Y%m%d_%H%M%S")
        );
        paths.screenshots.join(name)
    });
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if path.is_file() {
        super::files::backup(&paths.data.join("backups"), &path)?;
    }
    img.save(&path)
        .map_err(|e| format!("No se pudo guardar la captura: {e}"))?;
    Ok(format!(
        "Captura guardada en {} ({}x{}).",
        path.display(),
        img.width(),
        img.height()
    ))
}

/// Captura temporal para el OCR; se borra al soltarla.
struct OcrShot(PathBuf);

impl Drop for OcrShot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Monitor en el que está el centro de la ventana.
fn window_monitor(hwnd: isize) -> Result<xcap::Monitor, String> {
    let (x, y) = platform::window_center(hwnd).ok_or("No sé dónde está la ventana")?;
    xcap::Monitor::from_point(x, y)
        .map_err(|e| format!("La ventana no está en ningún monitor: {e}"))
}

/// Líneas reconocidas en un monitor y el origen de este.
fn ocr_screen(
    paths: &Paths,
    language: &str,
    monitor: xcap::Monitor,
) -> Result<(Vec<OcrLine>, i32, i32), String> {
    platform::exclude_own_windows_from_capture();
    let mx = monitor.x().unwrap_or(0);
    let my = monitor.y().unwrap_or(0);
    let img = monitor
        .capture_image()
        .map_err(|e| format!("Captura fallida: {e}"))?;
    let shot = OcrShot(paths.data.join("ocr_screen.png"));
    img.save(&shot.0)
        .map_err(|e| format!("No se pudo guardar la captura: {e}"))?;
    let lines = super::ocr::recognize_file(&shot.0, &language_tag(language))?;
    Ok((lines, mx, my))
}

fn language_tag(lang: &str) -> String {
    match lang.to_lowercase().as_str() {
        "es" => "es-ES".into(),
        "en" => "en-US".into(),
        "ca" => "ca-ES".into(),
        "fr" => "fr-FR".into(),
        "de" => "de-DE".into(),
        "pt" => "pt-PT".into(),
        "it" => "it-IT".into(),
        other => other.to_string(),
    }
}

/// Todo el texto del monitor donde está la ventana, sin recortar (para la
/// política de seguridad). Si no se sabe cuál es, falla: no vale otro monitor.
pub(crate) fn screen_text_full(
    paths: &Paths,
    language: &str,
    hwnd: isize,
) -> Result<String, String> {
    let (lines, _, _) = ocr_screen(paths, language, window_monitor(hwnd)?)?;
    Ok(lines
        .iter()
        .map(|l| l.text.trim())
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Texto del portapapeles sin mensajes añadidos: `Some("")` si no hay texto,
/// `None` si no se puede leer.
pub(crate) fn clipboard_text() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    match cb.get_text() {
        Ok(text) => Some(text),
        Err(arboard::Error::ContentNotAvailable) => Some(String::new()),
        Err(_) => None,
    }
}

#[cfg(windows)]
pub(crate) fn read_screen_text(paths: &Paths, language: &str) -> Result<String, String> {
    // El monitor de la ventana activa; si no se sabe, el principal.
    let monitor = platform::foreground()
        .filter(|w| !w.is_self)
        .and_then(|w| window_monitor(w.hwnd).ok())
        .map_or_else(primary_monitor, Ok)?;
    let (lines, _, _) = ocr_screen(paths, language, monitor)?;
    let text = lines
        .iter()
        .map(|l| l.text.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        Ok("No se detectó texto en la pantalla.".into())
    } else {
        Ok(truncate_chars(&text, 6000))
    }
}

#[cfg(not(windows))]
pub(crate) fn read_screen_text(_paths: &Paths, _language: &str) -> Result<String, String> {
    Err("El OCR solo está disponible en Windows".into())
}

struct TextMatch {
    /// Texto del botón o frase que contiene la coincidencia.
    label: String,
    x: i32,
    y: i32,
}

/// Busca el tramo de una línea que contiene **todas** las palabras pedidas.
fn best_match(lines: &[OcrLine], query: &str) -> Option<TextMatch> {
    let query = normalize(query);
    let terms: Vec<&str> = query.split_whitespace().collect();
    if terms.is_empty() {
        return None;
    }
    let hit = |word: &str, term: &str| word == term || (term.len() >= 3 && word.contains(term));
    let mut best: Option<((bool, usize, usize), TextMatch)> = None;
    for line in lines {
        let words: Vec<String> = line.words.iter().map(|w| normalize(&w.text)).collect();
        // Tramo contiguo más corto que cubre todos los términos.
        let span = (0..words.len())
            .filter_map(|start| {
                (start..words.len())
                    .find(|&end| {
                        terms
                            .iter()
                            .all(|t| words[start..=end].iter().any(|w| hit(w, t)))
                    })
                    .map(|end| (start, end))
            })
            .min_by_key(|(a, b)| b - a);
        let Some((start, end)) = span else {
            continue;
        };
        // La etiqueta incluye las palabras pegadas: son el mismo botón.
        let near = |a: usize, b: usize| {
            let (l, r) = (&line.words[a], &line.words[b]);
            r.x - (l.x + l.w) <= l.h.max(r.h)
        };
        let (mut from, mut to) = (start, end);
        while from > 0 && near(from - 1, from) {
            from -= 1;
        }
        while to + 1 < words.len() && near(to, to + 1) {
            to += 1;
        }
        let join = |a: usize, b: usize| {
            line.words[a..=b]
                .iter()
                .map(|w| w.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };
        let label = join(from, to);
        let exact = normalize(&join(start, end)) == query;
        let score = (!exact, label.chars().count(), end - start);
        if best.as_ref().is_none_or(|(s, _)| score < *s) {
            let found = &line.words[start..=end];
            let x0 = found.iter().map(|w| w.x).min()?;
            let y0 = found.iter().map(|w| w.y).min()?;
            let x1 = found.iter().map(|w| w.x + w.w).max()?;
            let y1 = found.iter().map(|w| w.y + w.h).max()?;
            let m = TextMatch {
                label,
                x: (x0 + x1) / 2,
                y: (y0 + y1) / 2,
            };
            best = Some((score, m));
        }
    }
    best.map(|(_, m)| m)
}

/// Localiza un texto en pantalla sin hacer clic.
pub(crate) fn locate_text(
    paths: &Paths,
    language: &str,
    query: &str,
) -> Result<ClickTarget, String> {
    if query.trim().is_empty() {
        return Err("Texto de búsqueda vacío".into());
    }
    let monitor = input_window()?
        .and_then(|hwnd| window_monitor(hwnd).ok())
        .map_or_else(primary_monitor, Ok)?;
    let (lines, mx, my) = ocr_screen(paths, language, monitor)?;
    let Some(m) = best_match(&lines, query) else {
        let sample = lines
            .iter()
            .take(12)
            .map(|l| l.text.trim())
            .collect::<Vec<_>>()
            .join(" | ");
        return Err(format!(
            "No se encontró '{}' en la pantalla. Texto visible: {}",
            query,
            truncate_chars(&sample, 400)
        ));
    };
    let (x, y) = (mx + m.x, my + m.y);
    Ok(ClickTarget {
        label: m.label,
        x,
        y,
        window: platform::window_at(x, y),
        element: platform::element_name_at(x, y),
    })
}

/// Última tabla de controles: ventana y elementos.
static SNAPSHOT: std::sync::Mutex<Option<(Option<isize>, Vec<platform::UiElement>)>> =
    std::sync::Mutex::new(None);
/// Los ids no se reutilizan: un #N viejo falla en vez de pulsar otra cosa.
static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Tabla numerada de los controles de la ventana activa.
pub(crate) fn ui_snapshot() -> Result<String, String> {
    let window = input_window()?;
    let mut elements = platform::ui_elements(window.unwrap_or_default())?;
    for e in &mut elements {
        e.id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let table = elements
        .iter()
        .map(|e| {
            let name = truncate_chars(&e.name.replace(['\n', '\r'], " "), 50);
            format!("#{} {} «{name}» ({},{})", e.id, e.kind, e.x, e.y)
        })
        .collect::<Vec<_>>()
        .join("\n");
    *SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()) = Some((window, elements));
    if table.is_empty() {
        return Err("Esta ventana no expone controles; usa click_text o read_screen.".into());
    }
    Ok(table)
}

/// Objetivo de un clic por id, si el control sigue donde estaba.
pub(crate) fn locate_element(id: u64) -> Result<ClickTarget, String> {
    let gone = || format!("El elemento #{id} ya no está; usa ui_snapshot otra vez.");
    let (window, element) = SNAPSHOT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|(w, list)| list.iter().find(|e| e.id == id).map(|e| (*w, e.clone())))
        .ok_or_else(gone)?;
    if input_window()? != window
        || !platform::element_matches_at(element.x, element.y, &element.name)
    {
        return Err(gone());
    }
    Ok(ClickTarget {
        label: element.name,
        x: element.x,
        y: element.y,
        window: platform::window_at(element.x, element.y),
        element: platform::element_name_at(element.x, element.y),
    })
}

/// Hace clic si en ese punto sigue estando la misma ventana ajena.
pub(crate) fn click_at(target: &ClickTarget) -> Result<String, String> {
    use enigo::{Button, Coordinate, Direction, Mouse};
    let expected = target
        .window
        .as_ref()
        .ok_or("No se sabe qué ventana recibiría el clic")?;
    let now =
        platform::window_at(target.x, target.y).ok_or("No hay ninguna ventana en ese punto")?;
    if now.is_self {
        return Err("Ese punto lo tapa la ventana de JARVIS; muévela o minimízala.".into());
    }
    if now.hwnd != expected.hwnd || now.pid != expected.pid {
        return Err("La ventana ha cambiado desde que se localizó; no he hecho clic.".into());
    }
    let mut e = new_enigo()?;
    e.move_mouse(target.x, target.y, Coordinate::Abs)
        .map_err(|err| format!("No se pudo mover el ratón: {err}"))?;
    std::thread::sleep(std::time::Duration::from_millis(80));
    e.button(Button::Left, Direction::Click)
        .map_err(|err| format!("No se pudo hacer clic: {err}"))?;
    // Dar un instante a que la interfaz reaccione antes de la siguiente captura/OCR.
    std::thread::sleep(std::time::Duration::from_millis(350));
    Ok(format!(
        "Clic en '{}' ({}, {}).",
        truncate_chars(&target.label, 60),
        target.x,
        target.y
    ))
}

// ─────────────────────────────────────────────────────────────────────
// Bloqueo y métricas
// ─────────────────────────────────────────────────────────────────────

#[cfg(windows)]
pub(crate) fn lock_screen() -> Result<String, String> {
    unsafe {
        windows::Win32::System::Shutdown::LockWorkStation()
            .map_err(|e| format!("No se pudo bloquear la sesión: {e}"))?;
    }
    Ok("Sesión bloqueada.".into())
}

#[cfg(not(windows))]
pub(crate) fn lock_screen() -> Result<String, String> {
    Err("Bloqueo de sesión solo disponible en Windows".into())
}

pub(crate) fn system_info() -> Result<String, String> {
    use sysinfo::{Disks, System};
    let mut sys = System::new_all().map_err(|e| format!("sysinfo: {e}"))?;
    sys.refresh_all();
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    sys.refresh_cpu_usage();
    let cpu = sys.global_cpu_usage();
    let total_gb = sys.total_memory() as f64 / 1024.0 / 1024.0 / 1024.0;
    let used_gb = sys.used_memory() as f64 / 1024.0 / 1024.0 / 1024.0;
    let disks = Disks::new_with_refreshed_list().map_err(|e| format!("sysinfo discos: {e}"))?;
    let disk_lines: Vec<String> = (&disks)
        .into_iter()
        .map(|d| {
            let total = d.total_space() as f64 / 1024.0 / 1024.0 / 1024.0;
            let free = d.available_space() as f64 / 1024.0 / 1024.0 / 1024.0;
            format!(
                "  {} ({:.0} GB libres de {:.0} GB)",
                d.mount_point().display(),
                free,
                total
            )
        })
        .collect();
    let uptime_min = System::uptime().unwrap_or(0) / 60;
    Ok(format!(
        "CPU: {cpu:.0}% de uso ({} núcleos)\nMemoria: {used_gb:.1} GB usados de {total_gb:.1} GB\nTiempo encendido: {} h {} min\nDiscos:\n{}\nSistema: {}\nEquipo: {}",
        sys.cpus().len(),
        uptime_min / 60,
        uptime_min % 60,
        disk_lines.join("\n"),
        System::long_os_version().unwrap_or_else(|_| "Windows".into()),
        System::host_name().unwrap_or_default(),
    ))
}

/// Abre una ruta local (o URL) con la aplicación predeterminada.
pub fn open_local_path(path: &str) -> Result<(), String> {
    shell_open(path)
}

/// URL de búsqueda de Google codificada.
pub(crate) fn google_search_url(query: &str) -> String {
    format!("https://www.google.com/search?q={}", percent_encode(query))
}

pub(crate) fn percent_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_search_queries() {
        assert_eq!(percent_encode("recetas de pasta"), "recetas+de+pasta");
        assert_eq!(percent_encode("a&b"), "a%26b");
    }

    #[test]
    fn finds_start_menu_shortcut_by_name() {
        let dir = std::env::temp_dir().join(format!("jarvis_test_sm_{}", std::process::id()));
        let sub = dir.join("Discord Inc");
        std::fs::create_dir_all(&sub).unwrap();
        let discord = sub.join("Discord.lnk");
        std::fs::write(&discord, b"x").unwrap();
        let uninstall = sub.join("Uninstall Discord.lnk");
        std::fs::write(&uninstall, b"x").unwrap();
        let opera = dir.join("Navegador Opera GX.lnk");
        std::fs::write(&opera, b"x").unwrap();

        let roots = vec![dir.clone()];
        assert_eq!(
            find_start_menu_app(&roots, "discord"),
            Some(discord.clone())
        );
        assert_eq!(find_start_menu_app(&roots, "opera gx"), Some(opera.clone()));
        assert_eq!(find_start_menu_app(&roots, "inventada"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unrelated_exe_in_matching_folder_is_not_picked() {
        let dir = std::env::temp_dir().join(format!("jarvis_test_exe_{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Spotify")).unwrap();
        std::fs::write(dir.join("Spotify/migrator.exe"), b"x").unwrap();
        let roots = vec![dir.clone()];
        assert_eq!(find_exe_in(&roots, "spotify"), None);
        std::fs::write(dir.join("Spotify/Spotify.exe"), b"x").unwrap();
        assert_eq!(
            find_exe_in(&roots, "spotify"),
            Some(dir.join("Spotify/Spotify.exe"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn newlines_become_a_single_enter() {
        assert_eq!(
            split_typing(" a\r\nb\n\tc "),
            vec![
                Piece::Text(" a".into()),
                Piece::Enter,
                Piece::Text("b".into()),
                Piece::Enter,
                Piece::Tab,
                Piece::Text("c ".into()),
            ]
        );
    }

    fn line(words: &[(&str, i32)]) -> OcrLine {
        OcrLine {
            text: words.iter().map(|w| w.0).collect::<Vec<_>>().join(" "),
            words: words
                .iter()
                .map(|(t, x)| crate::tools::ocr::OcrWord {
                    text: t.to_string(),
                    x: *x,
                    y: 0,
                    w: 40,
                    h: 20,
                })
                .collect(),
        }
    }

    #[test]
    fn all_terms_must_match_and_label_keeps_the_button() {
        let lines = [
            line(&[("Guardar", 0), ("Cancelar", 300)]),
            line(&[("Comprar", 0), ("ya", 45)]),
        ];
        assert!(best_match(&lines, "guardar como").is_none());
        let m = best_match(&lines, "guardar").unwrap();
        assert_eq!((m.label.as_str(), m.x), ("Guardar", 20));
        assert_eq!(best_match(&lines, "ya").unwrap().label, "Comprar ya");
    }
}
