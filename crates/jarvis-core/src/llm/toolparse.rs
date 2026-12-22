//! Lectura tolerante de la salida del modelo: llamadas a herramientas escritas
//! como texto, argumentos JSON imperfectos y bloques ocultos (`<think>`,
//! `<tool_call>`) en el stream.
//!
//! Regla de seguridad: aquí solo debe entrar texto generado por el propio modelo,
//! nunca resultados de herramientas, páginas web ni mensajes del usuario.

use super::ToolCall;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const THINK_OPEN: &str = "<think>";
const THINK_CLOSE: &str = "</think>";
const CALL_OPEN: &str = "<tool_call>";
const CALL_CLOSE: &str = "</tool_call>";
const FUNC_OPEN: &str = "<function=";
const FUNC_CLOSE: &str = "</function>";
const FENCE: &str = "```";

/// Identificador de llamada único en todo el proceso. Respeta el del servidor si
/// no se ha usado antes (algunos repiten `call_0` en cada turno).
pub(crate) fn unique_call_id(server: Option<&str>) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let mut seen = SEEN
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(id) = server.filter(|s| !s.is_empty()) {
        if seen.insert(id.to_string()) {
            return id.to_string();
        }
    }
    loop {
        let id = format!("call_j{}", NEXT.fetch_add(1, Ordering::Relaxed));
        if seen.insert(id.clone()) {
            return id;
        }
    }
}

// ── Bloques ocultos ──

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Block {
    Think,
    Call,
    Func,
}

impl Block {
    fn open(self) -> &'static str {
        match self {
            Block::Think => THINK_OPEN,
            Block::Call => CALL_OPEN,
            Block::Func => FUNC_OPEN,
        }
    }
    fn close(self) -> &'static str {
        match self {
            Block::Think => THINK_CLOSE,
            Block::Call => CALL_CLOSE,
            Block::Func => FUNC_CLOSE,
        }
    }
}

/// Filtro incremental: deja pasar el texto visible y oculta el razonamiento y las
/// llamadas a herramientas, aunque las etiquetas lleguen partidas. Lo que va
/// dentro de código (``` o `etiqueta`) se muestra y no se considera llamada.
#[derive(Default)]
pub struct StreamFilter {
    pending: String,
    hidden: Option<Block>,
    in_fence: bool,
    last: Option<char>,
}

impl StreamFilter {
    pub fn push(&mut self, chunk: &str) -> String {
        self.pending.push_str(chunk);
        let mut out = String::new();
        loop {
            if let Some(block) = self.hidden {
                match self.pending.find(block.close()) {
                    Some(pos) => {
                        self.pending.drain(..pos + block.close().len());
                        self.hidden = None;
                    }
                    None => {
                        // Solo hace falta conservar un posible cierre a medias.
                        let keep = partial_suffix(&self.pending, &[block.close()]);
                        self.pending.drain(..self.pending.len() - keep);
                        break;
                    }
                }
                continue;
            }
            match next_tag(&self.pending, self.last, self.in_fence) {
                Some((pos, tag)) => {
                    let visible: String = self.pending.drain(..pos).collect();
                    self.emit(&mut out, &visible);
                    match tag {
                        Some(block) => {
                            self.pending.drain(..block.open().len());
                            self.hidden = Some(block);
                        }
                        None => {
                            let fence: String = self.pending.drain(..FENCE.len()).collect();
                            self.emit(&mut out, &fence);
                            self.in_fence = !self.in_fence;
                        }
                    }
                }
                None => {
                    let tags: &[&str] = if self.in_fence {
                        &[FENCE]
                    } else {
                        &[THINK_OPEN, CALL_OPEN, FUNC_OPEN, FENCE]
                    };
                    let keep = partial_suffix(&self.pending, tags);
                    let visible: String =
                        self.pending.drain(..self.pending.len() - keep).collect();
                    self.emit(&mut out, &visible);
                    break;
                }
            }
        }
        out
    }

    /// Texto retenido al terminar el stream.
    pub fn finish(&mut self) -> String {
        let rest = std::mem::take(&mut self.pending);
        if self.hidden.is_some() {
            String::new()
        } else {
            rest
        }
    }

