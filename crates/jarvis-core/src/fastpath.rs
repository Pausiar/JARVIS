//! Atajos locales: órdenes frecuentes que se responden al instante sin LLM.

use crate::config::Config;
use crate::memory::Memory;
use crate::text::{month_name, normalize, weekday_name};
use crate::tools::ToolRegistry;
use chrono::{Datelike, Local, Timelike};
use serde_json::json;

pub fn try_handle(input: &str, tools: &ToolRegistry, memory: &Memory, cfg: &Config) -> Option<String> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    let mut norm = normalize(raw);
    // Quitar la wake word si se escribió como parte de la frase.
    for prefix in ["jarvis,", "jarvis "] {
        if let Some(rest) = norm.strip_prefix(prefix) {
            norm = rest.trim().to_string();
            break;
        }
    }
    if norm == "jarvis" {
        norm = "hola".into();
    }
    let norm = norm.trim().to_string();

    // ── Saludos ──
    if matches!(
        norm.as_str(),
        "hola" | "buenas" | "buenos dias" | "buenas tardes" | "buenas noches" | "hey" | "ey"
            | "que tal" | "como estas" | "que tal estas" | "hola que tal"
    ) {
        return Some(greeting(cfg));
    }

    // ── Despedidas ──
    if matches!(
        norm.as_str(),
        "adios" | "hasta luego" | "hasta pronto" | "chao" | "chau" | "bye" | "goodbye"
            | "nos vemos" | "me voy" | "hasta manana"
    ) {
        return Some(format!("Ha sido un placer servirle, {}. Hasta pronto.", cfg.user_name));
    }

    // ── Gracias ──
    if norm == "gracias" || norm == "muchas gracias" || norm == "thanks" || norm == "thank you" {
        return Some(format!("Un placer, {}.", cfg.user_name.to_lowercase()));
    }

    // ── Identidad ──
    if matches!(
        norm.as_str(),
        "quien eres" | "como te llamas" | "que eres" | "who are you"
    ) {
        return Some(format!(
            "Soy J.A.R.V.I.S., su asistente personal, {}. Controlo su equipo, busco información y recuerdo lo que me pide.",
            cfg.user_name.to_lowercase()
        ));
    }

    // ── Hora ──
    if norm.contains("que hora") || norm.contains("hora es") || norm.contains("dime la hora")
        || norm.contains("what time")
    {
        let now = Local::now();
        let (h, m) = (now.hour(), now.minute());
        let text = if h == 1 { format!("Es la {h}:{m:02}.") } else { format!("Son las {h}:{m:02}.") };
        return Some(text);
    }

    // ── Fecha ──
    if norm.contains("que dia es") || norm.contains("que fecha") || norm.contains("fecha de hoy")
        || norm.contains("dia de hoy") || norm.contains("what day") || norm.contains("what date")
    {
        let now = Local::now();
        return Some(format!(
            "Hoy es {}, {} de {} de {}.",
            weekday_name(&cfg.language, now.weekday().num_days_from_monday()),
            now.day(),
            month_name(&cfg.language, now.month()),
            now.year()
        ));
    }

    // ── Memoria: recuerda que ... / olvida ... ──
    for prefix in [
        "recuerda que ",
        "recuerdame que ",
        "apunta que ",
        "anota que ",
        "ten en cuenta que ",
        "remember that ",
    ] {
        if norm.starts_with(prefix) {
            let skip = prefix.split_whitespace().count();
            let rest_owned = raw
                .split_whitespace()
                .skip(skip)
                .collect::<Vec<_>>()
                .join(" ");
            let rest = rest_owned
                .trim()
                .trim_end_matches(['.', '!'])
                .trim();
            if rest.is_empty() {
                return None;
            }
            let saved = memory.remember(rest);
            return Some(if saved {
                format!("Lo recordaré, {}.", cfg.user_name.to_lowercase())
            } else {
                "Ya lo tenía presente.".to_string()
            });
        }
    }
    if let Some(rest) = norm.strip_prefix("olvida que ") {
        let query = rest.trim();
        if !query.is_empty() {
            let removed = memory.forget(query);
            return Some(if removed > 0 {
                "Hecho. Lo he olvidado.".to_string()
            } else {
                "No tenía nada guardado sobre eso.".to_string()
            });
        }
    }

    // ── Volumen ──
    if norm.contains("sube el volumen")
        || norm.contains("subir el volumen")
        || norm.contains("mas volumen")
        || norm.contains("turn up the volume")
    {
        if let Ok(r) = tools.execute("volume", json!({"action": "up", "value": 10})) {
            return Some(r);
        }
        return None;
    }
    if norm.contains("baja el volumen")
        || norm.contains("bajar el volumen")
        || norm.contains("menos volumen")
        || norm.contains("turn down the volume")
    {
        if let Ok(r) = tools.execute("volume", json!({"action": "down", "value": 10})) {
            return Some(r);
        }
        return None;
    }
    if norm == "silencia" || norm == "silencia el equipo" || norm == "silencia el sonido"
        || norm == "quita el sonido" || norm == "mutea" || norm == "mute"
    {
        if let Ok(r) = tools.execute("volume", json!({"action": "mute"})) {
            return Some(r);
        }
        return None;
    }
    if norm == "quita el silencio" || norm == "activa el sonido" || norm == "unmute" {
        if let Ok(r) = tools.execute("volume", json!({"action": "unmute"})) {
            return Some(r);
        }
        return None;
    }
    if let Some(pos) = norm.find("volumen al ") {
        let digits: String = norm[pos + "volumen al ".len()..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(v) = digits.parse::<i64>() {
            if let Ok(r) = tools.execute("volume", json!({"action": "set", "value": v})) {
                return Some(r);
            }
        }
        return None;
    }

    // ── Captura de pantalla ──
    if norm == "captura" || norm == "screenshot" || norm.contains("captura de pantalla")
        || norm == "haz una captura" || norm == "haz una captura de pantalla"
    {
        if let Ok(r) = tools.execute("screenshot", json!({})) {
            return Some(r);
        }
        return None;
    }

    // ── Bloquear sesión ──
    if (norm.contains("bloquea") || norm.contains("bloquear"))
        && (norm.contains("equipo") || norm.contains("pc") || norm.contains("ordenador")
            || norm.contains("sesion") || norm.contains("pantalla"))
    {
        if let Ok(r) = tools.execute("lock_screen", json!({})) {
            return Some(r);
        }
        return None;
    }

    None
}

