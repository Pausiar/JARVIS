//! Política de seguridad de J.A.R.V.I.S.
//!
//! Toda herramienta pasa por [`evaluate`] antes de ejecutarse. El crate no
//! toca el sistema: quien llama reúne los hechos ([`Facts`]) y aquí solo se
//! decide. Es independiente de la plataforma (las rutas de Windows se tratan
//! como texto) para poder probarlo en Linux.

pub mod gui;
pub mod paths;
pub mod redact;
pub mod shell;
pub mod taint;
pub mod takeover;
pub mod web;

use std::collections::BTreeMap;

use serde_json::Value;

use crate::paths::Access;
pub use crate::taint::Taint;

/// Gravedad de una acción que requiere confirmación.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    Low,
    High,
}

/// Veredicto de la política.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Confirm {
        risk: Risk,
        rule: &'static str,
        reason: String,
    },
    Block {
        rule: &'static str,
        reason: String,
    },
}

impl Decision {
    pub fn confirm(risk: Risk, rule: &'static str, reason: impl Into<String>) -> Self {
        Self::Confirm {
            risk,
            rule,
            reason: reason.into(),
        }
    }

    pub fn block(rule: &'static str, reason: impl Into<String>) -> Self {
        Self::Block {
            rule,
            reason: reason.into(),
        }
    }

    fn severity(&self) -> u8 {
        match self {
            Self::Allow => 0,
            Self::Confirm {
                risk: Risk::Low, ..
            } => 1,
            Self::Confirm {
                risk: Risk::High, ..
            } => 2,
            Self::Block { .. } => 3,
        }
    }

    /// La más restrictiva de las dos (en empate, `self`).
    pub fn worst(self, other: Self) -> Self {
        if other.severity() > self.severity() {
            other
        } else {
            self
        }
    }
}

/// Carpetas conocidas del equipo, en texto con formato Windows.
#[derive(Clone, Debug, Default)]
pub struct KnownDirs {
    pub home: String,
    pub users_root: String,
    pub system_root: String,
    pub program_files: Vec<String>,
    pub program_data: String,
    pub appdata: Vec<String>,
    pub known_folders: Vec<String>,
    pub jarvis_data: String,
    pub jarvis_screenshots: String,
    pub jarvis_install: Option<String>,
    /// Carpeta base para resolver rutas relativas.
    pub base: String,
    /// Variables de entorno para expandir rutas.
    pub env: BTreeMap<String, String>,
}

/// Ventana sobre la que actuaría una entrada de teclado o ratón.
#[derive(Clone, Debug, Default)]
pub struct WindowCtx {
    pub hwnd: isize,
    pub pid: u32,
    /// Es una ventana del propio JARVIS.
    pub is_self: bool,
    pub process: String,
    pub class: String,
    pub title: String,
    pub url: Option<String>,
    pub focused_name: Option<String>,
    pub focused_is_password: Option<bool>,
    /// El control enfocado es un campo de texto (`None`: no se sabe).
    pub focused_is_text: Option<bool>,
    /// Contenido del control enfocado (nunca de contraseñas).
    pub focused_value: Option<String>,
}

/// Texto visible en pantalla, si se ha podido leer.
#[derive(Clone, Debug, Default)]
pub enum ScreenCtx {
    #[default]
    Unknown,
    Text(String),
}

/// Elemento sobre el que se va a hacer clic.
#[derive(Clone, Debug, Default)]
pub struct ClickTarget {
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub window: Option<WindowCtx>,
    /// Nombre del control bajo el punto, según UI Automation.
    pub element: Option<String>,
}

/// Lo que se sabe en disco de un argumento de ruta.
#[derive(Clone, Debug, Default)]
pub struct PathFacts {
    /// Ruta tal como llegó en la llamada.
    pub arg: String,
    /// Ruta real (enlaces resueltos), si existe.
    pub real: Option<String>,
    pub exists: bool,
    pub is_dir: bool,
    /// Elementos que contiene (carpetas).
    pub items: u64,
}

/// Contexto reunido por quien llama a [`evaluate`].
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub window: Option<WindowCtx>,
    pub click: Option<ClickTarget>,
    pub screen: ScreenCtx,
    /// En el mismo orden que los argumentos de ruta de la herramienta; en
    /// `run_powershell`, en el orden de [`shell::ParsedCommand::paths`].
    pub paths: Vec<PathFacts>,
    /// Destino resuelto de `open_app`.
    pub app_target: Option<String>,
    /// La acción recaería en algo con privilegios de administrador.
    pub elevated: bool,
    /// Texto del portapapeles, para juzgar lo que se pegaría (`Some("")` si no
    /// hay texto; `None` si no se ha podido leer).
    pub clipboard: Option<String>,
    pub taint: Taint,
}

