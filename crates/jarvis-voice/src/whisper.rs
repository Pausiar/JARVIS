//! Reconocimiento de voz local con Whisper (candle, 100 % Rust, CPU).
//!
//! Modelos:
//! - "tiny"  → cuantizado (~42 MB), rápido, ideal para wake word.
//! - "base"  → precisión media (~290 MB).
//! - "small" → más preciso (~970 MB), más lento en CPU.

use anyhow::{anyhow, Context, Result};
use candle_core::{Device, IndexOp, Tensor, D};
use candle_nn::{ops::softmax, VarBuilder};
use candle_transformers::models::whisper::{self as m, audio, Config as WhisperConfig};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokenizers::Tokenizer;

const MEL_80: &[u8] = include_bytes!("../assets/melfilters.bytes");
const MEL_128: &[u8] = include_bytes!("../assets/melfilters128.bytes");

/// Códigos de idioma que entiende Whisper (para la detección automática).
const LANGUAGES: &[&str] = &[
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it",
    "id", "hi", "fi", "vi", "he", "uk", "el", "ms", "cs", "ro", "da", "hu", "ta", "no", "th", "ur",
    "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te", "fa", "lv", "bn", "sr", "az", "sl", "kn",
    "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si",
    "km", "sn", "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo",
    "ht", "ps", "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl", "mg", "as", "tt", "ln", "ha", "ba",
    "jw", "su",
];

/// (repositorio HF, cuantizado, [config, tokenizer, pesos], carpeta)
fn model_spec(model: &str) -> (&'static str, bool, [&'static str; 3], &'static str) {
    match model.trim().to_lowercase().as_str() {
        "base" => (
            "openai/whisper-base",
            false,
            ["config.json", "tokenizer.json", "model.safetensors"],
            "base",
        ),
        "small" => (
            "openai/whisper-small",
            false,
            ["config.json", "tokenizer.json", "model.safetensors"],
            "small",
        ),
        "tiny-fp32" | "tiny-safetensors" => (
            "openai/whisper-tiny",
            false,
            ["config.json", "tokenizer.json", "model.safetensors"],
            "tiny-fp32",
        ),
        // "tiny" (por defecto) u otro valor → tiny cuantizado
        _ => (
            "lmz/candle-whisper",
            true,
            ["config-tiny.json", "tokenizer-tiny.json", "model-tiny-q80.gguf"],
            "tiny",
        ),
    }
}

pub fn model_dir(models_root: &Path, model: &str) -> PathBuf {
    let (_, _, _, folder) = model_spec(model);
    models_root.join(format!("whisper-{folder}"))
}

/// Archivos del modelo y si ya están descargados.
pub fn model_files(models_root: &Path, model: &str) -> Vec<(PathBuf, bool)> {
    let (_, _, files, _) = model_spec(model);
    let dir = model_dir(models_root, model);
    files
        .iter()
        .map(|f| {
            let p = dir.join(f);
            let ok = p.metadata().map(|m| m.len() > 0).unwrap_or(false);
            (p, ok)
        })
        .collect()
}

pub fn model_present(models_root: &Path, model: &str) -> bool {
    model_files(models_root, model).iter().all(|(_, ok)| *ok)
}

struct ModelFiles {
    dir: PathBuf,
    config: &'static str,
    tokenizer: &'static str,
    weights: &'static str,
    quantized: bool,
}

fn ensure_model(
    models_root: &Path,
    model: &str,
    progress: &(dyn Fn(String) + Send + Sync),
) -> Result<ModelFiles> {
    let (repo, quantized, files, _) = model_spec(model);
    let dir = model_dir(models_root, model);
    std::fs::create_dir_all(&dir).with_context(|| format!("crear {}", dir.display()))?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(1800))
        .build()?;
    for f in files {
        let dest = dir.join(f);
        let ok = dest.metadata().map(|m| m.len() > 0).unwrap_or(false);
        if !ok {
            progress(format!("Descargando modelo de voz ({f})…"));
            let url = format!("https://huggingface.co/{repo}/resolve/main/{f}");
            let mut resp = client
                .get(&url)
                .send()
                .with_context(|| format!("No se pudo descargar {url}"))?
                .error_for_status()
                .with_context(|| format!("Error HTTP descargando {url}"))?;
            let tmp = dest.with_extension("part");
            let mut file = std::fs::File::create(&tmp)?;
            std::io::copy(&mut resp, &mut file).with_context(|| format!("Descarga de {f} interrumpida"))?;
            drop(file);
            std::fs::rename(&tmp, &dest)?;
        }
    }
    Ok(ModelFiles {
        dir,
        config: files[0],
        tokenizer: files[1],
        weights: files[2],
        quantized,
    })
}

