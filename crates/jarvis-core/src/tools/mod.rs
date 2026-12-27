//! Registro de herramientas. La única forma de ejecutar una es pasar por la
//! puerta de seguridad ([`crate::guard`]): revisión, permiso y auditoría.

pub(crate) mod files;
pub(crate) mod memory_tools;
pub mod ocr;
pub mod platform;
pub(crate) mod shell;
pub mod system;
pub(crate) mod web;

#[cfg(test)]
pub(crate) mod tests;

use crate::audit::{AuditLog, Record};
use crate::config::{Config, Paths};
use crate::control::TurnControl;
use crate::guard::{self, Checked, Guard, Origin, Permit};
use crate::memory::Memory;
use crate::text::truncate_chars;
use jarvis_safety::{ClickTarget, Decision, PolicyCfg, Risk, Taint};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Instant;
use system::AppTarget;

/// Lo que la puerta entrega a un manejador al ejecutarlo.
pub(crate) struct ExecCtx<'a> {
    pub stop: &'a dyn Fn() -> bool,
    /// La misma aplicación que se revisó.
    pub app: Option<&'a AppTarget>,
    /// El mismo objetivo de clic que se revisó.
    pub click: Option<&'a ClickTarget>,
    pub policy: &'a PolicyCfg,
}

type ToolHandler = Arc<dyn Fn(Value, &ExecCtx<'_>) -> Result<String, String> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

struct ToolEntry {
    spec: ToolSpec,
    handler: ToolHandler,
}

pub struct ToolRegistry {
    entries: Vec<ToolEntry>,
    guard: Guard,
    audit: AuditLog,
}

const NOT_AUDITED: &str =
    "No puedo escribir el registro de auditoría, así que no ejecuto acciones que requieren confirmación.";

/// Marca la entrada gráfica como activa mientras exista.
struct GuiActive<'a>(&'a TurnControl);

impl<'a> GuiActive<'a> {
    fn new(ctl: &'a TurnControl) -> Self {
        ctl.gui_active.store(true, Ordering::SeqCst);
        Self(ctl)
    }
}

impl Drop for GuiActive<'_> {
    fn drop(&mut self) {
        self.0.gui_active.store(false, Ordering::SeqCst);
    }
}

fn decision_label(d: &Decision) -> &'static str {
    match d {
        Decision::Allow => "permitir",
        Decision::Confirm {
            risk: Risk::Low, ..
        } => "confirmar_bajo",
        Decision::Confirm { .. } => "confirmar_alto",
        Decision::Block { .. } => "bloquear",
    }
}

impl ToolRegistry {
    pub(crate) fn with_guard(guard: Guard, audit: AuditLog) -> Self {
        Self {
            entries: Vec::new(),
            guard,
            audit,
        }
    }

    pub(crate) fn register(
        &mut self,
        name: &str,
        description: &str,
        parameters: Value,
        handler: impl Fn(Value, &ExecCtx<'_>) -> Result<String, String> + Send + Sync + 'static,
    ) {
        self.entries.push(ToolEntry {
            spec: ToolSpec {
                name: name.to_string(),
                description: description.to_string(),
                parameters,
            },
            handler: Arc::new(handler),
        });
    }

    /// Definiciones en formato OpenAI `tools`.
    pub fn specs(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(|e| {
                json!({
                    "type": "function",
                    "function": {
                        "name": e.spec.name,
                        "description": e.spec.description,
                        "parameters": e.spec.parameters,
                    }
                })
            })
            .collect()
    }

    /// Esquema de parámetros de una herramienta.
    pub fn schema(&self, name: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|e| e.spec.name == name)
            .map(|e| &e.spec.parameters)
    }

