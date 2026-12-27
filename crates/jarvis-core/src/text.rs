//! Utilidades de texto compartidas: normalización, truncado, limpieza para TTS.

/// Pasa a minúsculas, quita acentos y colapsa espacios.
pub fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for ch in s.chars() {
        let lower = ch.to_lowercase().next().unwrap_or(ch);
        let mapped = match lower {
            'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        };
        if mapped.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            out.push(mapped);
            last_space = false;
        }
    }
    out.trim().to_string()
}

/// Normaliza una orden de voz o texto para compararla: como `normalize`, pero además
/// quita la puntuación y los espacios de los extremos («¿Silencio?» -> «silencio»).
/// La puntuación interna se conserva.
pub fn normalize_command(s: &str) -> String {
    const EDGE: &[char] = &['¿', '?', '¡', '!', '.', ',', ';', ':'];
    normalize(s)
        .trim_matches(|c: char| c.is_whitespace() || EDGE.contains(&c))
        .to_string()
}

/// Recorta a `max` caracteres (seguro con UTF-8) añadiendo «…» si se corta.
pub fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max).collect();
    out.push('…');
    out
}

/// Deja el texto listo para leer en voz alta: sin markdown, sin URLs largas, sin emojis.
pub fn for_speech(s: &str) -> String {
    // Quitar bloques de código
    let mut text = String::new();
    let mut in_code = false;
    for line in s.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if !in_code {
            text.push_str(line);
            text.push(' ');
        }
    }
    // Enlaces markdown [texto](url) -> texto
    let mut cleaned = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '[' {
            if let Some(close) = chars[i + 1..].iter().position(|&c| c == ']') {
                let after = i + 1 + close + 1;
                if after < chars.len() && chars[after] == '(' {
                    if let Some(end) = chars[after..].iter().position(|&c| c == ')') {
                        cleaned.extend(&chars[i + 1..i + 1 + close]);
                        i = after + end + 1;
                        continue;
                    }
                }
            }
        }
        let c = chars[i];
        if !matches!(c, '*' | '_' | '`' | '#' | '|' | '>' | '~') && (c as u32) < 0x1F000 {
            cleaned.push(c);
        }
        i += 1;
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Nombres de la semana (0 = lunes) en español o inglés.
pub fn weekday_name(lang: &str, index_from_monday: u32) -> &'static str {
    const ES: [&str; 7] = [
        "lunes",
        "martes",
        "miércoles",
        "jueves",
        "viernes",
        "sábado",
        "domingo",
    ];
    const EN: [&str; 7] = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let idx = (index_from_monday as usize).min(6);
    if lang.to_lowercase().starts_with("en") {
        EN[idx]
    } else {
        ES[idx]
    }
}

/// Nombre del mes (1 = enero) en español o inglés.
pub fn month_name(lang: &str, month_1_to_12: u32) -> &'static str {
    const ES: [&str; 12] = [
        "enero",
        "febrero",
        "marzo",
        "abril",
        "mayo",
        "junio",
        "julio",
        "agosto",
        "septiembre",
        "octubre",
        "noviembre",
        "diciembre",
    ];
    const EN: [&str; 12] = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    let idx = (month_1_to_12.saturating_sub(1) as usize).min(11);
    if lang.to_lowercase().starts_with("en") {
        EN[idx]
    } else {
        ES[idx]
    }
}

/// Divide un texto en frases para sintetizar voz mientras llega el streaming.
#[derive(Default)]
pub struct SentenceSplitter {
    buf: String,
    spoken_any: bool,
}

impl SentenceSplitter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade un fragmento y devuelve las frases que ya están completas.
    pub fn push(&mut self, delta: &str) -> Vec<String> {
        self.buf.push_str(delta);
        let mut out = Vec::new();
        loop {
            // Buscar el primer final de frase válido.
            let mut cut: Option<(usize, usize)> = None; // (índice del terminador, bytes a consumir)
            let mut iter = self.buf.char_indices().peekable();
            while let Some((i, c)) = iter.next() {
                let terminator = match c {
                    '!' | '?' => true,
                    '.' => match iter.peek() {
                        // Esperar a saber qué viene después del punto.
                        None => false,
                        Some((_, next)) => !next.is_ascii_digit() && !next.is_alphanumeric(),
                    },
                    '\n' => true,
                    _ => false,
                };
                if terminator {
                    cut = Some((i, i + c.len_utf8()));
                    break;
                }
            }
            let Some((idx, end)) = cut else { break };
            let sentence: String = self.buf[..idx].trim().to_string();
            self.buf.drain(..end);
            let len = sentence.chars().count();
            if len >= 12 || (self.spoken_any && len >= 4) {
                out.push(sentence);
                self.spoken_any = true;
            } else if !sentence.is_empty() {
                // Demasiado corta: se vuelve a juntar con lo que llegue.
                self.buf = format!("{sentence} {}", self.buf.trim_start());
                break;
            }
        }
        out
    }

    /// Devuelve lo que quede pendiente al terminar la respuesta.
    pub fn flush(&mut self) -> Option<String> {
        let rest = self.buf.trim().to_string();
        self.buf.clear();
        if rest.is_empty() {
            None
        } else {
            Some(rest)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_accents() {
        assert_eq!(normalize("  ¿Qué   TAL, señor? "), "¿que tal, senor?");
    }

    #[test]
    fn command_strips_edge_punctuation_only() {
        assert_eq!(normalize_command("Silencio."), "silencio");
        assert_eq!(normalize_command("¿Qué hora es?"), "que hora es");
        assert_eq!(normalize_command(" ¡Gracias! "), "gracias");
        assert_eq!(
            normalize_command("¿a qué hora juega el Madrid?"),
            "a que hora juega el madrid"
        );
        assert_eq!(normalize_command("pon 3,5 cosas"), "pon 3,5 cosas");
    }

    #[test]
    fn truncates_safely() {
        assert_eq!(truncate_chars("hola mundo", 4), "hola…");
        assert_eq!(truncate_chars("hola", 10), "hola");
    }

    #[test]
    fn speech_strips_markdown() {
        let s = for_speech("**Hola** [aquí](https://x.com) `código`\n```\nlet x = 1;\n```\nAdiós");
        assert!(s.contains("Hola"));
        assert!(!s.contains("https://"));
        assert!(!s.contains("let x"));
    }

    #[test]
    fn splitter_emits_sentences() {
        let mut sp = SentenceSplitter::new();
        let mut out = sp.push("Buenos días, señor. Hoy hace");
        out.extend(sp.push(" un buen día! Y esto es"));
        let rest = sp.flush().unwrap();
        assert_eq!(out.len(), 2);
        assert!(out[0].starts_with("Buenos días"));
        assert!(out[1].contains("buen día"));
        assert!(rest.contains("Y esto es"));
    }
}