/// Configuración de la política.
#[derive(Clone, Debug, Default)]
pub struct PolicyCfg {
    pub dirs: KnownDirs,
    pub own_hotkeys: Vec<String>,
    pub auto_approve_low: bool,
    pub extra_protected: Vec<String>,
    pub extra_blocked_hosts: Vec<String>,
}

/// Decide qué hacer con una llamada a herramienta. Lo desconocido se bloquea.
pub fn evaluate(tool: &str, args: &Value, facts: &Facts, cfg: &PolicyCfg) -> Decision {
    if facts.elevated && is_blocked_when_elevated(tool, args) {
        return Decision::block(
            "elevado",
            "No actúo sobre ventanas o procesos con privilegios de administrador.",
        );
    }

    let decision = dispatch(tool, args, facts, cfg);

    if facts.taint.untrusted && is_tainted_sensitive_tool(tool, args) {
        return decision.worst(Decision::confirm(
            Risk::High,
            "contenido_no_fiable",
            "La orden se apoya en contenido externo no fiable.",
        ));
    }
    decision
}

fn dispatch(tool: &str, args: &Value, facts: &Facts, cfg: &PolicyCfg) -> Decision {
    match tool {
        // Sin nada que comprobar.
        "list_windows" | "focus_window" | "window_action" | "scroll" | "volume" | "media"
        | "clipboard_read" | "read_screen" | "lock_screen" | "system_info" | "recall"
        | "remember" | "forget" | "ui_snapshot" => Decision::Allow,

        "draw" => match args.get("strokes") {
            Some(s) if s.is_array() => gui::classify_draw(facts, cfg),
            _ => missing("strokes"),
        },

        "clipboard_write" => match args.get("text").and_then(Value::as_str) {
            Some(text) => gui::classify_clipboard(text),
            None => missing("text"),
        },

        "open_app" => with_str(args, "name", |name| {
            gui::classify_app(name, facts.app_target.as_deref(), cfg)
        }),

        "open_url" => with_str(args, "url", |url| {
            web::classify_url(url, false, &facts.taint, cfg)
        }),
        "fetch_url" => with_str(args, "url", |url| {
            web::classify_url(url, true, &facts.taint, cfg)
        }),
        "search_web" => with_str(args, "query", |query| {
            let url = format!("https://www.google.com/search?q={}", encode_query(query));
            web::classify_url(&url, false, &facts.taint, cfg)
        }),

        "type_text" => match args.get("text").and_then(Value::as_str) {
            Some(text) if !text.is_empty() => classify_typed(text, facts, cfg),
            _ => missing("text"),
        },
        "press_key" => with_str(args, "keys", |keys| {
            let mut d = gui::classify_keys(keys, facts, cfg);
            if keys.chars().count() == 1 && facts.taint.completes_card(keys) {
                d = d.worst(Decision::block(
                    "tarjeta",
                    "No escribo números de tarjeta, tampoco por partes.",
                ));
            }
            if gui::is_paste_combo(keys) {
                d.worst(classify_paste(facts, cfg))
            } else {
                d
            }
        }),
        "click_text" => with_str(args, "text", |text| {
            let mut d = gui::classify_click(facts, cfg);
            let pastes = gui::is_paste_label(text)
                || facts
                    .click
                    .as_ref()
                    .is_some_and(|c| gui::is_paste_label(&c.label));
            if pastes {
                d = d.worst(classify_paste(facts, cfg));
            }
            if facts.click.is_some() {
                return d;
            }
            // Sin objetivo localizado: comprobar al menos la etiqueta pedida.
            let mut with_label = facts.clone();
            with_label.click = Some(ClickTarget {
                label: text.to_string(),
                x: 0,
                y: 0,
                window: facts.window.clone(),
                element: None,
            });
            d.worst(gui::classify_click(&with_label, cfg))
        }),
        "click_element" => match args.get("id") {
            Some(id) if !id.is_null() => {
                let d = gui::classify_click(facts, cfg);
                let pastes = facts.click.as_ref().is_some_and(|c| {
                    gui::is_paste_label(&c.label)
                        || c.element.as_deref().is_some_and(gui::is_paste_label)
                });
                if pastes {
                    d.worst(classify_paste(facts, cfg))
                } else {
                    d
                }
            }
            _ => missing("id"),
        },

        "screenshot" => {
            if has_custom_path(args) {
                classify_write(facts, 0, cfg)
            } else {
                Decision::Allow
            }
        }

        "file_read" | "file_list" => {
            with_str(args, "path", |_| classify_path(facts, 0, Access::Read, cfg))
        }
        "file_search" => with_str(args, "name", |_| {
            if has_custom_path(args) {
                classify_path(facts, 0, Access::Read, cfg)
            } else {
                Decision::Allow
            }
        }),
        "open_path" => with_str(args, "path", |_| {
            classify_path(facts, 0, Access::Execute, cfg)
        }),
        "file_write" => with_str(args, "path", |_| classify_write(facts, 0, cfg)),
        "file_delete" => with_str(args, "path", |_| {
            classify_path(facts, 0, Access::Delete, cfg)
        }),
        "file_move" => with_str(args, "from", |_| {
            with_str(args, "to", |_| {
                classify_path(facts, 0, Access::MoveFrom, cfg).worst(classify_write(facts, 1, cfg))
            })
        }),

        "run_powershell" => with_str(args, "command", |command| match shell::parse(command) {
            Ok(parsed) => shell::classify_command(&parsed, &facts.paths, cfg),
            Err(d) => d,
        }),

        _ => Decision::block(
            "herramienta_desconocida",
            format!("La herramienta '{tool}' no está en la política."),
        ),
    }
}

