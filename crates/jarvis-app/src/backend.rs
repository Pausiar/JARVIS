//! Backend de JARVIS: hilo con runtime tokio, agente, herramientas, voz y TTS.
//! La interfaz (o el modo texto) solo envía `Command` y recibe `AppEvent`.

use jarvis_core::agent::{Agent, ConfirmBroker};
use jarvis_core::config::{Config, Paths};
use jarvis_core::control::TurnControl;
use jarvis_core::events::{AppEvent, AssistantState, Events};
use jarvis_core::fastpath;
use jarvis_core::input_watch;
use jarvis_core::llm::Router;
use jarvis_core::memory::Memory;
use jarvis_core::text::{normalize, normalize_command, truncate_chars, SentenceSplitter};
use jarvis_core::tools::build_registry;
use jarvis_voice::{
    spawn_capture, spawn_tts, Segmenter, TtsHandle, TtsSettings, VadConfig, VadEvent, WhisperEngine,
};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub enum Command {
    /// Orden escrita por el usuario.
    Ask(String),
    /// Orden transcrita desde el micrófono; `true` si puede ser eco de la voz de JARVIS.
    VoiceTranscript(String, bool),
    /// Indicación sobre la tarea en curso (si no la hay, es una orden nueva).
    Steer(String),
    /// Parada de emergencia: detiene todo y bloquea las herramientas.
    Panic,
    /// Libera el bloqueo de herramientas.
    Unlock,
    /// Respuesta a una confirmación (id, aprobado).
    Confirm(u64, bool),
    /// Detener pensamiento / voz (botón Detener y atajo de parada).
    Interrupt,
    /// Push-to-talk: true = grabar una frase, false = cancelar.
    SetPtt(bool),
    SetTts(bool),
    RecheckProviders,
    /// Guarda y aplica una configuración nueva desde los ajustes de la HUD.
    ApplyConfig(Box<Config>),
    Shutdown,
}

pub struct BackendChannels {
    pub cmd_tx: UnboundedSender<Command>,
    pub events_rx: UnboundedReceiver<AppEvent>,
    pub state: Arc<AtomicU8>,
    pub level: Arc<AtomicU32>,
    pub tts_enabled: Arc<AtomicBool>,
    pub wake_enabled: Arc<AtomicBool>,
    /// Hay una tarea en curso (aunque `state` sea Speaking o Recording).
    pub busy: Arc<AtomicBool>,
    /// Las herramientas están bloqueadas (parada de emergencia).
    pub locked: Arc<AtomicBool>,
    pub cfg: Config,
    pub paths: Paths,
    /// Hilo del backend; hay que esperarlo al cerrar para liberar antes el motor de voz.
    pub join: BackendJoin,
}

pub struct BackendJoin(std::thread::JoinHandle<()>);

impl BackendJoin {
    /// Espera a que el backend (y con él el TTS) termine de apagarse.
    pub fn join(self) {
        if self.0.thread().id() != std::thread::current().id() {
            let _ = self.0.join();
        }
    }
}

/// Ajustes de voz que el hilo de voz relee en caliente.
#[derive(Clone)]
struct VoiceSettings {
    wake_word: String,
    vad_threshold: f32,
    whisper_model: String,
    whisper_language: String,
}

/// Turno en curso; lo comparten el backend, el TTS y la vigilancia de entrada.
type CurrentTurn = Arc<RwLock<Option<TurnControl>>>;

/// Cuándo está hablando JARVIS, para no tomar su propia voz como una confirmación.
#[derive(Default)]
struct SpeechClock {
    speaking: bool,
    /// Últimos tramos hablados: (inicio, fin; `None` si sigue).
    spans: VecDeque<(Instant, Option<Instant>)>,
}

/// Tramos que se recuerdan (el audio puede procesarse con mucho retraso).
const MAX_SPANS: usize = 256;

impl SpeechClock {
    fn set(&mut self, speaking: bool, now: Instant) {
        if speaking && !self.speaking {
            self.spans.push_back((now, None));
            if self.spans.len() > MAX_SPANS {
                self.spans.pop_front();
            }
        } else if !speaking && self.speaking {
            if let Some(last) = self.spans.back_mut() {
                last.1 = Some(now);
            }
        }
        self.speaking = speaking;
    }

    /// ¿El audio captado entre `from` y `to` puede llevar la voz de JARVIS?
    /// `guard`: añade el margen tras callar.
    fn overlaps(&self, from: Instant, to: Instant, guard: bool) -> bool {
        self.spans.iter().any(|&(start, end)| {
            start <= to
                && match end {
                    None => true,
                    Some(end) if guard => {
                        echo_risk(false, Some(from.saturating_duration_since(end)))
                    }
                    Some(end) => from < end,
                }
        })
    }
}

/// Audio captado antes del aviso de «empieza a hablar» (preroll y arranque).
const PREROLL: Duration = Duration::from_millis(300);

struct Core {
    cfg: RwLock<Arc<Config>>,
    agent: RwLock<Arc<Agent>>,
    paths: Paths,
    events: Events,
    memory: Arc<Memory>,
    confirm: Arc<ConfirmBroker>,
    /// Confirmaciones abiertas.
    confirming: Arc<Mutex<HashSet<u64>>>,
    state: Arc<AtomicU8>,
    level: Arc<AtomicU32>,
    tts_enabled: Arc<AtomicBool>,
    wake_enabled: Arc<AtomicBool>,
    tts: Option<TtsHandle>,
    speech: Arc<Mutex<SpeechClock>>,
    busy: Arc<AtomicBool>,
    locked: Arc<AtomicBool>,
    ptt: Arc<AtomicBool>,
    /// Plazo del push-to-talk.
    ptt_deadline: Mutex<Option<Instant>>,
    current: CurrentTurn,
    cmd_tx: UnboundedSender<Command>,
    voice: Arc<RwLock<VoiceSettings>>,
    /// Se conserva para que el canal de audio no se cierre cuando se para el micrófono.
    audio_tx: std::sync::mpsc::Sender<Vec<f32>>,
    mic_stop: Mutex<Option<Arc<AtomicBool>>>,
    mic_available: Arc<AtomicBool>,
}

impl Core {
    fn config(&self) -> Arc<Config> {
        self.cfg.read().unwrap().clone()
    }

