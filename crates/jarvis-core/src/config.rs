//! Configuración global y rutas de datos.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Cómo llama JARVIS al usuario.
    pub user_name: String,
    /// Idioma de respuesta y de voz ("es", "en", ...).
    pub language: String,
    /// "auto" = nube si hay clave y, si falla, Ollama local. "local" = solo Ollama. "cloud" = solo nube.
    pub brain_mode: String,

    pub ollama_host: String,
    pub ollama_model: String,

    /// "github" o "gemini"
    pub cloud_provider: String,
    pub github_token: String,
    pub github_model: String,
    pub gemini_api_key: String,
    pub gemini_model: String,

    pub llm_timeout_secs: u64,
    pub max_agent_steps: usize,
    pub temperature: f32,

    pub wake_word: String,
    pub wake_word_enabled: bool,
    pub mic_enabled: bool,
    /// Umbral mínimo de energía (RMS) para detectar voz.
    pub vad_threshold: f32,

    /// "tiny" (rápido, cuantizado), "base" o "small" (más precisos, más lentos).
    pub whisper_model: String,
    /// Idioma para Whisper ("es", "en", ... o "auto").
    pub whisper_language: String,

    pub tts_enabled: bool,
    /// Multiplicador de velocidad de la voz (0.5 = lenta, 1.5 = rápida).
    pub tts_rate: f32,
    /// Parte del nombre de la voz preferida (vacío = elegir una voz del idioma).
    pub tts_voice: String,

    /// Pedir confirmación antes de ejecutar herramientas peligrosas (PowerShell).
    pub confirm_dangerous: bool,
    pub always_on_top: bool,
    /// Atajo global para mostrar/ocultar el HUD (formato "ctrl+shift+j").
    pub hotkey: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            user_name: "Señor".into(),
            language: "es".into(),
            brain_mode: "auto".into(),
            ollama_host: "http://localhost:11434".into(),
            ollama_model: "qwen2.5:7b".into(),
            cloud_provider: "github".into(),
            github_token: String::new(),
            github_model: "gpt-4o-mini".into(),
            gemini_api_key: String::new(),
            gemini_model: "gemini-2.5-flash".into(),
            llm_timeout_secs: 90,
            max_agent_steps: 8,
            temperature: 0.4,
            wake_word: "jarvis".into(),
            wake_word_enabled: true,
            mic_enabled: true,
            vad_threshold: 0.02,
            whisper_model: "tiny".into(),
            whisper_language: "es".into(),
            tts_enabled: true,
            tts_rate: 1.0,
            tts_voice: String::new(),
            confirm_dangerous: true,
            always_on_top: false,
            hotkey: "ctrl+shift+j".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub base: PathBuf,
    pub data: PathBuf,
    pub logs: PathBuf,
    pub models: PathBuf,
    pub screenshots: PathBuf,
    pub config_file: PathBuf,
    pub memory_db: PathBuf,
}

