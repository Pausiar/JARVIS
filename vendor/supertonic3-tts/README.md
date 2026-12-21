# supertonic3-tts (copia local)

Copia local de `supertonic3-tts` 1.3.0 (MIT, https://github.com/DavidValin/supertonic3-tts) para JARVIS.

Cambios respecto al crate original:
- Se eliminan la reproducción y grabación de audio con `cpal` 0.15 (`play_samples`, `play_wav`,
  `record_audio`) para no chocar con `cpal` 0.18 que usa JARVIS para el micrófono y el altavoz.
- `ort` queda fijado a `=2.0.0-rc.12` (el crate se escribió para esa versión).
- Sin binario ni ejemplos.

El modelo Supertonic 3 (ONNX y estilos de voz) no se incluye: se descarga de
https://huggingface.co/Supertone/supertonic-3 con licencia BigScience OpenRAIL-M.
