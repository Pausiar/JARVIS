//! Análisis de comandos de PowerShell.

use crate::paths::Access;
use crate::{Decision, PathFacts, PolicyCfg};

/// Comando analizado y aceptado por [`parse`].
#[derive(Clone, Debug)]
pub struct ParsedCommand {
    text: String,
    paths: Vec<(String, Access)>,
}

impl ParsedCommand {
    /// Comando reconstruido, que es el único que debe ejecutarse.
    pub fn render(&self) -> String {
        self.text.clone()
    }

    /// Rutas que toca el comando, con el acceso de cada una.
    pub fn paths(&self) -> Vec<(String, Access)> {
        self.paths.clone()
    }
}

pub fn parse(_cmd: &str) -> Result<ParsedCommand, Decision> {
    Err(Decision::block(
        "no_implementado",
        "Análisis de PowerShell no disponible.",
    ))
}

/// `paths` va en el mismo orden que [`ParsedCommand::paths`].
pub fn classify_command(_c: &ParsedCommand, _paths: &[PathFacts], _cfg: &PolicyCfg) -> Decision {
    Decision::block(
        "no_implementado",
        "Clasificación de comandos no disponible.",
    )
}
