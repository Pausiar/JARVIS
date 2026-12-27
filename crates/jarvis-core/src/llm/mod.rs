//! Cliente LLM unificado (API compatible con OpenAI) con streaming,
//! llamadas a herramientas y conmutación automática entre proveedores.
//!
//! Proveedores soportados:
//! - Ollama local   → `{host}/v1/chat/completions`
//! - GitHub Models  → `https://models.inference.ai.azure.com/chat/completions`
//! - Google Gemini  → `https://generativelanguage.googleapis.com/v1beta/openai/chat/completions`
//! - NVIDIA NIM     → `https://integrate.api.nvidia.com/v1/chat/completions` (clave `nvapi-...`)

pub mod toolparse;

use crate::config::{CloudCreds, Config};
use crate::events::ProviderStatus;
use crate::text::truncate_chars;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use toolparse::StreamFilter;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Clone, Debug)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: None,
        }
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: None,
        }
    }
    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: Role::Assistant,
            content: content.into(),
            tool_calls,
            tool_call_id: None,
        }
    }
    pub fn tool(call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: Role::Tool,
            content: content.into(),
            tool_calls: vec![],
            tool_call_id: Some(call_id.into()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct AssistantTurn {
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub provider: String,
    /// Motivo de fin que indica el servidor ("stop", "tool_calls", "length"…).
    pub finish_reason: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LlmError {
    #[error("petición cancelada")]
    Cancelled,
    #[error("{0}")]
    Http(String),
    #[error("no hay proveedores de IA configurados")]
    NoProviders,
    #[error("respuesta vacía de {0}")]
    Empty(String),
    /// Respuesta cortada a mitad de una llamada a herramienta: no se ejecuta.
    #[error("{0}")]
    Truncated(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    Ollama,
    Github,
    Gemini,
    Nvidia,
}

#[derive(Clone, Debug)]
pub struct Provider {
    pub kind: ProviderKind,
    pub label: String,
    pub endpoint: String,
    pub model: String,
    pub api_key: Option<String>,
}

const GITHUB_ENDPOINT: &str = "https://models.inference.ai.azure.com/chat/completions";
const GEMINI_ENDPOINT: &str =
    "https://generativelanguage.googleapis.com/v1beta/openai/chat/completions";
const NVIDIA_ENDPOINT: &str = "https://integrate.api.nvidia.com/v1/chat/completions";

/// Silencio máximo entre trozos del stream y duración máxima de una respuesta.
const IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(600);
/// Reintentos ante 429/502/503 y espera máxima que se acepta en `Retry-After`.
const MAX_RETRIES: u32 = 2;
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

fn cloud_provider(creds: CloudCreds) -> Option<Provider> {
    let key = creds.key.trim().to_string();
    if key.is_empty() {
        return None;
    }
    match creds.provider.as_str() {
        "github" => Some(Provider {
            kind: ProviderKind::Github,
            label: format!("GitHub · {}", creds.model),
            endpoint: GITHUB_ENDPOINT.to_string(),
            model: creds.model,
            api_key: Some(key),
        }),
        "gemini" => Some(Provider {
            kind: ProviderKind::Gemini,
            label: format!("Gemini · {}", creds.model),
            endpoint: GEMINI_ENDPOINT.to_string(),
            model: creds.model,
            api_key: Some(key),
        }),
        "nvidia" | "nim" => Some(Provider {
            kind: ProviderKind::Nvidia,
            label: format!("NVIDIA NIM · {}", creds.model),
            endpoint: NVIDIA_ENDPOINT.to_string(),
            model: creds.model,
            api_key: Some(key),
        }),
        _ => None,
    }
}

fn ollama_provider(cfg: &Config) -> Provider {
    Provider {
        kind: ProviderKind::Ollama,
        label: format!("Ollama · {}", cfg.ollama_model),
        endpoint: format!("{}/v1/chat/completions", cfg.ollama_host),
        model: cfg.ollama_model.clone(),
        api_key: None,
    }
}

/// Ordena los proveedores según `brain_mode` y las claves disponibles.
pub fn build_providers(cfg: &Config) -> Vec<Provider> {
    let mode = cfg.brain_mode.as_str();
    let mut providers = Vec::new();
    if mode != "local" {
        for creds in cfg.cloud_creds_all() {
            if let Some(p) = cloud_provider(creds) {
                providers.push(p);
            }
        }
    }
    if mode != "cloud" || providers.is_empty() {
        providers.push(ollama_provider(cfg));
    }
    providers
}

pub struct Router {
    providers: Vec<Provider>,
    http: reqwest::Client,
    first_byte: Duration,
    idle: Duration,
    total: Duration,
    temperature: f32,
    thinking: String,
    max_tokens: u32,
    /// Modelos que rechazaron el parámetro de razonamiento.
    no_thinking_param: Mutex<HashSet<String>>,
}

impl Router {
    pub fn from_config(cfg: &Config) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            providers: build_providers(cfg),
            http,
            first_byte: Duration::from_secs(cfg.llm_timeout_secs.max(10)),
            idle: IDLE_TIMEOUT,
            total: TOTAL_TIMEOUT,
            temperature: cfg.temperature,
            thinking: cfg.nvidia_thinking.clone(),
            max_tokens: cfg.llm_max_tokens,
            no_thinking_param: Mutex::new(HashSet::new()),
        }
    }

    pub fn providers(&self) -> &[Provider] {
        &self.providers
    }

    /// Petición de chat con streaming. Prueba los proveedores en orden; solo pasa
    /// al siguiente si el anterior falló sin haber mostrado texto.
    pub async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
        on_delta: &(dyn Fn(&str) + Send + Sync),
        cancel: &Arc<AtomicBool>,
    ) -> Result<AssistantTurn, LlmError> {
        if self.providers.is_empty() {
            return Err(LlmError::NoProviders);
        }
        let emitted = AtomicBool::new(false);
        let tracked = |d: &str| {
            emitted.store(true, Ordering::Relaxed);
            on_delta(d);
        };
        let mut errors: Vec<String> = Vec::new();
        for provider in &self.providers {
            if cancel.load(Ordering::Relaxed) {
                return Err(LlmError::Cancelled);
            }
            match self
                .try_provider(provider, messages, tools, &tracked, cancel)
                .await
            {
                Ok(turn) => return Ok(turn),
                Err(e @ (LlmError::Cancelled | LlmError::Truncated(_))) => return Err(e),
                Err(e) => {
                    tracing::warn!("Proveedor {} falló: {}", provider.label, e);
                    errors.push(format!("{}: {}", provider.label, e));
                    // Cambiar de proveedor ahora duplicaría el texto ya mostrado.
                    if emitted.load(Ordering::Relaxed) {
                        break;
                    }
                }
            }
        }
        Err(LlmError::Http(errors.join(" | ")))
    }

    /// Envía la petición; reintenta los errores transitorios y, si el servidor no
    /// admite el parámetro de razonamiento, repite sin él.
    async fn send(
        &self,
        provider: &Provider,
        messages: &[ChatMessage],
        tools: &[Value],
        deadline: Instant,
        cancel: &AtomicBool,
    ) -> Result<(reqwest::Response, Instant), LlmError> {
        let key = format!("{}|{}", provider.endpoint, provider.model);
        let mut retries = 0;
        loop {
            let thinking = if lock(&self.no_thinking_param).contains(&key) {
                None
            } else {
                thinking_params(&provider.kind, &provider.model, &self.thinking)
            };
            let sent_thinking = thinking.is_some();
            let body = chat_request_body(
                provider,
                messages,
                tools,
                self.temperature,
                thinking,
                self.max_tokens,
            );
            let mut req = self
                .http
                .post(&provider.endpoint)
                .header("Accept", "text/event-stream")
                .json(&body);
            if let Some(api_key) = &provider.api_key {
                req = req.bearer_auth(api_key);
            }

            let first_byte = (Instant::now() + self.first_byte).min(deadline);
            let resp = guarded(req.send(), first_byte, cancel)
                .await?
                .map_err(|e| LlmError::Http(format!("sin conexión ({e})")))?;
            let status = resp.status();
            if status.is_success() {
                return Ok((resp, first_byte));
            }

            let wait = retry_after(resp.headers())
                .unwrap_or_else(|| Duration::from_secs(1 << retries.min(4)));
            let text = guarded(resp.text(), first_byte, cancel)
                .await?
                .unwrap_or_default();
            let code = status.as_u16();
            if sent_thinking && matches!(code, 400 | 422) {
                let lower = text.to_lowercase();
                if lower.contains("chat_template_kwargs") || lower.contains("enable_thinking") {
                    lock(&self.no_thinking_param).insert(key.clone());
                    continue;
                }
            }
            if matches!(code, 429 | 502 | 503) && retries < MAX_RETRIES && wait <= MAX_RETRY_WAIT {
                retries += 1;
                tracing::warn!("HTTP {code} de {}: reintento {retries}", provider.label);
                guarded(tokio::time::sleep(wait), deadline, cancel).await?;
                continue;
            }
            return Err(LlmError::Http(format!(
                "HTTP {code}: {}",
                truncate_chars(text.trim(), 240)
            )));
        }
    }

    async fn try_provider(
        &self,
        provider: &Provider,
        messages: &[ChatMessage],
        tools: &[Value],
        on_delta: &(dyn Fn(&str) + Send + Sync),
        cancel: &Arc<AtomicBool>,
    ) -> Result<AssistantTurn, LlmError> {
        let deadline = Instant::now() + self.total;
        let (resp, first_byte) = self
            .send(provider, messages, tools, deadline, cancel)
            .await?;

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        // Algunos servidores ignoran `stream` y devuelven JSON completo.
        let full_json =
            content_type.contains("application/json") && !content_type.contains("event-stream");

        let mut accum = SseAccum::default();
        let mut filter = StreamFilter::default();
        let mut shown = Visible::new(on_delta);
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::with_capacity(4096);
        let mut next_limit = first_byte;
        loop {
            let chunk = match guarded(stream.next(), next_limit.min(deadline), cancel).await {
                Ok(Some(Ok(bytes))) => bytes,
                Ok(None) => break,
                // Con `finish_reason` la respuesta ya está completa.
                Err(LlmError::Http(_)) if accum.finish_reason.is_some() => break,
                Ok(Some(Err(_))) if accum.finish_reason.is_some() => break,
                Ok(Some(Err(e))) => {
                    return Err(LlmError::Http(format!("stream interrumpido ({e})")))
                }
                Err(e) => return Err(e),
            };
            next_limit = Instant::now() + self.idle;
            buf.extend_from_slice(&chunk);
            if full_json {
                continue;
            }
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line_bytes);
                if let Some(delta) = accum.feed_line(&line).map_err(LlmError::Http)? {
                    shown.push(&filter.push(&delta));
                }
            }
            if accum.done {
                break;
            }
        }
        if full_json {
            accum = parse_full_response(&String::from_utf8_lossy(&buf))?;
            shown.push(&filter.push(&accum.content));
        } else if !buf.is_empty() && !accum.done {
            // Última línea sin salto de línea.
            let line = String::from_utf8_lossy(&buf);
            if let Some(delta) = accum.feed_line(&line).map_err(LlmError::Http)? {
                shown.push(&filter.push(&delta));
            }
        }
        let cut_call = filter.unterminated_call();
        shown.push(&filter.finish());
        build_turn(provider, tools, accum, cut_call, shown)
    }

    /// Estado de cada proveedor para mostrar en la interfaz.
    pub async fn health(&self) -> Vec<ProviderStatus> {
        let mut out = Vec::new();
        for p in &self.providers {
            let label = match p.kind {
                ProviderKind::Ollama => "Local · Ollama".to_string(),
                ProviderKind::Github => "Nube · GitHub".to_string(),
                ProviderKind::Gemini => "Nube · Gemini".to_string(),
                ProviderKind::Nvidia => "Nube · NVIDIA NIM".to_string(),
            };
            match p.kind {
                ProviderKind::Ollama => {
                    let host = p.endpoint.trim_end_matches("/v1/chat/completions");
                    let url = format!("{host}/api/tags");
                    let res = self
                        .http
                        .get(&url)
                        .timeout(Duration::from_millis(900))
                        .send()
                        .await;
                    match res {
                        Ok(r) if r.status().is_success() => {
                            let v: Value = r.json().await.unwrap_or(Value::Null);
                            let models: Vec<String> = v["models"]
                                .as_array()
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|m| m["name"].as_str().map(|s| s.to_string()))
                                        .collect()
                                })
                                .unwrap_or_default();
                            let has_model = models
                                .iter()
                                .any(|m| m == &p.model || m.starts_with(&format!("{}:", p.model)));
                            out.push(ProviderStatus {
                                label,
                                available: has_model,
                                detail: if has_model {
                                    format!("{} listo", p.model)
                                } else if models.is_empty() {
                                    format!("sin modelos · ejecute: ollama pull {}", p.model)
                                } else {
                                    format!("falta el modelo · ollama pull {}", p.model)
                                },
                            });
                        }
                        _ => out.push(ProviderStatus {
                            label,
                            available: false,
                            detail: "Ollama no responde en localhost:11434".into(),
                        }),
                    }
                }
                ProviderKind::Github | ProviderKind::Gemini | ProviderKind::Nvidia => {
                    let has_key = p.api_key.as_deref().map(|k| !k.is_empty()).unwrap_or(false);
                    out.push(ProviderStatus {
                        label,
                        available: has_key,
                        detail: if has_key {
                            format!("{} · clave configurada", p.model)
                        } else {
                            "sin clave API".into()
                        },
                    });
                }
            }
        }
        out
    }

    /// Texto corto del proveedor preferido (para la barra de estado).
    pub fn summary(&self) -> String {
        match self.providers.first() {
            Some(p) => p.label.clone(),
            None => "Sin proveedor de IA".into(),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Espera a `fut` hasta `limit`; la cancelación del usuario tiene prioridad.
async fn guarded<F: Future>(
    fut: F,
    limit: Instant,
    cancel: &AtomicBool,
) -> Result<F::Output, LlmError> {
    let cancelled = async {
        while !cancel.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    };
    let started = Instant::now();
    tokio::select! {
        biased;
        _ = cancelled => Err(LlmError::Cancelled),
        r = tokio::time::timeout_at(limit, fut) => r.map_err(|_| {
            LlmError::Http(format!(
                "tiempo agotado tras {} s sin respuesta",
                limit.saturating_duration_since(started).as_secs()
            ))
        }),
    }
}

/// `Retry-After` en segundos o como fecha HTTP.
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let secs = (date.timestamp() - chrono::Utc::now().timestamp()).max(0);
    Some(Duration::from_secs(secs as u64))
}

/// Parámetro que controla el razonamiento en NVIDIA NIM (Nemotron 3 y Qwen 3/4).
/// `mode`: "off" lo desactiva, "on" lo activa y cualquier otro valor no envía nada.
/// Sin desactivarlo tardan decenas de segundos en empezar a responder.
pub fn thinking_params(provider: &ProviderKind, model: &str, mode: &str) -> Option<Value> {
    if *provider != ProviderKind::Nvidia {
        return None;
    }
    let model = model.to_ascii_lowercase();
    if !["nemotron-3", "qwen3", "qwen4", "qwen-3", "qwen-4"]
        .iter()
        .any(|m| model.contains(m))
    {
        return None;
    }
    let enable = match mode.trim().to_ascii_lowercase().as_str() {
        "off" => false,
        "on" => true,
        _ => return None,
    };
    Some(json!({ "enable_thinking": enable }))
}

/// Cuerpo de la petición de chat (compatible OpenAI).
fn chat_request_body(
    provider: &Provider,
    messages: &[ChatMessage],
    tools: &[Value],
    temperature: f32,
    thinking: Option<Value>,
    max_tokens: u32,
) -> Value {
    let mut body = json!({
        "model": provider.model,
        "messages": messages_to_json(messages),
        "stream": true,
        "temperature": temperature,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.to_vec());
    }
    if matches!(provider.kind, ProviderKind::Nvidia | ProviderKind::Ollama) {
        body["max_tokens"] = json!(max_tokens);
    }
    if let Some(kwargs) = thinking {
        body["chat_template_kwargs"] = kwargs;
    }
    body
}

/// Texto visible ya entregado; retiene el espacio inicial para no contar como
/// «texto mostrado» unos simples saltos de línea.
struct Visible<'a> {
    on_delta: &'a (dyn Fn(&str) + Send + Sync),
    held: String,
    any: bool,
}

