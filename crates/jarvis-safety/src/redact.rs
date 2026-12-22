//! Ocultación de secretos antes de guardar o mostrar texto.
//!
//! También ofrece a otros módulos la detección de tarjetas e IBAN.

use std::ops::Range;

const MARK: &str = "[redactado]";

/// Prefijos de claves conocidas, con el mínimo de caracteres que deben seguirlos.
const PREFIXES: &[(&str, usize)] = &[
    ("nvapi-", 8),
    ("ghp_", 8),
    ("gho_", 8),
    ("ghu_", 8),
    ("ghs_", 8),
    ("ghr_", 8),
    ("github_pat_", 8),
    ("glpat-", 8),
    ("AIza", 16),
    ("sk-", 8),
    ("hf_", 16),
    ("xoxb-", 8),
    ("xoxp-", 8),
    ("AKIA", 12),
    ("eyJ", 20),
];

/// Nombres de clave cuyo valor es secreto (comparados sin acentos, al final del nombre).
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "contrasena",
    "contrasenya",
    "clave",
    "secret",
    "secreto",
    "token",
    "apikey",
    "api_key",
    "api-key",
    "secret_key",
    "access_key",
    "private_key",
    "authorization",
    "cookie",
    "pin",
    "cvv",
    "cvc",
];

/// Quita acentos, pasa a minúsculas y convierte letras de aspecto latino.
/// `None` para caracteres invisibles.
pub(crate) fn fold_char(c: char) -> Option<char> {
    let c = match c {
        '\u{ad}'
        | '\u{200b}'..='\u{200f}'
        | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}'
        | '\u{feff}' => return None,
        '\u{300}'..='\u{36f}' => return None,
        '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0).unwrap_or(c),
        _ => c,
    };
    let c = c.to_lowercase().next().unwrap_or(c);
    Some(match c {
        'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' | 'а' | 'α' => 'a',
        'é' | 'è' | 'ë' | 'ê' | 'е' | 'ё' => 'e',
        'í' | 'ì' | 'ï' | 'î' | 'і' | 'ı' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' | 'õ' | 'о' | 'ο' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        'ç' | 'с' => 'c',
        'р' => 'p',
        'ſ' => 's',
        'х' => 'x',
        'у' => 'y',
        '\u{a0}' | '\u{202f}' => ' ',
        '‐' | '‑' | '‒' | '–' | '—' | '−' => '-',
        other => other,
    })
}

pub(crate) fn fold(s: &str) -> String {
    s.chars().filter_map(fold_char).collect()
}

/// Caracteres plegados junto con su posición en bytes en el original.
fn folded_chars(s: &str) -> Vec<(char, usize, usize)> {
    s.char_indices()
        .filter_map(|(i, c)| fold_char(c).map(|f| (f, i, i + c.len_utf8())))
        .collect()
}

fn luhn(digits: &[u8]) -> bool {
    let sum: u32 = digits
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &d)| {
            let d = u32::from(d) * if i % 2 == 1 { 2 } else { 1 };
            if d > 9 {
                d - 9
            } else {
                d
            }
        })
        .sum();
    sum % 10 == 0
}

