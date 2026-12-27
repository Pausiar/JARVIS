//! Cursor fantasma: un reactor de JARVIS que acompaña al puntero y vuela hasta
//! donde va a hacer clic. Idea tomada de freefall. Todo en píxeles físicos.

use crate::app::draw_reactor;
use eframe::egui::{self, Color32, Stroke, Vec2};
use jarvis_core::events::{AssistantState, CursorCue};
use jarvis_core::tools::platform;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TITLE: &str = "JARVIS-cursor";
/// Lado de la ventana, en puntos.
const SIZE: f32 = 96.0;
/// Separación del puntero en reposo.
const REST_OFFSET: Vec2 = Vec2::new(36.0, 36.0);
const STIFFNESS: f32 = 120.0;
const FLIGHT: f32 = 0.32;
const HOLD: Duration = Duration::from_millis(900);
const RIPPLE: f32 = 0.4;
const SHAKE: f32 = 0.35;

enum Mode {
    Rest,
    Fly {
        from: Vec2,
        to: Vec2,
        start: Instant,
    },
    Hold {
        at: Vec2,
        until: Instant,
    },
}

pub struct Ghost {
    pos: Vec2,
    vel: Vec2,
    mode: Mode,
    ripple: Option<Instant>,
    shake: Option<Instant>,
    last: Option<Instant>,
}

impl Default for Ghost {
    fn default() -> Self {
        Self {
            pos: Vec2::ZERO,
            vel: Vec2::ZERO,
            mode: Mode::Rest,
            ripple: None,
            shake: None,
            last: None,
        }
    }
}

impl Ghost {
    pub fn cue(&mut self, cue: CursorCue) {
        self.cue_at(cue, Instant::now());
    }

    fn cue_at(&mut self, cue: CursorCue, now: Instant) {
        match cue {
            CursorCue::Fly { x, y } => {
                self.mode = Mode::Fly {
                    from: self.pos,
                    to: Vec2::new(x as f32, y as f32),
                    start: now,
                }
            }
            CursorCue::Hit => self.ripple = Some(now),
            CursorCue::Miss => self.shake = Some(now),
        }
    }

    /// Avanza la animación; `true` mientras se mueve deprisa.
    fn step(&mut self, now: Instant, pointer: Vec2) -> bool {
        let rest = pointer + REST_OFFSET;
        // La primera vez aparece junto al puntero, sin cruzar la pantalla.
        let Some(last) = self.last.replace(now) else {
            if matches!(self.mode, Mode::Rest) {
                self.pos = rest;
            }
            return true;
        };
        let dt = now
            .saturating_duration_since(last)
            .as_secs_f32()
            .min(1.0 / 30.0);
        match self.mode {
            Mode::Fly { from, to, start } => {
                let t = (now.saturating_duration_since(start).as_secs_f32() / FLIGHT).min(1.0);
                let e = t * t * (3.0 - 2.0 * t);
                // Curva: el punto de control se aparta en perpendicular.
                let d = to - from;
                let control = from + d * 0.5 + Vec2::new(-d.y, d.x) * 0.18;
                let a = from + (control - from) * e;
                let b = control + (to - control) * e;
                self.pos = a + (b - a) * e;
                if t >= 1.0 {
                    self.vel = Vec2::ZERO;
                    self.mode = Mode::Hold {
                        at: to,
                        until: now + HOLD,
                    };
                }
                true
            }
            Mode::Hold { at, until } => {
                self.pos = at;
                if now >= until {
                    self.mode = Mode::Rest;
                }
                true
            }
            Mode::Rest => {
                let damping = 2.0 * STIFFNESS.sqrt() * 0.72;
                self.vel += ((rest - self.pos) * STIFFNESS - self.vel * damping) * dt;
                self.pos += self.vel * dt;
                (rest - self.pos).length() > 1.0
            }
        }
    }

    /// Progreso (0..1) de un efecto, si sigue activo.
    fn progress(since: &mut Option<Instant>, now: Instant, length: f32) -> Option<f32> {
        let t = now.saturating_duration_since((*since)?).as_secs_f32() / length;
        if t >= 1.0 {
            *since = None;
            return None;
        }
        Some(t)
    }
}

/// Declara la ventana del cursor. Dejar de llamarla la cierra.
pub fn show(ctx: &egui::Context, ghost: &Arc<Mutex<Ghost>>) {
    let builder = egui::ViewportBuilder::default()
        .with_title(TITLE)
        .with_inner_size([SIZE, SIZE])
        .with_decorations(false)
        .with_resizable(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_mouse_passthrough(true)
        .with_active(false)
        .with_taskbar(false)
        .with_has_shadow(false);
    let ghost = ghost.clone();
    ctx.show_viewport_deferred(
        egui::ViewportId::from_hash_of(TITLE),
        builder,
        move |ui, _| {
            let now = Instant::now();
            let mut g = ghost.lock().unwrap_or_else(|e| e.into_inner());
            let (px, py) = platform::cursor_pos().unwrap_or_default();
            let mut busy = g.step(now, Vec2::new(px as f32, py as f32));
            let ripple = Ghost::progress(&mut g.ripple, now, RIPPLE);
            let shake = Ghost::progress(&mut g.shake, now, SHAKE).map_or(0.0, |t| {
                (t * 3.0 * std::f32::consts::TAU).sin() * 9.0 * (1.0 - t)
            });
            busy |= ripple.is_some() || shake != 0.0;
            platform::place_overlay(TITLE, (g.pos.x + shake) as i32, g.pos.y as i32);
            drop(g);

            let rect = ui.max_rect();
            let painter = ui.painter();
            let time = ui.input(|i| i.time);
            draw_reactor(painter, rect, time, AssistantState::Thinking, 0.0);
            if let Some(t) = ripple {
                let alpha = (255.0 * (1.0 - t)) as u8;
                painter.circle_stroke(
                    rect.center(),
                    rect.width() * (0.15 + 0.33 * t),
                    Stroke::new(3.0, Color32::from_rgba_unmultiplied(0, 220, 255, alpha)),
                );
            }
            // La animación del reactor sigue aunque no se mueva.
            ui.ctx()
                .request_repaint_after(Duration::from_millis(if busy { 16 } else { 40 }));
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advance(g: &mut Ghost, from: Instant, frames: u32, pointer: Vec2) -> Instant {
        let mut now = from;
        for _ in 0..frames {
            now += Duration::from_millis(16);
            g.step(now, pointer);
        }
        now
    }

    #[test]
    fn flies_to_the_target_then_returns_to_the_pointer() {
        let (mut g, t0) = (Ghost::default(), Instant::now());
        g.step(t0, Vec2::ZERO);
        g.cue_at(CursorCue::Fly { x: 800, y: 600 }, t0);
        let t1 = advance(&mut g, t0, 22, Vec2::ZERO);
        assert!(
            (g.pos - Vec2::new(800.0, 600.0)).length() < 1.0,
            "{:?}",
            g.pos
        );
        advance(&mut g, t1, 240, Vec2::ZERO);
        assert!((g.pos - REST_OFFSET).length() < 1.0, "{:?}", g.pos);
    }

    #[test]
    fn long_pause_does_not_blow_up() {
        let (mut g, t0) = (Ghost::default(), Instant::now());
        g.step(t0, Vec2::ZERO);
        g.step(t0 + Duration::from_secs(30), Vec2::new(500.0, 500.0));
        assert!(g.pos.length() < 1000.0);
    }
}
