//! Detección de que el usuario toma el control con el ratón o el teclado.

use std::collections::VecDeque;

/// Entrada física (no generada por JARVIS).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalInput {
    Move { dx: i32, dy: i32 },
    Click,
    Esc,
}

/// Ventana de tiempo para acumular movimiento y para la doble pulsación de Esc.
const WINDOW_MS: u64 = 500;
/// Recorrido (diagonal del área visitada) que cuenta como intención.
const MOVE_PX: i64 = 40;
const MAX_SAMPLES: usize = 4096;

#[derive(Default, Debug)]
pub struct Takeover {
    /// Posiciones relativas recientes: (instante, x, y).
    path: VecDeque<(u64, i64, i64)>,
    pos: (i64, i64),
    last_esc: Option<u64>,
}

impl Takeover {
    /// `true` si hay que detener al agente. `armed`: el agente está actuando.
    ///
    /// La doble pulsación de Esc detiene siempre, esté armado o no. El llamante
    /// no debe reenviar las repeticiones automáticas de una tecla mantenida.
    pub fn feed(&mut self, ev: PhysicalInput, now_ms: u64, armed: bool) -> bool {
        if !armed {
            self.path.clear();
        }
        match ev {
            PhysicalInput::Esc => {
                let double = self
                    .last_esc
                    .is_some_and(|t| now_ms.saturating_sub(t) <= WINDOW_MS);
                self.last_esc = Some(now_ms);
                double
            }
            PhysicalInput::Click => armed,
            PhysicalInput::Move { dx, dy } => armed && self.moved(dx, dy, now_ms),
        }
    }

    fn moved(&mut self, dx: i32, dy: i32, now: u64) -> bool {
        while self
            .path
            .front()
            .is_some_and(|&(t, _, _)| now.saturating_sub(t) > WINDOW_MS)
            || self.path.len() >= MAX_SAMPLES
        {
            self.path.pop_front();
        }
        if self.path.is_empty() {
            self.path.push_back((now, self.pos.0, self.pos.1));
        }
        self.pos.0 = self.pos.0.saturating_add(dx.into());
        self.pos.1 = self.pos.1.saturating_add(dy.into());
        self.path.push_back((now, self.pos.0, self.pos.1));

        // El temblor oscila en pocos píxeles: se mide el área, no la suma de pasos.
        let (mut x0, mut x1, mut y0, mut y1) = (i64::MAX, i64::MIN, i64::MAX, i64::MIN);
        for &(_, x, y) in &self.path {
            x0 = x0.min(x);
            x1 = x1.max(x);
            y0 = y0.min(y);
            y1 = y1.max(y);
        }
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let hit = w.saturating_mul(w).saturating_add(h.saturating_mul(h)) >= MOVE_PX * MOVE_PX;
        if hit {
            self.path.clear();
        }
        hit
    }
}
