//! HUD de J.A.R.V.I.S. en egui: arc reactor animado, chat con streaming,
//! estado del sistema, confirmaciones y ajustes.

use crate::backend::{BackendChannels, BackendJoin, Command};
use crate::ghost::{self, Ghost};
use chrono::Datelike;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Frame, Key, Layout, Margin, Pos2, RichText,
    ScrollArea, Sense, Stroke, Ui, Vec2,
};
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use jarvis_core::config::{Config, Paths};
use jarvis_core::events::{AppEvent, AssistantState, ProviderStatus, Risk};
use jarvis_core::text::{month_name, truncate_chars, weekday_name};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use sysinfo::{Disks, System};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

/// Plazo tras mostrar una confirmación antes de poder pulsar «Permitir».
const CONFIRM_ARM: Duration = Duration::from_millis(700);

// ── Paleta Arc Reactor ──────────────────────────────────────────
const BG: Color32 = Color32::from_rgb(6, 9, 14);
const PANEL: Color32 = Color32::from_rgb(10, 15, 24);
const PANEL_LIGHT: Color32 = Color32::from_rgb(15, 23, 36);
const BORDER: Color32 = Color32::from_rgb(22, 38, 56);
const ACCENT: Color32 = Color32::from_rgb(0, 212, 255);
const ACCENT_DIM: Color32 = Color32::from_rgb(0, 110, 140);
const TEXT: Color32 = Color32::from_rgb(220, 232, 244);
const MUTED: Color32 = Color32::from_rgb(110, 130, 155);
const USER_BG: Color32 = Color32::from_rgb(18, 34, 52);
const WARN: Color32 = Color32::from_rgb(255, 125, 90);
const GOOD: Color32 = Color32::from_rgb(70, 230, 160);
const DANGER: Color32 = Color32::from_rgb(235, 55, 70);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    User,
    Assistant,
}

#[derive(Clone)]
struct ChatMsg {
    role: Role,
    text: String,
    tools: Vec<String>,
    streaming: bool,
}

impl ChatMsg {
    fn user(text: &str) -> Self {
        Self {
            role: Role::User,
            text: text.to_string(),
            tools: vec![],
            streaming: false,
        }
    }
}

#[derive(Clone)]
struct Toast {
    text: String,
    until: Instant,
    error: bool,
}

enum Action {
    None,
    Send,
    Interrupt,
    Panic,
    Unlock,
    ToggleTts,
    ToggleMic,
}

/// Confirmación pendiente de decisión del usuario.
#[derive(Clone)]
struct PendingConfirm {
    id: u64,
    tool: String,
    summary: String,
    detail: String,
    risk: Risk,
    voice_ok: bool,
    shown_at: Instant,
}

/// Atajo global registrado y su especificación normalizada.
#[derive(Default)]
struct HotkeySlot {
    hk: Option<HotKey>,
    spec: Option<String>,
}

pub struct JarvisApp {
    cmd_tx: UnboundedSender<Command>,
    events_rx: UnboundedReceiver<AppEvent>,
    state: Arc<AtomicU8>,
    level: Arc<AtomicU32>,
    tts_enabled: Arc<AtomicBool>,
    wake_enabled: Arc<AtomicBool>,
    /// Hay una tarea en curso (lo lleva el backend, no el estado visible).
    busy: Arc<AtomicBool>,
    ghost: Arc<std::sync::Mutex<Ghost>>,
    /// Herramientas bloqueadas por la parada de emergencia.
    locked: Arc<AtomicBool>,
    cfg: Config,
    paths: Paths,

    messages: Vec<ChatMsg>,
    status_line: String,
    providers: Vec<ProviderStatus>,
    toasts: Vec<Toast>,
    /// Confirmaciones en cola; se muestra la primera.
    confirms: Vec<PendingConfirm>,

    input: String,
    focus_input: bool,
    show_settings: bool,
    settings_draft: Option<Config>,
    ptt: bool,
    /// Hasta cuándo vale la primera pulsación de PARADA (hay que pulsar dos veces).
    panic_armed_until: Option<Instant>,
    smoothed_level: f32,

    sys: Option<System>,
    disks: Option<Disks>,
    cpu_usage: f32,
    mem_used_gb: f64,
    mem_total_gb: f64,
    disks_text: String,
    last_metrics: Instant,

    hotkey_manager: Option<GlobalHotKeyManager>,
    /// Mostrar/ocultar el HUD.
    hotkey_show: HotkeySlot,
    /// Detener la tarea (envía `Command::Interrupt`).
    hotkey_stop: HotkeySlot,
    capture_excluded: bool,
    visible: bool,
    backend_join: Option<BackendJoin>,
}

/// Registra `spec` en `slot`, liberando antes el atajo anterior.
fn bind_hotkey(
    manager: &GlobalHotKeyManager,
    slot: &mut HotkeySlot,
    spec: &str,
) -> Result<(), String> {
    let spec_norm = spec.trim().to_lowercase();
    if slot.spec.as_deref() == Some(spec_norm.as_str()) {
        return Ok(());
    }
    if let Some(old) = slot.hk.take() {
        let _ = manager.unregister(old);
    }
    slot.spec = None;
    let hk = parse_hotkey(&spec_norm).ok_or_else(|| "formato no válido".to_string())?;
    manager.register(hk).map_err(|e| e.to_string())?;
    tracing::info!("Atajo global registrado: {spec_norm}");
    slot.hk = Some(hk);
    slot.spec = Some(spec_norm);
    Ok(())
}

impl JarvisApp {
    pub fn new(cc: &eframe::CreationContext<'_>, ch: BackendChannels) -> Self {
        configure_style(&cc.egui_ctx);

        let hotkey_manager = GlobalHotKeyManager::new().ok();
        let mut hotkey_show = HotkeySlot::default();
        let mut hotkey_stop = HotkeySlot::default();
        if let Some(m) = &hotkey_manager {
            if let Err(e) = bind_hotkey(m, &mut hotkey_show, &ch.cfg.hotkey) {
                tracing::warn!("Atajo global «{}»: {e}", ch.cfg.hotkey);
            }
            if let Err(e) = bind_hotkey(m, &mut hotkey_stop, &ch.cfg.stop_hotkey) {
                tracing::warn!("Atajo de parada «{}»: {e}", ch.cfg.stop_hotkey);
            }
        }

        let mut sys = System::new_all().ok();
        if let Some(s) = &mut sys {
            s.refresh_cpu_usage();
            s.refresh_memory();
        }
        let disks = Disks::new_with_refreshed_list().ok();

        let greeting = format!(
            "Sistemas en línea. ¿En qué puedo asistirle, {}?",
            ch.cfg.user_name.to_lowercase()
        );

        Self {
            cmd_tx: ch.cmd_tx,
            events_rx: ch.events_rx,
            state: ch.state,
            level: ch.level,
            tts_enabled: ch.tts_enabled,
            wake_enabled: ch.wake_enabled,
            busy: ch.busy,
            ghost: Default::default(),
            locked: ch.locked,
            cfg: ch.cfg,
            paths: ch.paths,
            backend_join: Some(ch.join),
            messages: vec![ChatMsg {
                role: Role::Assistant,
                text: greeting,
                tools: vec![],
                streaming: false,
            }],
            status_line: String::new(),
            providers: vec![],
            toasts: vec![],
            confirms: vec![],
            input: String::new(),
            focus_input: true,
            show_settings: false,
            settings_draft: None,
            ptt: false,
            panic_armed_until: None,
            smoothed_level: 0.0,
            sys,
            disks,
            cpu_usage: 0.0,
            mem_used_gb: 0.0,
            mem_total_gb: 0.0,
            disks_text: String::new(),
            last_metrics: Instant::now() - Duration::from_secs(5),
            hotkey_manager,
            hotkey_show,
            hotkey_stop,
            capture_excluded: false,
            visible: true,
        }
    }

