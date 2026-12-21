//! Herramientas de control del sistema: apps, ventanas, volumen, teclado,
//! ratón, portapapeles, capturas, OCR y métricas.

use crate::config::Paths;
use crate::text::{normalize, truncate_chars};
use serde_json::Value;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub fn arg_str(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Falta el parámetro '{key}'"))
}

#[cfg(windows)]
fn quiet(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
fn quiet(cmd: &mut Command) -> &mut Command {
    cmd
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

/// Lanza un archivo, acceso directo, comando o protocolo con ShellExecuteW.
/// Devuelve error si Windows no pudo iniciarlo (no miente con un `spawn` de cmd).
#[cfg(windows)]
fn shell_open(target: &str) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let verb = HSTRING::from("open");
    let file = HSTRING::from(target);
    let h = unsafe {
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
        Err(format!("Windows no pudo iniciar '{target}' (código {code})"))
    }
}

#[cfg(not(windows))]
fn shell_open(target: &str) -> Result<(), String> {
    Command::new(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("No se pudo iniciar '{target}': {e}"))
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
        } else if s.starts_with(key) || key.starts_with(&s) {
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

/// Busca la aplicación instalada en carpetas habituales (Programs, LocalAppData,
/// Program Files...). Cubre instaladores como Discord (`app-1.x\Discord.exe`).
fn find_installed_app(key: &str) -> Option<PathBuf> {
    if key.is_empty() {
        return None;
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for var in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)", "APPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            roots.push(PathBuf::from(base));
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.insert(1, PathBuf::from(local).join("Programs"));
    }
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let Some(dir_name) = dir.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let dn = normalize(dir_name);
            if dn.is_empty() {
                continue;
            }
            let relevant = dn == key
                || dn.contains(key)
                || (dn.len() >= 3 && key.starts_with(&dn));
            if !relevant {
                continue;
            }
            let mut exes = Vec::new();
            walk_exes(&dir, 0, &mut exes);
            let mut best: Option<(u8, usize, PathBuf)> = None;
            for exe in exes {
                let Some(stem) = exe.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let s = normalize(stem);
                if s.is_empty() || exe_ignored(&s) {
                    continue;
                }
                let rank = if s == key {
                    0u8
                } else if s.starts_with(key) || key.starts_with(&s) {
                    1
                } else {
                    2
                };
                let better = match &best {
                    None => true,
                    Some((b_rank, b_len, _)) => (rank, s.len()) < (*b_rank, *b_len),
                };
                if better {
                    best = Some((rank, s.len(), exe));
                }
            }
            if let Some((_, _, p)) = best {
                return Some(p);
            }
        }
    }
    None
}

/// Último recurso: aplicaciones registradas en el menú Inicio (incluye apps de
/// Microsoft Store) mediante `Get-StartApps`. Devuelve el AppID a lanzar con
/// `explorer.exe shell:AppsFolder\<AppID>`.
#[cfg(windows)]
fn find_start_app_id(key: &str) -> Option<String> {
    let mut cmd = Command::new("powershell");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; Get-StartApps | ConvertTo-Json -Compress",
    ])
    .stdin(Stdio::null())
    .stderr(Stdio::null());
    quiet(&mut cmd);
    let out = cmd.output().ok()?;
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
    let mut best: Option<(u8, usize, String)> = None;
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
        } else if s.starts_with(key) || key.starts_with(&s) {
            1
        } else if s.contains(key) {
            2
        } else {
            continue;
        };
        let better = match &best {
            None => true,
            Some((b_rank, b_len, _)) => (rank, s.len()) < (*b_rank, *b_len),
        };
        if better {
            best = Some((rank, s.len(), id.to_string()));
        }
    }
    best.map(|(_, _, id)| id)
}

