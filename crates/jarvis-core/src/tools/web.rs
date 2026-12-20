//! Búsqueda web: abrir el navegador o descargar texto de una URL.

use crate::text::truncate_chars;
use std::time::Duration;

pub fn open_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    let url = if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else if url.contains('.') && !url.contains(' ') {
        format!("https://{url}")
    } else {
        return Err(format!("URL no válida: '{url}'"));
    };
    super::system::open_local_path(&url)?;
    Ok(format!("Abriendo {url} en el navegador."))
}

pub fn search_google(query: &str) -> Result<String, String> {
    let url = super::system::google_search_url(query);
    super::system::open_local_path(&url)?;
    Ok(format!("Buscando en Google: «{query}»."))
}

/// Descarga una URL y devuelve su texto principal (sin HTML).
pub fn fetch_url_text(url: &str) -> Result<String, String> {
    let url = url.trim();
    let url = if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else {
        format!("https://{url}")
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(12))
        .connect_timeout(Duration::from_secs(5))
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Jarvis/1.0")
        .build()
        .map_err(|e| format!("Cliente HTTP no disponible: {e}"))?;
    let resp = client
        .get(&url)
        .send()
        .map_err(|e| format!("No se pudo descargar {url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("La web respondió HTTP {}", resp.status().as_u16()));
    }
    let body = resp.text().map_err(|e| format!("Error leyendo la respuesta: {e}"))?;
    let text = html_to_text(&body);
    if text.trim().is_empty() {
        return Ok("La página no tiene texto legible.".into());
    }
    Ok(truncate_chars(&text, 5000))
}

/// Extrae texto legible de HTML: quita scripts, estilos y etiquetas.
pub fn html_to_text(html: &str) -> String {
    let mut no_scripts = String::with_capacity(html.len());
    let lower = html.to_lowercase();
    let mut i = 0usize;
    while i < html.len() {
        let rest = &lower[i..];
        if let Some(tag) = ["<script", "<style", "<noscript", "<svg"]
            .iter()
            .find(|t| rest.starts_with(**t))
        {
            let close = format!("</{}>", &tag[1..]);
            if let Some(end) = rest.find(&close) {
                i += end + close.len();
                continue;
            } else {
                break;
            }
        }
        let ch_len = html[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        no_scripts.push_str(&html[i..i + ch_len]);
        i += ch_len;
    }
    let mut out = String::with_capacity(no_scripts.len());
    let mut in_tag = false;
    for ch in no_scripts.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                out.push(' ');
            }
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let decoded = out
        .replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_visible_text() {
        let html = "<html><head><style>body{color:red}</style><script>alert(1)</script></head><body><h1>Hola</h1><p>Mundo &amp; más</p></body></html>";
        let text = html_to_text(html);
        assert_eq!(text, "Hola Mundo & más");
    }
}
