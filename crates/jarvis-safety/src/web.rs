//! URLs y direcciones de red.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::redact::fold;
use crate::{Decision, PolicyCfg, Risk, Taint};

/// Dominios de pago: se bloquean ellos y sus subdominios.
const PAYMENT_DOMAINS: &[&str] = &[
    "paypal.com",
    "paypal.me",
    "paypalobjects.com",
    "venmo.com",
    "cash.app",
    "revolut.me",
    "redsys.es",
    "checkout.stripe.com",
    "buy.stripe.com",
    "donate.stripe.com",
    "pay.stripe.com",
    "pay.google.com",
    "payments.google.com",
    "shop.app",
    "adyen.com",
    "2checkout.com",
    "buy.paddle.com",
];

/// Primera etiqueta de un host que delata una pasarela (`pay.ejemplo.com`).
const PAYMENT_LABELS: &[&str] = &[
    "checkout", "pay", "payment", "payments", "pago", "pagos", "buy",
];

const PAYMENT_SEGMENTS: &[&str] = &[
    "checkout",
    "checkouts",
    "payment",
    "pay",
    "pago",
    "pagar",
    "paiement",
    "buy",
    "handle-buy-box",
];

struct Url {
    host: String,
    ip: Option<IpAddr>,
    path: String,
    query: String,
    fragment: String,
}

fn bad(reason: &str) -> Decision {
    Decision::block("url_no_valida", reason)
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Número de una parte IPv4 al estilo de los navegadores (decimal, octal, hex).
fn ipv4_number(s: &str) -> Option<u64> {
    let (digits, radix) = if let Some(h) = s.strip_prefix("0x") {
        (h, 16)
    } else if s.len() > 1 && s.starts_with('0') {
        (&s[1..], 8)
    } else {
        (s, 10)
    };
    if digits.is_empty() {
        return (radix != 10).then_some(0);
    }
    if !digits.chars().all(|c| c.is_digit(radix)) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

/// `Ok(None)` si es un nombre; `Err` si parece una IP pero no es válida.
fn parse_ipv4(host: &str) -> Result<Option<Ipv4Addr>, Decision> {
    let parts: Vec<&str> = host.split('.').collect();
    let last = parts.last().copied().unwrap_or("");
    let numeric = (!last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()))
        || (last.starts_with("0x") && last[2..].bytes().all(|b| b.is_ascii_hexdigit()));
    if !numeric {
        return Ok(None);
    }
    let err = || bad("Dirección IP no válida.");
    if parts.len() > 4 {
        return Err(err());
    }
    let nums = parts
        .iter()
        .map(|p| ipv4_number(p))
        .collect::<Option<Vec<_>>>()
        .ok_or_else(err)?;
    let (tail, head) = nums.split_last().ok_or_else(err)?;
    let tail_bits = 8 * (4 - head.len() as u32);
    if head.iter().any(|&n| n > 255) || *tail >= 1u64 << tail_bits {
        return Err(err());
    }
    let mut v = *tail;
    for (i, &n) in head.iter().enumerate() {
        v |= n << (24 - 8 * i);
    }
    Ok(Some(Ipv4Addr::from(v as u32)))
}

fn host_char_ok(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '.' | '-' | '_')
        || (c.is_alphabetic()
            && matches!(u32::from(c),
                0xc0..=0x24f | 0x370..=0x4ff | 0x3040..=0x30ff | 0x4e00..=0x9fff | 0xac00..=0xd7af))
}

fn normalize_host(raw: &str) -> Result<String, Decision> {
    let decoded = percent_decode(raw);
    let mut host = String::new();
    for c in decoded.chars() {
        match c {
            '\u{3002}' | '\u{ff0e}' | '\u{ff61}' => host.push('.'),
            // Los navegadores la tratan como «s» («paypal.ſ…»).
            'ſ' => host.push('s'),
            '\u{ff01}'..='\u{ff5e}' => {
                host.extend(char::from_u32(u32::from(c) - 0xfee0).map(|c| c.to_ascii_lowercase()))
            }
            '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}' => {}
            c => host.extend(c.to_lowercase()),
        }
    }
    let host = host.trim_end_matches('.').to_string();
    if host.is_empty()
        || host.starts_with('.')
        || host.contains("..")
        || !host.chars().all(host_char_ok)
    {
        return Err(bad("El nombre del servidor no es válido."));
    }
    Ok(host)
}

