//! Análisis de comandos de PowerShell.
//!
//! Es una lista de permitidos, no de prohibidos: solo se admite una tubería de
//! `Cmdlet -Parámetro literal`. Lo que se ejecuta es [`ParsedCommand::render`],
//! reconstruido desde lo analizado, nunca el texto original.

use crate::paths::{self, Access};
use crate::{Decision, PathFacts, PolicyCfg, Risk};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Switch,
    Value,
    /// Lista separada por comas (solo nombres de propiedades).
    List,
}
use Kind::{List, Switch, Value};

struct Spec {
    name: &'static str,
    params: &'static [(&'static str, Kind)],
    positional: &'static [&'static str],
    /// Puede ir detrás de `|` (solo transforma objetos).
    filter: bool,
    mutates: bool,
}

macro_rules! spec {
    ($name:literal, $filter:literal, $mutates:literal, [$($p:literal : $k:expr),*], [$($pos:literal),*]) => {
        Spec {
            name: $name,
            params: &[$(($p, $k)),*],
            positional: &[$($pos),*],
            filter: $filter,
            mutates: $mutates,
        }
    };
}

const SPECS: &[Spec] = &[
    spec!("Get-ChildItem", false, false,
        ["Path": Value, "LiteralPath": Value, "Filter": Value, "Recurse": Switch, "Force": Switch,
         "File": Switch, "Directory": Switch, "Hidden": Switch, "Name": Switch, "Depth": Value],
        ["Path", "Filter"]),
    spec!("Get-Item", false, false,
        ["Path": Value, "LiteralPath": Value, "Force": Switch], ["Path"]),
    spec!("Get-Content", false, false,
        ["Path": Value, "LiteralPath": Value, "TotalCount": Value, "Tail": Value,
         "Encoding": Value, "Raw": Switch],
        ["Path"]),
    spec!("Get-Process", false, false, ["Name": Value, "Id": Value], ["Name"]),
    spec!("Get-Service", false, false, ["Name": Value, "DisplayName": Value], ["Name"]),
    spec!("Get-Date", false, false, ["Format": Value, "UFormat": Value], []),
    spec!("Get-ComputerInfo", false, false, ["Property": List], ["Property"]),
    spec!("Get-Volume", false, false, ["DriveLetter": Value], ["DriveLetter"]),
    spec!("Get-NetIPAddress", false, false,
        ["AddressFamily": Value, "InterfaceAlias": Value], []),
    spec!("Test-Path", false, false,
        ["Path": Value, "LiteralPath": Value, "PathType": Value], ["Path"]),
    spec!("Test-Connection", false, false,
        ["ComputerName": Value, "Count": Value, "Quiet": Switch], ["ComputerName"]),
    spec!("Measure-Object", true, false,
        ["Property": List, "Sum": Switch, "Average": Switch, "Maximum": Switch,
         "Minimum": Switch, "Line": Switch, "Word": Switch, "Character": Switch],
        ["Property"]),
    spec!("Select-Object", true, false,
        ["Property": List, "First": Value, "Last": Value, "Skip": Value, "Unique": Switch,
         "ExpandProperty": Value],
        ["Property"]),
    spec!("Sort-Object", true, false,
        ["Property": List, "Descending": Switch, "Unique": Switch], ["Property"]),
    spec!("Format-Table", true, false,
        ["Property": List, "AutoSize": Switch, "Wrap": Switch, "HideTableHeaders": Switch],
        ["Property"]),
    spec!("Format-List", true, false, ["Property": List], ["Property"]),
    spec!("Out-String", true, false, ["Width": Value, "Stream": Switch], []),
    spec!("New-Item", false, true,
        ["Path": Value, "Name": Value, "ItemType": Value, "Value": Value], ["Path"]),
    spec!("Copy-Item", false, true,
        ["Path": Value, "LiteralPath": Value, "Destination": Value, "Recurse": Switch],
        ["Path", "Destination"]),
    spec!("Move-Item", false, true,
        ["Path": Value, "LiteralPath": Value, "Destination": Value], ["Path", "Destination"]),
    spec!("Rename-Item", false, true,
        ["Path": Value, "LiteralPath": Value, "NewName": Value], ["Path", "NewName"]),
    spec!("Compress-Archive", false, true,
        ["Path": Value, "LiteralPath": Value, "DestinationPath": Value,
         "CompressionLevel": Value, "Update": Switch],
        ["Path", "DestinationPath"]),
    spec!("Expand-Archive", false, true,
        ["Path": Value, "LiteralPath": Value, "DestinationPath": Value],
        ["Path", "DestinationPath"]),
    spec!("Stop-Process", false, true, ["Name": Value], []),
];

