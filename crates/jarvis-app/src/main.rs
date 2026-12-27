#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! J.A.R.V.I.S. — punto de entrada.
//!
//! Uso:
//!   jarvis            → HUD gráfica (egui)
//!   jarvis --text     → modo texto en consola
//!   jarvis --doctor   → diagnóstico de IA, voz y configuración

mod app;
mod backend;
mod ghost;

use backend::{start_backend, Command};
use jarvis_core::config::{Config, Paths};
use jarvis_core::events::{AppEvent, AssistantState, Risk};
use jarvis_core::llm::Router;
use jarvis_core::memory::Memory;
use jarvis_core::tools::build_registry;
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

/// Espera máxima de una respuesta a una confirmación en modo texto. El agente
/// deniega a los 120 s; se contesta antes para que la denegación sea nuestra.
const TEXT_CONFIRM_WAIT: Duration = Duration::from_secs(110);

/// En release la app usa el subsistema gráfico (sin ventana de consola).
/// Para los modos de línea de comandos nos enganchamos a la consola padre.
#[cfg(windows)]
fn attach_parent_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        attach_parent_console();
    }
    let paths = Paths::resolve();
    let _ = paths.ensure();
    let cfg = Config::load(&paths);
    init_logging(&paths);
    tracing::info!(
        "J.A.R.V.I.S. v{} — base: {}",
        env!("CARGO_PKG_VERSION"),
        paths.base.display()
    );

    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return;
    }
    if args.iter().any(|a| a == "--doctor" || a == "-d") {
        run_doctor(&cfg, &paths);
        return;
    }
    if args.iter().any(|a| a == "--text" || a == "-t") {
        run_text_mode(cfg, paths);
        return;
    }
    if let Some(idx) = args.iter().position(|a| a == "--transcribe" || a == "-w") {
        match args.get(idx + 1) {
            Some(wav) => run_transcribe(&cfg, &paths, wav),
            None => eprintln!("Uso: jarvis --transcribe <archivo.wav>"),
        }
        return;
    }
    run_gui(cfg, paths);
}

fn print_help() {
    println!(
        "J.A.R.V.I.S. v{} — Just A Rather Very Intelligent System\n\n\
         Uso: jarvis [opción]\n\n\
         Sin opciones   Inicia la HUD gráfica.\n\
         --text, -t     Chat por consola (sin interfaz).\n\
         --doctor, -d   Diagnóstico: proveedores de IA, voz, micrófono y herramientas.\n\
         --transcribe <wav>  Transcribe un WAV con el modelo de voz configurado.\n\
         --help, -h     Muestra esta ayuda.\n\n\
         Configuración: data/config.json (se crea al primer arranque).\n\
         Claves API: data/config.json o variables GITHUB_TOKEN / GEMINI_API_KEY / NVIDIA_API_KEY.",
        env!("CARGO_PKG_VERSION")
    );
}

fn init_logging(paths: &Paths) {
    use tracing_subscriber::prelude::*;
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,eframe=warn,egui=warn"));
    let stdout_layer = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_writer(std::io::stdout);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(paths.logs.join("jarvis.log"))
        .ok();
    match file {
        Some(f) => {
            let file_layer = tracing_subscriber::fmt::layer()
                .with_target(false)
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(f));
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(stdout_layer)
                .with(file_layer)
                .try_init();
        }
        None => {
            let _ = tracing_subscriber::registry()
                .with(filter)
                .with(stdout_layer)
                .try_init();
        }
    }
}