enum WhisperModel {
    Normal(m::model::Whisper),
    Quantized(m::quantized_model::Whisper),
}

impl WhisperModel {
    fn config(&self) -> &WhisperConfig {
        match self {
            Self::Normal(m) => &m.config,
            Self::Quantized(m) => &m.config,
        }
    }
    fn encoder_forward(&mut self, x: &Tensor, flush: bool) -> candle_core::Result<Tensor> {
        match self {
            Self::Normal(m) => m.encoder.forward(x, flush),
            Self::Quantized(m) => m.encoder.forward(x, flush),
        }
    }
    fn decoder_forward(&mut self, x: &Tensor, xa: &Tensor, flush: bool) -> candle_core::Result<Tensor> {
        match self {
            Self::Normal(m) => m.decoder.forward(x, xa, flush),
            Self::Quantized(m) => m.decoder.forward(x, xa, flush),
        }
    }
    fn decoder_final_linear(&self, x: &Tensor) -> candle_core::Result<Tensor> {
        match self {
            Self::Normal(m) => m.decoder.final_linear(x),
            Self::Quantized(m) => m.decoder.final_linear(x),
        }
    }
}

struct Loaded {
    model: WhisperModel,
    tokenizer: Tokenizer,
    config: WhisperConfig,
    mel_filters: Vec<f32>,
    device: Device,
    sot_token: u32,
    transcribe_token: u32,
    eot_token: u32,
    no_timestamps_token: u32,
    language_token: Option<u32>,
}

/// Motor Whisper con carga perezosa.
pub struct WhisperEngine {
    models_root: PathBuf,
    model_name: String,
    language: String,
    progress: Box<dyn Fn(String) + Send + Sync>,
    loaded: Option<Loaded>,
}