/// Procesos que no se detienen.
const SYSTEM_PROCESSES: &[&str] = &[
    "system",
    "idle",
    "registry",
    "memory compression",
    "secure system",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "explorer",
    "dwm",
    "fontdrvhost",
    "conhost",
    "sihost",
    "taskhostw",
    "ctfmon",
    "runtimebroker",
    "dllhost",
    "wmiprvse",
    "spoolsv",
    "audiodg",
    "logonui",
    "userinit",
    "msmpeng",
    "nissrv",
    "mpcmdrun",
    "mpdefendercoreservice",
    "securityhealthservice",
    "securityhealthsystray",
    "smartscreen",
    "shellexperiencehost",
    "startmenuexperiencehost",
    "searchhost",
    "searchindexer",
    "textinputhost",
    "applicationframehost",
    "trustedinstaller",
    "tiworker",
    "powershell",
    "pwsh",
    "msedgewebview2",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    /// Se lee y no se copia.
    Read,
    /// Origen de copia o compresión.
    Source,
    MoveFrom,
    /// Destino o elemento nuevo.
    Target,
}

/// Comando analizado y aceptado por [`parse`].
#[derive(Clone, Debug)]
pub struct ParsedCommand {
    text: String,
    paths: Vec<(String, Access)>,
    roles: Vec<Role>,
    command: &'static str,
    mutates: bool,
}

impl ParsedCommand {
    /// Comando reconstruido, que es el único que debe ejecutarse.
    pub fn render(&self) -> String {
        self.text.clone()
    }

    /// Rutas que toca el comando, con el acceso de cada una.
    pub fn paths(&self) -> Vec<(String, Access)> {
        self.paths.clone()
    }
}

fn deny(reason: impl Into<String>) -> Decision {
    Decision::block("powershell", reason.into())
}

enum Token {
    Pipe,
    Comma,
    Word { text: String, quoted: bool },
}

fn check_text(cmd: &str) -> Result<(), Decision> {
    if cmd.len() > 4000 {
        return Err(deny("El comando es demasiado largo."));
    }
    if cmd.contains("::") || cmd.contains("--%") {
        return Err(deny("Sintaxis de PowerShell no permitida."));
    }
    for c in cmd.chars() {
        let ok = if c.is_ascii() {
            !c.is_ascii_control() && !"$&;`(){}[]@<>".contains(c)
        } else {
            // Fuera de ASCII solo letras y números: PowerShell trata como
            // comillas, guiones o espacios varios signos Unicode.
            !c.is_whitespace()
                && !c.is_control()
                && (c.is_alphanumeric()
                    || matches!(c, '\u{0300}'..='\u{036F}' | '¿' | '¡' | 'º' | 'ª' | '€'))
        };
        if !ok {
            return Err(deny(format!(
                "Carácter no permitido en PowerShell: U+{:04X}.",
                c as u32
            )));
        }
    }
    Ok(())
}

fn tokenize(cmd: &str) -> Result<Vec<Token>, Decision> {
    let mut out = Vec::new();
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ' ' => {}
            '|' => out.push(Token::Pipe),
            ',' => out.push(Token::Comma),
            '\'' | '"' => {
                let mut text = String::new();
                loop {
                    match chars.next() {
                        None => return Err(deny("Comillas sin cerrar.")),
                        Some(x) if x == c => {
                            if chars.peek() != Some(&c) {
                                break;
                            }
                            if c == '"' {
                                return Err(deny("Comillas dobles anidadas no admitidas."));
                            }
                            chars.next();
                            text.push('\'');
                        }
                        Some('"') => return Err(deny("Comillas dobles dentro de un texto.")),
                        Some(x) => text.push(x),
                    }
                }
                if !matches!(chars.peek(), None | Some(' ' | '|' | ',')) {
                    return Err(deny("Texto pegado a unas comillas."));
                }
                out.push(Token::Word { text, quoted: true });
            }
            _ => {
                let mut text = String::from(c);
                while let Some(&x) = chars.peek() {
                    if matches!(x, ' ' | '|' | ',') {
                        break;
                    }
                    text.push(x);
                    chars.next();
                }
                if text.contains(['\'', '"', '#']) {
                    return Err(deny("Comillas o comentarios no admitidos."));
                }
                out.push(Token::Word {
                    text,
                    quoted: false,
                });
            }
        }
    }
    Ok(out)
}

struct Stage {
    spec: &'static Spec,
    args: Vec<(&'static str, Vec<String>)>,
}

impl Stage {
    fn get(&self, name: &str) -> Option<&str> {
        self.args
            .iter()
            .find(|(n, _)| *n == name)
            .and_then(|(_, v)| v.first())
            .map(String::as_str)
    }

