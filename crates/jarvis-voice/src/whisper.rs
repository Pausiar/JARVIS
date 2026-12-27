//! Reconocimiento de voz local con whisper.cpp (whisper-rs, CPU, multihilo).
//!
//! Modelos (archivos oficiales de `ggerganov/whisper.cpp` en Hugging Face):
//! - "small" → small q5_1 (~190 MB), preciso y rápido en CPU. Por defecto.
//! - "turbo" → large-v3-turbo q5_0 (~574 MB), el más preciso pero mucho más lento en CPU.
//! - "base"  → base q5_1 (~60 MB), básico.

use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::time::Duration;
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperState,
};

/// (repositorio HF, archivo, carpeta)
fn model_spec(model: &str) -> (&'static str, &'static str, &'static str) {
    match model.trim().to_lowercase().as_str() {
        "small" => ("ggerganov/whisper.cpp", "ggml-small-q5_1.bin", "small"),
        "base" => ("ggerganov/whisper.cpp", "ggml-base-q5_1.bin", "base"),
        // "turbo" u otro valor → large-v3-turbo cuantizado
        _ => (
            "ggerganov/whisper.cpp",
            "ggml-large-v3-turbo-q5_0.bin",
            "turbo",
        ),
    }
}

pub fn model_dir(models_root: &Path, model: &str) -> PathBuf {
    let (_, _, folder) = model_spec(model);
    models_root.join(format!("whisper-{folder}"))
}

/// Archivo del modelo y si ya está descargado.
pub fn model_files(models_root: &Path, model: &str) -> Vec<(PathBuf, bool)> {
    let (_, file, _) = model_spec(model);
    let p = model_dir(models_root, model).join(file);
    let ok = p.metadata().map(|m| m.len() > 0).unwrap_or(false);
    vec![(p, ok)]
}

pub fn model_present(models_root: &Path, model: &str) -> bool {
    model_files(models_root, model).iter().all(|(_, ok)| *ok)
}

fn ensure_model(
    models_root: &Path,
    model: &str,
    progress: &(dyn Fn(String) + Send + Sync),
) -> Result<PathBuf> {
    let (repo, file, _) = model_spec(model);
    let dir = model_dir(models_root, model);
    std::fs::create_dir_all(&dir).with_context(|| format!("crear {}", dir.display()))?;
    let dest = dir.join(file);
    let ok = dest.metadata().map(|m| m.len() > 0).unwrap_or(false);
    if !ok {
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(1800))
            .build()?;
        progress(format!("Descargando modelo de voz ({file})…"));
        let url = format!("https://huggingface.co/{repo}/resolve/main/{file}");
        let mut resp = client
            .get(&url)
            .send()
            .with_context(|| format!("No se pudo descargar {url}"))?
            .error_for_status()
            .with_context(|| format!("Error HTTP descargando {url}"))?;
        let tmp = dest.with_extension("part");
        let mut f = std::fs::File::create(&tmp)?;
        std::io::copy(&mut resp, &mut f)
            .with_context(|| format!("Descarga de {file} interrumpida"))?;
        drop(f);
        std::fs::rename(&tmp, &dest)?;
    }
    Ok(dest)
}

struct Loaded {
    state: WhisperState,
}

/// Motor Whisper (whisper.cpp) con carga perezosa.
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
        let path = ensure_model(&self.models_root, &self.model_name, &*self.progress)?;
        (self.progress)("Cargando modelo de voz en memoria…".to_string());
        whisper_rs::install_logging_hooks();
        let ctx = WhisperContext::new_with_params(&path, WhisperContextParameters::default())
            .map_err(|e| anyhow!("cargar modelo de voz ({}): {e}", path.display()))?;
        let state = ctx
            .create_state()
            .map_err(|e| anyhow!("crear estado de voz: {e}"))?;
        self.loaded = Some(Loaded { state });
        tracing::info!("Whisper listo (modelo '{}')", self.model_name);
        Ok(())
    }

    /// Transcribe audio mono a 16 kHz. Devuelve cadena vacía si es demasiado corto.
    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String> {
        if pcm.len() < 2400 {
            return Ok(String::new());
        }
        self.ensure_loaded()?;
        let max_samples = 16_000 * 30;
        let samples = if pcm.len() > max_samples {
            &pcm[..max_samples]
        } else {
            pcm
        };
        let lang = self.language.trim().to_lowercase();
        let lang_opt = if lang.is_empty() || lang == "auto" {
            None
        } else {
            Some(lang.as_str())
        };
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 8) as i32;
        // Búsqueda por haces: más precisa que greedy para frases cortas en español.
        let mut params = FullParams::new(SamplingStrategy::BeamSearch {
            beam_size: 5,
            patience: -1.0,
        });
        params.set_language(lang_opt);
        params.set_translate(false);
        params.set_no_context(true);
        params.set_single_segment(true);
        params.set_suppress_blank(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_n_threads(threads);
        // Whisper codifica siempre 30 s de audio aunque la frase sea corta.
        // Ajustar el contexto de audio al tamaño real acelera mucho en CPU. El mínimo de 256
        // (unos 5,1 s de audio) deja siempre ~1,3 s de margen tras la frase, como el +64.
        // Medido con frases de 2,7–4,6 s: small pasa de ~2,1 s a ~1,0 s por orden y mantiene
        // la precisión; bajar de 256 (o quitar las marcas de tiempo) degrada el texto.
        let frames = samples.len() / 160;
        let audio_ctx = (frames / 2 + 64).clamp(256, 1500) as i32;
        params.set_audio_ctx(audio_ctx);

        let loaded = self.loaded.as_mut().expect("modelo cargado");
        loaded
            .state
            .full(params, samples)
            .map_err(|e| anyhow!("transcribir: {e}"))?;
        let n = loaded.state.full_n_segments();
        let mut text = String::new();
        for i in 0..n {
            if let Some(seg) = loaded.state.get_segment(i) {
                match seg.to_str() {
                    Ok(t) => text.push_str(t),
                    Err(_) => {
                        if let Ok(t) = seg.to_str_lossy() {
                            text.push_str(&t);
                        }
                    }
                }
            }
        }
        Ok(text.trim().to_string())
    }
}