pub fn open_app(name: &str) -> Result<String, String> {
    let query = name.trim().trim_matches('"');
    if query.is_empty() {
        return Err("Nombre de aplicación vacío".into());
    }
    let key = normalize(query);
    let alias = APP_ALIASES
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| *v);

    // 1) Alias conocido (notepad, calc, ms-settings:, chrome...).
    if let Some(target) = alias {
        if shell_open(target).is_ok() {
            return Ok(format!("Aplicación iniciada: {name}."));
        }
    }

    // 2) Ruta directa a un ejecutable, acceso directo o carpeta.
    let direct = PathBuf::from(query);
    if direct.exists() && shell_open(query).is_ok() {
        return Ok(format!("Aplicación iniciada: {name}."));
    }

    // 3) Accesos directos del menú Inicio (Discord, Steam, Spotify, Opera GX...).
    if let Some(lnk) = find_start_menu_app(&start_menu_roots(), &key) {
        let path = lnk.to_string_lossy().to_string();
        if shell_open(&path).is_ok() {
            return Ok(format!("Aplicación iniciada: {name}."));
        }
    }

    // 4) Instalaciones típicas (LocalAppData\Discord\app-1.x\Discord.exe...).
    if let Some(exe) = find_installed_app(&key) {
        let path = exe.to_string_lossy().to_string();
        if shell_open(&path).is_ok() {
            return Ok(format!("Aplicación iniciada: {name}."));
        }
    }

    // 5) Aplicaciones registradas en Inicio, incluidas las de Microsoft Store.
    #[cfg(windows)]
    if let Some(app_id) = find_start_app_id(&key) {
        let mut cmd = Command::new("explorer.exe");
        cmd.arg(format!("shell:AppsFolder\\{app_id}"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        quiet(&mut cmd);
        if cmd.spawn().is_ok() {
            return Ok(format!("Aplicación iniciada: {name}."));
        }
    }

    Err(format!(
        "No se encontró la aplicación '{query}'. No se abrió nada. Comprueba el nombre o instálala."
    ))
}

// ─────────────────────────────────────────────────────────────────────
// Ventanas (Windows)
// ─────────────────────────────────────────────────────────────────────

#[cfg(windows)]
struct WinInfo {
    hwnd: windows::Win32::Foundation::HWND,
    title: String,
    minimized: bool,
}

#[cfg(windows)]
fn enumerate_windows() -> Vec<WinInfo> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextLengthW, GetWindowTextW, IsIconic, IsWindowVisible,
    };

    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<WinInfo>);
        if IsWindowVisible(hwnd).as_bool() {
            let len = GetWindowTextLengthW(hwnd);
            if len > 0 {
                let mut buf = vec![0u16; (len + 1) as usize];
                let n = GetWindowTextW(hwnd, &mut buf);
                if n > 0 {
                    let title = String::from_utf16_lossy(&buf[..n as usize]);
                    if !title.trim().is_empty() {
                        list.push(WinInfo {
                            hwnd,
                            title,
                            minimized: IsIconic(hwnd).as_bool(),
                        });
                    }
                }
            }
        }
        BOOL(1)
    }

    let mut list: Vec<WinInfo> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(callback),
            LPARAM(&mut list as *mut Vec<WinInfo> as isize),
        );
    }
    list
}

#[cfg(windows)]
pub fn list_windows_text() -> Result<String, String> {
    let wins = enumerate_windows();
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
pub fn list_windows_text() -> Result<String, String> {
    Err("Gestión de ventanas solo disponible en Windows".into())
}

#[cfg(windows)]
pub fn focus_window(query: &str) -> Result<String, String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, SetForegroundWindow, SetWindowPos, ShowWindow, HWND_NOTOPMOST,
        HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
    };

    let wins = enumerate_windows();
    let q = normalize(query);
    let terms: Vec<String> = q.split_whitespace().map(|s| s.to_string()).collect();
    if terms.is_empty() {
        return Err("Título de ventana vacío".into());
    }
    let found = wins
        .iter()
        .filter(|w| {
            let t = normalize(&w.title);
            terms.iter().all(|term| t.contains(term.as_str()))
        })
        .min_by_key(|w| w.title.len());

    let Some(w) = found else {
        let sample: Vec<String> = wins.iter().take(15).map(|w| w.title.clone()).collect();
        return Err(format!(
            "No se encontró ninguna ventana que coincida con '{}'. Ventanas abiertas: {}",
            query,
            truncate_chars(&sample.join(" | "), 600)
        ));
    };

    unsafe {
        if w.minimized {
            let _ = ShowWindow(w.hwnd, SW_RESTORE);
        }
        let _ = ShowWindow(w.hwnd, SW_SHOW);
        // Truco del topmost para que Windows permita robar el foco.
        let _ = SetWindowPos(
            w.hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetWindowPos(
            w.hwnd,
            Some(HWND_NOTOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = BringWindowToTop(w.hwnd);
        let _ = SetForegroundWindow(w.hwnd);
    }
    Ok(format!("Ventana enfocada: {}.", w.title))
}

#[cfg(not(windows))]
pub fn focus_window(_query: &str) -> Result<String, String> {
    Err("Gestión de ventanas solo disponible en Windows".into())
}

#[cfg(windows)]
pub fn window_action(action: &str) -> Result<String, String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, ShowWindow, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    };
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return Err("No hay ninguna ventana activa".into());
    }
    let (flag, label) = match action.to_lowercase().as_str() {
        "minimize" => (SW_MINIMIZE, "Ventana minimizada."),
        "maximize" => (SW_MAXIMIZE, "Ventana maximizada."),
        "restore" => (SW_RESTORE, "Ventana restaurada."),
        other => return Err(format!("Acción de ventana desconocida: {other}")),
    };
    unsafe {
        let _ = ShowWindow(hwnd, flag);
    }
    Ok(label.into())
}

