//! Captura de micrófono (cpal) con re-muestreo a 16 kHz mono y nivel para el HUD.

use crate::vad::SAMPLE_RATE;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Duration;

pub struct Resampler {
    step: f64,
    pos: f64,
    buf: Vec<f32>,
}

impl Resampler {
    pub fn new(in_rate: f64, out_rate: f64) -> Self {
        Self {
            step: (in_rate / out_rate).max(0.0001),
            pos: 0.0,
            buf: Vec::new(),
        }
    }

    pub fn process(&mut self, input: &[f32]) -> Vec<f32> {
        self.buf.extend_from_slice(input);
        let mut out = Vec::new();
        loop {
            let i = self.pos.floor() as usize;
            if i + 1 >= self.buf.len() {
                break;
            }
            let frac = (self.pos - i as f64) as f32;
            let v = self.buf[i] * (1.0 - frac) + self.buf[i + 1] * frac;
            out.push(v);
            self.pos += self.step;
        }
        let consumed = (self.pos.floor() as usize).min(self.buf.len());
        if consumed > 0 {
            self.buf.drain(..consumed);
            self.pos -= consumed as f64;
        }
        out
    }
}

/// Arranca la captura en un hilo propio. Los bloques re-muestreados a 16 kHz
/// llegan por `sink`; el nivel suavizado (f32 en bits) se actualiza en `level`.
pub fn spawn_capture(
    sink: Sender<Vec<f32>>,
    level: Arc<AtomicU32>,
    on_error: Arc<dyn Fn(String) + Send + Sync>,
) {
    std::thread::Builder::new()
        .name("jarvis-audio".into())
        .spawn(move || {
            if let Err(e) = run_capture(sink, level) {
                on_error(e);
            }
        })
        .ok();
}

fn run_capture(sink: Sender<Vec<f32>>, level: Arc<AtomicU32>) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;

    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| "No se encontró micrófono".to_string())?;
    let supported = device
        .default_input_config()
        .map_err(|e| format!("Micrófono sin configuración: {e}"))?;
    let sample_format = supported.sample_format();
    let config: cpal::StreamConfig = supported.config();
    let rate = config.sample_rate;
    let channels = config.channels as usize;

    let stop = Arc::new(AtomicBool::new(false));
    let level_cb = level.clone();
    let stop_cb = stop.clone();

    macro_rules! build {
        ($t:ty, $conv:expr) => {{
            let sink = sink.clone();
            let stop_cb = stop_cb.clone();
            let level_cb = level_cb.clone();
            let convert: fn($t) -> f32 = $conv;
            let mut resampler = Resampler::new(rate as f64, SAMPLE_RATE as f64);
            device.build_input_stream::<$t, _, _>(
                config.clone(),
                move |data: &[$t], _| {
                    if stop_cb.load(Ordering::Relaxed) {
                        return;
                    }
                    let ch = channels.max(1);
                    let mut mono = Vec::with_capacity(data.len() / ch);
                    for frame in data.chunks(ch) {
                        let sum: f32 = frame.iter().map(|v| convert(*v)).sum();
                        mono.push(sum / frame.len() as f32);
                    }
                    let out = resampler.process(&mono);
                    if out.is_empty() {
                        return;
                    }
                    let rms = (out.iter().map(|s| s * s).sum::<f32>() / out.len() as f32).sqrt();
                    let prev = f32::from_bits(level_cb.load(Ordering::Relaxed));
                    let smoothed = prev * 0.7 + rms * 0.3;
                    level_cb.store(smoothed.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                    let _ = sink.send(out);
                },
                move |err| {
                    tracing::warn!("Error de captura de audio: {err}");
                },
                None,
            )
        }};
    }

    let stream = match sample_format {
        SampleFormat::F32 => build!(f32, |v| v),
        SampleFormat::F64 => build!(f64, |v| v as f32),
        SampleFormat::I16 => build!(i16, |v| v as f32 / 32768.0),
        SampleFormat::U16 => build!(u16, |v| (v as f32 - 32768.0) / 32768.0),
        SampleFormat::I32 => build!(i32, |v| v as f32 / 2147483648.0),
        other => {
            return Err(format!("Formato de audio no soportado: {other:?}"));
        }
    }
    .map_err(|e| format!("No se pudo abrir el micrófono: {e}"))?;

    stream
        .play()
        .map_err(|e| format!("No se pudo iniciar el micrófono: {e}"))?;
    tracing::info!("Micrófono abierto: {} Hz, {} canal(es), {:?}", rate, channels, sample_format);

    // Mantener vivo el stream en este hilo.
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(250));
    }
    drop(stream);
    Ok(())
}

/// Nombre del micrófono predeterminado, si existe.
pub fn input_device_name() -> Option<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let device = host.default_input_device()?;
    device.description().ok().map(|d| d.to_string())
}

/// Estado para detener la captura (no lo usa el backend: vive hasta salir).
pub struct CaptureControl {
    pub stop: Arc<AtomicBool>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48k_to_16k() {
        let mut r = Resampler::new(48000.0, 16000.0);
        let input: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.01).sin()).collect();
        let out = r.process(&input);
        assert!(out.len() >= 1595 && out.len() <= 1600, "len={}", out.len());
    }
}
