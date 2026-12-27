//! La puerta de seguridad: reúne los hechos del equipo, consulta la política de
//! `jarvis-safety` y, solo si procede, entrega un [`Permit`] para ejecutar.
//!
//! Ante la duda se niega: sin permiso no hay ejecución.

use jarvis_safety::{
    evaluate, gui, shell, ClickTarget, Decision, Facts, PathFacts, PolicyCfg, Risk, ScreenCtx,
    Taint, WindowCtx,
};
use serde_json::Value;

use crate::config::{Config, Paths};
use crate::text::truncate_chars;
use crate::tools::system::AppTarget;
use crate::tools::{files, platform, system};

/// Desplazamiento máximo del objetivo de un clic mientras se confirmaba.
const CLICK_TOLERANCE: i32 = 40;
/// Regla que indica que no hay sobre qué actuar (no es una prohibición).
pub(crate) const UNAVAILABLE: &str = "no_disponible";

/// Quién pide ejecutar la herramienta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Agent,
    /// Atajo local sin LLM: solo puede ejecutar lo que no requiere confirmación.
    Fastpath,
}

impl Origin {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Agent => "agente",
            Self::Fastpath => "atajo",
        }
    }
}

/// Lo que la puerta necesita saber del equipo (sustituible en las pruebas).
pub(crate) trait Env: Send + Sync {
    /// Ventana ajena que recibiría la entrada.
    fn foreground(&self) -> Option<WindowCtx>;
    fn active_window(&self) -> Option<WindowCtx>;
    fn restore_window(&self, hwnd: isize) -> Result<(), String>;
    fn is_elevated(&self, window: Option<&WindowCtx>) -> bool;
    /// Texto del monitor donde está la ventana; `Unknown` si no se puede saber.
    fn screen_text(&self, hwnd: Option<isize>) -> ScreenCtx;
    fn locate_text(&self, query: &str) -> Result<ClickTarget, String>;
    fn locate_element(&self, id: u64) -> Result<ClickTarget, String>;
    fn resolve_app(&self, name: &str) -> Result<AppTarget, String>;
    fn clipboard(&self) -> Option<String>;
    fn path_facts(&self, arg: &str) -> PathFacts;
    fn move_destination(&self, from: &str, to: &str) -> Result<String, String>;
}

struct RealEnv {
    paths: Paths,
    language: String,
    dirs: jarvis_safety::KnownDirs,
}

impl Env for RealEnv {
    fn foreground(&self) -> Option<WindowCtx> {
        platform::ensure_external_foreground().ok()
    }
    fn active_window(&self) -> Option<WindowCtx> {
        platform::foreground()
    }
    fn restore_window(&self, hwnd: isize) -> Result<(), String> {
        platform::restore_window(hwnd)?;
        // Dar tiempo a que se repinte antes de leer la pantalla.
        std::thread::sleep(std::time::Duration::from_millis(200));
        Ok(())
    }
    fn is_elevated(&self, window: Option<&WindowCtx>) -> bool {
        platform::is_elevated(window)
    }
    fn screen_text(&self, hwnd: Option<isize>) -> ScreenCtx {
        let Some(hwnd) = hwnd else {
            return ScreenCtx::Unknown;
        };
        match system::screen_text_full(&self.paths, &self.language, hwnd) {
            Ok(text) if !text.trim().is_empty() => ScreenCtx::Text(text),
            _ => ScreenCtx::Unknown,
        }
    }
    fn locate_text(&self, query: &str) -> Result<ClickTarget, String> {
        system::locate_text(&self.paths, &self.language, query)
    }
    fn locate_element(&self, id: u64) -> Result<ClickTarget, String> {
        system::locate_element(id)
    }
    fn resolve_app(&self, name: &str) -> Result<AppTarget, String> {
        system::resolve_app(name)
    }
    fn clipboard(&self) -> Option<String> {
        system::clipboard_text()
    }
    fn path_facts(&self, arg: &str) -> PathFacts {
        platform::path_facts(arg, &self.dirs)
    }
    fn move_destination(&self, from: &str, to: &str) -> Result<String, String> {
        files::move_destination(&self.dirs, from, to)
    }
}

/// Hechos concretos sobre los que se decidió.
struct Snapshot {
    tool: String,
    args: Value,
    origin: Origin,
    taint: Taint,
    /// Copia privada: el campo público de [`Checked`] es solo informativo.
    decision: Decision,
    window: Option<WindowCtx>,
    click: Option<ClickTarget>,
    app: Option<AppTarget>,
    paths: Vec<PathFacts>,
    clipboard: Option<String>,
}