#[cfg(not(windows))]
pub fn window_action(_action: &str) -> Result<String, String> {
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

pub fn type_text(text: &str) -> Result<String, String> {
    use enigo::Keyboard;
    let mut e = new_enigo()?;
    e.text(text).map_err(|err| format!("Error al escribir: {err}"))?;
    Ok(format!("Texto escrito ({} caracteres).", text.chars().count()))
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

pub fn press_keys(combo: &str) -> Result<String, String> {
    use enigo::{Direction, Keyboard};
    let parts: Vec<String> = combo
        .split('+')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("Indica al menos una tecla".into());
    }
    let keys: Vec<enigo::Key> = parts
        .iter()
        .map(|p| map_key(p))
        .collect::<Result<_, _>>()?;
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

pub fn scroll(direction: &str, amount: i32) -> Result<String, String> {
    use enigo::{Axis, Mouse};
    let amount = amount.clamp(1, 30);
    let delta = match direction.to_lowercase().as_str() {
        "up" => -amount,
        "down" => amount,
        other => return Err(format!("Dirección de scroll desconocida: {other}")),
    };
    let mut e = new_enigo()?;
    e.scroll(delta, Axis::Vertical)
        .map_err(|err| format!("Error de scroll: {err}"))?;
    Ok(format!("Scroll hacia {direction} ({amount})."))
}

pub fn media_key(action: &str) -> Result<String, String> {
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
pub fn volume(action: &str, value: Option<i64>) -> Result<String, String> {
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
        let muted = endpoint
            .GetMute()
            .map(|b| b.as_bool())
            .unwrap_or(false);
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
pub fn volume(_action: &str, _value: Option<i64>) -> Result<String, String> {
    Err("Control de volumen solo disponible en Windows".into())
}

// ─────────────────────────────────────────────────────────────────────
// Portapapeles
// ─────────────────────────────────────────────────────────────────────

pub fn clipboard_read() -> Result<String, String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| format!("Portapapeles no disponible: {e}"))?;
    match cb.get_text() {
        Ok(text) if !text.trim().is_empty() => Ok(truncate_chars(&text, 8000)),
        Ok(_) => Ok("El portapapeles está vacío.".into()),
        Err(e) => Err(format!("No hay texto en el portapapeles: {e}")),
    }
}

pub fn clipboard_write(text: &str) -> Result<String, String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| format!("Portapapeles no disponible: {e}"))?;
    cb.set_text(text.to_string())
        .map_err(|e| format!("No se pudo copiar: {e}"))?;
    Ok(format!("Copiado al portapapeles ({} caracteres).", text.chars().count()))
}

// ─────────────────────────────────────────────────────────────────────
// Capturas de pantalla y OCR
// ─────────────────────────────────────────────────────────────────────

fn primary_monitor() -> Result<xcap::Monitor, String> {
    let monitors = xcap::Monitor::all().map_err(|e| format!("No se pudo enumerar monitores: {e}"))?;
    let primary = monitors.iter().find(|m| m.is_primary().unwrap_or(false));
    primary
        .or_else(|| monitors.first())
        .cloned()
        .ok_or_else(|| "No se encontró ningún monitor".to_string())
}