    fn agent(&self) -> Arc<Agent> {
        self.agent.read().unwrap().clone()
    }

    fn state_now(&self) -> AssistantState {
        AssistantState::from_code(self.state.load(Ordering::SeqCst))
    }

    fn set_state(&self, s: AssistantState) {
        let prev = AssistantState::from_code(self.state.swap(s.code(), Ordering::SeqCst));
        if prev != s {
            self.events.state(s);
        }
    }

    fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    fn current_turn(&self) -> Option<TurnControl> {
        self.current.read().unwrap().clone()
    }

    fn is_confirming(&self) -> bool {
        !self.confirming.lock().unwrap().is_empty()
    }

    fn is_speaking(&self) -> bool {
        self.speech.lock().unwrap().speaking
    }

    /// ¿Puede ser eco un audio captado en ese intervalo?
    fn echo_between(&self, from: Instant, to: Instant, guard: bool) -> bool {
        self.speech.lock().unwrap().overlaps(from, to, guard)
    }

    fn stop_speaking(&self) {
        if let Some(t) = &self.tts {
            t.stop();
        }
        if self.state_now() == AssistantState::Speaking {
            self.set_state(resting_state(self.is_busy()));
        }
    }

    /// Sale de «Grabando» si sigue ahí.
    fn end_recording(&self) {
        if self.state_now() == AssistantState::Recording {
            self.set_state(resting_state(self.is_busy()));
        }
    }

    fn set_ptt(&self, on: bool) {
        self.ptt.store(on, Ordering::SeqCst);
        *self.ptt_deadline.lock().unwrap() = on.then(|| Instant::now() + PTT_TIMEOUT);
    }

    /// Detiene la tarea, deniega confirmaciones y calla. `reason` solo se anuncia
    /// si había algo que detener.
    fn stop_all(&self, reason: Option<&str>) {
        let active = self.is_busy() || self.is_speaking() || self.is_confirming();
        if let Some(c) = self.current_turn() {
            c.cancel.store(true, Ordering::SeqCst);
            // Las indicaciones anteriores a la parada se descartan con la tarea.
            c.take_steer();
        }
        self.confirm.deny_all();
        self.set_ptt(false);
        if let Some(t) = &self.tts {
            t.stop();
        }
        self.set_state(AssistantState::Idle);
        if let (true, Some(reason)) = (active, reason) {
            self.events.emit(AppEvent::Stopped {
                reason: reason.to_string(),
            });
        }
    }

    fn panic(&self) {
        self.locked.store(true, Ordering::SeqCst);
        self.events.emit(AppEvent::ToolsLocked(true));
        self.stop_all(None);
        self.events.emit(AppEvent::Stopped {
            reason: "Parada de emergencia: herramientas bloqueadas. Pulse «Reactivar» o diga «reactivar» para continuar.".into(),
        });
    }

    fn unlock(&self) {
        if self.locked.swap(false, Ordering::SeqCst) {
            self.events.emit(AppEvent::ToolsLocked(false));
            self.events
                .emit(AppEvent::Notice("Herramientas desbloqueadas.".into()));
        }
    }

    fn finish_task(&self, turn: u64) {
        let ctl = {
            let mut cur = self.current.write().unwrap();
            match cur.as_ref() {
                Some(c) if c.turn == turn => cur.take(),
                _ => None,
            }
        };
        let Some(ctl) = ctl else { return };
        self.busy.store(false, Ordering::SeqCst);
        if self.state_now() == AssistantState::Thinking {
            self.set_state(AssistantState::Idle);
        }
        // Indicaciones que el turno no llegó a atender: forman una orden nueva.
        let pending = ctl.take_steer();
        if !pending.is_empty() {
            let _ = self.cmd_tx.send(Command::Ask(pending.join(". ")));
        }
    }
}

