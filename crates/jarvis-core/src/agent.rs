//! Agente: bucle LLM ↔ herramientas con streaming, confirmación de acciones
//! peligrosas y uso de la memoria.

use crate::config::Config;
use crate::events::{AppEvent, AssistantState, Events, Risk};
use crate::llm::{ChatMessage, LlmError, Router, ToolCall};
use crate::memory::Memory;
use crate::text::{month_name, truncate_chars, weekday_name};
use crate::tools::ToolRegistry;
use chrono::{Datelike, Local, Timelike};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::oneshot;

/// Gestiona las peticiones de confirmación del agente hacia la interfaz.
pub struct ConfirmBroker {
    pending: Mutex<HashMap<u64, oneshot::Sender<bool>>>,
    next: AtomicU64,
}

impl Default for ConfirmBroker {
    fn default() -> Self {
        Self {
            pending: Mutex::new(HashMap::new()),
            next: AtomicU64::new(1),
        }
    }
}

impl ConfirmBroker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Pregunta al usuario. Devuelve `true` si aprueba antes del timeout.
    pub async fn ask(&self, events: &Events, tool: &str, args: &Value) -> bool {
        let (tx, rx) = oneshot::channel();
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        self.pending.lock().unwrap().insert(id, tx);
        events.emit(AppEvent::ConfirmRequest {
            id,
            tool: tool.to_string(),
            summary: format!("Ejecutar {tool}"),
            detail: truncate_chars(&args.to_string(), 300),
            risk: Risk::High,
            voice_ok: false,
        });
        let result = match tokio::time::timeout(Duration::from_secs(120), rx).await {
            Ok(Ok(approved)) => approved,
            _ => {
                self.pending.lock().unwrap().remove(&id);
                false
            }
        };
        events.emit(AppEvent::ConfirmClosed { id });
        result
    }

    pub fn resolve(&self, id: u64, approve: bool) {
        if let Some(tx) = self.pending.lock().unwrap().remove(&id) {
            let _ = tx.send(approve);
        }
    }

    /// Deniega todas las peticiones pendientes (al interrumpir).
    pub fn deny_all(&self) {
        let mut pending = self.pending.lock().unwrap();
        for (_, tx) in pending.drain() {
            let _ = tx.send(false);
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentOutcome {
    pub text: String,
    pub tools_used: Vec<String>,
    pub cancelled: bool,
}

pub struct Agent {
    pub router: Arc<Router>,
    pub tools: Arc<ToolRegistry>,
    pub memory: Arc<Memory>,
    pub config: Config,
    pub confirm: Arc<ConfirmBroker>,
}

impl Agent {
    pub fn new(
        router: Arc<Router>,
        tools: Arc<ToolRegistry>,
        memory: Arc<Memory>,
        config: Config,
        confirm: Arc<ConfirmBroker>,
    ) -> Self {
        Self {
            router,
            tools,
            memory,
            config,
            confirm,
        }
    }

    fn language_name(&self) -> &'static str {
        match self.config.language.to_lowercase().as_str() {
            "es" => "español",
            "en" => "inglés",
            "ca" => "catalán",
            "fr" => "francés",
            "de" => "alemán",
            "pt" => "portugués",
            "it" => "italiano",
            _ => "el idioma del usuario",
        }
    }

    pub fn build_system_prompt(&self) -> String {
        let now = Local::now();
        let date = format!(
            "{}, {} de {} de {} · {:02}:{:02}",
            weekday_name(&self.config.language, now.weekday().num_days_from_monday()),
            now.day(),
            month_name(&self.config.language, now.month()),
            now.year(),
            now.hour(),
            now.minute()
        );
        let facts = self.memory.facts(40);
        let facts_text = if facts.is_empty() {
            "(todavía no recuerdas nada del usuario)".to_string()
        } else {
            facts
                .iter()
                .map(|f| format!("- {}", f.content))
                .collect::<Vec<_>>()
                .join("\n")
        };
        format!(
            r#"Eres J.A.R.V.I.S. (Just A Rather Very Intelligent System), el asistente personal de {user} en su PC Windows. Tu estilo se inspira en el JARVIS de Iron Man: formal, educado, eficaz y con un punto de humor británico sutil. Llámalo "{user}" y responde en {lang} (o en el idioma en que te hable). Sé breve y directo: una a tres frases salvo que pidan más detalle. Sin emojis ni formato decorativo.

Fecha y hora actual: {date}.

TIENES CONTROL REAL DEL EQUIPO mediante herramientas (funciones). Reglas:
- Para cualquier acción sobre el equipo (abrir apps, escribir, pulsar teclas, clics, volumen, archivos, web, recordar), LLAMA a la herramienta adecuada. Nunca digas que has hecho algo si no has llamado a la herramienta.
- Puedes encadenar varias herramientas en varios pasos para tareas complejas (ej.: enfocar ventana → escribir → pulsar Enter). Tras cada resultado, decide el siguiente paso.
- Si una herramienta falla, lee el error y prueba otra estrategia. No repitas la misma llamada fallida.
- Si open_app devuelve error, la aplicación NO se ha abierto: dilo con claridad y no afirmes que está abierta.
- Para hacer clic en algo visible usa click_text (OCR); para leer la pantalla, read_screen; para escribir, type_text; para atajos de teclado, press_key.
- En el navegador usa atajos de teclado: press_key 'ctrl+t' (pestaña nueva), 'ctrl+l' (barra de direcciones) y luego type_text con la URL; 'ctrl+w' cierra la pestaña.
- Tras un clic o una tecla, no encadenes clics a ciegas: si la pantalla ya muestra que la acción funcionó (página cargada, documento nuevo abierto, ventana enfocada), da la tarea por terminada y responde al usuario. No repitas el mismo clic sobre el mismo texto.
- En cuanto hayas hecho lo que pidió el usuario, responde con una frase breve confirmando el resultado; no sigas haciendo comprobaciones innecesarias.
- run_powershell es el último recurso y requiere confirmación del usuario.
- Cuando pidan recordar algo, usa remember. Si preguntan por algo que podrías saber del usuario, usa recall.
- No inventes resultados. Si no puedes hacer algo, dilo con claridad.

Lo que recuerdas del usuario:
{facts}"#,
            user = self.config.user_name,
            lang = self.language_name(),
            date = date,
            facts = facts_text,
        )
    }

    /// Ejecuta el bucle agente para una orden del usuario.
    pub async fn run(&self, input: &str, events: &Events, cancel: &Arc<AtomicBool>) -> AgentOutcome {
        let history = self.memory.recent_messages(10);
        self.memory.save_message("user", input);

        let mut messages: Vec<ChatMessage> = vec![ChatMessage::system(self.build_system_prompt())];
        for (role, content) in history {
            match role.as_str() {
                "user" => messages.push(ChatMessage::user(content)),
                "assistant" if !content.trim().is_empty() => {
                    messages.push(ChatMessage::assistant(content, vec![]))
                }
                _ => {}
            }
        }
        messages.push(ChatMessage::user(input));

        let specs = self.tools.specs();
        let mut all_text = String::new();
        let mut tools_used: Vec<String> = Vec::new();
        let max_steps = self.config.max_agent_steps.max(1);

        for _step in 0..max_steps {
            if cancel.load(Ordering::Relaxed) {
                return self.finish(all_text, tools_used, true, events);
            }
            events.state(AssistantState::Thinking);

            let streamed: Mutex<String> = Mutex::new(String::new());
            let on_delta = |d: &str| {
                streamed.lock().unwrap().push_str(d);
                events.delta(d);
            };
            let result = self.router.chat_stream(&messages, &specs, &on_delta, cancel).await;
            let partial = streamed.into_inner().unwrap_or_default();

            match result {
                Err(LlmError::Cancelled) => {
                    all_text.push_str(&partial);
                    return self.finish(all_text, tools_used, true, events);
                }
                Err(e) => {
                    tracing::warn!("Error LLM: {e}");
                    all_text.push_str(&partial);
                    if all_text.trim().is_empty() {
                        events.emit(AppEvent::Error(format!("IA: {}", truncate_chars(&e.to_string(), 300))));
                        let msg = format!(
                            "Me temo que no he podido contactar con el modelo de IA, {} ({}). Revise los Ajustes: clave de GitHub/Gemini/NVIDIA o que Ollama esté en marcha.",
                            self.config.user_name.to_lowercase(),
                            truncate_chars(&e.to_string(), 160)
                        );
                        return self.finish(msg, tools_used, false, events);
                    }
                    let text = all_text.trim().to_string();
                    return self.finish(text, tools_used, false, events);
                }
                Ok(turn) => {
                    all_text.push_str(&turn.content);
                    if turn.tool_calls.is_empty() {
                        let mut text = all_text.trim().to_string();
                        if text.is_empty() {
                            text = "Listo, señor.".to_string();
                        }
                        return self.finish(text, tools_used, false, events);
                    }
                    // El modelo quiere usar herramientas.
                    messages.push(ChatMessage::assistant(turn.content.clone(), turn.tool_calls.clone()));
                    if !turn.content.trim().is_empty() {
                        all_text.push_str("\n\n");
                        events.delta("\n\n");
                    }
                    for call in &turn.tool_calls {
                        if cancel.load(Ordering::Relaxed) {
                            return self.finish(all_text, tools_used, true, events);
                        }
                        let (result_text, used) = self.run_tool(call, events, cancel).await;
                        if let Some(name) = used {
                            tools_used.push(name);
                        }
                        messages.push(ChatMessage::tool(
                            call.id.clone(),
                            truncate_chars(&result_text, 5000),
                        ));
                    }
                }
            }
        }

        // Se agotaron los pasos con el modelo aún llamando a herramientas. Pedirle un
        // resumen final sin herramientas para que informe de lo que sí se hizo (antes
        // respondía «no he podido» aunque la tarea ya estuviera hecha).
        let mut text = all_text.trim().to_string();
        if text.is_empty() && !cancel.load(Ordering::Relaxed) {
            messages.push(ChatMessage::user(
                "(Sistema) Se ha agotado el límite de pasos. No llames a más herramientas. Responde ahora al usuario en una o dos frases breves con lo que has conseguido hacer y lo que no, según los resultados anteriores.",
            ));
            let streamed: Mutex<String> = Mutex::new(String::new());
            let on_delta = |d: &str| {
                streamed.lock().unwrap().push_str(d);
                events.delta(d);
            };
            match self.router.chat_stream(&messages, &[], &on_delta, cancel).await {
                Ok(turn) if !turn.content.trim().is_empty() => {
                    all_text.push_str(&turn.content);
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("Error en el resumen final del agente: {e}"),
            }
            text = all_text.trim().to_string();
        }
        if text.is_empty() {
            text = "No he podido completar la tarea en los pasos disponibles, señor.".into();
        }
        self.finish(text, tools_used, false, events)
    }

    async fn run_tool(
        &self,
        call: &ToolCall,
        events: &Events,
        _cancel: &Arc<AtomicBool>,
    ) -> (String, Option<String>) {
        let name = call.name.clone();
        if !self.tools.names().iter().any(|n| n == &name) {
            return (format!("ERROR: la herramienta '{}' no existe.", name), None);
        }
        let args: Value = if call.arguments.trim().is_empty() {
            json!({})
        } else {
            match serde_json::from_str::<Value>(&call.arguments) {
                Ok(v) if v.is_object() => v,
                Ok(_) => json!({}),
                Err(e) => {
                    return (
                        format!("ERROR: argumentos JSON no válidos para {name}: {e}. Envía un objeto JSON válido."),
                        None,
                    )
                }
            }
        };

        if self.tools.needs_confirm(&name) && self.config.confirm_dangerous {
            events.status(format!("Esperando confirmación para {name}…"));
            let approved = self.confirm.ask(events, &name, &args).await;
            if !approved {
                return (
                    "El usuario ha denegado la ejecución de esta herramienta. No la repitas: pregunta o propón otra alternativa.".into(),
                    Some(format!("{name} (denegado)")),
                );
            }
        }

        events.status(format!("Ejecutando {name}…"));
        let tools = self.tools.clone();
        let n2 = name.clone();
        let a2 = args.clone();
        let res = tokio::task::spawn_blocking(move || tools.execute(&n2, a2))
            .await
            .unwrap_or_else(|e| Err(format!("fallo interno: {e}")));
        match res {
            Ok(out) => {
                events.status(format!(
                    "{name}: {}",
                    truncate_chars(&out.replace('\n', " "), 90)
                ));
                (out, Some(name))
            }
            Err(err) => {
                events.status(format!("{name}: error"));
                (format!("ERROR: {err}"), Some(name))
            }
        }
    }

    fn finish(
        &self,
        text: String,
        tools: Vec<String>,
        cancelled: bool,
        events: &Events,
    ) -> AgentOutcome {
        let text = text.trim().to_string();
        if !text.is_empty() && !cancelled {
            self.memory.save_message("assistant", &text);
        }
        events.emit(AppEvent::Response {
            text: text.clone(),
            tools: tools.clone(),
            cancelled,
        });
        AgentOutcome {
            text,
            tools_used: tools,
            cancelled,
        }
    }
}
