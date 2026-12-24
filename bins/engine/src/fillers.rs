//! Leaves "um", "uh" and other words without meaning out of the text. The words as the model
//! heard them stay in the database, and the audio is never touched.
//!
//! When in doubt, a word stays: a filler left in is a blemish, a lost word is a mistake.

use seatmate_store::Utterance;

/// Words so common that no longer English text does without them.
const ENGLISH: &[&str] = &[
    "the", "and", "to", "of", "is", "that", "it", "you", "we", "i", "in", "have", "for", "this",
    "are", "was", "be", "with", "not", "they", "do", "what", "so", "but", "my", "your", "can",
];
/// Repeating one of these is stumbling. "Very very", "no no" or "had had" may be meant.
const STUMBLES: &[&str] = &[
    "i", "i'm", "i've", "the", "a", "an", "and", "of", "we", "we're", "they", "he", "she", "it",
    "it's", "but", "is", "my", "our", "your", "this", "let's", "if", "or", "was", "are", "what's",
    "that's", "you", "because", "to",
];
/// Only fillers when set off by commas: "it was, you know, late", but not "do you know him".
const PHRASES: &[&[&str]] = &[&["you", "know"], &["i", "mean"], &["like"]];

/// Cleans the text of a whole meeting, if it is in English. In other languages "um" and "er"
/// are ordinary words. What consists of nothing else is dropped.
pub fn remove(utterances: &mut Vec<Utterance>) {
    let words = || utterances.iter().flat_map(|said| &said.words).map(|word| plain(&word.text));
    let common = words().filter(|word| ENGLISH.contains(&word.as_str())).count();
    // English talk has about 40%. Portuguese and German stay below 5%.
    if common * 5 < words().count() {
        return;
    }
    for said in utterances.iter_mut() {
        said.text = clean(&said.text);
    }
    utterances.retain(|said| !said.text.is_empty());
}

fn clean(text: &str) -> String {
    let mut words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    let mut kept: Vec<String> = Vec::with_capacity(words.len());
    let mut at = 0;
    while at < words.len() {
        let count = filler(&words, at, kept.last().map(String::as_str));
        if count > 0 {
            // The end of a sentence and the capital letter of the next stay, even if the word
            // that had them goes.
            match (kept.last_mut(), sentence_end(&words[at + count - 1])) {
                (Some(last), Some(end)) if !ends_sentence(last) => {
                    last.truncate(last.trim_end_matches([',', ';', '-', '–']).len());
                    last.push(end);
                }
                _ => {}
            }
            let was_upper = starts_upper(&words[at]);
            at += count;
            if let Some(next) = words.get_mut(at).filter(|_| was_upper) {
                *next = capitalised(next);
            }
            continue;
        }
        let word = words[at].clone();
        match kept.last_mut() {
            // The later one stays, with what follows it. The first may be capitalised.
            Some(last) if stumbles(last, &word) => {
                *last = if starts_upper(last) { capitalised(&word) } else { word };
            }
            _ => kept.push(word),
        }
        at += 1;
    }
    kept.join(" ")
}

/// How many words from here on are a filler. `before` is the last word that stays.
fn filler(words: &[String], at: usize, before: Option<&str>) -> usize {
    let word = words[at].as_str();
    let starts = before.is_none_or(ends_sentence);
    // "ER" is an emergency room.
    let shouted = word.chars().filter(|c| c.is_alphabetic()).count() > 1
        && !word.chars().any(char::is_lowercase);
    if !shouted {
        let word = plain(word);
        // "Mm" alone means yes, and after a number it is a length.
        let sound = matches!(word.as_str(), "er" | "erm" | "err")
            || (word == "mm" && starts && words.len() > at + 1)
            || is_stretched(&word, &['u', 'm'])
            || is_stretched(&word, &['u', 'h'])
            || is_stretched(&word, &['h', 'm']);
        if sound {
            return 1;
        }
    }
    for phrase in PHRASES {
        let Some(found) = words.get(at..at + phrase.len()) else { continue };
        let same = found.iter().zip(*phrase).all(|(word, expected)| plain(word) == **expected);
        let (inner, last) = (&found[..phrase.len() - 1], &found[phrase.len() - 1]);
        let whole = inner.iter().all(|word| word.ends_with(char::is_alphabetic));
        if same
            && whole
            && last.ends_with(',')
            && (starts || before.is_some_and(|b| b.ends_with(',')))
        {
            return phrase.len();
        }
    }
    0
}