    /// ¿Se quedó a medias una llamada a herramienta?
    pub(crate) fn unterminated_call(&self) -> bool {
        matches!(self.hidden, Some(Block::Call | Block::Func))
    }

    fn emit(&mut self, out: &mut String, text: &str) {
        if let Some(c) = text.chars().last() {
            self.last = Some(c);
        }
        out.push_str(text);
    }
}

/// Primera etiqueta completa: `Some(bloque)` abre un bloque oculto y `None` es
/// una valla de código.
fn next_tag(s: &str, last: Option<char>, in_fence: bool) -> Option<(usize, Option<Block>)> {
    for (i, c) in s.char_indices() {
        let rest = &s[i..];
        if c == '`' && rest.starts_with(FENCE) {
            return Some((i, None));
        }
        if c != '<' || in_fence {
            continue;
        }
        let prev = s[..i].chars().last().or(last);
        if prev == Some('`') {
            continue;
        }
        for block in [Block::Think, Block::Call, Block::Func] {
            if rest.starts_with(block.open()) {
                return Some((i, Some(block)));
            }
        }
    }
    None
}

/// Longitud del final de `s` que podría ser el principio de alguna etiqueta.
fn partial_suffix(s: &str, tags: &[&str]) -> usize {
    tags.iter()
        .filter_map(|t| {
            (1..t.len())
                .rev()
                .find(|&n| s.as_bytes().ends_with(&t.as_bytes()[..n]))
        })
        .max()
        .unwrap_or(0)
}

// ── Llamadas escritas como texto ──

/// Extrae `<tool_call>{json}</tool_call>` y `<function=n><parameter=k>v</parameter></function>`
/// del texto del modelo. Solo se aceptan herramientas de `known`; lo demás se
/// deja como está. Los bloques `<think>` se eliminan.
pub fn extract_text_tool_calls(content: &str, known: &[String]) -> (String, Vec<ToolCall>) {
    // Plantillas que abren <think> en el prompt: la salida solo trae el cierre.
    let content = match content.find(THINK_CLOSE) {
        Some(end) if !content[..end].contains(THINK_OPEN) => &content[end + THINK_CLOSE.len()..],
        _ => content,
    };
    let mut rest = content;
    let mut clean = String::new();
    let mut calls = Vec::new();
    let mut in_fence = false;
    let mut removed = false;
    while let Some((pos, tag)) = next_tag(rest, clean.chars().last(), in_fence) {
        clean.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let Some(block) = tag else {
            clean.push_str(FENCE);
            rest = &rest[FENCE.len()..];
            in_fence = !in_fence;
            continue;
        };
        let after = &rest[block.open().len()..];
        let (inner, len, closed) = match after.find(block.close()) {
            Some(end) => (
                &after[..end],
                block.open().len() + end + block.close().len(),
                true,
            ),
            None => (after, rest.len(), false),
        };
        let found = match block {
            Block::Think => Some(Vec::new()),
            // Sin cierre solo vale si el JSON está completo (parse_args no cierra llaves).
            Block::Call => parse_call_block(inner, known),
            Block::Func if closed => parse_function_blocks(&rest[..len], known),
            Block::Func => None,
        };
        match found {
            Some(mut c) => {
                calls.append(&mut c);
                removed = true;
            }
            None => clean.push_str(&rest[..len]),
        }
        rest = &rest[len..];
    }
    clean.push_str(rest);
    if removed {
        clean = clean.trim().to_string();
    }
    (clean, calls)
}

fn parse_call_block(inner: &str, known: &[String]) -> Option<Vec<ToolCall>> {
    let inner = inner.trim();
    if inner.starts_with(FUNC_OPEN) {
        return parse_function_blocks(inner, known);
    }
    let v = parse_args(inner).ok()?;
    let name = v.get("name")?.as_str()?;
    if !known.iter().any(|k| k == name) {
        return None;
    }
    let args = match v.get("arguments").or_else(|| v.get("parameters")) {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(Value::String(s)) => parse_args(s).ok()?,
        Some(o @ Value::Object(_)) => o.clone(),
        Some(_) => return None,
    };
    Some(vec![new_call(name, args)])
}

