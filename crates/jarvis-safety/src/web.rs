//! URLs y direcciones de red.

use std::net::IpAddr;

use crate::{Decision, PolicyCfg, Taint};

/// `for_fetch` indica que la descarga la hace JARVIS (no el navegador).
pub fn classify_url(_url: &str, _for_fetch: bool, _t: &Taint, _cfg: &PolicyCfg) -> Decision {
    Decision::block("no_implementado", "Clasificación de URLs no disponible.")
}

/// Direcciones a las que nunca se debe conectar (locales, privadas...).
pub fn ip_is_forbidden(_ip: IpAddr) -> bool {
    true
}
