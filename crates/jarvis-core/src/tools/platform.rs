//! Lo que se sabe del equipo: ventanas, privilegios, carpetas y rutas.

use crate::config::Paths;
use jarvis_safety::{KnownDirs, PathFacts, WindowCtx};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Por encima de esta cifra se deja de contar.
const MAX_COUNT: u64 = 501;

// ───────────────────────────── Rutas ─────────────────────────────

/// Las rutas de red se rechazan sin consultarlas: basta un acceso para que
/// Windows envíe las credenciales del usuario al servidor.
fn refuse_unc(raw: &str, dirs: &KnownDirs) -> Result<(), String> {
    if jarvis_safety::paths::is_unc(raw, dirs) {
        return Err("No accedo a carpetas de red.".into());
    }
    Ok(())
}

/// Ruta con la que deben trabajar las herramientas de archivos.
#[cfg(windows)]
pub fn resolve_path(raw: &str, dirs: &KnownDirs) -> Result<PathBuf, String> {
    refuse_unc(raw, dirs)?;
    jarvis_safety::paths::normalize(raw.trim(), dirs)
        .map(PathBuf::from)
        .map_err(|d| match d {
            jarvis_safety::Decision::Block { reason, .. } => reason,
            _ => "Ruta no válida.".to_string(),
        })
}

/// Fuera de Windows (pruebas): `~`, rutas relativas a la base y `..`.
#[cfg(not(windows))]
pub fn resolve_path(raw: &str, dirs: &KnownDirs) -> Result<PathBuf, String> {
    use std::path::Component;
    refuse_unc(raw, dirs)?;
    let raw = raw.trim();
    if raw.is_empty() || raw.chars().any(char::is_control) {
        return Err("Ruta no válida.".into());
    }
    let joined = match raw.strip_prefix("~/") {
        Some(rest) => Path::new(&dirs.home).join(rest),
        None if raw == "~" => PathBuf::from(&dirs.home),
        None => Path::new(&dirs.base).join(raw),
    };
    let mut out = PathBuf::new();
    for c in joined.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    Ok(out)
}

fn strip_verbatim(p: PathBuf) -> PathBuf {
    let Some(s) = p.to_str() else { return p };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match s.strip_prefix(r"\\?\") {
        Some(rest) => PathBuf::from(rest),
        None => p,
    }
}

/// Ruta real: enlaces resueltos o, si no existe, la del antecesor más cercano
/// más el resto. `None` si no se puede verificar.
fn real_path(path: &Path) -> Option<PathBuf> {
    let mut current = path;
    let mut rest = Vec::new();
    while fs::symlink_metadata(current).is_err() {
        rest.push(current.file_name()?);
        current = current.parent()?;
    }
    let mut out = strip_verbatim(fs::canonicalize(current).ok()?);
    out.extend(rest.iter().rev());
    Some(out)
}

/// Cuenta lo que hay dentro de una carpeta, sin seguir enlaces.
fn count_items(dir: &Path) -> u64 {
    let mut count = 0;
    let mut pending = vec![dir.to_path_buf()];
    while let Some(d) = pending.pop() {
        // Lo que no se puede leer se trata como «demasiado».
        let Ok(entries) = fs::read_dir(&d) else {
            return MAX_COUNT;
        };
        for entry in entries {
            let Ok(entry) = entry else { return MAX_COUNT };
            count += 1;
            if count >= MAX_COUNT {
                return MAX_COUNT;
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                pending.push(entry.path());
            }
        }
    }
    count
}

/// Hechos en disco sobre un argumento de ruta, para la política.
pub fn path_facts(arg: &str, dirs: &KnownDirs) -> PathFacts {
    let arg = arg.trim();
    let mut facts = PathFacts {
        arg: arg.to_string(),
        ..PathFacts::default()
    };
    // `resolve_path` rechaza las rutas de red antes de cualquier acceso a disco.
    let Ok(path) = resolve_path(arg, dirs) else {
        return facts;
    };
    facts.exists = fs::symlink_metadata(&path).is_ok();
    facts.real = real_path(&path).map(|p| p.display().to_string());
    facts.is_dir = fs::metadata(&path).is_ok_and(|m| m.is_dir());
    if facts.is_dir {
        facts.items = count_items(&path);
    }
    facts
}

fn canonical_string(p: &Path) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    real_path(&abs).unwrap_or(abs).display().to_string()
}

