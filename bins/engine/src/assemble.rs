//! Builds the conversation from the words of both tracks.

use seatmate_store::{Speaker, Utterance, Word};

/// A pause this long always starts a new utterance.
const LONG_PAUSE_MS: i64 = 1_500;
/// After the end of a sentence, a shorter pause is enough.
const SENTENCE_PAUSE_MS: i64 = 500;
/// Someone who talks on gets a new utterance at the next sentence after this long, so that
/// there is something to click on.
const LONG_UTTERANCE_MS: i64 = 30_000;

/// Words must be in order within each track.
pub fn assemble(me: Vec<Word>, others: Vec<Word>) -> Vec<Utterance> {
    let mut utterances = group(Speaker::Me, me);
    utterances.extend(group(Speaker::Others, others));
    utterances.sort_by_key(|said| said.start_ms);
    utterances
}

fn group(speaker: Speaker, words: Vec<Word>) -> Vec<Utterance> {
    let mut utterances: Vec<Utterance> = Vec::new();
    for word in words {
        let continues = utterances.last().is_some_and(|last| {
            let pause = word.start_ms - last.end_ms;
            let sentence_over = last.text.ends_with(['.', '?', '!']);
            let long = last.end_ms - last.start_ms > LONG_UTTERANCE_MS;
            pause < LONG_PAUSE_MS && !(sentence_over && (pause >= SENTENCE_PAUSE_MS || long))
        });
        match utterances.last_mut().filter(|_| continues) {
            Some(last) => {
                last.text.push(' ');
                last.text.push_str(&word.text);
                last.end_ms = last.end_ms.max(word.end_ms);
                last.words.push(word);
            }
            None => utterances.push(Utterance {
                speaker,
                start_ms: word.start_ms,
                end_ms: word.end_ms,
                text: word.text.clone(),
                words: vec![word],
            }),
        }
    }
    utterances
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[(&str, i64)]) -> Vec<Word> {
        let word = |(text, start): &(&str, i64)| Word {
            text: (*text).into(),
            start_ms: *start,
            end_ms: start + 300,
        };
        list.iter().map(word).collect()
    }

    #[test]
    fn the_conversation_alternates_in_order() {
        let me = words(&[("Hello.", 0), ("Good,", 5000), ("thanks.", 5400)]);
        let others = words(&[("How", 2000), ("are", 2300), ("you?", 2600)]);
        let said: Vec<_> = assemble(me, others).into_iter().map(|u| (u.speaker, u.text)).collect();
        assert_eq!(
            said,
            [
                (Speaker::Me, "Hello.".into()),
                (Speaker::Others, "How are you?".into()),
                (Speaker::Me, "Good, thanks.".into()),
            ]
        );
    }

    #[test]
    fn pauses_split_and_hesitations_do_not() {
        let texts = |list: &[(&str, i64)]| -> Vec<String> {
            assemble(words(list), vec![]).into_iter().map(|said| said.text).collect()
        };
        assert_eq!(texts(&[("I", 0), ("think", 1200)]), ["I think"]);
        assert_eq!(texts(&[("I", 0), ("think", 2000)]), ["I", "think"]);
        assert_eq!(texts(&[("Yes.", 0), ("So", 900)]), ["Yes.", "So"]);
        assert_eq!(texts(&[("Yes.", 0), ("So", 500)]), ["Yes. So"]);
    }

    #[test]
    fn a_long_speech_is_split_at_a_sentence() {
        let list: Vec<_> =
            (0..200).map(|i| (if i % 10 == 9 { "end." } else { "word" }, i * 400)).collect();
        let said = assemble(words(&list), vec![]);
        assert!(said.len() >= 2);
        assert!(said.iter().all(|one| one.end_ms - one.start_ms < 40_000));
        assert_eq!(said.iter().map(|one| one.words.len()).sum::<usize>(), 200);
    }
}
