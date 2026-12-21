# J.A.R.V.I.S. — Just A Rather Very Intelligent System

Asistente personal para Windows, inspirado en el JARVIS de Iron Man. Reescrito desde cero en **Rust**:
rápido, con voz manos libres, control real del equipo y memoria persistente.

> "Es un placer asistirle, señor."

**Web:** https://pausiar.github.io/JARVIS/ · **Descargas:** https://github.com/Pausiar/JARVIS/releases

---

## Qué hace

| Área | Descripción |
|---|---|
| 🧠 **IA con fallback** | Un solo cliente compatible con OpenAI para **Ollama local**, **GitHub Models**, **Google Gemini** y **NVIDIA NIM**. Si un proveedor falla, pasa automáticamente al siguiente. Respuestas en streaming. |
| 🎙️ **Voz manos libres** | Escucha continua con wake word («Jarvis»). Di «Jarvis, abre Chrome» o bien «Jarvis» y después la orden. Whisper local (whisper.cpp, modelos GGML) para transcribir y voz neuronal local **Supertonic 3** (en CPU, 10 voces, 31 idiomas) para responder, con las voces de Windows como respaldo. |
| ⚡ **Atajos instantáneos** | Hora, fecha, saludos, volumen, capturas, bloquear sesión y «recuerda que…» se resuelven sin llamar al LLM (milisegundos). |
| 🤖 **Agente con control del PC** | El LLM encadena herramientas en varios pasos: abrir apps, enfocar ventanas, teclear, pulsar atajos, clic por OCR, leer pantalla, archivos, portapapeles, volumen, multimedia, web, PowerShell (con confirmación). |
| 🧠 **Memoria y aprendizaje** | SQLite: historial de conversación y hechos/preferencias del usuario que se inyectan en el prompt. Herramientas `remember`, `recall`, `forget` y orden rápida «recuerda que…». |
| 🖥️ **HUD egui** | Ventana nativa acelerada por GPU con arc reactor animado, nivel de voz, chat con streaming, estado de proveedores, métricas del sistema y reloj. |
| 🛑 **Barge-in** | Mientras habla, di «Jarvis» (o pulsa **Detener**, o di «silencio»/«cállate») para interrumpirle. |

---

## Requisitos