impl WhisperEngine {
    pub fn new(
        models_root: PathBuf,
        model: String,
        language: String,
        progress: impl Fn(String) + Send + Sync + 'static,
    ) -> Self {
        Self {
            models_root,
            model_name: model,
            language,
            progress: Box::new(progress),
            loaded: None,
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded.is_some()
    }

    pub fn model_name(&self) -> &str {
        &self.model_name
    }

    /// Carga el modelo (y lo descarga si falta). Bloqueante.
    pub fn ensure_loaded(&mut self) -> Result<()> {
        if self.loaded.is_some() {
            return Ok(());
        }
        let files = ensure_model(&self.models_root, &self.model_name, &*self.progress)?;
        (self.progress)("Cargando modelo de voz en memoria…".to_string());
        let config: WhisperConfig = serde_json::from_str(
            &std::fs::read_to_string(files.dir.join(files.config))
                .context("leer config de Whisper")?,
        )?;
        let tokenizer = Tokenizer::from_file(files.dir.join(files.tokenizer))
            .map_err(|e| anyhow!("tokenizer de Whisper: {e}"))?;
        let device = Device::Cpu;
        let weights_path = files.dir.join(files.weights);
        let model = if files.quantized {
            let vb = candle_transformers::quantized_var_builder::VarBuilder::from_gguf(
                &weights_path,
                &device,
            )?;
            WhisperModel::Quantized(m::quantized_model::Whisper::load(&vb, config.clone())?)
        } else {
            let vb = unsafe {
                VarBuilder::from_mmaped_safetensors(&[weights_path], m::DTYPE, &device)?
            };
            WhisperModel::Normal(m::model::Whisper::load(&vb, config.clone())?)
        };
        let mel_bytes: &[u8] = if config.num_mel_bins == 128 { MEL_128 } else { MEL_80 };
        let mel_filters: Vec<f32> = mel_bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        let token_id = |name: &str| -> Result<u32> {
            tokenizer
                .token_to_id(name)
                .ok_or_else(|| anyhow!("token no encontrado: {name}"))
        };
        let sot_token = token_id(m::SOT_TOKEN)?;
        let transcribe_token = token_id(m::TRANSCRIBE_TOKEN)?;
        let eot_token = token_id(m::EOT_TOKEN)?;
        let no_timestamps_token = token_id(m::NO_TIMESTAMPS_TOKEN)?;
        let language_token = {
            let lang = self.language.trim().to_lowercase();
            if lang.is_empty() || lang == "auto" {
                None
            } else {
                match tokenizer.token_to_id(&format!("<|{lang}|>")) {
                    Some(t) => Some(t),
                    None => {
                        tracing::warn!("Idioma '{lang}' no soportado por Whisper; detección automática");
                        None
                    }
                }
            }
        };
        self.loaded = Some(Loaded {
            model,
            tokenizer,
            config,
            mel_filters,
            device,
            sot_token,
            transcribe_token,
            eot_token,
            no_timestamps_token,
            language_token,
        });
        tracing::info!("Whisper listo (modelo '{}')", self.model_name);
        Ok(())
    }

    /// Transcribe audio mono a 16 kHz. Devuelve cadena vacía si es demasiado corto.
    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String> {
        if pcm.len() < 2400 {
            return Ok(String::new());
        }
        self.ensure_loaded()?;
        let max_samples = m::N_SAMPLES;
        let samples = if pcm.len() > max_samples {
            &pcm[..max_samples]
        } else {
            pcm
        };
        let loaded = self.loaded.as_mut().expect("modelo cargado");
        loaded.run(samples)
    }
}

impl Loaded {
    fn run(&mut self, pcm: &[f32]) -> Result<String> {
        let mel = audio::pcm_to_mel(&self.config, pcm, &self.mel_filters);
        let n_mel = self.config.num_mel_bins;
        if mel.len() < n_mel {
            return Ok(String::new());
        }
        let frames = mel.len() / n_mel;
        let mel = Tensor::from_vec(mel, (1, n_mel, frames), &self.device)?;

        let language_token = match self.language_token {
            Some(t) => t,
            None => self.detect_language(&mel)?,
        };
        let audio_features = self.model.encoder_forward(&mel, true)?;

        let max_len = (self.model.config().max_target_positions / 2).min(160);
        let mut tokens = vec![self.sot_token, language_token, self.transcribe_token, self.no_timestamps_token];

        let mut suppress = vec![0f32; self.config.vocab_size];
        for &t in &self.config.suppress_tokens {
            if (t as usize) < suppress.len() {
                suppress[t as usize] = f32::NEG_INFINITY;
            }
        }
        let suppress = Tensor::new(suppress.as_slice(), &self.device)?;

        for i in 0..max_len {
            let tokens_t = Tensor::new(tokens.as_slice(), &self.device)?.unsqueeze(0)?;
            let ys = self.model.decoder_forward(&tokens_t, &audio_features, i == 0)?;
            let (_, seq_len, _) = ys.dims3()?;
            let logits = self
                .model
                .decoder_final_linear(&ys.i((..1, seq_len - 1..))?)?
                .i(0)?
                .i(0)?;
            let logits = logits.broadcast_add(&suppress)?;
            let logits_v: Vec<f32> = logits.to_vec1()?;
            let next = logits_v
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .map(|(i, _)| i as u32)
                .unwrap_or(self.eot_token);
            if next == self.eot_token {
                break;
            }
            tokens.push(next);
        }
        let text = self
            .tokenizer
            .decode(&tokens, true)
            .map_err(|e| anyhow!("decode: {e}"))?;
        Ok(text.trim().to_string())
    }

    fn detect_language(&mut self, mel: &Tensor) -> Result<u32> {
        let (_, _, seq_len) = mel.dims3()?;
        let mel = mel.narrow(2, 0, usize::min(seq_len, self.config.max_source_positions))?;
        let mut ids = Vec::new();
        for code in LANGUAGES {
            if let Some(id) = self.tokenizer.token_to_id(&format!("<|{code}|>")) {
                ids.push(id);
            }
        }
        if ids.is_empty() {
            return Ok(self.transcribe_token);
        }
        let ids_t = Tensor::new(ids.as_slice(), &self.device)?;
        let audio_features = self.model.encoder_forward(&mel, true)?;
        let tokens = Tensor::new(&[[self.sot_token]], &self.device)?;
        let ys = self.model.decoder_forward(&tokens, &audio_features, true)?;
        let logits = self
            .model
            .decoder_final_linear(&ys.i(..1)?)?
            .i(0)?
            .i(0)?;
        let logits = logits.index_select(&ids_t, 0)?;
        let probs = softmax(&logits, D::Minus1)?.to_vec1::<f32>()?;
        let best = probs
            .iter()
            .enumerate()
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(i, _)| i)
            .unwrap_or(0);
        Ok(ids[best])
    }
}
