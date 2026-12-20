# J.A.R.V.I.S. — Just A Rather Very Intelligent System

Asistente personal para Windows, inspirado en el JARVIS de Iron Man. Reescrito desde cero en **Rust**:
rápido, con voz manos libres, control real del equipo y memoria persistente.

> "Es un placer asistirle, señor."

---

## Qué hace

| Área | Descripción |
|---|---|
| 🧠 **IA dual con fallback** | Un solo cliente compatible con OpenAI para **Ollama local**, **GitHub Models** y **Google Gemini**. Si un proveedor falla, pasa automáticamente al siguiente. Respuestas en streaming. |
| 🎙️ **Voz manos libres** | Escucha continua con wake word («Jarvis»). Di «Jarvis, abre Chrome» o bien «Jarvis» y después la orden. Whisper local (candle, 100 % Rust) para transcribir y TTS nativo de Windows para responder. |
| ⚡ **Atajos instantáneos** | Hora, fecha, saludos, volumen, capturas, bloquear sesión y «recuerda que…» se resuelven sin llamar al LLM (milisegundos). |
| 🤖 **Agente con control del PC** | El LLM encadena herramientas en varios pasos: abrir apps, enfocar ventanas, teclear, pulsar atajos, clic por OCR, leer pantalla, archivos, portapapeles, volumen, multimedia, web, PowerShell (con confirmación). |
| 🧠 **Memoria y aprendizaje** | SQLite: historial de conversación y hechos/preferencias del usuario que se inyectan en el prompt. Herramientas `remember`, `recall`, `forget` y orden rápida «recuerda que…». |
| 🖥️ **HUD egui** | Ventana nativa acelerada por GPU con arc reactor animado, nivel de voz, chat con streaming, estado de proveedores, métricas del sistema y reloj. |
| 🛑 **Barge-in** | Mientras habla, di «Jarvis» (o pulsa **Detener**, o di «silencio»/«cállate») para interrumpirle. |

---

## Requisitos

