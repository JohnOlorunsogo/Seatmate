//! Hand-off from an audio callback to an ordinary thread.
//!
//! The producer side runs on a real-time thread: it never allocates, locks or blocks. When the
//! consumer falls behind, whole blocks are dropped and counted, never partly written.
//!
//! The downmix and drop-counting approach follows `rt_ring.rs` in Anarlog; see THIRD_PARTY.md.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rtrb::{Consumer, Producer, RingBuffer};

#[derive(Debug, Clone, Copy)]
struct Header {
    host_ticks: u64,
    frames: usize,
}

pub struct BlockWriter {
    samples: Producer<f32>,
    headers: Producer<Header>,
    dropped: Arc<AtomicU64>,
}

pub struct BlockReader {
    samples: Consumer<f32>,
    headers: Consumer<Header>,
    dropped: Arc<AtomicU64>,
}

/// `max_blocks` bounds how many callbacks can be waiting, `max_frames` how much audio.
pub fn ring(max_frames: usize, max_blocks: usize) -> (BlockWriter, BlockReader) {
    let (samples_in, samples_out) = RingBuffer::new(max_frames);
    let (headers_in, headers_out) = RingBuffer::new(max_blocks);
    let dropped = Arc::new(AtomicU64::new(0));
    (
        BlockWriter { samples: samples_in, headers: headers_in, dropped: dropped.clone() },
        BlockReader { samples: samples_out, headers: headers_out, dropped },
    )
}

impl BlockWriter {
    /// Mixes interleaved audio to mono and queues it. Safe to call from a real-time thread.
    pub fn push_interleaved(&mut self, host_ticks: u64, data: &[f32], channels: usize) {
        if channels == 0 {
            return;
        }
        let frames = data.len() / channels;
        if frames == 0 {
            return;
        }
        if self.headers.slots() == 0 {
            self.dropped.fetch_add(frames as u64, Ordering::Relaxed);
            return;
        }
        let Ok(chunk) = self.samples.write_chunk_uninit(frames) else {
            self.dropped.fetch_add(frames as u64, Ordering::Relaxed);
            return;
        };
        let scale = 1.0 / channels as f32;
        chunk.fill_from_iter(
            data.chunks_exact(channels).map(|frame| frame.iter().sum::<f32>() * scale),
        );
        // Samples first, header second: a visible header always has its samples behind it.
        let _ = self.headers.push(Header { host_ticks, frames });
    }
}

impl BlockReader {
    /// Appends the next block to `out` and returns the host time of its first frame.
    pub fn pop(&mut self, out: &mut Vec<f32>) -> Option<u64> {
        let header = self.headers.pop().ok()?;
        let chunk = self
            .samples
            .read_chunk(header.frames)
            .expect("samples are committed before their header");
        let (first, second) = chunk.as_slices();
        out.extend_from_slice(first);
        out.extend_from_slice(second);
        chunk.commit_all();
        Some(header.host_ticks)
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mixes_to_mono_and_keeps_time() {
        let (mut writer, mut reader) = ring(8, 4);
        writer.push_interleaved(42, &[1.0, 0.0, 0.5, 0.5], 2);
        let mut out = Vec::new();
        assert_eq!(reader.pop(&mut out), Some(42));
        assert_eq!(out, [0.5, 0.5]);
        assert_eq!(reader.pop(&mut out), None);
    }

    #[test]
    fn drops_whole_blocks_when_full_and_recovers() {
        let (mut writer, mut reader) = ring(4, 4);
        writer.push_interleaved(1, &[0.1; 3], 1);
        writer.push_interleaved(2, &[0.2; 3], 1);
        assert_eq!(reader.dropped_frames(), 3);

        let mut out = Vec::new();
        assert_eq!(reader.pop(&mut out), Some(1));
        writer.push_interleaved(3, &[0.3; 4], 1);
        out.clear();
        assert_eq!(reader.pop(&mut out), Some(3));
        assert_eq!(out, [0.3; 4]);
    }

    #[test]
    fn a_full_header_queue_drops_without_leaving_stray_samples() {
        let (mut writer, mut reader) = ring(100, 1);
        writer.push_interleaved(1, &[0.1; 2], 1);
        writer.push_interleaved(2, &[0.2; 2], 1);
        assert_eq!(reader.dropped_frames(), 2);
        let mut out = Vec::new();
        reader.pop(&mut out);
        writer.push_interleaved(3, &[0.3; 2], 1);
        out.clear();
        assert_eq!(reader.pop(&mut out), Some(3));
        assert_eq!(out, [0.3; 2]);
    }

    #[test]
    fn survives_two_threads() {
        let (mut writer, mut reader) = ring(4096, 64);
        const BLOCKS: u64 = 20_000;
        let producer = std::thread::spawn(move || {
            for i in 0..BLOCKS {
                writer.push_interleaved(i, &[i as f32; 32], 1);
            }
        });
        let (mut seen, mut out) = (0, Vec::new());
        loop {
            let finished = producer.is_finished();
            out.clear();
            match reader.pop(&mut out) {
                Some(ticks) => {
                    assert_eq!(out, [ticks as f32; 32]);
                    seen += 32;
                }
                None if finished => break,
                None => std::thread::yield_now(),
            }
        }
        producer.join().unwrap();
        assert_eq!(seen + reader.dropped_frames(), BLOCKS * 32);
    }
}
