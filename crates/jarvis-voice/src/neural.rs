//! Voz neuronal local (Supertonic 3, ONNX en CPU), descarga del modelo y
//! reproducción del audio por el altavoz con cola y parada inmediata.

use crate::audio::Resampler;
use anyhow::{bail, Context, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Carpeta del modelo dentro de `data/models`.
pub const MODEL_DIR_NAME: &str = "supertonic3";

/// Voces del modelo (5 masculinas, 5 femeninas). Todas hablan todos los idiomas.
pub const NEURAL_VOICES: [&str; 10] = ["M1", "M2", "M3", "M4", "M5", "F1", "F2", "F3", "F4", "F5"];
/// Voz masculina por defecto (tono grave y pausado, estilo mayordomo).
pub const DEFAULT_NEURAL_VOICE: &str = "M3";

/// Tamaño aproximado de la descarga en MB (para mostrar en la interfaz).
pub const MODEL_DOWNLOAD_MB: u64 = 404;

const HF_BASE: &str = "https://huggingface.co/Supertone/supertonic-3/resolve/main";

const MODEL_FILES: [&str; 17] = [
    "onnx/tts.json",
    "onnx/unicode_indexer.json",
    "onnx/duration_predictor.onnx",
    "onnx/text_encoder.onnx",
    "onnx/vocoder.onnx",
    "onnx/vector_estimator.onnx",
    "voice_styles/M1.json",
    "voice_styles/M2.json",
    "voice_styles/M3.json",
    "voice_styles/M4.json",
    "voice_styles/M5.json",
    "voice_styles/F1.json",
    "voice_styles/F2.json",
    "voice_styles/F3.json",
    "voice_styles/F4.json",
    "voice_styles/F5.json",
    "LICENSE",
];

pub fn neural_model_dir(models_root: &Path) -> PathBuf {
    models_root.join(MODEL_DIR_NAME)
}

fn file_ok(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 1024)
        .unwrap_or(false)
}

/// `true` si todos los archivos del modelo Supertonic 3 están descargados.
pub fn neural_model_present(models_root: &Path) -> bool {
    let dir = neural_model_dir(models_root);
    MODEL_FILES.iter().all(|rel| file_ok(&dir.join(rel)))
}

/// Normaliza el nombre de voz al formato del modelo (`M1`..`F5`).
pub fn normalize_neural_voice(hint: &str) -> &'static str {
    let up = hint.trim().to_ascii_uppercase();
    NEURAL_VOICES
        .iter()
        .find(|v| **v == up)
        .copied()
        .unwrap_or(DEFAULT_NEURAL_VOICE)
}

/// Código de idioma del modelo; `"na"` = lo detecta solo.
pub fn neural_language(language: &str) -> &'static str {
    let code = language.trim().to_ascii_lowercase();
    match code.as_str() {
        "en" => "en",
        "es" => "es",
        "fr" => "fr",
        "de" => "de",
        "it" => "it",
        "pt" => "pt",
        "nl" => "nl",
        "pl" => "pl",
        "ru" => "ru",
        "uk" => "uk",
        "ro" => "ro",
        "bg" => "bg",
        "cs" => "cs",
        "da" => "da",
        "el" => "el",
        "et" => "et",
        "fi" => "fi",
        "hi" => "hi",
        "hr" => "hr",
        "hu" => "hu",
        "id" => "id",
        "ja" => "ja",
        "ko" => "ko",
        "lt" => "lt",
        "lv" => "lv",
        "sk" => "sk",
        "sl" => "sl",
        "sv" => "sv",
        "tr" => "tr",
        "vi" => "vi",
        "ar" => "ar",
        _ => "na",
    }
}

