//! Seguimiento de contenido no fiable y datos sensibles en una petición.

use std::collections::BTreeSet;

use crate::redact::{find_cards, fold};

const MAX_URLS: usize = 2000;

#[derive(Default, Clone, Debug)]
pub struct Taint {
    /// Ha entrado contenido externo (web, pantalla, archivos...).
    pub untrusted: bool,
    /// Se han leído datos privados del usuario.
    pub sensitive: bool,
    seen_urls: BTreeSet<String>,
    /// Palabras de la orden del usuario (plegadas).
    user_words: BTreeSet<String>,
    /// Cifras ya tecleadas en esta petición, por tandas.
    typed: Vec<String>,
}

/// Tandas de cifras que se recuerdan (una tarjeta tecla a tecla son 19).
const MAX_TYPED: usize = 32;

fn digits(text: &str) -> String {
    fold(text).chars().filter(char::is_ascii_digit).collect()
}

/// Forma canónica para comparar URLs: sin esquema, host en minúsculas.
fn canonical(url: &str) -> String {
    let url = url
        .trim()
        .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '»']);
    let lower = url.to_ascii_lowercase();
    let start = if lower.starts_with("https://") {
        8
    } else if lower.starts_with("http://") {
        7
    } else {
        0
    };
    let rest = &url[start..];
    let cut = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, tail) = rest.split_at(cut);
    let tail = if tail == "/" { "" } else { tail };
    format!("{}{}", host.to_ascii_lowercase(), tail)
}

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(fold)
}

impl Taint {
    /// Estado inicial a partir de la orden del usuario.
    pub fn for_input(text: &str) -> Self {
        let mut t = Self {
            user_words: words(text).collect(),
            ..Self::default()
        };
        t.record_urls(text);
        t
    }

    /// Incorpora una indicación que el usuario da a mitad de la tarea.
    pub fn add_user_input(&mut self, text: &str) {
        self.user_words.extend(words(text));
        self.record_urls(text);
    }

    /// Anota lo que se ha tecleado o pegado.
    pub fn record_typed(&mut self, text: &str) {
        let d = digits(text);
        if !d.is_empty() {
            self.typed.push(d);
            let extra = self.typed.len().saturating_sub(MAX_TYPED);
            self.typed.drain(..extra);
        }
    }

    /// Si las cifras de `text`, tras las ya tecleadas, forman una tarjeta.
    pub(crate) fn completes_card(&self, text: &str) -> bool {
        let new = digits(text);
        if new.is_empty() || self.typed.is_empty() {
            return false;
        }
        let before = self.typed.join(" ");
        find_cards(&format!("{before} {new}"))
            .iter()
            .any(|r| r.end > before.len() + 1)
    }

    /// Incorpora la salida de una herramienta.
    pub fn absorb(&mut self, tool: &str, output: &str) {
        let was_sensitive = self.sensitive;
        // Solo estas salidas son texto propio sin contenido de terceros.
        // Cualquier otra (o desconocida) se trata como no fiable.
        let clean = matches!(
            tool,
            "open_app"
                | "open_url"
                | "search_web"
                | "type_text"
                | "press_key"
                | "scroll"
                | "draw"
                | "volume"
                | "media"
                | "clipboard_write"
                | "screenshot"
                | "lock_screen"
                | "system_info"
                | "file_write"
                | "file_delete"
                | "file_move"
                | "open_path"
                | "remember"
                | "forget"
        );
        self.untrusted |= !clean && tool != "recall";
        self.sensitive |= matches!(
            tool,
            "file_read"
                | "clipboard_read"
                | "read_screen"
                | "ui_snapshot"
                | "recall"
                | "run_powershell"
        );
        // Las URLs que repiten las herramientas propias las eligió el modelo,
        // y tras leer datos privados podría «blanquear» una escribiéndola y
        // releyéndola: ninguna de las dos cuenta como «ya vista».
        if !was_sensitive && !clean && tool != "recall" {
            self.record_urls(output);
        }
    }

    /// Si la URL ya apareció en la orden o en una salida anterior.
    pub fn has_seen_url(&self, url: &str) -> bool {
        self.seen_urls.contains(&canonical(url))
    }

    /// Si todas las palabras de `text` estaban en la orden del usuario.
    pub(crate) fn user_said(&self, text: &str) -> bool {
        words(text).all(|w| self.user_words.contains(&w))
    }

    fn record_urls(&mut self, text: &str) {
        let tokens = text
            .split(|c: char| {
                c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '(' | '[' | '{' | '|')
            })
            .filter(|t| t.contains('.') && !t.contains('@'));
        for token in tokens {
            if self.seen_urls.len() >= MAX_URLS {
                break;
            }
            self.seen_urls.insert(canonical(token));
        }
    }
}
