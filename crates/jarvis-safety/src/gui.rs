//! Teclado, ratón y lanzamiento de aplicaciones.

use crate::{Decision, Facts, PolicyCfg};

fn pending() -> Decision {
    Decision::block(
        "no_implementado",
        "Clasificación de interfaz no disponible.",
    )
}

pub fn classify_keys(_combo: &str, _f: &Facts, _cfg: &PolicyCfg) -> Decision {
    pending()
}

pub fn classify_text(_text: &str, _f: &Facts, _cfg: &PolicyCfg) -> Decision {
    pending()
}

/// Clasifica el clic descrito por `f.click`.
pub fn classify_click(_f: &Facts, _cfg: &PolicyCfg) -> Decision {
    pending()
}

pub fn classify_app(_query: &str, _resolved: Option<&str>, _cfg: &PolicyCfg) -> Decision {
    pending()
}
