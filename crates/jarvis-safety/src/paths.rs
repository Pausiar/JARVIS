//! Rutas: normalización y clasificación de accesos a archivos.

use crate::{Decision, KnownDirs, PathFacts, PolicyCfg};

/// Tipo de acceso que se pretende sobre una ruta.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Read,
    Create,
    Overwrite,
    Delete,
    MoveFrom,
    Execute,
}

/// Ruta Windows absoluta y canónica a partir del texto recibido.
pub fn normalize(_raw: &str, _dirs: &KnownDirs) -> Result<String, Decision> {
    Err(crate::Decision::block(
        "no_implementado",
        "Normalización de rutas no disponible.",
    ))
}

pub fn classify(_f: &PathFacts, _access: Access, _cfg: &PolicyCfg) -> Decision {
    Decision::block("no_implementado", "Clasificación de rutas no disponible.")
}
