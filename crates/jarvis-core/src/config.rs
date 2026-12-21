//! Configuración global y rutas de datos.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// Modelo por defecto de NVIDIA NIM (build.nvidia.com) con tool calling.
pub const NVIDIA_DEFAULT_MODEL: &str = "nvidia/nemotron-3.5-lightning-30b-a3b";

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

    /// "github", "gemini" o "nvidia"
    pub cloud_provider: String,
    pub github_token: String,
    pub github_model: String,
    pub gemini_api_key: String,
    pub gemini_model: String,
    /// NVIDIA NIM (build.nvidia.com): clave `nvapi-...` y modelo, p. ej. "nvidia/nemotron-3.5-lightning-30b-a3b".
    pub nvidia_api_key: String,
    pub nvidia_model: String,

    pub llm_timeout_secs: u64,
    pub max_agent_steps: usize,
    pub temperature: f32,

    pub wake_word: String,
    pub wake_word_enabled: bool,
    pub mic_enabled: bool,
    /// Umbral mínimo de energía (RMS) para detectar voz.
    pub vad_threshold: f32,

    /// "turbo" (large-v3-turbo cuantizado, recomendado), "small", "base" o "tiny".
    pub whisper_model: String,
    /// Idioma para Whisper ("es", "en", ... o "auto").
    pub whisper_language: String,

    pub tts_enabled: bool,
    /// Motor de voz: "neural" (Supertonic 3 local, por defecto) o "system" (voces de Windows).
    pub tts_engine: String,
    /// Multiplicador de velocidad de la voz (0.5 = lenta, 1.5 = rápida).
    pub tts_rate: f32,
    /// Voz preferida: M1..M5/F1..F5 para el motor neuronal, o parte del nombre para el del sistema.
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
            nvidia_api_key: String::new(),
            nvidia_model: NVIDIA_DEFAULT_MODEL.into(),
            llm_timeout_secs: 90,
            max_agent_steps: 16,
            temperature: 0.4,
            wake_word: "jarvis".into(),
            wake_word_enabled: true,
            mic_enabled: true,
            vad_threshold: 0.02,
            whisper_model: "turbo".into(),
            whisper_language: "es".into(),
            tts_enabled: true,
            tts_engine: "neural".into(),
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
    /// Resuelve las rutas:
    /// - `JARVIS_HOME` si está definido.
    /// - En builds de desarrollo (`target/debug` o `target/release`): directorio actual.
    /// - En la app instalada: `%LOCALAPPDATA%\JARVIS`.
    pub fn resolve() -> Self {
        let base = if let Some(home) = std::env::var_os("JARVIS_HOME") {
            PathBuf::from(home)
        } else if is_cargo_target_exe() {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        } else if let Some(dir) = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
        {
            PathBuf::from(dir).join("JARVIS")
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        let base = base.canonicalize().unwrap_or(base);
        let base = strip_verbatim_prefix(base);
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

/// Quita el prefijo `\\?\` que añade `canonicalize()` en Windows.
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(s) = path.to_str() else {
        return path;
    };
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path
}

/// `true` si el ejecutable está en `...\target\debug\` o `...\target\release\`.
fn is_cargo_target_exe() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let parts: Vec<String> = exe
        .components()
        .rev()
        .take(3)
        .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    // parts = ["jarvis.exe", "release" | "debug", "target"]
    parts.first().map(|f| f.ends_with(".exe")).unwrap_or(false)
        && parts
            .get(1)
            .map(|d| d == "release" || d == "debug")
            .unwrap_or(false)
        && parts.get(2).map(|t| t == "target").unwrap_or(false)
}

