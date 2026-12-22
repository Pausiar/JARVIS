//! Seguimiento de contenido no fiable y datos sensibles en una petición.

use std::collections::BTreeSet;

#[derive(Default, Clone, Debug)]
pub struct Taint {
    /// Ha entrado contenido externo (web, pantalla, archivos...).
    pub untrusted: bool,
    /// Se han leído datos privados del usuario.
    pub sensitive: bool,
    seen_urls: BTreeSet<String>,
}

impl Taint {
    /// Estado inicial a partir de la orden del usuario.
    pub fn for_input(_text: &str) -> Self {
        // Sin implementar: se asume lo peor.
        Self {
            untrusted: true,
            sensitive: true,
            seen_urls: BTreeSet::new(),
        }
    }

    /// Incorpora la salida de una herramienta.
    pub fn absorb(&mut self, _tool: &str, _output: &str) {
        self.untrusted = true;
        self.sensitive = true;
    }

    /// Si la URL ya apareció en la orden o en una salida anterior.
    pub fn has_seen_url(&self, url: &str) -> bool {
        self.seen_urls.contains(url)
    }
}
