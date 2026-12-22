//! Parada y bloqueo de la ejecución de herramientas.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static NEXT_TURN: AtomicU64 = AtomicU64::new(1);

/// Control compartido de un turno del agente. Los clones comparten estado.
///
/// Para que el bloqueo sobreviva entre turnos, la aplicación asigna su propio
/// `Arc` a [`TurnControl::locked`].
#[derive(Clone)]
pub struct TurnControl {
    /// Identificador del turno (registro de auditoría).
    pub turn: u64,
    /// El usuario ha pedido parar.
    pub cancel: Arc<AtomicBool>,
    /// Las herramientas están bloqueadas (p. ej. el usuario ha tomado el control).
    pub locked: Arc<AtomicBool>,
    /// El agente está moviendo el ratón o el teclado.
    pub gui_active: Arc<AtomicBool>,
    steer: Arc<Mutex<VecDeque<String>>>,
}

impl Default for TurnControl {
    fn default() -> Self {
        Self {
            turn: NEXT_TURN.fetch_add(1, Ordering::SeqCst),
            cancel: Arc::default(),
            locked: Arc::default(),
            gui_active: Arc::default(),
            steer: Arc::default(),
        }
    }
}

impl TurnControl {
    /// Hay indicaciones del usuario sin atender.
    pub fn has_steer(&self) -> bool {
        !self
            .steer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }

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