#[derive(Clone, Debug)]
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
        apply_env(&mut cfg.nvidia_api_key, "NVIDIA_API_KEY");
        apply_env(&mut cfg.nvidia_api_key, "NVIDIA_NIM_API_KEY");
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
        self.user_name = self.user_name.trim().to_string();
        if self.user_name.is_empty() {
            self.user_name = "Señor".into();
        }
        self.language = self.language.trim().to_lowercase();
        if self.language.is_empty() {
            self.language = "es".into();
        }
        self.brain_mode = self.brain_mode.trim().to_lowercase();
        if !matches!(self.brain_mode.as_str(), "auto" | "local" | "cloud") {
            self.brain_mode = "auto".into();
        }
        self.cloud_provider = self.cloud_provider.trim().to_lowercase();
        if self.cloud_provider == "nim" {
            self.cloud_provider = "nvidia".into();
        }
        if !matches!(self.cloud_provider.as_str(), "github" | "gemini" | "nvidia") {
            self.cloud_provider = "github".into();
        }
        self.github_token = self.github_token.trim().to_string();
        self.gemini_api_key = self.gemini_api_key.trim().to_string();
        self.nvidia_api_key = self.nvidia_api_key.trim().to_string();
        self.github_model = self.github_model.trim().to_string();
        if self.github_model.is_empty() {
            self.github_model = "gpt-4o-mini".into();
        }
        self.gemini_model = self.gemini_model.trim().to_string();
        if self.gemini_model.is_empty() {
            self.gemini_model = "gemini-2.5-flash".into();
        }
        self.nvidia_model = self.nvidia_model.trim().to_string();
        // Antiguos modelos por defecto: nemotron-3.5-bolt-e4b se colgaba en
        // chat/completions y qwen/qwen4-35b-a3b tarda más de 90 s (agotaba el
        // tiempo). Se migran al modelo actual para que NVIDIA NIM funcione.
        let old_default = [
            "nvidia/nemotron-3.5-bolt-e4b",
            "qwen/qwen4-35b-a3b",
        ];
        if self.nvidia_model.is_empty()
            || old_default
                .iter()
                .any(|m| self.nvidia_model.eq_ignore_ascii_case(m))
        {
            self.nvidia_model = NVIDIA_DEFAULT_MODEL.into();
        }
        // Limpiar barra final del host de Ollama
        self.ollama_host = self.ollama_host.trim().to_string();
        while self.ollama_host.ends_with('/') {
            self.ollama_host.pop();
        }
        if self.ollama_host.is_empty() {
            self.ollama_host = "http://localhost:11434".into();
        }
        self.ollama_model = self.ollama_model.trim().to_string();
        if self.ollama_model.is_empty() {
            self.ollama_model = "qwen2.5:7b".into();
        }
        self.llm_timeout_secs = self.llm_timeout_secs.clamp(10, 600);
        // El antiguo valor por defecto (8) se queda corto en tareas con OCR y navegador.
        if self.max_agent_steps == 0 || self.max_agent_steps == 8 {
            self.max_agent_steps = 16;
        }
        self.max_agent_steps = self.max_agent_steps.clamp(6, 50);
        self.temperature = self.temperature.clamp(0.0, 2.0);

        self.wake_word = self.wake_word.trim().to_lowercase();
        if self.wake_word.is_empty() {
            self.wake_word = "jarvis".into();
        }
        self.vad_threshold = self.vad_threshold.clamp(0.001, 0.5);
        self.whisper_model = self.whisper_model.trim().to_lowercase();
        // El antiguo valor por defecto ("tiny") transcribe muy mal; se migra a "turbo".
        if !matches!(self.whisper_model.as_str(), "turbo" | "small" | "base") {
            self.whisper_model = "turbo".into();
        }
        self.whisper_language = self.whisper_language.trim().to_lowercase();
        if self.whisper_language.is_empty() {
            self.whisper_language = "es".into();
        }
        self.tts_engine = self.tts_engine.trim().to_lowercase();
        if self.tts_engine != "system" {
            self.tts_engine = "neural".into();
        }
        self.tts_rate = self.tts_rate.clamp(0.5, 2.0);
        self.tts_voice = self.tts_voice.trim().to_string();

        self.hotkey = self.hotkey.trim().to_lowercase();
        if self.hotkey.is_empty() {
            self.hotkey = "ctrl+shift+j".into();
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, json)
    }

    /// Credenciales cloud con clave configurada, en orden de preferencia.
    pub fn cloud_creds_all(&self) -> Vec<CloudCreds> {
        let all = [
            CloudCreds {
                provider: "github".into(),
                key: self.github_token.trim().to_string(),
                model: self.github_model.trim().to_string(),
            },
            CloudCreds {
                provider: "gemini".into(),
                key: self.gemini_api_key.trim().to_string(),
                model: self.gemini_model.trim().to_string(),
            },
            CloudCreds {
                provider: "nvidia".into(),
                key: self.nvidia_api_key.trim().to_string(),
                model: self.nvidia_model.trim().to_string(),
            },
        ];
        let mut out: Vec<CloudCreds> = all.into_iter().filter(|c| !c.key.is_empty()).collect();
        let prefer = self.cloud_provider.as_str();
        // El proveedor preferido va primero; el resto conserva su orden.
        out.sort_by_key(|c| if c.provider == prefer { 0 } else { 1 });
        out
    }

    /// Credenciales cloud preferidas, si hay alguna clave configurada.
    pub fn cloud_creds(&self) -> Option<CloudCreds> {
        self.cloud_creds_all().into_iter().next()
    }

    /// Segunda opción cloud (respaldo) si tiene clave.
    pub fn secondary_cloud_creds(&self) -> Option<CloudCreds> {
        self.cloud_creds_all().into_iter().nth(1)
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

    #[test]
    fn nvidia_nim_is_supported_as_cloud_provider() {
        let mut c = Config::default();
        c.nvidia_api_key = "nvapi-test".into();
        let creds = c.cloud_creds().unwrap();
        assert_eq!(creds.provider, "nvidia");
        assert_eq!(creds.model, NVIDIA_DEFAULT_MODEL);
        c.github_token = "gh".into();
        assert_eq!(c.cloud_creds().unwrap().provider, "github");
        c.cloud_provider = "nvidia".into();
        let all = c.cloud_creds_all();
        assert_eq!(all[0].provider, "nvidia");
        assert_eq!(all[1].provider, "github");
        c.nvidia_model = "  ".into();
        c.normalize_fields();
        assert_eq!(c.nvidia_model, NVIDIA_DEFAULT_MODEL);
        // Los modelos antiguos por defecto se migran al actual.
        c.nvidia_model = "nvidia/nemotron-3.5-bolt-e4b".into();
        c.normalize_fields();
        assert_eq!(c.nvidia_model, NVIDIA_DEFAULT_MODEL);
        c.nvidia_model = "qwen/qwen4-35b-a3b".into();
        c.normalize_fields();
        assert_eq!(c.nvidia_model, NVIDIA_DEFAULT_MODEL);
        assert_eq!(NVIDIA_DEFAULT_MODEL, "nvidia/nemotron-3.5-lightning-30b-a3b");
        // Un modelo elegido a mano se respeta.
        c.nvidia_model = "thinkingmachines/inkling-2-mini".into();
        c.normalize_fields();
        assert_eq!(c.nvidia_model, "thinkingmachines/inkling-2-mini");
    }

    #[test]
    fn normalize_fills_and_clamps_fields() {
        let mut c = Config::default();
        c.user_name = "  ".into();
        c.language = "".into();
        c.brain_mode = "raro".into();
        c.cloud_provider = "raro".into();
        c.ollama_host = "  ".into();
        c.wake_word = " ".into();
        c.whisper_language = "".into();
        c.temperature = 9.0;
        c.tts_rate = 0.1;
        c.vad_threshold = 0.0;
        c.hotkey = "".into();
        c.llm_timeout_secs = 1;
        c.max_agent_steps = 8;
        c.normalize_fields();
        assert_eq!(c.user_name, "Señor");
        assert_eq!(c.language, "es");
        assert_eq!(c.brain_mode, "auto");
        assert_eq!(c.cloud_provider, "github");
        assert_eq!(c.ollama_host, "http://localhost:11434");
        assert_eq!(c.wake_word, "jarvis");
        assert_eq!(c.whisper_language, "es");
        assert_eq!(c.temperature, 2.0);
        assert_eq!(c.tts_rate, 0.5);
        assert_eq!(c.vad_threshold, 0.001);
        assert_eq!(c.hotkey, "ctrl+shift+j");
        assert_eq!(c.llm_timeout_secs, 10);
        assert_eq!(c.max_agent_steps, 16);
    }

    #[test]
    fn whisper_defaults_to_turbo_and_migrates_tiny() {
        assert_eq!(Config::default().whisper_model, "turbo");
        let mut c = Config::default();
        c.whisper_model = "  ".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "turbo");
        c.whisper_model = "tiny".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "turbo");
        c.whisper_model = "small".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "small");
        c.whisper_model = "tiny-fp32".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "turbo");
    }

    #[test]
    fn tts_engine_defaults_to_neural_and_migrates() {
        assert_eq!(Config::default().tts_engine, "neural");
        let mut c: Config = serde_json::from_str(r#"{"tts_enabled": true}"#).unwrap();
        assert_eq!(c.tts_engine, "neural");
        c.tts_engine = " SYSTEM ".into();
        c.normalize_fields();
        assert_eq!(c.tts_engine, "system");
        c.tts_engine = "raro".into();
        c.normalize_fields();
        assert_eq!(c.tts_engine, "neural");
    }

    #[test]
    fn strips_windows_verbatim_prefix() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\C:\JARVIS")),
            PathBuf::from(r"C:\JARVIS")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\srv\share")),
            PathBuf::from(r"\\srv\share")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"C:\JARVIS")),
            PathBuf::from(r"C:\JARVIS")
        );
    }
}
