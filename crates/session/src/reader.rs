use std::fs;
use std::path::Path;

use crate::page::{Page, Scan, scan};
use crate::{Error, FRAME_SAMPLES, SAMPLE_RATE};

/// Longest packet Opus allows: 120 ms.
const MAX_PACKET_SAMPLES: usize = SAMPLE_RATE as usize * 120 / 1000;

/// Decodes a segment, including one that is damaged or was never finished. Unreadable parts
/// come back as silence of the same length, so everything after them stays in place.
pub struct SegmentReader {
    data: Vec<u8>,
    scan: Scan,
    decoder: opus::Decoder,
    pre_skip: u64,
    next_page: usize,
    /// Position in the stream, counting the codec's `pre_skip` samples.
    position: u64,
}

pub(crate) struct Layout {
    pub scan: Scan,
    pub pre_skip: u64,
}

/// Finds the pages of a segment, or `None` if the file has no usable header.
pub(crate) fn layout(data: &[u8]) -> Option<Layout> {
    let scan = scan(data);
    let first = scan.pages.first().filter(|page| page.bytes.start == 0)?;
    let head = &data[first.packets.first()?.clone()];
    if head.len() < 19 || &head[..8] != b"OpusHead" || head[9] != 1 {
        return None;
    }
    Some(Layout { pre_skip: u64::from(u16::from_le_bytes([head[10], head[11]])), scan })
}

/// The first two pages hold the headers and have no audio position.
pub(crate) fn audio_pages(scan: &Scan) -> &[Page] {
    let headers = scan.pages.iter().take(2).take_while(|page| page.granule == 0).count();
    &scan.pages[headers..]
}

impl SegmentReader {
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::from_bytes(fs::read(path)?)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self, Error> {
        let Layout { scan, pre_skip } = layout(&data).ok_or(Error::NotASegment)?;
        let decoder = opus::Decoder::new(SAMPLE_RATE, opus::Channels::Mono)?;
        Ok(Self { data, scan, decoder, pre_skip, next_page: 0, position: 0 })
    }

    /// Length in samples.
    pub fn samples(&self) -> u64 {
        audio_pages(&self.scan).last().map_or(0, |page| page.granule.saturating_sub(self.pre_skip))
    }

    /// Whether the recorder closed this segment normally.
    pub fn is_complete(&self) -> bool {
        self.scan.damaged.is_empty() && self.scan.pages.last().is_some_and(|page| page.is_last)
    }

    /// Moves so that the next `read` begins at or before `sample`, and returns where. It begins a
    /// second early when it can, because the codec needs a run-up to sound right.
    pub fn seek(&mut self, sample: u64) -> Result<u64, Error> {
        let pages = audio_pages(&self.scan);
        let target = sample + self.pre_skip;
        let holds_target = pages.partition_point(|page| page.granule <= target);
        self.next_page = holds_target.saturating_sub(1);
        self.position = self.next_page.checked_sub(1).map_or(0, |before| pages[before].granule);
        self.decoder.reset_state()?;
        Ok(self.position.saturating_sub(self.pre_skip))
    }

    /// Appends about a second of audio to `out`. Returns false at the end.
    pub fn read(&mut self, out: &mut Vec<f32>) -> Result<bool, Error> {
        let Some(page) = audio_pages(&self.scan).get(self.next_page) else { return Ok(false) };
        self.next_page += 1;

        let page_samples: u64 = page
            .packets
            .iter()
            .filter_map(|packet| self.decoder.get_nb_samples(&self.data[packet.clone()]).ok())
            .sum::<usize>() as u64;
        // Only the last page can end mid-frame, to trim padding.
        let ends = page.granule.next_multiple_of(FRAME_SAMPLES as u64);
        let begins = ends.saturating_sub(page_samples).max(self.position);

        let mut audio = Vec::new();
        audio.resize((begins - self.position) as usize, 0.0);
        if begins > self.position {
            self.decoder.reset_state()?;
        }
        let mut frame = [0.0; MAX_PACKET_SAMPLES];
        for packet in &page.packets {
            let count = self.decoder.decode_float(&self.data[packet.clone()], &mut frame, false)?;
            audio.extend_from_slice(&frame[..count]);
        }
        audio.truncate(page.granule.saturating_sub(self.position) as usize);

        let skip = self.pre_skip.saturating_sub(self.position).min(audio.len() as u64);
        out.extend_from_slice(&audio[skip as usize..]);
        self.position += audio.len() as u64;
        Ok(true)
    }
}
