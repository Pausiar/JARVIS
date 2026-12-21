//! Backend de JARVIS: hilo con runtime tokio, agente, herramientas, voz y TTS.
//! La interfaz (o el modo texto) solo envía `Command` y recibe `AppEvent`.

use jarvis_core::agent::{Agent, ConfirmBroker};
use jarvis_core::config::{Config, Paths};
use jarvis_core::events::{AppEvent, AssistantState, Events};
use jarvis_core::fastpath;
use jarvis_core::llm::Router;
use jarvis_core::memory::Memory;
use jarvis_core::text::{normalize, truncate_chars, SentenceSplitter};
use jarvis_core::tools::build_registry;
use jarvis_voice::{spawn_capture, spawn_tts, Segmenter, TtsHandle, TtsSettings, VadConfig, VadEvent, WhisperEngine};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

pub enum Command {
    /// Orden escrita por el usuario.
    Ask(String),
    /// Orden transcrita desde el micrófono.
    VoiceTranscript(String),
    /// Respuesta a una confirmación (id, aprobado).
    Confirm(u64, bool),
    /// Detener pensamiento / voz (barge-in).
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

struct Core {
    cfg: RwLock<Arc<Config>>,
    agent: RwLock<Arc<Agent>>,
    paths: Paths,
    events: Events,
    memory: Arc<Memory>,
    confirm: Arc<ConfirmBroker>,
    state: Arc<AtomicU8>,
    level: Arc<AtomicU32>,
    tts_enabled: Arc<AtomicBool>,
    wake_enabled: Arc<AtomicBool>,
    tts: Option<TtsHandle>,
    busy: Arc<AtomicBool>,
    ptt: Arc<AtomicBool>,
    current: Mutex<Option<(u64, Arc<AtomicBool>)>>,
    next_task: AtomicU64,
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

    fn stop_speaking(&self) {
        if let Some(t) = &self.tts {
            t.stop();
        }
        if self.state_now() == AssistantState::Speaking {
            let next = if self.busy.load(Ordering::SeqCst) {
                AssistantState::Thinking
            } else {
                AssistantState::Idle
            };
            self.set_state(next);
        }
    }

    fn interrupt(&self) {
        if let Some((_, c)) = self.current.lock().unwrap().as_ref() {
            c.store(true, Ordering::SeqCst);
        }
        self.confirm.deny_all();
        self.ptt.store(false, Ordering::SeqCst);
        if let Some(t) = &self.tts {
            t.stop();
        }
        self.set_state(AssistantState::Idle);
    }