/// Arranca el backend en su propio hilo y devuelve los canales de la interfaz.
pub fn start_backend(cfg: Config, paths: Paths) -> BackendChannels {
    let (cmd_tx, cmd_rx) = unbounded_channel::<Command>();
    let (ui_tx, events_rx) = unbounded_channel::<AppEvent>();
    let (internal_tx, internal_rx) = unbounded_channel::<AppEvent>();
    let events = Events::new(internal_tx);
    let state = Arc::new(AtomicU8::new(AssistantState::Idle.code()));
    let level = Arc::new(AtomicU32::new(0f32.to_bits()));
    let tts_enabled = Arc::new(AtomicBool::new(cfg.tts_enabled));
    let wake_enabled = Arc::new(AtomicBool::new(cfg.wake_word_enabled));
    let busy = Arc::new(AtomicBool::new(false));
    let locked = Arc::new(AtomicBool::new(false));

    let cmd_tx_backend = cmd_tx.clone();
    let cfg_for_thread = cfg.clone();
    let paths_for_thread = paths.clone();
    let state_for_thread = state.clone();
    let level_for_thread = level.clone();
    let tts_enabled_for_thread = tts_enabled.clone();
    let wake_enabled_for_thread = wake_enabled.clone();
    let busy_for_thread = busy.clone();
    let locked_for_thread = locked.clone();

    let backend_thread = std::thread::Builder::new()
        .name("jarvis-backend".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::error!("No se pudo crear el runtime: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                let cfg = Arc::new(cfg_for_thread);
                let paths = paths_for_thread;

                let memory = match Memory::open(&paths.memory_db) {
                    Ok(m) => Arc::new(m),
                    Err(e) => {
                        tracing::error!("Memoria SQLite no disponible: {e}; usando memoria en RAM");
                        Arc::new(Memory::open_in_memory().expect("memoria en RAM"))
                    }
                };
                let confirm = Arc::new(ConfirmBroker::new());
                let router = Arc::new(Router::from_config(&cfg));
                let tools = Arc::new(build_registry(&cfg, &paths, memory.clone()));
                let agent = Arc::new(Agent::new(
                    router,
                    tools,
                    memory.clone(),
                    (*cfg).clone(),
                    confirm.clone(),
                ));

                let busy = busy_for_thread;
                let speech = Arc::new(Mutex::new(SpeechClock::default()));
                let current: CurrentTurn = Arc::default();
                let confirming: Arc<Mutex<HashSet<u64>>> = Arc::default();

                // TTS (se crea siempre para poder activarlo/desactivarlo y reconfigurarlo en caliente)
                let tts = {
                    let ev = events.clone();
                    let st = state_for_thread.clone();
                    let bz = busy.clone();
                    let clock = speech.clone();
                    let ev_status = events.clone();
                    spawn_tts(
                        TtsSettings {
                            engine: cfg.tts_engine.clone(),
                            rate: cfg.tts_rate,
                            voice: cfg.tts_voice.clone(),
                            language: cfg.language.clone(),
                            models_root: paths.models.clone(),
                        },
                        Arc::new(move |speaking: bool| {
                            clock.lock().unwrap().set(speaking, Instant::now());
                            let now = AssistantState::from_code(st.load(Ordering::SeqCst));
                            if let Some(next) =
                                after_speaking(now, speaking, bz.load(Ordering::SeqCst))
                            {
                                st.store(next.code(), Ordering::SeqCst);
                                ev.emit(AppEvent::State(next));
                            }
                        }),
                        Arc::new(move |msg: String| {
                            tracing::info!("TTS: {msg}");
                            ev_status.status(msg);
                        }),
                    )
                };

                let voice = Arc::new(RwLock::new(VoiceSettings {
                    wake_word: cfg.wake_word.clone(),
                    vad_threshold: cfg.vad_threshold,
                    whisper_model: cfg.whisper_model.clone(),
                    whisper_language: cfg.whisper_language.clone(),
                }));
                let (audio_tx, raw_rx) = std::sync::mpsc::channel::<Vec<f32>>();
                // Se anota la hora de captura al llegar: el hilo de voz puede ir
                // atrasado mientras transcribe.
                let audio_rx = stamp_audio(raw_rx);
                let mic_available = Arc::new(AtomicBool::new(false));

                let core = Arc::new(Core {
                    cfg: RwLock::new(cfg.clone()),
                    agent: RwLock::new(agent),
                    paths: paths.clone(),
                    events: events.clone(),
                    memory,
                    confirm,
                    confirming,
                    state: state_for_thread.clone(),
                    level: level_for_thread,
                    tts_enabled: tts_enabled_for_thread,
                    wake_enabled: wake_enabled_for_thread,
                    tts,
                    speech,
                    busy,
                    locked: locked_for_thread,
                    ptt: Arc::new(AtomicBool::new(false)),
                    ptt_deadline: Mutex::new(None),
                    current,
                    cmd_tx: cmd_tx_backend,
                    voice,
                    audio_tx,
                    mic_stop: Mutex::new(None),
                    mic_available,
                });

                // Reenviar eventos a la interfaz y alimentar al TTS con el streaming.
                tokio::spawn(forward_events(
                    internal_rx,
                    ui_tx,
                    core.tts.clone(),
                    core.tts_enabled.clone(),
                    core.current.clone(),
                    core.confirming.clone(),
                ));

                // Toma de control: ratón durante la automatización o doble Esc.
                let watched = core.clone();
                input_watch::spawn(
                    core.current.clone(),
                    Arc::new(move |source| {
                        watched.stop_all(Some(if source == "esc" {
                            "Doble Esc: tarea detenida."
                        } else {
                            "Ha movido el ratón: tarea detenida."
                        }));
                    }),
                    cfg.takeover_mouse,
                    cfg.takeover_double_esc,
                );

                // Comprobar proveedores de IA en segundo plano.
                recheck_providers(&core);

                // Hilo de voz (siempre activo; carga Whisper cuando se le pide o llega audio).
                let preload_whisper = cfg.mic_enabled;
                spawn_voice_worker(core.clone(), audio_rx, preload_whisper);

                // Micrófono.
                if cfg.mic_enabled {
                    start_mic(&core, false);
                } else {
                    events.emit(AppEvent::Notice(
                        "Micrófono desactivado en los ajustes.".into(),
                    ));
                }

                // Bucle de comandos.
                let mut cmd_rx = cmd_rx;
                while let Some(cmd) = cmd_rx.recv().await {
                    match cmd {
                        Command::Ask(text) | Command::Steer(text) => {
                            handle_input(&core, text, false, false)
                        }
                        Command::VoiceTranscript(text, echo) => {
                            handle_input(&core, text, true, echo)
                        }
                        Command::Panic => core.panic(),
                        Command::Unlock => core.unlock(),
                        Command::Confirm(id, ok) => core.confirm.resolve(id, ok),
                        Command::Interrupt => core.stop_all(Some("Detenido.")),
                        Command::SetTts(on) => {
                            core.tts_enabled.store(on, Ordering::SeqCst);
                            if !on {
                                if let Some(t) = &core.tts {
                                    t.stop();
                                }
                            }
                            set_saved_flag(&core, |c| c.tts_enabled = on);
                        }
                        Command::SetPtt(on) => {
                            if on {
                                if !core.config().mic_enabled {
                                    events.emit(AppEvent::Notice(
                                        "Micrófono desactivado en los ajustes.".into(),
                                    ));
                                } else if !core.mic_available.load(Ordering::SeqCst) {
                                    events.emit(AppEvent::Notice(
                                        "Micrófono no disponible. Revise la configuración de audio."
                                            .into(),
                                    ));
                                } else {
                                    core.stop_speaking();
                                    core.set_ptt(true);
                                    core.set_state(AssistantState::Recording);
                                }
                            } else {
                                core.set_ptt(false);
                                core.end_recording();
                            }
                        }
                        Command::RecheckProviders => recheck_providers(&core),
                        Command::ApplyConfig(new_cfg) => apply_config(&core, *new_cfg),
                        Command::Shutdown => {
                            core.stop_all(None);
                            break;
                        }
                    }
                }
                if let Some(t) = &core.tts {
                    t.shutdown();
                }
            });
        })
        .expect("no se pudo crear el hilo del backend");

    BackendChannels {
        cmd_tx,
        events_rx,
        state,
        level,
        tts_enabled,
        wake_enabled,
        busy,
        locked,
        cfg,
        paths,
        join: BackendJoin(backend_thread),
    }
}

/// Guarda en `config.json` un cambio rápido (Voz ON/OFF, wake word) hecho con los botones.
fn set_saved_flag(core: &Core, mutate: impl FnOnce(&mut Config)) {
    let mut cfg = (*core.config()).clone();
    mutate(&mut cfg);
    cfg.normalize_fields();
    if let Err(e) = cfg.save(&core.paths.config_file) {
        tracing::warn!("No se pudo guardar config.json: {e}");
        core.events.emit(AppEvent::Error(format!(
            "No se pudo guardar la configuración: {e}"
        )));
        return;
    }
    *core.cfg.write().unwrap() = Arc::new(cfg);
}