fn greeting(cfg: &Config) -> String {
    let h = Local::now().hour();
    let (saludo, user) = if h < 6 {
        ("Buenas noches", cfg.user_name.as_str())
    } else if h < 13 {
        ("Buenos días", cfg.user_name.as_str())
    } else if h < 20 {
        ("Buenas tardes", cfg.user_name.as_str())
    } else {
        ("Buenas noches", cfg.user_name.as_str())
    };
    format!("{saludo}, {user}. ¿En qué puedo asistirle?")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> ToolRegistry {
        let paths = crate::config::Paths::resolve();
        let cfg = Config::default();
        let mem = std::sync::Arc::new(Memory::open_in_memory().unwrap());
        crate::tools::build_registry(&cfg, &paths, mem)
    }

    #[test]
    fn answers_time_and_date_without_llm() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        let time = try_handle("¿Qué hora es?", &tools, &mem, &cfg).unwrap();
        assert!(time.starts_with("Son las") || time.starts_with("Es la"), "{time}");
        let date = try_handle("Jarvis, ¿qué día es hoy?", &tools, &mem, &cfg).unwrap();
        assert!(date.starts_with("Hoy es"), "{date}");
    }

    #[test]
    fn remembers_facts_from_voice_or_text() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        let r = try_handle("Recuerda que me gusta el café solo", &tools, &mem, &cfg).unwrap();
        assert!(r.contains("recordaré"));
        let facts = mem.facts(5);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].content, "me gusta el café solo");
        assert!(try_handle("olvida que café", &tools, &mem, &cfg).is_some());
        assert_eq!(mem.fact_count(), 0);
    }

    #[test]
    fn unknown_orders_go_to_llm() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        assert!(try_handle("explícame la teoría de la relatividad", &tools, &mem, &cfg).is_none());
        assert!(try_handle("abre la calculadora y escribe 2+2", &tools, &mem, &cfg).is_none());
    }

    #[test]
    fn parses_volume_set() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        // En entornos sin audio devolverá None; si hay audio, texto con %.
        if let Some(r) = try_handle("pon el volumen al 50", &tools, &mem, &cfg) {
            assert!(r.contains("50"));
        }
    }
}
