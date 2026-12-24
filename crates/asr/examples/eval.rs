//! Measures how well a model copes with a test set.
//!
//! `eval <model id> <model folder> <test folder> [threads]`. The test folder holds 16 kHz mono
//! WAV files and `list.jsonl`, with `file`, `text`, `speaker` and `accent` on each line.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use anyhow::Context;
use seatmate_asr::{RATE, Runtime, load_model};

#[derive(Default)]
struct Score {
    words: usize,
    errors: usize,
}

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [id, model, tests, rest @ ..] = args.as_slice() else {
        anyhow::bail!("usage: eval <model id> <model folder> <test folder> [threads]")
    };
    let threads = rest.first().map_or(Ok(6), |text| text.parse())?;
    let tests = Path::new(tests);
    let runtime = Runtime::new()?;
    let started = Instant::now();
    let mut model = load_model(&runtime, id, Path::new(model), threads)?;
    let load_seconds = started.elapsed().as_secs_f64();

    let (mut accents, mut speakers) = (BTreeMap::new(), BTreeMap::new());
    let (mut audio_seconds, mut work_seconds) = (0.0, 0.0);
    let mut log = String::new();
    for line in std::fs::read_to_string(tests.join("list.jsonl"))?.lines() {
        let test: serde_json::Value = serde_json::from_str(line)?;
        let field = |name: &str| test[name].as_str().with_context(|| format!("no {name}"));
        let expected = normalise(field("text")?);
        if expected.is_empty() {
            continue;
        }
        let mut file = hound::WavReader::open(tests.join(field("file")?))?;
        anyhow::ensure!(file.spec().sample_rate == RATE as u32 && file.spec().channels == 1);
        let audio = file.samples::<i16>().map(|s| s.map(|s| f32::from(s) / 32_768.0));
        let audio = audio.collect::<Result<Vec<_>, _>>()?;

        let begun = Instant::now();
        let words = model.transcribe(&audio)?;
        work_seconds += begun.elapsed().as_secs_f64();
        audio_seconds += audio.len() as f64 / RATE as f64;

        let text: Vec<_> = words.into_iter().map(|word| word.text).collect();
        let got = normalise(&text.join(" "));
        let errors = distance(&expected, &got);
        for score in [
            accents.entry(field("accent")?.to_owned()).or_insert_with(Score::default),
            speakers.entry(field("speaker")?.to_owned()).or_insert_with(Score::default),
        ] {
            score.words += expected.len();
            score.errors += errors;
        }
        let (expected, got) = (expected.join(" "), got.join(" "));
        log += &format!("{errors}\t{}\t{expected}\t{got}\n", field("file")?);
    }
    std::fs::write(tests.join(format!("{id}.tsv")), log)?;

    let rate = |score: &Score| 100.0 * score.errors as f64 / score.words.max(1) as f64;
    let words = accents.values().map(|score| score.words).sum();
    let all = Score { words, errors: accents.values().map(|score| score.errors).sum() };
    println!("{id}: {:.1}% word errors in {words} words", rate(&all));
    for (name, score) in accents.iter().chain(&speakers) {
        println!("  {name}: {:.1}% of {}", rate(score), score.words);
    }
    println!(
        "  {:.0} min of audio in {work_seconds:.0} s, {:.1}x real time, load {load_seconds:.1} s, \
         {:.1} GB peak memory",
        audio_seconds / 60.0,
        audio_seconds / work_seconds,
        peak_memory() as f64 / 1e9
    );
    Ok(())
}

fn peak_memory() -> i64 {
    // SAFETY: an all-zero `rusage` is valid and the pointer is valid for writes.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut usage);
        usage.ru_maxrss
    }
}

/// Reduces text to comparable words: no case, punctuation, noise tags or filler sounds, and
/// numbers spelled out. Models differ in these by design, not by mistake.
fn normalise(text: &str) -> Vec<String> {
    const FILLERS: &[&str] =
        &["uh", "um", "mm", "hmm", "hm", "mhm", "mmhmm", "uhhuh", "er", "erm", "ah", "eh", "huh"];
    let mut plain = String::new();
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' | '[' | '(' => in_tag = true,
            '>' | ']' | ')' => in_tag = false,
            _ if in_tag => {}
            '’' | '\'' => plain.push('\''),
            ',' => {}
            '%' => plain.push_str(" percent"),
            '-' if plain.ends_with("uh") || plain.ends_with("mm") => {}
            c if c.is_alphanumeric() => plain.extend(c.to_lowercase()),
            _ => plain.push(' '),
        }
    }
    let mut words = Vec::new();
    for word in plain.split_whitespace() {
        let word = word.trim_matches('\'');
        match word.parse::<u64>() {
            Ok(number) if number < 1_000_000 => spell(number, &mut words),
            _ => match word {
                "" => {}
                "okay" => words.push("ok".into()),
                "yeah" | "yea" => words.push("yeah".into()),
                "gonna" => words.extend(["going".into(), "to".into()]),
                "wanna" => words.extend(["want".into(), "to".into()]),
                "'cause" | "cos" | "cuz" | "cause" => words.push("because".into()),
                _ if FILLERS.contains(&word) => {}
                _ => words.push(word.into()),
            },
        }
    }
    words
}

fn spell(number: u64, out: &mut Vec<String>) {
    const SMALL: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 10] =
        ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
    match number {
        0..20 => out.push(SMALL[number as usize].into()),
        20..100 => {
            out.push(TENS[number as usize / 10].into());
            if !number.is_multiple_of(10) {
                spell(number % 10, out);
            }
        }
        // Years are read in two halves.
        1100..2000 | 2010..2100 if number % 100 >= 10 => {
            spell(number / 100, out);
            spell(number % 100, out);
        }
        _ => {
            let (unit, name) = if number < 1000 { (100, "hundred") } else { (1000, "thousand") };
            spell(number / unit, out);
            out.push(name.into());
            if !number.is_multiple_of(unit) {
                spell(number % unit, out);
            }
        }
    }
}

/// Fewest insertions, deletions and replacements between two word lists.
fn distance(a: &[String], b: &[String]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let replaced = diagonal + usize::from(x != y);
            diagonal = row[j + 1];
            row[j + 1] = replaced.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