- **Windows 10/11** (las herramientas de sistema, OCR, TTS y wake word usan APIs de Windows).
- **Rust estable** ([rustup.rs](https://rustup.rs)). Incluye el enlazador MSVC (Visual Studio Build Tools). Para compilar Whisper (whisper.cpp) hacen falta también **CMake**, **Ninja** y **LLVM** (libclang) en el `PATH` (`LIBCLANG_PATH` si no lo encuentra).
- **Micrófono** (opcional; sin él se usa el chat escrito).
- **Voz TTS**: por defecto la voz neuronal local **Supertonic 3** (10 voces `M1`–`M5` / `F1`–`F5`, 31 idiomas; se descarga ~404 MB la primera vez). También puedes usar las voces instaladas en Windows (Ajustes → Motor de voz → Sistema).
- **OCR**: paquete de idioma español instalado en Windows para `read_screen` / `click_text`.
- **IA** (elige una o varias):
  - Ollama local: instala [Ollama](https://ollama.com) y ejecuta `ollama pull qwen2.5:7b` (bueno con herramientas). Cualquier modelo con *tool calling* sirve.
  - GitHub Models: token en [github.com/settings/tokens](https://github.com/settings/tokens) (modelo por defecto `gpt-4o-mini`).
  - Google Gemini: clave gratis en [aistudio.google.com/apikey](https://aistudio.google.com/apikey) (modelo por defecto `gemini-2.5-flash`).
  - NVIDIA NIM: clave gratuita en [build.nvidia.com/settings](https://build.nvidia.com/settings) (variable `NVIDIA_API_KEY`; modelo por defecto `nvidia/nemotron-3.5-lightning-30b-a3b`, con *tool calling* y razonamiento desactivado para responder en ~1–2 s).
- **Internet solo la primera vez** para descargar el modelo de voz Whisper (`turbo` large-v3-turbo cuantizado, ~574 MB; `small` ~190 MB; `base` ~60 MB) y el de la voz neuronal Supertonic 3 (~404 MB).

---

## Instalación y arranque

### Instalador (recomendado)

Descarga `JARVIS-Setup-<versión>.exe` desde [Releases](https://github.com/Pausiar/JARVIS/releases) y ejecútalo.

- Instala en `%LOCALAPPDATA%\Programs\JARVIS` (por usuario, sin permisos de administrador).
- Crea el acceso directo **JARVIS** en el escritorio y en el menú Inicio, con el icono de la app.
- Aparece en **Configuración → Aplicaciones → Aplicaciones instaladas**; se desinstala desde ahí o desde el menú Inicio.
- La configuración, la memoria y los modelos descargados se guardan en `%LOCALAPPDATA%\JARVIS\data` y se conservan al desinstalar (el desinstalador pregunta si quieres borrarlos).

### Desde el código

```powershell
cargo build --release
.\target\release\jarvis.exe
```

O doble clic en `run.bat` (compila si hace falta y abre la HUD). En desarrollo los datos viven en `data\` dentro del proyecto.

### Crear el instalador

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\build-installer.ps1
```

Genera `dist\JARVIS-Setup-<versión>.exe`. Si NSIS no está instalado, el script descarga NSIS 3.13 en `target\tools`. El workflow `.github/workflows/release.yml` compila el ejecutable y el instalador en Windows y lo adjunta a la Release al empujar un tag `v*` (por ejemplo `v1.0.0`). También puedes adjuntar manualmente el `.exe` de `dist\` a una Release.

La web de documentación está en `docs/` y se publica con GitHub Pages desde la rama `main` (carpeta `/docs`).

### Primer arranque

Se crea `config.json` con valores por defecto (en `data\` durante el desarrollo; en `%LOCALAPPDATA%\JARVIS\data\` con el instalador). Todo se puede configurar desde el botón **Ajustes** de la HUD (se guarda y se aplica al momento, sin reiniciar). Si prefieres editarlo a mano, para usar IA en la nube el archivo se ve así:

```json
{
  "cloud_provider": "nvidia",
  "nvidia_api_key": "nvapi-...",
  "nvidia_model": "nvidia/nemotron-3.5-lightning-30b-a3b",
  "github_token": "github_pat_...",
  "gemini_api_key": "AIza...",
  "brain_mode": "auto"
}
```

También puedes usar variables de entorno: `NVIDIA_API_KEY`, `GITHUB_TOKEN`, `GEMINI_API_KEY`, `OLLAMA_HOST`, `JARVIS_MODE`.

- `brain_mode: "auto"` → nube si hay clave; si falla (o no hay clave), Ollama local.
- `brain_mode: "local"` → solo Ollama.
- `brain_mode: "cloud"` → solo nube.

### Modos de línea de comandos

```powershell
.\target\release\jarvis.exe --doctor   # diagnóstico: IA, voz, micrófono, herramientas
.\target\release\jarvis.exe --text     # chat por consola, sin interfaz
.\target\release\jarvis.exe --help
```

Con el instalador, usa `%LOCALAPPDATA%\Programs\JARVIS\jarvis.exe` en lugar de `.\target\release\jarvis.exe`.

---

## Uso

- **Escribir**: barra inferior + Enter (o botón **Enviar**).
- **Hablar manos libres**: di «Jarvis» y espera la señal *ESCUCHANDO*, o di «Jarvis, abre Chrome» de una vez.
- **Push-to-talk**: botón **Hablar** (graba una frase y la envía).
- **Voz ON/OFF**: activa o silencia las respuestas habladas.
- **Atajo global**: `Ctrl+Shift+J` muestra u oculta la ventana (configurable en `hotkey`).
- **Detener**: botón **Detener** o di «silencio» / «cállate» / «para».
- **Confirmaciones**: las acciones peligrosas (`run_powershell`) muestran un aviso con **Permitir / Denegar**.

### Ejemplos de órdenes

- «¿Qué hora es?» · «¿Qué día es hoy?» · «Sube el volumen» · «Pon el volumen al 40» · «Silencia»
- «Haz una captura de pantalla» · «Bloquea el equipo»
- «Recuerda que me gusta el café solo» · «Olvida que café»
- «Abre Chrome y busca recetas de pasta»
- «Enfoca Spotify y pausa la música»
- «Lee la pantalla y dime qué error aparece» · «Haz clic donde pone Configuración»
- «Abre la calculadora, escribe 2+2 y pulsa Enter»
- «Escribe un resumen de este texto en un archivo notas.txt del escritorio»

---

## Herramientas del agente

`open_app` · `open_url` · `search_web` · `fetch_url` · `list_windows` · `focus_window` · `window_action` · `type_text` · `press_key` · `scroll` · `click_text` (OCR) · `volume` · `media` · `clipboard_read` · `clipboard_write` · `screenshot` · `read_screen` (OCR) · `lock_screen` · `system_info` · `file_read` · `file_write` · `file_list` · `file_search` · `open_path` · `remember` · `recall` · `forget` · `run_powershell` *(requiere confirmación)*

---

## Configuración (`data/config.json`)

| Clave | Por defecto | Descripción |
|---|---|---|
| `user_name` | `"Señor"` | Cómo te llama JARVIS. |
| `language` | `"es"` | Idioma de respuesta y voz (`es`, `en`, `ca`, `fr`…). |
| `brain_mode` | `"auto"` | `auto` / `local` / `cloud`. |
| `cloud_provider` | `"github"` | Proveedor preferido: `github`, `gemini` o `nvidia`. |
| `github_token`, `gemini_api_key`, `nvidia_api_key` | `""` | Claves API (mejor aquí o en variables de entorno). La de NVIDIA empieza por `nvapi-`. |
| `github_model` | `"gpt-4o-mini"` | Modelo de GitHub Models. |
| `gemini_model` | `"gemini-2.5-flash"` | Modelo de Gemini. |
| `nvidia_model` | `"nvidia/nemotron-3.5-lightning-30b-a3b"` | Modelo de NVIDIA NIM (cualquier modelo de build.nvidia.com con *tool calling*). Los antiguos valores por defecto (`qwen/qwen4-35b-a3b`, `nvidia/nemotron-3.5-bolt-e4b`) se migran solos. |
| `ollama_host` | `"http://localhost:11434"` | Servidor Ollama. |
| `ollama_model` | `"qwen2.5:7b"` | Modelo local (usa uno con soporte de herramientas). |
| `llm_timeout_secs` | `90` | Tiempo máximo por petición al LLM. |
| `max_agent_steps` | `16` | Pasos máximos del bucle de herramientas. |
| `temperature` | `0.4` | Creatividad del modelo. |
| `wake_word` | `"jarvis"` | Palabra de activación. |
| `wake_word_enabled` | `true` | Escucha continua con wake word. |
| `mic_enabled` | `true` | Abrir el micrófono al arrancar. |
| `vad_threshold` | `0.02` | Sensibilidad del detector de voz (súbela si hay ruido). |
| `whisper_model` | `"turbo"` | `turbo` (large-v3-turbo, más preciso), `small` o `base` (más ligero y rápido). |
| `whisper_language` | `"es"` | Idioma de transcripción o `"auto"`. |
| `tts_enabled` | `true` | Respuestas habladas al arrancar. |
| `tts_engine` | `"neural"` | Motor de voz: `neural` (Supertonic 3 local, más humano) o `system` (voces de Windows). |
| `tts_rate` | `1.0` | Velocidad de voz (0.5 lenta – 1.5 rápida). |
| `tts_voice` | `""` | Voz neuronal `M1`–`M5` / `F1`–`F5` (vacío = `M3`, recomendada). Con `system`, parte del nombre de la voz de Windows (vacío = voz del idioma). |
| `confirm_dangerous` | `true` | Pedir confirmación antes de PowerShell. |
| `always_on_top` | `false` | Ventana siempre encima. |
| `hotkey` | `"ctrl+shift+j"` | Atajo global para mostrar/ocultar (ejemplos: `ctrl+shift+j`, `alt+f5`). |

Lo normal es usar la ventana **Ajustes** de la HUD: guarda en `config.json` y aplica los cambios al momento (agente, claves, voz, wake word, micrófono, Whisper, TTS, atajo global y modo de ventana) sin reiniciar. Si editas `config.json` a mano, los cambios se aplican al reiniciar. Los modelos descargados, la memoria (`memory.db`), las capturas y los logs viven en `data/` durante el desarrollo (ignorado por git) y en `%LOCALAPPDATA%\JARVIS\data\` con el instalador.

---

## Arquitectura

```
JARVIS (workspace Cargo)
├── crates/jarvis-core          Biblioteca: sin UI ni audio
│   ├── config.rs               Configuración y rutas (data/, JARVIS_HOME)
│   ├── llm/                    Cliente OpenAI-compatible + streaming SSE + fallback + health
│   ├── agent.rs                Bucle LLM ↔ herramientas, confirmaciones, prompt
│   ├── tools/                  Registro y herramientas (system, OCR, files, web, shell, memoria)
│   ├── fastpath.rs             Órdenes locales instantáneas (sin LLM)
│   ├── memory.rs               SQLite (WAL): mensajes + hechos
│   ├── events.rs               Eventos hacia la UI
│   └── text.rs                 Normalización, frases para TTS, truncado
├── crates/jarvis-voice         Voz
│   ├── audio.rs                Captura cpal → 16 kHz mono, nivel para el HUD
│   ├── vad.rs                  Detector de voz adaptativo por energía
│   ├── whisper.rs              Whisper en whisper.cpp (whisper-rs, CPU): descarga, carga y transcripción
│   ├── neural.rs               Voz neuronal Supertonic 3 (ONNX en CPU): descarga, síntesis y salida cpal
│   └── tts.rs                  Hilo de voz: motor neuronal + respaldo WinRT, cola de frases y parada
└── crates/jarvis-app           Binario `jarvis`
    ├── backend.rs              Runtime tokio, comandos, wake word/barge-in, streaming→TTS
    ├── app.rs                  HUD egui: arc reactor, chat, ajustes, hotkey global
    ├── main.rs                 Arranque, --doctor, --text, --transcribe
    ├── build.rs                Icono y metadatos de Windows incrustados en jarvis.exe
    └── assets/                 Icono de la app (.ico y RGBA para la ventana)
installer/jarvis.nsi            Instalador NSIS: accesos directos, desinstalador
scripts/build-installer.ps1     Compila y empaqueta el instalador en dist/
.github/workflows/release.yml   Compila y publica el instalador en Releases (tags v*)
```

Flujo de una orden:

```
voz/texto → backend → fastpath (instantáneo) ─┐
                                              └→ agente → LLM (streaming) ⇄ herramientas
                                                             │
                     deltas de texto ──→ HUD   ◄─────────────┤
                     frases completas ─→ TTS  ◄─────────────┘
```

### Qué cambió respecto al proyecto Python original

- **Rust de extremo a extremo**: un solo binario, arranque y memoria más ligera que Python + PySide6. Sin `requirements.txt` ni entorno virtual.
- **Arquitectura en 3 crates** con responsabilidades separadas, en lugar de un orquestador de ~2.000 líneas con copias de seguridad duplicadas en el repositorio.
- **Un único cliente LLM** (compatible OpenAI) para Ollama, GitHub, Gemini y NVIDIA NIM, con streaming SSE y fallback automático; en Python cada proveedor tenía su propia función y el streaming se gestionaba aparte.
- **Menos procesos externos**: volumen, ventanas, bloqueo, OCR y PowerShell se llaman con APIs nativos (WinRT / Win32) en lugar de lanzar PowerShell en cada acción. PowerShell queda solo como herramienta opcional con confirmación.
- **SQLite con WAL y una sola conexión** compartida, en vez de 26 conexiones repartidas por el código.
- **Cliente HTTP reutilizable** con timeouts, en vez de `requests` suelto.
- **Atajos locales** (hora, volumen, captura, memoria simple…) que evitan la llamada al LLM; el resto se resuelve con *tool calling* nativo en vez de etiquetas `[ACTION:{...}]` parseadas con regex.
- **Voz**: wake word difusa («jarvis/yarvis/harvis/jarbis»), barge-in, TTS por frases durante el streaming con voz neuronal local Supertonic 3 (respaldo: WinRT), y Whisper en whisper.cpp (whisper-rs, sin Python ni CTranslate2).
- **Seguridad**: sin rutas ni tokens hardcodeados; el prompt es genérico (sin reglas específicas del autor original); `run_powershell` pide confirmación y `data/` está ignorado por git.

---

## Solución de problemas

- **`--doctor`** muestra en segundos qué proveedor de IA, voz y micrófono están listos.
- **«No he podido contactar con el modelo»**: sin clave cloud y sin Ollama en marcha. Arranca `ollama serve`, ejecuta `ollama pull <modelo>` o pon tu clave (`nvidia_api_key`, `github_token` o `gemini_api_key`) en `config.json`.
- **NVIDIA NIM devuelve error HTTP 401/403**: revisa que `nvidia_api_key` empiece por `nvapi-` y que el modelo exista en [build.nvidia.com](https://build.nvidia.com); puedes cambiar el modelo en `nvidia_model`.
- **NVIDIA NIM no responde o tarda mucho**: desde v1.1.6 el modelo por defecto es `nvidia/nemotron-3.5-lightning-30b-a3b` (respuesta ~1–2 s; JARVIS desactiva su modo razonamiento). El antiguo `qwen/qwen4-35b-a3b` puede tardar más de 90 s en el plan gratuito y se migra solo al nuevo. La lista de modelos gratuitos de NIM cambia: compruébala en build.nvidia.com y elige otro con *tool calling* en `nvidia_model`.
- **El modelo local no usa herramientas**: elige un modelo con *tool calling* (por ejemplo `qwen2.5:7b`, `llama3.1:8b`).
- **La voz tarda**: cambia `whisper_model` a `small` (~3 s por orden) o `base`, o afina `vad_threshold`.
- **No me oye / se activa solo**: ajusta `vad_threshold` (súbelo con ruido ambiente, bájalo si hablas bajo) o usa push-to-talk.
- **OCR devuelve error de idioma**: instala el paquete de idioma español en Windows (Configuración → Hora e idioma → Idioma y región → Agregar idioma → Español → Voz y reconocimiento de voz / OCR).
- **Descarga del modelo de voz fallida**: revisa la conexión; los archivos van a `data/models/whisper-*` y `data/models/supertonic3/`. Puede copiarlos manualmente desde Hugging Face (`ggerganov/whisper.cpp`: `ggml-large-v3-turbo-q5_0.bin`, `ggml-small-q5_1.bin`, `ggml-base-q5_1.bin`; `Supertone/supertonic-3`: `onnx/*` y `voice_styles/*`). Si falla la voz neuronal, JARVIS usa las voces de Windows; también puedes fijar `"tts_engine": "system"`.
- **Logs**: `data/logs/jarvis.log` (con el instalador: `%LOCALAPPDATA%\JARVIS\data\logs\jarvis.log`).

---

## Límites conocidos

- Las herramientas de control del sistema y el OCR están implementadas para Windows; el TTS del sistema también (la voz neuronal Supertonic 3 funciona en cualquier sistema con altavoz).
- El instalador es por usuario (no pide administrador) y solo existe para Windows.
- Whisper y Supertonic 3 corren en CPU (no se usa la GPU); `turbo` es el más preciso (~8 s por orden) y `small` el más equilibrado (~3 s); `base` es más ligero pero menos preciso. La voz neuronal sintetiza unas 4 veces más rápido que en tiempo real.
- `fetch_url` devuelve texto plano de la página; no ejecuta JavaScript.
- No incluye calendario, plugins dinámicos ni notificaciones proactivas del proyecto original.

---

## Licencia

MIT — ver [LICENSE](LICENSE).