    fn state_now(&self) -> AssistantState {
        AssistantState::from_code(self.state.load(Ordering::Relaxed))
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            until: Instant::now() + Duration::from_secs(6),
            error,
        });
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn toggle_window(&mut self, ctx: &egui::Context) {
        self.visible = !self.visible;
        if self.visible {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.focus_input = true;
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        }
    }

    fn update_metrics(&mut self) {
        if self.last_metrics.elapsed() < Duration::from_secs(1) {
            return;
        }
        self.last_metrics = Instant::now();
        if let Some(sys) = &mut self.sys {
            sys.refresh_cpu_usage();
            sys.refresh_memory();
            self.cpu_usage = sys.global_cpu_usage();
            self.mem_used_gb = sys.used_memory() as f64 / 1_073_741_824.0;
            self.mem_total_gb = sys.total_memory() as f64 / 1_073_741_824.0;
        }
        if let Some(disks) = &mut self.disks {
            disks.refresh(true);
            if let Some(d) = disks.iter().find(|d| {
                d.mount_point()
                    .to_string_lossy()
                    .to_lowercase()
                    .starts_with("c:")
            }) {
                let free = d.available_space() as f64 / 1_073_741_824.0;
                let total = d.total_space() as f64 / 1_073_741_824.0;
                self.disks_text = format!("C: {:.0} GB libres de {:.0} GB", free, total);
            }
        }
    }

    /// El cursor fantasma acompaña mientras JARVIS trabaja.
    fn ghost_visible(&self) -> bool {
        self.cfg.ghost_cursor && self.busy.load(Ordering::SeqCst)
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.events_rx.try_recv() {
            match ev {
                AppEvent::State(s) => match s {
                    AssistantState::Thinking => self.ensure_placeholder(),
                    AssistantState::Recording => self.ptt = true,
                    // Al volver a reposo no queda grabación pendiente: la siguiente
                    // pulsación de «Hablar» debe grabar, no cancelar.
                    AssistantState::Idle => self.ptt = false,
                    _ => {}
                },
                AppEvent::Transcript(text) => self.push_user(&text),
                AppEvent::Delta(d) => {
                    self.ensure_placeholder();
                    if let Some(last) = self.messages.last_mut() {
                        last.text.push_str(&d);
                    }
                }
                AppEvent::Response {
                    text,
                    tools,
                    cancelled,
                } => {
                    let has_streaming = self
                        .messages
                        .last()
                        .map(|m| m.role == Role::Assistant && m.streaming)
                        .unwrap_or(false);
                    if has_streaming {
                        if let Some(last) = self.messages.last_mut() {
                            last.streaming = false;
                            if cancelled {
                                if last.text.trim().is_empty() {
                                    last.text = "(interrumpido)".into();
                                }
                            } else if !text.trim().is_empty() {
                                last.text = text;
                            }
                            last.tools = tools;
                        }
                    } else if !cancelled && !text.trim().is_empty() {
                        self.messages.push(ChatMsg {
                            role: Role::Assistant,
                            text,
                            tools,
                            streaming: false,
                        });
                    }
                }
                AppEvent::Cursor(cue) => self
                    .ghost
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .cue(cue),
                AppEvent::Status(s) => self.status_line = s,
                AppEvent::Error(e) => self.toast(e, true),
                AppEvent::Notice(n) => self.toast(n, false),
                AppEvent::ConfirmRequest {
                    id,
                    tool,
                    summary,
                    detail,
                    risk,
                    voice_ok,
                } => {
                    if !self.confirms.iter().any(|c| c.id == id) {
                        self.confirms.push(PendingConfirm {
                            id,
                            tool,
                            summary,
                            detail,
                            risk,
                            voice_ok,
                            shown_at: Instant::now(),
                        });
                    }
                }
                // Resuelta o cerrada (el backend deniega al cerrarla): sale de la pantalla.
                AppEvent::ConfirmClosed { id } => self.confirms.retain(|c| c.id != id),
                AppEvent::Providers(list) => self.providers = list,
                AppEvent::Level(_) => {}
                AppEvent::Stopped { reason } => self.toast(reason, false),
                // El estado real está en el indicador compartido `locked`.
                AppEvent::ToolsLocked(_) => {}
            }
        }
    }

    /// Añade un mensaje del usuario. Si el asistente está escribiendo, va antes de
    /// su burbuja para que la respuesta siga en su sitio.
    fn push_user(&mut self, text: &str) {
        let streaming_last = self
            .messages
            .last()
            .is_some_and(|m| m.role == Role::Assistant && m.streaming);
        let at = if streaming_last {
            self.messages.len() - 1
        } else {
            self.messages.len()
        };
        self.messages.insert(at, ChatMsg::user(text));
    }

    fn ensure_placeholder(&mut self) {
        let has_streaming = self
            .messages
            .last()
            .map(|m| m.role == Role::Assistant && m.streaming)
            .unwrap_or(false);
        if !has_streaming {
            self.messages.push(ChatMsg {
                role: Role::Assistant,
                text: String::new(),
                tools: vec![],
                streaming: true,
            });
        }
    }

    /// Envía lo escrito. Con una tarea en curso es una indicación (`Steer`) que
    /// el agente recoge en su siguiente paso; si no, es una orden nueva.
    fn send_typed(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.input.clear();
        self.push_user(&text);
        let cmd = if self.busy.load(Ordering::SeqCst) {
            Command::Steer(text)
        } else {
            Command::Ask(text)
        };
        let _ = self.cmd_tx.send(cmd);
        self.focus_input = true;
    }

    // ── Cabecera ────────────────────────────────────────────────
    fn ui_header(&mut self, ui: &mut Ui) {
        egui::Panel::top("cabecera")
            .exact_size(66.0)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(BG)
                    .inner_margin(Margin::symmetric(18, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    // Logotipo: barra + título
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(4.0, 38.0), Sense::hover());
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(2), ACCENT);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("J.A.R.V.I.S.")
                                .size(21.0)
                                .strong()
                                .color(ACCENT),
                        );
                        ui.label(
                            RichText::new("JUST A RATHER VERY INTELLIGENT SYSTEM")
                                .size(9.0)
                                .color(MUTED),
                        );
                    });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(RichText::new("Ajustes").size(12.5).color(TEXT))
                                    .fill(PANEL_LIGHT)
                                    .stroke(Stroke::new(1.0, BORDER))
                                    .corner_radius(9),
                            )
                            .clicked()
                        {
                            self.show_settings = true;
                        }
                        ui.add_space(6.0);
                        if self.providers.is_empty() {
                            chip(ui, &format!("IA · {}", ai_mode_label(&self.cfg)), MUTED);
                        } else {
                            let providers = self.providers.clone();
                            for p in providers {
                                chip(
                                    ui,
                                    &format!("{} · {}", p.label, p.detail),
                                    if p.available { GOOD } else { WARN },
                                );
                            }
                        }
                    });
                });
            });
    }

    // ── Panel izquierdo: arc reactor + métricas ─────────────────
    fn ui_reactor(&mut self, ui: &mut Ui, t: f64) {
        let state = self.state_now();
        let wake_on = self.wake_enabled.load(Ordering::Relaxed);
        let level = self.smoothed_level;
        let status_line = self.status_line.clone();
        let cfg = self.cfg.clone();
        let cpu = self.cpu_usage;
        let mem_used = self.mem_used_gb;
        let mem_total = self.mem_total_gb;
        let disks_text = self.disks_text.clone();

        egui::Panel::left("reactor")
            .exact_size(252.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(14, 12)),
            )
            .show(ui, |ui| {
                ui.label(RichText::new("NÚCLEO ARC").size(10.5).strong().color(MUTED));
                let size = (ui.available_width()).min(206.0);
                ui.add_space(2.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), size),
                    Layout::centered_and_justified(egui::Direction::TopDown),
                    |ui| {
                        let (resp, painter) =
                            ui.allocate_painter(Vec2::splat(size), Sense::hover());
                        draw_reactor(&painter, resp.rect, t, state, level);
                    },
                );
                ui.add_space(4.0);
                ui.vertical_centered(|ui| {
                    let color = match state {
                        AssistantState::Idle => ACCENT_DIM,
                        AssistantState::Listening | AssistantState::Recording => ACCENT,
                        AssistantState::Thinking => ACCENT,
                        AssistantState::Speaking => GOOD,
                    };
                    ui.label(
                        RichText::new(state.label())
                            .size(15.0)
                            .strong()
                            .color(color),
                    );
                    let hint = match state {
                        AssistantState::Idle => {
                            if !cfg.mic_enabled {
                                "Escriba una orden abajo".to_string()
                            } else if wake_on {
                                format!("Diga «{}» o escriba abajo", cfg.wake_word)
                            } else {
                                "Pulse Hablar o escriba abajo".to_string()
                            }
                        }
                        AssistantState::Listening => "Esperando su orden…".to_string(),
                        AssistantState::Recording => {
                            "Grabando… pulse Hablar para cancelar".to_string()
                        }
                        AssistantState::Thinking => {
                            if status_line.is_empty() {
                                "Procesando…".to_string()
                            } else {
                                truncate_chars(&status_line, 44)
                            }
                        }
                        AssistantState::Speaking => format!(
                            "Diga «{}», «para», «cállate» o «silencio» para interrumpir",
                            cfg.wake_word
                        ),
                    };
                    ui.label(RichText::new(hint).size(11.0).color(MUTED));
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // Métricas del sistema
                let mem_frac = if mem_total > 0.0 {
                    (mem_used / mem_total) as f32
                } else {
                    0.0
                };
                metric_bar(
                    ui,
                    "CPU",
                    cpu / 100.0,
                    &format!("{cpu:.0}%"),
                    if cpu > 85.0 { WARN } else { ACCENT },
                );
                metric_bar(
                    ui,
                    "RAM",
                    mem_frac,
                    &format!("{mem_used:.1} / {mem_total:.0} GB"),
                    if mem_frac > 0.9 { WARN } else { ACCENT },
                );
                if !disks_text.is_empty() {
                    ui.add_space(2.0);
                    ui.label(RichText::new(disks_text).size(10.5).color(MUTED));
                }

                ui.add_space(8.0);
                let now = chrono::Local::now();
                ui.label(
                    RichText::new(now.format("%H:%M:%S").to_string())
                        .size(26.0)
                        .color(TEXT),
                );
                ui.label(
                    RichText::new(format!(
                        "{}, {} de {} de {}",
                        weekday_name(&cfg.language, now.weekday().num_days_from_monday()),
                        now.day(),
                        month_name(&cfg.language, now.month()),
                        now.year(),
                    ))
                    .size(11.0)
                    .color(MUTED),
                );

                // Pie del panel
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.label(
                        RichText::new(format!("v{} · Rust · egui", env!("CARGO_PKG_VERSION")))
                            .size(10.0)
                            .color(ACCENT_DIM),
                    );
                });
            });
    }

    // ── Panel central: chat + entrada ───────────────────────────
    fn ui_chat(&mut self, ui: &mut Ui, t: f64) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin {
                left: 16,
                right: 16,
                top: 12,
                bottom: 12,
            }))
            .show(ui, |ui| {
                let now = Instant::now();
                self.toasts.retain(|toast| toast.until > now);
                let toasts = self.toasts.clone();
                for toast in &toasts {
                    Frame::new()
                        .fill(if toast.error {
                            Color32::from_rgb(48, 22, 18)
                        } else {
                            PANEL_LIGHT
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if toast.error { WARN } else { ACCENT_DIM },
                        ))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.label(RichText::new(&toast.text).size(12.0).color(if toast.error {
                                WARN
                            } else {
                                TEXT
                            }));
                        });
                    ui.add_space(2.0);
                }

                let mut action = Action::None;

                // Parada de emergencia: herramientas bloqueadas hasta reactivarlas.
                if self.locked.load(Ordering::SeqCst) {
                    Frame::new()
                        .fill(Color32::from_rgb(60, 12, 16))
                        .stroke(Stroke::new(1.0, DANGER))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(
                                        "Parada de emergencia: herramientas bloqueadas. Pulse «Reactivar» o diga «reactivar».",
                                    )
                                    .size(13.0)
                                    .strong()
                                    .color(DANGER),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if pill(ui, "Reactivar", 110.0, GOOD, Some(Stroke::new(1.0, GOOD)))
                                        .clicked()
                                    {
                                        action = Action::Unlock;
                                    }
                                });
                            });
                        });
                    ui.add_space(4.0);
                }

                // Confirmación: se muestra la primera de la cola.
                let mut confirm_action: Option<(u64, bool)> = None;
                if let Some(c) = self.confirms.first().cloned() {
                    let can_allow = c.shown_at.elapsed() >= CONFIRM_ARM;
                    Frame::new()
                        .fill(Color32::from_rgb(42, 28, 12))
                        .stroke(Stroke::new(1.0, WARN))
                        .corner_radius(10)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!("¿Permitir «{}»?", c.tool))
                                    .size(14.0)
                                    .strong()
                                    .color(WARN),
                            );
                            ui.label(RichText::new(&c.summary).size(13.0).color(TEXT));
                            ui.label(
                                RichText::new(format!(
                                    "Riesgo: {}",
                                    if c.risk == Risk::High { "alto" } else { "bajo" }
                                ))
                                .size(11.5)
                                .color(MUTED),
                            );
                            // Detalle completo, sin recortar; se desplaza si no cabe.
                            ScrollArea::vertical()
                                .id_salt("confirm_detail")
                                .max_height(160.0)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&c.detail)
                                            .monospace()
                                            .size(11.5)
                                            .color(TEXT),
                                    );
                                });
                            ui.horizontal(|ui| {
                                // Denegar es la opción por defecto: va primero.
                                if pill(ui, "Denegar", 96.0, WARN, Some(Stroke::new(1.0, WARN)))
                                    .clicked()
                                {
                                    confirm_action = Some((c.id, false));
                                }
                                let allowed = ui
                                    .add_enabled_ui(can_allow, |ui| {
                                        pill(ui, "Permitir", 96.0, GOOD, Some(Stroke::new(1.0, GOOD)))
                                            .clicked()
                                    })
                                    .inner;
                                if allowed {
                                    confirm_action = Some((c.id, true));
                                }
                                ui.label(
                                    RichText::new(if c.voice_ok {
                                        "Puede decir «confirmo»"
                                    } else {
                                        "Requiere clic"
                                    })
                                    .size(11.5)
                                    .color(MUTED),
                                );
                            });
                        });
                    ui.add_space(4.0);
                }

                // Historial de chat
                let input_h = 64.0;
                let chat_h = (ui.available_height() - input_h).max(120.0);
                let state = self.state_now();
                let messages = &self.messages;
                let last_streaming_empty = messages
                    .last()
                    .map(|m| m.streaming && m.text.is_empty())
                    .unwrap_or(false);
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width(), chat_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                for msg in messages {
                                    draw_message(ui, msg, t, state);
                                }
                                if last_streaming_empty && state == AssistantState::Thinking {
                                    let dots = ((t * 2.5) as usize) % 4;
                                    ui.label(
                                        RichText::new(format!(
                                            "pensando{}",
                                            ".".repeat(dots.max(1))
                                        ))
                                        .size(12.5)
                                        .color(MUTED),
                                    );
                                }
                            });
                    },
                );

                ui.add_space(6.0);

                // Barra de entrada
                let busy = self.busy.load(Ordering::SeqCst);
                Frame::new()
                    .fill(PANEL_LIGHT)
                    .stroke(Stroke::new(1.0, BORDER))
                    .corner_radius(14)
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Con una tarea en curso, Enviar pasa una indicación.
                                let (send_label, send_w) = if busy {
                                    ("Indicar", 88.0)
                                } else {
                                    ("Enviar", 84.0)
                                };
                                if pill(
                                    ui,
                                    send_label,
                                    send_w,
                                    ACCENT,
                                    Some(Stroke::new(1.0, ACCENT)),
                                )
                                .clicked()
                                {
                                    action = Action::Send;
                                }

                                if busy
                                    && pill(ui, "Detener", 92.0, WARN, Some(Stroke::new(1.0, WARN)))
                                        .on_hover_text("Detiene la tarea en curso.")
                                        .clicked()
                                {
                                    action = Action::Interrupt;
                                }

                                // Parada de emergencia: dos pulsaciones para no bloquear
                                // las herramientas por un clic accidental.
                                let panic_armed = self
                                    .panic_armed_until
                                    .is_some_and(|until| Instant::now() < until);
                                if pill(
                                    ui,
                                    if panic_armed { "¿PARADA?" } else { "PARADA" },
                                    96.0,
                                    DANGER,
                                    Some(Stroke::new(1.0, DANGER)),
                                )
                                .on_hover_text(if panic_armed {
                                    "Pulse otra vez para detener todo y bloquear las herramientas."
                                } else {
                                    "Parada de emergencia (pulse dos veces): detiene todo y bloquea las herramientas hasta reactivarlas."
                                })
                                .clicked()
                                {
                                    if panic_armed {
                                        self.panic_armed_until = None;
                                        action = Action::Panic;
                                    } else {
                                        self.panic_armed_until =
                                            Some(Instant::now() + Duration::from_secs(4));
                                    }
                                }

                                let tts_on = self.tts_enabled.load(Ordering::Relaxed);
                                if pill(
                                    ui,
                                    if tts_on { "Voz ON" } else { "Voz OFF" },
                                    78.0,
                                    if tts_on { GOOD } else { MUTED },
                                    None,
                                )
                                .clicked()
                                {
                                    action = Action::ToggleTts;
                                }

                                let editing = self.ptt || state == AssistantState::Recording;
                                if pill(
                                    ui,
                                    if editing { "Grabando" } else { "Hablar" },
                                    94.0,
                                    if editing { WARN } else { ACCENT },
                                    None,
                                )
                                .clicked()
                                {
                                    action = Action::ToggleMic;
                                }

                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.input)
                                        .desired_width(ui.available_width())
                                        .frame(Frame::new())
                                        .margin(Margin::symmetric(6, 7))
                                        .font(FontId::proportional(15.0))
                                        .text_color(TEXT)
                                        .hint_text("Escriba una orden o diga «Jarvis»…"),
                                );
                                if self.focus_input {
                                    resp.request_focus();
                                    self.focus_input = false;
                                }
                                // egui quita el foco al pulsar Enter en un TextEdit de una línea:
                                // el patrón correcto es lost_focus() + Enter.
                                if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                    action = Action::Send;
                                }
                            });
                        });
                    });

                if let Some((id, ok)) = confirm_action {
                    self.confirms.retain(|c| c.id != id);
                    let _ = self.cmd_tx.send(Command::Confirm(id, ok));
                }
                match action {
                    Action::None => {}
                    Action::Send => self.send_typed(),
                    Action::Interrupt => {
                        let _ = self.cmd_tx.send(Command::Interrupt);
                    }
                    Action::Panic => {
                        let _ = self.cmd_tx.send(Command::Panic);
                    }
                    Action::Unlock => {
                        let _ = self.cmd_tx.send(Command::Unlock);
                    }
                    Action::ToggleTts => {
                        let on = !self.tts_enabled.load(Ordering::Relaxed);
                        self.tts_enabled.store(on, Ordering::Relaxed);
                        let _ = self.cmd_tx.send(Command::SetTts(on));
                        self.toast(
                            if on {
                                "Voz activada."
                            } else {
                                "Voz silenciada."
                            },
                            false,
                        );
                    }
                    Action::ToggleMic => {
                        let editing = self.ptt || self.state_now() == AssistantState::Recording;
                        if editing {
                            self.ptt = false;
                            let _ = self.cmd_tx.send(Command::SetPtt(false));
                        } else {
                            self.ptt = true;
                            let _ = self.cmd_tx.send(Command::SetPtt(true));
                        }
                    }
                }
            });
    }

    // ── Ventana de ajustes ──────────────────────────────────────
    /// Borrador de ajustes a partir de la config activa y de los interruptores rápidos.
    fn draft_from_current(&self) -> Config {
        let mut draft = self.cfg.clone();
        draft.tts_enabled = self.tts_enabled.load(Ordering::Relaxed);
        draft.wake_word_enabled = self.wake_enabled.load(Ordering::Relaxed);
        draft
    }

    /// Registra en caliente los dos atajos globales (libera los anteriores).
    fn apply_hotkeys(&mut self, show: &str, stop: &str) {
        let Some(manager) = &self.hotkey_manager else {
            return;
        };
        let mut errors = Vec::new();
        if let Err(e) = bind_hotkey(manager, &mut self.hotkey_show, show) {
            errors.push(format!("No se pudo registrar el atajo «{show}»: {e}"));
        }
        if let Err(e) = bind_hotkey(manager, &mut self.hotkey_stop, stop) {
            errors.push(format!(
                "No se pudo registrar el atajo de parada «{stop}»: {e}"
            ));
        }
        for msg in errors {
            tracing::warn!("{msg}");
            self.toast(msg, true);
        }
    }

    /// Valida, aplica en la interfaz y manda la configuración al backend.
    fn save_settings(&mut self, ctx: &egui::Context, mut draft: Config) {
        draft.normalize_fields();
        if parse_hotkey(&draft.hotkey).is_none() {
            self.toast("Atajo global no válido. Ejemplo: ctrl+shift+j", true);
            self.show_settings = true;
            self.settings_draft = Some(draft);
            return;
        }
        if parse_hotkey(&draft.stop_hotkey).is_none() {
            self.toast("Atajo de parada no válido. Ejemplo: ctrl+shift+k", true);
            self.show_settings = true;
            self.settings_draft = Some(draft);
            return;
        }

        let old = self.cfg.clone();
        let cfg = draft;
        self.cfg = cfg.clone();
        self.tts_enabled.store(cfg.tts_enabled, Ordering::Relaxed);
        self.wake_enabled
            .store(cfg.wake_word_enabled, Ordering::Relaxed);
        self.apply_hotkeys(&cfg.hotkey, &cfg.stop_hotkey);
        if cfg.always_on_top != old.always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if cfg.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }
        let _ = self.cmd_tx.send(Command::ApplyConfig(Box::new(cfg)));
        self.show_settings = false;
        self.settings_draft = None;
        self.focus_input = true;
        self.toast("Configuración guardada y aplicada.", false);
    }

    fn ui_settings(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut open = true;
        let mut draft = self
            .settings_draft
            .take()
            .unwrap_or_else(|| self.draft_from_current());
        let providers = self.providers.clone();
        let paths = self.paths.clone();
        let mut action = 0u8; // 1 = guardar, 2 = comprobar proveedores, 3 = cancelar
        let mut hotkey_invalid = false;
        let mut stop_hotkey_invalid = false;
        let mut open_file: Option<String> = None;

        egui::Window::new("Ajustes de J.A.R.V.I.S.")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(730.0)
            .default_height(640.0)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ScrollArea::vertical()
                    .max_height(540.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        // ── GENERAL ──
                        ui.label(RichText::new("GENERAL").size(11.0).strong().color(ACCENT));
                        egui::Grid::new("cfg_general")
                            .num_columns(2)
                            .spacing([14.0, 8.0])
                            .show(ui, |ui| {
                                ui.label("Tu nombre");
                                ui.add(
                                    egui::TextEdit::singleline(&mut draft.user_name)
                                        .desired_width(320.0)
                                        .hint_text("Señor"),
                                );
                                ui.end_row();

                                ui.label("Idioma");
                                egui::ComboBox::from_id_salt("cfg_language")
                                    .selected_text(language_label(&draft.language))
                                    .show_ui(ui, |ui| {
                                        for code in ["es", "en", "ca", "fr", "de", "pt", "it"] {
                                            ui.selectable_value(
                                                &mut draft.language,
                                                code.to_string(),
                                                language_label(code),
                                            );
                                        }
                                    });
                                ui.end_row();

                                ui.label("Atajo global");
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut draft.hotkey)
                                            .desired_width(220.0)
                                            .hint_text("ctrl+shift+j"),
                                    );
                                    hotkey_invalid = parse_hotkey(&draft.hotkey).is_none();
                                    if hotkey_invalid {
                                        ui.label(
                                            RichText::new(
                                                "No válido. Ejemplos: ctrl+shift+j, alt+f5, ctrl+alt+h",
                                            )
                                            .size(11.0)
                                            .color(WARN),
                                        );
                                    }
                                });
                                ui.end_row();

                                ui.label("Atajo de parada");
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut draft.stop_hotkey)
                                            .desired_width(220.0)
                                            .hint_text("ctrl+shift+k"),
                                    );
                                    stop_hotkey_invalid = parse_hotkey(&draft.stop_hotkey).is_none();
                                    if stop_hotkey_invalid {
                                        ui.label(
                                            RichText::new("No válido. Ejemplo: ctrl+shift+k")
                                                .size(11.0)
                                                .color(WARN),
                                        );
                                    }
                                });
                                ui.end_row();

                                ui.label("Ventana");
                                ui.checkbox(&mut draft.always_on_top, "Siempre encima");
                                ui.end_row();

                                ui.label("Control del equipo");
                                ui.vertical(|ui| {
                                    ui.checkbox(
                                        &mut draft.takeover_mouse,
                                        "Detener si el usuario mueve el ratón",
                                    );
                                    ui.checkbox(
                                        &mut draft.takeover_double_esc,
                                        "Detener con doble Esc",
                                    );
                                    ui.label(
                                        RichText::new("Se aplica al reiniciar JARVIS.")
                                            .size(11.0)
                                            .color(MUTED),
                                    );
                                });
                                ui.end_row();
                            });

                        ui.add_space(6.0);
                        ui.separator();

                        // ── INTELIGENCIA ──
                        ui.label(RichText::new("INTELIGENCIA").size(11.0).strong().color(ACCENT));
                        egui::Grid::new("cfg_ai")
                            .num_columns(2)
                            .spacing([14.0, 8.0])
                            .show(ui, |ui| {
                                ui.label("Modo");
                                egui::ComboBox::from_id_salt("cfg_brain_mode")
                                    .selected_text(brain_mode_label(&draft.brain_mode))
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut draft.brain_mode,
                                            "auto".to_string(),
                                            "Automático (nube y, si falla, Ollama)",
                                        );
                                        ui.selectable_value(
                                            &mut draft.brain_mode,
                                            "cloud".to_string(),
                                            "Solo nube",
                                        );
                                        ui.selectable_value(
                                            &mut draft.brain_mode,
                                            "local".to_string(),
                                            "Solo Ollama local",
                                        );
                                    });
                                ui.end_row();

                                ui.label("Proveedor preferido");
                                egui::ComboBox::from_id_salt("cfg_cloud_provider")
                                    .selected_text(provider_label(&draft.cloud_provider))
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut draft.cloud_provider,
                                            "github".to_string(),
                                            "GitHub Models",
                                        );
                                        ui.selectable_value(
                                            &mut draft.cloud_provider,
                                            "gemini".to_string(),
                                            "Google Gemini",
                                        );
                                        ui.selectable_value(
                                            &mut draft.cloud_provider,
                                            "nvidia".to_string(),
                                            "NVIDIA NIM",
                                        );
                                    });
                                ui.end_row();

                                ui.label("Creatividad");
                                ui.add(
                                    egui::Slider::new(&mut draft.temperature, 0.0..=1.5)
                                        .fixed_decimals(2),
                                );
                                ui.end_row();

                                ui.label("Tiempo máximo de respuesta");
                                ui.add(
                                    egui::DragValue::new(&mut draft.llm_timeout_secs)
                                        .range(10..=600)
                                        .suffix(" s"),
                                );
                                ui.end_row();

                                ui.label("Pasos máximos del agente");
                                ui.add(
                                    egui::DragValue::new(&mut draft.max_agent_steps).range(6..=50),
                                );
                                ui.end_row();

                                ui.label("Cursor");
                                ui.checkbox(&mut draft.ghost_cursor, "Mostrar cursor de JARVIS");
                                ui.end_row();

                                ui.label("Confirmaciones");
                                ui.checkbox(
                                    &mut draft.confirm_dangerous,
                                    "Pedir confirmación también en acciones de bajo riesgo",
                                );
                                ui.end_row();
                            });

                        ui.add_space(4.0);
                        egui::CollapsingHeader::new("NVIDIA NIM (build.nvidia.com)")
                            .default_open(draft.cloud_provider == "nvidia")
                            .show(ui, |ui| {
                                egui::Grid::new("cfg_nvidia")
                                    .num_columns(2)
                                    .spacing([14.0, 8.0])
                                    .show(ui, |ui| {
                                        ui.label("Clave API");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.nvidia_api_key)
                                                .password(true)
                                                .desired_width(360.0)
                                                .hint_text("nvapi-…"),
                                        );
                                        ui.end_row();
                                        ui.label("Modelo");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.nvidia_model)
                                                .desired_width(360.0)
                                                .hint_text("qwen/qwen4-35b-a3b"),
                                        );
                                        ui.end_row();
                                        ui.label("Razonamiento");
                                        egui::ComboBox::from_id_salt("cfg_nvidia_thinking")
                                            .selected_text(thinking_label(&draft.nvidia_thinking))
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut draft.nvidia_thinking,
                                                    "off".to_string(),
                                                    thinking_label("off"),
                                                );
                                                ui.selectable_value(
                                                    &mut draft.nvidia_thinking,
                                                    "on".to_string(),
                                                    thinking_label("on"),
                                                );
                                            });
                                        ui.end_row();
                                    });
                            });
                        egui::CollapsingHeader::new("GitHub Models")
                            .default_open(draft.cloud_provider == "github")
                            .show(ui, |ui| {
                                egui::Grid::new("cfg_github")
                                    .num_columns(2)
                                    .spacing([14.0, 8.0])
                                    .show(ui, |ui| {
                                        ui.label("Token");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.github_token)
                                                .password(true)
                                                .desired_width(360.0)
                                                .hint_text("github_pat_…"),
                                        );
                                        ui.end_row();
                                        ui.label("Modelo");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.github_model)
                                                .desired_width(360.0)
                                                .hint_text("gpt-4o-mini"),
                                        );
                                        ui.end_row();
                                    });
                            });
                        egui::CollapsingHeader::new("Google Gemini")
                            .default_open(draft.cloud_provider == "gemini")
                            .show(ui, |ui| {
                                egui::Grid::new("cfg_gemini")
                                    .num_columns(2)
                                    .spacing([14.0, 8.0])
                                    .show(ui, |ui| {
                                        ui.label("Clave API");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.gemini_api_key)
                                                .password(true)
                                                .desired_width(360.0)
                                                .hint_text("AIza…"),
                                        );
                                        ui.end_row();
                                        ui.label("Modelo");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.gemini_model)
                                                .desired_width(360.0)
                                                .hint_text("gemini-2.5-flash"),
                                        );
                                        ui.end_row();
                                    });
                            });
                        egui::CollapsingHeader::new("Ollama local")
                            .default_open(draft.brain_mode == "local")
                            .show(ui, |ui| {
                                egui::Grid::new("cfg_ollama")
                                    .num_columns(2)
                                    .spacing([14.0, 8.0])
                                    .show(ui, |ui| {
                                        ui.label("Servidor");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.ollama_host)
                                                .desired_width(360.0)
                                                .hint_text("http://localhost:11434"),
                                        );
                                        ui.end_row();
                                        ui.label("Modelo");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut draft.ollama_model)
                                                .desired_width(360.0)
                                                .hint_text("qwen2.5:7b"),
                                        );
                                        ui.end_row();
                                    });
                            });

                        ui.add_space(4.0);
                        if providers.is_empty() {
                            ui.label(RichText::new("Comprobando proveedores…").size(12.0).color(MUTED));
                        } else {
                            for p in &providers {
                                ui.horizontal(|ui| {
                                    let (dot, _) =
                                        ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        dot.center(),
                                        4.0,
                                        if p.available { GOOD } else { WARN },
                                    );
                                    ui.label(
                                        RichText::new(format!("{} — {}", p.label, p.detail))
                                            .size(12.0)
                                            .color(if p.available { TEXT } else { MUTED }),
                                    );
                                });
                            }
                        }
                        if ui.button("Comprobar proveedores").clicked() {
                            action = 2;
                        }

                        ui.add_space(6.0);
                        ui.separator();

                        // ── VOZ ──
                        ui.label(RichText::new("VOZ").size(11.0).strong().color(ACCENT));
                        egui::Grid::new("cfg_voice")
                            .num_columns(2)
                            .spacing([14.0, 8.0])
                            .show(ui, |ui| {
                                ui.label("Palabra de activación");
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut draft.wake_word)
                                            .desired_width(220.0)
                                            .hint_text("jarvis"),
                                    );
                                    ui.checkbox(
                                        &mut draft.wake_word_enabled,
                                        "Escucha continua con wake word",
                                    );
                                });
                                ui.end_row();

                                ui.label("Micrófono");
                                ui.checkbox(&mut draft.mic_enabled, "Usar micrófono");
                                ui.end_row();

                                ui.label("Sensibilidad de voz");
                                ui.add(
                                    egui::Slider::new(&mut draft.vad_threshold, 0.005..=0.15)
                                        .logarithmic(true)
                                        .fixed_decimals(3),
                                );
                                ui.end_row();

                                ui.label("Modelo de voz (Whisper)");
                                                                        egui::ComboBox::from_id_salt("cfg_whisper_model")
                                            .selected_text(whisper_model_label(&draft.whisper_model))
                                            .show_ui(ui, |ui| {
                                                ui.selectable_value(
                                                    &mut draft.whisper_model,
                                                    "small".to_string(),
                                                    "small — recomendado, rápido (~190 MB)",
                                                );
                                                ui.selectable_value(
                                                    &mut draft.whisper_model,
                                                    "turbo".to_string(),
                                                    "turbo — más preciso, lento (~574 MB)",
                                                );
                                                ui.selectable_value(
                                                    &mut draft.whisper_model,
                                                    "base".to_string(),
                                                    "base — muy rápido, menos preciso (~60 MB)",
                                                );
                                    });
                                ui.end_row();

                                ui.label("Idioma para transcribir");
                                egui::ComboBox::from_id_salt("cfg_whisper_language")
                                    .selected_text(whisper_language_label(&draft.whisper_language))
                                    .show_ui(ui, |ui| {
                                        for code in ["es", "en", "ca", "fr", "de", "pt", "it", "auto"] {
                                            ui.selectable_value(
                                                &mut draft.whisper_language,
                                                code.to_string(),
                                                whisper_language_label(code),
                                            );
                                        }
                                    });
                                ui.end_row();

                                ui.label("Voz hablada (TTS)");
                                ui.checkbox(&mut draft.tts_enabled, "Leer las respuestas en voz alta");
                                ui.end_row();

                                ui.label("Motor de voz");
                                egui::ComboBox::from_id_salt("cfg_tts_engine")
                                    .selected_text(tts_engine_label(&draft.tts_engine))
                                    .show_ui(ui, |ui| {
                                        ui.selectable_value(
                                            &mut draft.tts_engine,
                                            "neural".to_string(),
                                            tts_engine_label("neural"),
                                        );
                                        ui.selectable_value(
                                            &mut draft.tts_engine,
                                            "system".to_string(),
                                            tts_engine_label("system"),
                                        );
                                    });
                                ui.end_row();

                                ui.label("Velocidad de voz");
                                ui.add(
                                    egui::Slider::new(&mut draft.tts_rate, 0.5..=1.5)
                                        .fixed_decimals(2),
                                );
                                ui.end_row();

                                ui.label("Voz preferida");
                                if draft.tts_engine.trim().eq_ignore_ascii_case("system") {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut draft.tts_voice)
                                            .desired_width(360.0)
                                            .hint_text("Nombre (p. ej. Pablo, Helena); vacío = voz del idioma"),
                                    );
                                } else {
                                    egui::ComboBox::from_id_salt("cfg_tts_voice")
                                        .selected_text(neural_voice_label(&draft.tts_voice))
                                        .show_ui(ui, |ui| {
                                            for code in [
                                                "M1", "M2", "M3", "M4", "M5", "F1", "F2", "F3", "F4", "F5",
                                            ] {
                                                ui.selectable_value(
                                                    &mut draft.tts_voice,
                                                    code.to_string(),
                                                    neural_voice_label(code),
                                                );
                                            }
                                        });
                                }
                                ui.end_row();

                                if !draft.tts_engine.trim().eq_ignore_ascii_case("system") {
                                    ui.label("");
                                    ui.label(
                                        RichText::new(
                                            "Supertonic 3 (local, más humano). La primera vez descarga ~404 MB.",
                                        )
                                        .size(11.0)
                                        .color(MUTED),
                                    );
                                    ui.end_row();
                                }
                            });

                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(format!(
                                "Se guarda en {}",
                                paths.config_file.display()
                            ))
                            .size(11.0)
                            .color(MUTED),
                        );
                        ui.horizontal(|ui| {
                            if ui.small_button("Abrir config.json").clicked() {
                                open_file = Some(paths.config_file.display().to_string());
                            }
                            if ui.small_button("Abrir carpeta de datos").clicked() {
                                open_file = Some(paths.data.display().to_string());
                            }
                        });
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    let can_save = !hotkey_invalid && !stop_hotkey_invalid;
                    let save_btn = egui::Button::new(
                        RichText::new("Guardar y aplicar")
                            .strong()
                            .color(if can_save { ACCENT } else { MUTED }),
                    );
                    if ui.add_enabled(can_save, save_btn).clicked() {
                        action = 1;
                    }
                    if ui.button("Cancelar").clicked() {
                        action = 3;
                    }
                    ui.label(
                        RichText::new("Los cambios se aplican al guardar, sin reiniciar.")
                            .size(11.5)
                            .color(MUTED),
                    );
                });
            });

        match action {
            1 => self.save_settings(ctx, draft),
            2 => {
                self.toast("Comprobando proveedores…", false);
                let _ = self.cmd_tx.send(Command::RecheckProviders);
                self.show_settings = true;
                self.settings_draft = Some(draft);
            }
            3 => {
                self.show_settings = false;
                self.settings_draft = None;
            }
            _ => {
                self.show_settings = open;
                self.settings_draft = if open { Some(draft) } else { None };
            }
        }
        if let Some(path) = open_file {
            if let Err(e) = jarvis_core::tools::system::open_local_path(&path) {
                self.toast(e, true);
            }
        }
    }
}