/// Descarga el modelo (si falta) y devuelve la carpeta. Bloqueante.
pub fn ensure_neural_model(
    models_root: &Path,
    on_status: &(dyn Fn(String) + Send + Sync),
    cancel: &AtomicBool,
) -> Result<PathBuf> {
    let dir = neural_model_dir(models_root);
    if neural_model_present(models_root) {
        return Ok(dir);
    }
    std::fs::create_dir_all(dir.join("onnx")).context("crear carpeta del modelo de voz")?;
    std::fs::create_dir_all(dir.join("voice_styles")).context("crear carpeta de voces")?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .user_agent(concat!("JARVIS/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("cliente HTTP")?;
    for (i, rel) in MODEL_FILES.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            bail!("descarga cancelada");
        }
        let dest = dir.join(rel);
        if file_ok(&dest) {
            continue;
        }
        let url = format!("{HF_BASE}/{rel}");
        on_status(format!(
            "Descargando voz neuronal ({}/{}): {}",
            i + 1,
            MODEL_FILES.len(),
            rel.rsplit('/').next().unwrap_or(rel)
        ));
        tracing::info!("Descargando modelo de voz: {url}");
        let mut resp = client
            .get(&url)
            .send()
            .with_context(|| format!("descargar {rel}"))?
            .error_for_status()
            .with_context(|| format!("descargar {rel}"))?;
        let part = dest.with_extension("part");
        let mut f = std::fs::File::create(&part).with_context(|| format!("crear {part:?}"))?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(f);
                let _ = std::fs::remove_file(&part);
                bail!("descarga cancelada");
            }
            let n = resp
                .read(&mut buf)
                .with_context(|| format!("descargar {rel}"))?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n])
                .with_context(|| format!("guardar {rel}"))?;
        }
        f.flush().ok();
        drop(f);
        if !file_ok(&part) {
            let _ = std::fs::remove_file(&part);
            bail!("La descarga de {rel} quedó vacía");
        }
        std::fs::rename(&part, &dest).with_context(|| format!("mover {rel}"))?;
    }
    if !neural_model_present(models_root) {
        bail!("El modelo de voz neuronal está incompleto");
    }
    Ok(dir)
}

/// Motor Supertonic 3 en un runtime tokio propio (métodos async internos).
pub struct NeuralEngine {
    rt: tokio::runtime::Runtime,
    engine: supertonic3_tts::TtsEngine,
    sample_rate: u32,
}

impl NeuralEngine {
    pub fn load(model_dir: &Path) -> Result<Self> {
        let rt = tokio::runtime::Builder::new_current_thread().build()?;
        let engine = rt
            .block_on(supertonic3_tts::TtsEngine::new(
                model_dir.join("onnx"),
                model_dir.to_path_buf(),
                false,
            ))
            .map_err(|e| anyhow::anyhow!("cargar Supertonic 3: {e}"))?;
        let sr = rt.block_on(engine.sample_rate()).max(8000) as u32;
        Ok(Self {
            rt,
            engine,
            sample_rate: sr,
        })
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Sintetiza `text` y devuelve PCM mono f32 a `sample_rate()`. Bloqueante.
    pub fn synthesize(
        &self,
        text: &str,
        voice: &str,
        speed: f32,
        language: &str,
    ) -> Result<Vec<f32>> {
        let voice = normalize_neural_voice(voice);
        let lang = neural_language(language);
        let speed = speed.clamp(0.6, 1.8);
        let pcm = self
            .rt
            .block_on(self.engine.synthesize_with_options(
                text,
                Some(voice),
                speed,
                1.0,
                Some(lang),
                None,
            ))
            .map_err(|e| anyhow::anyhow!("síntesis Supertonic 3: {e}"))?;
        if pcm.is_empty() {
            bail!("síntesis vacía");
        }
        Ok(pcm)
    }
}

/// Decisión de la cola de voz: algo pedido en la generación `item` solo sigue
/// vigente si no ha habido ningún `stop()` desde entonces.
pub(crate) fn is_current(item: u64, current: u64) -> bool {
    item == current
}

#[derive(Default)]
struct PlayBuffer {
    samples: Vec<f32>,
    pos: usize,
    /// Generación de parada a la que pertenecen las muestras.
    generation: u64,
}

impl PlayBuffer {
    /// Vacía la cola si sus muestras son anteriores al último `stop()`.
    fn discard_if_stale(&mut self, current: u64) {
        if !is_current(self.generation, current) {
            self.samples.clear();
            self.pos = 0;
            self.generation = current;
        }
    }