    /// Nombres y descripciones breves (para el prompt / depuración).
    pub fn catalog(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .map(|e| (e.spec.name.clone(), e.spec.description.clone()))
            .collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.entries.iter().map(|e| e.spec.name.clone()).collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Ejecuta sin preguntar (atajos locales): solo lo que la política permite
    /// directamente. Todo lo demás se rechaza.
    pub fn execute(&self, name: &str, args: Value) -> Result<String, String> {
        self.execute_with(name, args, &TurnControl::default())
    }

    /// Como [`ToolRegistry::execute`], respetando la parada y el bloqueo de `ctl`.
    pub fn execute_with(
        &self,
        name: &str,
        args: Value,
        ctl: &TurnControl,
    ) -> Result<String, String> {
        if self.schema(name).is_none() {
            return Err(format!(
                "Herramienta desconocida '{}'. Disponibles: {}",
                name,
                self.names().join(", ")
            ));
        }
        if ctl.stopped() {
            return Err(stopped_message(ctl));
        }
        let checked = self.check(name, &args, &Taint::default(), Origin::Fastpath);
        if !matches!(checked.decision, Decision::Allow) {
            self.log_refusal(&checked, ctl, "-", "rechazado");
        }
        let permit = self.permit(checked, false, ctl)?;
        self.run(permit, ctl)
    }

    pub(crate) fn check(&self, name: &str, args: &Value, taint: &Taint, origin: Origin) -> Checked {
        self.guard.check(name, args, taint, origin)
    }

    pub(crate) fn guard(&self) -> &Guard {
        &self.guard
    }

    pub(crate) fn permit(
        &self,
        checked: Checked,
        user_approved: bool,
        ctl: &TurnControl,
    ) -> Result<Permit, String> {
        let tool = checked.tool().to_string();
        let args = checked.args().clone();
        let origin = checked.origin();
        let decision = checked.decision.clone();
        self.guard.permit(checked, user_approved).inspect_err(|e| {
            let approver = if user_approved { "usuario" } else { "-" };
            // Los bloqueos y denegaciones ya se han anotado antes.
            if user_approved {
                let _ = self.log(
                    ctl,
                    origin,
                    &tool,
                    &args,
                    &decision,
                    approver,
                    format!("abortado: {e}"),
                    0,
                );
            }
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn log(
        &self,
        ctl: &TurnControl,
        origin: Origin,
        tool: &str,
        args: &Value,
        decision: &Decision,
        approver: &str,
        result: String,
        duration_ms: u64,
    ) -> std::io::Result<()> {
        let written = self.audit.write(Record {
            time: chrono::Local::now().to_rfc3339(),
            turn: ctl.turn,
            origin: origin.label(),
            tool,
            args: args.clone(),
            decision: decision_label(decision),
            rule: guard::rule_of(decision),
            approver,
            result,
            duration_ms,
        });
        if let Err(e) = &written {
            tracing::error!("Auditoría no disponible: {e}");
        }
        written
    }

    /// Anota una llamada que no llega a ejecutarse.
    pub(crate) fn log_refusal(
        &self,
        checked: &Checked,
        ctl: &TurnControl,
        approver: &str,
        result: &str,
    ) {
        let _ = self.log(
            ctl,
            checked.origin(),
            checked.tool(),
            checked.args(),
            &checked.decision,
            approver,
            result.to_string(),
            0,
        );
    }

    /// Ejecuta exactamente lo que autoriza el permiso.
    pub(crate) fn run(&self, permit: Permit, ctl: &TurnControl) -> Result<String, String> {
        let p = permit.into_parts();
        let entry = self
            .entries
            .iter()
            .find(|e| e.spec.name == p.tool)
            .ok_or_else(|| format!("Herramienta desconocida '{}'", p.tool))?;
        let log = |result: String, ms: u64| {
            self.log(
                ctl,
                p.origin,
                &p.tool,
                &p.args,
                &p.decision,
                p.approver,
                result,
                ms,
            )
        };
        if ctl.stopped() {
            let message = stopped_message(ctl);
            let _ = log(format!("rechazado: {message}"), 0);
            return Err(message);
        }
        // La intención se anota antes de actuar.
        if log("intento".into(), 0).is_err() && matches!(p.decision, Decision::Confirm { .. }) {
            return Err(NOT_AUDITED.into());
        }

        let start = Instant::now();
        let result = self.verify_target(&p).and_then(|()| {
            let stop = || ctl.stopped();
            let ctx = ExecCtx {
                stop: &stop,
                app: p.app.as_ref(),
                click: p.click.as_ref(),
                policy: self.guard.policy(),
            };
            let _gui = guard::is_input_tool(&p.tool).then(|| GuiActive::new(ctl));
            (entry.handler)(p.args.clone(), &ctx)
        });
        let ms = start.elapsed().as_millis() as u64;
        let _ = match &result {
            Ok(_) => log("ok".into(), ms),
            Err(e) => log(format!("error: {e}"), ms),
        };
        result.map(|s| truncate_chars(&s, 6000))
    }

    /// Justo antes de actuar: la ventana y el portapapeles siguen siendo los revisados.
    fn verify_target(&self, p: &guard::PermitParts) -> Result<(), String> {
        let keyboard = matches!(
            p.tool.as_str(),
            "type_text" | "press_key" | "scroll" | "window_action" | "draw"
        );
        if keyboard {
            let expected = p
                .window
                .as_ref()
                .ok_or("No sé qué ventana recibiría la entrada; no he hecho nada.")?;
            let now = self.guard.foreground();
            if now.map(|w| (w.hwnd, w.pid)) != Some((expected.hwnd, expected.pid)) {
                return Err("La ventana activa ha cambiado; no he hecho nada.".into());
            }
        }
        if p.clipboard.is_some() && self.guard.clipboard() != p.clipboard {
            return Err("El portapapeles ha cambiado; no he hecho nada.".into());
        }
        Ok(())
    }
}

fn stopped_message(ctl: &TurnControl) -> String {
    if ctl.locked.load(Ordering::SeqCst) {
        "Las herramientas están bloqueadas por la parada de emergencia. Pulse «Reactivar» o diga «reactivar».".into()
    } else {
        "El usuario ha detenido la tarea.".into()
    }
}

fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

fn p(ty: &str, description: &str) -> Value {
    json!({"type": ty, "description": description})
}

/// Construye el registro con todas las herramientas disponibles.
pub fn build_registry(cfg: &Config, paths: &Paths, memory: Arc<Memory>) -> ToolRegistry {
    let mut r = ToolRegistry::with_guard(Guard::new(cfg, paths), AuditLog::new(paths.logs.clone()));
    let dirs = Arc::new(platform::known_dirs(paths));
    let backups = Arc::new(paths.data.join("backups"));
    let paths = Arc::new(paths.clone());
    let cfg = Arc::new(cfg.clone());

    // ── Aplicaciones y web ──────────────────────────────────────────
    r.register(
        "open_app",
        "Abre una aplicación de Windows por su nombre. Busca en el menú Inicio y en las rutas habituales (chrome, edge, firefox, notepad, calculadora, explorador, terminal, spotify, discord, steam, vscode, word, excel, configuración...). Devuelve error si no encuentra la aplicación, sin abrir nada.",
        object(json!({"name": p("string", "Nombre de la aplicación")}), &["name"]),
        |_args, ctx| {
            system::launch(ctx.app.ok_or("No se ha localizado la aplicación")?)
        },
    );

    r.register(
        "open_url",
        "Abre una URL en el navegador por defecto.",
        object(
            json!({"url": p("string", "Dirección web (http/https)")}),
            &["url"],
        ),
        |args, _| {
            let url = system::arg_str(&args, "url")?;
            web::open_url(&url)
        },
    );

    r.register(
        "search_web",
        "Busca en Google abriendo el navegador. Úsala cuando el usuario pida buscar algo en internet.",
        object(json!({"query": p("string", "Texto a buscar")}), &["query"]),
        |args, _| {
            let query = system::arg_str(&args, "query")?;
            web::search_google(&query)
        },
    );

    r.register(
        "fetch_url",
        "Descarga una página web y devuelve su texto principal. Úsala para leer el contenido de una URL.",
        object(json!({"url": p("string", "URL a leer")}), &["url"]),
        |args, ctx| {
            let url = system::arg_str(&args, "url")?;
            web::fetch_url_text(&url, ctx.policy)
        },
    );

    // ── Ventanas y entrada ──────────────────────────────────────────
    r.register(
        "list_windows",
        "Lista los títulos de las ventanas abiertas y visibles.",
        object(json!({}), &[]),
        |_args, _| system::list_windows_text(),
    );

    r.register(
        "focus_window",
        "Trae al primer plano la ventana cuyo título coincida con el texto indicado.",
        object(
            json!({"title": p("string", "Título o parte del título de la ventana")}),
            &["title"],
        ),
        |args, _| {
            let title = system::arg_str(&args, "title")?;
            system::focus_window(&title)
        },
    );

    r.register(
        "window_action",
        "Minimiza, maximiza o restaura la ventana activa.",
        object(
            json!({"action": {"type": "string", "enum": ["minimize", "maximize", "restore"], "description": "Acción sobre la ventana activa"}}),
            &["action"],
        ),
        |args, _| {
            let action = system::arg_str(&args, "action")?;
            system::window_action(&action)
        },
    );

    r.register(
        "type_text",
        "Escribe texto con el teclado en la ventana activa (soporta acentos y Unicode).",
        object(json!({"text": p("string", "Texto a escribir")}), &["text"]),
        |args, ctx| {
            let text = system::arg_raw(&args, "text")?;
            system::type_text(&text, ctx.stop)
        },
    );

    r.register(
        "press_key",
        "Pulsa una tecla o combinación: 'enter', 'tab', 'escape', 'ctrl+t', 'ctrl+shift+esc', 'alt+f4', 'f5'...",
        object(json!({"keys": p("string", "Tecla o combinación separada por '+'")}), &["keys"]),
        |args, _| {
            let keys = system::arg_str(&args, "keys")?;
            system::press_keys(&keys)
        },
    );

    r.register(
        "scroll",
        "Hace scroll vertical en la ventana activa.",
        object(
            json!({
                "direction": {"type": "string", "enum": ["up", "down"], "description": "Dirección del scroll"},
                "amount": p("integer", "Número de pasos (por defecto 3)"),
            }),
            &["direction"],
        ),
        |args, _| {
            let dir = system::arg_str(&args, "direction")?;
            let amount = args.get("amount").and_then(|v| v.as_i64()).unwrap_or(3) as i32;
            system::scroll(&dir, amount)
        },
    );

    r.register(
        "click_text",
        "Lee la pantalla con OCR y hace clic sobre el texto indicado (enlace, botón, palabra visible); espera un instante a que la interfaz reaccione.",
        object(json!({"text": p("string", "Texto visible en pantalla sobre el que hacer clic")}), &["text"]),
        |_args, ctx| {
            system::click_at(ctx.click.ok_or("No se ha localizado dónde hacer clic")?)
        },
    );

    r.register(
        "ui_snapshot",
        "Lista numerada de los controles (botones, enlaces, campos, menús) de la ventana activa, para pulsarlos con click_element.",
        object(json!({}), &[]),
        |_, _| system::ui_snapshot(),
    );

    r.register(
        "click_element",
        "Hace clic en un control por su número de ui_snapshot.",
        object(
            json!({"id": p("integer", "Número del control, sin la almohadilla")}),
            &["id"],
        ),
        |_args, ctx| system::click_at(ctx.click.ok_or("No se ha localizado dónde hacer clic")?),
    );

    r.register(
        "draw",
        "Dibuja en Paint arrastrando el ratón. Coordenadas 0-1000 sobre un cuadrado en el centro del lienzo (0,0 arriba a la izquierda). Cada trazo es una línea continua [x1,y1,x2,y2,...]. Haz el dibujo completo en una sola llamada, con muchos trazos y puntos (máx. 60 trazos).",
        object(
            json!({"strokes": {"type": "array", "description": "Lista de trazos", "items": {"type": "array", "items": {"type": "integer"}}}}),
            &["strokes"],
        ),
        |args, ctx| system::draw(&args, ctx.stop),
    );

    // ── Audio y multimedia ──────────────────────────────────────────
    r.register(
        "volume",
        "Controla el volumen del sistema: action 'set' con value 0-100, 'up'/'down' (paso opcional, 10 por defecto), 'mute', 'unmute' o 'get'.",
        object(
            json!({
                "action": {"type": "string", "enum": ["set", "up", "down", "mute", "unmute", "get"], "description": "Operación de volumen"},
                "value": p("integer", "Nivel 0-100 para set, o paso para up/down"),
            }),
            &["action"],
        ),
        |args, _| {
            let action = system::arg_str(&args, "action")?;
            let value = args.get("value").and_then(|v| v.as_i64());
            system::volume(&action, value)
        },
    );

    r.register(
        "media",
        "Controla la reproducción multimedia: 'play_pause', 'next', 'prev' o 'stop'.",
        object(
            json!({"action": {"type": "string", "enum": ["play_pause", "next", "prev", "stop"], "description": "Acción multimedia"}}),
            &["action"],
        ),
        |args, _| {
            let action = system::arg_str(&args, "action")?;
            system::media_key(&action)
        },
    );

    // ── Portapapeles, captura y OCR ─────────────────────────────────
    r.register(
        "clipboard_read",
        "Lee el texto del portapapeles.",
        object(json!({}), &[]),
        |_args, _| system::clipboard_read(),
    );

    r.register(
        "clipboard_write",
        "Copia texto al portapapeles.",
        object(json!({"text": p("string", "Texto a copiar")}), &["text"]),
        |args, _| {
            let text = system::arg_raw(&args, "text")?;
            system::clipboard_write(&text)
        },
    );

    r.register(
        "screenshot",
        "Hace una captura de pantalla del monitor principal y la guarda en disco.",
        object(
            json!({"path": p("string", "Ruta opcional de guardado (.png)")}),
            &[],
        ),
        {
            let paths = paths.clone();
            let dirs = dirs.clone();
            move |args, _| {
                let custom = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                system::screenshot(&paths, &dirs, custom.as_deref())
            }
        },
    );

    r.register(
        "read_screen",
        "Lee todo el texto visible en la pantalla actual mediante OCR.",
        object(json!({}), &[]),
        {
            let paths = paths.clone();
            let cfg = cfg.clone();
            move |_args, _| system::read_screen_text(&paths, &cfg.language)
        },
    );

    r.register(
        "lock_screen",
        "Bloquea la sesión de Windows.",
        object(json!({}), &[]),
        |_args, _| system::lock_screen(),
    );

    r.register(
        "system_info",
        "Devuelve información del sistema: CPU, memoria, discos y tiempo encendido.",
        object(json!({}), &[]),
        |_args, _| system::system_info(),
    );

    // ── Archivos ────────────────────────────────────────────────────
    r.register(
        "file_read",
        "Lee un archivo de texto (código, txt, md, json, csv...) por páginas de 4000 caracteres.",
        object(
            json!({
                "path": p("string", "Ruta del archivo"),
                "offset": p("integer", "Carácter desde el que leer (por defecto 0)"),
            }),
            &["path"],
        ),
        {
            let dirs = dirs.clone();
            move |args, _| {
                let path = system::arg_str(&args, "path")?;
                let offset = args.get("offset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                files::file_read(&dirs, &path, offset)
            }
        },
    );

    r.register(
        "file_write",
        "Crea o sobrescribe un archivo de texto (si existía, se guarda una copia de seguridad).",
        object(
            json!({"path": p("string", "Ruta del archivo"), "content": p("string", "Contenido a escribir")}),
            &["path", "content"],
        ),
        {
            let dirs = dirs.clone();
            let backups = backups.clone();
            move |args, _| {
                let path = system::arg_str(&args, "path")?;
                let content = system::arg_raw(&args, "content")?;
                files::file_write(&dirs, &backups, &path, &content)
            }
        },
    );

    r.register(
        "file_delete",
        "Envía un archivo o carpeta a la Papelera de reciclaje.",
        object(json!({"path": p("string", "Ruta a eliminar")}), &["path"]),
        {
            let dirs = dirs.clone();
            move |args, _| {
                let path = system::arg_str(&args, "path")?;
                files::file_delete(&dirs, &path)
            }
        },
    );

    r.register(
        "file_move",
        "Mueve o renombra un archivo o carpeta. Si el destino es una carpeta existente, lo mete dentro.",
        object(
            json!({"from": p("string", "Ruta de origen"), "to": p("string", "Ruta o carpeta de destino")}),
            &["from", "to"],
        ),
        {
            let dirs = dirs.clone();
            let backups = backups.clone();
            move |args, _| {
                let from = system::arg_str(&args, "from")?;
                let to = system::arg_str(&args, "to")?;
                files::file_move(&dirs, &backups, &from, &to)
            }
        },
    );

    r.register(
        "file_list",
        "Lista el contenido de una carpeta.",
        object(
            json!({"path": p("string", "Ruta de la carpeta")}),
            &["path"],
        ),
        {
            let dirs = dirs.clone();
            move |args, _| {
                let path = system::arg_str(&args, "path")?;
                files::file_list(&dirs, &path)
            }
        },
    );

    r.register(
        "file_search",
        "Busca archivos por nombre en una carpeta (por defecto la carpeta de usuario).",
        object(
            json!({"name": p("string", "Parte del nombre del archivo"), "path": p("string", "Carpeta donde buscar (opcional)")}),
            &["name"],
        ),
        {
            let dirs = dirs.clone();
            move |args, _| {
                let name = system::arg_str(&args, "name")?;
                let base = args.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
                files::file_search(&dirs, &name, base.as_deref())
            }
        },
    );

    r.register(
        "open_path",
        "Abre un archivo o carpeta con la aplicación predeterminada de Windows.",
        object(
            json!({"path": p("string", "Ruta de archivo o carpeta")}),
            &["path"],
        ),
        {
            let dirs = dirs.clone();
            move |args, _| {
                let path = system::arg_str(&args, "path")?;
                files::open_path(&dirs, &path)
            }
        },
    );

    // ── Memoria ─────────────────────────────────────────────────────
    r.register(
        "remember",
        "Guarda un hecho o preferencia del usuario en la memoria a largo plazo.",
        object(
            json!({"content": p("string", "Hecho a recordar, en tercera persona y breve")}),
            &["content"],
        ),
        {
            let memory = memory.clone();
            move |args, _| {
                let content = system::arg_str(&args, "content")?;
                memory_tools::remember(&memory, &content)
            }
        },
    );

    r.register(
        "recall",
        "Busca en la memoria a largo plazo hechos sobre el usuario.",
        object(
            json!({"query": p("string", "Palabras clave a buscar; vacío para listar todo")}),
            &["query"],
        ),
        {
            let memory = memory.clone();
            move |args, _| {
                let query = args
                    .get("query")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                memory_tools::recall(&memory, &query)
            }
        },
    );

    r.register(
        "forget",
        "Olvida hechos de la memoria que coincidan con la consulta.",
        object(
            json!({"query": p("string", "Palabras clave del hecho a olvidar")}),
            &["query"],
        ),
        {
            let memory = memory.clone();
            move |args, _| {
                let query = system::arg_str(&args, "query")?;
                memory_tools::forget(&memory, &query)
            }
        },
    );

    // ── Shell (peligrosa, requiere confirmación) ────────────────────
    r.register(
        "run_powershell",
        "Ejecuta un comando de PowerShell en el equipo. Úsala solo cuando ninguna otra herramienta sirva. El usuario debe confirmarlo.",
        object(json!({"command": p("string", "Comando de PowerShell")}), &["command"]),
        {
            let dirs = dirs.clone();
            move |args, ctx| {
                let command = system::arg_str(&args, "command")?;
                shell::run_powershell(&command, &dirs, ctx.stop)
            }
        },
    );

    r
}