    fn render(&self) -> String {
        let mut s = self.spec.name.to_string();
        for (name, values) in &self.args {
            s.push_str(" -");
            s.push_str(name);
            let quoted: Vec<String> = values
                .iter()
                .map(|v| format!("'{}'", v.replace('\'', "''")))
                .collect();
            if !quoted.is_empty() {
                s.push(' ');
                s.push_str(&quoted.join(","));
            }
        }
        s
    }
}

/// Lee uno o varios valores (lista separada por comas).
fn values(tokens: &[Token], i: &mut usize, kind: Kind) -> Result<Vec<String>, Decision> {
    let mut out = Vec::new();
    loop {
        match tokens.get(*i) {
            Some(Token::Word { text, quoted }) if *quoted || !text.starts_with('-') => {
                out.push(text.clone());
                *i += 1;
            }
            _ => return Err(deny("Falta el valor de un parámetro.")),
        }
        if !matches!(tokens.get(*i), Some(Token::Comma)) {
            return Ok(out);
        }
        if kind != List {
            return Err(deny("Las listas con comas no se admiten aquí."));
        }
        *i += 1;
    }
}

fn parse_stage(tokens: &[Token], first: bool) -> Result<Stage, Decision> {
    let spec = match tokens.first() {
        Some(Token::Word {
            text,
            quoted: false,
        }) => SPECS
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(text))
            .ok_or_else(|| deny(format!("El comando '{text}' no está permitido.")))?,
        _ => return Err(deny("Se esperaba un comando.")),
    };
    if !first && !spec.filter {
        return Err(deny(format!("{} no puede recibir una tubería.", spec.name)));
    }
    let mut stage = Stage {
        spec,
        args: Vec::new(),
    };
    let mut positionals = Vec::new();
    let mut i = 1;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Word {
                text,
                quoted: false,
            } if text.starts_with('-') => {
                let (name, kind) = spec
                    .params
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(&text[1..]))
                    .copied()
                    .ok_or_else(|| {
                        deny(format!("Parámetro '{text}' no permitido en {}.", spec.name))
                    })?;
                if stage.args.iter().any(|(n, _)| *n == name) {
                    return Err(deny("Parámetro repetido."));
                }
                i += 1;
                let v = if kind == Switch {
                    Vec::new()
                } else {
                    values(tokens, &mut i, kind)?
                };
                stage.args.push((name, v));
            }
            _ => {
                // El tipo se comprueba al asignar la posición.
                positionals.push(values(tokens, &mut i, List)?);
            }
        }
    }
    for v in positionals {
        let slot = spec
            .positional
            .iter()
            .copied()
            .find(|p| {
                !stage
                    .args
                    .iter()
                    .any(|(n, _)| n == p || (*p == "Path" && *n == "LiteralPath"))
            })
            .ok_or_else(|| deny("Argumento de más."))?;
        let list = spec.params.iter().any(|(n, k)| *n == slot && *k == List);
        if v.len() > 1 && !list {
            return Err(deny("Las listas con comas no se admiten aquí."));
        }
        stage.args.push((slot, v));
    }
    Ok(stage)
}

/// Comprobaciones de sintaxis de una ruta, antes de clasificarla.
fn check_path(p: &str) -> Result<(), Decision> {
    if p.trim().is_empty() || p != p.trim() {
        return Err(deny("Ruta vacía o con espacios sobrantes."));
    }
    // PowerShell no expande %VAR% y sí interpreta comodines.
    if p.contains(['%', '*', '?']) {
        return Err(deny("Las rutas no admiten variables ni comodines."));
    }
    let b = p.as_bytes();
    let drive = b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':';
    let rest = if drive { &p[2..] } else { p };
    if rest.contains(':') {
        return Err(deny(
            "Solo se admiten rutas de archivos, no otros proveedores.",
        ));
    }
    if drive && !(rest.starts_with('\\') || rest.starts_with('/')) {
        return Err(deny("Ruta relativa a una unidad no admitida."));
    }
    // PowerShell solo entiende ~ al principio seguido de separador.
    if p.starts_with('~') && !(p == "~" || p.starts_with("~\\") || p.starts_with("~/")) {
        return Err(deny("Uso de ~ no admitido."));
    }
    Ok(())
}

fn check_leaf_name(name: &str) -> Result<(), Decision> {
    if name.contains(['\\', '/', ':', '*', '?', '%', '~'])
        || name.trim_end_matches(['.', ' ']).is_empty()
        || name != name.trim()
    {
        return Err(deny(
            "El nombre nuevo no puede contener rutas ni comodines.",
        ));
    }
    Ok(())
}

