//! Planar-f32 summing mixer — the terminal accumulation node of the
//! output path (baseline: "ミキサー: 全入力を out に和算 (planar f32)").

use ruviform_audio_core::AudioBufferViewMut;
use ruviform_rt::RtContext;

use crate::graph::AudioNode;

/// Accumulates a fixed set of `f32` input buffers into `out`.
///
/// Inputs are raw planar planes delivered per block — the sources are
/// owned/prepared by the caller (e.g. rendered upstream of the mixer).
/// RT-safe: pure adds over pre-borrowed slices, no allocation.
///
/// **RT contract:** `pull` is RT-suitable — no allocation, no blocking.
pub struct Mixer {
    /// `(channel-major)` input planes, indexed `input × channel`.
    /// Set per block by the caller before `pull` — borrowed slices only.
    inputs: Vec<Vec<f32>>,
    input_stride: usize,
}

impl Mixer {
    /// Creates a mixer over `n_inputs` sources, each `channels × frames`
    /// planar. Buffers are allocated once here (non-RT call).
    #[must_use]
    pub fn new(n_inputs: usize, channels: usize, frames: usize) -> Self {
        Self {
            inputs: vec![vec![0.0; channels * frames]; n_inputs],
            input_stride: frames,
        }
    }

    /// Mutable access to input plane `i` for the upstream renderer to
    /// fill. Channel offsets always use the frame count passed to
    /// `new`, including when the next output block is shorter.
    /// Non-RT caller-side setup.
    #[must_use]
    pub fn input_mut(&mut self, i: usize) -> Option<&mut [f32]> {
        self.inputs.get_mut(i).map(Vec::as_mut_slice)
    }

    /// Zeroes every input plane (call once per block before rendering).
    pub fn clear_inputs(&mut self) {
        for input in &mut self.inputs {
            input.fill(0.0);
        }
    }
}

impl AudioNode for Mixer {
    /// Adds all input planes into `out` (channel-major, wrapping
    /// `frames × channels` into the buffer's planar view). Mismatched
    /// lengths are truncated to the common range — never panics.
    fn pull(&mut self, out: &mut AudioBufferViewMut<'_, f32>, _ctx: &RtContext) {
        if self.input_stride == 0 || out.frames() == 0 {
            return;
        }
        let channels = out.channels();
        for input in &self.inputs {
            for (ch, src) in input
                .chunks_exact(self.input_stride)
                .take(channels)
                .enumerate()
            {
                if let Some(dst) = out.channel_mut(ch) {
                    for (d, s) in dst.iter_mut().zip(src.iter()) {
                        *d += *s;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{AudioBufferViewMut, AudioNode, Mixer, RtContext};

    #[test]
    fn rt_short_pull_uses_prepared_stride_for_each_input() {
        let mut mixer = Mixer::new(2, 2, 4);
        mixer
            .input_mut(0)
            .unwrap()
            .copy_from_slice(&[1., 2., 3., 4., 10., 20., 30., 40.]);
        mixer
            .input_mut(1)
            .unwrap()
            .copy_from_slice(&[2., 3., 4., 5., 20., 30., 40., 50.]);
        let mut data = [1.0; 6];
        let mut out = AudioBufferViewMut::try_new(&mut data, 3, 2).unwrap();
        let ctx = RtContext::mint();
        assert_no_alloc::assert_no_alloc(|| mixer.pull(&mut out, &ctx));
        assert_eq!(data, [4., 6., 31., 51., 1., 1.]);
    }

    #[test]
    fn long_pull_preserves_each_output_tail() {
        let mut mixer = Mixer::new(1, 2, 2);
        mixer
            .input_mut(0)
            .unwrap()
            .copy_from_slice(&[1., 2., 10., 20.]);
        let mut data = [1.0; 6];
        let mut out = AudioBufferViewMut::try_new(&mut data, 2, 3).unwrap();
        mixer.pull(&mut out, &RtContext::mint());
        assert_eq!(data, [2., 3., 1., 11., 21., 1.]);
    }

    #[test]
    fn empty_input_or_output_is_a_no_op() {
        let mut data = [1.0; 4];
        let mut out = AudioBufferViewMut::try_new(&mut data, 2, 2).unwrap();
        let ctx = RtContext::mint();
        Mixer::new(1, 2, 0).pull(&mut out, &ctx);
        Mixer::new(0, 2, 2).pull(&mut out, &ctx);
        assert_eq!(data, [1.0; 4]);
        let mut empty = AudioBufferViewMut::try_new(&mut [], 2, 0).unwrap();
        Mixer::new(1, 2, 2).pull(&mut empty, &ctx);
    }
}