/// Uno o varios `<function=…>…</function>` seguidos, todos completos.
fn parse_function_blocks(text: &str, known: &[String]) -> Option<Vec<ToolCall>> {
    let mut rest = text.trim();
    let mut calls = Vec::new();
    while !rest.is_empty() {
        let after = rest.strip_prefix(FUNC_OPEN)?;
        let (name, after) = after.split_once('>')?;
        let name = name.trim();
        if !known.iter().any(|k| k == name) {
            return None;
        }
        let mut body = after.trim_start();
        let mut args = Map::new();
        while let Some(p) = body.strip_prefix("<parameter=") {
            let (key, p) = p.split_once('>')?;
            let (value, p) = p.split_once("</parameter>")?;
            let value = value.strip_prefix('\n').unwrap_or(value);
            let value = value.strip_suffix('\n').unwrap_or(value);
            args.insert(key.trim().to_string(), Value::String(value.to_string()));
            body = p.trim_start();
        }
        rest = body.strip_prefix(FUNC_CLOSE)?.trim_start();
        calls.push(new_call(name, Value::Object(args)));
    }
    (!calls.is_empty()).then_some(calls)
}

fn new_call(name: &str, args: Value) -> ToolCall {
    ToolCall {
        id: unique_call_id(None),
        name: name.to_string(),
        arguments: args.to_string(),
    }
}

// ── Argumentos ──

/// Convierte los argumentos de una llamada en un objeto JSON. Repara comillas
/// simples, claves sin comillas, comas sobrantes, `True/False/None`, barras de
/// rutas de Windows y JSON codificado dos veces. Nunca completa un JSON cortado:
/// ejecutar una orden a medias es peor que fallar.
pub fn parse_args(raw: &str) -> Result<Value, String> {
    let mut text = strip_fence(raw.trim()).to_string();
    for _ in 0..3 {
        if text.is_empty() {
            return Ok(Value::Object(Map::new()));
        }
        let value = serde_json::from_str::<Value>(&text).or_else(|e| {
            serde_json::from_str::<Value>(&repair(&text))
                .map_err(|_| format!("JSON no válido o incompleto ({e})"))
        })?;
        match value {
            Value::Object(_) => return Ok(value),
            Value::Null => return Ok(Value::Object(Map::new())),
            Value::String(s) => text = s.trim().to_string(),
            _ => return Err("los argumentos deben ser un objeto JSON".into()),
        }
    }
    Err("los argumentos deben ser un objeto JSON".into())
}

fn strip_fence(s: &str) -> &str {
    let Some(s2) = s.strip_prefix(FENCE).and_then(|x| x.strip_suffix(FENCE)) else {
        return s;
    };
    s2.strip_prefix("json").unwrap_or(s2).trim()
}

