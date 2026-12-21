//! Cliente LLM unificado (API compatible con OpenAI) con streaming,
//! llamadas a herramientas y conmutación automática entre proveedores.
//!
//! Proveedores soportados:
//! - Ollama local   → `{host}/v1/chat/completions`
//! - GitHub Models  → `https://models.inference.ai.azure.com/chat/completions`
//! - Google Gemini  → `https://generativelanguage.googleapis.com/v1beta/openai/chat/completions`
//! - NVIDIA NIM     → `https://integrate.api.nvidia.com/v1/chat/completions` (clave `nvapi-...`)

use crate::config::{CloudCreds, Config};
use crate::events::ProviderStatus;
use crate::text::truncate_chars;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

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
        Self { role: Role::System, content: content.into(), tool_calls: vec![], tool_call_id: None }
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self { role: Role::User, content: content.into(), tool_calls: vec![], tool_call_id: None }
    }
    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self { role: Role::Assistant, content: content.into(), tool_calls, tool_call_id: None }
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
    timeout_secs: u64,
    temperature: f32,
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
            timeout_secs: cfg.llm_timeout_secs.max(10),
            temperature: cfg.temperature,
        }
    }

    pub fn providers(&self) -> &[Provider] {
        &self.providers
    }

    /// Petición de chat con streaming. Prueba los proveedores en orden hasta que
    /// uno responda; si el primero falla antes de producir texto, pasa al siguiente.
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
        let mut errors: Vec<String> = Vec::new();
        for provider in &self.providers {
            if cancel.load(Ordering::Relaxed) {
                return Err(LlmError::Cancelled);
            }
            match self.try_provider(provider, messages, tools, on_delta, cancel).await {
                Ok(turn) => return Ok(turn),
                Err(LlmError::Cancelled) => return Err(LlmError::Cancelled),
                Err(e) => {
                    tracing::warn!("Proveedor {} falló: {}", provider.label, e);
                    errors.push(format!("{}: {}", provider.label, e));
                }
            }
        }
        Err(LlmError::Http(errors.join(" | ")))
    }

    async fn try_provider(
        &self,
        provider: &Provider,
        messages: &[ChatMessage],
        tools: &[Value],
        on_delta: &(dyn Fn(&str) + Send + Sync),
        cancel: &Arc<AtomicBool>,
    ) -> Result<AssistantTurn, LlmError> {
        let body = chat_request_body(provider, messages, tools, self.temperature);

        let mut req = self
            .http
            .post(&provider.endpoint)
            .timeout(Duration::from_secs(self.timeout_secs))
            .header("Accept", "text/event-stream")
            .json(&body);
        if let Some(key) = &provider.api_key {
            req = req.bearer_auth(key);
        }

        let resp = req.send().await.map_err(|e| {
            if e.is_timeout() {
                LlmError::Http(format!("tiempo agotado tras {} s", self.timeout_secs))
            } else {
                LlmError::Http(format!("sin conexión ({e})"))
            }
        })?;

        let status = resp.status();
        if !status.is_success() {
            let text = resp.text().await.unwrap_or_default();
            return Err(LlmError::Http(format!(
                "HTTP {}: {}",
                status.as_u16(),
                truncate_chars(text.trim(), 240)
            )));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();

        // Algunos servidores ignoran `stream` y devuelven JSON completo.
        if content_type.contains("application/json") && !content_type.contains("event-stream") {
            let text = resp
                .text()
                .await
                .map_err(|e| LlmError::Http(format!("lectura fallida ({e})")))?;
            let (content, calls) = parse_full_response(&text)?;
            if !content.is_empty() {
                on_delta(&content);
            }
            if content.is_empty() && calls.is_empty() {
                return Err(LlmError::Empty(provider.label.clone()));
            }
            return Ok(AssistantTurn {
                content,
                tool_calls: calls,
                provider: provider.label.clone(),
            });
        }

        // ── Streaming SSE ──
        let mut accum = SseAccum::default();
        let mut stream = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::with_capacity(4096);
        while let Some(chunk) = stream.next().await {
            if cancel.load(Ordering::Relaxed) {
                return Err(LlmError::Cancelled);
            }
            let bytes = chunk.map_err(|e| {
                if e.is_timeout() {
                    LlmError::Http(format!("tiempo agotado tras {} s", self.timeout_secs))
                } else {
                    LlmError::Http(format!("stream interrumpido ({e})"))
                }
            })?;
            buf.extend_from_slice(&bytes);
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&line_bytes);
                match accum.feed_line(&line) {
                    Ok(Some(delta)) => on_delta(&delta),
                    Ok(None) => {}
                    Err(e) => {
                        // Si ya hay contenido, se ignora el error final; si no, se propaga.
                        if accum.content.is_empty() && accum.calls.is_empty() {
                            return Err(LlmError::Http(e));
                        }
                    }
                }
            }
        }
        // Procesar posible última línea sin salto de línea
        if !buf.is_empty() {
            let line = String::from_utf8_lossy(&buf);
            if let Ok(Some(delta)) = accum.feed_line(&line) {
                on_delta(&delta);
            }
        }

        let (content, calls) = accum.finish();
        if content.is_empty() && calls.is_empty() {
            return Err(LlmError::Empty(provider.label.clone()));
        }
        Ok(AssistantTurn {
            content,
            tool_calls: calls,
            provider: provider.label.clone(),
        })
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
                            let has_model = models.iter().any(|m| {
                                m == &p.model || m.starts_with(&format!("{}:", p.model))
                            });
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

