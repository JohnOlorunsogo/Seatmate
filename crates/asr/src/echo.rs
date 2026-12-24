//! Removes what the loudspeakers played from the microphone track. Without this, everything the
//! others say would also appear as said by the user.

use aec3::nodes::audio::AudioFormat;
use aec3::pipelines::linear;

use crate::RATE;

/// The canceller works on 10 ms at a time.
const FRAME: usize = RATE / 100;
/// It needs some sound to learn how the room echoes. It hears this much twice, so that the
/// first words from the loudspeakers are removed too: 30 s.
const LESSON: usize = 3_000;

/// Both tracks must be aligned and start together. `mic` keeps its length.
pub fn remove_echo(mic: &mut [i16], system: &[i16]) -> anyhow::Result<()> {
    if system.iter().all(|sample| sample.unsigned_abs() < 8) {
        return Ok(());
    }
    let format = AudioFormat::ten_ms(RATE as u32, 1);
    // Only the echo goes. Speech models cope better with natural noise and loudness than with
    // the traces that cleaning them up leaves behind.
    let mut canceller = linear::builder(format, format)
        .enable_noise_suppression(false)
        .enable_gain_controller2(false)
        .enable_post_filter(false)
        .build()
        .map_err(|error| anyhow::anyhow!("echo canceller: {error}"))?;

    let (mut heard, mut played, mut clean) = ([0.0f32; FRAME], [0.0f32; FRAME], [0.0f32; FRAME]);
    let fill = |frame: &mut [f32; FRAME], samples: &[i16]| {
        frame.fill(0.0);
        for (to, from) in frame.iter_mut().zip(samples) {
            *to = f32::from(*from) / 32_768.0;
        }
    };
    let mut process = |i: usize, frame: &mut [i16], learning: bool| -> anyhow::Result<()> {
        fill(&mut played, system.get(i * FRAME..).unwrap_or_default());
        fill(&mut heard, frame);
        let failed = |error| anyhow::anyhow!("echo canceller: {error}");
        canceller.handle_render_frame(&played).map_err(failed)?;
        if canceller.process_capture_frame(&heard, &mut clean).map_err(failed)? && !learning {
            for (to, from) in frame.iter_mut().zip(&clean) {
                *to = (from * 32_768.0).clamp(-32_768.0, 32_767.0) as i16;
            }
        }
        Ok(())
    };
    let first_sound = system.iter().position(|sample| sample.unsigned_abs() >= 8).unwrap_or(0);
    let lesson = mic.chunks_mut(FRAME).enumerate().skip(first_sound / FRAME).take(LESSON);
    for (i, frame) in lesson {
        process(i, frame, true)?;
    }
    for (i, frame) in mic.chunks_mut(FRAME).enumerate() {
        process(i, frame, false)?;
    }
    Ok(())
}