impl Drop for JarvisApp {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(Command::Shutdown);
        if let Some(join) = self.backend_join.take() {
            join.join();
        }
    }
}

impl eframe::App for JarvisApp {
    /// Lógica que corre antes de cada repintado (también con la ventana oculta).
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state() != HotKeyState::Pressed {
                continue;
            }
            if self.hotkey_stop.hk.is_some_and(|hk| hk.id() == ev.id()) {
                let _ = self.cmd_tx.send(Command::Interrupt);
            } else {
                self.toggle_window(ctx);
            }
        }
        // Una vez, con la ventana ya creada: que no salga en capturas ni en el OCR.
        if !self.capture_excluded {
            self.capture_excluded = true;
            jarvis_core::tools::platform::exclude_own_windows_from_capture();
        }
        self.drain_events();
        self.update_metrics();

        // Con el HUD oculto `ui` no corre y el cursor no llegaría a declararse.
        if self.ghost_visible()
            && ctx.input(|i| {
                i.viewport().minimized == Some(true) || i.viewport().visible() == Some(false)
            })
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }

        // Nivel de voz suavizado para el reactor.
        let raw_level = f32::from_bits(self.level.load(Ordering::Relaxed));
        let target = (raw_level * 2.2).clamp(0.0, 1.0);
        self.smoothed_level = self.smoothed_level * 0.74 + target * 0.26;
        ctx.request_repaint_after(Duration::from_millis(33));
    }

    /// Fondo transparente para la ventana del cursor; el HUD pinta sus paneles.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.ghost_visible() {
            ghost::show(&ctx, &self.ghost);
        }
        let t = ctx.input(|i| i.time);
        self.ui_header(ui);
        self.ui_reactor(ui, t);
        self.ui_chat(ui, t);
        if self.show_settings {
            self.ui_settings(&ctx);
        }
    }
}

