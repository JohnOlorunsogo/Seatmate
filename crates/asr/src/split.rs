//! Cuts a track into pieces for the model, at pauses and without long silences.

use std::ops::Range;

use crate::RATE;
use crate::vad::WINDOW;

/// Speech models lose accuracy, or run out of memory, on much longer pieces.
pub const MAX_PIECE_SECONDS: usize = 60;

const MAX_PIECE: usize = MAX_PIECE_SECONDS * RATE / WINDOW;
/// Speech starts above the first level and lasts until it falls below the second.
const SPEECH: f32 = 0.5;
const SILENCE: f32 = 0.35;
/// Shorter bursts are clicks and coughs: 96 ms.
const SHORTEST_SPEECH: usize = 3;
/// Pauses up to this long stay inside a piece, because context helps the model: 4 s.
const LONGEST_PAUSE: usize = 125;
/// Kept around speech, so that quiet first and last sounds are not cut off: 256 ms.
const MARGIN: usize = 8;

/// Samples of the track to transcribe together.
pub type Piece = Range<usize>;

/// `likely` holds the chance of speech for each window, as [`crate::SpeechDetector`] gives it.
pub fn split(likely: &[f32], samples: usize) -> Vec<Piece> {
    let mut pieces: Vec<Range<usize>> = Vec::new();
    for speech in stretches(likely) {
        match pieces.last_mut() {
            Some(last)
                if speech.start - last.end <= LONGEST_PAUSE
                    && speech.end - last.start <= MAX_PIECE - 2 * MARGIN =>
            {
                last.end = speech.end;
            }
            _ => pieces.extend(cut(speech, likely)),
        }
    }

    let mut result = Vec::with_capacity(pieces.len());
    for (i, piece) in pieces.iter().enumerate() {
        // Neighbours share a short pause instead of both hearing all of it.
        let before = if i > 0 { (piece.start - pieces[i - 1].end) / 2 } else { piece.start };
        let after =
            pieces.get(i + 1).map_or(usize::MAX, |next| (next.start - piece.end).div_ceil(2));
        let start = (piece.start - before.min(MARGIN)) * WINDOW;
        let end = (piece.end + after.min(MARGIN)) * WINDOW;
        result.push(start..end.min(samples));
    }
    result
}

/// Windows with continuous speech.
fn stretches(likely: &[f32]) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut start = None;
    for (i, &chance) in likely.iter().chain([&0.0]).enumerate() {
        match start {
            None if chance >= SPEECH => start = Some(i),
            Some(from) if chance < SILENCE => {
                if i - from >= SHORTEST_SPEECH {
                    found.push(from..i);
                }
                start = None;
            }
            _ => {}
        }
    }
    found
}

/// Cuts speech that is too long for one piece where it is least likely to split a word.
fn cut(mut speech: Range<usize>, likely: &[f32]) -> Vec<Range<usize>> {
    const LIMIT: usize = MAX_PIECE - 2 * MARGIN;
    let mut pieces = Vec::new();
    while speech.len() > LIMIT {
        let candidates = speech.start + LIMIT / 2..speech.start + LIMIT;
        let quietest = candidates.min_by(|&a, &b| likely[a].total_cmp(&likely[b]));
        let at = quietest.unwrap_or(speech.start + LIMIT);
        pieces.push(speech.start..at);
        speech.start = at;
    }
    pieces.push(speech);
    pieces
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: usize = RATE / WINDOW;

    fn check(likely: &[f32]) -> Vec<Piece> {
        let samples = likely.len() * WINDOW;
        let pieces = split(likely, samples);
        for piece in &pieces {
            assert!(piece.len() <= MAX_PIECE_SECONDS * RATE, "{piece:?} is too long");
            assert!(piece.start < piece.end && piece.end <= samples);
        }
        assert!(pieces.windows(2).all(|two| two[0].end <= two[1].start), "pieces overlap");
        for speech in stretches(likely) {
            for window in speech {
                let at = window * WINDOW;
                assert!(pieces.iter().any(|piece| piece.contains(&at)), "speech at {at} is lost");
            }
        }
        pieces
    }

    #[test]
    fn silence_and_clicks_give_nothing() {
        assert!(check(&[]).is_empty());
        assert!(check(&[0.0; 500]).is_empty());
        let mut click = [0.0; 500];
        click[100..102].fill(0.9);
        assert!(check(&click).is_empty());
    }

    #[test]
    fn short_pauses_stay_and_long_ones_split() {
        let mut likely = vec![0.0; 60 * SECOND];
        likely[5 * SECOND..10 * SECOND].fill(0.9);
        likely[11 * SECOND..15 * SECOND].fill(0.9);
        likely[30 * SECOND..35 * SECOND].fill(0.9);
        let pieces = check(&likely);
        assert_eq!(pieces.len(), 2);
        assert_eq!(pieces[0], (5 * SECOND - MARGIN) * WINDOW..(15 * SECOND + MARGIN) * WINDOW);
    }

    #[test]
    fn talking_without_a_break_is_cut_at_the_quietest_moment() {
        let mut likely = vec![0.95; 150 * SECOND];
        likely[45 * SECOND] = 0.4;
        let pieces = check(&likely);
        assert!(pieces.len() >= 3);
        assert!(pieces[0].end.abs_diff(45 * SECOND * WINDOW) <= WINDOW);
    }

    #[test]
    fn nothing_is_lost_or_doubled_whatever_the_pattern() {
        // A fixed pseudo-random walk covers many shapes without a dependency.
        let mut seed = 7u32;
        for _ in 0..300 {
            let mut chance = 0.5f32;
            let likely: Vec<f32> = (0..6000)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    chance = (chance + (seed >> 16) as f32 / 65_536.0 * 0.4 - 0.2).clamp(0.0, 1.0);
                    chance
                })
                .collect();
            check(&likely);
        }
    }
}
