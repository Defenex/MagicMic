use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use magicmic_core::{AuditionTap, ChainParams, StageId};

use crate::chain::VoiceChain;
use crate::FRAME_SIZE;

/// Loops raw 48 kHz speech live through `VoiceChain`, supporting instant tap
/// switching with a smooth 10 ms (480-sample) equal-power crossfade.
pub struct AuditionPlayer {
    chain: VoiceChain,
    buffer: Arc<Vec<f32>>,
    cursor: usize,
    tap: AuditionTap,
    pending_crossfade_from: Option<AuditionTap>,
    old_tap_buf: [f32; FRAME_SIZE],
    playing: bool,
    looping: bool,
}

impl AuditionPlayer {
    pub fn new(params: ChainParams) -> Self {
        Self {
            chain: VoiceChain::new(params, None),
            buffer: Arc::new(Vec::new()),
            cursor: 0,
            tap: AuditionTap::AfterStage(StageId::Limiter),
            pending_crossfade_from: None,
            old_tap_buf: [0.0; FRAME_SIZE],
            playing: false,
            looping: true,
        }
    }

    pub fn update_params(&mut self, params: ChainParams) {
        self.chain.update_params(params);
    }

    pub fn set_buffer(&mut self, buffer: Arc<Vec<f32>>) {
        self.buffer = buffer;
        self.cursor = 0;
        self.chain.reset();
    }

    pub fn set_tap(&mut self, tap: AuditionTap) {
        if tap != self.tap {
            if self.playing {
                // Queue a 10 ms equal-power crossfade starting from the previous tap.
                // If multiple rapid switches happen before the next frame, preserve the
                // originally heard tap so there is no jump.
                if self.pending_crossfade_from.is_none() {
                    self.pending_crossfade_from = Some(self.tap);
                }
            } else {
                // Avoid crossfading from a stale unheard tap when starting fresh.
                self.pending_crossfade_from = None;
            }
            self.tap = tap;
        }
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    pub fn set_eq_ab_override(&mut self, gains_db: Option<[f32; 5]>) {
        self.chain.set_eq_ab_override(gains_db);
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn progress(&self) -> f32 {
        if self.buffer.is_empty() {
            0.0
        } else {
            (self.cursor as f32 / self.buffer.len() as f32).clamp(0.0, 1.0)
        }
    }

    pub fn next_frame(&mut self, out: &mut [f32; FRAME_SIZE]) {
        if !self.playing || self.buffer.is_empty() {
            out.fill(0.0);
            return;
        }

        let len = self.buffer.len();
        for sample in out.iter_mut() {
            if self.cursor >= len {
                if self.looping {
                    self.cursor = 0;
                } else {
                    *sample = 0.0;
                    self.playing = false;
                    continue;
                }
            }
            *sample = self.buffer[self.cursor];
            self.cursor += 1;
        }

        if let Some(old_tap) = self.pending_crossfade_from.take() {
            self.chain.process_frame_with_dual_tap(
                out,
                self.tap,
                old_tap,
                &mut self.old_tap_buf,
            );
            // Smooth 10 ms (480-sample) equal-power crossfade: cos^2(t) + sin^2(t) == 1.
            let inv_n = 1.0 / FRAME_SIZE as f32;
            for i in 0..FRAME_SIZE {
                let phase = (i as f32 + 0.5) * inv_n * FRAC_PI_2;
                let gain_old = phase.cos();
                let gain_new = phase.sin();
                out[i] = self.old_tap_buf[i] * gain_old + out[i] * gain_new;
            }
        } else {
            self.chain.process_frame_with_tap(out, self.tap);
        }
    }
}