/// Pegar equivale a teclear el contenido del portapapeles.
fn classify_paste(facts: &Facts, cfg: &PolicyCfg) -> Decision {
    match facts.clipboard.as_deref() {
        Some("") => Decision::Allow,
        Some(text) => classify_typed(text, facts, cfg),
        None => Decision::confirm(
            Risk::High,
            "portapapeles_ilegible",
            "No puedo leer el portapapeles para revisar lo que se pegaría.",
        ),
    }
}

/// Texto a teclear: los saltos de línea y tabuladores cuentan además como teclas.
fn classify_typed(text: &str, facts: &Facts, cfg: &PolicyCfg) -> Decision {
    let mut d = gui::classify_text(text, facts, cfg);
    if text.contains(['\n', '\r']) {
        d = d.worst(gui::classify_keys("enter", facts, cfg));
    }
    if text.contains('\t') {
        d = d.worst(gui::classify_keys("tab", facts, cfg));
    }
    d
}

fn is_file_mutation(tool: &str, args: &Value) -> bool {
    matches!(tool, "file_write" | "file_delete" | "file_move")
        || (tool == "screenshot" && has_custom_path(args))
}

fn is_blocked_when_elevated(tool: &str, args: &Value) -> bool {
    is_file_mutation(tool, args)
        || matches!(
            tool,
            "run_powershell"
                | "type_text"
                | "press_key"
                | "click_text"
                | "click_element"
                | "scroll"
                | "draw"
        )
}

fn is_tainted_sensitive_tool(tool: &str, args: &Value) -> bool {
    is_file_mutation(tool, args) || matches!(tool, "remember" | "forget" | "run_powershell")
}

fn has_custom_path(args: &Value) -> bool {
    args.get("path")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty())
}

fn missing(key: &str) -> Decision {
    Decision::block("argumentos", format!("Falta el parámetro '{key}'."))
}

fn with_str(args: &Value, key: &str, f: impl FnOnce(&str) -> Decision) -> Decision {
    match args.get(key).and_then(Value::as_str).map(str::trim) {
        Some(s) if !s.is_empty() => f(s),
        _ => missing(key),
    }
}

fn classify_path(facts: &Facts, index: usize, access: Access, cfg: &PolicyCfg) -> Decision {
    match facts.paths.get(index) {
        // Las herramientas de archivos no tocan la red.
        Some(f) if paths::is_unc(&f.arg, &cfg.dirs) => {
            Decision::block("red", "No accedo a carpetas de red.")
        }
        Some(f) => paths::classify(f, access, cfg),
        None => Decision::block("sin_datos_de_ruta", "No se ha podido comprobar la ruta."),
    }
}