/// Analiza una URL web. Sin esquema se asume `https`, como hace el ejecutor.
fn parse(raw: &str) -> Result<Url, Decision> {
    let raw = raw.trim();
    if raw.chars().any(char::is_control) || raw.len() > 8192 {
        return Err(bad("La URL contiene caracteres no permitidos."));
    }
    let s = raw.replace('\\', "/");
    let lower = s.to_ascii_lowercase();
    let rest = if lower.starts_with("http:") || lower.starts_with("https:") {
        let after = &s[s.find(':').unwrap_or(0) + 1..];
        if !after.starts_with("//") {
            return Err(bad("La URL está mal formada."));
        }
        after.trim_start_matches('/')
    } else {
        // «servidor:8080/x» es un puerto; cualquier otro «algo:» es un esquema.
        let head = &s[..s.find(['/', '?', '#']).unwrap_or(s.len())];
        if let Some((_, after)) = head.split_once(':') {
            if after.is_empty() || !after.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Decision::block(
                    "esquema_no_permitido",
                    "Solo se permiten direcciones http y https.",
                ));
            }
        }
        if !head.contains('.') || s.contains(' ') {
            return Err(bad("No es una dirección web."));
        }
        s.as_str()
    };

    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err(Decision::block(
            "url_con_credenciales",
            "No abro URLs con usuario incrustado: suelen ocultar el destino real.",
        ));
    }
    if authority.contains(' ') {
        return Err(bad("El nombre del servidor no es válido."));
    }
    let port_ok = |p: &str| {
        p.is_empty() || (p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u16>().is_ok())
    };

    let (host, ip) = if let Some(v6) = authority.strip_prefix('[') {
        let (addr, after) = v6
            .split_once(']')
            .ok_or_else(|| bad("Dirección IPv6 no válida."))?;
        let ip: Ipv6Addr = addr.parse().map_err(|_| bad("Dirección IPv6 no válida."))?;
        if !(after.is_empty() || after.strip_prefix(':').is_some_and(port_ok)) {
            return Err(bad("Puerto no válido."));
        }
        (ip.to_string(), Some(IpAddr::V6(ip)))
    } else {
        let (host, port) = authority.rsplit_once(':').unwrap_or((authority, ""));
        if !port_ok(port) {
            return Err(bad("Puerto no válido."));
        }
        let host = normalize_host(host)?;
        match parse_ipv4(&host)? {
            Some(ip) => (ip.to_string(), Some(IpAddr::V4(ip))),
            None => (host, None),
        }
    };

    let (tail, fragment) = tail.split_once('#').unwrap_or((tail, ""));
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    Ok(Url {
        host,
        ip,
        path: path.to_string(),
        query: query.to_string(),
        fragment: fragment.to_string(),
    })
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|p| p.ends_with('.'))
}

fn is_payment(u: &Url) -> bool {
    let labels: Vec<&str> = u.host.split('.').collect();
    let gateway_label = u.ip.is_none()
        && labels.len() >= 3
        && (PAYMENT_LABELS.contains(&labels[0])
            || (labels[0] == "www" && labels.len() >= 4 && PAYMENT_LABELS.contains(&labels[1])));
    let amazon_pay =
        labels.len() >= 3 && matches!(labels[0], "pay" | "payments") && labels[1] == "amazon";
    if gateway_label || amazon_pay || PAYMENT_DOMAINS.iter().any(|d| domain_matches(&u.host, d)) {
        return true;
    }
    [&u.path, &u.fragment].iter().any(|p| {
        percent_decode(p).replace('\\', "/").split('/').any(|seg| {
            let seg = fold(seg);
            let seg = seg.split([';', '?', '&']).next().unwrap_or("");
            let seg = seg.split('.').next().unwrap_or("").trim();
            PAYMENT_SEGMENTS.contains(&seg)
                || seg.starts_with("checkout-")
                || seg.starts_with("checkout_")
                || seg.ends_with("-checkout")
        })
    })
}

/// Si la dirección lleva a un pago o a un host bloqueado por el usuario.
pub(crate) fn is_payment_url(url: &str, cfg: &PolicyCfg) -> bool {
    parse(url).is_ok_and(|u| is_payment(&u) || is_extra_blocked(&u, cfg))
}