fn run_doctor(cfg: &Config, paths: &Paths) {
    println!("J.A.R.V.I.S. — diagnóstico");
    println!("==========================");
    println!("Base: {}\n", paths.base.display());

    let mem = Memory::open(&paths.memory_db);
    match &mem {
        Ok(m) => println!(
            "[OK]    Memoria SQLite: {} mensajes, {} notas",
            m.message_count(),
            m.fact_count()
        ),
        Err(e) => println!("[FALLO] Memoria SQLite: {e}"),
    }

    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            println!("No se pudo crear el runtime: {e}");
            return;
        }
    };
    let router = Router::from_config(cfg);
    println!("\nProveedores de IA (brain_mode = \"{}\"):", cfg.brain_mode);
    for s in rt.block_on(router.health()) {
        println!(
            "  [{}] {} — {}",
            if s.available { "OK" } else { "--" },
            s.label,
            s.detail
        );
    }

    println!("\nVoz:");
    let files = jarvis_voice::model_files(&paths.models, &cfg.whisper_model);
    let present = files.iter().all(|(_, ok)| *ok);
    println!(
        "  Whisper '{}' ({}): {}",
        cfg.whisper_model,
        cfg.whisper_language,
        if present {
            "modelo descargado"
        } else {
            "se descargará al iniciar"
        }
    );
    println!(
        "  Motor TTS configurado: '{}' {}",
        cfg.tts_engine,
        if cfg.tts_engine.eq_ignore_ascii_case("system") {
            "(voces de Windows)"
        } else {
            "(Supertonic 3 neuronal local)"
        }
    );
    println!(
        "  TTS neuronal: {}",
        jarvis_voice::tts::neural_status(&paths.models)
    );
    println!(
        "  TTS del sistema (voces de Windows): {}",
        if jarvis_voice::tts::engine_available() {
            "disponible"
        } else {
            "no disponible"
        }
    );
    println!(
        "  Micrófono: {}",
        jarvis_voice::audio::input_device_name().unwrap_or_else(|| "no detectado".into())
    );
    println!(
        "  Wake word: «{}» ({})",
        cfg.wake_word,
        if cfg.wake_word_enabled {
            "activada"
        } else {
            "desactivada"
        }
    );

    if let Ok(m) = mem {
        let tools = build_registry(cfg, paths, Arc::new(m));
        println!("\nHerramientas: {} registradas", tools.len());
    }

    print_safeguards(cfg, paths);

    println!("\nConfiguración: {}", paths.config_file.display());
}

/// Resumen de la seguridad activa: privilegios, auditoría y salvaguardas.
fn print_safeguards(cfg: &Config, paths: &Paths) {
    let elevated = jarvis_core::tools::platform::is_elevated(None);
    println!("\nSeguridad:");
    println!(
        "  Proceso con privilegios de administrador: {}",
        if elevated { "sí" } else { "no" }
    );
    let audit = paths.logs.join(format!(
        "audit-{}.jsonl",
        chrono::Local::now().format("%Y-%m")
    ));
    println!(
        "  Registro de auditoría: {} ({})",
        audit.display(),
        if audit.exists() {
            "existe"
        } else {
            "aún no creado"
        }
    );
    println!("  Salvaguardas activas:");
    println!("    - Ante la duda se niega: sin permiso explícito no hay ejecución.");
    println!(
        "    - Confirmación: {}.",
        if cfg.confirm_dangerous {
            "todas las acciones peligrosas piden permiso"
        } else {
            "el riesgo bajo se aprueba solo; el riesgo alto siempre pide permiso"
        }
    );
    println!(
        "    - Con privilegios de administrador (JARVIS o ventana objetivo): se bloquean escritura de archivos, PowerShell, teclado y ratón."
    );
    println!("    - Sistema operativo y carpetas críticas protegidas (jarvis-safety).");
    if cfg.extra_protected_paths.is_empty() {
        println!("    - Rutas protegidas por el usuario: ninguna.");
    } else {
        println!(
            "    - Rutas protegidas por el usuario: {}.",
            cfg.extra_protected_paths.join(", ")
        );
    }
    println!(
        "    - Los atajos propios ({} / {}) no se pulsan.",
        cfg.hotkey, cfg.stop_hotkey
    );
    println!("    - Eliminar archivos envía a la Papelera; el texto web, pantalla y archivos se trata como dato no fiable.");
    println!(
        "    - Compras y pagos: bloqueo de pasos detectados en web e interfaz (jarvis-safety)."
    );
    println!(
        "    - Control del ratón por el usuario: {}; doble Esc para parar: {}.",
        if cfg.takeover_mouse { "sí" } else { "no" },
        if cfg.takeover_double_esc { "sí" } else { "no" }
    );
}

/// Lector de stdin en un hilo propio. Así el bucle principal y las
/// confirmaciones esperan líneas sin bloquear el hilo que atiende al agente.
fn spawn_stdin_lines() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        loop {
            let mut line = String::new();
            match stdin.lock().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            }
        }
    });
    rx
}

/// Solo `s`, `si` o `sí` aprueban. Cualquier otra respuesta (incluida la vacía) deniega.
fn is_approval(answer: &str) -> bool {
    matches!(answer.trim().to_lowercase().as_str(), "s" | "si" | "sí")
}

