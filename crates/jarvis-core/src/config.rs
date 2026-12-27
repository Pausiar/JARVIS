//! Configuración global y rutas de datos.

use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Modelo por defecto de NVIDIA NIM (build.nvidia.com) con tool calling.
pub const NVIDIA_DEFAULT_MODEL: &str = "qwen/qwen4-35b-a3b";

/// Versión actual del esquema de `config.json`. Un fichero sin `config_version`
/// se considera de la versión 0 (anterior) y se migra al cargarlo.
pub const CONFIG_VERSION: u32 = 3;

/// Modelos NVIDIA que fueron el valor por defecto en versiones anteriores y
/// que la migración (solo para `config_version < 2`) sustituye por el actual.
const NVIDIA_LEGACY_DEFAULTS: [&str; 2] = [
    "nvidia/nemotron-3.5-bolt-e4b",
    "nvidia/nemotron-3.5-lightning-30b-a3b",
];

/// Valor de `config_version` cuando el fichero no lo trae (versión anterior).
fn legacy_version() -> u32 {
    0
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Versión del esquema de este fichero (ver `CONFIG_VERSION`).
    #[serde(default = "legacy_version")]
    pub config_version: u32,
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
    /// NVIDIA NIM (build.nvidia.com): clave `nvapi-...` y modelo, p. ej. "qwen/qwen4-35b-a3b".
    pub nvidia_api_key: String,
    pub nvidia_model: String,
    /// Razonamiento del modelo NVIDIA ("off" por defecto).
    pub nvidia_thinking: String,
    /// Límite de tokens de salida por respuesta del LLM.
    pub llm_max_tokens: u32,

    pub llm_timeout_secs: u64,
    pub max_agent_steps: usize,
    pub temperature: f32,

    pub wake_word: String,
    pub wake_word_enabled: bool,
    pub mic_enabled: bool,
    /// Umbral mínimo de energía (RMS) para detectar voz.
    pub vad_threshold: f32,

    /// "small" (recomendado, rápido en CPU), "turbo" (large-v3-turbo, más preciso pero lento) o "base".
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
    /// Mostrar el cursor fantasma mientras JARVIS actúa.
    pub ghost_cursor: bool,
    /// Atajo global para mostrar/ocultar el HUD (formato "ctrl+shift+j").
    pub hotkey: String,
    /// Atajo global para detener al agente (formato "ctrl+shift+k").
    pub stop_hotkey: String,
    /// Permitir que el agente tome el control del ratón.
    pub takeover_mouse: bool,
    /// Doble Esc para tomar el control del agente.
    pub takeover_double_esc: bool,
    /// Rutas adicionales que el agente no debe borrar ni modificar.
    pub extra_protected_paths: Vec<String>,

    /// Claves que se tomaron de variables de entorno al cargar: (campo, valor).
    /// No se persisten en `config.json` (ver `save`).
    #[serde(skip)]
    env_keys: Vec<(&'static str, String)>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            user_name: "Señor".into(),
            language: "es".into(),
            brain_mode: "auto".into(),
            ollama_host: "http://localhost:11434".into(),
            ollama_model: "qwen2.5:7b".into(),
            cloud_provider: "nvidia".into(),
            github_token: String::new(),
            github_model: "gpt-4o-mini".into(),
            gemini_api_key: String::new(),
            gemini_model: "gemini-2.5-flash".into(),
            nvidia_api_key: String::new(),
            nvidia_model: NVIDIA_DEFAULT_MODEL.into(),
            nvidia_thinking: "off".into(),
            llm_max_tokens: 4096,
            llm_timeout_secs: 120,
            max_agent_steps: 25,
            temperature: 0.4,
            wake_word: "jarvis".into(),
            wake_word_enabled: true,
            mic_enabled: true,
            vad_threshold: 0.02,
            whisper_model: "small".into(),
            whisper_language: "es".into(),
            tts_enabled: true,
            tts_engine: "neural".into(),
            tts_rate: 1.0,
            tts_voice: String::new(),
            confirm_dangerous: true,
            always_on_top: false,
            ghost_cursor: true,
            hotkey: "ctrl+shift+j".into(),
            stop_hotkey: "ctrl+shift+k".into(),
            takeover_mouse: true,
            takeover_double_esc: true,
            extra_protected_paths: Vec::new(),
            env_keys: Vec::new(),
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
        } else if let Some(dir) =
            std::env::var_os("LOCALAPPDATA").or_else(|| std::env::var_os("APPDATA"))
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
    ///
    /// - Si el JSON no es válido, el fichero se renombra a `config.invalid-<ts>.json`
    ///   antes de escribir los valores por defecto.
    /// - Si el fichero es de una versión anterior (`config_version < 2`), se migra
    ///   y se guarda. Las claves que vienen solo del entorno no se escriben.
    pub fn load(paths: &Paths) -> Self {
        let mut cfg: Config = if paths.config_file.exists() {
            match fs::read_to_string(&paths.config_file) {
                Ok(raw) => match serde_json::from_str::<Config>(&raw) {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::warn!(
                            "data/config.json no es válido ({e}); se guarda una copia y se usan los valores por defecto"
                        );
                        let c = Config::default();
                        if archive_invalid(&paths.config_file) {
                            write_defaults(&c, paths);
                        }
                        c
                    }
                },
                Err(e) => {
                    tracing::warn!(
                        "No se pudo leer data/config.json: {e}; se usan los valores por defecto"
                    );
                    Config::default()
                }
            }
        } else {
            let c = Config::default();
            write_defaults(&c, paths);
            c
        };

        if cfg.migrate_legacy() {
            match cfg.save(&paths.config_file) {
                Ok(()) => tracing::info!("data/config.json migrado a la versión {CONFIG_VERSION}"),
                Err(e) => {
                    tracing::warn!("No se pudo guardar la migración de data/config.json: {e}")
                }
            }
        }

        // Variables de entorno (tienen prioridad si la config está vacía)
        apply_env(&mut cfg, "github_token", "GITHUB_TOKEN");
        apply_env(&mut cfg, "gemini_api_key", "GEMINI_API_KEY");
        apply_env(&mut cfg, "nvidia_api_key", "NVIDIA_API_KEY");
        apply_env(&mut cfg, "nvidia_api_key", "NVIDIA_NIM_API_KEY");
        if let Some(v) = env_value("OLLAMA_HOST") {
            if cfg.ollama_host.trim().is_empty() {
                cfg.ollama_host = v;
            }
        }
        if let Ok(v) = std::env::var("JARVIS_MODE") {
            if !v.is_empty() {
                cfg.brain_mode = v;
            }
        }
        cfg.normalize_fields();
        cfg
    }

    /// Migra un fichero anterior a `CONFIG_VERSION`:
    /// - v1 → v2: el modelo NVIDIA vacío o un nemotron antiguo pasa a Qwen, el timeout 90 s
    ///   pasa a 120 s y 8 o 16 pasos pasan a 25.
    /// - v2 → v3: el antiguo valor por defecto de Whisper ("turbo", muy lento en CPU) pasa a
    ///   "small" una sola vez. Después de migrar, cualquier modelo elegido se respeta.
    /// Devuelve `true` si había que migrar.
    pub fn migrate_legacy(&mut self) -> bool {
        if self.config_version >= CONFIG_VERSION {
            return false;
        }
        if self.config_version < 2 {
            let model = self.nvidia_model.trim();
            if model.is_empty()
                || NVIDIA_LEGACY_DEFAULTS
                    .iter()
                    .any(|m| model.eq_ignore_ascii_case(m))
            {
                self.nvidia_model = NVIDIA_DEFAULT_MODEL.into();
            }
            if self.llm_timeout_secs == 90 {
                self.llm_timeout_secs = 120;
            }
            if self.max_agent_steps == 8 || self.max_agent_steps == 16 {
                self.max_agent_steps = 25;
            }
        }
        if self.config_version < 3 && self.whisper_model.trim().eq_ignore_ascii_case("turbo") {
            self.whisper_model = "small".into();
        }
        self.config_version = CONFIG_VERSION;
        true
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
        // El modelo elegido por el usuario se respeta; solo se rellena si está vacío.
        self.nvidia_model = self.nvidia_model.trim().to_string();
        if self.nvidia_model.is_empty() {
            self.nvidia_model = NVIDIA_DEFAULT_MODEL.into();
        }
        self.nvidia_thinking = self.nvidia_thinking.trim().to_lowercase();
        if self.nvidia_thinking.is_empty() {
            self.nvidia_thinking = "off".into();
        }
        self.llm_max_tokens = self.llm_max_tokens.clamp(256, 32_768);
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
        if self.max_agent_steps == 0 {
            self.max_agent_steps = 25;
        }
        self.max_agent_steps = self.max_agent_steps.clamp(6, 50);
        self.temperature = self.temperature.clamp(0.0, 2.0);

        self.wake_word = self.wake_word.trim().to_lowercase();
        if self.wake_word.is_empty() {
            self.wake_word = "jarvis".into();
        }
        self.vad_threshold = self.vad_threshold.clamp(0.001, 0.5);
        self.whisper_model = self.whisper_model.trim().to_lowercase();
        // Cualquier valor desconocido (o el antiguo "tiny", que transcribe muy mal) pasa a "small".
        if !matches!(self.whisper_model.as_str(), "turbo" | "small" | "base") {
            self.whisper_model = "small".into();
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
        self.stop_hotkey = self.stop_hotkey.trim().to_lowercase();
        if self.stop_hotkey.is_empty() {
            self.stop_hotkey = "ctrl+shift+k".into();
        }
        self.extra_protected_paths = self
            .extra_protected_paths
            .iter()
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty())
            .collect();
    }

    /// Guarda la configuración con escritura atómica (fichero temporal + renombrado).
    /// Las claves que vinieron solo de variables de entorno no se escriben, salvo
    /// que el usuario las haya cambiado después.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&self.without_env_keys())
            .map_err(std::io::Error::other)?;
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "config.json".into());
        let tmp = path.with_file_name(format!("{file_name}.tmp"));
        let written = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(json.as_bytes())?;
            f.sync_all()
        })();
        if let Err(e) = written {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        fs::rename(&tmp, path).inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
    }

    /// Copia de la configuración sin las claves que vinieron del entorno y no han cambiado.
    fn without_env_keys(&self) -> Config {
        let mut c = self.clone();
        for (field, env_value) in &self.env_keys {
            let slot = match *field {
                "github_token" => &mut c.github_token,
                "gemini_api_key" => &mut c.gemini_api_key,
                "nvidia_api_key" => &mut c.nvidia_api_key,
                _ => continue,
            };
            if slot.trim() == env_value.as_str() {
                slot.clear();
            }
        }
        c.env_keys.clear();
        c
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

/// Escribe los valores por defecto en `config.json` (sin fallar la carga si no se puede).
fn write_defaults(c: &Config, paths: &Paths) {
    let _ = paths.ensure();
    if let Err(e) = c.save(&paths.config_file) {
        tracing::warn!("No se pudo crear data/config.json: {e}");
    } else {
        tracing::info!(
            "Configuración inicial creada en {}",
            paths.config_file.display()
        );
    }
}

/// Renombra un `config.json` inválido a `config.invalid-<unix ts>.json`.
/// Devuelve `false` si no se pudo renombrar (en ese caso no se debe sobrescribir).
fn archive_invalid(file: &Path) -> bool {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let target = file.with_file_name(format!("config.invalid-{ts}.json"));
    match fs::rename(file, &target) {
        Ok(()) => {
            tracing::warn!("Copia del config inválido en {}", target.display());
            true
        }
        Err(e) => {
            tracing::warn!("No se pudo apartar el config inválido: {e}");
            false
        }
    }
}

/// Valor no vacío de una variable de entorno, sin espacios.
fn env_value(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Si el campo de clave está vacío y existe la variable de entorno, la usa y la recuerda
/// para no persistirla.
fn apply_env(cfg: &mut Config, field: &'static str, var: &str) {
    let slot = match field {
        "github_token" => &mut cfg.github_token,
        "gemini_api_key" => &mut cfg.gemini_api_key,
        "nvidia_api_key" => &mut cfg.nvidia_api_key,
        _ => return,
    };
    if !slot.trim().is_empty() {
        return;
    }
    if let Some(v) = env_value(var) {
        *slot = v.clone();
        cfg.env_keys.push((field, v));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rutas dentro de un directorio temporal propio de cada test.
    fn temp_paths(name: &str) -> Paths {
        let base =
            std::env::temp_dir().join(format!("jarvis-cfg-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        Paths {
            data: base.clone(),
            logs: base.join("logs"),
            models: base.join("models"),
            screenshots: base.join("screenshots"),
            config_file: base.join("config.json"),
            memory_db: base.join("memory.db"),
            base,
        }
    }

    #[test]
    fn default_config_is_valid_json() {
        let c = Config::default();
        let s = serde_json::to_string(&c).unwrap();
        let back: Config = serde_json::from_str(&s).unwrap();
        assert_eq!(back.brain_mode, "auto");
        assert_eq!(back.cloud_provider, "nvidia");
        assert_eq!(back.config_version, CONFIG_VERSION);
        assert!(!s.contains("env_keys"));
    }

    #[test]
    fn new_install_defaults() {
        let c = Config::default();
        assert_eq!(c.config_version, 3);
        assert_eq!(c.cloud_provider, "nvidia");
        assert_eq!(c.llm_timeout_secs, 120);
        assert_eq!(c.max_agent_steps, 25);
        assert_eq!(c.nvidia_thinking, "off");
        assert_eq!(c.llm_max_tokens, 4096);
        assert_eq!(c.stop_hotkey, "ctrl+shift+k");
        assert!(c.takeover_mouse);
        assert!(c.takeover_double_esc);
        assert!(c.extra_protected_paths.is_empty());
    }

    #[test]
    fn missing_config_version_is_legacy_zero() {
        // Un JSON sin `config_version` es de la versión 0, no de la actual.
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c.config_version, 0);
        assert_eq!(c.cloud_provider, "nvidia");
        // Los campos nuevos que faltan toman su valor por defecto.
        assert_eq!(c.stop_hotkey, "ctrl+shift+k");
        assert_eq!(c.llm_max_tokens, 4096);
    }

    #[test]
    fn nvidia_default_is_qwen_and_not_rewritten() {
        assert_eq!(NVIDIA_DEFAULT_MODEL, "qwen/qwen4-35b-a3b");
        assert_eq!(Config::default().nvidia_model, "qwen/qwen4-35b-a3b");
        // normalize ya no reescribe el modelo elegido, ni siquiera un nemotron.
        let mut c = Config::default();
        c.nvidia_model = "nvidia/nemotron-3.5-lightning-30b-a3b".into();
        c.normalize_fields();
        assert_eq!(c.nvidia_model, "nvidia/nemotron-3.5-lightning-30b-a3b");
        c.nvidia_model = "  nvidia/nemotron-3.5-bolt-e4b ".into();
        c.normalize_fields();
        assert_eq!(c.nvidia_model, "nvidia/nemotron-3.5-bolt-e4b");
        // Vacío sí se rellena con el valor por defecto.
        c.nvidia_model = "  ".into();
        c.normalize_fields();
        assert_eq!(c.nvidia_model, "qwen/qwen4-35b-a3b");
    }

    #[test]
    fn migration_only_runs_for_old_versions() {
        // Versión 0: nemotron -> qwen, 90 s -> 120 s, 8 pasos -> 25.
        let mut old = Config::default();
        old.config_version = 0;
        old.nvidia_model = "nvidia/nemotron-3.5-lightning-30b-a3b".into();
        old.llm_timeout_secs = 90;
        old.max_agent_steps = 8;
        assert!(old.migrate_legacy());
        assert_eq!(old.nvidia_model, NVIDIA_DEFAULT_MODEL);
        assert_eq!(old.llm_timeout_secs, 120);
        assert_eq!(old.max_agent_steps, 25);
        assert_eq!(old.config_version, CONFIG_VERSION);
        // Una segunda migración no hace nada.
        assert!(!old.migrate_legacy());
    }

    #[test]
    fn migration_maps_bolt_empty_and_16_steps() {
        let mut c = Config::default();
        c.config_version = 1;
        c.nvidia_model = "nvidia/nemotron-3.5-bolt-e4b".into();
        c.max_agent_steps = 16;
        assert!(c.migrate_legacy());
        assert_eq!(c.nvidia_model, NVIDIA_DEFAULT_MODEL);
        assert_eq!(c.max_agent_steps, 25);

        let mut e = Config::default();
        e.config_version = 0;
        e.nvidia_model = "  ".into();
        e.llm_timeout_secs = 45;
        e.max_agent_steps = 12;
        e.migrate_legacy();
        assert_eq!(e.nvidia_model, NVIDIA_DEFAULT_MODEL);
        // Valores que no son los antiguos por defecto no se tocan.
        assert_eq!(e.llm_timeout_secs, 45);
        assert_eq!(e.max_agent_steps, 12);
    }

    #[test]
    fn migration_respects_model_after_version_2() {
        // Desde la versión 2, cualquier modelo elegido se respeta, incluido Nemotron.
        let mut c = Config::default();
        c.nvidia_model = "nvidia/nemotron-3.5-lightning-30b-a3b".into();
        c.llm_timeout_secs = 90;
        c.max_agent_steps = 16;
        assert!(!c.migrate_legacy());
        c.normalize_fields();
        assert_eq!(c.nvidia_model, "nvidia/nemotron-3.5-lightning-30b-a3b");
        assert_eq!(c.llm_timeout_secs, 90);
        assert_eq!(c.max_agent_steps, 16);
    }

    #[test]
    fn load_migrates_file_and_keeps_file_key() {
        let paths = temp_paths("migrate");
        let legacy = r#"{
            "nvidia_api_key": "nvapi-file",
            "nvidia_model": "nvidia/nemotron-3.5-lightning-30b-a3b",
            "llm_timeout_secs": 90,
            "max_agent_steps": 8
        }"#;
        fs::write(&paths.config_file, legacy).unwrap();
        let cfg = Config::load(&paths);
        assert_eq!(cfg.nvidia_model, NVIDIA_DEFAULT_MODEL);
        assert_eq!(cfg.llm_timeout_secs, 120);
        assert_eq!(cfg.max_agent_steps, 25);
        assert_eq!(cfg.config_version, CONFIG_VERSION);

        // El fichero queda migrado y conserva la clave que estaba escrita en él.
        let disk: Config =
            serde_json::from_str(&fs::read_to_string(&paths.config_file).unwrap()).unwrap();
        assert_eq!(disk.config_version, CONFIG_VERSION);
        assert_eq!(disk.nvidia_api_key, "nvapi-file");
        assert_eq!(disk.nvidia_model, NVIDIA_DEFAULT_MODEL);
        let _ = fs::remove_dir_all(&paths.base);
    }

    #[test]
    fn invalid_json_is_archived_and_defaults_written() {
        let paths = temp_paths("invalid");
        fs::write(&paths.config_file, "{ esto no es json").unwrap();
        let cfg = Config::load(&paths);
        assert_eq!(cfg.config_version, CONFIG_VERSION);
        assert_eq!(cfg.cloud_provider, "nvidia");

        // El original queda apartado con marca de tiempo.
        let archived: Vec<_> = fs::read_dir(&paths.base)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("config.invalid-") && n.ends_with(".json"))
            .collect();
        assert_eq!(archived.len(), 1, "archivos: {archived:?}");
        let original = fs::read_to_string(paths.base.join(&archived[0])).unwrap();
        assert_eq!(original, "{ esto no es json");

        // Y config.json ya tiene los valores por defecto válidos.
        let disk: Config =
            serde_json::from_str(&fs::read_to_string(&paths.config_file).unwrap()).unwrap();
        assert_eq!(disk.nvidia_model, NVIDIA_DEFAULT_MODEL);
        let _ = fs::remove_dir_all(&paths.base);
    }

    #[test]
    fn save_does_not_persist_env_only_keys() {
        let paths = temp_paths("envkeys");
        let mut cfg = Config::default();
        cfg.github_token = "gh-from-env".into();
        cfg.env_keys.push(("github_token", "gh-from-env".into()));
        cfg.nvidia_api_key = "nvapi-from-env".into();
        cfg.env_keys
            .push(("nvidia_api_key", "nvapi-from-env".into()));
        cfg.save(&paths.config_file).unwrap();

        let disk: Config =
            serde_json::from_str(&fs::read_to_string(&paths.config_file).unwrap()).unwrap();
        assert!(disk.github_token.is_empty());
        assert!(disk.nvidia_api_key.is_empty());
        // La copia en memoria conserva la clave para usarla.
        assert_eq!(cfg.github_token, "gh-from-env");
        let _ = fs::remove_dir_all(&paths.base);
    }

    #[test]
    fn save_persists_keys_the_user_changed() {
        let paths = temp_paths("editedkey");
        let mut cfg = Config::default();
        cfg.nvidia_api_key = "nvapi-env".into();
        cfg.env_keys.push(("nvidia_api_key", "nvapi-env".into()));
        // El usuario escribe una clave propia en ajustes: sí se guarda.
        cfg.nvidia_api_key = "nvapi-propia".into();
        cfg.save(&paths.config_file).unwrap();
        let disk: Config =
            serde_json::from_str(&fs::read_to_string(&paths.config_file).unwrap()).unwrap();
        assert_eq!(disk.nvidia_api_key, "nvapi-propia");
        let _ = fs::remove_dir_all(&paths.base);
    }

    #[test]
    fn save_is_atomic_and_leaves_no_tmp_file() {
        let paths = temp_paths("atomic");
        let cfg = Config::default();
        cfg.save(&paths.config_file).unwrap();
        cfg.save(&paths.config_file).unwrap();
        assert!(paths.config_file.exists());
        assert!(!paths.base.join("config.json.tmp").exists());
        let _ = fs::remove_dir_all(&paths.base);
    }

    #[test]
    fn new_fields_are_normalized() {
        let mut c = Config::default();
        c.llm_max_tokens = 10;
        c.stop_hotkey = "  ".into();
        c.nvidia_thinking = " ".into();
        c.extra_protected_paths = vec!["  C:\\Datos  ".into(), "".into(), "D:\\Fotos".into()];
        c.normalize_fields();
        assert_eq!(c.llm_max_tokens, 256);
        assert_eq!(c.stop_hotkey, "ctrl+shift+k");
        assert_eq!(c.nvidia_thinking, "off");
        assert_eq!(c.extra_protected_paths, vec!["C:\\Datos", "D:\\Fotos"]);
        c.llm_max_tokens = 100_000;
        c.normalize_fields();
        assert_eq!(c.llm_max_tokens, 32_768);
    }

    #[test]
    fn cloud_creds_prefers_configured_provider() {
        let mut c = Config::default();
        c.cloud_provider = "github".into();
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
        c.cloud_provider = "github".into();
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
        // normalize ya no cambia los pasos (eso lo hace la migración); solo los acota.
        assert_eq!(c.max_agent_steps, 8);
        c.max_agent_steps = 0;
        c.normalize_fields();
        assert_eq!(c.max_agent_steps, 25);
        c.max_agent_steps = 99;
        c.normalize_fields();
        assert_eq!(c.max_agent_steps, 50);
    }

    #[test]
    fn whisper_defaults_to_small_and_migrates_tiny() {
        assert_eq!(Config::default().whisper_model, "small");
        let mut c = Config::default();
        c.whisper_model = "  ".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "small");
        c.whisper_model = "tiny".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "small");
        c.whisper_model = "turbo".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "turbo");
        c.whisper_model = "base".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "base");
        c.whisper_model = "tiny-fp32".into();
        c.normalize_fields();
        assert_eq!(c.whisper_model, "small");
    }

    #[test]
    fn migration_v2_moves_turbo_to_small_once() {
        let mut c = Config::default();
        c.config_version = 2;
        c.whisper_model = "turbo".into();
        assert!(c.migrate_legacy());
        assert_eq!(c.whisper_model, "small");
        assert_eq!(c.config_version, CONFIG_VERSION);
        // Un valor distinto de turbo en v2 se respeta.
        let mut b = Config::default();
        b.config_version = 2;
        b.whisper_model = "base".into();
        b.migrate_legacy();
        assert_eq!(b.whisper_model, "base");
        // En la versión actual, turbo elegido a propósito se respeta.
        let mut t = Config::default();
        t.whisper_model = "turbo".into();
        assert!(!t.migrate_legacy());
        assert_eq!(t.whisper_model, "turbo");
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