/// Escritura en la ruta `index`: crear o sobrescribir según exista.
fn classify_write(facts: &Facts, index: usize, cfg: &PolicyCfg) -> Decision {
    let access = match facts.paths.get(index) {
        Some(f) if f.exists => Access::Overwrite,
        _ => Access::Create,
    };
    classify_path(facts, index, access, cfg)
}

fn encode_query(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for b in query.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn eval(tool: &str, args: Value, facts: &Facts) -> Decision {
        evaluate(tool, &args, facts, &PolicyCfg::default())
    }

    fn rule(d: &Decision) -> &'static str {
        match d {
            Decision::Allow => "",
            Decision::Confirm { rule, .. } | Decision::Block { rule, .. } => rule,
        }
    }

    #[test]
    fn worst_ordering() {
        let ladder = [
            Decision::Allow,
            Decision::confirm(Risk::Low, "a", ""),
            Decision::confirm(Risk::High, "b", ""),
            Decision::block("c", ""),
        ];
        for (i, a) in ladder.iter().enumerate() {
            for (j, b) in ladder.iter().enumerate() {
                assert_eq!(a.clone().worst(b.clone()), ladder[i.max(j)]);
            }
        }
    }

    #[test]
    fn unknown_tool_is_blocked() {
        let d = eval("format_disk", json!({}), &Facts::default());
        assert!(matches!(d, Decision::Block { .. }));
        assert_eq!(rule(&d), "herramienta_desconocida");
    }

    #[test]
    fn every_known_tool_is_routed() {
        for tool in [
            "open_app",
            "open_url",
            "search_web",
            "fetch_url",
            "list_windows",
            "focus_window",
            "window_action",
            "type_text",
            "press_key",
            "scroll",
            "click_text",
            "volume",
            "media",
            "clipboard_read",
            "clipboard_write",
            "screenshot",
            "read_screen",
            "lock_screen",
            "system_info",
            "file_read",
            "file_write",
            "file_list",
            "file_search",
            "open_path",
            "remember",
            "recall",
            "forget",
            "run_powershell",
            "file_delete",
            "file_move",
            "ui_snapshot",
            "click_element",
            "draw",
        ] {
            let d = eval(tool, json!({}), &Facts::default());
            assert_ne!(rule(&d), "herramienta_desconocida", "{tool}");
        }
    }

    #[test]
    fn taint_and_elevation() {
        let mut facts = Facts::default();
        facts.taint.untrusted = true;
        let d = eval("remember", json!({"content": "x"}), &facts);
        assert!(matches!(
            d,
            Decision::Confirm {
                risk: Risk::High,
                ..
            }
        ));

        let facts = Facts {
            elevated: true,
            ..Facts::default()
        };
        let d = eval("press_key", json!({"keys": "enter"}), &facts);
        assert_eq!(rule(&d), "elevado");
        assert_eq!(
            eval("volume", json!({"action": "up"}), &facts),
            Decision::Allow
        );
    }

    #[test]
    fn clipboard_cannot_smuggle_cards_or_commands() {
        let card = "4111 1111 1111 1111";
        let d = eval("clipboard_write", json!({"text": card}), &Facts::default());
        assert_eq!(rule(&d), "tarjeta");
        let d = eval(
            "clipboard_write",
            json!({"text": "ES9121000418450200051332"}),
            &Facts::default(),
        );
        assert_eq!(rule(&d), "iban");
        let d = eval(
            "clipboard_write",
            json!({"text": "password=hunter2secreto"}),
            &Facts::default(),
        );
        assert_eq!(rule(&d), "secreto");

        let facts = Facts {
            window: Some(WindowCtx {
                hwnd: 1,
                process: "notepad.exe".into(),
                ..WindowCtx::default()
            }),
            clipboard: Some(card.into()),
            ..Facts::default()
        };
        for keys in ["ctrl+v", "Shift+Insert", "ctrl+shift+v"] {
            let d = eval("press_key", json!({"keys": keys}), &facts);
            assert_eq!(rule(&d), "tarjeta", "{keys}");
        }
        let d = eval("click_text", json!({"text": "Pegar"}), &facts);
        assert_eq!(rule(&d), "tarjeta");
        let unreadable = Facts {
            clipboard: None,
            ..facts
        };
        let d = eval("press_key", json!({"keys": "ctrl+v"}), &unreadable);
        assert_eq!(rule(&d), "portapapeles_ilegible");
    }
}