pub fn screenshot(paths: &Paths, custom_path: Option<&str>) -> Result<String, String> {
    let monitor = primary_monitor()?;
    let img = monitor
        .capture_image()
        .map_err(|e| format!("Captura fallida: {e}"))?;
    let path: PathBuf = match custom_path {
        Some(p) if !p.trim().is_empty() => {
            let p = PathBuf::from(p.trim());
            if p.is_absolute() {
                p
            } else {
                paths.data.join(p)
            }
        }
        _ => {
            let name = format!(
                "captura_{}.png",
                chrono::Local::now().format("%Y%m%d_%H%M%S")
            );
            paths.screenshots.join(name)
        }
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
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

fn capture_to_ocr_file(paths: &Paths) -> Result<(PathBuf, i32, i32), String> {
    let monitor = primary_monitor()?;
    let mx = monitor.x().unwrap_or(0);
    let my = monitor.y().unwrap_or(0);
    let img = monitor
        .capture_image()
        .map_err(|e| format!("Captura fallida: {e}"))?;
    let path = paths.data.join("ocr_screen.png");
    img.save(&path)
        .map_err(|e| format!("No se pudo guardar la captura: {e}"))?;
    Ok((path, mx, my))
}

#[cfg(windows)]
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

#[cfg(windows)]
pub fn read_screen_text(paths: &Paths, language: &str) -> Result<String, String> {
    let (file, _, _) = capture_to_ocr_file(paths)?;
    let lines = super::ocr::recognize_file(&file, &language_tag(language))?;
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
pub fn read_screen_text(_paths: &Paths, _language: &str) -> Result<String, String> {
    Err("El OCR solo está disponible en Windows".into())
}

#[cfg(windows)]
pub fn click_on_text(paths: &Paths, language: &str, query: &str) -> Result<String, String> {
    use enigo::{Button, Coordinate, Direction, Mouse};
    let (file, mx, my) = capture_to_ocr_file(paths)?;
    let lines = super::ocr::recognize_file(&file, &language_tag(language))?;
    let qn = normalize(query);
    let terms: Vec<&str> = qn.split_whitespace().filter(|t| t.len() >= 2).collect();
    if terms.is_empty() {
        return Err("Texto de búsqueda vacío".into());
    }

    let mut best: Option<(usize, i32, i32, i32, i32, String)> = None;
    for line in &lines {
        let ln = normalize(&line.text);
        let matched_terms = terms.iter().filter(|t| ln.contains(**t)).count();
        if matched_terms == 0 {
            continue;
        }
        // Unir los rectángulos de las palabras que coinciden con la consulta.
        let mut rects: Vec<(i32, i32, i32, i32)> = Vec::new();
        for w in &line.words {
            let wn = normalize(&w.text);
            if terms
                .iter()
                .any(|t| wn.contains(*t) || (t.len() >= 4 && t.contains(wn.as_str())))
            {
                rects.push((w.x, w.y, w.x + w.w, w.y + w.h));
            }
        }
        if rects.is_empty() {
            for w in &line.words {
                rects.push((w.x, w.y, w.x + w.w, w.y + w.h));
            }
        }
        if rects.is_empty() {
            continue;
        }
        let x0 = rects.iter().map(|r| r.0).min().unwrap();
        let y0 = rects.iter().map(|r| r.1).min().unwrap();
        let x1 = rects.iter().map(|r| r.2).max().unwrap();
        let y1 = rects.iter().map(|r| r.3).max().unwrap();
        let better = best
            .as_ref()
            .map(|b| matched_terms > b.0)
            .unwrap_or(true);
        if better {
            best = Some((matched_terms, x0, y0, x1, y1, line.text.clone()));
        }
    }

    let Some((_, x0, y0, x1, y1, text)) = best else {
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

    let cx = mx + (x0 + x1) / 2;
    let cy = my + (y0 + y1) / 2;
    let mut e = new_enigo()?;
    e.move_mouse(cx, cy, Coordinate::Abs)
        .map_err(|err| format!("No se pudo mover el ratón: {err}"))?;
    std::thread::sleep(std::time::Duration::from_millis(80));
    e.button(Button::Left, Direction::Click)
        .map_err(|err| format!("No se pudo hacer clic: {err}"))?;
    // Dar un instante a que la interfaz reaccione antes de la siguiente captura/OCR.
    std::thread::sleep(std::time::Duration::from_millis(350));
    Ok(format!("Clic en '{}' ({cx}, {cy}).", truncate_chars(&text, 60)))
}

#[cfg(not(windows))]
pub fn click_on_text(_paths: &Paths, _language: &str, _query: &str) -> Result<String, String> {
    Err("El OCR solo está disponible en Windows".into())
}

// ─────────────────────────────────────────────────────────────────────
// Bloqueo y métricas
// ─────────────────────────────────────────────────────────────────────

#[cfg(windows)]
pub fn lock_screen() -> Result<String, String> {
    unsafe {
        windows::Win32::System::Shutdown::LockWorkStation()
            .map_err(|e| format!("No se pudo bloquear la sesión: {e}"))?;
    }
    Ok("Sesión bloqueada.".into())
}

#[cfg(not(windows))]
pub fn lock_screen() -> Result<String, String> {
    Err("Bloqueo de sesión solo disponible en Windows".into())
}

pub fn system_info() -> Result<String, String> {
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

/// Abre una ruta local con la aplicación predeterminada.
pub fn open_local_path(path: &str) -> Result<(), String> {
    let mut cmd = Command::new("cmd");
    cmd.args(["/C", "start", "", path])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    quiet(&mut cmd);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("No se pudo abrir '{path}': {e}"))
}

/// URL de búsqueda de Google codificada.
pub fn google_search_url(query: &str) -> String {
    format!("https://www.google.com/search?q={}", percent_encode(query))
}

pub fn percent_encode(s: &str) -> String {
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
        assert_eq!(find_start_menu_app(&roots, "discord"), Some(discord.clone()));
        assert_eq!(find_start_menu_app(&roots, "opera gx"), Some(opera.clone()));
        assert_eq!(find_start_menu_app(&roots, "inventada"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