// ─────────────────────────────────────────────────────────────────────
// Estilos y dibujo
// ─────────────────────────────────────────────────────────────────────

fn configure_style(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG;
    visuals.window_fill = PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(6, 10, 16);
    visuals.faint_bg_color = PANEL_LIGHT;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = Color32::from_rgb(0, 80, 110);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.noninteractive.bg_fill = PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.inactive.bg_fill = PANEL_LIGHT;
    visuals.widgets.inactive.weak_bg_fill = PANEL_LIGHT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(20, 40, 60);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(20, 40, 60);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_DIM);
    visuals.widgets.active.bg_fill = Color32::from_rgb(0, 60, 85);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(0, 60, 85);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    visuals.window_stroke = Stroke::new(1.0, Color32::from_rgb(24, 52, 74));
    visuals.window_corner_radius = CornerRadius::same(12);
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Light, visuals);

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(10.0, 6.0);
        style.spacing.window_margin = Margin::same(14);
    });
}

fn language_label(code: &str) -> &str {
    match code {
        "es" => "Español (es)",
        "en" => "English (en)",
        "ca" => "Català (ca)",
        "fr" => "Français (fr)",
        "de" => "Deutsch (de)",
        "pt" => "Português (pt)",
        "it" => "Italiano (it)",
        other => other,
    }
}