fn is_extra_blocked(u: &Url, cfg: &PolicyCfg) -> bool {
    cfg.extra_blocked_hosts.iter().any(|entry| {
        let e = entry.trim().to_lowercase();
        let e = e.split_once("://").map_or(e.as_str(), |(_, r)| r);
        let e = e.split(['/', ':']).next().unwrap_or("");
        let e = e.trim_start_matches("*.").trim_matches('.');
        !e.is_empty() && domain_matches(&u.host, e)
    })
}

fn is_local_name(host: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        "localhost",
        "localdomain",
        "local",
        "internal",
        "intranet",
        "lan",
        "home.arpa",
        "corp",
        "nip.io",
        "sslip.io",
        "xip.io",
        "localtest.me",
        "lvh.me",
    ];
    // Un nombre sin punto solo se resuelve en la red local.
    !host.contains('.') || SUFFIXES.iter().any(|s| domain_matches(host, s))
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_multicast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 100 && (64..128).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && (b == 18 || b == 19))
        // Plataforma de Azure.
        || ip.octets() == [168, 63, 129, 16]
}

/// Direcciones a las que nunca se debe conectar (locales, privadas...).
pub fn ip_is_forbidden(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let embedded = |hi: u16, lo: u16| Ipv4Addr::from((u32::from(hi) << 16) | u32::from(lo));
            // IPv4 mapeada.
            if s[..5] == [0; 5] && s[5] == 0xffff {
                return forbidden_v4(embedded(s[6], s[7]));
            }
            // NAT64.
            if s[..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return forbidden_v4(embedded(s[6], s[7]));
            }
            // 6to4.
            if s[0] == 0x2002 {
                return forbidden_v4(embedded(s[1], s[2]));
            }
            // Solo el espacio global unicast (2000::/3), sin Teredo ni documentación.
            (s[0] & 0xe000) != 0x2000 || (s[0] == 0x2001 && (s[1] == 0 || s[1] == 0x0db8))
        }
    }
}

/// Datos de la URL que no ha escrito el usuario y podrían llevarse algo fuera.
fn carries_new_data(u: &Url, t: &Taint) -> bool {
    let google = domain_matches(&u.host, "google.com") && u.path == "/search";
    let path_data = !google
        && u.path
            .split('/')
            .any(|s| !s.is_empty() && !t.user_said(&percent_decode(s)));
    let query_data = u.query.split('&').filter(|p| !p.is_empty()).any(|p| {
        let (k, v) = p.split_once('=').unwrap_or(("", p));
        let v = percent_decode(&v.replace('+', " "));
        k.len() > 24 || !t.user_said(&v)
    });
    let fragment_data = !u.fragment.is_empty() && !t.user_said(&percent_decode(&u.fragment));
    // Datos escondidos en subdominios.
    let labels: Vec<&str> = u.host.split('.').collect();
    let host_data = u.ip.is_none()
        && !t.has_seen_url(&u.host)
        && !t.user_said(&u.host)
        && (labels.iter().any(|l| l.len() > 30)
            || (t.untrusted && labels.len() >= 3 && labels[0] != "www"));
    path_data || query_data || fragment_data || host_data
}

/// `for_fetch` indica que la descarga la hace JARVIS (no el navegador).
///
/// Para descargas, el llamante debe además comprobar con [`ip_is_forbidden`]
/// las direcciones resueltas y volver a clasificar cada redirección.
pub fn classify_url(url: &str, for_fetch: bool, t: &Taint, cfg: &PolicyCfg) -> Decision {
    let u = match parse(url) {
        Ok(u) => u,
        Err(d) => return d,
    };
    if is_extra_blocked(&u, cfg) {
        return Decision::block(
            "host_bloqueado",
            "Ese sitio está bloqueado en la configuración.",
        );
    }
    if is_payment(&u) {
        return Decision::block(
            "pagos",
            "Es una página de pago. Las compras y pagos los haces tú.",
        );
    }
    if for_fetch
        && (u.ip.is_some_and(ip_is_forbidden) || (u.ip.is_none() && is_local_name(&u.host)))
    {
        return Decision::block("red_local", "No descargo direcciones locales o privadas.");
    }
    if t.sensitive && !t.has_seen_url(url) && carries_new_data(&u, t) {
        return Decision::confirm(
            Risk::High,
            "exfiltracion",
            "Tras leer datos privados, esta dirección enviaría información a un sitio externo.",
        );
    }
    Decision::Allow
}
