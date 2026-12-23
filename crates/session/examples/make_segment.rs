//! Writes a ten-second test tone, to check our files in other players.

use std::fs::File;

use seatmate_session::{SAMPLE_RATE, SegmentWriter};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: make_segment <file.opus>")?;
    let mut writer = SegmentWriter::new(File::create(path)?, 1)?;
    let step = std::f32::consts::TAU * 440.0 / SAMPLE_RATE as f32;
    let tone: Vec<f32> = (0..SAMPLE_RATE * 10).map(|i| 0.4 * (step * i as f32).sin()).collect();
    writer.push(&tone)?;
    writer.finish()?;
    Ok(())
}
