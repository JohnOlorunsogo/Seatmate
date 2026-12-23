//! A strict Ogg page scanner. General-purpose readers give up at the first bad byte; this one
//! reports what is damaged and carries on.

use std::ops::Range;

const MAGIC: &[u8; 4] = b"OggS";
const HEADER: usize = 27;
const CONTINUED: u8 = 1;
const LAST: u8 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub bytes: Range<usize>,
    pub granule: u64,
    pub serial: u32,
    pub is_last: bool,
    pub packets: Vec<Range<usize>>,
}

/// Every intact page, in order, plus the byte ranges that could not be read.
#[derive(Debug, Default)]
pub struct Scan {
    pub pages: Vec<Page>,
    pub damaged: Vec<Range<usize>>,
}

pub fn scan(data: &[u8]) -> Scan {
    let mut result = Scan::default();
    let (mut at, mut bad_from) = (0, None);
    while at < data.len() {
        let page = parse(data, at).filter(|page| {
            // A page from an older, deleted file could sit in reused disk space.
            result.pages.first().is_none_or(|first| first.serial == page.serial)
        });
        if let Some(page) = page {
            if let Some(from) = bad_from.take() {
                result.damaged.push(from..at);
            }
            at = page.bytes.end;
            result.pages.push(page);
        } else {
            bad_from.get_or_insert(at);
            at = next_magic(data, at + 1);
        }
    }
    if let Some(from) = bad_from {
        result.damaged.push(from..data.len());
    }
    result
}

fn next_magic(data: &[u8], from: usize) -> usize {
    data.get(from..)
        .and_then(|rest| rest.windows(MAGIC.len()).position(|window| window == MAGIC))
        .map_or(data.len(), |offset| from + offset)
}

fn parse(data: &[u8], at: usize) -> Option<Page> {
    let header = data.get(at..at + HEADER)?;
    if &header[..4] != MAGIC || header[4] != 0 || header[5] & CONTINUED != 0 {
        return None;
    }
    let lacing_at = at + HEADER;
    let lacing = data.get(lacing_at..lacing_at + header[26] as usize)?;
    let body_at = lacing_at + lacing.len();
    let end = body_at + lacing.iter().map(|&len| len as usize).sum::<usize>();
    let page = data.get(at..end)?;
    if checksum(page) != u32::from_le_bytes(header[22..26].try_into().ok()?) {
        return None;
    }

    let (mut packets, mut start, mut cursor) = (Vec::new(), body_at, body_at);
    for &len in lacing {
        cursor += len as usize;
        if len < 255 {
            packets.push(start..cursor);
            start = cursor;
        }
    }
    // Our writer never lets a packet run into the next page.
    if start != cursor {
        return None;
    }
    Some(Page {
        bytes: at..end,
        granule: u64::from_le_bytes(header[6..14].try_into().ok()?),
        serial: u32::from_le_bytes(header[14..18].try_into().ok()?),
        is_last: header[5] & LAST != 0,
        packets,
    })
}

/// Ogg's CRC-32: polynomial 0x04c11db7, no reflection, checksum field counted as zero.
fn checksum(page: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let (mut value, mut bit) = ((i as u32) << 24, 0);
            while bit < 8 {
                value = (value << 1) ^ if value >> 31 == 1 { 0x04c1_1db7 } else { 0 };
                bit += 1;
            }
            table[i] = value;
            i += 1;
        }
        table
    };
    page.iter().enumerate().fold(0, |crc, (i, &byte)| {
        let byte = if (22..26).contains(&i) { 0 } else { byte };
        (crc << 8) ^ TABLE[usize::from((crc >> 24) as u8 ^ byte)]
    })
}
