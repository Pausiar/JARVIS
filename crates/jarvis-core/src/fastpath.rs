//! Atajos locales: órdenes frecuentes que se responden al instante sin LLM.
//!
//! Solo se atienden frases exactas conocidas. Cualquier otra cosa (incluidas las
//! dudosas) se devuelve como `None` para que la resuelva el LLM: es mejor un rodeo
//! por el modelo que ejecutar una acción equivocada en el PC.

use crate::config::Config;
use crate::memory::Memory;
use crate::text::{month_name, normalize_command, weekday_name};
use crate::tools::memory_tools;
use crate::tools::ToolRegistry;
use chrono::{Datelike, Local, Timelike};
use serde_json::json;

const GREETINGS: &[&str] = &[
    "hola",
    "buenas",
    "buenos dias",
    "buenas tardes",
    "buenas noches",
    "hey",
    "ey",
    "que tal",
    "como estas",
    "que tal estas",
    "hola que tal",
];
const FAREWELLS: &[&str] = &[
    "adios",
    "hasta luego",
    "hasta pronto",
    "chao",
    "chau",
    "bye",
    "goodbye",
    "nos vemos",
    "me voy",
    "hasta manana",
];
const THANKS: &[&str] = &["gracias", "muchas gracias", "thanks", "thank you"];
const IDENTITY: &[&str] = &["quien eres", "como te llamas", "que eres", "who are you"];
const TIME: &[&str] = &[
    "que hora es",
    "que hora son",
    "que hora es ahora",
    "dime la hora",
    "me dices la hora",
    "what time is it",
];
const DATE: &[&str] = &[
    "que dia es",
    "que dia es hoy",
    "que fecha es",
    "que fecha es hoy",
    "que fecha hoy",
    "fecha de hoy",
    "dia de hoy",
    "what day is it",
    "what date is it",
];
const VOLUME_UP: &[&str] = &[
    "sube el volumen",
    "sube volumen",
    "subir el volumen",
    "sube un poco el volumen",
    "mas volumen",
    "pon mas volumen",
    "turn up the volume",
    "turn up volume",
];
const VOLUME_DOWN: &[&str] = &[
    "baja el volumen",
    "bajar el volumen",
    "baja un poco el volumen",
    "menos volumen",
    "pon menos volumen",
    "turn down the volume",
    "turn down volume",
];
const MUTE: &[&str] = &[
    "silencia",
    "silencio",
    "silencia el equipo",
    "silencia el sonido",
    "quita el sonido",
    "mutea",
    "mute",
];
const UNMUTE: &[&str] = &["quita el silencio", "activa el sonido", "unmute"];
const SCREENSHOT: &[&str] = &[
    "captura",
    "screenshot",
    "captura de pantalla",
    "haz una captura",
    "haz una captura de pantalla",
    "toma una captura",
    "toma una captura de pantalla",
];
const LOCK: &[&str] = &[
    "bloquea el equipo",
    "bloquea el pc",
    "bloquea el ordenador",
    "bloquea el portatil",
    "bloquea la pantalla",
    "bloquea la sesion",
    "bloquear el equipo",
    "bloquear el pc",
    "bloquear el ordenador",
    "bloquear el portatil",
    "bloquear la pantalla",
    "bloquear la sesion",
    "lock the screen",
    "lock screen",
    "lock the pc",
    "lock the computer",
];

const MEMORY_REMEMBER_PREFIXES: &[&str] = &[
    "recuerda que ",
    "recuerdame que ",
    "apunta que ",
    "anota que ",
    "ten en cuenta que ",
    "remember that ",
];

#[derive(Debug, PartialEq, Eq)]
enum Cmd {
    Greeting,
    Farewell,
    Thanks,
    Identity,
    Time,
    Date,
    VolumeUp,
    VolumeDown,
    VolumeSet(i64),
    Mute,
    Unmute,
    Screenshot,
    Lock,
}

