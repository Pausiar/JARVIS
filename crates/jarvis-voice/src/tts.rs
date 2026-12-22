//! Síntesis de voz (TTS) en un hilo dedicado con cola de frases, para poder
//! hablar mientras llega el streaming de la respuesta.
//!
//! Motor `"neural"` (por defecto): Supertonic 3 local en CPU (más humano).
//! Motor `"system"`: voces nativas de Windows (WinRT). Si el neuronal falla
//! (modelo ausente sin internet, altavoz ocupado...), se usa el del sistema.

use crate::neural::{
    ensure_neural_model, is_current, neural_model_dir, neural_model_present, AudioPlayer,
    NeuralEngine, DEFAULT_NEURAL_VOICE, MODEL_DOWNLOAD_MB,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Ajustes del motor de voz (se pueden cambiar en caliente).
#[derive(Clone, Debug)]
pub struct TtsSettings {
    /// `"neural"` (Supertonic 3 local) o `"system"` (voces de Windows).
    pub engine: String,
    pub rate: f32,
    /// Voz neuronal `M1`..`M5`/`F1`..`F5`; para el sistema, parte del nombre.
    pub voice: String,
    pub language: String,
    pub models_root: PathBuf,
}

impl TtsSettings {
    pub fn use_neural(&self) -> bool {
        !self.engine.trim().eq_ignore_ascii_case("system")
    }
}

#[derive(Clone)]
pub struct TtsHandle {
    tx: Sender<TtsCommand>,
    worker: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
    cancel: Arc<AtomicBool>,
    /// Sube con cada `stop()`; invalida todo lo pedido antes.
    stop_generation: Arc<AtomicU64>,
}

enum TtsCommand {
    /// Frase y generación de parada en la que se pidió.
    Speak(String, u64),
    Stop,
    /// Cambia motor, velocidad, voz e idioma sin reiniciar el hilo de voz.
    Update(TtsSettings),
    Shutdown,
}

impl TtsHandle {
    pub fn speak(&self, text: impl Into<String>) {
        let generation = self.stop_generation.load(Ordering::SeqCst);
        let _ = self.tx.send(TtsCommand::Speak(text.into(), generation));
    }

    pub fn stop(&self) {
        // Primero el contador: el audio calla ya, aunque el hilo esté sintetizando.
        self.stop_generation.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(TtsCommand::Stop);
    }

    /// Aplica nuevos ajustes de voz para las siguientes frases.
    pub fn update(&self, settings: TtsSettings) {
        let _ = self.tx.send(TtsCommand::Update(settings));
    }

    /// Detiene la voz y termina el hilo de TTS, esperando a que se libere el
    /// motor (necesario antes de cerrar el proceso: ONNX no admite una salida
    /// brusca mientras carga).
    pub fn shutdown(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.stop();
        let _ = self.tx.send(TtsCommand::Shutdown);
        let handle = self.worker.lock().ok().and_then(|mut g| g.take());
        if let Some(h) = handle {
            if h.thread().id() != std::thread::current().id() {
                let _ = h.join();
            }
        }
    }
}

/// Arranca el hilo de voz. Llama a `on_speaking(true/false)` cuando empieza o
/// termina de hablar, y a `on_status` para informar de descargas/carga/errores.
pub fn spawn_tts(
    settings: TtsSettings,
    on_speaking: Arc<dyn Fn(bool) + Send + Sync>,
    on_status: Arc<dyn Fn(String) + Send + Sync>,
) -> Option<TtsHandle> {
    let (tx, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_worker = cancel.clone();
    let stop_generation = Arc::new(AtomicU64::new(0));
    let stop_generation_worker = stop_generation.clone();
    let worker = Arc::new(Mutex::new(None));
    let worker_slot = worker.clone();
    let thread = std::thread::Builder::new()
        .name("jarvis-tts".into())
        .spawn(move || {
            run_worker(
                rx,
                settings,
                on_speaking,
                on_status,
                cancel_worker,
                stop_generation_worker,
            );
        })
        .ok()?;
    *worker_slot.lock().unwrap() = Some(thread);
    Some(TtsHandle {
        tx,
        worker,
        cancel,
        stop_generation,
    })
}

struct NeuralRuntime {
    engine: NeuralEngine,
    player: AudioPlayer,
}

enum NeuralState {
    /// Aún no cargado (se carga al arrancar si el modelo existe, o al hablar).
    Unloaded,
    Ready(Box<NeuralRuntime>),
    Failed(String),
}

type StatusFn = Arc<dyn Fn(String) + Send + Sync>;

fn load_neural(
    settings: &TtsSettings,
    on_status: &StatusFn,
    cancel: &AtomicBool,
    stop_generation: &Arc<AtomicU64>,
) -> NeuralState {
    let root = &settings.models_root;
    if !neural_model_present(root) {
        on_status(format!(
            "Descargando el modelo de voz neuronal (~{MODEL_DOWNLOAD_MB} MB, solo la primera vez)…"
        ));
        if let Err(e) = ensure_neural_model(root, on_status.as_ref(), cancel) {
            tracing::warn!("No se pudo descargar el modelo de voz: {e:#}");
            return NeuralState::Failed(format!("descarga del modelo: {e}"));
        }
    }
    on_status("Cargando la voz neuronal…".into());
    match NeuralEngine::load(&neural_model_dir(root)) {
        Ok(engine) => {
            let sr = engine.sample_rate();
            match AudioPlayer::with_stop_generation(sr, stop_generation.clone()) {
                Ok(player) => {
                    let name = player.device_name().to_string();
                    tracing::info!("Voz neuronal lista (Supertonic 3, {sr} Hz, altavoz: {name})");
                    on_status(format!("Voz neuronal lista (Supertonic 3 · altavoz: {name})."));
                    NeuralState::Ready(Box::new(NeuralRuntime { engine, player }))
                }
                Err(e) => {
                    tracing::warn!("Altavoz no disponible para la voz neuronal: {e:#}");
                    NeuralState::Failed(format!("altavoz: {e}"))
                }
            }
        }
        Err(e) => {
            tracing::warn!("No se pudo cargar la voz neuronal: {e:#}");
            NeuralState::Failed(format!("carga del modelo: {e}"))
        }
    }
}

fn apply_update(
    new: TtsSettings,
    settings: &mut TtsSettings,
    neural: &mut NeuralState,
    system: &mut Option<SystemEngine>,
) {
    let engine_changed = new.use_neural() != settings.use_neural() || new.engine != settings.engine;
    *settings = new.clone();
    if let Some(s) = system.as_mut() {
        s.apply(&new);
    }
    if engine_changed {
        if let NeuralState::Ready(rt) = neural {
            rt.player.clear();
        }
        *neural = NeuralState::Unloaded;
        tracing::info!(
            "Motor TTS cambiado a '{}'; estado neuronal: '{}'",
            new.engine,
            new.voice
        );
    }
}

fn run_worker(
    rx: Receiver<TtsCommand>,
    mut settings: TtsSettings,
    on_speaking: Arc<dyn Fn(bool) + Send + Sync>,
    on_status: StatusFn,
    cancel: Arc<AtomicBool>,
    stop_generation: Arc<AtomicU64>,
) {
    let mut neural = NeuralState::Unloaded;
    let mut system: Option<SystemEngine> = None;
    let mut system_tried = false;
    let mut speaking = false;

    // Precarga en segundo plano si el modelo ya está descargado.
    if settings.use_neural() && neural_model_present(&settings.models_root) {
        neural = load_neural(&settings, &on_status, &cancel, &stop_generation);
        if cancel.load(Ordering::Relaxed) {
            return;
        }
        if let NeuralState::Failed(e) = &neural {
            on_status(format!(
                "Voz neuronal no disponible ({e}); se usará la voz del sistema."
            ));
        }
    }

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(90)) {
            Ok(TtsCommand::Speak(text, generation)) => {
                // Se vuelve a consultar tras cada paso lento: `stop()` llega
                // desde otro hilo mientras este está ocupado.
                let current = || is_current(generation, stop_generation.load(Ordering::SeqCst));
                if !current() {
                    continue;
                }
                let clean = jarvis_core::text::for_speech(&text);
                if clean.is_empty() {
                    continue;
                }
                let mut handled = false;
                if settings.use_neural() {
                    if matches!(neural, NeuralState::Unloaded) {
                        on_status("Preparando la voz neuronal…".into());
                        neural = load_neural(&settings, &on_status, &cancel, &stop_generation);
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        if let NeuralState::Failed(e) = &neural {
                            on_status(format!(
                                "Voz neuronal no disponible ({e}); se usará la voz del sistema."
                            ));
                        }
                        if !current() {
                            continue;
                        }
                    }
                    if let NeuralState::Ready(rt) = &neural {
                        if !speaking {
                            speaking = true;
                            on_speaking(true);
                        }
                        match rt.engine.synthesize(
                            &clean,
                            &settings.voice,
                            settings.rate,
                            &settings.language,
                        ) {
                            Ok(pcm) => {
                                rt.player.enqueue_for(&pcm, generation);
                                handled = true;
                            }
                            Err(e) => {
                                tracing::warn!("Fallo de la voz neuronal: {e:#}");
                                on_status(format!(
                                    "Fallo de la voz neuronal ({e}); usando la voz del sistema."
                                ));
                            }
                        }
                    }
                }
                if !handled && current() {
                    if !system_tried {
                        system_tried = true;
                        system = new_system(&settings, &on_status);
                    }
                    if let Some(sys) = system.as_mut() {
                        if let Err(e) = sys.speak(&clean) {
                            tracing::warn!("Error TTS del sistema: {e}");
                        }
                        // `speak` sintetiza de forma bloqueante en WinRT.
                        if !current() {
                            sys.stop();
                        }
                    }
                }
            }
            Ok(TtsCommand::Stop) => {
                // Las frases pendientes caducan solas por su generación; las
                // pedidas después del `stop()` se conservan.
                if let NeuralState::Ready(rt) = &neural {
                    rt.player.clear();
                }
                if let Some(sys) = system.as_mut() {
                    sys.stop();
                }
                if speaking {
                    speaking = false;
                    on_speaking(false);
                }
            }
            Ok(TtsCommand::Update(new)) => {
                apply_update(new, &mut settings, &mut neural, &mut system);
            }
            Ok(TtsCommand::Shutdown) => break,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        let neural_now = matches!(&neural, NeuralState::Ready(rt) if rt.player.is_playing());
        let sys_now = system.as_ref().map(|s| s.is_speaking()).unwrap_or(false);
        let now = neural_now || sys_now;
        if now != speaking {
            speaking = now;
            on_speaking(now);
        }
    }
    // También al salir por `cancel`: no dejar la voz del sistema sonando.
    if let Some(sys) = system.as_mut() {
        sys.stop();
    }
}

#[cfg(windows)]
struct SystemEngine {
    engine: tts::Tts,
}

#[cfg(windows)]
fn new_system(settings: &TtsSettings, on_status: &StatusFn) -> Option<SystemEngine> {
    use tts::{Backends, Tts};
    match Tts::new(Backends::WinRt) {
        Ok(engine) => {
            let mut s = SystemEngine { engine };
            s.apply(settings);
            Some(s)
        }
        Err(e) => {
            tracing::warn!("TTS no disponible: {e}");
            on_status("No hay voces TTS del sistema disponibles.".into());
            None
        }
    }
}

#[cfg(windows)]
impl SystemEngine {
    fn apply(&mut self, settings: &TtsSettings) {
        // Elegir voz: coincidencia por nombre > idioma configurado > cualquier español.
        if let Ok(voices) = self.engine.voices() {
            let hint = settings.voice.to_lowercase();
            let lang = settings.language.to_lowercase();
            let chosen = voices
                .iter()
                .find(|v| !hint.is_empty() && v.name().to_lowercase().contains(&hint))
                .or_else(|| {
                    voices.iter().find(|v| {
                        !lang.is_empty()
                            && v.language()
                                .to_string()
                                .to_lowercase()
                                .starts_with(&lang)
                    })
                })
                .or_else(|| {
                    voices
                        .iter()
                        .find(|v| v.language().to_string().to_lowercase().starts_with("es"))
                });
            if let Some(v) = chosen {
                tracing::info!("Voz TTS del sistema: {} ({})", v.name(), v.language());
                let _ = self.engine.set_voice(v);
            }
        }
        // Velocidad: multiplicador 1.0 = velocidad normal.
        let normal = self.engine.normal_rate();
        let target = (settings.rate * normal).clamp(self.engine.min_rate(), self.engine.max_rate());
        let _ = self.engine.set_rate(target);
    }

    fn speak(&mut self, text: &str) -> Result<(), String> {
        self.engine
            .speak(text.to_string(), false)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn stop(&mut self) {
        let _ = self.engine.stop();
    }

    fn is_speaking(&self) -> bool {
        self.engine.is_speaking().unwrap_or(false)
    }
}

#[cfg(not(windows))]
struct SystemEngine;

#[cfg(not(windows))]
fn new_system(_settings: &TtsSettings, _on_status: &StatusFn) -> Option<SystemEngine> {
    tracing::warn!("El TTS del sistema solo está disponible en Windows");
    None
}

#[cfg(not(windows))]
impl SystemEngine {
    fn apply(&mut self, _settings: &TtsSettings) {}
    fn speak(&mut self, _text: &str) -> Result<(), String> {
        Ok(())
    }
    fn stop(&mut self) {}
    fn is_speaking(&self) -> bool {
        false
    }
}

/// Indica si Windows tiene voces TTS del sistema disponibles.
#[cfg(windows)]
pub fn engine_available() -> bool {
    tts::Tts::new(tts::Backends::WinRt).is_ok()
}

#[cfg(not(windows))]
pub fn engine_available() -> bool {
    false
}

/// Texto corto del estado del motor neuronal para `--doctor`.
pub fn neural_status(models_root: &std::path::Path) -> String {
    let dir = neural_model_dir(models_root);
    if neural_model_present(models_root) {
        format!("Supertonic 3 descargado en {}", dir.display())
    } else {
        format!(
            "Supertonic 3 no descargado; se bajará (~{MODEL_DOWNLOAD_MB} MB) al primer uso en {}",
            dir.display()
        )
    }
}

/// Voz neuronal por defecto (para documentación y UI).
pub fn default_neural_voice() -> &'static str {
    DEFAULT_NEURAL_VOICE
}