impl Paths {
    /// Resuelve las rutas: `JARVIS_HOME` o el directorio actual.
    pub fn resolve() -> Self {
        let base = std::env::var_os("JARVIS_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
        let base = base.canonicalize().unwrap_or(base);
        let data = base.join("data");
        Self {
            logs: data.join("logs"),
            models: data.join("models"),
            screenshots: data.join("screenshots"),
            config_file: data.join("config.json"),
            memory_db: data.join("memory.db"),
            data,
            base,
        }
    }

    pub fn ensure(&self) -> std::io::Result<()> {
        for dir in [&self.data, &self.logs, &self.models, &self.screenshots] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

pub struct CloudCreds {
    pub provider: String,
    pub key: String,
    pub model: String,
}

impl Config {
    /// Carga `data/config.json` (lo crea con valores por defecto si no existe)
    /// y aplica variables de entorno para las claves.
    pub fn load(paths: &Paths) -> Self {
        let mut cfg: Config = if paths.config_file.exists() {
            match fs::read_to_string(&paths.config_file)
                .ok()
                .and_then(|s| serde_json::from_str::<Config>(&s).ok())
            {
                Some(c) => c,
                None => {
                    tracing::warn!(
                        "data/config.json no es válido; se usan los valores por defecto"
                    );
                    Config::default()
                }
            }
        } else {
            let c = Config::default();
            let _ = paths.ensure();
            if let Err(e) = c.save(&paths.config_file) {
                tracing::warn!("No se pudo crear data/config.json: {e}");
            } else {
                tracing::info!("Configuración inicial creada en {}", paths.config_file.display());
            }
            c
        };

        // Variables de entorno (tienen prioridad si la config está vacía)
        apply_env(&mut cfg.github_token, "GITHUB_TOKEN");
        apply_env(&mut cfg.gemini_api_key, "GEMINI_API_KEY");
        apply_env(&mut cfg.ollama_host, "OLLAMA_HOST");
        if let Ok(v) = std::env::var("JARVIS_MODE") {
            if !v.is_empty() {
                cfg.brain_mode = v;
            }
        }
        cfg.normalize_fields();
        cfg
    }

    pub fn normalize_fields(&mut self) {
        self.brain_mode = self.brain_mode.trim().to_lowercase();
        self.cloud_provider = self.cloud_provider.trim().to_lowercase();
        self.whisper_model = self.whisper_model.trim().to_lowercase();
        if self.llm_timeout_secs < 10 {
            self.llm_timeout_secs = 10;
        }
        if self.max_agent_steps == 0 {
            self.max_agent_steps = 6;
        }
        // Limpiar barra final del host de Ollama
        while self.ollama_host.ends_with('/') {
            self.ollama_host.pop();
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, json)
    }

    /// Credenciales cloud activas, si hay clave configurada.
    pub fn cloud_creds(&self) -> Option<CloudCreds> {
        let github = CloudCreds {
            provider: "github".into(),
            key: self.github_token.trim().to_string(),
            model: self.github_model.trim().to_string(),
        };
        let gemini = CloudCreds {
            provider: "gemini".into(),
            key: self.gemini_api_key.trim().to_string(),
            model: self.gemini_model.trim().to_string(),
        };
        if github.key.is_empty() && gemini.key.is_empty() {
            return None;
        }
        let prefer_gemini = self.cloud_provider == "gemini";
        let (first, second) = if prefer_gemini {
            (gemini, github)
        } else {
            (github, gemini)
        };
        Some(if !first.key.is_empty() { first } else { second })
    }

    /// Segunda opción cloud (el otro proveedor) si tiene clave.
    pub fn secondary_cloud_creds(&self) -> Option<CloudCreds> {
        let first = self.cloud_creds()?;
        if first.provider == "github" && !self.gemini_api_key.trim().is_empty() {
            return Some(CloudCreds {
                provider: "gemini".into(),
                key: self.gemini_api_key.trim().to_string(),
                model: self.gemini_model.trim().to_string(),
            });
        }
        if first.provider == "gemini" && !self.github_token.trim().is_empty() {
            return Some(CloudCreds {
                provider: "github".into(),
                key: self.github_token.trim().to_string(),
                model: self.github_model.trim().to_string(),
            });
        }
        None
    }
}

fn apply_env(field: &mut String, var: &str) {
    if field.trim().is_empty() {
        if let Ok(v) = std::env::var(var) {
            if !v.trim().is_empty() {
                *field = v.trim().to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid_json() {
        let c = Config::default();
        let s = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&s).unwrap();
        assert_eq!(back.brain_mode, "auto");
        assert_eq!(back.cloud_provider, "github");
    }

    #[test]
    fn cloud_creds_prefers_configured_provider() {
        let mut c = Config::default();
        assert!(c.cloud_creds().is_none());
        c.github_token = "gh".into();
        c.gemini_api_key = "gm".into();
        assert_eq!(c.cloud_creds().unwrap().provider, "github");
        assert_eq!(c.secondary_cloud_creds().unwrap().provider, "gemini");
        c.cloud_provider = "gemini".into();
        assert_eq!(c.cloud_creds().unwrap().provider, "gemini");
        c.gemini_api_key.clear();
        assert_eq!(c.cloud_creds().unwrap().provider, "github");
    }
}