/// Cuerpo de la petición de chat (compatible OpenAI). En NVIDIA NIM con
/// modelos Nemotron 3 desactiva el modo razonamiento: si no, tardan decenas
/// de segundos en empezar a responder y agotan el tiempo de espera.
fn chat_request_body(
    provider: &Provider,
    messages: &[ChatMessage],
    tools: &[Value],
    temperature: f32,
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
    if provider.kind == ProviderKind::Nvidia
        && provider.model.to_ascii_lowercase().contains("nemotron-3")
    {
        body["chat_template_kwargs"] = json!({ "enable_thinking": false });
    }
    body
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
                                "function": {"name": c.name, "arguments": c.arguments},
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

/// Acumulador de un stream SSE compatible con OpenAI.
#[derive(Default)]
pub struct SseAccum {
    pub content: String,
    calls: BTreeMap<usize, ToolCall>,
    next_id: u64,
}

impl SseAccum {
    pub fn feed_line(&mut self, line: &str) -> Result<Option<String>, String> {
        let line = line.trim();
        let Some(data) = line.strip_prefix("data:") else {
            return Ok(None);
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            return Ok(None);
        }
        let value: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(_) => return Ok(None),
        };
        if let Some(err) = value.get("error") {
            return Err(err.to_string());
        }
        let Some(delta) = value
            .get("choices")
            .and_then(|c| c.get(0))
            .and_then(|c| c.get("delta"))
        else {
            return Ok(None);
        };
        let mut emitted = None;
        if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
            if !text.is_empty() {
                self.content.push_str(text);
                emitted = Some(text.to_string());
            }
        }
        if let Some(tcs) = delta.get("tool_calls").and_then(|t| t.as_array()) {
            for tc in tcs {
                let idx = tc.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize;
                let next_id = &mut self.next_id;
                let entry = self.calls.entry(idx).or_insert_with(|| ToolCall {
                    id: {
                        let id = format!("call_{}", *next_id);
                        *next_id += 1;
                        id
                    },
                    name: String::new(),
                    arguments: String::new(),
                });
                if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                    if !id.is_empty() {
                        entry.id = id.to_string();
                    }
                }
                if let Some(func) = tc.get("function") {
                    if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                        if !name.is_empty() && entry.name != name {
                            entry.name.push_str(name);
                        }
                    }
                    if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                        entry.arguments.push_str(args);
                    }
                }
            }
        }
        Ok(emitted)
    }

    pub fn finish(self) -> (String, Vec<ToolCall>) {
        let calls = self
            .calls
            .into_values()
            .filter(|c| !c.name.is_empty())
            .collect();
        (self.content, calls)
    }
}

fn parse_full_response(text: &str) -> Result<(String, Vec<ToolCall>), LlmError> {
    let v: Value = serde_json::from_str(text)
        .map_err(|e| LlmError::Http(format!("JSON no válido ({e})")))?;
    if let Some(err) = v.get("error") {
        return Err(LlmError::Http(err.to_string()));
    }
    let msg = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .ok_or_else(|| LlmError::Http("respuesta sin 'choices'".into()))?;
    let content = msg
        .get("content")
        .and_then(|c| c.as_str())
        .unwrap_or("")
        .to_string();
    let mut calls = Vec::new();
    if let Some(arr) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for (i, tc) in arr.iter().enumerate() {
            let id = tc
                .get("id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("call_{i}"));
            let func = tc.get("function");
            let name = func
                .and_then(|f| f.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let arguments = match func.and_then(|f| f.get("arguments")) {
                Some(Value::String(s)) => s.clone(),
                Some(other) => other.to_string(),
                None => "{}".to_string(),
            };
            if !name.is_empty() {
                calls.push(ToolCall { id, name, arguments });
            }
        }
    }
    Ok((content, calls))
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
        let (content, calls) = parse_full_response(body).unwrap();
        assert!(content.is_empty());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "volume");
    }

    #[test]
    fn serializes_tool_messages() {
        let msgs = vec![
            ChatMessage::user("hola"),
            ChatMessage::assistant("", vec![ToolCall { id: "c1".into(), name: "open_app".into(), arguments: "{}".into() }]),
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
    fn nvidia_nemotron_disables_thinking_but_other_models_do_not() {
        let mut cfg = Config::default();
        cfg.nvidia_api_key = "nvapi-test".into();
        assert!(cfg.nvidia_model.contains("nemotron-3.5-lightning"));
        let p = build_providers(&cfg);
        let body = chat_request_body(&p[0], &[], &[], 0.4);
        assert_eq!(body["stream"], true);
        assert_eq!(
            body["chat_template_kwargs"]["enable_thinking"],
            serde_json::json!(false)
        );
        // Un modelo de NIM sin modo razonamiento no recibe el parámetro extra.
        cfg.nvidia_model = "qwen/qwen4-35b-a3b".into();
        let p = build_providers(&cfg);
        let body = chat_request_body(&p[0], &[], &[], 0.4);
        assert!(body.get("chat_template_kwargs").is_none());
        // Tampoco los proveedores que no son NVIDIA NIM.
        cfg.github_token = "gh".into();
        cfg.cloud_provider = "github".into();
        let p = build_providers(&cfg);
        let body = chat_request_body(&p[0], &[], &[], 0.4);
        assert!(body.get("chat_template_kwargs").is_none());
    }
}