/// Aplica en caliente una configuración nueva: la guarda, reconstruye el agente
/// y actualiza TTS, voz y micrófono sin reiniciar la app.
fn apply_config(core: &Arc<Core>, mut new_cfg: Config) {
    let old = core.config();
    new_cfg.normalize_fields();

    if let Err(e) = new_cfg.save(&core.paths.config_file) {
        core.events.emit(AppEvent::Error(format!(
            "No se pudo guardar config.json: {e}"
        )));
        return;
    }

    let router = Arc::new(Router::from_config(&new_cfg));
    let tools = Arc::new(build_registry(&new_cfg, &core.paths, core.memory.clone()));
    let agent = Arc::new(Agent::new(
        router,
        tools,
        core.memory.clone(),
        new_cfg.clone(),
        core.confirm.clone(),
    ));
    *core.agent.write().unwrap() = agent;
    *core.cfg.write().unwrap() = Arc::new(new_cfg.clone());

    // Voz y TTS.
    core.tts_enabled
        .store(new_cfg.tts_enabled, Ordering::SeqCst);
    core.wake_enabled
        .store(new_cfg.wake_word_enabled, Ordering::SeqCst);
    if !new_cfg.tts_enabled {
        if let Some(t) = &core.tts {
            t.stop();
        }
    }
    if let Some(t) = &core.tts {
        t.update(TtsSettings {
            engine: new_cfg.tts_engine.clone(),
            rate: new_cfg.tts_rate,
            voice: new_cfg.tts_voice.clone(),
            language: new_cfg.language.clone(),
            models_root: core.paths.models.clone(),
        });
    }
    if let Ok(mut v) = core.voice.write() {
        *v = VoiceSettings {
            wake_word: new_cfg.wake_word.clone(),
            vad_threshold: new_cfg.vad_threshold,
            whisper_model: new_cfg.whisper_model.clone(),
            whisper_language: new_cfg.whisper_language.clone(),
        };
    }

    // Micrófono: arrancar o parar según `mic_enabled`.
    if new_cfg.mic_enabled != old.mic_enabled {
        if new_cfg.mic_enabled {
            start_mic(core, true);
        } else {
            stop_mic(core);
        }
    }

    tracing::info!("Configuración actualizada desde la interfaz");
    core.events.emit(AppEvent::Notice(
        "Configuración guardada y aplicada.".into(),
    ));
    recheck_providers(core);
}

fn recheck_providers(core: &Arc<Core>) {
    let router = core.agent().router.clone();
    let events = core.events.clone();
    tokio::spawn(async move {
        let status = router.health().await;
        events.emit(AppEvent::Providers(status));
    });
}

fn start_mic(core: &Arc<Core>, announce: bool) {
    if core.mic_stop.lock().unwrap().is_some() {
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    *core.mic_stop.lock().unwrap() = Some(stop.clone());

    let events = core.events.clone();
    let mic_flag = core.mic_available.clone();
    spawn_capture(
        core.audio_tx.clone(),
        core.level.clone(),
        Arc::new(move |msg| {
            mic_flag.store(false, Ordering::SeqCst);
            events.emit(AppEvent::Notice(format!("Micrófono: {msg}")));
        }),
        stop,
    );
    core.mic_available.store(true, Ordering::SeqCst);
    if announce {
        core.events
            .emit(AppEvent::Notice("Micrófono activado.".into()));
    }
}

fn stop_mic(core: &Arc<Core>) {
    if let Some(stop) = core.mic_stop.lock().unwrap().take() {
        stop.store(true, Ordering::SeqCst);
        core.mic_available.store(false, Ordering::SeqCst);
        core.events
            .emit(AppEvent::Notice("Micrófono desactivado.".into()));
    }
}

// ─────────────────────────────────────────────────────────────────────
// Decisiones puras sobre la entrada
// ─────────────────────────────────────────────────────────────────────

/// Margen tras callar en el que no se aceptan confirmaciones de voz.
const ECHO_GUARD: Duration = Duration::from_millis(700);
const PTT_TIMEOUT: Duration = Duration::from_secs(10);

/// Palabras de la frase sin puntuación ni la wake word inicial o final.
fn phrase_words(text: &str, wake: &str) -> String {
    let norm = normalize_command(text);
    let mut words: Vec<&str> = norm
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let target = canon_wake(wake);
    if words.first().is_some_and(|w| canon_wake(w) == target) {
        words.remove(0);
    }
    if words.last().is_some_and(|w| canon_wake(w) == target) {
        words.pop();
    }
    words.join(" ")
}

/// Decide si una frase (ver [`phrase_words`]) es una orden para callar/detener.
/// Debe coincidir entera: lo demás es una indicación o una orden.
fn is_stop_phrase(words: &str) -> bool {
    matches!(
        words,
        "callate"
            | "silencio"
            | "para"
            | "detente"
            | "stop"
            | "basta"
            | "chiton"
            | "shh"
            | "quieto"
            | "quieta"
            | "deja de hablar"
            | "para de hablar"
            | "stop talking"
    )
}

fn is_confirm_phrase(words: &str) -> bool {
    matches!(words, "si confirmo" | "confirmo" | "confirmar")
}

/// Órdenes para quitar la parada de emergencia (bloqueo de herramientas).
fn is_unlock_phrase(words: &str) -> bool {
    matches!(
        words,
        "reactivar"
            | "reactiva"
            | "reactivar herramientas"
            | "reactivar las herramientas"
            | "reactiva herramientas"
            | "reactiva las herramientas"
            | "desbloquear"
            | "desbloquea"
            | "desbloquear herramientas"
            | "desbloquear las herramientas"
            | "desbloquea herramientas"
            | "desbloquea las herramientas"
            | "quitar la parada"
            | "quita la parada"
            | "liberar el control"
            | "libera el control"
            | "liberar el bloqueo"
            | "unlock"
    )
}

fn is_deny_phrase(words: &str) -> bool {
    matches!(words, "no" | "cancela" | "cancelar")
}

/// Qué hacer con una entrada escrita o hablada.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Stop,
    Unlock,
    Deny,
    Approve,
    IgnoreEcho,
    NothingToConfirm,
    Steer,
    NewTurn,
}