/// Resultado de revisar una llamada.
pub struct Checked {
    pub decision: Decision,
    /// Frase corta que describe la acción.
    pub summary: String,
    /// La acción completa, sin recortar.
    pub detail: String,
    snapshot: Snapshot,
}

impl Checked {
    /// Punto de pantalla donde caerá el clic, si la llamada hace uno.
    pub(crate) fn click_point(&self) -> Option<(i32, i32)> {
        self.snapshot.click.as_ref().map(|c| (c.x, c.y))
    }
    pub fn tool(&self) -> &str {
        &self.snapshot.tool
    }
    /// Portapapeles revisado (solo si la llamada pegaba).
    pub(crate) fn clipboard_text(&self) -> Option<String> {
        self.snapshot.clipboard.clone()
    }
    pub(crate) fn args(&self) -> &Value {
        &self.snapshot.args
    }
    pub(crate) fn origin(&self) -> Origin {
        self.snapshot.origin
    }
}

/// Permiso de un solo uso para ejecutar exactamente esa herramienta con esos
/// argumentos. Solo [`Guard::permit`] puede crearlo.
pub struct Permit {
    tool: String,
    args: Value,
    origin: Origin,
    decision: Decision,
    approver: &'static str,
    window: Option<WindowCtx>,
    click: Option<ClickTarget>,
    app: Option<AppTarget>,
    clipboard: Option<String>,
}

pub(crate) struct PermitParts {
    pub tool: String,
    pub args: Value,
    pub origin: Origin,
    pub decision: Decision,
    pub approver: &'static str,
    pub window: Option<WindowCtx>,
    pub click: Option<ClickTarget>,
    pub app: Option<AppTarget>,
    pub clipboard: Option<String>,
}

impl Permit {
    pub(crate) fn into_parts(self) -> PermitParts {
        PermitParts {
            tool: self.tool,
            args: self.args,
            origin: self.origin,
            decision: self.decision,
            approver: self.approver,
            window: self.window,
            click: self.click,
            app: self.app,
            clipboard: self.clipboard,
        }
    }
}

/// Herramientas que envían teclado o ratón a una ventana.
pub(crate) fn is_input_tool(tool: &str) -> bool {
    matches!(
        tool,
        "type_text"
            | "press_key"
            | "click_text"
            | "click_element"
            | "scroll"
            | "draw"
            | "window_action"
    )
}

pub struct Guard {
    policy: PolicyCfg,
    env: Box<dyn Env>,
}