/// Like "um", "ummm" and "uum": the first letter, then the second, each at least once.
fn is_stretched(word: &str, [first, second]: &[char; 2]) -> bool {
    let rest = word.trim_start_matches(*first);
    rest.len() < word.len() && !rest.is_empty() && rest.chars().all(|c| c == *second)
}

fn stumbles(last: &str, word: &str) -> bool {
    let said = plain(word);
    !ends_sentence(last) && plain(last) == said && STUMBLES.contains(&said.as_str())
}

/// Without punctuation around it, in lower case. "Uh-huh" keeps its hyphen, and so its meaning.
fn plain(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace('’', "'")
}

fn sentence_end(word: &str) -> Option<char> {
    word.chars().last().filter(|c| ['.', '?', '!'].contains(c))
}

fn ends_sentence(word: &str) -> bool {
    sentence_end(word).is_some()
}

fn starts_upper(word: &str) -> bool {
    word.chars().find(|c| c.is_alphabetic()).is_some_and(char::is_uppercase)
}

fn capitalised(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect())
}

#[cfg(test)]
mod tests {
    use seatmate_store::{Speaker, Word};

    use super::*;

    #[test]
    fn hesitations_go_and_the_sentence_stays_whole() {
        for (heard, expected) in [
            ("Um, salary payment has been quite slow.", "Salary payment has been quite slow."),
            ("So, um, I'm planning on changing jobs.", "So, I'm planning on changing jobs."),
            ("your your applications, your um your statement", "your applications, your statement"),
            ("what's it called? Um um what's this", "what's it called? What's this"),
            ("I met with a fr uh friend.", "I met with a fr friend."),
            ("We can start on Monday, um.", "We can start on Monday."),
            ("Is it late, uh?", "Is it late?"),
            ("Uh, um, hmm. The budget is done.", "The budget is done."),
            ("I I I was reading.", "I was reading."),
            ("The the plan", "The plan"),
            ("Mm, I think so.", "I think so."),
            ("It was, you know, late.", "It was, late."),
            ("You know, the place is nice.", "The place is nice."),
            ("There are, like, three of them.", "There are, three of them."),
            ("Um.", ""),
            ("Uh um hmm", ""),
            ("", ""),
        ] {
            assert_eq!(clean(heard), expected, "{heard}");
        }
    }

    #[test]
    fn words_with_a_meaning_stay() {
        for text in [
            "Uh-huh.",
            "Mm-hmm, yes.",
            "Mm.",
            "A gap of 5 mm is fine.",
            "Take her to the ER now.",
            "Do you know Kwame?",
            "As you know, we are late.",
            "I like it, like my brother does.",
            "I mean what I say.",
            "No no, it is very very good.",
            "He had had that that day.",
            "The human summer hummed.",
            "He logged on on Monday.",
            "It is. Is it?",
        ] {
            assert_eq!(clean(text), text);
        }
    }

    fn said(text: &str) -> Utterance {
        let word = |text: &str| Word { text: text.into(), start_ms: 0, end_ms: 1 };
        Utterance {
            speaker: Speaker::Me,
            start_ms: 0,
            end_ms: 1,
            text: text.into(),
            words: text.split(' ').map(word).collect(),
        }
    }

    #[test]
    fn other_languages_are_left_alone() {
        for text in [
            "Preciso de um carro e um motorista para um dia, porque um dos nossos está doente.",
            "Er kommt um acht, um uns zu helfen, und er bringt um die zehn Leute mit.",
        ] {
            let mut meeting = vec![said(text)];
            remove(&mut meeting);
            assert_eq!(meeting[0].text, text);
        }
    }

    #[test]
    fn what_was_heard_is_kept_and_empty_lines_go() {
        let mut meeting = vec![said("Um, we have the budget."), said("Um."), said("Is it done?")];
        remove(&mut meeting);
        let texts: Vec<_> = meeting.iter().map(|said| said.text.as_str()).collect();
        assert_eq!(texts, ["We have the budget.", "Is it done?"]);
        assert_eq!(meeting[0].words[0].text, "Um,");
    }
}