    /// Añade muestras de la generación `item`; devuelve `false` si ya caducaron.
    fn push(&mut self, pcm: &[f32], item: u64, current: u64) -> bool {
        self.discard_if_stale(current);
        if !is_current(item, current) {
            return false;
        }
        if self.pos >= self.samples.len() {
            self.samples.clear();
            self.pos = 0;
        }
        self.samples.extend_from_slice(pcm);
        true
    }
}

struct SharedPlayback {
    buf: Mutex<PlayBuffer>,
    active: AtomicBool,
    /// Contador de paradas, compartido con el `TtsHandle`.
    stop_generation: Arc<AtomicU64>,
}

/// Salida de audio para la voz neuronal: cola de muestras mono al ritmo del
/// dispositivo, con `enqueue` (añade frases) y `clear` (corta al instante).
pub struct AudioPlayer {
    _stream: cpal::Stream,
    shared: Arc<SharedPlayback>,
    in_rate: u32,
    device_rate: u32,
    device_name: String,
}

impl AudioPlayer {
    pub fn new(in_rate: u32) -> Result<Self> {
        Self::with_stop_generation(in_rate, Arc::default())
    }

    /// Como `new`, pero calla en cuanto cambia `stop_generation`.
    pub(crate) fn with_stop_generation(
        in_rate: u32,
        stop_generation: Arc<AtomicU64>,
    ) -> Result<Self> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        use cpal::SampleFormat;

        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("No se encontró altavoz"))?;
        let device_name = device
            .description()
            .map(|d| d.to_string())
            .unwrap_or_else(|_| "altavoz".into());
        let supported = device
            .default_output_config()
            .map_err(|e| anyhow::anyhow!("Altavoz sin configuración: {e}"))?;
        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.config();
        let device_rate = config.sample_rate.max(8000);
        let channels = (config.channels as usize).max(1);

        let shared = Arc::new(SharedPlayback {
            buf: Mutex::new(PlayBuffer::default()),
            active: AtomicBool::new(false),
            stop_generation,
        });

        macro_rules! build_out {
            ($t:ty, $conv:expr) => {{
                let sh = shared.clone();
                let convert: fn(f32) -> $t = $conv;
                device.build_output_stream::<$t, _, _>(
                    config.clone(),
                    move |data: &mut [$t], _| {
                        let mut g = sh.buf.lock().unwrap_or_else(|e| e.into_inner());
                        g.discard_if_stale(sh.stop_generation.load(Ordering::SeqCst));
                        let len = g.samples.len();
                        let mut pos = g.pos;
                        for frame in data.chunks_mut(channels) {
                            let v = if pos < len {
                                let x = g.samples[pos];
                                pos += 1;
                                x
                            } else {
                                0.0
                            };
                            let out = convert(v);
                            for s in frame {
                                *s = out;
                            }
                        }
                        g.pos = pos;
                        if pos >= len {
                            sh.active.store(false, Ordering::Relaxed);
                        }
                    },
                    move |err| {
                        tracing::warn!("Error de salida de audio: {err}");
                    },
                    None,
                )
            }};
        }

        let stream = match sample_format {
            SampleFormat::F32 => build_out!(f32, |v| v),
            SampleFormat::F64 => build_out!(f64, |v| v as f64),
            SampleFormat::I16 => build_out!(i16, |v| (v.clamp(-1.0, 1.0) * 32767.0) as i16),
            SampleFormat::U16 => {
                build_out!(u16, |v| ((v.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0) as u16)
            }
            SampleFormat::I32 => {
                build_out!(i32, |v| (v.clamp(-1.0, 1.0) as f64 * 2147483647.0) as i32)
            }
            SampleFormat::U32 => {
                build_out!(
                    u32,
                    |v| ((v.clamp(-1.0, 1.0) as f64 * 0.5 + 0.5) * 4294967295.0) as u32
                )
            }
            SampleFormat::I64 => build_out!(i64, |v| {
                (v.clamp(-1.0, 1.0) as f64 * 9223372036854775000.0) as i64
            }),
            SampleFormat::U64 => build_out!(u64, |v| {
                ((v.clamp(-1.0, 1.0) as f64 * 0.5 + 0.5) * 18446744073709550000.0) as u64
            }),
            SampleFormat::I8 => build_out!(i8, |v| (v.clamp(-1.0, 1.0) * 127.0) as i8),
            SampleFormat::U8 => {
                build_out!(u8, |v| ((v.clamp(-1.0, 1.0) * 127.0) + 128.0) as u8)
            }
            other => bail!("Formato de audio no soportado: {other:?}"),
        }
        .map_err(|e| anyhow::anyhow!("No se pudo abrir el altavoz: {e}"))?;

        stream
            .play()
            .map_err(|e| anyhow::anyhow!("No se pudo iniciar el altavoz: {e}"))?;
        tracing::info!(
            "Altavoz abierto para voz neuronal: {} Hz, {} canal(es), {:?}",
            device_rate,
            channels,
            sample_format
        );
        Ok(Self {
            _stream: stream,
            shared,
            in_rate,
            device_rate,
            device_name,
        })
    }