impl<'a> Visible<'a> {
    fn new(on_delta: &'a (dyn Fn(&str) + Send + Sync)) -> Self {
        Self {
            on_delta,
            held: String::new(),
            any: false,
        }
    }

    fn push(&mut self, text: &str) {
        if self.any {
            if !text.is_empty() {
                (self.on_delta)(text);
            }
            return;
        }
        self.held.push_str(text);
        if !self.held.trim().is_empty() {
            self.any = true;
            (self.on_delta)(&std::mem::take(&mut self.held));
        }
    }
}

fn build_turn(
    provider: &Provider,
    tools: &[Value],
    accum: SseAccum,
    cut_call: bool,
    mut shown: Visible<'_>,
) -> Result<AssistantTurn, LlmError> {
    let finish_reason = accum.finish_reason.clone();
    let reasoned = accum.reasoned;
    let (raw, mut calls) = accum.finish();
    let truncated = finish_reason.as_deref() == Some("length");
    let cut = |what: &str| {
        LlmError::Truncated(format!(
            "respuesta de {} cortada por el límite de tokens (finish_reason=length): {what} incompletos; no se ha ejecutado nada",
            provider.label
        ))
    };
    if truncated {
        let bad = calls.iter().find(|c| {
            !matches!(
                serde_json::from_str::<Value>(&c.arguments),
                Ok(Value::Object(_))
            )
        });
        if let Some(c) = bad {
            return Err(cut(&format!("argumentos de «{}»", c.name)));
        }
        if cut_call {
            return Err(cut("llamada a herramienta y argumentos"));
        }
    }

    let known: Vec<String> = tools
        .iter()
        .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
        .collect();
    let (content, mut text_calls) = toolparse::extract_text_tool_calls(&raw, &known);
    if calls.is_empty() {
        // Los parámetros escritos como texto llegan como cadenas: se ajustan al esquema.
        for call in &mut text_calls {
            let schema = tools
                .iter()
                .find(|t| t["function"]["name"] == call.name.as_str())
                .map(|t| &t["function"]["parameters"]);
            if let (Some(schema), Ok(args)) = (schema, toolparse::parse_args(&call.arguments)) {
                if let Ok(args) = toolparse::validate_args(schema, args) {
                    call.arguments = args.to_string();
                }
            }
        }
        calls = text_calls;
    }

    if calls.is_empty() {
        if content.trim().is_empty() {
            return Err(if reasoned || !raw.trim().is_empty() {
                LlmError::Http(format!(
                    "{} solo devolvió razonamiento, sin respuesta{}",
                    provider.label,
                    if truncated {
                        " (límite de tokens agotado)"
                    } else {
                        ""
                    }
                ))
            } else {
                LlmError::Empty(provider.label.clone())
            });
        }
        // Todo quedó oculto pero no era una llamada válida: se muestra tal cual.
        if !shown.any {
            shown.push(&content);
        }
    }
    Ok(AssistantTurn {
        content,
        tool_calls: calls,
        provider: provider.label.clone(),
        finish_reason,
    })
}

