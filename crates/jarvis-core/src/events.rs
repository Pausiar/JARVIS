//! Eventos que el núcleo envía a la interfaz (o a cualquier consumidor).

use tokio::sync::mpsc::UnboundedSender;

pub use jarvis_safety::Risk;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistantState {
    /// Presentado y esperando (wake word activo).
    Idle,
    /// Ha oído la wake word y espera una orden.
    Listening,
    /// Grabando con push-to-talk.
    Recording,
    /// Pensando / ejecutando herramientas.
    Thinking,
    /// Hablando por TTS.
    Speaking,
}

impl AssistantState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "EN ESPERA",
            Self::Listening => "ESCUCHANDO",
            Self::Recording => "GRABANDO",
            Self::Thinking => "PROCESANDO",
            Self::Speaking => "HABLANDO",
        }
    }

    pub fn code(&self) -> u8 {
        match self {
            Self::Idle => 0,
            Self::Listening => 1,
            Self::Recording => 2,
            Self::Thinking => 3,
            Self::Speaking => 4,
        }
    }

    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Listening,
            2 => Self::Recording,
            3 => Self::Thinking,
            4 => Self::Speaking,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ProviderStatus {
    /// "Nube · GitHub" / "Local · Ollama"
    pub label: String,
    pub available: bool,
    pub detail: String,
}

/// Señales para el cursor fantasma (píxeles físicos de pantalla).
#[derive(Clone, Copy, Debug)]
pub enum CursorCue {
    Fly { x: i32, y: i32 },
    Hit,
    Miss,
}

#[derive(Clone, Debug)]
pub enum AppEvent {
    Cursor(CursorCue),
    State(AssistantState),
    /// Fragmento de texto generado por el LLM (streaming).
    Delta(String),
    /// Respuesta final (sustituye al texto en streaming).
    Response {
        text: String,
        tools: Vec<String>,
        cancelled: bool,
    },
    /// Línea de actividad ("Ejecutando open_app…").
    Status(String),
    Error(String),
    /// Transcripción de voz que se ha enviado como orden.
    Transcript(String),
    /// El agente pide permiso para ejecutar una herramienta peligrosa.
    ConfirmRequest {
        id: u64,
        tool: String,
        /// Frase corta que describe la acción.
        summary: String,
        /// Argumentos o detalles completos.
        detail: String,
        risk: Risk,
        /// Si puede aprobarse de viva voz.
        voice_ok: bool,
    },
    ConfirmClosed {
        id: u64,
    },
    /// Nivel de entrada de micrófono (0.0 – 1.0).
    Level(f32),
    Providers(Vec<ProviderStatus>),
    Notice(String),
    /// La ejecución se ha detenido (parada del usuario, toma de control...).
    Stopped {
        reason: String,
    },
    /// Las herramientas quedan bloqueadas (`true`) o se liberan.
    ToolsLocked(bool),
}

/// Emisor clonable de eventos.
#[derive(Clone)]
pub struct Events {
    tx: UnboundedSender<AppEvent>,
}

impl Events {
    pub fn new(tx: UnboundedSender<AppEvent>) -> Self {
        Self { tx }
    }

    pub fn emit(&self, event: AppEvent) {
        let _ = self.tx.send(event);
    }

    pub fn delta(&self, text: impl Into<String>) {
        let text = text.into();
        if !text.is_empty() {
            self.emit(AppEvent::Delta(text));
        }
    }

    pub fn status(&self, text: impl Into<String>) {
        self.emit(AppEvent::Status(text.into()));
    }

    pub fn state(&self, state: AssistantState) {
        self.emit(AppEvent::State(state));
    }
}