/// Números de tarjeta (13-19 cifras que cumplen Luhn), con o sin separadores.
pub(crate) fn find_cards(s: &str) -> Vec<Range<usize>> {
    struct Group {
        digits: Vec<u8>,
        start: usize,
        end: usize,
        /// El separador anterior obliga a grupos de 4 o más (`.`, `/`, `,`).
        weak: bool,
    }
    let chars = folded_chars(s);
    let mut out = Vec::new();
    let mut run: Vec<Group> = Vec::new();
    let mut i = 0;
    let flush = |run: &mut Vec<Group>, out: &mut Vec<Range<usize>>| {
        for a in 0..run.len() {
            let mut digits = Vec::new();
            let mut weak = false;
            for b in a..run.len() {
                digits.extend_from_slice(&run[b].digits);
                weak |= b > a && run[b].weak;
                if digits.len() > 19 {
                    break;
                }
                if digits.len() >= 13
                    // Prefijos de las redes de pago (en el 2, solo 22-27).
                    && ((3..=6).contains(&digits[0])
                        || (digits[0] == 2 && (2..=7).contains(&digits[1])))
                    && (!weak || run[a..=b].iter().all(|g| g.digits.len() >= 4))
                    && luhn(&digits)
                {
                    out.push(run[a].start..run[b].end);
                }
            }
        }
        run.clear();
    };
    while i < chars.len() {
        if !chars[i].0.is_ascii_digit() {
            flush(&mut run, &mut out);
            i += 1;
            continue;
        }
        // Separador respecto al grupo anterior (ya validado abajo).
        let weak = i > 0 && matches!(chars[i - 1].0, '.' | '/' | ',');
        let start = chars[i].1;
        let mut digits = Vec::new();
        let mut end = start;
        while i < chars.len() && chars[i].0.is_ascii_digit() {
            digits.push(chars[i].0 as u8 - b'0');
            end = chars[i].2;
            i += 1;
        }
        run.push(Group {
            digits,
            start,
            end,
            weak,
        });
        let mut j = i;
        while j < chars.len()
            && j - i < 3
            && (chars[j].0.is_whitespace() || matches!(chars[j].0, '-' | '.' | '_' | '/' | ','))
        {
            j += 1;
        }
        if j > i && j < chars.len() && chars[j].0.is_ascii_digit() {
            i = j;
        } else {
            flush(&mut run, &mut out);
        }
    }
    flush(&mut run, &mut out);
    out
}

fn iban_len(country: &str) -> Option<usize> {
    Some(match country {
        "no" => 15,
        "be" => 16,
        "dk" | "fi" | "nl" => 18,
        "mk" | "si" => 19,
        "at" | "ba" | "ee" | "kz" | "lt" | "lu" => 20,
        "ch" | "hr" | "li" | "lv" => 21,
        "bg" | "bh" | "cr" | "de" | "gb" | "ge" | "ie" | "me" | "rs" => 22,
        "ae" | "gi" | "il" => 23,
        "ad" | "cz" | "es" | "md" | "pk" | "ro" | "sa" | "se" | "sk" | "tn" => 24,
        "pt" => 25,
        "is" | "tr" => 26,
        "fr" | "gr" | "it" | "mc" | "mr" | "sm" => 27,
        "al" | "az" | "cy" | "do" | "gt" | "hu" | "lb" | "pl" => 28,
        "br" | "ps" | "qa" | "ua" => 29,
        "jo" | "kw" | "mu" => 30,
        "mt" | "sc" => 31,
        "lc" => 32,
        _ => return None,
    })
}

fn mod97(iban: &str) -> bool {
    let (head, tail) = iban.split_at(4);
    let mut r: u32 = 0;
    for c in tail.chars().chain(head.chars()) {
        match c.to_digit(36) {
            Some(v) if v < 10 => r = (r * 10 + v) % 97,
            Some(v) => r = (r * 100 + v) % 97,
            None => return false,
        }
    }
    r == 1
}

/// IBAN válidos, con o sin espacios o guiones.
pub(crate) fn find_ibans(s: &str) -> Vec<Range<usize>> {
    let chars = folded_chars(s);
    let mut out = Vec::new();
    for i in 0..chars.len().saturating_sub(3) {
        if i > 0 && chars[i - 1].0.is_ascii_alphanumeric() {
            continue;
        }
        let country: String = [chars[i].0, chars[i + 1].0].iter().collect();
        let Some(len) = iban_len(&country) else {
            continue;
        };
        let mut buf = String::new();
        let mut j = i;
        let mut seps = 0;
        while j < chars.len() && buf.len() < len {
            let c = chars[j].0;
            if c.is_ascii_alphanumeric() {
                buf.push(c);
                seps = 0;
            } else if (c.is_whitespace() || c == '-' || c == '.') && seps < 2 {
                seps += 1;
            } else {
                break;
            }
            j += 1;
        }
        if buf.len() == len && mod97(&buf) {
            out.push(chars[i].1..chars[j - 1].2);
        }
    }
    out
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+' | '/' | '=' | '~')
}

/// Fin (en bytes) de la racha de caracteres de token que empieza en `from`.
fn token_end(s: &str, from: usize) -> usize {
    s[from..]
        .find(|c: char| !is_token_char(c))
        .map_or(s.len(), |n| from + n)
}

fn find_prefixed(s: &str, out: &mut Vec<Range<usize>>) {
    for (prefix, min) in PREFIXES {
        for (i, _) in s.match_indices(prefix) {
            if s[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric())
            {
                continue;
            }
            let end = token_end(s, i + prefix.len());
            if end - i - prefix.len() >= *min {
                out.push(i..end);
            }
        }
    }
}