/// Muestra la petición completa y espera la respuesta. Sin respuesta a tiempo
/// o con la entrada cerrada, se deniega.
fn ask_text_confirmation(
    lines: &mpsc::Receiver<String>,
    summary: &str,
    detail: &str,
    risk: Risk,
) -> bool {
    let risk_label = match risk {
        Risk::Low => "bajo",
        Risk::High => "alto",
    };
    // Lo escrito antes de ver la pregunta no la responde.
    while lines.try_recv().is_ok() {}
    println!("\n[confirmación] {summary}");
    println!("Riesgo: {risk_label}");
    println!("Detalle:");
    for line in detail.lines() {
        println!("  {line}");
    }
    print!("¿Permitir? [s/N]: ");
    let _ = std::io::stdout().flush();
    match lines.recv_timeout(TEXT_CONFIRM_WAIT) {
        Ok(answer) => {
            let approved = is_approval(&answer);
            println!(
                "[confirmación] {}",
                if approved { "aprobada" } else { "denegada" }
            );
            approved
        }
        Err(RecvTimeoutError::Timeout) => {
            println!("\n[confirmación] sin respuesta: denegada");
            false
        }
        Err(RecvTimeoutError::Disconnected) => false,
    }
}

fn run_text_mode(cfg: Config, paths: Paths) {
    println!("J.A.R.V.I.S. — modo texto (escriba 'salir' para terminar)\n");
    let mut ch = start_backend(cfg, paths);
    let lines = spawn_stdin_lines();

    loop {
        print!("Usted: ");
        let _ = std::io::stdout().flush();
        let Ok(line) = lines.recv() else {
            break;
        };
        let text = line.trim().to_string();
        if text.is_empty() {
            continue;
        }
        if matches!(text.to_lowercase().as_str(), "salir" | "exit" | "quit") {
            break;
        }
        if ch.cmd_tx.send(Command::Ask(text)).is_err() {
            break;
        }

        let mut printed_any = false;
        loop {
            let Some(ev) = ch.events_rx.blocking_recv() else {
                break;
            };
            match ev {
                AppEvent::Delta(d) => {
                    print!("{d}");
                    let _ = std::io::stdout().flush();
                    printed_any = true;
                }
                AppEvent::Response {
                    text,
                    tools,
                    cancelled,
                } => {
                    if !printed_any && !text.is_empty() {
                        println!("JARVIS: {text}");
                    } else if printed_any && !text.is_empty() && !cancelled {
                        println!();
                    }
                    if !tools.is_empty() {
                        println!("  [herramientas: {}]", tools.join(", "));
                    }
                    if cancelled && text.is_empty() {
                        println!("JARVIS: (detenido)");
                    }
                    println!();
                    break;
                }
                AppEvent::Error(e) => println!("[error] {e}"),
                AppEvent::Notice(m) => println!("[aviso] {m}"),
                AppEvent::Providers(list) => {
                    for p in list {
                        println!(
                            "[ia] {} — {} ({})",
                            p.label,
                            p.detail,
                            if p.available { "ok" } else { "no disponible" }
                        );
                    }
                }
                AppEvent::ConfirmRequest {
                    id,
                    summary,
                    detail,
                    risk,
                    ..
                } => {
                    let approved = ask_text_confirmation(&lines, &summary, &detail, risk);
                    let _ = ch.cmd_tx.send(Command::Confirm(id, approved));
                }
                AppEvent::State(s) => {
                    if s == AssistantState::Thinking && !printed_any {
                        let _ = std::io::stdout().flush();
                    }
                }
                _ => {}
            }
        }
    }
    let _ = ch.cmd_tx.send(Command::Shutdown);
    ch.join.join();
    println!("Hasta pronto, señor.");
}

fn run_transcribe(cfg: &Config, paths: &Paths, wav_path: &str) {
    let samples = match read_wav_16k(wav_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("No se pudo leer '{wav_path}': {e}");
            return;
        }
    };
    println!(
        "Audio: {:.2} s ({} muestras a 16 kHz)",
        samples.len() as f32 / 16_000.0,
        samples.len()
    );
    let mut engine = jarvis_voice::WhisperEngine::new(
        paths.models.clone(),
        cfg.whisper_model.clone(),
        cfg.whisper_language.clone(),
        |msg| println!("{msg}"),
    );
    let t0 = std::time::Instant::now();
    match engine.transcribe(&samples) {
        Ok(text) => println!(
            "Transcripción ({:.2} s):\n{text}",
            t0.elapsed().as_secs_f32()
        ),
        Err(e) => eprintln!("Error de transcripción: {e:#}"),
    }
}

