use std::fmt::Write;

use crate::{Speaker, Transcript};

/// A transcript to share or keep outside Seatmate.
pub fn markdown(heading: &str, transcript: &Transcript) -> String {
    let mut out = format!("# {heading}\n");
    for said in &transcript.utterances {
        let who = match said.speaker {
            Speaker::Me => "Me",
            Speaker::Others => "Others",
        };
        // Writing to a string cannot fail.
        let _ = write!(out, "\n**{who}** ({}): {}\n", clock(said.start_ms), said.text);
    }
    out
}

pub fn clock(ms: i64) -> String {
    let seconds = ms / 1000;
    format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60)
}
