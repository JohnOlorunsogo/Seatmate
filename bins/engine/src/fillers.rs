//! Leaves "um", "uh" and whatever else the user has listed out of the text. The words as the model
//! heard them stay in the database, and the audio is never touched.
//!
//! When in doubt, a word stays: a filler left in is a blemish, a lost word is a mistake.

use seatmate_store::{Settings, Utterance};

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
/// Sounds that can be drawn out, like "ummm". Speech recognition spells them as it likes.
const SOUNDS: &[&str] = &["um", "uh", "uhm", "er", "erm", "hmm", "mm"];

struct Fillers {
    /// Each entry as its plain words.
    always: Vec<Vec<String>>,
    /// Only fillers when set off by commas: "it was, you know, late", but not "do you know him".
    between_commas: Vec<Vec<String>>,
    stumbles: bool,
}

impl Fillers {
    fn new(settings: &Settings, english: bool) -> Self {
        let usual = Settings::default();
        // In other languages "um" and "er" are ordinary words. What the user has added is meant.
        let list = |chosen: &[String], usual: &[String]| {
            let chosen = chosen.iter().filter(|entry| english || !usual.contains(entry));
            let entries = chosen.map(|entry| entry.split_whitespace().map(plain).collect());
            entries.filter(|entry: &Vec<String>| !entry.is_empty()).collect()
        };
        Self {
            always: list(&settings.fillers, &usual.fillers),
            between_commas: list(&settings.comma_fillers, &usual.comma_fillers),
            stumbles: english,
        }
    }
}

/// Cleans the text of a whole meeting. What consists of nothing but fillers is dropped.
pub fn remove(utterances: &mut Vec<Utterance>, settings: &Settings) {
    let words = || utterances.iter().flat_map(|said| &said.words).map(|word| plain(&word.text));
    let common = words().filter(|word| ENGLISH.contains(&word.as_str())).count();
    // English talk has about 40%. Portuguese and German stay below 5%.
    let english = common * 5 >= words().count();
    let fillers = Fillers::new(settings, english);
    for said in utterances.iter_mut() {
        said.text = clean(&said.text, &fillers);
    }
    utterances.retain(|said| !said.text.is_empty());
}

fn clean(text: &str, fillers: &Fillers) -> String {
    let mut words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
    let mut kept: Vec<String> = Vec::with_capacity(words.len());
    let mut at = 0;
    while at < words.len() {
        let count = filler(fillers, &words, at, kept.last().map(String::as_str));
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
            Some(last) if fillers.stumbles && stumbles(last, &word) => {
                *last = if starts_upper(last) { capitalised(&word) } else { word };
            }
            _ => kept.push(word),
        }
        at += 1;
    }
    kept.join(" ")
}

/// How many words from here on are a filler. `before` is the last word that stays.
fn filler(fillers: &Fillers, words: &[String], at: usize, before: Option<&str>) -> usize {
    let starts = before.is_none_or(ends_sentence);
    let set_off = starts || before.is_some_and(|before| before.ends_with(','));
    let alone = starts && words.len() == at + 1;
    let found = |entry: &&Vec<String>| {
        let Some(said) = words.get(at..at + entry.len()) else { return false };
        // Nothing may stand between the words of a phrase.
        let whole = said[..entry.len() - 1].iter().all(|word| word.ends_with(char::is_alphabetic));
        whole && said.iter().zip(*entry).all(|(word, entry)| is_same(word, entry, starts, alone))
    };
    let always = fillers.always.iter().filter(found);
    let between_commas = fillers.between_commas.iter().filter(found);
    let between_commas =
        between_commas.filter(|entry| set_off && words[at + entry.len() - 1].ends_with(','));
    always.chain(between_commas).map(Vec::len).max().unwrap_or(0)
}

fn is_same(word: &str, entry: &str, starts: bool, alone: bool) -> bool {
    let said = plain(word);
    if !SOUNDS.contains(&entry) {
        return said == entry;
    }
    // "ER" is an emergency room.
    let shouted = word.chars().filter(|c| c.is_alphabetic()).count() > 1
        && !word.chars().any(char::is_lowercase);
    // "Mm" alone means yes, and after a number it is a length.
    let meant = entry == "mm" && (!starts || alone);
    !shouted && !meant && said.chars().count() > 1 && squeezed(&said) == squeezed(entry)
}

/// "Ummm" and "uum" become "um".
fn squeezed(word: &str) -> String {
    let mut letters: Vec<char> = word.chars().collect();
    letters.dedup();
    letters.into_iter().collect()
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

    fn usual() -> Fillers {
        Fillers::new(&Settings::default(), true)
    }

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
            ("Ummm, uuh, hmmmm, errr, uhm, yes.", "Yes."),
            ("Um.", ""),
            ("Uh um hmm", ""),
            ("", ""),
        ] {
            assert_eq!(clean(heard, &usual()), expected, "{heard}");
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
            assert_eq!(clean(text, &usual()), text);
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
            remove(&mut meeting, &Settings::default());
            assert_eq!(meeting[0].text, text);
        }
    }

    #[test]
    fn what_was_heard_is_kept_and_empty_lines_go() {
        let mut meeting = vec![said("Um, we have the budget."), said("Um."), said("Is it done?")];
        remove(&mut meeting, &Settings::default());
        let texts: Vec<_> = meeting.iter().map(|said| said.text.as_str()).collect();
        assert_eq!(texts, ["We have the budget.", "Is it done?"]);
        assert_eq!(meeting[0].words[0].text, "Um,");
    }

    #[test]
    fn the_user_decides_what_is_a_filler() {
        let list = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect();
        let settings = Settings {
            fillers: list(&["basically", "sort of", "Sort of like", "OK"]),
            comma_fillers: list(&["right"]),
            ..Settings::default()
        };
        let fillers = Fillers::new(&settings, true);
        for (heard, expected) in [
            ("Basically, it was sort of late.", "It was late."),
            ("It was sort of like a party.", "It was a party."),
            ("What sort, of all things?", "What sort, of all things?"),
            ("OK we start, right, on the right side.", "We start, on the right side."),
            // Taken off the list.
            ("Um, it was, you know, late.", "Um, it was, you know, late."),
            // Drawn out only goes for sounds.
            ("The book is okk.", "The book is okk."),
        ] {
            assert_eq!(clean(heard, &fillers), expected, "{heard}");
        }
    }

    #[test]
    fn added_words_also_go_in_other_languages() {
        let mut settings = Settings::default();
        settings.fillers.push("tipo".into());
        let mut meeting = vec![said("Preciso tipo de um carro e um um motorista hoje.")];
        remove(&mut meeting, &settings);
        assert_eq!(meeting[0].text, "Preciso de um carro e um um motorista hoje.");
    }
}