impl Guard {
    pub fn new(cfg: &Config, paths: &Paths) -> Self {
        let dirs = platform::known_dirs(paths);
        let policy = PolicyCfg {
            dirs: dirs.clone(),
            own_hotkeys: vec![cfg.hotkey.clone(), cfg.stop_hotkey.clone()],
            auto_approve_low: !cfg.confirm_dangerous,
            extra_protected: cfg.extra_protected_paths.clone(),
            extra_blocked_hosts: Vec::new(),
        };
        let env = RealEnv {
            paths: paths.clone(),
            language: cfg.language.clone(),
            dirs,
        };
        Self {
            policy,
            env: Box::new(env),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_env(policy: PolicyCfg, env: Box<dyn Env>) -> Self {
        Self { policy, env }
    }

    pub(crate) fn policy(&self) -> &PolicyCfg {
        &self.policy
    }

    pub(crate) fn foreground(&self) -> Option<WindowCtx> {
        self.env.foreground()
    }

    /// Ventana activa sin cambiar el foco (para informar al modelo).
    pub(crate) fn foreground_info(&self) -> Option<WindowCtx> {
        self.env.active_window()
    }

    pub(crate) fn clipboard(&self) -> Option<String> {
        self.env.clipboard()
    }

    /// Reúne los hechos de una llamada y la somete a la política. No ejecuta nada.
    pub fn check(&self, tool: &str, args: &Value, taint: &Taint, origin: Origin) -> Checked {
        let text = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let mut facts = Facts {
            taint: taint.clone(),
            ..Facts::default()
        };
        let mut app = None;
        let mut unavailable = None;
        let mut command = None;

        if is_input_tool(tool) {
            facts.window = self.env.foreground();
        }
        facts.elevated = self.env.is_elevated(facts.window.as_ref());

        match tool {
            "file_read" | "file_list" | "open_path" | "file_write" | "file_delete"
            | "file_search" | "screenshot" => {
                if let Some(p) = text("path") {
                    facts.paths.push(self.env.path_facts(p));
                }
            }
            "file_move" => {
                if let (Some(from), Some(to)) = (text("from"), text("to")) {
                    match self.env.move_destination(from, to) {
                        Ok(dest) => {
                            facts.paths.push(self.env.path_facts(from));
                            facts.paths.push(self.env.path_facts(&dest));
                        }
                        // Sin hechos la política bloquea.
                        Err(e) => unavailable = Some(e),
                    }
                }
            }
            "run_powershell" => {
                if let Some(Ok(parsed)) = text("command").map(shell::parse) {
                    facts.paths = parsed
                        .paths()
                        .iter()
                        .map(|(p, _)| self.env.path_facts(p))
                        .collect();
                    command = Some(parsed.render());
                }
            }
            "click_text" => {
                if let Some(query) = text("text") {
                    // Lo prohibido por la etiqueta pedida no necesita buscarse.
                    let early = evaluate(tool, args, &facts, &self.policy);
                    if !matches!(early, Decision::Block { .. }) {
                        match self.env.locate_text(query) {
                            Ok(target) => facts.click = Some(target),
                            Err(e) => unavailable = Some(e),
                        }
                    }
                }
            }
            "click_element" => {
                if let Some(id) = args.get("id").and_then(Value::as_u64) {
                    match self.env.locate_element(id) {
                        Ok(target) => facts.click = Some(target),
                        Err(e) => unavailable = Some(e),
                    }
                }
            }
            _ => {}
        }

        let pastes_label = facts.click.as_ref().is_some_and(|c| {
            gui::is_paste_label(&c.label)
                || (tool == "click_element"
                    && c.element.as_deref().is_some_and(gui::is_paste_label))
        });
        let pastes = (tool == "press_key" && text("keys").is_some_and(gui::is_paste_combo))
            || (tool == "click_element" && pastes_label)
            || (tool == "click_text"
                && (text("text").is_some_and(gui::is_paste_label) || pastes_label));
        if pastes {
            facts.clipboard = self.env.clipboard();
        }

        if matches!(
            tool,
            "type_text" | "press_key" | "click_text" | "click_element" | "draw"
        ) {
            let target = facts.click.as_ref().and_then(|c| c.window.as_ref());
            if gui::needs_screen_text(facts.window.as_ref())
                || target.is_some_and(|w| gui::needs_screen_text(Some(w)))
            {
                let front = facts.window.as_ref().map(|w| w.hwnd);
                facts.screen = self.env.screen_text(target.map(|w| w.hwnd).or(front));
                // El clic cae en otra ventana (quizá en otro monitor): ambas cuentan.
                if let (Some(t), Some(f)) = (target.map(|w| w.hwnd), front) {
                    if t != f {
                        facts.screen = match (facts.screen, self.env.screen_text(Some(f))) {
                            (ScreenCtx::Text(a), ScreenCtx::Text(b)) => {
                                ScreenCtx::Text(format!("{a}\n{b}"))
                            }
                            _ => ScreenCtx::Unknown,
                        };
                    }
                }
            }
            if let Some(w) = target {
                facts.elevated |= self.env.is_elevated(Some(w));
            }
        }

        let mut decision = evaluate(tool, args, &facts, &self.policy);

        if tool == "open_app" && !matches!(decision, Decision::Block { .. }) {
            if let Some(name) = text("name") {
                match self.env.resolve_app(name) {
                    Ok(target) => {
                        facts.app_target = Some(target.resolved.clone());
                        decision = evaluate(tool, args, &facts, &self.policy);
                        app = Some(target);
                    }
                    Err(e) => unavailable = Some(e),
                }
            }
        }
        if let Some(e) = unavailable {
            if !matches!(decision, Decision::Block { .. }) {
                decision = Decision::block(UNAVAILABLE, e);
            }
        }

        let (summary, detail) = describe(
            tool,
            args,
            &facts,
            app.as_ref(),
            command.as_deref(),
            &decision,
        );
        Checked {
            decision: decision.clone(),
            summary,
            detail,
            snapshot: Snapshot {
                tool: tool.to_string(),
                args: args.clone(),
                origin,
                taint: taint.clone(),
                decision,
                window: facts.window,
                click: facts.click,
                app,
                paths: facts.paths,
                clipboard: facts.clipboard,
            },
        }
    }

    /// Convierte una revisión en permiso. Las confirmaciones altas exigen
    /// `user_approved`; las bajas pueden aprobarse solas si así se configuró.
    /// Tras una aprobación se vuelve a la ventana original y se comprueba que
    /// nada relevante haya cambiado.
    pub fn permit(&self, checked: Checked, user_approved: bool) -> Result<Permit, String> {
        let mut s = checked.snapshot;
        let approver = match &s.decision {
            Decision::Block { reason, .. } => return Err(reason.clone()),
            Decision::Allow => "politica",
            Decision::Confirm { .. } if s.origin == Origin::Fastpath => {
                return Err("Esta acción necesita confirmación; pídela al asistente.".into())
            }
            Decision::Confirm { .. } if user_approved => "usuario",
            Decision::Confirm {
                risk: Risk::Low, ..
            } if self.policy.auto_approve_low => "automatico",
            Decision::Confirm { .. } => return Err("La acción no se ha aprobado.".into()),
        };

        if approver == "usuario" {
            s = self.recheck(s)?;
        }
        Ok(Permit {
            tool: s.tool,
            args: s.args,
            origin: s.origin,
            decision: s.decision,
            approver,
            window: s.window,
            click: s.click,
            app: s.app,
            clipboard: s.clipboard,
        })
    }

    fn recheck(&self, old: Snapshot) -> Result<Snapshot, String> {
        let changed = |what: &str| {
            Err(format!(
                "{what} mientras se confirmaba; no he hecho nada. Vuelve a comprobar el estado."
            ))
        };
        if is_input_tool(&old.tool) {
            // En un clic manda la ventana que hay bajo el punto.
            let hwnd = old
                .click
                .as_ref()
                .and_then(|c| c.window.as_ref())
                .or(old.window.as_ref())
                .map(|w| w.hwnd);
            if let Some(hwnd) = hwnd {
                self.env.restore_window(hwnd)?;
            }
        }
        let new = self
            .check(&old.tool, &old.args, &old.taint, old.origin)
            .snapshot;

        let worse = old.decision.clone().worst(new.decision.clone()) != old.decision;
        let other_rule = !matches!(new.decision, Decision::Allow)
            && rule_of(&new.decision) != rule_of(&old.decision);
        if worse || other_rule {
            return changed("La situación ha cambiado");
        }
        let is_click = matches!(old.tool.as_str(), "click_text" | "click_element");
        if !is_click && !same_window(old.window.as_ref(), new.window.as_ref()) {
            return changed("La ventana activa ha cambiado");
        }
        let same_click = match (&old.click, &new.click) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.label == b.label
                    && a.element == b.element
                    && (a.x - b.x).abs() <= CLICK_TOLERANCE
                    && (a.y - b.y).abs() <= CLICK_TOLERANCE
                    && same_window(a.window.as_ref(), b.window.as_ref())
            }
            _ => false,
        };
        if !same_click {
            return changed("El objetivo del clic ha cambiado");
        }
        let app_key =
            |a: &Option<AppTarget>| a.as_ref().map(|a| (a.target.clone(), a.resolved.clone()));
        if app_key(&old.app) != app_key(&new.app) {
            return changed("La aplicación a abrir ha cambiado");
        }
        let path_key = |p: &[PathFacts]| {
            p.iter()
                .map(|f| (f.arg.clone(), f.real.clone(), f.exists, f.is_dir))
                .collect::<Vec<_>>()
        };
        if path_key(&old.paths) != path_key(&new.paths) {
            return changed("Los archivos han cambiado");
        }
        if old.clipboard != new.clipboard {
            return changed("El portapapeles ha cambiado");
        }
        Ok(Snapshot {
            decision: old.decision,
            ..new
        })
    }
}

