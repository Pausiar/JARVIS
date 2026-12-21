//! Síntesis de voz (TTS). En Windows usa las voces nativas (WinRT) en un hilo
//! dedicado con cola de frases, para poder hablar mientras llega el streaming.

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone)]
pub struct TtsHandle {
    tx: Sender<TtsCommand>,
}

enum TtsCommand {
    Speak(String),
    Stop,
    /// Cambia velocidad, voz e idioma sin reiniciar el hilo de voz.
    Update {
        rate: f32,
        voice_hint: String,
        language: String,
    },
    Shutdown,
}

impl TtsHandle {
    pub fn speak(&self, text: impl Into<String>) {
        let _ = self.tx.send(TtsCommand::Speak(text.into()));
    }

    pub fn stop(&self) {
        let _ = self.tx.send(TtsCommand::Stop);
    }

    /// Aplica nuevos ajustes de voz para las siguientes frases.
    pub fn update(
        &self,
        rate: f32,
        voice_hint: impl Into<String>,
        language: impl Into<String>,
    ) {
        let _ = self.tx.send(TtsCommand::Update {
            rate,
            voice_hint: voice_hint.into(),
            language: language.into(),
        });
    }

    /// Detiene la voz y termina el hilo de TTS.
    pub fn shutdown(&self) {
        let _ = self.tx.send(TtsCommand::Shutdown);
    }
}

/// Arranca el hilo de voz. Llama a `on_speaking(true/false)` cuando empieza o
/// termina de hablar. Devuelve `None` si no hay motor TTS.
pub fn spawn_tts(
    rate: f32,
    voice_hint: String,
    language: String,
    on_speaking: Arc<dyn Fn(bool) + Send + Sync>,
) -> Option<TtsHandle> {
    let (tx, rx) = channel();
    let handle = TtsHandle { tx: tx.clone() };
    let started = std::thread::Builder::new()
        .name("jarvis-tts".into())
        .spawn(move || {
            run_worker(rx, rate, voice_hint, language, on_speaking);
        })
        .is_ok();
    if started {
        Some(handle)
    } else {
        None
    }
}

#[cfg(windows)]
fn run_worker(
    rx: Receiver<TtsCommand>,
    rate: f32,
    voice_hint: String,
    language: String,
    on_speaking: Arc<dyn Fn(bool) + Send + Sync>,
) {
    use tts::{Backends, Tts};

    let mut engine = match Tts::new(Backends::WinRt) {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("TTS no disponible: {e}");
            return;
        }
    };

    // Elegir voz: coincidencia por nombre > idioma configurado > cualquier español.
    let apply_settings = |engine: &mut Tts, rate: f32, voice_hint: &str, language: &str| {
        if let Ok(voices) = engine.voices() {
            let hint = voice_hint.to_lowercase();
            let lang = language.to_lowercase();
            let chosen = voices
                .iter()
                .find(|v| !hint.is_empty() && v.name().to_lowercase().contains(&hint))
                .or_else(|| {
                    voices
                        .iter()
                        .find(|v| !lang.is_empty() && v.language().to_string().to_lowercase().starts_with(&lang))
                })
                .or_else(|| {
                    voices
                        .iter()
                        .find(|v| v.language().to_string().to_lowercase().starts_with("es"))
                });
            if let Some(v) = chosen {
                tracing::info!("Voz TTS: {} ({})", v.name(), v.language());
                let _ = engine.set_voice(v);
            }
        }

        // Velocidad: multiplicador 1.0 = velocidad normal.
        let normal = engine.normal_rate();
        let target = (rate * normal).clamp(engine.min_rate(), engine.max_rate());
        let _ = engine.set_rate(target);
    };
    apply_settings(&mut engine, rate, &voice_hint, &language);

    let mut speaking = false;
    loop {
        match rx.recv_timeout(Duration::from_millis(90)) {
            Ok(TtsCommand::Speak(text)) => {
                let clean = jarvis_core::text::for_speech(&text);
                if !clean.is_empty() {
                    if let Err(e) = engine.speak(clean, false) {
                        tracing::warn!("Error TTS: {e}");
                    }
                }
            }
            Ok(TtsCommand::Stop) => {
                let _ = engine.stop();
            }
            Ok(TtsCommand::Update {
                rate,
                voice_hint,
                language,
            }) => {
                apply_settings(&mut engine, rate, &voice_hint, &language);
            }
            Ok(TtsCommand::Shutdown) => {
                let _ = engine.stop();
                break;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let now = engine.is_speaking().unwrap_or(false);
        if now != speaking {
            speaking = now;
            on_speaking(now);
        }
    }
}

/// Indica si Windows tiene voces TTS disponibles.
#[cfg(windows)]
pub fn engine_available() -> bool {
    tts::Tts::new(tts::Backends::WinRt).is_ok()
}

#[cfg(not(windows))]
pub fn engine_available() -> bool {
    false
}

#[cfg(not(windows))]
fn run_worker(
    _rx: Receiver<TtsCommand>,
    _rate: f32,
    _voice_hint: String,
    _language: String,
    _on_speaking: Arc<dyn Fn(bool) + Send + Sync>,
) {
    tracing::warn!("TTS solo está implementado en Windows");
}