fn brain_mode_label(mode: &str) -> &'static str {
    match mode {
        "local" => "Solo Ollama local",
        "cloud" => "Solo nube",
        _ => "Automático (nube y Ollama)",
    }
}

fn provider_label(provider: &str) -> &'static str {
    match provider {
        "gemini" => "Google Gemini",
        "nvidia" => "NVIDIA NIM",
        _ => "GitHub Models",
    }
}

fn thinking_label(mode: &str) -> &'static str {
    if mode == "on" {
        "Activado"
    } else {
        "Desactivado"
    }
}

fn tts_engine_label(engine: &str) -> &'static str {
    if engine.trim().eq_ignore_ascii_case("system") {
        "Sistema — voces de Windows"
    } else {
        "Neuronal — Supertonic 3 (recomendado)"
    }
}

fn neural_voice_label(code: &str) -> &'static str {
    match jarvis_voice::normalize_neural_voice(code) {
        "M1" => "M1 — masculina 1",
        "M2" => "M2 — masculina 2",
        "M3" => "M3 — masculina 3 (recomendada)",
        "M4" => "M4 — masculina 4",
        "M5" => "M5 — masculina 5",
        "F1" => "F1 — femenina 1",
        "F2" => "F2 — femenina 2",
        "F3" => "F3 — femenina 3",
        "F4" => "F4 — femenina 4",
        _ => "F5 — femenina 5",
    }
}