fn join(dir: &str, leaf: &str) -> String {
    if dir.ends_with(['\\', '/']) {
        format!("{dir}{leaf}")
    } else {
        format!("{dir}\\{leaf}")
    }
}

/// Carpeta que contiene `path`, sin resolver nada.
fn parent(path: &str) -> Result<String, Decision> {
    let bad = || deny("No se puede determinar la carpeta del archivo.");
    let (dir, leaf) = match path.rfind(['\\', '/']) {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    };
    if matches!(leaf, "" | "." | ".." | "~") || leaf.contains(':') {
        return Err(bad());
    }
    Ok(if dir.is_empty() {
        ".".to_string()
    } else {
        dir.to_string()
    })
}

fn check_values(stage: &Stage) -> Result<(), Decision> {
    let is_number =
        |v: &str| !v.is_empty() && v.len() <= 7 && v.bytes().all(|b| b.is_ascii_digit());
    let one_of = |v: &str, set: &[&str]| set.iter().any(|s| s.eq_ignore_ascii_case(v));
    for (name, values) in &stage.args {
        for v in values {
            let ok = match *name {
                "Depth" | "TotalCount" | "Tail" | "Id" | "First" | "Last" | "Skip" | "Width"
                | "Count" => is_number(v),
                "ComputerName" => {
                    !v.is_empty()
                        && v.len() <= 253
                        && !v.starts_with('-')
                        && v.bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
                }
                "Encoding" => one_of(v, &["utf8", "unicode", "ascii", "default", "utf32"]),
                "PathType" => one_of(v, &["Any", "Leaf", "Container"]),
                "ItemType" => one_of(v, &["File", "Directory"]),
                "CompressionLevel" => one_of(v, &["Optimal", "Fastest", "NoCompression"]),
                "AddressFamily" => one_of(v, &["IPv4", "IPv6"]),
                "DriveLetter" => v.len() == 1 && v.bytes().all(|b| b.is_ascii_alphabetic()),
                _ => true,
            };
            if !ok {
                return Err(deny(format!("Valor no admitido para -{name}.")));
            }
        }
    }
    Ok(())
}

type PathList = Vec<(String, Access, Role)>;

fn stage_paths(stage: &Stage) -> Result<PathList, Decision> {
    let name = stage.spec.name;
    let has_path = stage.spec.params.iter().any(|(n, _)| *n == "Path");
    if stage.get("Path").is_some() && stage.get("LiteralPath").is_some() {
        return Err(deny("-Path y -LiteralPath a la vez."));
    }
    let source = stage.get("Path").or_else(|| stage.get("LiteralPath"));
    if let Some(p) = source {
        check_path(p)?;
    }
    let required = |v: Option<&str>| -> Result<String, Decision> {
        v.map(String::from)
            .ok_or_else(|| deny(format!("Faltan argumentos en {name}.")))
    };
    let target = |n: &str| -> Result<String, Decision> {
        let p = required(stage.get(n))?;
        check_path(&p)?;
        Ok(p)
    };
    let zip = |p: &str| {
        if p.to_ascii_lowercase().ends_with(".zip") {
            Ok(())
        } else {
            Err(deny("El archivo comprimido debe terminar en .zip."))
        }
    };
    if !has_path {
        if name == "Stop-Process" {
            let p = required(stage.get("Name"))?.to_lowercase();
            let p = p.strip_suffix(".exe").unwrap_or(&p);
            let plain = !p.is_empty()
                && p == p.trim()
                && p.chars()
                    .all(|c| c.is_alphanumeric() || " ._-+".contains(c));
            if !plain || SYSTEM_PROCESSES.contains(&p) || p.starts_with("jarvis") {
                return Err(deny("No detengo ese proceso."));
            }
        }
        return Ok(Vec::new());
    }
    Ok(match name {
        "Get-ChildItem" => vec![(source.unwrap_or(".").to_string(), Access::Read, Role::Read)],
        "Get-Item" | "Get-Content" | "Test-Path" => {
            vec![(required(source)?, Access::Read, Role::Read)]
        }
        "New-Item" => {
            let mut p = required(source)?;
            if let Some(n) = stage.get("Name") {
                check_leaf_name(n)?;
                p = join(&p, n);
            }
            vec![(p, Access::Create, Role::Target)]
        }
        "Copy-Item" | "Move-Item" => {
            let src = required(source)?;
            // El nombre final decide dónde acaba dentro de una carpeta.
            parent(&src)?;
            let dst = target("Destination")?;
            let (access, role) = if name == "Move-Item" {
                (Access::MoveFrom, Role::MoveFrom)
            } else {
                (Access::Read, Role::Source)
            };
            vec![(src, access, role), (dst, Access::Create, Role::Target)]
        }
        "Rename-Item" => {
            let src = required(source)?;
            let new = required(stage.get("NewName"))?;
            check_leaf_name(&new)?;
            let dst = join(&parent(&src)?, &new);
            vec![
                (src, Access::MoveFrom, Role::MoveFrom),
                (dst, Access::Create, Role::Target),
            ]
        }
        "Compress-Archive" | "Expand-Archive" => {
            let src = required(source)?;
            let dst = target("DestinationPath")?;
            zip(if name == "Compress-Archive" {
                &dst
            } else {
                &src
            })?;
            vec![
                (src, Access::Read, Role::Source),
                (dst, Access::Create, Role::Target),
            ]
        }
        _ => return Err(deny("Comando sin reglas de rutas.")),
    })
}