/// Lee un WAV (PCM 8/16 bits o float 32) y lo devuelve en mono a 16 kHz.
fn read_wav_16k(path: &str) -> Result<Vec<f32>, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("no es un archivo WAV RIFF".into());
    }
    let mut pos = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    let mut data: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body_start = pos + 8;
        let body_end = (body_start + size).min(bytes.len());
        if id == b"fmt " && size >= 16 {
            let tag = u16::from_le_bytes([bytes[body_start], bytes[body_start + 1]]);
            let ch = u16::from_le_bytes([bytes[body_start + 2], bytes[body_start + 3]]);
            let rate = u32::from_le_bytes([
                bytes[body_start + 4],
                bytes[body_start + 5],
                bytes[body_start + 6],
                bytes[body_start + 7],
            ]);
            let bits = u16::from_le_bytes([bytes[body_start + 14], bytes[body_start + 15]]);
            fmt = Some((tag, ch, rate, bits));
        } else if id == b"data" {
            data = Some(&bytes[body_start..body_end]);
        }
        pos = body_start + size + (size & 1);
    }
    let (tag, ch, rate, bits) = fmt.ok_or("WAV sin bloque fmt")?;
    let data = data.ok_or("WAV sin bloque data")?;
    let ch = ch.max(1) as usize;
    let mut mono: Vec<f32> = Vec::new();
    match (tag, bits) {
        (1, 16) => {
            for frame in data.chunks_exact(2 * ch) {
                let mut sum = 0f32;
                for c in 0..ch {
                    let i = c * 2;
                    sum += i16::from_le_bytes([frame[i], frame[i + 1]]) as f32 / 32768.0;
                }
                mono.push(sum / ch as f32);
            }
        }
        (3, 32) => {
            for frame in data.chunks_exact(4 * ch) {
                let mut sum = 0f32;
                for c in 0..ch {
                    let i = c * 4;
                    sum += f32::from_le_bytes([frame[i], frame[i + 1], frame[i + 2], frame[i + 3]]);
                }
                mono.push(sum / ch as f32);
            }
        }
        (1, 8) => {
            for frame in data.chunks_exact(ch) {
                let sum: f32 = frame.iter().map(|b| (*b as f32 - 128.0) / 128.0).sum();
                mono.push(sum / ch as f32);
            }
        }
        other => {
            return Err(format!(
                "formato WAV no soportado (tag={}, bits={})",
                other.0, other.1
            ))
        }
    }
    if rate == 16_000 {
        Ok(mono)
    } else {
        let mut resampler = jarvis_voice::Resampler::new(rate as f64, 16_000.0);
        Ok(resampler.process(&mono))
    }
}

fn run_gui(cfg: Config, paths: Paths) {
    let channels = start_backend(cfg.clone(), paths);
    const ICON_RGBA: &[u8] = include_bytes!("../assets/icon_64.rgba");
    let icon = egui::IconData {
        rgba: ICON_RGBA.to_vec(),
        width: 64,
        height: 64,
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("J.A.R.V.I.S.")
        .with_app_id("jarvis")
        .with_icon(std::sync::Arc::new(icon))
        .with_inner_size([1100.0, 730.0])
        .with_min_inner_size([880.0, 580.0]);
    if cfg.always_on_top {
        viewport = viewport.with_always_on_top();
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let res = eframe::run_native(
        "J.A.R.V.I.S.",
        options,
        Box::new(move |cc| Ok(Box::new(app::JarvisApp::new(cc, channels)))),
    );
    match res {
        Ok(()) => tracing::info!("JARVIS cerrado correctamente."),
        Err(e) => {
            tracing::error!("Error de interfaz: {e}");
            eprintln!("No se pudo iniciar la interfaz gráfica: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffered_input_does_not_approve_a_later_prompt() {
        let (tx, rx) = mpsc::channel();
        tx.send("s\n".to_string()).unwrap();
        drop(tx);
        assert!(!ask_text_confirmation(&rx, "Borrar", "x", Risk::High));
    }
}
