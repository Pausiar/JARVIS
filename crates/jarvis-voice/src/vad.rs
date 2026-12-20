//! Detección de actividad de voz por energía con umbral adaptativo.

use std::collections::VecDeque;

pub const SAMPLE_RATE: usize = 16_000;
pub const FRAME_MS: usize = 20;
pub const FRAME_SAMPLES: usize = SAMPLE_RATE * FRAME_MS / 1000; // 320

#[derive(Clone, Debug)]
pub struct VadConfig {
    /// RMS mínimo para considerar voz (se eleva si hay ruido de fondo).
    pub min_threshold: f32,
    /// El ruido de fondo se adapta cuando no hay voz.
    pub adaptive: bool,
    pub speech_start_frames: usize,
    pub silence_end_frames: usize,
    pub min_speech_frames: usize,
    pub preroll_frames: usize,
    pub max_segment_frames: usize,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            min_threshold: 0.02,
            adaptive: true,
            speech_start_frames: 3,   // 60 ms
            silence_end_frames: 35,   // 700 ms
            min_speech_frames: 10,    // 200 ms
            preroll_frames: 10,       // 200 ms
            max_segment_frames: 750,  // 15 s
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum VadEvent {
    SpeechStart,
    Segment(Vec<f32>),
}

pub struct Segmenter {
    cfg: VadConfig,
    noise_floor: f32,
    in_speech: bool,
    consecutive_speech: usize,
    speech_frames: usize,
    silence_frames: usize,
    preroll: VecDeque<Vec<f32>>,
    current: Vec<f32>,
    leftover: Vec<f32>,
}

impl Segmenter {
    pub fn new(cfg: VadConfig) -> Self {
        Self {
            cfg,
            noise_floor: 0.004,
            in_speech: false,
            consecutive_speech: 0,
            speech_frames: 0,
            silence_frames: 0,
            preroll: VecDeque::new(),
            current: Vec::new(),
            leftover: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.in_speech = false;
        self.consecutive_speech = 0;
        self.speech_frames = 0;
        self.silence_frames = 0;
        self.preroll.clear();
        self.current.clear();
        self.leftover.clear();
    }

    fn threshold(&self) -> f32 {
        let adaptive = if self.cfg.adaptive {
            self.noise_floor * 3.0
        } else {
            0.0
        };
        self.cfg.min_threshold.max(adaptive).min(0.25)
    }

    /// Alimenta muestras a 16 kHz y devuelve los eventos detectados.
    pub fn feed(&mut self, samples: &[f32]) -> Vec<VadEvent> {
        let mut events = Vec::new();
        let mut data: Vec<f32> = Vec::with_capacity(self.leftover.len() + samples.len());
        data.extend_from_slice(&self.leftover);
        data.extend_from_slice(samples);
        let full = data.len() / FRAME_SAMPLES;
        self.leftover = data[full * FRAME_SAMPLES..].to_vec();

        for f in 0..full {
            let frame = &data[f * FRAME_SAMPLES..(f + 1) * FRAME_SAMPLES];
            let rms = (frame.iter().map(|s| s * s).sum::<f32>() / FRAME_SAMPLES as f32).sqrt();
            let is_speech = rms > self.threshold();

            if !self.in_speech {
                if self.cfg.adaptive && !is_speech {
                    self.noise_floor = (self.noise_floor * 0.96 + rms * 0.04).clamp(0.0005, 0.05);
                }
                self.preroll.push_back(frame.to_vec());
                if self.preroll.len() > self.cfg.preroll_frames {
                    self.preroll.pop_front();
                }
                if is_speech {
                    self.consecutive_speech += 1;
                } else {
                    self.consecutive_speech = 0;
                }
                if self.consecutive_speech >= self.cfg.speech_start_frames {
                    self.in_speech = true;
                    self.current.clear();
                    for pre in self.preroll.drain(..) {
                        self.current.extend_from_slice(&pre);
                    }
                    self.preroll.clear();
                    self.speech_frames = self.consecutive_speech;
                    self.silence_frames = 0;
                    self.consecutive_speech = 0;
                    events.push(VadEvent::SpeechStart);
                }
            } else {
                self.current.extend_from_slice(frame);
                if is_speech {
                    self.speech_frames += 1;
                    self.silence_frames = 0;
                } else {
                    self.silence_frames += 1;
                }
                let total_frames = self.current.len() / FRAME_SAMPLES;
                if self.silence_frames >= self.cfg.silence_end_frames
                    || total_frames >= self.cfg.max_segment_frames
                {
                    let mut segment = std::mem::take(&mut self.current);
                    // Recortar el silencio final (dejando 120 ms de cola) para que
                    // Whisper procese menos audio y responda antes.
                    let keep_tail = 6usize.min(self.silence_frames);
                    let drop_frames = self.silence_frames.saturating_sub(keep_tail);
                    let drop_samples = (drop_frames * FRAME_SAMPLES).min(segment.len());
                    segment.truncate(segment.len() - drop_samples);
                    self.in_speech = false;
                    self.consecutive_speech = 0;
                    if self.speech_frames >= self.cfg.min_speech_frames {
                        events.push(VadEvent::Segment(segment));
                    }
                    self.speech_frames = 0;
                    self.silence_frames = 0;
                }
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize, amp: f32) -> Vec<f32> {
        (0..frames * FRAME_SAMPLES)
            .map(|i| {
                let t = i as f32 / SAMPLE_RATE as f32;
                (2.0 * std::f32::consts::PI * 220.0 * t).sin() * amp
            })
            .collect()
    }

    #[test]
    fn detects_a_single_utterance() {
        let mut seg = Segmenter::new(VadConfig::default());
        let mut events = Vec::new();
        // 0.5 s de silencio, 0.6 s de tono, 0.9 s de silencio
        events.extend(seg.feed(&vec![0.0; 25 * FRAME_SAMPLES]));
        events.extend(seg.feed(&tone(30, 0.2)));
        events.extend(seg.feed(&vec![0.0; 45 * FRAME_SAMPLES]));
        let segments: Vec<&Vec<f32>> = events
            .iter()
            .filter_map(|e| match e {
                VadEvent::Segment(s) => Some(s),
                _ => None,
            })
            .collect();
        assert_eq!(segments.len(), 1);
        let dur = segments[0].len() as f32 / SAMPLE_RATE as f32;
        assert!(dur > 0.6 && dur < 1.4, "duración inesperada: {dur}");
    }

    #[test]
    fn ignores_short_clicks_and_silence() {
        let mut seg = Segmenter::new(VadConfig::default());
        let mut events = Vec::new();
        events.extend(seg.feed(&vec![0.0; 200 * FRAME_SAMPLES]));
        events.extend(seg.feed(&tone(4, 0.3)));
        events.extend(seg.feed(&vec![0.0; 100 * FRAME_SAMPLES]));
        assert!(events.iter().all(|e| !matches!(e, VadEvent::Segment(_))));
    }
}