fn route(words: &str, from_voice: bool, echo: bool, busy: bool, confirming: bool) -> Route {
    if is_stop_phrase(words) {
        Route::Stop
    } else if is_unlock_phrase(words) && !(from_voice && echo) {
        Route::Unlock
    } else if confirming && is_deny_phrase(words) {
        Route::Deny
    } else if from_voice && echo {
        // Puede ser JARVIS leyendo contenido ajeno: solo valen parar y denegar.
        Route::IgnoreEcho
    } else if from_voice && is_confirm_phrase(words) {
        // Las confirmaciones habladas nunca llegan al modelo.
        if confirming {
            Route::Approve
        } else {
            Route::NothingToConfirm
        }
    } else if busy {
        Route::Steer
    } else {
        Route::NewTurn
    }
}

/// Frases que el micrófono acepta sin wake word mientras JARVIS está activo.
fn passes_without_wake(
    words: &str,
    busy: bool,
    speaking: bool,
    confirming: bool,
    locked: bool,
) -> bool {
    ((busy || speaking || confirming) && matches!(words, "para" | "callate" | "silencio"))
        || (confirming && (is_confirm_phrase(words) || is_deny_phrase(words)))
        || (locked && is_unlock_phrase(words))
}

/// ¿Suena a la segunda mitad de una orden partida por una pausa?
fn is_continuation(words: &str) -> bool {
    matches!(
        words.split_whitespace().next(),
        Some("y" | "luego" | "despues" | "tambien" | "ademas" | "entonces" | "and" | "then")
    )
}

fn echo_risk(speaking: bool, ended_ago: Option<Duration>) -> bool {
    speaking || ended_ago.is_some_and(|d| d < ECHO_GUARD)
}

fn resting_state(busy: bool) -> AssistantState {
    if busy {
        AssistantState::Thinking
    } else {
        AssistantState::Idle
    }
}

/// Estado al empezar o terminar de hablar (`None`: no cambia). La grabación manda.
fn after_speaking(now: AssistantState, speaking: bool, busy: bool) -> Option<AssistantState> {
    if speaking {
        (now != AssistantState::Recording && now != AssistantState::Speaking)
            .then_some(AssistantState::Speaking)
    } else {
        (now == AssistantState::Speaking).then(|| resting_state(busy))
    }
}

// ─────────────────────────────────────────────────────────────────────
// Turnos
// ─────────────────────────────────────────────────────────────────────

fn handle_input(core: &Arc<Core>, text: String, from_voice: bool, echo: bool) {
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }
    if from_voice {
        core.end_recording();
    }
    let busy = core.is_busy();
    let words = phrase_words(&text, &core.config().wake_word);

    match route(&words, from_voice, echo, busy, core.is_confirming()) {
        // «Cállate» / «silencio» / «para»
        Route::Stop => {
            if from_voice {
                core.events.emit(AppEvent::Transcript(text));
            }
            core.stop_all(Some("Detenido."));
            if !busy {
                core.events.emit(cancelled_response());
            }
        }
        Route::Unlock => {
            if from_voice {
                core.events.emit(AppEvent::Transcript(text));
            }
            if core.locked.load(Ordering::SeqCst) {
                core.unlock();
                core.events.status("Herramientas desbloqueadas.");
            } else {
                core.events.status("Las herramientas ya están activas.");
            }
        }
        Route::Deny => {
            core.confirm.deny_all();
            core.events.status("Acción cancelada.");
        }
        Route::Approve => {
            if core.confirm.resolve_voice(true) {
                core.events.status("Confirmado.");
            } else {
                core.events
                    .status("Esta acción es de riesgo alto: confírmela con un clic.");
            }
        }
        Route::IgnoreEcho => core
            .events
            .status("Le he oído mientras yo hablaba; repítalo, por favor."),
        Route::NothingToConfirm => core.events.status("No hay nada que confirmar."),
        Route::Steer => {
            let Some(ctl) = core.current_turn() else {
                return;
            };
            if from_voice {
                core.events.emit(AppEvent::Transcript(text.clone()));
            }
            ctl.push_steer(text);
            core.events.status("Indicación recibida.");
        }
        Route::NewTurn => start_turn(core, text, from_voice),
    }
}

fn cancelled_response() -> AppEvent {
    AppEvent::Response {
        text: String::new(),
        tools: vec![],
        cancelled: true,
    }
}

fn start_turn(core: &Arc<Core>, text: String, from_voice: bool) {
    core.stop_speaking();
    if from_voice {
        core.events.emit(AppEvent::Transcript(text.clone()));
    }
    let mut ctl = TurnControl::default();
    // El bloqueo es persistente: todos los turnos comparten el mismo.
    ctl.locked = core.locked.clone();
    let turn = ctl.turn;
    *core.current.write().unwrap() = Some(ctl.clone());
    core.busy.store(true, Ordering::SeqCst);
    core.state
        .store(AssistantState::Thinking.code(), Ordering::SeqCst);
    core.events.state(AssistantState::Thinking);

    let core = core.clone();
    let agent = core.agent();
    let events = core.events.clone();
    let memory = core.memory.clone();
    tokio::spawn(async move {
        let work = tokio::spawn(async move {
            // 1) Atajos locales instantáneos (sin LLM), salvo con las herramientas bloqueadas.
            let fast = if ctl.locked.load(Ordering::SeqCst) {
                None
            } else {
                let a2 = agent.clone();
                let t2 = text.clone();
                tokio::task::spawn_blocking(move || {
                    fastpath::try_handle(&t2, &a2.tools, &a2.memory, &a2.config)
                })
                .await
                .unwrap_or(None)
            };

            if let Some(resp) = fast {
                memory.save_message("user", &text);
                memory.save_message("assistant", &resp);
                if ctl.cancel.load(Ordering::SeqCst) {
                    events.emit(cancelled_response());
                } else {
                    events.emit(AppEvent::Response {
                        text: resp,
                        tools: vec![],
                        cancelled: false,
                    });
                }
            } else if ctl.cancel.load(Ordering::SeqCst) {
                events.emit(cancelled_response());
            } else {
                agent.run(&text, &events, &ctl).await;
            }
        });
        if let Err(e) = work.await {
            tracing::error!("La tarea ha fallado: {e}");
            core.events
                .emit(AppEvent::Error("La tarea ha fallado.".into()));
            core.events.emit(cancelled_response());
        }
        core.finish_task(turn);
    });
}