fn whisper_model_label(model: &str) -> &'static str {
    match model {
        "base" => "base — muy rápido, menos preciso (~60 MB)",
        "small" => "small — recomendado, rápido (~190 MB)",
        _ => "turbo — más preciso, lento (~574 MB)",
    }
}

fn whisper_language_label(code: &str) -> &str {
    match code {
        "auto" => "Automático",
        other => language_label(other),
    }
}

fn ai_mode_label(cfg: &Config) -> String {
    match cfg.brain_mode.as_str() {
        "local" => format!("Ollama · {}", cfg.ollama_model),
        "cloud" => format!("{} · {}", cfg.cloud_provider, "nube"),
        _ => {
            if cfg.github_token.trim().is_empty()
                && cfg.gemini_api_key.trim().is_empty()
                && cfg.nvidia_api_key.trim().is_empty()
            {
                format!("Ollama · {}", cfg.ollama_model)
            } else {
                format!("nube + Ollama")
            }
        }
    }
}

fn chip(ui: &mut Ui, text: &str, color: Color32) {
    Frame::new()
        .fill(PANEL_LIGHT)
        .stroke(Stroke::new(1.0, BORDER))
        .corner_radius(12)
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.5, color);
                ui.label(RichText::new(text).size(11.0).color(TEXT));
            });
        });
}