fn env_dir(name: &str) -> Option<String> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(|v| canonical_string(Path::new(&v)))
}

/// Carpetas conocidas del equipo, en forma canónica.
pub fn known_dirs(paths: &Paths) -> KnownDirs {
    let home = env_dir("USERPROFILE")
        .or_else(|| env_dir("HOME"))
        .unwrap_or_default();
    let system_root = env_dir("SystemRoot").unwrap_or_else(|| r"C:\Windows".to_string());

    let mut env = BTreeMap::new();
    for name in [
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
        "ALLUSERSPROFILE",
        "PUBLIC",
        "OneDrive",
    ] {
        if let Some(v) = env_dir(name) {
            env.insert(name.to_string(), v);
        }
    }
    for name in [
        "SystemDrive",
        "HOMEDRIVE",
        "HOMEPATH",
        "COMPUTERNAME",
        "USERNAME",
    ] {
        if let Ok(v) = std::env::var(name) {
            env.insert(name.to_string(), v);
        }
    }
    env.insert("USERPROFILE".into(), home.clone());
    env.insert("SystemRoot".into(), system_root.clone());
    env.insert("windir".into(), system_root.clone());

    let collect = |names: &[&str]| -> Vec<String> {
        let mut out: Vec<String> = names.iter().filter_map(|n| env.get(*n).cloned()).collect();
        out.sort();
        out.dedup();
        out
    };
    let program_files = collect(&["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]);
    let appdata = collect(&["APPDATA", "LOCALAPPDATA"]);

    let (documents, known_folders) = user_folders(&home);

    // Si el ejecutable está suelto en una carpeta del usuario, esa carpeta no
    // se convierte en «la instalación de JARVIS».
    let jarvis_install = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(canonical_string))
        .filter(|d| *d != home && !known_folders.contains(d) && Path::new(d).parent().is_some());

    KnownDirs {
        users_root: Path::new(&home)
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default(),
        home,
        system_root,
        program_files,
        program_data: env.get("ProgramData").cloned().unwrap_or_default(),
        appdata,
        known_folders,
        jarvis_data: canonical_string(&paths.data),
        jarvis_screenshots: canonical_string(&paths.screenshots),
        jarvis_install,
        base: documents,
        env,
    }
}

/// Documentos y la lista de carpetas principales (respeta OneDrive).
#[cfg(windows)]
fn user_folders(home: &str) -> (String, Vec<String>) {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
        FOLDERID_Pictures, FOLDERID_Videos, SHGetKnownFolderPath, KF_FLAG_DEFAULT,
    };
    let get = |id| unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        path.map(|p| canonical_string(Path::new(&p)))
    };
    let documents = get(&FOLDERID_Documents).unwrap_or_else(|| format!(r"{home}\Documents"));
    let mut folders = vec![documents.clone()];
    folders.extend(
        [
            &FOLDERID_Desktop,
            &FOLDERID_Downloads,
            &FOLDERID_Music,
            &FOLDERID_Pictures,
            &FOLDERID_Videos,
        ]
        .into_iter()
        .filter_map(|id| get(id)),
    );
    (documents, folders)
}

#[cfg(not(windows))]
fn user_folders(home: &str) -> (String, Vec<String>) {
    let folders: Vec<String> = [
        "Documents",
        "Desktop",
        "Downloads",
        "Pictures",
        "Music",
        "Videos",
    ]
    .iter()
    .map(|n| Path::new(home).join(n).display().to_string())
    .collect();
    (folders[0].clone(), folders)
}

// ─────────────────────────── Ventanas ────────────────────────────