pub fn parse(cmd: &str) -> Result<ParsedCommand, Decision> {
    check_text(cmd)?;
    let tokens = tokenize(cmd)?;
    let mut stages = Vec::new();
    for (i, part) in tokens.split(|t| matches!(t, Token::Pipe)).enumerate() {
        let stage = parse_stage(part, i == 0)?;
        check_values(&stage)?;
        stages.push(stage);
    }
    let first = stages.first().ok_or_else(|| deny("Comando vacío."))?;
    let list = stage_paths(first)?;
    Ok(ParsedCommand {
        text: stages
            .iter()
            .map(Stage::render)
            .collect::<Vec<_>>()
            .join(" | "),
        roles: list.iter().map(|(_, _, r)| *r).collect(),
        paths: list.into_iter().map(|(p, a, _)| (p, a)).collect(),
        command: first.spec.name,
        mutates: first.spec.mutates,
    })
}

/// `paths` va en el mismo orden que [`ParsedCommand::paths`].
pub fn classify_command(c: &ParsedCommand, paths: &[PathFacts], cfg: &PolicyCfg) -> Decision {
    if paths.len() != c.paths.len() {
        return Decision::block("sin_datos_de_ruta", "No se han podido comprobar las rutas.");
    }
    let mut d = if c.mutates {
        Decision::confirm(
            Risk::High,
            "powershell_modifica",
            format!("{} modifica el equipo.", c.command),
        )
    } else {
        Decision::Allow
    };
    // La ruta comprobada es siempre la del comando, no la que traigan los hechos.
    let facts: Vec<PathFacts> = paths
        .iter()
        .zip(&c.paths)
        .map(|(f, (p, _))| PathFacts {
            arg: p.clone(),
            ..f.clone()
        })
        .collect();
    for (i, f) in facts.iter().enumerate() {
        let next = match c.roles[i] {
            Role::Read => paths::classify(f, Access::Read, cfg),
            Role::Source => paths::classify_source(f, cfg),
            Role::MoveFrom => paths::classify(f, Access::MoveFrom, cfg),
            Role::Target => classify_target(c.command, f, &facts[..i], cfg),
        };
        d = d.worst(next);
    }
    d
}

fn classify_target(
    command: &str,
    f: &PathFacts,
    before: &[PathFacts],
    cfg: &PolicyCfg,
) -> Decision {
    if !f.exists {
        return paths::classify(f, Access::Create, cfg);
    }
    // Copiar o mover sobre una carpeta deja el elemento dentro de ella.
    let into_dir = f.is_dir && matches!(command, "Copy-Item" | "Move-Item");
    let Some(source) = before.first().filter(|_| into_dir) else {
        return paths::classify(f, Access::Overwrite, cfg);
    };
    let Some(real_dir) = &f.real else {
        return Decision::block("sin_ruta_real", "No se ha podido verificar el destino.");
    };
    let mut d = Decision::Allow;
    for name in [Some(&source.arg), source.real.as_ref()]
        .into_iter()
        .flatten()
    {
        let full = match paths::normalize(name, &cfg.dirs) {
            Ok(full) => full,
            Err(e) => return e,
        };
        let leaf = full.rsplit('\\').next().unwrap_or("");
        if leaf.is_empty() || leaf.ends_with(':') {
            return Decision::block("raiz", "No copio ni muevo una unidad entera.");
        }
        let child = PathFacts {
            arg: join(&f.arg, leaf),
            real: Some(join(real_dir, leaf)),
            exists: true,
            is_dir: false,
            items: 0,
        };
        d = d.worst(paths::classify(&child, Access::Overwrite, cfg));
    }
    d
}