fn pill(
    ui: &mut Ui,
    label: &str,
    width: f32,
    color: Color32,
    stroke: Option<Stroke>,
) -> egui::Response {
    let fill = if stroke.is_some() {
        Color32::from_rgb(8, 30, 44)
    } else {
        PANEL
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(13.0).strong().color(color))
            .fill(fill)
            .stroke(stroke.unwrap_or(Stroke::new(1.0, BORDER)))
            .corner_radius(10)
            .min_size(Vec2::new(width, 32.0)),
    )
}

fn metric_bar(ui: &mut Ui, label: &str, value: f32, text: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(10.5).strong().color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(text).size(10.5).color(TEXT));
        });
    });
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 5.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(3), Color32::from_rgb(18, 28, 42));
    let fill_w = rect.width() * value.clamp(0.0, 1.0);
    if fill_w > 1.0 {
        let filled = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(filled, CornerRadius::same(3), color);
    }
    ui.add_space(4.0);
}

fn draw_message(ui: &mut Ui, msg: &ChatMsg, t: f64, state: AssistantState) {
    let max_w = (ui.available_width() * 0.86).max(240.0);
    match msg.role {
        Role::User => {
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                Frame::new()
                    .fill(USER_BG)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(30, 58, 86)))
                    .corner_radius(12)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_max_width(max_w);
                        ui.label(RichText::new(&msg.text).size(14.5).color(TEXT));
                    });
            });
            ui.add_space(4.0);
        }
        Role::Assistant => {
            Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, BORDER))
                .corner_radius(12)
                .inner_margin(Margin::symmetric(13, 10))
                .show(ui, |ui| {
                    ui.set_max_width(max_w);
                    ui.label(
                        RichText::new("J.A.R.V.I.S.")
                            .size(10.0)
                            .strong()
                            .color(ACCENT),
                    );
                    ui.add_space(2.0);
                    if msg.text.is_empty() && msg.streaming {
                        let dots = if state == AssistantState::Thinking {
                            ((t * 2.5) as usize) % 4
                        } else {
                            1
                        };
                        ui.label(
                            RichText::new(format!("{}", "· ".repeat(dots.max(1)).trim_end()))
                                .size(15.0)
                                .color(ACCENT),
                        );
                    } else {
                        ui.label(RichText::new(&msg.text).size(14.5).color(TEXT));
                    }
                    if !msg.tools.is_empty() {
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(format!("herramientas: {}", msg.tools.join(", ")))
                                .size(10.5)
                                .color(MUTED),
                        );
                    }
                });
            ui.add_space(6.0);
        }
    }
}

