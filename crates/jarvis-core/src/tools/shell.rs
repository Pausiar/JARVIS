//! Ejecución de PowerShell con límite de tiempo.

use crate::text::truncate_chars;
use std::process::Command;
use std::time::Duration;

#[cfg(windows)]
fn quiet(cmd: &mut Command) -> &mut Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW)
}

#[cfg(not(windows))]
fn quiet(cmd: &mut Command) -> &mut Command {
    cmd
}

pub fn run_powershell(command: &str) -> Result<String, String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("Comando vacío".into());
    }
    let command_owned = command.to_string();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &command_owned]);
        quiet(&mut cmd);
        let res = cmd.output();
        let _ = tx.send(res);
    });

    match rx.recv_timeout(Duration::from_secs(30)) {
        Ok(Ok(output)) => {
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let mut text = String::new();
            if !stdout.is_empty() {
                text.push_str(&stdout);
            }
            if !stderr.is_empty() {
                if !text.is_empty() {
                    text.push_str("\n[stderr]\n");
                }
                text.push_str(&stderr);
            }
            if !output.status.success() {
                return Err(format!(
                    "PowerShell terminó con error ({}): {}",
                    output.status.code().unwrap_or(-1),
                    truncate_chars(if text.is_empty() { "sin salida" } else { &text }, 2000)
                ));
            }
            if text.is_empty() {
                Ok("Comando ejecutado sin salida.".into())
            } else {
                Ok(truncate_chars(&text, 4000))
            }
        }
        Ok(Err(e)) => Err(format!("No se pudo ejecutar PowerShell: {e}")),
        Err(_) => Err("Tiempo de espera agotado (30 s); el comando se canceló.".into()),
    }
}