fn messages_to_json(messages: &[ChatMessage]) -> Vec<Value> {
    let mut out = Vec::with_capacity(messages.len());
    for m in messages {
        match m.role {
            Role::System => out.push(json!({"role": "system", "content": m.content})),
            Role::User => out.push(json!({"role": "user", "content": m.content})),
            Role::Tool => out.push(json!({
                "role": "tool",
                "tool_call_id": m.tool_call_id.clone().unwrap_or_default(),
                "content": m.content,
            })),
            Role::Assistant => {
                if m.tool_calls.is_empty() {
                    out.push(json!({"role": "assistant", "content": m.content}));
                } else {
                    let calls: Vec<Value> = m
                        .tool_calls
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.id,
                                "type": "function",
                                "function": {"name": c.name, "arguments": history_args(&c.arguments)},
                            })
                        })
                        .collect();
                    let content = if m.content.trim().is_empty() {
                        Value::Null
                    } else {
                        Value::String(m.content.clone())
                    };
                    out.push(json!({"role": "assistant", "content": content, "tool_calls": calls}));
                }
            }
        }
    }
    out
}

/// Un servidor estricto rechaza el historial si los argumentos no son JSON.
fn history_args(raw: &str) -> String {
    if serde_json::from_str::<Value>(raw).is_ok_and(|v| v.is_object()) {
        return raw.to_string();
    }
    toolparse::parse_args(raw)
        .map(|v| v.to_string())
        .unwrap_or_else(|_| "{}".into())
}