pub fn try_handle(
    input: &str,
    tools: &ToolRegistry,
    memory: &Memory,
    cfg: &Config,
) -> Option<String> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    let mut norm = normalize_command(raw);
    // Quitar la wake word si se escribió como parte de la frase.
    let mut wake = false;
    for prefix in ["jarvis,", "jarvis "] {
        if let Some(rest) = norm.strip_prefix(prefix) {
            // Se vuelve a normalizar: tras «Jarvis,» puede quedar un «¿» o «¡» inicial.
            norm = normalize_command(rest);
            wake = true;
            break;
        }
    }
    if norm == "jarvis" {
        norm = "hola".into();
    }
    let norm = norm.trim().to_string();

    // ── Memoria: recuerda que ... / olvida que ... ──
    // Se toma el resto de `raw` (con acentos y mayúsculas); la wake word, si estaba,
    // cuenta como una palabra más que saltar.
    for prefix in MEMORY_REMEMBER_PREFIXES {
        if norm.starts_with(prefix) {
            let skip = prefix.split_whitespace().count() + usize::from(wake);
            let rest_owned = raw
                .split_whitespace()
                .skip(skip)
                .collect::<Vec<_>>()
                .join(" ");
            let rest = rest_owned.trim().trim_end_matches(['.', '!']).trim();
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
            if let Ok(msg) = memory_tools::forget(memory, query) {
                return Some(msg);
            }
        }
    }

    let cmd = classify(strip_polite(&norm))?;
    match cmd {
        Cmd::Greeting => Some(greeting(cfg)),
        Cmd::Farewell => Some(format!("Ha sido un placer servirle, {}. Hasta pronto.", cfg.user_name)),
        Cmd::Thanks => Some(format!("Un placer, {}.", cfg.user_name.to_lowercase())),
        Cmd::Identity => Some(format!(
            "Soy J.A.R.V.I.S., su asistente personal, {}. Controlo su equipo, busco información y recuerdo lo que me pide.",
            cfg.user_name.to_lowercase()
        )),
        Cmd::Time => Some(time_text()),
        Cmd::Date => Some(date_text(cfg)),
        Cmd::VolumeUp => tools.execute("volume", json!({"action": "up", "value": 10})).ok(),
        Cmd::VolumeDown => tools.execute("volume", json!({"action": "down", "value": 10})).ok(),
        Cmd::VolumeSet(v) => tools.execute("volume", json!({"action": "set", "value": v})).ok(),
        Cmd::Mute => tools.execute("volume", json!({"action": "mute"})).ok(),
        Cmd::Unmute => tools.execute("volume", json!({"action": "unmute"})).ok(),
        Cmd::Screenshot => tools.execute("screenshot", json!({})).ok(),
        Cmd::Lock => tools.execute("lock_screen", json!({})).ok(),
    }
}

/// Clasifica una orden ya normalizada (sin wake word). Función pura: no ejecuta nada.
fn classify(norm: &str) -> Option<Cmd> {
    let is = |list: &[&str]| list.contains(&norm);
    if is(GREETINGS) {
        Some(Cmd::Greeting)
    } else if is(FAREWELLS) {
        Some(Cmd::Farewell)
    } else if is(THANKS) {
        Some(Cmd::Thanks)
    } else if is(IDENTITY) {
        Some(Cmd::Identity)
    } else if is(TIME) {
        Some(Cmd::Time)
    } else if is(DATE) {
        Some(Cmd::Date)
    } else if let Some(v) = volume_set(norm) {
        Some(Cmd::VolumeSet(v))
    } else if is(VOLUME_UP) {
        Some(Cmd::VolumeUp)
    } else if is(VOLUME_DOWN) {
        Some(Cmd::VolumeDown)
    } else if is(MUTE) {
        Some(Cmd::Mute)
    } else if is(UNMUTE) {
        Some(Cmd::Unmute)
    } else if is(SCREENSHOT) {
        Some(Cmd::Screenshot)
    } else if is(LOCK) {
        Some(Cmd::Lock)
    } else {
        None
    }
}

/// «pon el volumen al 40» / «sube el volumen al 40 %»: el valor debe ser todo el resto
/// de la frase y estar entre 0 y 100. Cualquier otra cosa devuelve `None`.
fn volume_set(norm: &str) -> Option<i64> {
    const KEY: &str = "volumen al ";
    let pos = norm.find(KEY)?;
    let tail = norm[pos + KEY.len()..].trim();
    let tail = tail
        .strip_suffix('%')
        .or_else(|| tail.strip_suffix(" por ciento"))
        .unwrap_or(tail)
        .trim();
    let value: i64 = tail.parse().ok()?;
    (0..=100).contains(&value).then_some(value)
}

