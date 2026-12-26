# Notas de la versión 1.2.1

Esta versión corrige el bloqueo accidental de las herramientas y acelera el reconocimiento de voz. La política de seguridad no cambia: el borrado sigue yendo a la Papelera, las acciones sensibles siguen pidiendo confirmación y lo que estaba bloqueado sigue bloqueado.

Lee también [SEGURIDAD.md](SEGURIDAD.md) y las [notas de la 1.2.0](NOTAS-1.2.0.md), que incluyen la lista de prueba manual general.

---

## 1. Cambios

### Parada de emergencia y desbloqueo

- **PARADA exige dos pulsaciones** (la segunda vale 4 s). Así no se bloquean las herramientas por un clic accidental.
- **Desbloqueo por voz o texto:** «reactivar», «desbloquear», «desbloquear las herramientas», «quitar la parada», «liberar el control», etc. Se aceptan sin la palabra de activación cuando las herramientas están bloqueadas y se ignora el eco de la voz de JARVIS. El botón **Reactivar** de la ventana sigue funcionando.
- **Mensajes claros:** cuando las herramientas están bloqueadas por PARADA, los errores y el aviso de la ventana dicen que se pulse «Reactivar» o se diga «reactivar». Ya no dicen que «el usuario ha tomado el control» ni que haya que reiniciar el equipo.
- **Estado real en el prompt:** en cada turno el modelo recibe si las herramientas están bloqueadas o disponibles, para que no repita bloqueos antiguos guardados en el historial.
- **Migración del `config.json` a la versión 3:** si el fichero es de la versión 2 o anterior y tiene `whisper_model: "turbo"`, se cambia a `"small"` una sola vez. Un `turbo` elegido después en Ajustes se respeta.

### Voz más rápida

- **Modelo por defecto: `small`** (~190 MB) en lugar de `turbo` (~574 MB). `turbo` y `base` siguen disponibles en Ajustes.
- **Contexto de audio ajustado a la frase:** el mínimo baja de 768 a 256 (siempre deja ~1,3 s de margen tras la frase). Whisper ya no codifica 15 s cuando la orden dura 3 s.
- **Medido en este PC** con tres frases en español de 2,7 a 4,6 s (voz de Windows, 22,05 kHz, convertidas a 16 kHz):
  - `turbo` con la configuración anterior: **6,1–6,8 s** por frase (solo transcripción).
  - `small` con la configuración nueva: **~1,0–1,5 s** por frase con el binario real una vez cargado el modelo (la primera carga añade ~3 s); 0,6–1,1 s aislando la transcripción.
  - El texto reconocido se mantiene. Bajar más el contexto, quitar las marcas de tiempo o usar búsqueda voraz empeoraba el resultado (se perdía «Jarvis» o se repetían frases), así que no se ha hecho.

---

## 2. Comprobaciones hechas

- `cargo test -p jarvis-core -p jarvis-safety` y `cargo test -p jarvis-app`: todas las pruebas pasan.
- `jarvis.exe --doctor` con el binario release: Whisper `small` descargado y configuración detectada.
- `jarvis.exe --transcribe` con el binario release y frases en español: texto correcto en ~1 s por frase.
- Migración probada con una copia de un `config.json` real de la versión 2 con `turbo`: queda en versión 3 con `small`.
- Compilación release y generación del instalador `dist/JARVIS-Setup-1.2.1.exe`.

**Pendiente de probar a mano en la ventana:** que PARADA pida dos clics, que «Reactivar» y «reactivar» desbloqueen, y que JARVIS vuelva a ejecutar herramientas con el micrófono y el modelo reales.

---

## 3. Instalador

- `dist/JARVIS-Setup-1.2.1.exe` (NSIS, por usuario, sin administrador).
- Al actualizar desde la 1.2.0 se conservan `config.json`, la memoria y los modelos descargados. El modelo `whisper-small` se descarga al primer inicio si no estaba ya; si tenías `turbo`, se migra a `small` una sola vez.