fn find_bearer(s: &str, out: &mut Vec<Range<usize>>) {
    let lower = s.to_ascii_lowercase();
    for (i, m) in lower.match_indices("bearer ") {
        let mut from = i + m.len();
        from += s[from..].len() - s[from..].trim_start().len();
        let end = token_end(s, from);
        if end - from >= 8 {
            out.push(from..end);
        }
    }
}

/// `clave=valor` y `clave: valor`.
fn find_assignments(s: &str, out: &mut Vec<Range<usize>>) {
    for (i, sep) in s.match_indices(['=', ':']) {
        let before = s[..i].trim_end_matches([' ', '"', '\'']);
        let name_start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| c.is_alphanumeric() || matches!(c, '_' | '-'))
            .last()
            .map_or(before.len(), |(p, _)| p);
        let name = fold(&before[name_start..]);
        if !SECRET_KEYS.iter().any(|k| name.ends_with(k)) {
            continue;
        }
        // «palabra clave: zapatos» no es un secreto.
        if name == "clave" && fold(before[..name_start].trim_end()).ends_with("palabra") {
            continue;
        }
        // Solo "pin" suelto: «spin:» o «chapin=» no cuentan.
        if name.ends_with("pin") && name != "pin" && !name.ends_with("_pin") {
            continue;
        }
        let rest = &s[i + sep.len()..];
        if rest.starts_with("//") {
            continue;
        }
        let mut from = i + sep.len() + (rest.len() - rest.trim_start_matches([' ', '\t']).len());
        let quote = s[from..].chars().next().filter(|c| matches!(c, '"' | '\''));
        let end = if let Some(q) = quote {
            from += 1;
            s[from..].find([q, '\n']).map_or(s.len(), |n| from + n)
        } else {
            let value_end = |f: usize| {
                s[f..]
                    .find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '&' | '"'))
                    .map_or(s.len(), |n| f + n)
            };
            let mut end = value_end(from);
            let word = s[from..end].to_ascii_lowercase();
            if matches!(word.as_str(), "bearer" | "basic" | "token") {
                from = end + (s[end..].len() - s[end..].trim_start_matches(' ').len());
                end = value_end(from);
            }
            end
        };
        if end > from && &s[from..end] != MARK {
            out.push(from..end);
        }
    }
}

/// Contraseñas dentro de URLs y bloques de clave privada.
fn find_blocks(s: &str, out: &mut Vec<Range<usize>>) {
    for (i, m) in s.match_indices("://") {
        let from = i + m.len();
        let end = s[from..]
            .find(|c: char| c.is_whitespace() || matches!(c, '/' | '?' | '#'))
            .map_or(s.len(), |n| from + n);
        if let Some(at) = s[from..end].rfind('@') {
            if at > 0 {
                out.push(from..from + at);
            }
        }
    }
    for (i, _) in s.match_indices("-----BEGIN ") {
        let header = s[i..].lines().next().unwrap_or("");
        if !header.contains("PRIVATE KEY") {
            continue;
        }
        let end = s[i..].find("-----END ").map_or(s.len(), |n| {
            let e = i + n + "-----END ".len();
            s[e..].find("-----").map_or(s.len(), |m| e + m + 5)
        });
        out.push(i..end);
    }
}

/// Devuelve el texto con claves, tarjetas, IBAN y contraseñas ocultos.
pub fn redact(s: &str) -> String {
    let mut ranges = Vec::new();
    find_prefixed(s, &mut ranges);
    find_bearer(s, &mut ranges);
    find_assignments(s, &mut ranges);
    find_blocks(s, &mut ranges);
    ranges.extend(find_cards(s));
    ranges.extend(find_ibans(s));
    ranges.sort_by_key(|r| (r.start, r.end));

    let mut merged: Vec<Range<usize>> = Vec::new();
    for r in ranges {
        match merged.last_mut() {
            Some(last) if r.start <= last.end => last.end = last.end.max(r.end),
            _ => merged.push(r),
        }
    }
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    for r in merged {
        out.push_str(&s[pos..r.start]);
        out.push_str(MARK);
        pos = r.end;
    }
    out.push_str(&s[pos..]);
    out
}