fn arc_points(center: Pos2, radius: f32, start: f64, end: f64, n: usize) -> Vec<Pos2> {
    (0..=n)
        .map(|i| {
            let a = start + (end - start) * i as f64 / n as f64;
            Pos2::new(
                center.x + radius * a.cos() as f32,
                center.y + radius * a.sin() as f32,
            )
        })
        .collect()
}

/// Dibuja el arc reactor animado según el estado y el nivel de micrófono.
pub(crate) fn draw_reactor(
    painter: &egui::Painter,
    rect: egui::Rect,
    t: f64,
    state: AssistantState,
    level: f32,
) {
    let c = rect.center();
    let base = rect.width() * 0.27;
    let (active, speed, core_color) = match state {
        AssistantState::Idle => (0.35, 0.25, ACCENT_DIM),
        AssistantState::Listening => (0.9, 0.6, ACCENT),
        AssistantState::Recording => (1.0, 1.3, ACCENT),
        AssistantState::Thinking => (0.85, 2.6, ACCENT),
        AssistantState::Speaking => (0.8, 1.1, GOOD),
    };
    let pulse = (0.5 + 0.5 * (t * 2.6).sin()) as f32;

    // Halo exterior
    for i in 0..5 {
        let r = base * (1.95 - 0.14 * i as f32) + pulse * 3.0 * active;
        let alpha = (3.0 + 5.0 * active) as u8;
        painter.circle_filled(c, r, Color32::from_rgba_unmultiplied(0, 170, 220, alpha));
    }

    // Anillos giratorios segmentados
    let ring_radii = [1.02_f32, 1.26, 1.52];
    for (ring, factor) in ring_radii.iter().enumerate() {
        let r = base * factor;
        let dir = if ring % 2 == 0 { 1.0 } else { -1.0 };
        let spin = t * speed * dir + ring as f64 * 1.1;
        let segments = 3 + ring * 2;
        let gap = 0.45_f64;
        let span = std::f64::consts::TAU / segments as f64 - gap;
        let color = if active > 0.6 { core_color } else { ACCENT_DIM };
        let width = match ring {
            0 => 2.6,
            1 => 1.8,
            _ => 1.2,
        };
        for s in 0..segments {
            let start = spin + s as f64 * std::f64::consts::TAU / segments as f64;
            let pts = arc_points(c, r, start, start + span, 18);
            painter.add(egui::Shape::line(pts, Stroke::new(width, color)));
        }
    }

    // Anillo de nivel de voz
    let lr = base * 1.78;
    painter.circle_stroke(c, lr, Stroke::new(1.0, Color32::from_rgb(16, 34, 50)));
    let spread = (level.clamp(0.0, 1.0) as f64) * 1.15 + 0.04;
    let start = -std::f64::consts::FRAC_PI_2 - spread;
    let end = start + spread * 2.0;
    let pts = arc_points(c, lr, start, end, 24);
    painter.add(egui::Shape::line(pts, Stroke::new(2.4, ACCENT)));

    // Núcleo
    let core_r = base * 0.6;
    painter.circle_filled(
        c,
        core_r,
        Color32::from_rgba_unmultiplied(0, 200, 240, 18 + (34.0 * active as f32) as u8),
    );
    painter.circle_stroke(c, core_r, Stroke::new(1.6, core_color));
    painter.circle_stroke(
        c,
        core_r * 0.58,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(0, 200, 240, 110)),
    );
    // Bobina: puntos alrededor del núcleo
    for i in 0..10 {
        let a = t * (speed * 0.8) + i as f64 * std::f64::consts::TAU / 10.0;
        let p = Pos2::new(
            c.x + core_r * 0.8 * a.cos() as f32,
            c.y + core_r * 0.8 * a.sin() as f32,
        );
        painter.circle_filled(p, 1.8, core_color);
    }
    // Centro brillante
    let glow_r = core_r * 0.24 + pulse * 1.6;
    painter.circle_filled(
        c,
        glow_r,
        Color32::from_rgba_unmultiplied(170, 240, 255, 170 + (60.0 * active as f32) as u8),
    );
    painter.circle_filled(c, glow_r * 0.55, Color32::from_rgb(235, 252, 255));
}

// ─────────────────────────────────────────────────────────────────────
// Atajo global
// ─────────────────────────────────────────────────────────────────────

fn parse_hotkey(spec: &str) -> Option<HotKey> {
    let mut mods = Modifiers::empty();
    let mut code: Option<Code> = None;
    for part in spec.to_lowercase().split('+').map(|s| s.trim().to_string()) {
        match part.as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "shift" => mods |= Modifiers::SHIFT,
            "alt" => mods |= Modifiers::ALT,
            "super" | "win" | "meta" => mods |= Modifiers::META,
            other => code = parse_code(other),
        }
    }
    code.map(|c| HotKey::new(if mods.is_empty() { None } else { Some(mods) }, c))
}

fn parse_code(s: &str) -> Option<Code> {
    let letters: [(char, Code); 26] = [
        ('a', Code::KeyA),
        ('b', Code::KeyB),
        ('c', Code::KeyC),
        ('d', Code::KeyD),
        ('e', Code::KeyE),
        ('f', Code::KeyF),
        ('g', Code::KeyG),
        ('h', Code::KeyH),
        ('i', Code::KeyI),
        ('j', Code::KeyJ),
        ('k', Code::KeyK),
        ('l', Code::KeyL),
        ('m', Code::KeyM),
        ('n', Code::KeyN),
        ('o', Code::KeyO),
        ('p', Code::KeyP),
        ('q', Code::KeyQ),
        ('r', Code::KeyR),
        ('s', Code::KeyS),
        ('t', Code::KeyT),
        ('u', Code::KeyU),
        ('v', Code::KeyV),
        ('w', Code::KeyW),
        ('x', Code::KeyX),
        ('y', Code::KeyY),
        ('z', Code::KeyZ),
    ];
    let digits: [(char, Code); 10] = [
        ('0', Code::Digit0),
        ('1', Code::Digit1),
        ('2', Code::Digit2),
        ('3', Code::Digit3),
        ('4', Code::Digit4),
        ('5', Code::Digit5),
        ('6', Code::Digit6),
        ('7', Code::Digit7),
        ('8', Code::Digit8),
        ('9', Code::Digit9),
    ];
    if s.chars().count() == 1 {
        let ch = s.chars().next().unwrap();
        if let Some((_, c)) = letters.iter().find(|(l, _)| *l == ch) {
            return Some(*c);
        }
        if let Some((_, c)) = digits.iter().find(|(d, _)| *d == ch) {
            return Some(*c);
        }
    }
    match s {
        "space" => Some(Code::Space),
        "enter" | "return" => Some(Code::Enter),
        "esc" | "escape" => Some(Code::Escape),
        "tab" => Some(Code::Tab),
        "f1" => Some(Code::F1),
        "f2" => Some(Code::F2),
        "f3" => Some(Code::F3),
        "f4" => Some(Code::F4),
        "f5" => Some(Code::F5),
        "f6" => Some(Code::F6),
        "f7" => Some(Code::F7),
        "f8" => Some(Code::F8),
        "f9" => Some(Code::F9),
        "f10" => Some(Code::F10),
        "f11" => Some(Code::F11),
        "f12" => Some(Code::F12),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_hotkey() {
        let hk = parse_hotkey("ctrl+shift+j").expect("hotkey válido");
        assert_eq!(hk.key, Code::KeyJ);
        let hk2 = parse_hotkey("alt+f4").unwrap();
        assert_eq!(hk2.key, Code::F4);
        assert!(parse_hotkey("").is_none());
    }
}
