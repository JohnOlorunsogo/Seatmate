use std::io::{BufWriter, Write};

use ogg::writing::{PacketWriteEndInfo, PacketWriter};

use crate::{Durable, Error, FRAME_SAMPLES, SAMPLE_RATE};

const BITRATE: i32 = 32_000;
/// One second. This bounds how much audio a power cut can take.
const PACKETS_PER_PAGE: usize = 50;
/// The largest packet Opus can produce for one 20 ms frame.
const MAX_PACKET: usize = 1275;
/// An Ogg page describes its packets with at most this many length bytes.
const MAX_LACING: usize = 255;

/// Writes one mono Opus file. After every second of audio, that second is safely on disk.
pub struct SegmentWriter<W: Durable> {
    out: PacketWriter<'static, BufWriter<W>>,
    encoder: opus::Encoder,
    serial: u32,
    pre_skip: u64,
    /// Samples waiting for a full 20 ms frame.
    partial: Vec<f32>,
    page: Vec<Vec<u8>>,
    page_lacing: usize,
    encoded: u64,
    received: u64,
    durable: u64,
}

impl<W: Durable> SegmentWriter<W> {
    /// `serial` should differ between files, so stale disk contents can be told apart.
    pub fn new(out: W, serial: u32) -> Result<Self, Error> {
        let mut encoder =
            opus::Encoder::new(SAMPLE_RATE, opus::Channels::Mono, opus::Application::Voip)?;
        encoder.set_bitrate(opus::Bitrate::Bits(BITRATE))?;
        let pre_skip = u16::try_from(encoder.get_lookahead()?).map_err(|_| Error::NotASegment)?;

        let mut head = Vec::from(*b"OpusHead");
        head.extend([1, 1]); // version, channels
        head.extend(pre_skip.to_le_bytes());
        head.extend(SAMPLE_RATE.to_le_bytes());
        head.extend([0, 0, 0]); // output gain (two bytes), channel mapping
        let mut tags = Vec::from(*b"OpusTags");
        tags.extend(8u32.to_le_bytes());
        tags.extend(b"Seatmate");
        tags.extend(0u32.to_le_bytes());

        let mut out = PacketWriter::new(BufWriter::new(out));
        out.write_packet(head, serial, PacketWriteEndInfo::EndPage, 0)?;
        out.write_packet(tags, serial, PacketWriteEndInfo::EndPage, 0)?;
        let mut writer = Self {
            out,
            encoder,
            serial,
            pre_skip: u64::from(pre_skip),
            partial: Vec::with_capacity(FRAME_SAMPLES),
            page: Vec::with_capacity(PACKETS_PER_PAGE),
            page_lacing: 0,
            encoded: 0,
            received: 0,
            durable: 0,
        };
        writer.sync()?;
        Ok(writer)
    }

    pub fn push(&mut self, mut samples: &[f32]) -> Result<(), Error> {
        while !samples.is_empty() {
            let take = samples.len().min(FRAME_SAMPLES - self.partial.len());
            self.partial.extend_from_slice(&samples[..take]);
            self.received += take as u64;
            samples = &samples[take..];
            if self.partial.len() == FRAME_SAMPLES {
                self.encode_frame()?;
            }
        }
        Ok(())
    }

    /// Samples given to `push`.
    pub fn received_samples(&self) -> u64 {
        self.received
    }

    /// Samples that would survive a power cut right now.
    pub fn durable_samples(&self) -> u64 {
        self.durable
    }

    /// Writes what is left and marks the file complete.
    pub fn finish(mut self) -> Result<u64, Error> {
        // The codec holds back `pre_skip` samples, so feed silence until they are out.
        let total = self.received + self.pre_skip;
        while self.encoded < total {
            self.partial.resize(FRAME_SAMPLES, 0.0);
            self.encode_frame()?;
        }
        // An end position before the last frame's end tells players to trim the padding.
        self.write_page(PacketWriteEndInfo::EndStream, total)?;
        Ok(self.received)
    }

    fn encode_frame(&mut self) -> Result<(), Error> {
        let packet = self.encoder.encode_vec_float(&self.partial, MAX_PACKET)?;
        self.partial.clear();
        let lacing = packet.len() / 255 + 1;
        // A full page waits for the next packet, so there is always one left for `finish` to close.
        if self.page.len() == PACKETS_PER_PAGE || self.page_lacing + lacing > MAX_LACING {
            self.write_page(PacketWriteEndInfo::EndPage, self.encoded)?;
        }
        self.page.push(packet);
        self.page_lacing += lacing;
        self.encoded += FRAME_SAMPLES as u64;
        Ok(())
    }

    fn write_page(&mut self, end: PacketWriteEndInfo, granule: u64) -> Result<(), Error> {
        let last = self.page.len().saturating_sub(1);
        for (i, packet) in self.page.drain(..).enumerate() {
            let info = if i == last { end } else { PacketWriteEndInfo::NormalPacket };
            self.out.write_packet(packet, self.serial, info, granule)?;
        }
        self.page_lacing = 0;
        self.sync()?;
        self.durable = granule.saturating_sub(self.pre_skip).min(self.received);
        Ok(())
    }

    fn sync(&mut self) -> Result<(), Error> {
        let buffer = self.out.inner_mut();
        buffer.flush()?;
        buffer.get_mut().sync()?;
        Ok(())
    }
}
