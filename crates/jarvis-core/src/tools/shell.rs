//! Ejecución de PowerShell con límite de tiempo.
//!
//! Solo se ejecuta el comando reconstruido por `jarvis_safety::shell::parse`.

use crate::text::truncate_chars;
use jarvis_safety::{Decision, KnownDirs};
use std::io::Read;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_OUTPUT: u64 = 1024 * 1024;

#[cfg(windows)]
pub(crate) fn quiet(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
pub(crate) fn quiet(cmd: &mut Command) -> &mut Command {
    cmd
}

/// Ruta completa de Windows PowerShell, para no depender del `PATH`.
pub(crate) fn powershell_exe() -> String {
    match std::env::var("SystemRoot") {
        Ok(root) => format!(r"{root}\System32\WindowsPowerShell\v1.0\powershell.exe"),
        Err(_) => "powershell.exe".to_string(),
    }
}

/// Lee un flujo entero en otro hilo, conservando como mucho [`MAX_OUTPUT`].
fn drain(stream: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(mut s) = stream {
            let _ = s.by_ref().take(MAX_OUTPUT).read_to_end(&mut out);
            let _ = std::io::copy(&mut s, &mut std::io::sink());
        }
        let _ = tx.send(out);
    });
    rx
}

pub(crate) struct Finished {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Ejecuta el proceso y lo mata si vence el plazo o si `stop` lo pide.
pub(crate) fn run_with_timeout(
    mut cmd: Command,
    timeout: Duration,
    stop: &dyn Fn() -> bool,
) -> Result<Finished, String> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    quiet(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("No se pudo ejecutar el proceso: {e}"))?;
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("No se pudo esperar al proceso: {e}"));
            }
        }
        let stopped = stop();
        if stopped || start.elapsed() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(if stopped {
                "Comando detenido por el usuario.".into()
            } else {
                format!(
                    "Tiempo de espera agotado ({} s); el comando se canceló.",
                    timeout.as_secs()
                )
            });
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let wait = Duration::from_secs(2);
    Ok(Finished {
        status,
        stdout: stdout.recv_timeout(wait).unwrap_or_default(),
        stderr: stderr.recv_timeout(wait).unwrap_or_default(),
    })
}

pub fn run_powershell(
    command: &str,
    dirs: &KnownDirs,
    stop: &dyn Fn() -> bool,
) -> Result<String, String> {
    let parsed = jarvis_safety::shell::parse(command.trim()).map_err(|d| match d {
        Decision::Block { reason, .. } => reason,
        _ => "Comando no permitido.".to_string(),
    })?;
    let mut cmd = Command::new(powershell_exe());
    cmd.args(["-NoProfile", "-NonInteractive", "-Command"])
        // El prefijo es fijo: solo hace que los acentos salgan en UTF-8.
        .arg(format!(
            "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; {}",
            parsed.render()
        ))
        .current_dir(&dirs.base);
    let done = run_with_timeout(cmd, TIMEOUT, stop)?;

    let stdout = String::from_utf8_lossy(&done.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&done.stderr).trim().to_string();
    let mut text = stdout;
    if !stderr.is_empty() {
        if !text.is_empty() {
            text.push_str("\n[stderr]\n");
        }
        text.push_str(&stderr);
    }
    if !done.status.success() {
        return Err(format!(
            "PowerShell terminó con error ({}): {}",
            done.status.code().unwrap_or(-1),
            truncate_chars(if text.is_empty() { "sin salida" } else { &text }, 2000)
        ));
    }
    if text.is_empty() {
        Ok("Comando ejecutado sin salida.".into())
    } else {
        Ok(truncate_chars(&text, 4000))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn timeout_and_stop_kill_the_process() {
        let start = Instant::now();
        let mut cmd = Command::new("sleep");
        cmd.arg("20");
        assert!(run_with_timeout(cmd, Duration::from_millis(200), &|| false).is_err());
        let mut cmd = Command::new("sleep");
        cmd.arg("20");
        assert!(run_with_timeout(cmd, TIMEOUT, &|| true).is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn rejects_what_the_parser_rejects() {
        let r = run_powershell("Remove-Item C:\\x", &KnownDirs::default(), &|| false);
        assert!(r.is_err());
    }
}
