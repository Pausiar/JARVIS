//! Registro de herramientas que el agente puede invocar.

pub mod files;
pub mod memory_tools;
pub mod ocr;
pub mod platform;
pub mod shell;
pub mod system;
pub mod web;

use crate::config::{Config, Paths};
use crate::memory::Memory;
use crate::text::truncate_chars;
use serde_json::{json, Value};
use std::sync::Arc;

pub type ToolHandler = Arc<dyn Fn(Value) -> Result<String, String> + Send + Sync>;

#[derive(Clone, Debug)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    /// Si es `true`, el agente pide confirmación al usuario antes de ejecutarla.
    pub confirm: bool,
}

pub struct ToolEntry {
    pub spec: ToolSpec,
    pub handler: ToolHandler,
}

#[derive(Default)]
pub struct ToolRegistry {
    entries: Vec<ToolEntry>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &mut self,
        name: &str,
        description: &str,
        parameters: Value,
        confirm: bool,
        handler: impl Fn(Value) -> Result<String, String> + Send + Sync + 'static,
    ) {
        self.entries.push(ToolEntry {
            spec: ToolSpec {
                name: name.to_string(),
                description: description.to_string(),
                parameters,
                confirm,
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

    pub fn needs_confirm(&self, name: &str) -> bool {
        self.entries
            .iter()
            .find(|e| e.spec.name == name)
            .map(|e| e.spec.confirm)
            .unwrap_or(false)
    }

    /// Ejecuta una herramienta por nombre. Los errores se devuelven como texto
    /// para que el modelo pueda corregir y reintentar.
    pub fn execute(&self, name: &str, args: Value) -> Result<String, String> {
        let Some(entry) = self.entries.iter().find(|e| e.spec.name == name) else {
            return Err(format!(
                "Herramienta desconocida '{}'. Disponibles: {}",
                name,
                self.names().join(", ")
            ));
        };
        let result = (entry.handler)(args);
        result.map(|s| truncate_chars(&s, 6000))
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
    let mut r = ToolRegistry::new();
    let dirs = Arc::new(platform::known_dirs(paths));
    let backups = Arc::new(paths.data.join("backups"));
    let paths = Arc::new(paths.clone());
    let cfg = Arc::new(cfg.clone());

    // ── Aplicaciones y web ──────────────────────────────────────────
    r.register(
        "open_app",
        "Abre una aplicación de Windows por su nombre. Busca en el menú Inicio y en las rutas habituales (chrome, edge, firefox, notepad, calculadora, explorador, terminal, spotify, discord, steam, vscode, word, excel, configuración...). Devuelve error si no encuentra la aplicación, sin abrir nada.",
        object(json!({"name": p("string", "Nombre de la aplicación")}), &["name"]),
        false,
        |args| {
            let name = system::arg_str(&args, "name")?;
            system::open_app(&name)
        },
    );

    r.register(
        "open_url",
        "Abre una URL en el navegador por defecto.",
        object(json!({"url": p("string", "Dirección web (http/https)")}), &["url"]),
        false,
        |args| {
            let url = system::arg_str(&args, "url")?;
            web::open_url(&url)
        },
    );

    r.register(
        "search_web",
        "Busca en Google abriendo el navegador. Úsala cuando el usuario pida buscar algo en internet.",
        object(json!({"query": p("string", "Texto a buscar")}), &["query"]),
        false,
        |args| {
            let query = system::arg_str(&args, "query")?;
            web::search_google(&query)
        },
    );

    r.register(
        "fetch_url",
        "Descarga una página web y devuelve su texto principal. Úsala para leer el contenido de una URL.",
        object(json!({"url": p("string", "URL a leer")}), &["url"]),
        false,
        |args| {
            let url = system::arg_str(&args, "url")?;
            web::fetch_url_text(&url, &Default::default())
        },
    );

    // ── Ventanas y entrada ──────────────────────────────────────────
    r.register(
        "list_windows",
        "Lista los títulos de las ventanas abiertas y visibles.",
        object(json!({}), &[]),
        false,
        |_args| system::list_windows_text(),
    );

    r.register(
        "focus_window",
        "Trae al primer plano la ventana cuyo título coincida con el texto indicado.",
        object(json!({"title": p("string", "Título o parte del título de la ventana")}), &["title"]),
        false,
        |args| {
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
        false,
        |args| {
            let action = system::arg_str(&args, "action")?;
            system::window_action(&action)
        },
    );

    r.register(
        "type_text",
        "Escribe texto con el teclado en la ventana activa (soporta acentos y Unicode).",
        object(json!({"text": p("string", "Texto a escribir")}), &["text"]),
        false,
        |args| {
            let text = system::arg_raw(&args, "text")?;
            system::type_text(&text, &|| false)
        },
    );

    r.register(
        "press_key",
        "Pulsa una tecla o combinación: 'enter', 'tab', 'escape', 'ctrl+t', 'ctrl+shift+esc', 'alt+f4', 'f5'...",
        object(json!({"keys": p("string", "Tecla o combinación separada por '+'")}), &["keys"]),
        false,
        |args| {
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
        false,
        |args| {
            let dir = system::arg_str(&args, "direction")?;
            let amount = args.get("amount").and_then(|v| v.as_i64()).unwrap_or(3) as i32;
            system::scroll(&dir, amount)
        },
    );

    r.register(
        "click_text",
        "Lee la pantalla con OCR y hace clic sobre el texto indicado (enlace, botón, palabra visible); espera un instante a que la interfaz reaccione.",
        object(json!({"text": p("string", "Texto visible en pantalla sobre el que hacer clic")}), &["text"]),
        false,
        {
            let paths = paths.clone();
            let cfg = cfg.clone();
            move |args| {
                let text = system::arg_str(&args, "text")?;
                system::click_on_text(&paths, &cfg.language, &text)
            }
        },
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
        false,
        |args| {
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
        false,
        |args| {
            let action = system::arg_str(&args, "action")?;
            system::media_key(&action)
        },
    );

    // ── Portapapeles, captura y OCR ─────────────────────────────────
    r.register(
        "clipboard_read",
        "Lee el texto del portapapeles.",
        object(json!({}), &[]),
        false,
        |_args| system::clipboard_read(),
    );

    r.register(
        "clipboard_write",
        "Copia texto al portapapeles.",
        object(json!({"text": p("string", "Texto a copiar")}), &["text"]),
        false,
        |args| {
            let text = system::arg_raw(&args, "text")?;
            system::clipboard_write(&text)
        },
    );

    r.register(
        "screenshot",
        "Hace una captura de pantalla del monitor principal y la guarda en disco.",
        object(json!({"path": p("string", "Ruta opcional de guardado (.png)")}), &[]),
        false,
        {
            let paths = paths.clone();
            let dirs = dirs.clone();
            move |args| {
                let custom = args.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
                system::screenshot(&paths, &dirs, custom.as_deref())
            }
        },
    );

    r.register(
        "read_screen",
        "Lee todo el texto visible en la pantalla actual mediante OCR.",
        object(json!({}), &[]),
        false,
        {
            let paths = paths.clone();
            let cfg = cfg.clone();
            move |_args| system::read_screen_text(&paths, &cfg.language)
        },
    );

    r.register(
        "lock_screen",
        "Bloquea la sesión de Windows.",
        object(json!({}), &[]),
        false,
        |_args| system::lock_screen(),
    );

    r.register(
        "system_info",
        "Devuelve información del sistema: CPU, memoria, discos y tiempo encendido.",
        object(json!({}), &[]),
        false,
        |_args| system::system_info(),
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
        false,
        {
            let dirs = dirs.clone();
            move |args| {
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
        false,
        {
            let dirs = dirs.clone();
            let backups = backups.clone();
            move |args| {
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
        true,
        {
            let dirs = dirs.clone();
            move |args| {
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
        true,
        {
            let dirs = dirs.clone();
            let backups = backups.clone();
            move |args| {
                let from = system::arg_str(&args, "from")?;
                let to = system::arg_str(&args, "to")?;
                files::file_move(&dirs, &backups, &from, &to)
            }
        },
    );

    r.register(
        "file_list",
        "Lista el contenido de una carpeta.",
        object(json!({"path": p("string", "Ruta de la carpeta")}), &["path"]),
        false,
        {
            let dirs = dirs.clone();
            move |args| {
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
        false,
        {
            let dirs = dirs.clone();
            move |args| {
                let name = system::arg_str(&args, "name")?;
                let base = args.get("path").and_then(|v| v.as_str()).map(|s| s.to_string());
                files::file_search(&dirs, &name, base.as_deref())
            }
        },
    );

    r.register(
        "open_path",
        "Abre un archivo o carpeta con la aplicación predeterminada de Windows.",
        object(json!({"path": p("string", "Ruta de archivo o carpeta")}), &["path"]),
        false,
        {
            let dirs = dirs.clone();
            move |args| {
                let path = system::arg_str(&args, "path")?;
                files::open_path(&dirs, &path)
            }
        },
    );

    // ── Memoria ─────────────────────────────────────────────────────
    r.register(
        "remember",
        "Guarda un hecho o preferencia del usuario en la memoria a largo plazo.",
        object(json!({"content": p("string", "Hecho a recordar, en tercera persona y breve")}), &["content"]),
        false,
        {
            let memory = memory.clone();
            move |args| {
                let content = system::arg_str(&args, "content")?;
                memory_tools::remember(&memory, &content)
            }
        },
    );

    r.register(
        "recall",
        "Busca en la memoria a largo plazo hechos sobre el usuario.",
        object(json!({"query": p("string", "Palabras clave a buscar; vacío para listar todo")}), &["query"]),
        false,
        {
            let memory = memory.clone();
            move |args| {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("").to_string();
                memory_tools::recall(&memory, &query)
            }
        },
    );

    r.register(
        "forget",
        "Olvida hechos de la memoria que coincidan con la consulta.",
        object(json!({"query": p("string", "Palabras clave del hecho a olvidar")}), &["query"]),
        false,
        {
            let memory = memory.clone();
            move |args| {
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
        true,
        {
            let dirs = dirs.clone();
            move |args| {
                let command = system::arg_str(&args, "command")?;
                shell::run_powershell(&command, &dirs, &|| false)
            }
        },
    );

    r
}