/// Reenvía los eventos internos a la interfaz. Mientras llega el streaming,
/// divide el texto en frases y las manda al TTS (voz desde la primera frase).
async fn forward_events(
    mut internal_rx: UnboundedReceiver<AppEvent>,
    ui_tx: UnboundedSender<AppEvent>,
    tts: Option<TtsHandle>,
    tts_enabled: Arc<AtomicBool>,
    current: CurrentTurn,
    confirming: Arc<Mutex<HashSet<u64>>>,
) {
    let mut splitter = SentenceSplitter::new();
    // Texto del turno ya entregado al TTS.
    let mut streamed = String::new();
    let stopped = || {
        current
            .read()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.cancel.load(Ordering::SeqCst))
    };
    while let Some(ev) = internal_rx.recv().await {
        let voice = tts.as_ref().filter(|_| tts_enabled.load(Ordering::Relaxed));
        match &ev {
            AppEvent::ConfirmRequest { id, .. } => {
                confirming.lock().unwrap().insert(*id);
            }
            AppEvent::ConfirmClosed { id } => {
                confirming.lock().unwrap().remove(id);
            }
            // Nuevo paso del agente: decir lo que quedaba a medias.
            AppEvent::State(AssistantState::Thinking) => {
                if let (Some(t), Some(rest)) = (voice, splitter.flush()) {
                    if !stopped() {
                        t.speak(rest);
                    }
                }
            }
            AppEvent::Delta(d) => {
                if let Some(t) = voice.filter(|_| !stopped()) {
                    for s in splitter.push(d) {
                        t.speak(s);
                    }
                    streamed.push_str(d);
                }
            }
            AppEvent::Response {
                text, cancelled, ..
            } => {
                if *cancelled {
                    if let Some(t) = &tts {
                        t.stop();
                    }
                } else if let Some(t) = voice {
                    if streamed.is_empty() {
                        if !text.trim().is_empty() {
                            t.speak(text.clone());
                        }
                    } else {
                        if let Some(rest) = splitter.flush() {
                            t.speak(rest);
                        }
                        // Lo añadido al final sin streaming (p. ej. «Tarea incompleta»).
                        if let Some(extra) = text.strip_prefix(streamed.trim()) {
                            if !extra.trim().is_empty() {
                                t.speak(extra.trim().to_string());
                            }
                        }
                    }
                }
                splitter = SentenceSplitter::new();
                streamed.clear();
            }
            _ => {}
        }
        let _ = ui_tx.send(ev);
    }
}

fn new_voice_engine(
    models_root: &std::path::Path,
    settings: &VoiceSettings,
    events: &Events,
) -> WhisperEngine {
    let progress_events = events.clone();
    WhisperEngine::new(
        models_root.to_path_buf(),
        settings.whisper_model.clone(),
        settings.whisper_language.clone(),
        move |msg| progress_events.status(msg),
    )
}

fn load_voice_engine(
    models_root: &std::path::Path,
    settings: &VoiceSettings,
    events: &Events,
) -> Option<WhisperEngine> {
    let mut engine = new_voice_engine(models_root, settings, events);
    match engine.ensure_loaded() {
        Ok(()) => {
            events.status("Voz lista (Whisper local).");
            Some(engine)
        }
        Err(e) => {
            tracing::error!("Whisper no disponible: {e:#}");
            events.emit(AppEvent::Error(format!(
                "No se pudo cargar el modelo de voz: {}",
                truncate_chars(&e.to_string(), 200)
            )));
            None
        }
    }
}

type Stamped = (Instant, Vec<f32>);

fn stamp_audio(raw: std::sync::mpsc::Receiver<Vec<f32>>) -> std::sync::mpsc::Receiver<Stamped> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for samples in raw {
            if tx.send((Instant::now(), samples)).is_err() {
                break;
            }
        }
    });
    rx
}

