//! Búsqueda web: abrir el navegador o descargar texto de una URL.

use crate::text::truncate_chars;
use jarvis_safety::web::{classify_url, ip_is_forbidden};
use jarvis_safety::{Decision, PolicyCfg, Taint};
use reqwest::Url;
use std::io::Read;
use std::net::{SocketAddr, ToSocketAddrs};
use std::time::Duration;

const MAX_BODY: u64 = 2 * 1024 * 1024;
const MAX_REDIRECTS: usize = 5;

fn with_scheme(url: &str) -> String {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        url.to_string()
    } else {
        format!("https://{url}")
    }
}

pub fn open_url(url: &str) -> Result<String, String> {
    let url = url.trim();
    let lower = url.to_ascii_lowercase();
    let has_scheme = lower.starts_with("http://") || lower.starts_with("https://");
    if !has_scheme && (!url.contains('.') || url.contains(' ') || url.contains('\\')) {
        return Err(format!("URL no válida: '{url}'"));
    }
    let url = with_scheme(url);
    super::system::open_local_path(&url)?;
    Ok(format!("Abriendo {url} en el navegador."))
}

pub fn search_google(query: &str) -> Result<String, String> {
    let url = super::system::google_search_url(query);
    super::system::open_local_path(&url)?;
    Ok(format!("Buscando en Google: «{query}»."))
}

/// Revisa un salto de la descarga. Solo los bloqueos detienen aquí: las
/// confirmaciones de la primera URL las pide quien llama.
fn check_hop(url: &str, cfg: &PolicyCfg) -> Result<Url, String> {
    if let Decision::Block { reason, .. } = classify_url(url, true, &Taint::default(), cfg) {
        return Err(reason);
    }
    let parsed = Url::parse(url).map_err(|e| format!("URL no válida: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err("Solo se permiten direcciones http y https.".into());
    }
    Ok(parsed)
}

/// Basta una dirección local o privada para rechazar el nombre.
fn check_addrs(addrs: &[SocketAddr]) -> Result<(), String> {
    if addrs.is_empty() {
        return Err("El nombre no tiene ninguna dirección.".into());
    }
    if addrs.iter().any(|a| ip_is_forbidden(a.ip())) {
        return Err("No descargo direcciones locales o privadas.".into());
    }
    Ok(())
}

/// Destino absoluto de una redirección.
fn redirect_target(base: &Url, location: &str) -> Result<String, String> {
    base.join(location)
        .map(String::from)
        .map_err(|e| format!("Redirección no válida: {e}"))
}

/// Descarga una URL y devuelve su texto principal (sin HTML).
///
/// Cada salto se vuelve a comprobar y la conexión se fija a las direcciones ya
/// verificadas (sin proxy, que resolvería el nombre por su cuenta).
pub fn fetch_url_text(url: &str, cfg: &PolicyCfg) -> Result<String, String> {
    let mut url = with_scheme(url.trim());
    for _ in 0..=MAX_REDIRECTS {
        let target = check_hop(&url, cfg)?;
        let host = target.host_str().unwrap_or_default().to_string();
        let port = target.port_or_known_default().unwrap_or(443);
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        let addrs: Vec<SocketAddr> = (bare, port)
            .to_socket_addrs()
            .map_err(|e| format!("No se pudo resolver {host}: {e}"))?
            .collect();
        check_addrs(&addrs)?;

        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(5))
            .user_agent(concat!(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Jarvis/",
                env!("CARGO_PKG_VERSION")
            ))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .resolve_to_addrs(&host, &addrs)
            .build()
            .map_err(|e| format!("Cliente HTTP no disponible: {e}"))?;
        let resp = client
            .get(target.clone())
            .send()
            .map_err(|e| format!("No se pudo descargar {url}: {e}"))?;
        let status = resp.status();
        if status.is_redirection() {
            let location = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or("Redirección sin destino")?;
            url = redirect_target(&target, location)?;
            continue;
        }
        if !status.is_success() {
            return Err(format!("La web respondió HTTP {}", status.as_u16()));
        }
        let latin1 = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_ascii_lowercase)
            .is_some_and(|t| t.contains("iso-8859-1") || t.contains("windows-1252"));
        let mut body = Vec::new();
        resp.take(MAX_BODY)
            .read_to_end(&mut body)
            .map_err(|e| format!("Error leyendo la respuesta: {e}"))?;
        let body = if latin1 {
            body.iter().map(|&b| char::from(b)).collect()
        } else {
            String::from_utf8_lossy(&body).into_owned()
        };
        let text = html_to_text(&body);
        if text.trim().is_empty() {
            return Ok("La página no tiene texto legible.".into());
        }
        return Ok(truncate_chars(&text, 4500));
    }
    Err("Demasiadas redirecciones.".into())
}

/// Extrae texto legible de HTML: quita scripts, estilos y etiquetas.
pub fn html_to_text(html: &str) -> String {
    let mut no_scripts = String::with_capacity(html.len());
    // Solo ASCII: así los índices coinciden con los del original.
    let lower = html.to_ascii_lowercase();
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
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&");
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

    #[test]
    fn html_with_chars_that_grow_when_lowercased() {
        let html = "İİİİ<SCRIPT>x</SCRIPT><p>İstanbul ñ</p>";
        assert_eq!(html_to_text(html), "İİİİ İstanbul ñ");
    }

    #[test]
    fn hops_and_addresses_are_checked() {
        let cfg = PolicyCfg::default();
        assert!(check_hop("https://example.com/a", &cfg).is_ok());
        for bad in [
            "http://127.0.0.1/",
            "http://localhost:8080/",
            "http://169.254.169.254/latest",
            "http://[::1]/",
            "file:///etc/passwd",
            "https://www.paypal.com/",
        ] {
            assert!(check_hop(bad, &cfg).is_err(), "{bad}");
        }
        let base = Url::parse("https://example.com/a/b").unwrap();
        let next = redirect_target(&base, "//127.0.0.1/x").unwrap();
        assert!(check_hop(&next, &cfg).is_err());

        let addr = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert!(check_addrs(&[addr("93.184.216.34:443")]).is_ok());
        assert!(check_addrs(&[addr("93.184.216.34:443"), addr("10.0.0.1:443")]).is_err());
        assert!(check_addrs(&[]).is_err());
    }
}