- **Windows 10/11** (las herramientas de sistema, OCR, TTS y wake word usan APIs de Windows).
- **Rust estable** ([rustup.rs](https://rustup.rs)). Incluye el enlazador MSVC (Visual Studio Build Tools).
- **Micrófono** (opcional; sin él se usa el chat escrito).
- **Voz TTS**: cualquiera instalada en Windows (Configuración → Hora e idioma → Voz). Si tienes una voz en español, mejor.
- **OCR**: paquete de idioma español instalado en Windows para `read_screen` / `click_text`.
- **IA** (elige una o varias):
  - Ollama local: instala [Ollama](https://ollama.com) y ejecuta `ollama pull qwen2.5:7b` (bueno con herramientas). Cualquier modelo con *tool calling* sirve.
  - GitHub Models: token en [github.com/settings/tokens](https://github.com/settings/tokens) (modelo por defecto `gpt-4o-mini`).
  - Google Gemini: clave gratis en [aistudio.google.com/apikey](https://aistudio.google.com/apikey) (modelo por defecto `gemini-2.5-flash`).
- **Internet solo la primera vez** para descargar el modelo de voz Whisper (`tiny` cuantizado, ~42 MB; `base` ~290 MB; `small` ~970 MB).

---

## Instalación y arranque

```powershell
# 1. Compilar (la primera vez tarda unos minutos)
cargo build --release

# 2. Arrancar la HUD
.\target\release\jarvis.exe
```

O simplemente doble clic en `run.bat` (compila si hace falta y abre la HUD).

### Primer arranque

Se crea `data/config.json` con valores por defecto. Para usar IA en la nube, edita ese archivo:

```json
{
  "github_token": "github_pat_...",
  "gemini_api_key": "AIza...",
  "cloud_provider": "github",
  "brain_mode": "auto"
}
```

También puedes usar variables de entorno: `GITHUB_TOKEN`, `GEMINI_API_KEY`, `OLLAMA_HOST`, `JARVIS_MODE`.

- `brain_mode: "auto"` → nube si hay clave; si falla (o no hay clave), Ollama local.
- `brain_mode: "local"` → solo Ollama.
- `brain_mode: "cloud"` → solo nube.

### Modos de línea de comandos

```powershell
.\target\release\jarvis.exe --doctor   # diagnóstico: IA, voz, micrófono, herramientas
.\target\release\jarvis.exe --text     # chat por consola, sin interfaz
.\target\release\jarvis.exe --help
```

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
| `cloud_provider` | `"github"` | Proveedor preferido: `github` o `gemini`. |
| `github_token`, `gemini_api_key` | `""` | Claves API (mejor aquí o en variables de entorno). |
| `github_model` | `"gpt-4o-mini"` | Modelo de GitHub Models. |
| `gemini_model` | `"gemini-2.5-flash"` | Modelo de Gemini. |
| `ollama_host` | `"http://localhost:11434"` | Servidor Ollama. |
| `ollama_model` | `"qwen2.5:7b"` | Modelo local (usa uno con soporte de herramientas). |
| `llm_timeout_secs` | `90` | Tiempo máximo por petición al LLM. |
| `max_agent_steps` | `8` | Pasos máximos del bucle de herramientas. |
| `temperature` | `0.4` | Creatividad del modelo. |
| `wake_word` | `"jarvis"` | Palabra de activación. |
| `wake_word_enabled` | `true` | Escucha continua con wake word. |
| `mic_enabled` | `true` | Abrir el micrófono al arrancar. |
| `vad_threshold` | `0.02` | Sensibilidad del detector de voz (súbela si hay ruido). |
| `whisper_model` | `"tiny"` | `tiny` (rápido), `base` (equilibrado), `small` (más preciso), `tiny-fp32`. |
| `whisper_language` | `"es"` | Idioma de transcripción o `"auto"`. |
| `tts_enabled` | `true` | Respuestas habladas al arrancar. |
| `tts_rate` | `1.0` | Velocidad de voz (0.5 lenta – 1.5 rápida). |
| `tts_voice` | `""` | Parte del nombre de la voz preferida (vacío = voz del idioma). |
| `confirm_dangerous` | `true` | Pedir confirmación antes de PowerShell. |
| `always_on_top` | `false` | Ventana siempre encima. |
| `hotkey` | `"ctrl+shift+j"` | Atajo global para mostrar/ocultar. |

Los cambios en `config.json` se aplican al reiniciar. Los modelos descargados, la memoria (`memory.db`), las capturas y los logs viven en `data/` (ignorado por git).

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
│   ├── whisper.rs              Whisper en candle (CPU): descarga, carga y transcripción
│   └── tts.rs                  TTS Windows (WinRT) en hilo propio + cola de frases
└── crates/jarvis-app           Binario `jarvis`
    ├── backend.rs              Runtime tokio, comandos, wake word/barge-in, streaming→TTS
    ├── app.rs                  HUD egui: arc reactor, chat, ajustes, hotkey global
    └── main.rs                 Arranque, --doctor, --text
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
- **Un único cliente LLM** (compatible OpenAI) para Ollama, GitHub y Gemini, con streaming SSE y fallback automático; en Python cada proveedor tenía su propia función y el streaming se gestionaba aparte.
- **Menos procesos externos**: volumen, ventanas, bloqueo, OCR y PowerShell se llaman con APIs nativos (WinRT / Win32) en lugar de lanzar PowerShell en cada acción. PowerShell queda solo como herramienta opcional con confirmación.
- **SQLite con WAL y una sola conexión** compartida, en vez de 26 conexiones repartidas por el código.
- **Cliente HTTP reutilizable** con timeouts, en vez de `requests` suelto.
- **Atajos locales** (hora, volumen, captura, memoria simple…) que evitan la llamada al LLM; el resto se resuelve con *tool calling* nativo en vez de etiquetas `[ACTION:{...}]` parseadas con regex.
- **Voz**: wake word difusa («jarvis/yarvis/harvis/jarbis»), barge-in, TTS por frases durante el streaming, y Whisper en Rust (sin Python ni CTranslate2).
- **Seguridad**: sin rutas ni tokens hardcodeados; el prompt es genérico (sin reglas específicas del autor original); `run_powershell` pide confirmación y `data/` está ignorado por git.

---

## Solución de problemas

- **`--doctor`** muestra en segundos qué proveedor de IA, voz y micrófono están listos.
- **«No he podido contactar con el modelo»**: sin clave cloud y sin Ollama en marcha. Arranca `ollama serve`, ejecuta `ollama pull <modelo>` o pon tu clave en `data/config.json`.
- **El modelo local no usa herramientas**: elige un modelo con *tool calling* (por ejemplo `qwen2.5:7b`, `llama3.1:8b`).
- **La voz tarda**: cambia `whisper_model` a `tiny` (por defecto) o afina `vad_threshold`.
- **No me oye / se activa solo**: ajusta `vad_threshold` (súbelo con ruido ambiente, bájalo si hablas bajo) o usa push-to-talk.
- **OCR devuelve error de idioma**: instala el paquete de idioma español en Windows (Configuración → Hora e idioma → Idioma y región → Agregar idioma → Español → Voz y reconocimiento de voz / OCR).
- **Descarga del modelo de voz fallida**: revisa la conexión; los archivos van a `data/models/whisper-*`. Puede copiarlos manualmente desde Hugging Face (`lmz/candle-whisper` para `tiny`; `openai/whisper-base`, `openai/whisper-small`).
- **Logs**: `data/logs/jarvis.log`.

---

## Límites conocidos

- Las herramientas de control del sistema, OCR y TTS están implementadas para Windows.
- Whisper corre en CPU (no se usa la GPU); `base`/`small` son más precisos pero notablemente más lentos.
- `fetch_url` devuelve texto plano de la página; no ejecuta JavaScript.
- No incluye calendario, plugins dinámicos ni notificaciones proactivas del proyecto original.

---

## Licencia

MIT — ver [LICENSE](LICENSE).
