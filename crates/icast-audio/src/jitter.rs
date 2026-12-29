// SPDX-License-Identifier: GPL-3.0-only
//! Dual-mode PCM jitter controller (USB low-latency vs AirPlay network jitter).

use std::fmt;
use std::sync::Mutex;

use crate::ring_buffer::PcmRingBuffer;

const WIRELESS_BASE_STARTUP_MS: f64 = 100.0;
const WIRELESS_MAX_STARTUP_MS: f64 = 125.0;
const WIRELESS_BOOST_MS: f64 = 20.0;
const WIRELESS_BOOST_DURATION_MS: f64 = 2000.0;
const WIRELESS_BASE_HIGH_WATER_MS: f64 = 175.0;
const WIRELESS_BASE_TRIM_TARGET_MS: f64 = 115.0;
const WIRELESS_PAUSE_TIMEOUT_MS: f64 = 80.0;
const WIRELESS_CROSSFADE_MS: f64 = 5.0;
const WIRED_CROSSFADE_MS: f64 = 3.0;
const WIRED_MIN_HIGH_WATER_MS: f64 = 30.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioBufferingMode {
    LowLatency = 0,
    NetworkJitter = 1,
}

impl fmt::Display for AudioBufferingMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LowLatency => write!(f, "LowLatency"),
            Self::NetworkJitter => write!(f, "NetworkJitter"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioPlaybackState {
    Idle = 0,
    Priming = 1,
    Playing = 2,
    Paused = 3,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AudioReadResult {
    pub valid_bytes: usize,
    pub reset_gain: bool,
    pub fault_underflow: bool,
    pub pause_hold: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct JitterMetrics {
    pub startup_prebuffer_ms: f64,
    pub high_water_ms: f64,
    pub trim_target_ms: f64,
    pub packet_ms_max: f64,
    pub engine_buffer_ms: f64,
    pub maximum_queue_ms: f64,
    pub queue_catchups: u64,
    pub trim_dropped_frames: u64,
    pub full_clears: u64,
    pub pause_holds: u64,
    pub sequence_gaps: u64,
    pub read_underflows: u64,
    pub buffered_ms: f64,
    pub state: AudioPlaybackState,
}

struct Inner {
    endpoint_ms: f64,
    last_enqueue_ms: f64,
    boost_until_ms: f64,
    packet_history: [usize; 16],
    packet_history_index: usize,
    max_packet_frames: usize,
    recent_fault_times: [f64; 3],
    recent_fault_count: usize,
    state: AudioPlaybackState,
    pending_gain_reset: bool,
    pending_gap_fade: bool,
    trim_count: u64,
    trimmed_frames: u64,
    clear_count: u64,
    fault_underflows: u64,
    pause_holds: u64,
    sequence_gaps: u64,
    max_queue_ms: f64,
    observed_endpoint_ms: f64,
    observed_packet_ms_max: f64,
    ring: PcmRingBuffer,
}

/// Virtual-clock jitter controller. All time-dependent decisions take `now_ms`.
pub struct PcmJitterController {
    mode: AudioBufferingMode,
    sample_rate: u32,
    channels: usize,
    block_align: usize,
    inner: Mutex<Inner>,
}

impl PcmJitterController {
    pub fn new(
        sample_rate: u32,
        channels: usize,
        mode: AudioBufferingMode,
        initial_endpoint_ms: f64,
    ) -> Self {
        let sample_rate = sample_rate.clamp(8000, 192000);
        let channels = channels.clamp(1, 8);
        let floor_endpoint = if mode == AudioBufferingMode::NetworkJitter {
            25.0
        } else {
            10.0
        };
        let endpoint_ms = if initial_endpoint_ms > 0.0 {
            initial_endpoint_ms.max(floor_endpoint).min(80.0)
        } else {
            floor_endpoint
        };
        let capacity_ms = if mode == AudioBufferingMode::NetworkJitter {
            500.0
        } else {
            250.0
        };
        let capacity_frames = ms_to_frames(sample_rate, capacity_ms);
        let state = if mode == AudioBufferingMode::NetworkJitter {
            AudioPlaybackState::Priming
        } else {
            AudioPlaybackState::Idle
        };
        Self {
            mode,
            sample_rate,
            channels,
            block_align: channels * 2,
            inner: Mutex::new(Inner {
                endpoint_ms,
                last_enqueue_ms: -1.0,
                boost_until_ms: -1.0,
                packet_history: [0; 16],
                packet_history_index: 0,
                max_packet_frames: 0,
                recent_fault_times: [0.0; 3],
                recent_fault_count: 0,
                state,
                pending_gain_reset: true,
                pending_gap_fade: false,
                trim_count: 0,
                trimmed_frames: 0,
                clear_count: 0,
                fault_underflows: 0,
                pause_holds: 0,
                sequence_gaps: 0,
                max_queue_ms: 0.0,
                observed_endpoint_ms: 0.0,
                observed_packet_ms_max: 0.0,
                ring: PcmRingBuffer::new(capacity_frames, channels),
            }),
        }
    }

    pub fn mode(&self) -> AudioBufferingMode {
        self.mode
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn block_align(&self) -> usize {
        self.block_align
    }

    pub fn state(&self) -> AudioPlaybackState {
        self.lock().state
    }

    pub fn buffered_frames(&self) -> usize {
        self.lock().ring.count_frames()
    }

    pub fn buffered_bytes(&self) -> usize {
        self.lock().ring.count_bytes()
    }

    pub fn buffered_ms(&self) -> f64 {
        let inner = self.lock();
        frames_to_ms(self.sample_rate, inner.ring.count_frames())
    }

    pub fn trim_count(&self) -> u64 {
        self.lock().trim_count
    }

    pub fn trimmed_frames(&self) -> u64 {
        self.lock().trimmed_frames
    }

    pub fn clear_count(&self) -> u64 {
        self.lock().clear_count
    }

    pub fn fault_underflows(&self) -> u64 {
        self.lock().fault_underflows
    }

    pub fn pause_holds(&self) -> u64 {
        self.lock().pause_holds
    }

    pub fn sequence_gaps(&self) -> u64 {
        self.lock().sequence_gaps
    }

    pub fn maximum_queue_ms(&self) -> f64 {
        self.lock().max_queue_ms
    }

    pub fn endpoint_buffer_ms(&self) -> f64 {
        self.lock().observed_endpoint_ms
    }

    pub fn packet_ms_max(&self) -> f64 {
        self.lock().observed_packet_ms_max
    }

    pub fn startup_target_ms(&self, now_ms: f64) -> f64 {
        let inner = self.lock();
        self.compute_startup_ms(&inner, now_ms)
    }

    pub fn high_water_ms(&self, now_ms: f64) -> f64 {
        let inner = self.lock();
        self.compute_high_water_ms(&inner, now_ms)
    }

    pub fn trim_target_ms(&self, now_ms: f64) -> f64 {
        let inner = self.lock();
        self.compute_trim_target_ms(&inner, now_ms)
    }

    pub fn ready_to_play(&self, now_ms: f64) -> bool {
        let inner = self.lock();
        if self.mode == AudioBufferingMode::LowLatency {
            inner.ring.count_frames() > 0
        } else {
            inner.ring.count_frames() >= self.ms_to_frames(self.compute_startup_ms(&inner, now_ms))
        }
    }

    pub fn metrics(&self, now_ms: f64) -> JitterMetrics {
        let inner = self.lock();
        JitterMetrics {
            startup_prebuffer_ms: self.compute_startup_ms(&inner, now_ms),
            high_water_ms: self.compute_high_water_ms(&inner, now_ms),
            trim_target_ms: self.compute_trim_target_ms(&inner, now_ms),
            packet_ms_max: inner.observed_packet_ms_max,
            engine_buffer_ms: inner.observed_endpoint_ms,
            maximum_queue_ms: inner.max_queue_ms,
            queue_catchups: inner.trim_count,
            trim_dropped_frames: inner.trimmed_frames,
            full_clears: inner.clear_count,
            pause_holds: inner.pause_holds,
            sequence_gaps: inner.sequence_gaps,
            read_underflows: inner.fault_underflows,
            buffered_ms: frames_to_ms(self.sample_rate, inner.ring.count_frames()),
            state: inner.state,
        }
    }

    pub fn notify_sequence_gap(&self) {
        let mut inner = self.lock();
        inner.sequence_gaps += 1;
        inner.pending_gap_fade = true;
    }

    pub fn set_endpoint_buffer_ms(&self, endpoint_ms: f64) {
        let mut inner = self.lock();
        let floor_endpoint = if self.mode == AudioBufferingMode::NetworkJitter {
            25.0
        } else {
            10.0
        };
        inner.endpoint_ms = if endpoint_ms > 0.0 {
            endpoint_ms.max(floor_endpoint).min(80.0)
        } else {
            floor_endpoint
        };
    }

    pub fn reset_for_device_switch(&self, new_endpoint_ms: f64) {
        let mut inner = self.lock();
        inner.ring.clear();
        inner.clear_count += 1;
        let floor_endpoint = if self.mode == AudioBufferingMode::NetworkJitter {
            25.0
        } else {
            10.0
        };
        inner.endpoint_ms = if new_endpoint_ms > 0.0 {
            new_endpoint_ms.max(floor_endpoint).min(80.0)
        } else {
            floor_endpoint
        };
        inner.state = if self.mode == AudioBufferingMode::NetworkJitter {
            AudioPlaybackState::Priming
        } else {
            AudioPlaybackState::Idle
        };
        inner.pending_gain_reset = true;
        inner.pending_gap_fade = false;
        inner.recent_fault_count = 0;
        inner.boost_until_ms = -1.0;
    }

    pub fn enqueue(&self, pcm: &[u8], now_ms: f64) {
        if pcm.is_empty() || pcm.len() % self.block_align != 0 {
            return;
        }
        let mut incoming_frames = pcm.len() / self.block_align;
        let mut offset = 0usize;
        let mut inner = self.lock();
        inner.last_enqueue_ms = now_ms;
        if inner.state == AudioPlaybackState::Paused {
            inner.state = AudioPlaybackState::Priming;
            inner.pending_gain_reset = true;
        } else if inner.state == AudioPlaybackState::Idle
            && self.mode == AudioBufferingMode::LowLatency
        {
            inner.state = AudioPlaybackState::Playing;
        }

        let history_index = inner.packet_history_index;
        inner.packet_history[history_index] = incoming_frames;
        inner.packet_history_index = (history_index + 1) % inner.packet_history.len();
        inner.max_packet_frames = inner.packet_history.iter().copied().max().unwrap_or(0);
        let pkt_ms = frames_to_ms(self.sample_rate, inner.max_packet_frames);
        if pkt_ms > inner.observed_packet_ms_max {
            inner.observed_packet_ms_max = pkt_ms;
        }

        if incoming_frames > inner.ring.capacity_frames() {
            let skip = incoming_frames - inner.ring.capacity_frames();
            offset += skip * self.block_align;
            incoming_frames = inner.ring.capacity_frames();
            inner.trimmed_frames += skip as u64;
            inner.trim_count += 1;
        }

        let high_water_frames = inner.ring.capacity_frames().min(
            incoming_frames.max(self.ms_to_frames(self.compute_high_water_ms(&inner, now_ms))),
        );
        let trim_target_frames = high_water_frames.min(
            incoming_frames.max(self.ms_to_frames(self.compute_trim_target_ms(&inner, now_ms))),
        );
        let fade_frames = self.ms_to_frames(if self.mode == AudioBufferingMode::NetworkJitter {
            WIRELESS_CROSSFADE_MS
        } else {
            WIRED_CROSSFADE_MS
        });

        if inner.ring.count_frames() + incoming_frames > high_water_frames {
            let allowed_existing = trim_target_frames.saturating_sub(incoming_frames);
            let to_drop = inner.ring.count_frames().saturating_sub(allowed_existing);
            if to_drop > 0 {
                let dropped = inner.ring.drop_oldest_frames(to_drop, fade_frames);
                if dropped > 0 {
                    inner.trim_count += 1;
                    inner.trimmed_frames += dropped as u64;
                }
            }
        }

        if inner.ring.free_frames() < incoming_frames {
            let extra_drop = incoming_frames - inner.ring.free_frames();
            let dropped = inner.ring.drop_oldest_frames(extra_drop, fade_frames);
            if dropped > 0 {
                inner.trim_count += 1;
                inner.trimmed_frames += dropped as u64;
            }
        }

        if inner.pending_gap_fade && inner.ring.count_frames() > 0 {
            let drop = 1.min(inner.ring.count_frames());
            let fade = fade_frames.min(inner.ring.count_frames());
            inner.ring.drop_oldest_frames(drop, fade);
            inner.pending_gap_fade = false;
        }

        inner
            .ring
            .write_frames(&pcm[offset..offset + incoming_frames * self.block_align], incoming_frames);
        let depth_ms = frames_to_ms(self.sample_rate, inner.ring.count_frames());
        if depth_ms > inner.max_queue_ms {
            inner.max_queue_ms = depth_ms;
        }
    }

    pub fn read(&self, destination: &mut [u8], now_ms: f64) -> AudioReadResult {
        let mut result = AudioReadResult::default();
        if destination.is_empty() || destination.len() % self.block_align != 0 {
            return result;
        }
        let requested_frames = destination.len() / self.block_align;
        let mut inner = self.lock();
        let request_ms = frames_to_ms(self.sample_rate, requested_frames);
        if request_ms > inner.observed_endpoint_ms {
            inner.observed_endpoint_ms = request_ms;
        }
        let clamped_request_ms = request_ms.min(80.0);
        if clamped_request_ms > inner.endpoint_ms {
            inner.endpoint_ms = clamped_request_ms;
        }

        if self.mode == AudioBufferingMode::NetworkJitter {
            if inner.state == AudioPlaybackState::Paused || inner.state == AudioPlaybackState::Idle {
                destination.fill(0);
                result.valid_bytes = 0;
                return result;
            }
            if inner.state == AudioPlaybackState::Priming {
                let startup_frames = self.ms_to_frames(self.compute_startup_ms(&inner, now_ms));
                if inner.ring.count_frames() < startup_frames {
                    destination.fill(0);
                    result.valid_bytes = 0;
                    return result;
                }
                inner.state = AudioPlaybackState::Playing;
                inner.pending_gain_reset = true;
            }
        } else if inner.state == AudioPlaybackState::Idle && inner.ring.count_frames() > 0 {
            inner.state = AudioPlaybackState::Playing;
        }

        let available_frames = inner.ring.count_frames();
        if available_frames >= requested_frames {
            let read = inner.ring.read_frames(destination, requested_frames);
            result.valid_bytes = read * self.block_align;
            result.reset_gain = inner.pending_gain_reset;
            inner.pending_gain_reset = false;
            return result;
        }

        let partial_frames = if available_frames > 0 {
            inner.ring.read_frames(destination, available_frames)
        } else {
            0
        };
        let valid_bytes = partial_frames * self.block_align;
        if valid_bytes < destination.len() {
            destination[valid_bytes..].fill(0);
        }
        result.valid_bytes = valid_bytes;
        result.reset_gain = inner.pending_gain_reset;
        inner.pending_gain_reset = false;

        if self.mode == AudioBufferingMode::NetworkJitter {
            let producer_silent = inner.last_enqueue_ms >= 0.0
                && (now_ms - inner.last_enqueue_ms) >= WIRELESS_PAUSE_TIMEOUT_MS;
            if producer_silent {
                inner.state = AudioPlaybackState::Paused;
                inner.pause_holds += 1;
                result.pause_hold = true;
                inner.recent_fault_count = 0;
            } else {
                inner.fault_underflows += 1;
                result.fault_underflow = true;
                self.record_fault_and_adapt(&mut inner, now_ms);
            }
        } else {
            inner.fault_underflows += 1;
            result.fault_underflow = true;
        }
        result
    }

    fn record_fault_and_adapt(&self, inner: &mut Inner, now_ms: f64) {
        if inner.recent_fault_count < inner.recent_fault_times.len() {
            inner.recent_fault_times[inner.recent_fault_count] = now_ms;
            inner.recent_fault_count += 1;
        } else {
            inner.recent_fault_times[0] = inner.recent_fault_times[1];
            inner.recent_fault_times[1] = inner.recent_fault_times[2];
            inner.recent_fault_times[2] = now_ms;
        }
        if inner.recent_fault_count == 3
            && (inner.recent_fault_times[2] - inner.recent_fault_times[0]) <= 200.0
        {
            inner.boost_until_ms = now_ms + WIRELESS_BOOST_DURATION_MS;
            inner.state = AudioPlaybackState::Priming;
            inner.pending_gain_reset = true;
            inner.recent_fault_count = 0;
        }
    }

    fn compute_startup_ms(&self, inner: &Inner, now_ms: f64) -> f64 {
        if self.mode == AudioBufferingMode::LowLatency {
            return 0.0;
        }
        let packet_ms = frames_to_ms(self.sample_rate, inner.max_packet_frames);
        let dynamic_floor = packet_ms + 2.0 * inner.endpoint_ms;
        let base_startup = WIRELESS_MAX_STARTUP_MS
            .min(WIRELESS_BASE_STARTUP_MS.max(dynamic_floor));
        if inner.boost_until_ms > now_ms {
            (WIRELESS_MAX_STARTUP_MS + WIRELESS_BOOST_MS).min(base_startup + WIRELESS_BOOST_MS)
        } else {
            base_startup
        }
    }

    fn compute_high_water_ms(&self, inner: &Inner, now_ms: f64) -> f64 {
        let packet_ms = frames_to_ms(self.sample_rate, inner.max_packet_frames);
        if self.mode == AudioBufferingMode::LowLatency {
            return WIRED_MIN_HIGH_WATER_MS.max(2.0 * packet_ms);
        }
        let startup_ms = self.compute_startup_ms(inner, now_ms);
        WIRELESS_BASE_HIGH_WATER_MS.max(startup_ms + 45.0f64.max(2.0 * packet_ms + inner.endpoint_ms))
    }

    fn compute_trim_target_ms(&self, inner: &Inner, now_ms: f64) -> f64 {
        if self.mode == AudioBufferingMode::LowLatency {
            return self.compute_high_water_ms(inner, now_ms);
        }
        let startup_ms = self.compute_startup_ms(inner, now_ms);
        let high_water_ms = self.compute_high_water_ms(inner, now_ms);
        let packet_ms = frames_to_ms(self.sample_rate, inner.max_packet_frames);
        let target = WIRELESS_BASE_TRIM_TARGET_MS.max(startup_ms + 15.0);
        let max_safe = startup_ms.max(high_water_ms - 2.0 * packet_ms);
        target.min(max_safe)
    }

    fn ms_to_frames(&self, ms: f64) -> usize {
        ms_to_frames(self.sample_rate, ms)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn ms_to_frames(sample_rate: u32, ms: f64) -> usize {
    ((sample_rate as f64 * ms / 1000.0).ceil() as usize).max(1)
}

fn frames_to_ms(sample_rate: u32, frames: usize) -> f64 {
    frames as f64 * 1000.0 / sample_rate as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_tone_packet(frames: usize, channels: usize, sample_rate: u32, start_frame: i64) -> Vec<u8> {
        let mut pcm = vec![0u8; frames * channels * 2];
        let mut pos = 0usize;
        for f in 0..frames {
            let t = (start_frame + f as i64) as f64 / sample_rate as f64;
            let s = (f64::sin(2.0 * std::f64::consts::PI * 440.0 * t) * 16000.0).round() as i16;
            let bytes = s.to_le_bytes();
            for _ in 0..channels {
                pcm[pos] = bytes[0];
                pcm[pos + 1] = bytes[1];
                pos += 2;
            }
        }
        pcm
    }

    #[test]
    fn legacy_policy_reproduces_stutter() {
        const RATE: u32 = 44100;
        const CHANNELS: usize = 2;
        const BLOCK_ALIGN: usize = CHANNELS * 2;
        const PACKET_FRAMES: usize = 480;
        const PACKET_BYTES: usize = PACKET_FRAMES * BLOCK_ALIGN;
        const CONSUMER_FRAMES: usize = 1036;
        let packet_interval_ms = PACKET_FRAMES as f64 * 1000.0 / RATE as f64;
        let consumer_interval_ms = CONSUMER_FRAMES as f64 * 1000.0 / RATE as f64;
        let legacy_limit_bytes =
            (PACKET_BYTES * 2).max((RATE as usize) * CHANNELS * 2 * 30 / 1000);

        let mut buffered_bytes = 0usize;
        let mut legacy_clears = 0usize;
        let mut legacy_underflows = 0usize;
        let jitter_table = [0.0, 4.0, 12.0, 20.0, 32.0, 8.0, 0.0, 15.0, 28.0, 38.0, 10.0, 0.0, 6.0, 18.0, 25.0, 4.0];
        let mut arrivals = Vec::with_capacity(655);
        for i in 0..655 {
            let mut t = i as f64 * packet_interval_ms + jitter_table[i % jitter_table.len()];
            if i > 0 && t < arrivals[i - 1] {
                t = arrivals[i - 1] + 0.1;
            }
            arrivals.push(t);
        }

        let mut p = 0usize;
        let mut next_read = arrivals[0] + 0.5;
        let end_time = arrivals[arrivals.len() - 1] + 50.0;
        while p < arrivals.len() || next_read <= end_time {
            if p < arrivals.len() && arrivals[p] <= next_read {
                if buffered_bytes + PACKET_BYTES > legacy_limit_bytes {
                    legacy_clears += 1;
                    buffered_bytes = 0;
                }
                buffered_bytes += PACKET_BYTES;
                p += 1;
            } else {
                let req_bytes = CONSUMER_FRAMES * BLOCK_ALIGN;
                if buffered_bytes < req_bytes {
                    legacy_underflows += 1;
                    buffered_bytes = 0;
                } else {
                    buffered_bytes -= req_bytes;
                }
                next_read += consumer_interval_ms;
            }
        }
        assert!(
            legacy_clears >= 20 && legacy_underflows >= 50,
            "legacy 30ms/clear policy should stutter, clears={legacy_clears} underflows={legacy_underflows}"
        );
    }

    #[test]
    fn wireless_jitter_burst_and_hub_blocking() {
        const RATE: u32 = 44100;
        const CHANNELS: usize = 2;
        const PACKET_FRAMES: usize = 480;
        const CONSUMER_FRAMES: usize = 1036;
        let packet_interval_ms = PACKET_FRAMES as f64 * 1000.0 / RATE as f64;
        let consumer_interval_ms = CONSUMER_FRAMES as f64 * 1000.0 / RATE as f64;
        let duration_ms = 30000.0;
        let total_packets = (duration_ms / packet_interval_ms) as usize;
        let jitter_table = [0.0, 8.0, 17.0, 25.0, 40.0, 12.0, 4.0, 22.0, 34.0, 15.0, 0.0, 10.0, 28.0, 36.0, 18.0, 6.0];
        let mut arrivals = Vec::with_capacity(total_packets);
        for i in 0..total_packets {
            let nominal = i as f64 * packet_interval_ms;
            let mut burst_offset = 0.0;
            let phase_in_burst = nominal % 1500.0;
            if i > 20 && phase_in_burst >= 0.0 && phase_in_burst < 70.0 {
                let stall_end = nominal - phase_in_burst + 70.0;
                let frac = phase_in_burst / 70.0;
                burst_offset = (stall_end + frac * 2.0) - nominal;
            }
            let video_phase = nominal % 16.6667;
            let hub_block = if video_phase < 6.0 {
                6.0 + (i % 7) as f64
            } else {
                0.0
            };
            let mut arrival =
                nominal + burst_offset.max(jitter_table[i % jitter_table.len()] + hub_block * 0.5);
            if i > 0 && arrival < arrivals[i - 1] {
                arrival = arrivals[i - 1] + 0.05;
            }
            arrivals.push(arrival);
        }

        let ctrl = PcmJitterController::new(RATE, CHANNELS, AudioBufferingMode::NetworkJitter, 23.49);
        let mut read_buf = vec![0u8; CONSUMER_FRAMES * CHANNELS * 2];
        let mut first_audio_ms = -1.0;
        let mut p = 0usize;
        let mut next_read = consumer_interval_ms;
        let end_time = arrivals[arrivals.len() - 1] - 100.0;

        while p < arrivals.len() && next_read <= end_time {
            if arrivals[p] <= next_read {
                let pkt = make_tone_packet(PACKET_FRAMES, CHANNELS, RATE, (p * PACKET_FRAMES) as i64);
                ctrl.enqueue(&pkt, arrivals[p]);
                p += 1;
            } else {
                let res = ctrl.read(&mut read_buf, next_read);
                if first_audio_ms < 0.0 && res.valid_bytes > 0 {
                    first_audio_ms = next_read;
                }
                next_read += consumer_interval_ms;
            }
        }

        let packet_ms = PACKET_FRAMES as f64 * 1000.0 / RATE as f64;
        assert_eq!(ctrl.fault_underflows(), 0);
        assert_eq!(ctrl.clear_count(), 0);
        assert!(ctrl.maximum_queue_ms() <= ctrl.high_water_ms(end_time) + packet_ms + 1.0);
        assert!(first_audio_ms > 0.0 && first_audio_ms <= 160.0);
    }

    #[test]
    fn wireless_three_packet_burst_no_clear() {
        let ctrl = PcmJitterController::new(44100, 2, AudioBufferingMode::NetworkJitter, 23.49);
        for i in 0..10 {
            let pkt = make_tone_packet(480, 2, 44100, i * 480);
            ctrl.enqueue(&pkt, i as f64 * 10.884);
        }
        for i in 10..13 {
            let pkt = make_tone_packet(480, 2, 44100, i * 480);
            ctrl.enqueue(&pkt, 110.0 + (i - 10) as f64 * 0.1);
        }
        assert_eq!(ctrl.clear_count(), 0);
        assert!(ctrl.buffered_ms() >= 100.0);
    }

    #[test]
    fn wireless_pause_and_resume() {
        const RATE: u32 = 44100;
        const CHANNELS: usize = 2;
        const PACKET_FRAMES: usize = 480;
        const CONSUMER_FRAMES: usize = 1036;
        let packet_interval_ms = PACKET_FRAMES as f64 * 1000.0 / RATE as f64;
        let consumer_interval_ms = CONSUMER_FRAMES as f64 * 1000.0 / RATE as f64;
        let ctrl = PcmJitterController::new(RATE, CHANNELS, AudioBufferingMode::NetworkJitter, 23.49);
        let mut read_buf = vec![0u8; CONSUMER_FRAMES * CHANNELS * 2];

        let mut arrivals = Vec::new();
        for i in 0..1200 {
            let t = i as f64 * packet_interval_ms;
            if t >= 8000.0 && t < 8400.0 {
                continue;
            }
            arrivals.push(t);
        }

        let mut p = 0usize;
        let mut next_read = consumer_interval_ms;
        let end_time = arrivals[arrivals.len() - 1] - 100.0;
        let mut saw_paused = false;
        let mut saw_reprime_after_pause = false;
        let mut pre_resume_depth_ms = 0.0f64;

        while p < arrivals.len() && next_read <= end_time {
            if arrivals[p] <= next_read {
                let pkt = make_tone_packet(PACKET_FRAMES, CHANNELS, RATE, (p * PACKET_FRAMES) as i64);
                ctrl.enqueue(&pkt, arrivals[p]);
                if saw_paused && !saw_reprime_after_pause && ctrl.state() == AudioPlaybackState::Priming
                {
                    pre_resume_depth_ms = pre_resume_depth_ms.max(ctrl.buffered_ms());
                }
                p += 1;
            } else {
                let res = ctrl.read(&mut read_buf, next_read);
                if ctrl.state() == AudioPlaybackState::Paused {
                    saw_paused = true;
                }
                if saw_paused && !saw_reprime_after_pause && res.valid_bytes > 0 && next_read > 8400.0
                {
                    saw_reprime_after_pause = true;
                }
                next_read += consumer_interval_ms;
            }
        }

        assert!(saw_paused && ctrl.pause_holds() >= 1);
        assert!(saw_reprime_after_pause && pre_resume_depth_ms >= 95.0);
        assert_eq!(ctrl.fault_underflows(), 0);
        assert_eq!(ctrl.clear_count(), 0);
    }

    #[test]
    fn wireless_late_audio_start() {
        const RATE: u32 = 44100;
        const CONSUMER_FRAMES: usize = 1036;
        let packet_interval_ms = 480.0 * 1000.0 / RATE as f64;
        let consumer_interval_ms = CONSUMER_FRAMES as f64 * 1000.0 / RATE as f64;
        let ctrl = PcmJitterController::new(RATE, 2, AudioBufferingMode::NetworkJitter, 23.49);
        let mut read_buf = vec![0u8; CONSUMER_FRAMES * 4];
        let mut first_audio_ms = -1.0;
        let mut next_read = consumer_interval_ms;
        let mut p = 0usize;
        let first_packet_ms = 2000.0;
        while next_read <= 4000.0 {
            let next_pkt = first_packet_ms + p as f64 * packet_interval_ms;
            if next_pkt <= next_read {
                let pkt = make_tone_packet(480, 2, RATE, (p * 480) as i64);
                ctrl.enqueue(&pkt, next_pkt);
                p += 1;
            } else {
                let res = ctrl.read(&mut read_buf, next_read);
                if first_audio_ms < 0.0 && res.valid_bytes > 0 {
                    first_audio_ms = next_read;
                }
                next_read += consumer_interval_ms;
            }
        }
        assert!(first_audio_ms >= 2095.0 && first_audio_ms <= 2140.0);
        assert_eq!(ctrl.fault_underflows(), 0);
    }

    fn wireless_clock_drift(drift_ratio: f64) {
        const RATE: u32 = 44100;
        const PACKET_FRAMES: usize = 480;
        const CONSUMER_FRAMES: usize = 1036;
        let producer_interval_ms = (PACKET_FRAMES as f64 * 1000.0 / RATE as f64) * (1.0 + drift_ratio);
        let consumer_interval_ms = CONSUMER_FRAMES as f64 * 1000.0 / RATE as f64;
        let ctrl = PcmJitterController::new(RATE, 2, AudioBufferingMode::NetworkJitter, 23.49);
        let mut read_buf = vec![0u8; CONSUMER_FRAMES * 4];
        let mut next_pkt = 0.0;
        let mut next_read = consumer_interval_ms;
        let mut packet_index = 0i64;
        let end_time = 120000.0;
        while next_read <= end_time {
            if next_pkt <= next_read {
                let pkt = make_tone_packet(PACKET_FRAMES, 2, RATE, packet_index * PACKET_FRAMES as i64);
                ctrl.enqueue(&pkt, next_pkt);
                packet_index += 1;
                next_pkt = packet_index as f64 * producer_interval_ms;
            } else {
                ctrl.read(&mut read_buf, next_read);
                next_read += consumer_interval_ms;
            }
        }
        assert_eq!(ctrl.fault_underflows(), 0);
        assert_eq!(ctrl.clear_count(), 0);
    }

    #[test]
    fn clock_drift_plus_80ppm() {
        wireless_clock_drift(80e-6);
    }

    #[test]
    fn clock_drift_minus_80ppm() {
        wireless_clock_drift(-80e-6);
    }

    #[test]
    fn wireless_sequence_gap_no_clear() {
        let ctrl = PcmJitterController::new(44100, 2, AudioBufferingMode::NetworkJitter, 23.49);
        for i in 0..12 {
            let pkt = make_tone_packet(480, 2, 44100, i * 480);
            ctrl.enqueue(&pkt, i as f64 * 10.884);
        }
        let before_frames = ctrl.buffered_frames();
        ctrl.notify_sequence_gap();
        let after = make_tone_packet(480, 2, 44100, 14 * 480);
        ctrl.enqueue(&after, 14.0 * 10.884);
        assert_eq!(ctrl.clear_count(), 0);
        assert_eq!(ctrl.sequence_gaps(), 1);
        assert!(ctrl.buffered_frames() >= before_frames);
    }

    #[test]
    fn wireless_backlog_trim_retains_target() {
        const RATE: u32 = 44100;
        const PACKET_FRAMES: usize = 480;
        const CONSUMER_FRAMES: usize = 1036;
        let packet_ms = PACKET_FRAMES as f64 * 1000.0 / RATE as f64;
        let ctrl = PcmJitterController::new(RATE, 2, AudioBufferingMode::NetworkJitter, 23.49);
        let mut read_buf = vec![0u8; CONSUMER_FRAMES * 4];
        for i in 0..11 {
            let pkt = make_tone_packet(PACKET_FRAMES, 2, RATE, (i * PACKET_FRAMES) as i64);
            ctrl.enqueue(&pkt, i as f64 * packet_ms);
        }
        let r1 = ctrl.read(&mut read_buf, 120.0);
        assert_eq!(r1.valid_bytes, read_buf.len());
        for i in 11..36 {
            let pkt = make_tone_packet(PACKET_FRAMES, 2, RATE, (i * PACKET_FRAMES) as i64);
            ctrl.enqueue(&pkt, 125.0 + (i - 11) as f64 * 0.2);
        }
        let trim_target = ctrl.trim_target_ms(135.0);
        assert!(ctrl.trim_count() > 0 && ctrl.trimmed_frames() > 0);
        assert_eq!(ctrl.clear_count(), 0);
        assert!(ctrl.buffered_ms() >= trim_target - packet_ms);
        let r2 = ctrl.read(&mut read_buf, 140.0);
        assert_eq!(r2.valid_bytes, read_buf.len());
        assert!(!r2.fault_underflow);
    }

    #[test]
    fn device_hot_switch_reprime() {
        let ctrl = PcmJitterController::new(44100, 2, AudioBufferingMode::NetworkJitter, 23.49);
        for i in 0..12 {
            let pkt = make_tone_packet(480, 2, 44100, i * 480);
            ctrl.enqueue(&pkt, i as f64 * 10.884);
        }
        let mut read_buf = vec![0u8; 1036 * 4];
        let r1 = ctrl.read(&mut read_buf, 140.0);
        assert_eq!(r1.valid_bytes, read_buf.len());
        ctrl.reset_for_device_switch(20.0);
        assert_eq!(ctrl.state(), AudioPlaybackState::Priming);
        let pkt_new = make_tone_packet(480, 2, 44100, 20 * 480);
        ctrl.enqueue(&pkt_new, 200.0);
        let r2 = ctrl.read(&mut read_buf, 210.0);
        assert_eq!(r2.valid_bytes, 0);
        assert!(!r2.fault_underflow);
    }

    #[test]
    fn wired_low_latency_regression() {
        const RATE: u32 = 48000;
        const PACKET_FRAMES: usize = 1024;
        const CONSUMER_FRAMES: usize = 1056;
        let packet_interval_ms = PACKET_FRAMES as f64 * 1000.0 / RATE as f64;
        let consumer_interval_ms = CONSUMER_FRAMES as f64 * 1000.0 / RATE as f64;
        let ctrl = PcmJitterController::new(RATE, 2, AudioBufferingMode::LowLatency, 10.0);
        assert_eq!(ctrl.startup_target_ms(0.0), 0.0);
        let mut read_buf = vec![0u8; CONSUMER_FRAMES * 4];
        let mut next_pkt = 0.0;
        let mut next_read = consumer_interval_ms;
        let mut packet_index = 0i64;
        let mut first_audio_ms = -1.0;
        while next_read <= 30000.0 {
            if next_pkt <= next_read {
                let pkt = make_tone_packet(PACKET_FRAMES, 2, RATE, packet_index * PACKET_FRAMES as i64);
                ctrl.enqueue(&pkt, next_pkt);
                packet_index += 1;
                next_pkt = packet_index as f64 * packet_interval_ms;
            } else {
                let res = ctrl.read(&mut read_buf, next_read);
                if first_audio_ms < 0.0 && res.valid_bytes > 0 {
                    first_audio_ms = next_read;
                }
                next_read += consumer_interval_ms;
            }
        }
        assert_eq!(first_audio_ms, consumer_interval_ms);
        assert!(ctrl.maximum_queue_ms() <= 45.0);
        assert_eq!(ctrl.fault_underflows(), 0);
        assert_eq!(ctrl.clear_count(), 0);
    }
}