/// Acumulador de un stream SSE compatible con OpenAI.
#[derive(Default)]
pub struct SseAccum {
    pub content: String,
    pub finish_reason: Option<String>,
    calls: Vec<CallSlot>,
    reasoned: bool,
    done: bool,
}

struct CallSlot {
    index: Option<u64>,
    server_id: Option<String>,
    call: ToolCall,
}

impl SseAccum {
    pub fn feed_line(&mut self, line: &str) -> Result<Option<String>, String> {
        let line = line.trim();
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(None);
        };
        let data = data.trim();
        if data == "[DONE]" {
            self.done = true;
            return Ok(None);
        }
        if data.is_empty() {
            return Ok(None);
        }
        let value: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        if let Some(err) = value.get("error").filter(|e| !e.is_null()) {
            return Err(err.to_string());
        }
        let Some(choice) = value.get("choices").and_then(|c| c.get(0)) else {
            return Ok(None);
        };
        if let Some(reason) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish_reason = Some(reason.to_string());
        }
        let Some(delta) = choice.get("delta") else {
            return Ok(None);
        };
        self.reasoned |= has_reasoning(delta);
        let mut emitted = None;
        if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
            if !text.is_empty() {
                self.content.push_str(text);
                emitted = Some(text.to_string());
            }
        }
        if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
            for tc in tcs {
                self.feed_call(tc);
            }
        }
        Ok(emitted)
    }

    fn feed_call(&mut self, tc: &Value) {
        let index = tc.get("index").and_then(Value::as_u64);
        let id = tc
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let func = tc.get("function");
        let name = func
            .and_then(|f| f.get("name"))
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let args = func.and_then(|f| f.get("arguments"));

        // Un id distinto con nombre es otra llamada, aunque repita el índice.
        let differs = |s: &CallSlot| {
            name.is_some() && id.is_some() && s.server_id.is_some() && s.server_id.as_deref() != id
        };
        let found = if index.is_some() {
            self.calls
                .iter()
                .rposition(|s| s.index == index)
                .filter(|&i| !differs(&self.calls[i]))
        } else if let Some(i) = id.and_then(|id| {
            self.calls
                .iter()
                .position(|s| s.server_id.as_deref() == Some(id))
        }) {
            Some(i)
        } else {
            // Sin índice: continúa la última salvo que empiece otra.
            self.calls.len().checked_sub(1).filter(|&i| {
                let last = &self.calls[i];
                let complete = serde_json::from_str::<Value>(&last.call.arguments).is_ok();
                !differs(last) && (name.is_none() || (id.is_none() && !complete))
            })
        };
        let i = found.unwrap_or_else(|| {
            self.calls.push(CallSlot {
                index,
                server_id: id.map(str::to_string),
                call: ToolCall {
                    id: toolparse::unique_call_id(id),
                    name: String::new(),
                    arguments: String::new(),
                },
            });
            self.calls.len() - 1
        });
        let entry = &mut self.calls[i].call;
        if let Some(name) = name {
            if entry.name != name {
                entry.name.push_str(name);
            }
        }
        match args {
            Some(Value::String(s)) => entry.arguments.push_str(s),
            Some(o @ Value::Object(_)) => entry.arguments.push_str(&o.to_string()),
            _ => {}
        }
    }

    pub fn finish(self) -> (String, Vec<ToolCall>) {
        let calls = self
            .calls
            .into_iter()
            .map(|s| s.call)
            .filter(|c| !c.name.is_empty())
            .collect();
        (self.content, calls)
    }
}

