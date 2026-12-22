//! Rutas: normalización y clasificación de accesos a archivos.
//!
//! Todo se hace sobre texto (rutas de Windows) y ante la duda se bloquea.
//! Los enlaces y uniones solo se detectan a través de [`PathFacts::real`].

use crate::{Decision, KnownDirs, PathFacts, PolicyCfg, Risk};

/// Tipo de acceso que se pretende sobre una ruta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Create,
    Overwrite,
    Delete,
    MoveFrom,
    Execute,
}

/// Máximo de elementos que se permite borrar o mover de una vez.
const MAX_ITEMS: u64 = 500;

/// Extensiones que ejecutan código o cambian la configuración al crearse.
const EXECUTABLE: &[&str] = &[
    "exe",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "ps1xml",
    "vbs",
    "vbe",
    "js",
    "jse",
    "msi",
    "msp",
    "mst",
    "lnk",
    "url",
    "reg",
    "scr",
    "hta",
    "wsf",
    "wsh",
    "com",
    "jar",
    "dll",
    "sys",
    "drv",
    "cpl",
    "msc",
    "pif",
    "inf",
    "scf",
    "gadget",
    "application",
    "appref-ms",
    "settingcontent-ms",
    "library-ms",
    "search-ms",
    "py",
    "pyw",
    "sh",
    "iso",
    "img",
    "vhd",
    "vhdx",
    "chm",
    "docm",
    "xlsm",
    "pptm",
    "msix",
    "appx",
    "appxbundle",
    "msixbundle",
    "xll",
    "ahk",
    "au3",
    "theme",
    "themepack",
];

/// Documentos que se pueden abrir sin preguntar.
const DOCUMENTS: &[&str] = &[
    "txt", "md", "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp", "rtf",
    "csv", "json", "xml", "log", "png", "jpg", "jpeg", "gif", "bmp", "webp", "tif", "tiff", "heic",
    "mp3", "wav", "flac", "m4a", "ogg", "mp4", "mkv", "avi", "mov", "webm", "epub", "zip", "7z",
    "rar",
];

/// Carpetas de nivel superior protegidas en cualquier unidad.
const SYSTEM_TOP: &[&str] = &[
    "windows",
    "programdata",
    "recovery",
    "boot",
    "efi",
    "system volume information",
    "$recycle.bin",
    "$windows.~bt",
    "$windows.~ws",
    "$winreagent",
    "config.msi",
    "msocache",
];

/// Archivos de arranque, paginación e hibernación (en la raíz de la unidad).
const BOOT_FILES: &[&str] = &[
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "bootmgr",
    "bootnxt",
    "ntldr",
    "ntdetect.com",
    "boot.ini",
    "bootsect.bak",
    "dumpstack.log",
    "dumpstack.log.tmp",
    "autoexec.bat",
    "config.sys",
    "io.sys",
    "msdos.sys",
];

/// Carpetas habituales del perfil que no se pueden mover ni borrar enteras.
const PROFILE_FOLDERS: &[&str] = &[
    "desktop",
    "documents",
    "downloads",
    "pictures",
    "music",
    "videos",
    "onedrive",
    "favorites",
    "contacts",
    "links",
    "saved games",
    "searches",
    "3d objects",
    "onedrive\\desktop",
    "onedrive\\documents",
    "onedrive\\documentos",
    "onedrive\\pictures",
    "onedrive\\imágenes",
    "onedrive\\escritorio",
];

const SECRET_DIRS: &[&str] = &[".ssh", ".gnupg", ".aws", ".kube", ".azure"];

fn block(rule: &'static str, reason: &str) -> Decision {
    Decision::block(rule, reason)
}

fn bad(reason: &str) -> Decision {
    block("ruta_no_valida", reason)
}

/// Si el texto apunta a un recurso de red (`\\servidor\recurso`). Se decide sin
/// tocar el disco: el solo hecho de consultarlo enviaría las credenciales.
pub fn is_unc(raw: &str, dirs: &KnownDirs) -> bool {
    let s = raw.trim().trim_matches('"').replace('/', "\\");
    let local_verbatim = s
        .strip_prefix("\\\\?\\")
        .or_else(|| s.strip_prefix("\\??\\"))
        .is_some_and(is_drive);
    if !local_verbatim && (s.starts_with("\\\\") || s.starts_with("\\??\\")) {
        return true;
    }
    normalize(&s, dirs).is_ok_and(|n| n.starts_with("\\\\"))
}

