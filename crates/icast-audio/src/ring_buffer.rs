// SPDX-License-Identifier: GPL-3.0-only
//! Fixed-capacity frame-aligned PCM16 ring buffer with click-free oldest-frame trim.

const MAX_CROSSFADE_SCRATCH_FRAMES: usize = 1024;

/// Frame-aligned interleaved PCM16 circular buffer.
pub struct PcmRingBuffer {
    data: Vec<u8>,
    capacity_frames: usize,
    channels: usize,
    block_align: usize,
    crossfade_scratch: Vec<u8>,
    read_frame: usize,
    write_frame: usize,
    count_frames: usize,
}

impl PcmRingBuffer {
    pub fn new(capacity_frames: usize, channels: usize) -> Self {
        let capacity_frames = capacity_frames.max(1);
        let channels = channels.clamp(1, 8);
        let block_align = channels * 2;
        let scratch_frames = capacity_frames.min(MAX_CROSSFADE_SCRATCH_FRAMES);
        Self {
            data: vec![0u8; capacity_frames * block_align],
            capacity_frames,
            channels,
            block_align,
            crossfade_scratch: vec![0u8; scratch_frames * block_align],
            read_frame: 0,
            write_frame: 0,
            count_frames: 0,
        }
    }

    pub fn capacity_frames(&self) -> usize {
        self.capacity_frames
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn block_align(&self) -> usize {
        self.block_align
    }

    pub fn count_frames(&self) -> usize {
        self.count_frames
    }

    pub fn count_bytes(&self) -> usize {
        self.count_frames * self.block_align
    }

    pub fn free_frames(&self) -> usize {
        self.capacity_frames - self.count_frames
    }

    pub fn clear(&mut self) {
        self.read_frame = 0;
        self.write_frame = 0;
        self.count_frames = 0;
    }

    pub fn write_frames(&mut self, source: &[u8], frame_count: usize) -> usize {
        if frame_count == 0 {
            return 0;
        }
        let available_src = source.len() / self.block_align;
        let writable = frame_count
            .min(available_src)
            .min(self.capacity_frames - self.count_frames);
        if writable == 0 {
            return 0;
        }
        let first = writable.min(self.capacity_frames - self.write_frame);
        let first_bytes = first * self.block_align;
        self.data[self.write_frame * self.block_align
            ..self.write_frame * self.block_align + first_bytes]
            .copy_from_slice(&source[..first_bytes]);
        let second = writable - first;
        if second > 0 {
            let second_bytes = second * self.block_align;
            self.data[..second_bytes].copy_from_slice(&source[first_bytes..first_bytes + second_bytes]);
        }
        self.write_frame = (self.write_frame + writable) % self.capacity_frames;
        self.count_frames += writable;
        writable
    }

    pub fn read_frames(&mut self, destination: &mut [u8], frame_count: usize) -> usize {
        if frame_count == 0 {
            return 0;
        }
        let dest_frames = destination.len() / self.block_align;
        let readable = frame_count.min(dest_frames).min(self.count_frames);
        if readable == 0 {
            return 0;
        }
        copy_ring_frames(
            &self.data,
            self.capacity_frames,
            self.block_align,
            self.read_frame,
            destination,
            readable,
        );
        self.read_frame = (self.read_frame + readable) % self.capacity_frames;
        self.count_frames -= readable;
        readable
    }

    /// Drops the oldest frames and applies a short linear crossfade across the splice
    /// so backlog trim stays click-free. Uses a preallocated scratch buffer only.
    pub fn drop_oldest_frames(&mut self, frame_count: usize, crossfade_frames: usize) -> usize {
        if frame_count == 0 || self.count_frames == 0 {
            return 0;
        }
        let drop = frame_count.min(self.count_frames);
        let remaining = self.count_frames - drop;
        let max_scratch_frames = self.crossfade_scratch.len() / self.block_align;
        let fade = crossfade_frames
            .min(max_scratch_frames)
            .min(drop)
            .min(remaining);
        if fade > 0 {
            let old_start = (self.read_frame + drop - fade) % self.capacity_frames;
            let new_start = (self.read_frame + drop) % self.capacity_frames;
            copy_ring_frames(
                &self.data,
                self.capacity_frames,
                self.block_align,
                old_start,
                &mut self.crossfade_scratch,
                fade,
            );
            for frame in 0..fade {
                let mix = (frame + 1) as f32 / (fade + 1) as f32;
                let old_weight = 1.0 - mix;
                let ring_pos = ((new_start + frame) % self.capacity_frames) * self.block_align;
                let old_pos = frame * self.block_align;
                for ch in 0..self.channels {
                    let r = ring_pos + ch * 2;
                    let o = old_pos + ch * 2;
                    let old_sample =
                        i16::from_le_bytes([self.crossfade_scratch[o], self.crossfade_scratch[o + 1]]);
                    let new_sample = i16::from_le_bytes([self.data[r], self.data[r + 1]]);
                    let blended = (old_sample as f32 * old_weight + new_sample as f32 * mix).round()
                        as i32;
                    let sample = blended.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                    let bytes = sample.to_le_bytes();
                    self.data[r] = bytes[0];
                    self.data[r + 1] = bytes[1];
                }
            }
        }
        self.read_frame = (self.read_frame + drop) % self.capacity_frames;
        self.count_frames -= drop;
        drop
    }

}

fn copy_ring_frames(
    data: &[u8],
    capacity_frames: usize,
    block_align: usize,
    start_frame: usize,
    destination: &mut [u8],
    frame_count: usize,
) {
    let first = frame_count.min(capacity_frames - start_frame);
    let first_bytes = first * block_align;
    destination[..first_bytes]
        .copy_from_slice(&data[start_frame * block_align..start_frame * block_align + first_bytes]);
    let second = frame_count - first;
    if second > 0 {
        let second_bytes = second * block_align;
        destination[first_bytes..first_bytes + second_bytes].copy_from_slice(&data[..second_bytes]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill_stereo(frames: usize, sample: i16) -> Vec<u8> {
        let mut pcm = vec![0u8; frames * 4];
        let bytes = sample.to_le_bytes();
        for i in 0..frames {
            for c in 0..2 {
                let off = i * 4 + c * 2;
                pcm[off] = bytes[0];
                pcm[off + 1] = bytes[1];
            }
        }
        pcm
    }

    fn sample_at(buf: &[u8], frame: usize) -> i16 {
        let off = frame * 4;
        i16::from_le_bytes([buf[off], buf[off + 1]])
    }

    #[test]
    fn ring_buffer_wrap_and_crossfade() {
        let mut ring = PcmRingBuffer::new(100, 2);
        let a = fill_stereo(60, 10000);
        let b = fill_stereo(60, -10000);
        assert_eq!(ring.write_frames(&a, 60), 60);
        let mut sink = vec![0u8; 40 * 4];
        assert_eq!(ring.read_frames(&mut sink, 40), 40);
        assert_eq!(ring.write_frames(&b, 60), 60);
        assert_eq!(ring.count_frames(), 80);

        let dropped = ring.drop_oldest_frames(20, 10);
        assert_eq!(dropped, 20);
        assert_eq!(ring.count_frames(), 60);
        let mut out = vec![0u8; 60 * 4];
        assert_eq!(ring.read_frames(&mut out, 60), 60);

        let first = sample_at(&out, 0);
        let mid = sample_at(&out, 5);
        let steady = sample_at(&out, 15);
        assert!(first > 5000, "crossfade start not smooth: {first}");
        assert!(
            mid < first && mid > steady,
            "crossfade not monotonic: {mid}"
        );
        assert_eq!(steady, -10000, "post-fade sample mismatch: {steady}");
    }

    #[test]
    fn ring_buffer_clear_and_partial_write() {
        let mut ring = PcmRingBuffer::new(8, 2);
        let pcm = fill_stereo(8, 1234);
        assert_eq!(ring.write_frames(&pcm, 8), 8);
        assert_eq!(ring.free_frames(), 0);
        assert_eq!(ring.write_frames(&pcm, 1), 0);
        ring.clear();
        assert_eq!(ring.count_frames(), 0);
        assert_eq!(ring.write_frames(&pcm, 3), 3);
        assert_eq!(ring.count_bytes(), 12);
    }
}