fn same_window(a: Option<&WindowCtx>, b: Option<&WindowCtx>) -> bool {
    a.map(|w| (w.hwnd, w.pid)) == b.map(|w| (w.hwnd, w.pid))
}

pub(crate) fn rule_of(d: &Decision) -> &'static str {
    match d {
        Decision::Allow => "",
        Decision::Confirm { rule, .. } | Decision::Block { rule, .. } => rule,
    }
}

/// Hace visibles los caracteres de control y los que reordenan el texto, para
/// que lo mostrado al confirmar no engañe.
fn visible(s: &str) -> String {
    s.chars()
        .map(|c| {
            let hidden = (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
            if hidden {
                c.escape_unicode().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

fn describe(
    tool: &str,
    args: &Value,
    facts: &Facts,
    app: Option<&AppTarget>,
    command: Option<&str>,
    decision: &Decision,
) -> (String, String) {
    let arg = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let window = facts
        .window
        .as_ref()
        .map(|w| format!("«{}» ({})", w.title, w.process));
    let into = window
        .as_deref()
        .map(|w| format!(" en {w}"))
        .unwrap_or_default();
    let summary = match tool {
        "type_text" => format!("Escribir texto{into}"),
        "press_key" => format!("Pulsar {}{into}", arg("keys")),
        "click_text" => {
            let label = facts.click.as_ref().map(|c| c.label.clone());
            format!(
                "Hacer clic en «{}»{into}",
                label.unwrap_or_else(|| arg("text"))
            )
        }
        "draw" => format!("Dibujar arrastrando el ratón{into}"),
        "click_element" => {
            let label = facts.click.as_ref().map(|c| c.label.clone());
            format!(
                "Hacer clic en «{}»{into}",
                label.unwrap_or_else(|| "?".into())
            )
        }
        "open_app" => format!("Abrir la aplicación {}", arg("name")),
        "open_url" | "fetch_url" => format!("Abrir la dirección {}", arg("url")),
        "open_path" => format!("Abrir {}", arg("path")),
        "file_read" => format!("Leer {}", arg("path")),
        "file_write" => format!("Escribir el archivo {}", arg("path")),
        "file_delete" => format!("Enviar a la Papelera {}", arg("path")),
        "file_move" => format!("Mover {} a {}", arg("from"), arg("to")),
        "run_powershell" => "Ejecutar un comando de PowerShell".to_string(),
        "remember" => "Guardar un recuerdo".to_string(),
        "forget" => "Borrar recuerdos".to_string(),
        other => format!("Usar la herramienta {other}"),
    };

    let mut lines = Vec::new();
    if let Decision::Confirm { reason, .. } | Decision::Block { reason, .. } = decision {
        lines.push(format!("Motivo: {reason}"));
    }
    lines.push(format!("Herramienta: {tool}"));
    if let Some(map) = args.as_object() {
        for (key, value) in map {
            match value.as_str() {
                Some(s) => lines.push(format!("{key}: {s}")),
                None => lines.push(format!("{key}: {value}")),
            }
        }
    }
    if let Some(command) = command {
        lines.push(format!("Comando que se ejecutará: {command}"));
    }
    if let Some(app) = app {
        lines.push(format!("Se abrirá: {} ({})", app.target, app.resolved));
    }
    for p in &facts.paths {
        lines.push(format!(
            "Ruta: {}{}",
            p.real.as_deref().unwrap_or(&p.arg),
            if p.is_dir {
                format!(" (carpeta, {} elementos)", p.items)
            } else if p.exists {
                " (existe)".to_string()
            } else {
                " (nuevo)".to_string()
            }
        ));
    }
    if let Some(w) = window {
        lines.push(format!("Ventana: {w}"));
    }
    // Qué recibiría un Intro: nombre y contenido del control enfocado.
    if let Some(w) = &facts.window {
        if matches!(tool, "press_key" | "type_text") {
            let name = w.focused_name.as_deref().unwrap_or("").trim();
            lines.push(format!(
                "Control enfocado: {}",
                if name.is_empty() {
                    "(desconocido)"
                } else {
                    name
                }
            ));
            if let Some(value) = w.focused_value.as_deref().filter(|v| !v.is_empty()) {
                lines.push(format!("Valor del control: {}", truncate_chars(value, 300)));
            }
        }
    }
    if let Some(c) = &facts.click {
        lines.push(format!("Clic en «{}» en ({}, {})", c.label, c.x, c.y));
        if let Some(e) = &c.element {
            lines.push(format!(
                "Control bajo el clic: «{}»",
                truncate_chars(e, 300)
            ));
        }
    }
    if let Some(text) = &facts.clipboard {
        lines.push(format!("Contenido del portapapeles: {text}"));
    }
    (visible(&summary), visible(&lines.join("\n")))
}