/// Ruta Windows absoluta y canónica a partir del texto recibido.
pub fn normalize(raw: &str, dirs: &KnownDirs) -> Result<String, Decision> {
    normalize_with(raw, dirs, true, true)
}

fn check_chars(s: &str) -> Result<(), Decision> {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    };
    if s.chars().any(hidden) {
        return Err(bad("La ruta contiene caracteres de control u ocultos."));
    }
    Ok(())
}

fn env_value<'a>(dirs: &'a KnownDirs, name: &str) -> Result<&'a str, Decision> {
    let wanted = name.to_lowercase();
    dirs.env
        .iter()
        .find(|(k, _)| k.to_lowercase() == wanted)
        .map(|(_, v)| v.as_str())
        .ok_or_else(|| bad("La ruta usa una variable de entorno desconocida."))
}

/// Expande `~`, `%VAR%`, `$env:VAR` y `${env:VAR}` (una sola pasada).
fn expand(raw: &str, dirs: &KnownDirs) -> Result<String, Decision> {
    let mut rest = raw;
    let mut out = String::new();
    if rest == "~" || rest.starts_with("~\\") || rest.starts_with("~/") {
        if dirs.home.is_empty() {
            return Err(bad("No se conoce la carpeta personal."));
        }
        out.push_str(&dirs.home);
        rest = &rest[1..];
    }
    while let Some(c) = rest.chars().next() {
        if c == '%' {
            if let Some(end) = rest[1..].find('%') {
                let name = &rest[1..1 + end];
                if name.is_empty() {
                    return Err(bad("Variable de entorno vacía."));
                }
                out.push_str(env_value(dirs, name)?);
                rest = &rest[end + 2..];
                continue;
            }
        }
        if c == '$' {
            let head: String = rest
                .chars()
                .take(6)
                .collect::<String>()
                .to_ascii_lowercase();
            if head.starts_with("${") || head.starts_with("$(") {
                let end = rest.find('}');
                match end {
                    Some(end) if head == "${env:" => {
                        out.push_str(env_value(dirs, &rest[6..end])?);
                        rest = &rest[end + 1..];
                        continue;
                    }
                    _ => return Err(bad("Expresión no admitida en la ruta.")),
                }
            }
            if head.starts_with("$env:") {
                let tail = &rest[5..];
                let len = tail
                    .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
                    .unwrap_or(tail.len());
                if len == 0 {
                    return Err(bad("Variable de entorno vacía."));
                }
                out.push_str(env_value(dirs, &tail[..len])?);
                rest = &tail[len..];
                continue;
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    Ok(out)
}

fn is_drive(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_reserved(component: &str) -> bool {
    let stem = component.split('.').next().unwrap_or("").trim_end();
    let stem = stem.to_lowercase();
    if ["con", "prn", "aux", "nul", "conin$", "conout$", "clock$"].contains(&stem.as_str()) {
        return true;
    }
    let mut chars = stem.chars();
    let prefix: String = chars.by_ref().take(3).collect();
    let tail: Vec<char> = chars.collect();
    (prefix == "com" || prefix == "lpt")
        && tail.len() == 1
        && (tail[0].is_ascii_digit() || matches!(tail[0], '¹' | '²' | '³'))
}

fn push_components(out: &mut Vec<String>, rest: &str) -> Result<(), Decision> {
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            _ => {
                let clean = part.trim_end_matches(['.', ' ']);
                if clean.is_empty() {
                    return Err(bad("Componente de ruta ambiguo."));
                }
                if clean.contains(':') {
                    return Err(bad(
                        "Flujos alternativos de datos y proveedores no admitidos.",
                    ));
                }
                if clean.contains(['*', '?', '<', '>', '|', '"']) {
                    return Err(bad("La ruta contiene comodines o caracteres no válidos."));
                }
                if is_reserved(clean) {
                    return Err(bad("Nombre de dispositivo reservado."));
                }
                out.push(clean.to_string());
            }
        }
    }
    Ok(())
}

fn normalize_with(
    raw: &str,
    dirs: &KnownDirs,
    expand_vars: bool,
    allow_relative: bool,
) -> Result<String, Decision> {
    check_chars(raw)?;
    let expanded = if expand_vars {
        expand(raw, dirs)?
    } else {
        raw.to_string()
    };
    check_chars(&expanded)?;
    if expanded.trim().is_empty() || expanded.len() > 32_000 {
        return Err(bad("Ruta vacía o demasiado larga."));
    }
    let mut s = expanded.replace('/', "\\");
    let lower = s.to_lowercase();
    if ["globalroot", "volume{", "physicaldrive"]
        .iter()
        .any(|x| lower.contains(x))
        || s.starts_with("\\\\.\\")
    {
        return Err(bad(
            "Las rutas de dispositivo o volumen no están permitidas.",
        ));
    }
    if let Some(rest) = s
        .strip_prefix("\\\\?\\")
        .or_else(|| s.strip_prefix("\\??\\"))
    {
        if rest.to_ascii_lowercase().starts_with("unc\\") {
            s = format!("\\\\{}", &rest[4..]);
        } else if is_drive(rest) && rest[2..].starts_with('\\') {
            s = rest.to_string();
        } else {
            return Err(bad("Prefijo de ruta no admitido."));
        }
    }

    if let Some(unc) = s.strip_prefix("\\\\") {
        let mut it = unc.splitn(3, '\\');
        let server = it.next().unwrap_or("").trim_end_matches(['.', ' ']);
        let share = it.next().unwrap_or("").trim_end_matches(['.', ' ']);
        let rest = it.next().unwrap_or("");
        let invalid =
            |x: &str| x.is_empty() || x.contains([':', '*', '?', '<', '>', '|', '"', '%']);
        if invalid(server) || invalid(share) {
            return Err(bad("Ruta de red no válida."));
        }
        let host = server.to_lowercase();
        let own = env_value(dirs, "COMPUTERNAME").ok().map(str::to_lowercase);
        let loopback = host.starts_with("localhost")
            || host.starts_with("127.")
            || host == "0.0.0.0"
            || host.ends_with(".ipv6-literal.net")
            || host.chars().all(|c| c.is_ascii_digit())
            || host.starts_with("0x")
            || own.as_deref() == Some(host.as_str());
        if loopback || share.ends_with('$') {
            return Err(bad(
                "Recursos administrativos o locales por red no permitidos.",
            ));
        }
        let mut comps = Vec::new();
        push_components(&mut comps, rest)?;
        let mut out = format!("\\\\{server}\\{share}");
        for c in comps {
            out.push('\\');
            out.push_str(&c);
        }
        return Ok(out);
    }

    let base = || -> Result<String, Decision> {
        if !allow_relative || dirs.base.is_empty() {
            return Err(bad("No se puede resolver una ruta relativa."));
        }
        normalize_with(&dirs.base, dirs, false, false)
    };

    let (drive, rest) = if is_drive(&s) {
        let drive = s[..1].to_ascii_uppercase();
        let tail = &s[2..];
        if tail.starts_with('\\') {
            (drive, tail.to_string())
        } else {
            let b = base()?;
            if !is_drive(&b) || !b[..1].eq_ignore_ascii_case(&drive) {
                return Err(bad("Ruta relativa a una unidad desconocida."));
            }
            (drive, format!("{}\\{}", &b[2..], tail))
        }
    } else {
        let b = base()?;
        if s.starts_with('\\') {
            if !is_drive(&b) {
                return Err(bad("No se puede resolver la raíz de la ruta."));
            }
            (b[..1].to_string(), s.clone())
        } else if is_drive(&b) {
            (b[..1].to_string(), format!("{}\\{}", &b[2..], s))
        } else {
            let joined = format!("{b}\\{s}");
            return normalize_with(&joined, dirs, false, false);
        }
    };
    let mut comps = Vec::new();
    push_components(&mut comps, &rest)?;
    Ok(format!("{drive}:\\{}", comps.join("\\")))
}

/// Ruta normalizada, troceada y en minúsculas para comparar.
#[derive(Clone, Debug)]
struct P {
    unc: bool,
    root: String,
    comps: Vec<String>,
}

impl P {
    fn new(normalized: &str) -> Self {
        let lower = normalized.to_lowercase();
        let unc = lower.starts_with("\\\\");
        let mut parts = lower
            .split('\\')
            .filter(|c| !c.is_empty())
            .map(String::from);
        let root = if unc {
            let server = parts.next().unwrap_or_default();
            let share = parts.next().unwrap_or_default();
            format!("\\\\{server}\\{share}")
        } else {
            parts.next().unwrap_or_default()
        };
        Self {
            unc,
            root,
            comps: parts.collect(),
        }
    }

    fn within(&self, base: &P) -> bool {
        self.root == base.root && self.comps.starts_with(&base.comps)
    }

    fn inside(&self, base: &P) -> bool {
        self.within(base) && self.comps.len() > base.comps.len()
    }

    fn is(&self, other: &P) -> bool {
        self.root == other.root && self.comps == other.comps
    }

    fn has(&self, name: &str) -> bool {
        self.comps.iter().any(|c| c == name)
    }

    fn name(&self) -> &str {
        self.comps.last().map_or("", String::as_str)
    }

    fn ext(&self) -> &str {
        self.name().rsplit_once('.').map_or("", |(_, e)| e)
    }

    fn short_name(&self) -> bool {
        self.comps.iter().any(|c| {
            c.as_bytes()
                .windows(2)
                .any(|w| w[0] == b'~' && w[1].is_ascii_digit())
        })
    }
}

/// Carpetas configuradas, ya normalizadas.
struct Zones {
    home: P,
    users_root: Option<P>,
    system: Vec<P>,
    appdata: Vec<P>,
    known: Vec<P>,
    jarvis_data: P,
    jarvis_install: Option<P>,
    shots: Option<P>,
    extra: Vec<P>,
}

impl Zones {
    fn new(cfg: &PolicyCfg) -> Result<Self, Decision> {
        let d = &cfg.dirs;
        let fail = || {
            block(
                "configuracion",
                "La lista de carpetas protegidas no es válida.",
            )
        };
        let req = |s: &str| {
            normalize_with(s, d, false, false)
                .map(|n| P::new(&n))
                .map_err(|_| fail())
        };
        let opt = |s: &str| {
            if s.is_empty() {
                Ok(None)
            } else {
                req(s).map(Some)
            }
        };
        let list = |v: &[String]| -> Result<Vec<P>, Decision> {
            v.iter().filter(|s| !s.is_empty()).map(|s| req(s)).collect()
        };
        let home = req(&d.home)?;
        let jarvis_data = req(&d.jarvis_data)?;
        let mut system = vec![req(&d.system_root)?];
        system.extend(list(&d.program_files)?);
        system.extend(opt(&d.program_data)?);
        let shots = opt(&d.jarvis_screenshots)?
            .filter(|s| s.comps.len() >= 2 && !home.within(s) && !jarvis_data.within(s));
        Ok(Self {
            users_root: opt(&d.users_root)?,
            system,
            appdata: list(&d.appdata)?,
            known: list(&d.known_folders)?,
            jarvis_install: opt(d.jarvis_install.as_deref().unwrap_or(""))?,
            shots,
            extra: list(&cfg.extra_protected)?,
            home,
            jarvis_data,
        })
    }

    /// Dentro de la carpeta de capturas (única excepción en los datos de JARVIS).
    fn in_shots(&self, p: &P) -> bool {
        self.shots.as_ref().is_some_and(|s| p.inside(s))
    }

    fn in_appdata(&self, p: &P) -> bool {
        p.has("appdata") || self.appdata.iter().any(|a| p.within(a))
    }

    fn in_users(&self, p: &P) -> bool {
        (!p.unc && p.comps.first().is_some_and(|c| c == "users"))
            || self.users_root.as_ref().is_some_and(|u| p.within(u))
    }

    fn mutation_blocked(&self, p: &P) -> Option<(&'static str, &'static str)> {
        if p.unc {
            return Some(("red", "No modifico nada en carpetas de red."));
        }
        if p.short_name() {
            return Some(("nombre_corto", "No modifico rutas con nombres cortos (~N)."));
        }
        if p.comps.is_empty() {
            return Some(("raiz", "No modifico la raíz de una unidad."));
        }
        let top = p.comps[0].as_str();
        if SYSTEM_TOP.contains(&top)
            || top.starts_with("program files")
            || top.starts_with("windows.old")
            || (p.comps.len() == 1 && BOOT_FILES.contains(&top))
            || self.system.iter().any(|s| p.within(s))
        {
            return Some((
                "sistema",
                "Es parte del sistema operativo o de los programas.",
            ));
        }
        if self.in_users(p) && !p.inside(&self.home) {
            return Some((
                "perfil",
                "No modifico perfiles de usuario completos o ajenos.",
            ));
        }
        if p.is(&self.home) {
            return Some(("perfil", "No modifico tu carpeta de usuario entera."));
        }
        if self.known.iter().any(|k| p.is(k))
            || (p.inside(&self.home)
                && PROFILE_FOLDERS.contains(&p.comps[self.home.comps.len()..].join("\\").as_str()))
        {
            return Some((
                "carpeta_principal",
                "No modifico una carpeta principal entera.",
            ));
        }
        if SECRET_DIRS.iter().any(|s| p.has(s)) {
            return Some(("secretos", "Carpeta de claves y credenciales."));
        }
        let documents = |i: usize| {
            let parent = P {
                unc: p.unc,
                root: p.root.clone(),
                comps: p.comps[..i].to_vec(),
            };
            matches!(parent.name(), "documents" | "documentos" | "mis documentos")
                || self.known.iter().any(|k| parent.is(k))
        };
        if p.has("windowspowershell")
            || p.comps
                .iter()
                .enumerate()
                .any(|(i, c)| c == "powershell" && documents(i))
        {
            return Some(("perfil_powershell", "Carpeta de perfil de PowerShell."));
        }
        if !self.in_shots(p) {
            if self.in_appdata(p)
                || (p.inside(&self.home)
                    && matches!(
                        p.comps[self.home.comps.len()].as_str(),
                        "application data" | "local settings"
                    ))
            {
                return Some(("appdata", "No modifico datos de aplicaciones (AppData)."));
            }
            if p.within(&self.jarvis_data)
                || self.jarvis_install.as_ref().is_some_and(|j| p.within(j))
            {
                return Some(("jarvis", "No modifico los archivos del propio JARVIS."));
            }
        }
        if self.extra.iter().any(|e| p.within(e)) {
            return Some(("protegida", "Ruta protegida en la configuración."));
        }
        if self.protected().any(|z| z.inside(p)) {
            return Some((
                "contiene_protegida",
                "La carpeta contiene rutas protegidas.",
            ));
        }
        None
    }

    fn protected(&self) -> impl Iterator<Item = &P> {
        self.system
            .iter()
            .chain(&self.appdata)
            .chain(&self.known)
            .chain(&self.extra)
            .chain(&self.users_root)
            .chain(&self.jarvis_install)
            .chain([&self.home, &self.jarvis_data])
    }

    fn read_blocked(&self, p: &P) -> Option<(&'static str, &'static str)> {
        let name = p.name();
        if p.within(&self.jarvis_data) && !self.in_shots(p) {
            return Some((
                "jarvis",
                "La configuración y memoria de JARVIS son privadas.",
            ));
        }
        let key_name = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"]
            .iter()
            .any(|k| name.starts_with(k) && !name.ends_with(".pub"));
        if key_name
            || matches!(p.ext(), "ppk" | "key" | "pfx" | "p12")
            || SECRET_DIRS.iter().any(|s| p.has(s))
            || matches!(
                name,
                ".git-credentials" | ".netrc" | "_netrc" | "consolehost_history.txt"
            )
            || (p.has(".docker") && name == "config.json")
        {
            return Some(("secretos", "Claves privadas y credenciales."));
        }
        let under_appdata = self.in_appdata(p);
        let browser = matches!(
            name,
            "login data"
                | "cookies"
                | "web data"
                | "key3.db"
                | "key4.db"
                | "logins.json"
                | "cookies.sqlite"
        ) || (under_appdata
            && [
                "user data",
                "firefox",
                "opera software",
                "thunderbird",
                "vivaldi",
                "chromium",
            ]
            .iter()
            .any(|c| p.has(c)));
        if browser {
            return Some((
                "navegador",
                "Perfil del navegador (contraseñas y sesiones).",
            ));
        }
        let ms_store = (under_appdata || p.has("programdata"))
            && p.has("microsoft")
            && [
                "credentials",
                "protect",
                "vault",
                "crypto",
                "systemcertificates",
            ]
            .iter()
            .any(|c| p.has(c));
        let hive = (p.has("windows") || self.system.first().is_some_and(|s| p.within(s)))
            && ((p.has("system32") && p.has("config"))
                || p.has("ntds")
                || p.has("repair")
                || p.has("panther"));
        if ms_store
            || hive
            || name.starts_with("ntuser.dat")
            || name.starts_with("usrclass.dat")
            || matches!(name, "pagefile.sys" | "hiberfil.sys" | "swapfile.sys")
        {
            return Some(("credenciales", "Almacén de credenciales de Windows."));
        }
        None
    }

    fn read(&self, p: &P) -> Decision {
        if let Some((rule, reason)) = self.read_blocked(p) {
            return block(rule, reason);
        }
        let name = p.name();
        if p.unc {
            Decision::confirm(Risk::High, "red", "Lectura de una carpeta de red.")
        } else if name == ".env"
            || name.starts_with(".env.")
            || matches!(p.ext(), "env" | "kdbx" | "pem")
        {
            Decision::confirm(
                Risk::High,
                "secretos",
                "El archivo puede contener secretos.",
            )
        } else if self.in_appdata(p) && !self.in_shots(p) {
            Decision::confirm(Risk::High, "appdata", "Lectura de datos de aplicaciones.")
        } else if self.in_users(p) && !p.within(&self.home) && !p.comps.is_empty() {
            if p.comps.len() > 1 {
                Decision::confirm(Risk::High, "perfil", "Lectura de otro perfil de usuario.")
            } else {
                Decision::Allow
            }
        } else {
            Decision::Allow
        }
    }

    fn one(&self, p: &P, f: &PathFacts, access: Access) -> Decision {
        match access {
            Access::Read => {
                if p.short_name() && f.real.is_none() {
                    let d = Decision::confirm(Risk::High, "nombre_corto", "Nombre corto (~N).");
                    return self.read(p).worst(d);
                }
                self.read(p)
            }
            Access::Execute => self.execute(p, f),
            _ => {
                if let Some((rule, reason)) = self.mutation_blocked(p) {
                    return block(rule, reason);
                }
                match access {
                    Access::Delete | Access::MoveFrom => {
                        if access == Access::MoveFrom {
                            // Mover un secreto permitiría leerlo luego desde otro sitio.
                            if let Some((rule, reason)) = self.read_blocked(p) {
                                if !self.in_shots(p) {
                                    return block(rule, reason);
                                }
                            }
                        }
                        if f.items > MAX_ITEMS {
                            return block("demasiados", "Son demasiados elementos de una vez.");
                        }
                        Decision::confirm(Risk::High, "borrar_mover", "Borra o mueve archivos.")
                    }
                    Access::Overwrite => {
                        Decision::confirm(Risk::High, "sobrescribir", "Sobrescribe un archivo.")
                    }
                    _ => {
                        if EXECUTABLE.contains(&p.ext())
                            || matches!(p.name(), "autorun.inf" | "desktop.ini")
                            || p.has(".git")
                        {
                            Decision::confirm(
                                Risk::High,
                                "crea_ejecutable",
                                "Crea un archivo que puede ejecutar código.",
                            )
                        } else if p.has(".vscode")
                            || (p.inside(&self.home)
                                && p.comps[self.home.comps.len()].starts_with('.'))
                        {
                            Decision::confirm(
                                Risk::High,
                                "configuracion_oculta",
                                "Crea un archivo de configuración que otros programas obedecen.",
                            )
                        } else if p.inside(&self.home)
                            || self.known.iter().any(|k| p.inside(k))
                            || self.in_shots(p)
                        {
                            Decision::Allow
                        } else {
                            Decision::confirm(
                                Risk::Low,
                                "fuera_de_perfil",
                                "Crea un archivo fuera de tu carpeta personal.",
                            )
                        }
                    }
                }
            }
        }
    }

    fn execute(&self, p: &P, f: &PathFacts) -> Decision {
        if !f.exists {
            return block("abrir_inexistente", "La ruta no existe.");
        }
        let read = self.read(p);
        let own = if f.is_dir {
            Decision::Allow
        } else if matches!(p.ext(), "exe" | "msi") {
            if p.unc {
                block("ejecutar_red", "No ejecuto programas desde la red.")
            } else {
                Decision::confirm(Risk::High, "ejecutar", "Ejecuta un programa.")
            }
        } else if matches!(p.ext(), "html" | "htm" | "svg" | "docm" | "xlsm" | "pptm") {
            Decision::confirm(
                Risk::High,
                "contenido_activo",
                "El documento puede ejecutar código.",
            )
        } else if DOCUMENTS.contains(&p.ext()) {
            Decision::Allow
        } else {
            block(
                "ejecutar_script",
                "No abro scripts, accesos directos ni tipos desconocidos.",
            )
        };
        own.worst(read)
    }
}

/// Ruta escrita y ruta real, normalizadas.
fn both(f: &PathFacts, dirs: &KnownDirs) -> Result<Vec<P>, Decision> {
    let mut out = vec![P::new(&normalize(&f.arg, dirs)?)];
    if let Some(real) = &f.real {
        out.push(P::new(&normalize_with(real, dirs, false, false)?));
    }
    Ok(out)
}

/// Decide sobre una ruta evaluando la escrita y la real; gana la más estricta.
pub fn classify(f: &PathFacts, access: Access, cfg: &PolicyCfg) -> Decision {
    let (zones, paths) = match Zones::new(cfg).and_then(|z| Ok((z, both(f, &cfg.dirs)?))) {
        Ok(v) => v,
        Err(d) => return d,
    };
    let mut d = Decision::Allow;
    if f.exists && f.real.is_none() {
        d = match access {
            Access::Read => Decision::confirm(
                Risk::High,
                "sin_ruta_real",
                "No se ha verificado la ruta real.",
            ),
            _ => return block("sin_ruta_real", "No se ha podido verificar la ruta real."),
        };
    }
    for p in &paths {
        d = d.worst(zones.one(p, f, access));
    }
    d
}

/// Origen de una copia o compresión: además de las reglas de lectura, no puede
/// arrastrar secretos que luego se leerían desde la copia.
pub(crate) fn classify_source(f: &PathFacts, cfg: &PolicyCfg) -> Decision {
    let (zones, paths) = match Zones::new(cfg).and_then(|z| Ok((z, both(f, &cfg.dirs)?))) {
        Ok(v) => v,
        Err(d) => return d,
    };
    let mut d = classify(f, Access::Read, cfg);
    if f.exists && f.real.is_none() {
        d = d.worst(block(
            "sin_ruta_real",
            "No se ha podido verificar el origen.",
        ));
    }
    for p in &paths {
        // Carpetas del sistema que contienen almacenes de credenciales.
        let system_holder = matches!(
            p.comps.join("\\").as_str(),
            "windows" | "windows\\system32" | "programdata" | "programdata\\microsoft"
        );
        let secret_holder = !p.unc
            && !zones.in_shots(p)
            && (p.comps.is_empty()
                || system_holder
                || p.short_name() && f.real.is_none()
                || zones.in_appdata(p)
                || zones.home.within(p)
                || zones.jarvis_data.within(p)
                || zones.appdata.iter().any(|a| a.within(p))
                || zones.users_root.as_ref().is_some_and(|u| u.within(p)));
        if secret_holder {
            d = d.worst(block(
                "copia_sensible",
                "No copio carpetas que contienen datos privados.",
            ));
        }
    }
    d
}