    pub fn device_name(&self) -> &str {
        &self.device_name
    }

    /// Encola PCM mono a `in_rate`; se re-muestrea al ritmo del altavoz si hace falta.
    pub fn enqueue(&self, pcm: &[f32]) {
        self.enqueue_for(pcm, self.shared.stop_generation.load(Ordering::SeqCst));
    }

    /// Como `enqueue`, pero descarta el audio si hubo un `stop()` después de
    /// la generación `item`.
    pub(crate) fn enqueue_for(&self, pcm: &[f32], item: u64) {
        if pcm.is_empty() {
            return;
        }
        let out: Vec<f32> = if self.device_rate != self.in_rate {
            let mut r = Resampler::new(self.in_rate as f64, self.device_rate as f64);
            r.process(pcm)
        } else {
            pcm.to_vec()
        };
        let mut g = self.shared.buf.lock().unwrap_or_else(|e| e.into_inner());
        let current = self.shared.stop_generation.load(Ordering::SeqCst);
        if g.push(&out, item, current) {
            self.shared.active.store(true, Ordering::Relaxed);
        }
    }

    /// Vacía la cola y corta la reproducción al instante.
    pub fn clear(&self) {
        let mut g = self.shared.buf.lock().unwrap_or_else(|e| e.into_inner());
        g.samples.clear();
        g.pos = 0;
        drop(g);
        self.shared.active.store(false, Ordering::Relaxed);
    }

    pub fn is_playing(&self) -> bool {
        self.shared.active.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_voice_and_language() {
        assert_eq!(normalize_neural_voice("m1"), "M1");
        assert_eq!(normalize_neural_voice(" F4 "), "F4");
        assert_eq!(normalize_neural_voice(""), DEFAULT_NEURAL_VOICE);
        assert_eq!(
            normalize_neural_voice("Microsoft Pablo"),
            DEFAULT_NEURAL_VOICE
        );
        assert_eq!(neural_language("es"), "es");
        assert_eq!(neural_language("ES"), "es");
        assert_eq!(neural_language("ca"), "na");
        assert_eq!(neural_language("en-US"), "na");
    }

    #[test]
    fn stop_invalidates_older_items() {
        assert!(is_current(3, 3));
        assert!(!is_current(2, 3));
    }

    #[test]
    fn play_buffer_drops_stale_audio() {
        let mut b = PlayBuffer::default();
        assert!(b.push(&[0.1, 0.2], 0, 0));
        // Tras un stop(), lo encolado se descarta y lo atrasado no entra.
        b.discard_if_stale(1);
        assert!(b.samples.is_empty());
        assert!(!b.push(&[0.3], 0, 1));
        assert!(b.samples.is_empty());
        // Lo pedido después del stop() sí suena y se acumula.
        assert!(b.push(&[0.4], 1, 1));
        assert!(b.push(&[0.5], 1, 1));
        assert_eq!(b.samples, vec![0.4, 0.5]);
    }

    #[test]
    fn missing_model_is_detected() {
        let tmp = std::env::temp_dir().join("jarvis_no_model_test");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(!neural_model_present(&tmp));
        std::fs::create_dir_all(neural_model_dir(&tmp)).unwrap();
        assert!(!neural_model_present(&tmp));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