    fn finish_task(&self, task_id: u64) {
        {
            let mut cur = self.current.lock().unwrap();
            match cur.as_ref() {
                Some((cid, _)) if *cid == task_id => *cur = None,
                _ => return,
            }
        }
        self.busy.store(false, Ordering::SeqCst);
        if self.state_now() != AssistantState::Speaking {
            self.set_state(AssistantState::Idle);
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

    let cmd_tx_backend = cmd_tx.clone();
    let cfg_for_thread = cfg.clone();
    let paths_for_thread = paths.clone();
    let state_for_thread = state.clone();
    let level_for_thread = level.clone();
    let tts_enabled_for_thread = tts_enabled.clone();
    let wake_enabled_for_thread = wake_enabled.clone();

    let backend_thread = std::thread::Builder::new()
        .name("jarvis-backend".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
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

                let busy = Arc::new(AtomicBool::new(false));

                // TTS (se crea siempre para poder activarlo/desactivarlo y reconfigurarlo en caliente)
                let tts = {
                    let ev = events.clone();
                    let st = state_for_thread.clone();
                    let bz = busy.clone();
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
                            if speaking {
                                st.store(AssistantState::Speaking.code(), Ordering::SeqCst);
                                ev.emit(AppEvent::State(AssistantState::Speaking));
                            } else if !bz.load(Ordering::SeqCst)
                                && st.load(Ordering::SeqCst) == AssistantState::Speaking.code()
                            {
                                st.store(AssistantState::Idle.code(), Ordering::SeqCst);
                                ev.emit(AppEvent::State(AssistantState::Idle));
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
                let (audio_tx, audio_rx) = std::sync::mpsc::channel::<Vec<f32>>();
                let mic_available = Arc::new(AtomicBool::new(false));

                let core = Arc::new(Core {
                    cfg: RwLock::new(cfg.clone()),
                    agent: RwLock::new(agent),
                    paths: paths.clone(),
                    events: events.clone(),
                    memory,
                    confirm,
                    state: state_for_thread.clone(),
                    level: level_for_thread,
                    tts_enabled: tts_enabled_for_thread,
                    wake_enabled: wake_enabled_for_thread,
                    tts,
                    busy,
                    ptt: Arc::new(AtomicBool::new(false)),
                    current: Mutex::new(None),
                    next_task: AtomicU64::new(0),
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
                ));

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
                        Command::Ask(text) => handle_input(&core, text, false),
                        Command::VoiceTranscript(text) => handle_input(&core, text, true),
                        Command::Confirm(id, ok) => core.confirm.resolve(id, ok),
                        Command::Interrupt => core.interrupt(),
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
                                    core.ptt.store(true, Ordering::SeqCst);
                                    core.set_state(AssistantState::Recording);
                                }
                            } else {
                                core.ptt.store(false, Ordering::SeqCst);
                                if core.state_now() == AssistantState::Recording {
                                    core.set_state(AssistantState::Idle);
                                }
                            }
                        }
                        Command::RecheckProviders => recheck_providers(&core),
                        Command::ApplyConfig(new_cfg) => apply_config(&core, *new_cfg),
                        Command::Shutdown => break,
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
    core.tts_enabled.store(new_cfg.tts_enabled, Ordering::SeqCst);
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
    core.events
        .emit(AppEvent::Notice("Configuración guardada y aplicada.".into()));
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
        core.events.emit(AppEvent::Notice("Micrófono activado.".into()));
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

/// Decide si una frase es una orden para callar/detener.
fn is_stop_phrase(norm: &str) -> bool {
    matches!(
        norm,
        "callate" | "silencio" | "para" | "detente" | "stop" | "basta" | "chiton" | "shh"
            | "quieto" | "quieta"
    ) || norm.contains("deja de hablar")
        || norm.contains("para de hablar")
        || norm.contains("stop talking")
}

fn handle_input(core: &Arc<Core>, text: String, from_voice: bool) {
    let text = text.trim().to_string();
    if text.is_empty() {
        return;
    }

    if core.busy.load(Ordering::SeqCst) {
        if !from_voice {
            return; // la interfaz ya desactiva el envío mientras está ocupado
        }
        // Barge-in: interrumpir lo actual y procesar la nueva orden cuando termine.
        core.interrupt();
        let tx = core.cmd_tx.clone();
        let c = core.clone();
        tokio::spawn(async move {
            for _ in 0..120 {
                if !c.busy.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            let _ = tx.send(Command::VoiceTranscript(text));
        });
        return;
    }

    let norm = normalize(&text);

    // «Cállate» / «silencio» / «para»
    if is_stop_phrase(&norm) {
        if from_voice {
            core.events.emit(AppEvent::Transcript(text));
        }
        if core.busy.load(Ordering::SeqCst) {
            core.interrupt();
        } else {
            core.stop_speaking();
            core.set_state(AssistantState::Idle);
            core.events.emit(AppEvent::Response {
                text: String::new(),
                tools: vec![],
                cancelled: true,
            });
        }
        return;
    }

    core.stop_speaking();
    if from_voice {
        core.events.emit(AppEvent::Transcript(text.clone()));
    }
    core.events.state(AssistantState::Thinking);

    let task_id = core.next_task.fetch_add(1, Ordering::SeqCst) + 1;
    let cancel = Arc::new(AtomicBool::new(false));
    *core.current.lock().unwrap() = Some((task_id, cancel.clone()));
    core.busy.store(true, Ordering::SeqCst);

    let core = core.clone();
    let agent = core.agent();
    tokio::spawn(async move {
        // 1) Atajos locales instantáneos (sin LLM).
        let a2 = agent.clone();
        let t2 = text.clone();
        let fast = tokio::task::spawn_blocking(move || {
            fastpath::try_handle(&t2, &a2.tools, &a2.memory, &a2.config)
        })
        .await
        .unwrap_or(None);

        if let Some(resp) = fast {
            core.memory.save_message("user", &text);
            core.memory.save_message("assistant", &resp);
            if !cancel.load(Ordering::Relaxed) {
                core.events.emit(AppEvent::Response {
                    text: resp,
                    tools: vec![],
                    cancelled: false,
                });
            }
        } else if !cancel.load(Ordering::Relaxed) {
            agent.run(&text, &core.events, &cancel).await;
        }
        core.finish_task(task_id);
    });
}

/// Reenvía los eventos internos a la interfaz. Mientras llega el streaming,
/// divide el texto en frases y las manda al TTS (voz desde la primera frase).
async fn forward_events(
    mut internal_rx: UnboundedReceiver<AppEvent>,
    ui_tx: UnboundedSender<AppEvent>,
    tts: Option<TtsHandle>,
    tts_enabled: Arc<AtomicBool>,
) {
    let mut splitter = SentenceSplitter::new();
    let mut streamed = false;
    while let Some(ev) = internal_rx.recv().await {
        match &ev {
            AppEvent::State(AssistantState::Thinking) => {
                splitter = SentenceSplitter::new();
                streamed = false;
            }
            AppEvent::Delta(d) => {
                if tts_enabled.load(Ordering::Relaxed) {
                    if let Some(t) = &tts {
                        for s in splitter.push(d) {
                            t.speak(s);
                        }
                        streamed = true;
                    }
                }
            }
            AppEvent::Response {
                text, cancelled, ..
            } => {
                if let Some(t) = &tts {
                    if *cancelled {
                        t.stop();
                    } else if tts_enabled.load(Ordering::Relaxed) {
                        if streamed {
                            if let Some(rest) = splitter.flush() {
                                t.speak(rest);
                            }
                        } else if !text.trim().is_empty() {
                            t.speak(text.clone());
                        }
                    }
                }
                splitter = SentenceSplitter::new();
                streamed = false;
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

fn spawn_voice_worker(core: Arc<Core>, audio_rx: std::sync::mpsc::Receiver<Vec<f32>>, preload: bool) {
    let events = core.events.clone();
    let state = core.state.clone();
    let busy = core.busy.clone();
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

                match audio_rx.recv_timeout(Duration::from_millis(200)) {
                    Ok(samples) => {
                        if engine.is_none() && !engine_failed {
                            engine = load_voice_engine(&models_root, &applied, &events);
                            if engine.is_none() {
                                engine_failed = true;
                            }
                        }
                        let Some(eng) = engine.as_mut() else {
                            continue;
                        };
                        for ev in segmenter.feed(&samples) {
                            let VadEvent::Segment(audio) = ev else { continue };
                            let is_ptt = ptt.swap(false, Ordering::SeqCst);
                            let text = match eng.transcribe(&audio) {
                                Ok(t) => t,
                                Err(e) => {
                                    tracing::warn!("Whisper falló: {e:#}");
                                    events.emit(AppEvent::Error(format!(
                                        "Voz: {}",
                                        truncate_chars(&e.to_string(), 160)
                                    )));
                                    continue;
                                }
                            };
                            let text = text.trim().to_string();
                            if text.is_empty() {
                                if is_ptt
                                    && state.load(Ordering::SeqCst)
                                        == AssistantState::Recording.code()
                                {
                                    state.store(AssistantState::Idle.code(), Ordering::SeqCst);
                                    events.emit(AppEvent::State(AssistantState::Idle));
                                    events.status("No le he oído nada.");
                                }
                                continue;
                            }
                            tracing::info!("Voz → {text}");
                            let norm = normalize(&text);
                            let has_wake = wake_match(&norm, &wake);
                            let in_window = awaiting_until
                                .map(|t| Instant::now() < t)
                                .unwrap_or(false);

                            if is_ptt {
                                let _ = cmd_tx.send(Command::VoiceTranscript(text));
                            } else if has_wake && wake_enabled.load(Ordering::Relaxed) {
                                // Barge-in si estaba hablando u ocupado.
                                if state.load(Ordering::SeqCst) == AssistantState::Speaking.code()
                                    || busy.load(Ordering::SeqCst)
                                {
                                    let _ = cmd_tx.send(Command::Interrupt);
                                }
                                let rest = strip_wake(&text, &wake);
                                if rest.chars().filter(|c| c.is_alphanumeric()).count() >= 2 {
                                    awaiting_until = None;
                                    let _ = cmd_tx.send(Command::VoiceTranscript(rest));
                                } else {
                                    awaiting_until = Some(Instant::now() + Duration::from_secs(8));
                                    if !busy.load(Ordering::SeqCst) {
                                        state.store(AssistantState::Listening.code(), Ordering::SeqCst);
                                        events.emit(AppEvent::State(AssistantState::Listening));
                                        events.status("Le escucho…");
                                    }
                                }
                            } else if in_window {
                                awaiting_until = None;
                                let _ = cmd_tx.send(Command::VoiceTranscript(text));
                            }
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if let Some(t) = awaiting_until {
                            if Instant::now() >= t {
                                awaiting_until = None;
                                if state.load(Ordering::SeqCst)
                                    == AssistantState::Listening.code()
                                    && !busy.load(Ordering::SeqCst)
                                {
                                    state.store(AssistantState::Idle.code(), Ordering::SeqCst);
                                    events.emit(AppEvent::State(AssistantState::Idle));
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
    let short = if target.len() > 4 {
        &target[..target.len() - 1]
    } else {
        target.as_str()
    };
    for word in norm.split(|c: char| !c.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        let cw = canon_wake(word);
        if cw == target {
            return true;
        }
        if cw.starts_with(short) && cw.len().abs_diff(target.len()) <= 1 {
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
        .trim_matches(|c: char| matches!(c, ',' | '.' | ':' | ';' | '!' | '¿' | '?' | '¡') || c.is_whitespace())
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
        assert_eq!(strip_wake("oye Jarvis dime la hora", "jarvis"), "oye dime la hora");
    }

    #[test]
    fn recognizes_stop_phrases() {
        assert!(is_stop_phrase("callate"));
        assert!(is_stop_phrase("silencio"));
        assert!(is_stop_phrase("deja de hablar"));
        assert!(!is_stop_phrase("abre la calculadora"));
    }
}