fn repair(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            // Cadena: localizar el cierre.
            let mut j = i + 1;
            while j < chars.len() && chars[j] != c {
                j += if chars[j] == '\\' { 2 } else { 1 };
            }
            if j >= chars.len() {
                out.extend(&chars[i..]); // sin cerrar: queda inválido
                break;
            }
            push_string(&mut out, &chars[i + 1..j]);
            i = j + 1;
        } else if c == ',' {
            let next = chars[i + 1..].iter().find(|c| !c.is_whitespace());
            if !matches!(next, Some('}') | Some(']')) {
                out.push(c);
            }
            i += 1;
        } else if c.is_alphabetic() || c == '_' {
            let mut j = i;
            while j < chars.len() && (chars[j].is_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let word: String = chars[i..j].iter().collect();
            let is_key = chars[j..].iter().find(|c| !c.is_whitespace()) == Some(&':');
            match word.as_str() {
                _ if is_key => {
                    out.push('"');
                    out.push_str(&word);
                    out.push('"');
                }
                "True" => out.push_str("true"),
                "False" => out.push_str("false"),
                "None" => out.push_str("null"),
                _ => out.push_str(&word),
            }
            i = j;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

fn push_string(out: &mut String, body: &[char]) {
    // Un escape imposible delata una ruta sin escapar: se tratan todas las barras como literales.
    let mut raw_path = false;
    let mut i = 0;
    while i < body.len() {
        if body[i] == '\\' {
            raw_path |= !matches!(
                body.get(i + 1),
                Some('"' | '\'' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't' | 'u')
            );
            i += 1;
        }
        i += 1;
    }
    out.push('"');
    let mut i = 0;
    while i < body.len() {
        match body[i] {
            '\\' => match body.get(i + 1) {
                Some('\'') => {
                    out.push('\'');
                    i += 1;
                }
                Some(&n @ ('"' | '\\')) => {
                    out.push('\\');
                    out.push(n);
                    i += 1;
                }
                _ if raw_path => out.push_str("\\\\"),
                _ => out.push('\\'),
            },
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
        i += 1;
    }
    out.push('"');
}

/// Comprueba los argumentos contra el esquema `parameters` de la herramienta y
/// convierte tipos cuando no hay ambigüedad ("5" → 5, "true" → true).
pub fn validate_args(schema: &Value, args: Value) -> Result<Value, String> {
    let Value::Object(mut map) = args else {
        return Err("los argumentos deben ser un objeto JSON".into());
    };
    map.retain(|_, v| !v.is_null());
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !map.contains_key(key) {
                return Err(format!("falta el parámetro obligatorio '{key}'"));
            }
        }
    }
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        for (key, value) in map.iter_mut() {
            let Some(spec) = props.get(key) else { continue };
            if let Some(ty) = spec.get("type").and_then(Value::as_str) {
                *value = coerce(ty, value.take())
                    .map_err(|v| format!("el parámetro '{key}' debe ser {ty}, no {v}"))?;
            }
            if let Some(options) = spec.get("enum").and_then(Value::as_array) {
                if !options.contains(value) {
                    let found = value.as_str().and_then(|s| {
                        options.iter().find(|o| {
                            o.as_str()
                                .is_some_and(|o| o.eq_ignore_ascii_case(s.trim()))
                        })
                    });
                    match found {
                        Some(o) => *value = o.clone(),
                        None => {
                            return Err(format!(
                                "valor no admitido en '{key}': {value}. Opciones: {}",
                                Value::Array(options.clone())
                            ))
                        }
                    }
                }
            }
        }
    }
    Ok(Value::Object(map))
}