fn has_reasoning(v: &Value) -> bool {
    ["reasoning_content", "reasoning"].iter().any(|k| {
        v.get(k)
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    })
}

fn parse_full_response(text: &str) -> Result<SseAccum, LlmError> {
    let v: Value =
        serde_json::from_str(text).map_err(|e| LlmError::Http(format!("JSON no válido ({e})")))?;
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        return Err(LlmError::Http(err.to_string()));
    }
    let choice = v.get("choices").and_then(|c| c.get(0));
    let msg = choice
        .and_then(|c| c.get("message"))
        .ok_or_else(|| LlmError::Http("respuesta sin 'choices'".into()))?;
    let mut accum = SseAccum {
        content: msg
            .get("content")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string(),
        finish_reason: choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(Value::as_str)
            .map(str::to_string),
        reasoned: has_reasoning(msg),
        ..Default::default()
    };
    if let Some(arr) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for (i, tc) in arr.iter().enumerate() {
            let mut tc = tc.clone();
            if tc.is_object() {
                tc["index"] = json!(i);
                accum.feed_call(&tc);
            }
        }
    }
    Ok(accum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_tool_call_deltas() {
        let mut acc = SseAccum::default();
        let lines = [
            r#"data: {"choices":[{"delta":{"role":"assistant","content":"Hola"}}]}"#,
            r#"data: {"choices":[{"delta":{"content":" señor"}}]}"#,
            "",
            ": keep-alive",
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_abc","function":{"name":"open_app","arguments":"{\"na"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"me\":\"chrome\"}"}}]}}]}"#,
            "data: [DONE]",
        ];
        let mut streamed = String::new();
        for l in lines {
            if let Some(d) = acc.feed_line(l).unwrap() {
                streamed.push_str(&d);
            }
        }
        assert_eq!(streamed, "Hola señor");
        let (content, calls) = acc.finish();
        assert_eq!(content, "Hola señor");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].id, "call_abc");
        assert_eq!(calls[0].name, "open_app");
        assert_eq!(calls[0].arguments, r#"{"name":"chrome"}"#);
    }

    #[test]
    fn parses_full_json_response() {
        let body = r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"t1","type":"function","function":{"name":"volume","arguments":"{\"action\":\"up\"}"}}]}}]}"#;
        let (content, calls) = parse_full_response(body).unwrap().finish();
        assert!(content.is_empty());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "volume");
    }

    #[test]
    fn serializes_tool_messages() {
        let msgs = vec![
            ChatMessage::user("hola"),
            ChatMessage::assistant(
                "",
                vec![ToolCall {
                    id: "c1".into(),
                    name: "open_app".into(),
                    arguments: "{}".into(),
                }],
            ),
            ChatMessage::tool("c1", "ok"),
        ];
        let j = messages_to_json(&msgs);
        assert_eq!(j[0]["role"], "user");
        assert_eq!(j[1]["tool_calls"][0]["function"]["name"], "open_app");
        assert!(j[1]["content"].is_null());
        assert_eq!(j[2]["tool_call_id"], "c1");
    }

    #[test]
    fn provider_order_respects_mode_and_keys() {
        let mut cfg = Config::default();
        // auto sin claves → solo Ollama
        assert_eq!(build_providers(&cfg).len(), 1);
        assert_eq!(build_providers(&cfg)[0].kind, ProviderKind::Ollama);
        cfg.github_token = "k".into();
        let p = build_providers(&cfg);
        assert_eq!(p[0].kind, ProviderKind::Github);
        assert_eq!(p[1].kind, ProviderKind::Ollama);
        cfg.brain_mode = "local".into();
        assert_eq!(build_providers(&cfg)[0].kind, ProviderKind::Ollama);
        cfg.brain_mode = "cloud".into();
        assert_eq!(build_providers(&cfg).len(), 1);
        assert_eq!(build_providers(&cfg)[0].kind, ProviderKind::Github);
    }

    #[test]
    fn nvidia_provider_uses_nim_endpoint() {
        let mut cfg = Config::default();
        cfg.nvidia_api_key = "nvapi-test".into();
        let p = build_providers(&cfg);
        assert_eq!(p[0].kind, ProviderKind::Nvidia);
        assert_eq!(
            p[0].endpoint,
            "https://integrate.api.nvidia.com/v1/chat/completions"
        );
        assert_eq!(
            p[0].label,
            format!("NVIDIA NIM · {}", crate::config::NVIDIA_DEFAULT_MODEL)
        );
        assert_eq!(p[0].api_key.as_deref(), Some("nvapi-test"));
        assert_eq!(p[1].kind, ProviderKind::Ollama);

        cfg.github_token = "gh".into();
        cfg.cloud_provider = "nvidia".into();
        cfg.brain_mode = "cloud".into();
        let kinds: Vec<ProviderKind> = build_providers(&cfg).into_iter().map(|p| p.kind).collect();
        assert_eq!(kinds, vec![ProviderKind::Nvidia, ProviderKind::Github]);
    }

    #[test]
    fn nvidia_nemotron_and_qwen_disable_thinking() {
        let mut cfg = Config::default();
        cfg.nvidia_api_key = "nvapi-test".into();
        for model in [
            crate::config::NVIDIA_DEFAULT_MODEL,
            "qwen/qwen4-35b-a3b",
            "qwen/qwen3.5-122b",
        ] {
            cfg.nvidia_model = model.into();
            let p = build_providers(&cfg);
            let t = thinking_params(&p[0].kind, &p[0].model, "off");
            let body = chat_request_body(&p[0], &[], &[], 0.4, t, 4096);
            assert_eq!(
                body["chat_template_kwargs"]["enable_thinking"],
                json!(false),
                "{model}"
            );
            assert_eq!(body["max_tokens"], 4096);
        }
        let nim = ProviderKind::Nvidia;
        assert!(thinking_params(&nim, "meta/llama-3.3-70b-instruct", "off").is_none());
        assert!(thinking_params(&nim, "qwen/qwen4-35b-a3b", "auto").is_none());
        assert_eq!(
            thinking_params(&nim, "qwen/qwen4-35b-a3b", "on").unwrap()["enable_thinking"],
            true
        );
        assert!(thinking_params(&ProviderKind::Github, "qwen4", "off").is_none());
    }

    // ── Servidor HTTP simulado ──

    struct Reply {
        status: &'static str,
        headers: &'static str,
        /// (espera en ms antes de enviar, datos)
        chunks: Vec<(u64, String)>,
        hold_ms: u64,
    }

    fn reply(status: &'static str, headers: &'static str, body: &str) -> Reply {
        Reply {
            status,
            headers,
            chunks: vec![(0, body.to_string())],
            hold_ms: 0,
        }
    }

    fn sse(events: &[Value]) -> Reply {
        let mut body: String = events.iter().map(|e| format!("data: {e}\n\n")).collect();
        body.push_str("data: [DONE]\n\n");
        reply("200 OK", "Content-Type: text/event-stream\r\n", &body)
    }

    fn delta(d: Value) -> Value {
        json!({"choices":[{"delta": d}]})
    }

    fn finish(reason: &str) -> Value {
        json!({"choices":[{"delta":{},"finish_reason":reason}]})
    }

    /// Atiende una respuesta por conexión y anota los cuerpos recibidos.
    fn mock(replies: Vec<Reply>) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!(
            "http://{}/v1/chat/completions",
            listener.local_addr().unwrap()
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for r in replies {
                let Ok((mut sock, _)) = listener.accept() else {
                    return;
                };
                let mut reader = BufReader::new(sock.try_clone().unwrap());
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                log.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).into_owned());
                std::thread::spawn(move || {
                    let head = format!(
                        "HTTP/1.1 {}\r\n{}Connection: close\r\n\r\n",
                        r.status, r.headers
                    );
                    let mut head = Some(head);
                    for (wait, data) in r.chunks {
                        std::thread::sleep(Duration::from_millis(wait));
                        let data = head.take().unwrap_or_default() + &data;
                        if sock.write_all(data.as_bytes()).is_err() {
                            return;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(r.hold_ms));
                });
            }
        });
        (url, seen)
    }

    fn router(urls: &[&str]) -> Router {
        let mut r = Router::from_config(&Config::default());
        r.http = reqwest::Client::builder().no_proxy().build().unwrap();
        r.providers = urls
            .iter()
            .enumerate()
            .map(|(i, url)| Provider {
                kind: ProviderKind::Nvidia,
                label: format!("mock{i}"),
                endpoint: url.to_string(),
                model: "qwen/qwen4-35b-a3b".into(),
                api_key: Some("k".into()),
            })
            .collect();
        r
    }

    fn tools() -> Vec<Value> {
        vec![
            json!({"type":"function","function":{"name":"volume","parameters":{
            "type":"object","properties":{"level":{"type":"integer"}},"required":["level"]}}}),
        ]
    }

    async fn run(
        r: &Router,
        cancel: &Arc<AtomicBool>,
    ) -> (Result<AssistantTurn, LlmError>, String) {
        let out = Mutex::new(String::new());
        let on = |d: &str| out.lock().unwrap().push_str(d);
        let res = r
            .chat_stream(&[ChatMessage::user("hola")], &tools(), &on, cancel)
            .await;
        (res, out.into_inner().unwrap())
    }

    fn flag() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    #[tokio::test]
    async fn retries_without_rejected_thinking_param_and_remembers() {
        let ok = || sse(&[delta(json!({"content":"Hola"})), finish("stop")]);
        let (url, seen) = mock(vec![
            reply(
                "400 Bad Request",
                "",
                r#"{"error":"chat_template_kwargs not supported"}"#,
            ),
            ok(),
            ok(),
        ]);
        let r = router(&[&url]);
        for _ in 0..2 {
            let turn = run(&r, &flag()).await.0.unwrap();
            assert_eq!(turn.finish_reason.as_deref(), Some("stop"));
        }
        let seen = seen.lock().unwrap();
        assert!(seen[0].contains("enable_thinking"));
        assert!(!seen[1].contains("enable_thinking") && !seen[2].contains("enable_thinking"));
    }

    #[tokio::test]
    async fn retries_429_honoring_retry_after() {
        let (url, seen) = mock(vec![
            reply("429 Too Many Requests", "Retry-After: 0\r\n", ""),
            reply("503 Service Unavailable", "Retry-After: 0\r\n", ""),
            sse(&[delta(json!({"content":"ya"}))]),
        ]);
        assert_eq!(run(&router(&[&url]), &flag()).await.1, "ya");
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn no_failover_after_text_but_yes_before() {
        let partial = format!("data: {}\n\n", delta(json!({"content":"Hola"})));
        let mut broken = reply("200 OK", "Content-Type: text/event-stream\r\n", &partial);
        broken.hold_ms = 3000;
        let (a, _) = mock(vec![broken]);
        let (b, seen_b) = mock(vec![sse(&[delta(json!({"content":"otro"}))])]);
        let mut r = router(&[&a, &b]);
        r.idle = Duration::from_millis(200);
        let (res, out) = run(&r, &flag()).await;
        assert!(res.is_err());
        assert_eq!(out, "Hola");
        assert!(seen_b.lock().unwrap().is_empty());

        // Silencio antes del primer byte: se pasa al siguiente.
        let mut mute = reply("200 OK", "", "");
        mute.chunks = vec![(3000, String::new())];
        let (a, _) = mock(vec![mute]);
        let mut r = router(&[&a, &b]);
        r.first_byte = Duration::from_millis(200);
        assert_eq!(run(&r, &flag()).await.1, "otro");
    }

    #[tokio::test]
    async fn cancel_wins_quickly() {
        // Antes de las cabeceras, a mitad del stream y esperando un Retry-After.
        let mut mute = reply("200 OK", "", "");
        mute.chunks = vec![(5000, String::new())];
        let mut half = reply("200 OK", "Content-Type: text/event-stream\r\n", "");
        half.hold_ms = 5000;
        let busy = reply("429 Too Many Requests", "Retry-After: 20\r\n", "");
        for r in [mute, half, busy] {
            let (url, _) = mock(vec![r]);
            let cancel = flag();
            let c2 = cancel.clone();
            let t = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                c2.store(true, Ordering::Relaxed);
                std::time::Instant::now()
            });
            let (res, _) = run(&router(&[&url]), &cancel).await;
            let after = t.join().unwrap().elapsed();
            assert!(matches!(res, Err(LlmError::Cancelled)));
            assert!(after < Duration::from_millis(150), "{after:?}");
        }
    }

    #[tokio::test]
    async fn truncated_arguments_are_a_clear_error() {
        let (url, _) = mock(vec![sse(&[
            delta(
                json!({"tool_calls":[{"index":0,"id":"a","function":{"name":"volume","arguments":"{\"lev"}}]}),
            ),
            finish("length"),
        ])]);
        let err = run(&router(&[&url]), &flag()).await.0.unwrap_err();
        assert!(matches!(err, LlmError::Truncated(_)), "{err}");
        assert!(err.to_string().contains("volume"));
    }

    #[tokio::test]
    async fn reasoning_only_is_an_error_not_a_panic() {
        let (url, _) = mock(vec![sse(&[
            delta(json!({"reasoning_content":"mmm"})),
            finish("length"),
        ])]);
        let err = run(&router(&[&url]), &flag()).await.0.unwrap_err();
        assert!(err.to_string().contains("razonamiento"), "{err}");
    }

    #[tokio::test]
    async fn textual_calls_are_hidden_and_typed() {
        let (url, _) = mock(vec![sse(&[
            delta(json!({"content":"<think>a ver</th"})),
            delta(json!({"content":"ink>Voy.<tool_"})),
            delta(
                json!({"content":"call><function=volume><parameter=level>30</parameter></function></tool_call>"}),
            ),
            finish("stop"),
        ])]);
        let (res, out) = run(&router(&[&url]), &flag()).await;
        let turn = res.unwrap();
        assert_eq!(out, "Voy.");
        assert_eq!(turn.content, "Voy.");
        assert_eq!(turn.tool_calls[0].arguments, r#"{"level":30}"#);
    }

    #[test]
    fn deltas_without_index_do_not_merge() {
        let mut acc = SseAccum::default();
        for tc in [
            json!({"id":"x1","function":{"name":"open_app","arguments":"{\"name\":"}}),
            json!({"function":{"arguments":"\"a\"}"}}),
            json!({"id":"x2","function":{"name":"volume","arguments":"{}"}}),
            json!({"function":{"name":"volume","arguments":"{\"level\":1}"}}),
        ] {
            acc.feed_line(&format!("data: {}", delta(json!({"tool_calls":[tc]}))))
                .unwrap();
        }
        let (_, calls) = acc.finish();
        let args: Vec<&str> = calls.iter().map(|c| c.arguments.as_str()).collect();
        assert_eq!(args, [r#"{"name":"a"}"#, "{}", r#"{"level":1}"#]);
    }
}
