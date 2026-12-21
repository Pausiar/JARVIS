//! Voz de J.A.R.V.I.S.: captura de micrófono, detección de voz (VAD),
//! transcripción local con Whisper y síntesis de voz (TTS).

pub mod audio;
pub mod neural;
pub mod tts;
pub mod vad;
pub mod whisper;

pub use audio::{spawn_capture, Resampler};
pub use neural::{
    ensure_neural_model, neural_model_present, normalize_neural_voice, AudioPlayer,
    NeuralEngine, DEFAULT_NEURAL_VOICE, NEURAL_VOICES,
};
pub use tts::{spawn_tts, TtsHandle, TtsSettings};
pub use vad::{Segmenter, VadConfig, VadEvent, FRAME_SAMPLES, SAMPLE_RATE};
pub use whisper::{model_files, model_present, WhisperEngine};