/// Devuelve el valor original en `Err` si no se puede convertir.
fn coerce(ty: &str, v: Value) -> Result<Value, Value> {
    let parsed = v
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok());
    match ty {
        "string" => match v {
            Value::String(_) => Ok(v),
            Value::Number(_) | Value::Bool(_) => Ok(Value::String(v.to_string())),
            _ => Err(v),
        },
        "integer" => {
            let n = parsed.as_ref().unwrap_or(&v);
            if n.is_i64() || n.is_u64() {
                return Ok(n.clone());
            }
            match n.as_f64() {
                Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => Ok(Value::from(f as i64)),
                _ => Err(v),
            }
        }
        "number" => match parsed.as_ref().unwrap_or(&v) {
            n @ Value::Number(_) => Ok(n.clone()),
            _ => Err(v),
        },
        "boolean" => match &v {
            Value::Bool(_) => Ok(v),
            Value::String(s) if s.trim().eq_ignore_ascii_case("true") => Ok(Value::Bool(true)),
            Value::String(s) if s.trim().eq_ignore_ascii_case("false") => Ok(Value::Bool(false)),
            _ => Err(v),
        },
        "array" => match parsed.unwrap_or_else(|| v.clone()) {
            a @ Value::Array(_) => Ok(a),
            _ => Err(v),
        },
        "object" => match parsed.unwrap_or_else(|| v.clone()) {
            o @ Value::Object(_) => Ok(o),
            _ => Err(v),
        },
        _ => Ok(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn known() -> Vec<String> {
        vec!["open_app".into(), "volume".into()]
    }

    #[test]
    fn extracts_both_textual_formats() {
        let text = "<think>x</think>Voy. <tool_call>\n{\"name\":\"open_app\",\"arguments\":{\"name\":\"chrome\"}}\n</tool_call>\
<function=volume>\n<parameter=level>\n5\n</parameter>\n</function>";
        let (content, calls) = extract_text_tool_calls(text, &known());
        assert_eq!(content, "Voy.");
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].arguments, r#"{"name":"chrome"}"#);
        assert_eq!(calls[1].arguments, r#"{"level":"5"}"#);
        assert_ne!(calls[0].id, calls[1].id);
        // Formato Qwen: función dentro de tool_call.
        let text = "<tool_call><function=open_app><parameter=name>x</parameter></function></tool_call>";
        assert_eq!(extract_text_tool_calls(text, &known()).1.len(), 1);
    }

    #[test]
    fn ignores_unknown_quoted_and_truncated_calls() {
        for text in [
            r#"<tool_call>{"name":"format_disk","arguments":{}}</tool_call>"#,
            "```\n<tool_call>{\"name\":\"open_app\"}</tool_call>\n```",
            "Se escribe `<tool_call>` así.",
            "<function=open_app><parameter=name>chro",
            r#"<tool_call>{"name":"open_app","arguments":{"name":"chr"#,
        ] {
            let (content, calls) = extract_text_tool_calls(text, &known());
            assert!(calls.is_empty(), "{text}");
            assert_eq!(content, text);
        }
        let think = "<think><tool_call>{\"name\":\"open_app\"}</tool_call></think>Hola";
        let (content, calls) = extract_text_tool_calls(think, &known());
        assert_eq!((content.as_str(), calls.len()), ("Hola", 0));
    }

    #[test]
    fn filter_hides_tags_split_at_any_point() {
        let text = "Hola <think>secreto ñ</think>señor<tool_call>{\"a\":1}</tool_call>. a < b <b> `x` <fin";
        let expected = "Hola señor. a < b <b> `x` <fin";
        let chars: Vec<char> = text.chars().collect();
        for size in 1..12 {
            let mut f = StreamFilter::default();
            let mut out = String::new();
            for chunk in chars.chunks(size) {
                out.push_str(&f.push(&chunk.iter().collect::<String>()));
            }
            out.push_str(&f.finish());
            assert_eq!(out, expected, "trozos de {size}");
        }
    }

    #[test]
    fn repairs_arguments_but_never_completes_them() {
        assert_eq!(parse_args("").unwrap(), json!({}));
        assert_eq!(
            parse_args("{name: 'chrome', on: True,}").unwrap(),
            json!({"name": "chrome", "on": true})
        );
        assert_eq!(parse_args(r#""{\"a\":1}""#).unwrap(), json!({"a": 1}));
        assert_eq!(
            parse_args(r#"{"path":"C:\Users\ana"}"#).unwrap(),
            json!({"path": "C:\\Users\\ana"})
        );
        assert!(parse_args(r#"{"path":"C:\\Win"#).is_err());
        assert!(parse_args(r#"{"a":1"#).is_err());
        assert!(parse_args("[1]").is_err());
    }

    #[test]
    fn validates_and_coerces() {
        let schema = json!({"type":"object","required":["level"],"properties":{
            "level":{"type":"integer"},"on":{"type":"boolean"},
            "action":{"type":"string","enum":["up","down"]}}});
        assert_eq!(
            validate_args(&schema, json!({"level":"5","on":"True","action":"UP"})).unwrap(),
            json!({"level":5,"on":true,"action":"up"})
        );
        assert!(validate_args(&schema, json!({})).is_err());
        assert!(validate_args(&schema, json!({"level":"mucho"})).is_err());
        assert!(validate_args(&schema, json!({"level":1,"action":"left"})).is_err());
    }

    #[test]
    fn call_ids_are_unique() {
        let a = unique_call_id(Some("repetido"));
        let b = unique_call_id(Some("repetido"));
        assert_eq!(a, "repetido");
        assert_ne!(a, b);
    }
}
