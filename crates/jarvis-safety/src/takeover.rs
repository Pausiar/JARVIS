//! Detección de que el usuario toma el control con el ratón o el teclado.

/// Entrada física (no generada por JARVIS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalInput {
    Move { dx: i32, dy: i32 },
    Click,
    Esc,
}

#[derive(Default, Debug)]
pub struct Takeover {}

impl Takeover {
    /// `true` si hay que detener al agente. `armed`: el agente está actuando.
    pub fn feed(&mut self, _ev: PhysicalInput, _now_ms: u64, armed: bool) -> bool {
        // Sin implementar: cualquier entrada física detiene.
        armed
    }
}