/// Ventana activa, con el control enfocado si se puede saber. La URL del
/// navegador no se obtiene (`url` queda siempre en `None`).
pub fn foreground() -> Option<WindowCtx> {
    #[cfg(windows)]
    {
        win::foreground()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Control pulsable de una ventana. Nunca guarda su contenido.
#[derive(Clone, Debug)]
pub struct UiElement {
    pub id: u64,
    pub name: String,
    pub kind: &'static str,
    pub x: i32,
    pub y: i32,
}

/// Controles visibles y con nombre de una ventana (UI Automation).
pub fn ui_elements(hwnd: isize) -> Result<Vec<UiElement>, String> {
    #[cfg(windows)]
    {
        win::ui_elements(hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        Err("Solo disponible en Windows".into())
    }
}

/// ¿Sigue en ese punto el control con ese nombre (o uno que lo contiene)?
pub fn element_matches_at(x: i32, y: i32, name: &str) -> bool {
    #[cfg(windows)]
    {
        win::element_matches_at(x, y, name)
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y, name);
        false
    }
}

/// Ventana de nivel superior que recibiría un clic en ese punto.
pub fn window_at(x: i32, y: i32) -> Option<WindowCtx> {
    #[cfg(windows)]
    {
        win::window_at(x, y)
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        None
    }
}

/// Centro de una ventana en coordenadas de pantalla.
/// Izquierda, arriba, derecha y abajo de una ventana.
pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
    #[cfg(windows)]
    {
        win::window_rect(hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

pub fn window_center(hwnd: isize) -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        win::window_center(hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        None
    }
}

/// Nombre accesible del control que hay en un punto (UI Automation).
pub fn element_name_at(x: i32, y: i32) -> Option<String> {
    #[cfg(windows)]
    {
        win::element_name_at(x, y)
    }
    #[cfg(not(windows))]
    {
        let _ = (x, y);
        None
    }
}

/// Garantiza que la entrada no vaya a JARVIS: si la ventana activa es la
/// propia, pasa a la siguiente ventana ajena.
pub fn ensure_external_foreground() -> Result<WindowCtx, String> {
    #[cfg(windows)]
    {
        win::ensure_external_foreground()
    }
    #[cfg(not(windows))]
    {
        Err("Gestión de ventanas solo disponible en Windows".into())
    }
}

/// Restaura y trae al frente una ventana, comprobando que lo ha conseguido.
pub fn restore_window(hwnd: isize) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::restore_window(hwnd)
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        Err("Gestión de ventanas solo disponible en Windows".into())
    }
}

/// `true` si JARVIS o el proceso de `window` tienen privilegios de
/// administrador (o no se puede saber el de la ventana).
pub fn is_elevated(window: Option<&WindowCtx>) -> bool {
    #[cfg(windows)]
    {
        win::is_elevated(window)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        false
    }
}

/// Las ventanas de JARVIS no aparecen en las capturas ni en el OCR.
pub fn exclude_own_windows_from_capture() {
    #[cfg(windows)]
    win::exclude_own_windows_from_capture();
}

/// Posición del puntero real, en píxeles físicos.
pub fn cursor_pos() -> Option<(i32, i32)> {
    #[cfg(windows)]
    {
        win::cursor_pos()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Centra en ese punto la ventana propia con ese título, sin darle el foco,
/// encima de todo y fuera de las capturas.
pub fn place_overlay(title: &str, x: i32, y: i32) {
    #[cfg(windows)]
    win::place_overlay(title, x, y);
    #[cfg(not(windows))]
    let _ = (title, x, y);
}

#[cfg(windows)]
pub(crate) use win::top_windows;

#[cfg(windows)]
mod win {
    use super::WindowCtx;
    use std::time::{Duration, Instant};
    use windows::core::{BOOL, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, POINT, RECT};
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DwmSetWindowAttribute, DWMNCRP_DISABLED, DWMWA_BORDER_COLOR,
        DWMWA_CLOAKED, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_DONOTROUND,
    };
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentProcess, GetCurrentThreadId, OpenProcess, OpenProcessToken,
        QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationValuePattern, TreeScope_Descendants,
        UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
        UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId, UIA_DocumentControlTypeId,
        UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_IsEnabledPropertyId,
        UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_ListItemControlTypeId,
        UIA_MenuItemControlTypeId, UIA_NamePropertyId, UIA_RadioButtonControlTypeId,
        UIA_TabItemControlTypeId, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
        UIA_CONTROLTYPE_ID,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetAncestor, GetClassNameW, GetCursorPos,
        GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow,
        SetWindowDisplayAffinity, SetWindowLongW, SetWindowPos, ShowWindow, WindowFromPoint,
        GA_ROOT, GA_ROOTOWNER, GWL_EXSTYLE, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, WDA_EXCLUDEFROMCAPTURE,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    };

    fn handle(hwnd: isize) -> HWND {
        HWND(hwnd as *mut core::ffi::c_void)
    }

    fn title(hwnd: HWND) -> String {
        let mut buf = [0u16; 512];
        let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn class(hwnd: HWND) -> String {
        let mut buf = [0u16; 256];
        let n = unsafe { GetClassNameW(hwnd, &mut buf) };
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }

    fn pid_of(hwnd: HWND) -> u32 {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        pid
    }

    fn process_file(pid: u32) -> String {
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                return String::new();
            };
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                h,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            );
            let _ = CloseHandle(h);
            if ok.is_err() {
                return String::new();
            }
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit('\\').next().unwrap_or("").to_string()
        }
    }

    fn context(hwnd: HWND) -> Option<WindowCtx> {
        if hwnd.0.is_null() {
            return None;
        }
        let pid = pid_of(hwnd);
        Some(WindowCtx {
            hwnd: hwnd.0 as isize,
            pid,
            is_self: pid == std::process::id(),
            process: process_file(pid),
            class: class(hwnd),
            title: title(hwnd),
            url: None,
            focused_name: None,
            focused_is_password: None,
            focused_is_text: None,
            focused_value: None,
        })
    }

    /// Caracteres del control enfocado que se miran.
    const MAX_VALUE: usize = 4096;

    fn automation() -> Option<IUIAutomation> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()
        }
    }

    /// Nombre, tipo, contenido y «es contraseña» del control enfocado.
    fn focused(ctx: &mut WindowCtx) {
        unsafe {
            let Some(element) = automation().and_then(|a| a.GetFocusedElement().ok()) else {
                return;
            };
            ctx.focused_name = element
                .CurrentName()
                .ok()
                .map(|n| String::from_utf16_lossy(&n));
            ctx.focused_is_password = element.CurrentIsPassword().ok().map(|b| b.as_bool());
            ctx.focused_is_text = element
                .CurrentControlType()
                .ok()
                .map(|t| t == UIA_EditControlTypeId || t == UIA_DocumentControlTypeId);
            if ctx.focused_is_password != Some(true) {
                ctx.focused_value = element
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.CurrentValue())
                    .ok()
                    .map(|v| {
                        String::from_utf16_lossy(&v)
                            .chars()
                            .take(MAX_VALUE)
                            .collect()
                    });
            }
        }
    }

    pub fn element_name_at(x: i32, y: i32) -> Option<String> {
        unsafe {
            let element = automation()?.ElementFromPoint(POINT { x, y }).ok()?;
            let name = String::from_utf16_lossy(&element.CurrentName().ok()?);
            (!name.trim().is_empty()).then_some(name)
        }
    }

    const MAX_ELEMENTS: usize = 90;

    #[allow(non_upper_case_globals)]
    fn kind_of(t: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
        Some(match t {
            UIA_ButtonControlTypeId => "botón",
            UIA_HyperlinkControlTypeId => "enlace",
            UIA_EditControlTypeId => "campo",
            UIA_CheckBoxControlTypeId => "casilla",
            UIA_RadioButtonControlTypeId => "opción",
            UIA_ComboBoxControlTypeId => "desplegable",
            UIA_ListItemControlTypeId => "elemento",
            UIA_MenuItemControlTypeId => "menú",
            UIA_TabItemControlTypeId => "pestaña",
            UIA_TreeItemControlTypeId => "nodo",
            UIA_DocumentControlTypeId => "documento",
            _ => return None,
        })
    }

    pub fn ui_elements(hwnd: isize) -> Result<Vec<super::UiElement>, String> {
        let err = |e: windows::core::Error| format!("No se pudo leer la interfaz: {e}");
        let automation = automation().ok_or("UI Automation no está disponible")?;
        for attempt in 0..2 {
            let mut out = Vec::new();
            unsafe {
                let root = automation.ElementFromHandle(handle(hwnd)).map_err(err)?;
                let cache = automation.CreateCacheRequest().map_err(err)?;
                for property in [
                    UIA_NamePropertyId,
                    UIA_ControlTypePropertyId,
                    UIA_BoundingRectanglePropertyId,
                    UIA_IsEnabledPropertyId,
                    UIA_IsOffscreenPropertyId,
                    UIA_IsPasswordPropertyId,
                ] {
                    cache.AddProperty(property).map_err(err)?;
                }
                let condition = automation.ControlViewCondition().map_err(err)?;
                let all = root
                    .FindAllBuildCache(TreeScope_Descendants, &condition, &cache)
                    .map_err(err)?;
                for i in 0..all.Length().map_err(err)? {
                    if out.len() >= MAX_ELEMENTS {
                        break;
                    }
                    let Ok(e) = all.GetElement(i) else { continue };
                    if !e.CachedIsEnabled().is_ok_and(|b| b.as_bool())
                        || e.CachedIsOffscreen().is_ok_and(|b| b.as_bool())
                    {
                        continue;
                    }
                    let Some(kind) = e.CachedControlType().ok().and_then(kind_of) else {
                        continue;
                    };
                    let Ok(r) = e.CachedBoundingRectangle() else {
                        continue;
                    };
                    if r.right <= r.left || r.bottom <= r.top {
                        continue;
                    }
                    let password = e.CachedIsPassword().is_ok_and(|b| b.as_bool());
                    let name = if password {
                        "campo de contraseña".to_string()
                    } else {
                        e.CachedName()
                            .map(|n| String::from_utf16_lossy(&n))
                            .unwrap_or_default()
                    };
                    if name.trim().is_empty() {
                        continue;
                    }
                    out.push(super::UiElement {
                        id: 0,
                        name,
                        kind,
                        x: r.left + (r.right - r.left) / 2,
                        y: r.top + (r.bottom - r.top) / 2,
                    });
                }
            }
            // Chromium activa la accesibilidad al primer acceso: un segundo intento.
            if !out.is_empty() || attempt == 1 {
                return Ok(out);
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
        Ok(Vec::new())
    }

    pub fn element_matches_at(x: i32, y: i32, name: &str) -> bool {
        let want = crate::text::normalize(name);
        unsafe {
            let Some(automation) = automation() else {
                return false;
            };
            let Ok(walker) = automation.ControlViewWalker() else {
                return false;
            };
            let mut element = automation.ElementFromPoint(POINT { x, y }).ok();
            // El punto suele caer en un hijo (texto, icono) del control.
            for _ in 0..5 {
                let Some(e) = element else { break };
                if e.CurrentName()
                    .is_ok_and(|n| crate::text::normalize(&String::from_utf16_lossy(&n)) == want)
                {
                    return true;
                }
                element = walker.GetParentElement(&e).ok();
            }
        }
        false
    }

    pub fn window_rect(hwnd: isize) -> Option<(i32, i32, i32, i32)> {
        let mut r = RECT::default();
        unsafe { GetWindowRect(handle(hwnd), &mut r).ok()? };
        Some((r.left, r.top, r.right, r.bottom))
    }

    pub fn window_center(hwnd: isize) -> Option<(i32, i32)> {
        let mut r = RECT::default();
        unsafe { GetWindowRect(handle(hwnd), &mut r).ok()? };
        Some((
            r.left + (r.right - r.left) / 2,
            r.top + (r.bottom - r.top) / 2,
        ))
    }

    pub fn foreground() -> Option<WindowCtx> {
        let mut ctx = context(unsafe { GetForegroundWindow() })?;
        if !ctx.is_self {
            focused(&mut ctx);
        }
        Some(ctx)
    }

    pub fn window_at(x: i32, y: i32) -> Option<WindowCtx> {
        unsafe {
            let hit = WindowFromPoint(POINT { x, y });
            if hit.0.is_null() {
                return None;
            }
            context(GetAncestor(hit, GA_ROOT))
        }
    }

    /// Ventana visible con título, en orden de apilado.
    pub(crate) struct TopWindow {
        pub hwnd: isize,
        pub title: String,
        pub own: bool,
        /// Puede recibir la entrada: ni minimizada, ni oculta, ni del escritorio.
        pub usable: bool,
    }

    unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<HWND>);
        list.push(hwnd);
        BOOL(1)
    }

    fn all_windows() -> Vec<HWND> {
        let mut list: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumWindows(Some(collect), LPARAM(&mut list as *mut Vec<HWND> as isize));
        }
        list
    }

    fn ex_style(hwnd: HWND) -> u32 {
        unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 }
    }

    fn cloaked(hwnd: HWND) -> bool {
        let mut value = 0u32;
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &mut value as *mut u32 as *mut _,
                size_of::<u32>() as u32,
            )
            .is_ok()
                && value != 0
        }
    }

    pub(crate) fn top_windows() -> Vec<TopWindow> {
        all_windows()
            .into_iter()
            .filter(|&h| unsafe { IsWindowVisible(h).as_bool() } && !cloaked(h))
            .filter_map(|h| {
                let title = title(h);
                if title.trim().is_empty() {
                    return None;
                }
                let shell = matches!(
                    class(h).as_str(),
                    "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
                );
                Some(TopWindow {
                    hwnd: h.0 as isize,
                    title,
                    own: pid_of(h) == std::process::id(),
                    usable: !shell
                        && ex_style(h) & WS_EX_TOOLWINDOW.0 == 0
                        && !unsafe { IsIconic(h).as_bool() },
                })
            })
            .collect()
    }

    pub fn restore_window(hwnd: isize) -> Result<(), String> {
        let h = handle(hwnd);
        unsafe {
            if !IsWindow(Some(h)).as_bool() {
                return Err("La ventana ya no existe.".into());
            }
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            // Compartir la cola de entrada con la ventana activa permite ceder el foco.
            let me = GetCurrentThreadId();
            let front = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let attached =
                front != 0 && front != me && AttachThreadInput(me, front, true).as_bool();
            if ex_style(h) & WS_EX_TOPMOST.0 == 0 {
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
                let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            }
            let _ = BringWindowToTop(h);
            let _ = SetForegroundWindow(h);
            if attached {
                let _ = AttachThreadInput(me, front, false);
            }
            let start = Instant::now();
            loop {
                let now = GetForegroundWindow();
                if now == h || GetAncestor(now, GA_ROOTOWNER) == h {
                    return Ok(());
                }
                if start.elapsed() > Duration::from_millis(600) {
                    return Err("Windows no ha permitido traer la ventana al frente.".into());
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        }
    }

    pub fn ensure_external_foreground() -> Result<WindowCtx, String> {
        if let Some(ctx) = foreground() {
            if !ctx.is_self {
                return Ok(ctx);
            }
        }
        let target = top_windows()
            .into_iter()
            .find(|w| !w.own && w.usable)
            .ok_or("No hay ninguna ventana a la que enviar la entrada.")?;
        restore_window(target.hwnd)?;
        match foreground() {
            Some(ctx) if !ctx.is_self => Ok(ctx),
            _ => Err("No se pudo salir de la ventana de JARVIS.".into()),
        }
    }

    fn token_elevated(process: HANDLE) -> Option<bool> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
            let mut info = TOKEN_ELEVATION::default();
            let mut len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut info as *mut _ as *mut _),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            );
            let _ = CloseHandle(token);
            ok.ok()?;
            Some(info.TokenIsElevated != 0)
        }
    }

    pub fn is_elevated(window: Option<&WindowCtx>) -> bool {
        if token_elevated(unsafe { GetCurrentProcess() }) != Some(false) {
            return true;
        }
        let Some(window) = window else {
            return false;
        };
        unsafe {
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, window.pid) else {
                return true;
            };
            let elevated = token_elevated(h);
            let _ = CloseHandle(h);
            elevated != Some(false)
        }
    }

    pub fn cursor_pos() -> Option<(i32, i32)> {
        let mut p = POINT::default();
        unsafe { GetCursorPos(&mut p).ok()? };
        Some((p.x, p.y))
    }

    pub fn place_overlay(wanted: &str, x: i32, y: i32) {
        for h in all_windows() {
            if pid_of(h) != std::process::id() || title(h) != wanted {
                continue;
            }
            unsafe {
                let extra = (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as i32;
                let style = GetWindowLongW(h, GWL_EXSTYLE);
                if style & extra != extra {
                    SetWindowLongW(h, GWL_EXSTYLE, style | extra);
                    let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
                    // Sin marco ni sombra de Windows 11: si no, se ve un cuadrado.
                    for (attribute, value) in [
                        (DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED.0),
                        (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND.0),
                        (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE as i32),
                    ] {
                        let _ = DwmSetWindowAttribute(
                            h,
                            attribute,
                            std::ptr::from_ref(&value).cast(),
                            4,
                        );
                    }
                }
                let mut r = RECT::default();
                if GetWindowRect(h, &mut r).is_ok() {
                    let _ = SetWindowPos(
                        h,
                        Some(HWND_TOPMOST),
                        x - (r.right - r.left) / 2,
                        y - (r.bottom - r.top) / 2,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
        }
    }

    pub fn exclude_own_windows_from_capture() {
        for h in all_windows() {
            if pid_of(h) == std::process::id() {
                unsafe {
                    let _ = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE);
                }
            }
        }
    }
}
