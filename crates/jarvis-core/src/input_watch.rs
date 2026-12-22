//! Vigila el ratón y el teclado físicos para detectar que el usuario toma el
//! control. La entrada generada por JARVIS (inyectada) se ignora.

use crate::control::TurnControl;
use std::sync::{Arc, RwLock};

/// Se llama con `"raton"` o `"esc"` cuando hay que detener al agente.
pub type OnStop = Arc<dyn Fn(&'static str) + Send + Sync>;

/// Arranca la vigilancia (una sola vez por proceso).
///
/// El ratón solo detiene mientras `gui_active` está activo; la doble pulsación
/// de Esc detiene siempre. Antes de llamar a `on_stop` se activa `cancel` en el
/// turno en curso, si lo hay. Fuera de Windows no hace nada y devuelve `false`.
pub fn spawn(
    ctl: Arc<RwLock<Option<TurnControl>>>,
    on_stop: OnStop,
    mouse: bool,
    double_esc: bool,
) -> bool {
    #[cfg(windows)]
    {
        win::spawn(ctl, on_stop, mouse, double_esc)
    }
    #[cfg(not(windows))]
    {
        let _ = (ctl, on_stop, mouse, double_esc);
        false
    }
}

#[cfg(windows)]
mod win {
    use super::{OnStop, TurnControl};
    use jarvis_safety::takeover::{PhysicalInput, Takeover};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{channel, Sender};
    use std::sync::{Arc, OnceLock, RwLock};
    use std::time::Instant;
    use windows::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetCursorPos, GetMessageW, SetWindowsHookExW,
        KBDLLHOOKSTRUCT, LLKHF_INJECTED, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL,
        WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEHWHEEL,
        WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN,
    };

    static EVENTS: OnceLock<Sender<(PhysicalInput, Instant)>> = OnceLock::new();
    static ESC_DOWN: AtomicBool = AtomicBool::new(false);

    /// Los ganchos solo encolan: nunca esperan a un bloqueo.
    fn send(ev: PhysicalInput) {
        if let Some(tx) = EVENTS.get() {
            let _ = tx.send((ev, Instant::now()));
        }
    }

    unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            if info.flags & LLMHF_INJECTED == 0 {
                match wparam.0 as u32 {
                    WM_MOUSEMOVE => {
                        // La posición aún es la anterior al movimiento.
                        let mut now = POINT::default();
                        if GetCursorPos(&mut now).is_ok() {
                            send(PhysicalInput::Move {
                                dx: info.pt.x.saturating_sub(now.x),
                                dy: info.pt.y.saturating_sub(now.y),
                            });
                        }
                    }
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
                    | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => send(PhysicalInput::Click),
                    _ => {}
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe extern "system" fn key_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 {
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if info.flags.0 & LLKHF_INJECTED.0 == 0 && info.vkCode == u32::from(VK_ESCAPE.0) {
                match wparam.0 as u32 {
                    // Las repeticiones de una tecla mantenida no se reenvían.
                    WM_KEYDOWN | WM_SYSKEYDOWN => {
                        if !ESC_DOWN.swap(true, Ordering::SeqCst) {
                            send(PhysicalInput::Esc);
                        }
                    }
                    WM_KEYUP | WM_SYSKEYUP => ESC_DOWN.store(false, Ordering::SeqCst),
                    _ => {}
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    pub fn spawn(
        ctl: Arc<RwLock<Option<TurnControl>>>,
        on_stop: OnStop,
        mouse: bool,
        double_esc: bool,
    ) -> bool {
        if !mouse && !double_esc {
            return false;
        }
        let (tx, rx) = channel();
        if EVENTS.set(tx).is_err() {
            return false;
        }

        std::thread::spawn(move || {
            let start = Instant::now();
            let mut takeover = Takeover::default();
            for (ev, at) in rx {
                let current = ctl.read().unwrap_or_else(|e| e.into_inner()).clone();
                let armed = current
                    .as_ref()
                    .is_some_and(|c| c.gui_active.load(Ordering::SeqCst));
                let now = at.saturating_duration_since(start).as_millis() as u64;
                // Tras aprobar, el ratón aún se está moviendo hacia su sitio.
                let grace = matches!(ev, PhysicalInput::Move { .. })
                    && current.as_ref().is_some_and(TurnControl::mouse_grace);
                if takeover.feed(ev, now, armed && !grace) {
                    if let Some(c) = &current {
                        c.cancel.store(true, Ordering::SeqCst);
                    }
                    on_stop(if ev == PhysicalInput::Esc {
                        "esc"
                    } else {
                        "raton"
                    });
                }
            }
        });

        // Los ganchos de bajo nivel necesitan un bucle de mensajes en su hilo.
        std::thread::spawn(move || unsafe {
            if mouse {
                if let Err(e) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), None, 0) {
                    tracing::warn!("No se pudo vigilar el ratón: {e}");
                }
            }
            if double_esc {
                if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), None, 0) {
                    tracing::warn!("No se pudo vigilar el teclado: {e}");
                }
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                DispatchMessageW(&msg);
            }
        });
        true
    }
}