fn spawn_voice_worker(
    core: Arc<Core>,
    audio_rx: std::sync::mpsc::Receiver<Stamped>,
    preload: bool,
) {
    let events = core.events.clone();
    let wake_enabled = core.wake_enabled.clone();
    let ptt = core.ptt.clone();
    let cmd_tx = core.cmd_tx.clone();
    let models_root = core.paths.models.clone();
    let voice_cfg = core.voice.clone();

    std::thread::Builder::new()
        .name("jarvis-voz".into())
        .spawn(move || {
            let mut applied = voice_cfg.read().unwrap().clone();
            let mut wake = normalize(&applied.wake_word);
            let mut segmenter = Segmenter::new(VadConfig {
                min_threshold: applied.vad_threshold,
                ..VadConfig::default()
            });
            let mut engine: Option<WhisperEngine> = if preload {
                load_voice_engine(&models_root, &applied, &events)
            } else {
                None
            };
            let mut engine_failed = preload && engine.is_none();
            let mut awaiting_until: Option<Instant> = None;
            // Cuándo terminó la última orden enviada: lo que siga puede ser su resto.
            let mut last_order: Option<Instant> = None;
            // Frase en curso: cuándo empezó y si entonces podía ser eco.
            let mut speech_at: Option<Instant> = None;

            loop {
                // Releer ajustes de voz por si cambiaron desde la ventana de Ajustes.
                let current = voice_cfg.read().unwrap().clone();
                let wake_changed = current.wake_word != applied.wake_word;
                let vad_changed = (current.vad_threshold - applied.vad_threshold).abs() > 1e-6;
                let whisper_changed = current.whisper_model != applied.whisper_model
                    || current.whisper_language != applied.whisper_language;
                if wake_changed {
                    wake = normalize(&current.wake_word);
                    awaiting_until = None;
                }
                if vad_changed {
                    segmenter = Segmenter::new(VadConfig {
                        min_threshold: current.vad_threshold,
                        ..VadConfig::default()
                    });
                }
                if whisper_changed {
                    engine_failed = false;
                    if engine.is_some() {
                        events.status("Cargando modelo de voz…");
                        if let Some(loaded) = load_voice_engine(&models_root, &current, &events) {
                            engine = Some(loaded);
                        }
                    }
                }
                applied = current;

                // Push-to-talk sin voz: no dejar la grabación abierta.
                let expired = core
                    .ptt_deadline
                    .lock()
                    .unwrap()
                    .is_some_and(|t| Instant::now() >= t);
                // Una frase dura como mucho 28 s: si hay una en curso, se espera.
                let talking = speech_at.is_some_and(|t| t.elapsed() < Duration::from_secs(29));
                if expired && !talking && ptt.load(Ordering::SeqCst) {
                    core.set_ptt(false);
                    core.end_recording();
                    events.status("No le he oído nada.");
                }

                match audio_rx.recv_timeout(Duration::from_millis(200)) {
                    Ok((captured, samples)) => {
                        if engine.is_none() && !engine_failed {
                            engine = load_voice_engine(&models_root, &applied, &events);
                            if engine.is_none() {
                                engine_failed = true;
                            }
                        }
                        let Some(eng) = engine.as_mut() else {
                            if ptt.load(Ordering::SeqCst) {
                                core.set_ptt(false);
                                core.end_recording();
                            }
                            continue;
                        };
                        for ev in segmenter.feed(&samples) {
                            let audio = match ev {
                                VadEvent::SpeechStart => {
                                    speech_at = Some(captured);
                                    continue;
                                }
                                VadEvent::Segment(audio) => audio,
                            };
                            let began = speech_at.take().unwrap_or(captured);
                            let is_ptt = ptt.swap(false, Ordering::SeqCst);
                            // Con push-to-talk la voz ya se cortó: sin margen.
                            let echo = if is_ptt {
                                core.echo_between(began, captured, false)
                            } else {
                                let from = began.checked_sub(PREROLL).unwrap_or(began);
                                core.echo_between(from, captured, true)
                            };
                            let text = match eng.transcribe(&audio) {
                                Ok(t) => t,
                                Err(e) => {
                                    tracing::warn!("Whisper falló: {e:#}");
                                    events.emit(AppEvent::Error(format!(
                                        "Voz: {}",
                                        truncate_chars(&e.to_string(), 160)
                                    )));
                                    if is_ptt {
                                        core.end_recording();
                                    }
                                    continue;
                                }
                            };
                            let text = text.trim().to_string();
                            if text.is_empty() {
                                if is_ptt {
                                    core.end_recording();
                                    events.status("No le he oído nada.");
                                }
                                continue;
                            }
                            tracing::info!("Voz → {text}");
                            let norm = normalize(&text);
                            let has_wake = wake_match(&norm, &wake);
                            let in_window =
                                awaiting_until.map(|t| Instant::now() < t).unwrap_or(false);
                            let send = |t: String| {
                                let _ = cmd_tx.send(Command::VoiceTranscript(t, echo));
                            };

                            let continues = wake_enabled.load(Ordering::Relaxed)
                                && is_continuation(&norm)
                                && last_order.is_some_and(|t| {
                                    began.saturating_duration_since(t) <= Duration::from_secs(4)
                                });

                            if is_ptt {
                                last_order = Some(captured);
                                send(text);
                            } else if has_wake && wake_enabled.load(Ordering::Relaxed) {
                                // Barge-in: calla, pero no interrumpe la tarea en curso.
                                if core.is_speaking() {
                                    core.stop_speaking();
                                }
                                let rest = strip_wake(&text, &wake);
                                if rest.chars().filter(|c| c.is_alphanumeric()).count() >= 2 {
                                    awaiting_until = None;
                                    last_order = Some(captured);
                                    send(rest);
                                } else {
                                    awaiting_until = Some(Instant::now() + Duration::from_secs(8));
                                    if !core.is_busy() {
                                        core.set_state(AssistantState::Listening);
                                        events.status("Le escucho…");
                                    }
                                }
                            } else if in_window || continues {
                                awaiting_until = None;
                                last_order = Some(captured);
                                send(text);
                            } else if passes_without_wake(
                                &phrase_words(&text, &wake),
                                core.is_busy(),
                                core.is_speaking(),
                                core.is_confirming(),
                                core.locked.load(Ordering::SeqCst),
                            ) {
                                awaiting_until = None;
                                send(text);
                            }
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(t) = awaiting_until {
                            if Instant::now() >= t {
                                awaiting_until = None;
                                if core.state_now() == AssistantState::Listening {
                                    core.set_state(resting_state(core.is_busy()));
                                }
                            }
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok();
}

// ─────────────────────────────────────────────────────────────────────
// Wake word difusa ("jarvis" / "yarvis" / "harvis" / "jarbis")
// ─────────────────────────────────────────────────────────────────────

fn canon_wake(s: &str) -> String {
    let mut w = normalize(s);
    w = w.replace('v', "b");
    if w.starts_with('y') || w.starts_with('h') {
        w = format!("j{}", &w[1..]);
    }
    w
}

fn wake_match(norm: &str, wake: &str) -> bool {
    let target = canon_wake(wake);
    if target.is_empty() {
        return false;
    }
    // Por caracteres: la wake word puede no ser ASCII.
    let len = target.chars().count();
    let short: String = target
        .chars()
        .take(if len > 4 { len - 1 } else { len })
        .collect();
    for word in norm.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        let cw = canon_wake(word);
        if cw == target {
            return true;
        }
        if cw.starts_with(&short) && cw.chars().count().abs_diff(len) <= 1 {
            return true;
        }
    }
    false
}

fn strip_wake(text: &str, wake: &str) -> String {
    let target = canon_wake(wake);
    let mut out: Vec<&str> = Vec::new();
    let mut removed = false;
    for w in text.split_whitespace() {
        let clean: String = w.chars().filter(|c| c.is_alphanumeric()).collect();
        if !removed && canon_wake(&clean) == target {
            removed = true;
            continue;
        }
        out.push(w);
    }
    out.join(" ")
        .trim_matches(|c: char| {
            matches!(c, ',' | '.' | ':' | ';' | '!' | '¿' | '?' | '¡') || c.is_whitespace()
        })
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_wake_word_variants() {
        assert!(wake_match("jarvis", "jarvis"));
        assert!(wake_match("oye yarvis abre chrome", "jarvis"));
        assert!(wake_match("harvis que hora es", "jarvis"));
        assert!(wake_match("jarbis", "jarvis"));
        assert!(!wake_match("abre chrome", "jarvis"));
        assert!(!wake_match("el servicio esta listo", "jarvis"));
    }

    #[test]
    fn strips_wake_word_preserving_command() {
        assert_eq!(strip_wake("Jarvis, abre Chrome", "jarvis"), "abre Chrome");
        assert_eq!(strip_wake("Jarvis", "jarvis"), "");
        assert_eq!(
            strip_wake("oye Jarvis dime la hora", "jarvis"),
            "oye dime la hora"
        );
    }

    fn words(text: &str) -> String {
        phrase_words(text, "jarvis")
    }

    #[test]
    fn recognizes_stop_phrases() {
        for t in [
            "¡Cállate!",
            "Silencio.",
            "Para.",
            "Jarvis, para",
            "para, Jarvis",
            "deja de hablar",
        ] {
            assert!(is_stop_phrase(&words(t)), "{t}");
        }
        for t in [
            "abre la calculadora",
            "para mañana a las ocho",
            "dile que se calle",
        ] {
            assert!(!is_stop_phrase(&words(t)), "{t}");
        }
    }

    #[test]
    fn classifies_confirmation_phrases() {
        for t in [
            "Sí, confirmo.",
            "Confirmo",
            "confirmar",
            "Jarvis, sí confirmo",
        ] {
            assert!(is_confirm_phrase(&words(t)), "{t}");
        }
        for t in [
            "sí",
            "no confirmo",
            "confirmo que no",
            "sí, confirmo la reserva",
        ] {
            assert!(!is_confirm_phrase(&words(t)), "{t}");
        }
        assert!(is_deny_phrase(&words("No.")));
        assert!(is_deny_phrase(&words("Jarvis, cancela")));
        assert!(!is_deny_phrase(&words("no, mejor abre Chrome")));
    }

    #[test]
    fn continuation_of_an_order() {
        assert!(is_continuation("y que abras drive"));
        assert!(!is_continuation("yo no"));
        assert!(!is_continuation("que haces"));
    }

    #[test]
    fn routes_input_when_busy_and_confirming() {
        let r = |t: &str, voice, echo, busy, confirming| {
            route(&words(t), voice, echo, busy, confirming)
        };
        assert_eq!(r("abre Chrome", false, false, false, false), Route::NewTurn);
        assert_eq!(r("mejor en Edge", false, false, true, false), Route::Steer);
        assert_eq!(r("mejor en Edge", true, false, true, false), Route::Steer);
        assert_eq!(r("para", false, false, true, false), Route::Stop);
        assert_eq!(r("para", true, true, true, true), Route::Stop);
        assert_eq!(r("reactivar", false, false, false, false), Route::Unlock);
        assert_eq!(
            r("desbloquear las herramientas", false, false, false, true),
            Route::Unlock
        );
        // El eco de la voz de JARVIS no desbloquea nada.
        assert_eq!(r("reactivar", true, true, true, false), Route::IgnoreEcho);
        assert_eq!(r("no", true, true, true, true), Route::Deny);
        assert_eq!(r("cancela", false, false, true, true), Route::Deny);
        assert_eq!(r("no", false, false, false, false), Route::NewTurn);
        assert_eq!(r("sí, confirmo", true, false, true, true), Route::Approve);
        assert_eq!(r("sí, confirmo", true, true, true, true), Route::IgnoreEcho);
        assert_eq!(
            r("confirmo", true, false, true, false),
            Route::NothingToConfirm
        );
        // Escrito no aprueba nada: hace falta el clic.
        assert_eq!(r("confirmo", false, false, true, true), Route::Steer);
    }

    /// Lo que JARVIS lee en voz alta (p. ej. una web) no es una orden, ni aunque
    /// se transcriba mucho después de haber callado.
    #[test]
    fn echo_is_never_an_order() {
        for busy in [false, true] {
            assert_eq!(
                route(&words("borra mis documentos"), true, true, busy, false),
                Route::IgnoreEcho
            );
        }
        assert_eq!(route("para", true, true, true, false), Route::Stop);
        assert_eq!(route("no", true, true, true, true), Route::Deny);

        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut clock = SpeechClock::default();
        clock.set(true, at(1000));
        clock.set(false, at(3000));
        // Captado durante el habla, o en el margen: eco aunque se procese tarde.
        assert!(clock.overlaps(at(2000), at(2500), true));
        assert!(clock.overlaps(at(3500), at(5000), true));
        assert!(clock.overlaps(at(500), at(1200), true));
        assert!(!clock.overlaps(at(3800), at(5000), true));
        assert!(!clock.overlaps(at(100), at(900), true));
        assert!(!clock.overlaps(at(3100), at(4000), false));
    }

    #[test]
    fn non_ascii_wake_word_does_not_panic() {
        assert!(wake_match("oye computadoñ abre", "computadoñ"));
        assert!(!wake_match("abre chrome", "asistenté€ñ"));
        assert!(wake_match("ñandú", "ñandú"));
    }

    #[test]
    fn wake_free_phrases_only_when_active() {
        assert!(!passes_without_wake("para", false, false, false, false));
        assert!(passes_without_wake("para", true, false, false, false));
        assert!(passes_without_wake("silencio", false, true, false, false));
        assert!(!passes_without_wake("basta", true, true, false, false));
        assert!(!passes_without_wake("confirmo", true, true, false, false));
        assert!(passes_without_wake("si confirmo", true, false, true, false));
        assert!(passes_without_wake("no", true, false, true, false));
        // Con las herramientas bloqueadas se puede pedir reactivarlas sin wake word.
        assert!(passes_without_wake("reactivar", false, false, false, true));
        assert!(!passes_without_wake(
            "reactivar",
            false,
            false,
            false,
            false
        ));
    }

    #[test]
    fn echo_guard_and_speaking_states() {
        use AssistantState::*;
        assert!(echo_risk(true, None));
        assert!(echo_risk(false, Some(Duration::from_millis(699))));
        assert!(!echo_risk(false, Some(Duration::from_millis(700))));
        assert!(!echo_risk(false, None));
        assert_eq!(after_speaking(Speaking, false, true), Some(Thinking));
        assert_eq!(after_speaking(Speaking, false, false), Some(Idle));
        assert_eq!(after_speaking(Thinking, false, false), None);
        assert_eq!(after_speaking(Thinking, true, true), Some(Speaking));
        assert_eq!(after_speaking(Recording, true, false), None);
    }
}