/// Quita un «por favor» final: no cambia la orden.
fn strip_polite(norm: &str) -> &str {
    norm.strip_suffix(" por favor")
        .map(str::trim_end)
        .unwrap_or(norm)
}

fn time_text() -> String {
    let now = Local::now();
    let (h, m) = (now.hour(), now.minute());
    if h == 1 {
        format!("Es la {h}:{m:02}.")
    } else {
        format!("Son las {h}:{m:02}.")
    }
}

fn date_text(cfg: &Config) -> String {
    let now = Local::now();
    format!(
        "Hoy es {}, {} de {} de {}.",
        weekday_name(&cfg.language, now.weekday().num_days_from_monday()),
        now.day(),
        month_name(&cfg.language, now.month()),
        now.year()
    )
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
        assert!(
            time.starts_with("Son las") || time.starts_with("Es la"),
            "{time}"
        );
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
    fn remember_with_wake_word_keeps_original_text() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        try_handle("Jarvis, recuerda que vivo en Madrid", &tools, &mem, &cfg).unwrap();
        let facts = mem.facts(5);
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].content, "vivo en Madrid");
    }

    #[test]
    fn olvida_que_yo_deletes_nothing() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        for f in [
            "Vivo en Madrid",
            "Trabajo con Rust",
            "Me gusta el café",
            "Tengo un perro",
            "Mi color es azul",
        ] {
            mem.remember(f);
        }
        assert!(try_handle("olvida que yo", &tools, &mem, &cfg).is_some());
        assert_eq!(mem.fact_count(), 5);
    }

    #[test]
    fn olvida_too_vague_deletes_nothing() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        for i in 0..5 {
            mem.remember(&format!("Me gusta el café número {i}"));
        }
        let r = try_handle("olvida que café", &tools, &mem, &cfg).unwrap();
        assert!(r.contains("No he borrado ninguno"), "{r}");
        assert_eq!(mem.fact_count(), 5);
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
    fn regression_sube_volumen_al_40_is_set_not_up() {
        assert_eq!(classify("sube el volumen al 40"), Some(Cmd::VolumeSet(40)));
        assert_eq!(
            classify(strip_polite("pon el volumen al 50 por favor")),
            Some(Cmd::VolumeSet(50))
        );
        assert_eq!(
            classify("sube el volumen al 40 %"),
            Some(Cmd::VolumeSet(40))
        );
        // Fuera de rango o con cola: no es una orden local.
        assert_eq!(classify("sube el volumen al 140"), None);
        assert_eq!(classify("sube el volumen al 40 y pon la radio"), None);
        assert_eq!(classify("sube el volumen"), Some(Cmd::VolumeUp));
    }

    #[test]
    fn regression_match_is_exact_not_substring() {
        let tools = registry();
        let mem = Memory::open_in_memory().unwrap();
        let cfg = Config::default();
        // Antes devolvía la hora por contener «hora es».
        assert!(try_handle("¿A qué hora juega el Madrid?", &tools, &mem, &cfg).is_none());
        // Antes bloqueaba el PC por contener «bloquea» y «pantalla».
        assert!(try_handle(
            "¿Cómo desbloquear la pantalla del móvil?",
            &tools,
            &mem,
            &cfg
        )
        .is_none());
        assert_eq!(classify("como desbloquear la pantalla del movil"), None);
        assert_eq!(classify("bloquea la pantalla"), Some(Cmd::Lock));
    }

    #[test]
    fn regression_whisper_punctuation_matches() {
        assert_eq!(
            classify(strip_polite(&normalize_command("Silencio."))),
            Some(Cmd::Mute)
        );
        assert_eq!(
            classify(strip_polite(&normalize_command("Gracias."))),
            Some(Cmd::Thanks)
        );
        assert_eq!(
            classify(strip_polite(&normalize_command("¿Qué hora es?"))),
            Some(Cmd::Time)
        );
        assert_eq!(
            classify(strip_polite(&normalize_command("¡Bloquea la pantalla!"))),
            Some(Cmd::Lock)
        );
    }
}
