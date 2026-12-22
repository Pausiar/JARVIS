//! Parada y bloqueo de la ejecución de herramientas.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Control compartido de un turno del agente. Los clones comparten estado.
#[derive(Clone, Default)]
pub struct TurnControl {
    /// El usuario ha pedido parar.
    pub cancel: Arc<AtomicBool>,
    /// Las herramientas están bloqueadas (p. ej. el usuario ha tomado el control).
    pub locked: Arc<AtomicBool>,
    /// El agente está moviendo el ratón o el teclado.
    pub gui_active: Arc<AtomicBool>,
    steer: Arc<Mutex<VecDeque<String>>>,
}

impl TurnControl {
    pub fn stopped(&self) -> bool {
        self.cancel.load(Ordering::SeqCst) || self.locked.load(Ordering::SeqCst)
    }

    /// Añade una indicación del usuario para el turno en curso.
    pub fn push_steer(&self, text: String) {
        self.steer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_back(text);
    }

    /// Retira las indicaciones pendientes, en orden de llegada.
    pub fn take_steer(&self) -> Vec<String> {
        self.steer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }
}
