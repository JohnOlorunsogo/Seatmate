use std::cell::RefCell;
use std::collections::HashMap;

use seatmate_store::Word;

use super::*;

/// Answers with what the test wants and remembers the questions.
struct Model<F> {
    size: usize,
    asked: RefCell<Vec<String>>,
    answer: F,
}

impl<F: Fn(&str, bool) -> Result<String, Error>> Ask for Model<F> {
    fn section_chars(&self) -> usize {
        self.size
    }

    fn ask(&self, question: &Question<'_>) -> Result<String, Error> {
        self.asked.borrow_mut().push(question.user.into());
        let answer = (self.answer)(question.user, question.system == OVERVIEW)?;
        // A test may give everything at once. Take only what the question was about.
        let Some(mut found) = parse(&answer) else { return Ok(answer) };
        if let (Some(found), Some(wanted)) =
            (found.as_object_mut(), question.schema["properties"].as_object())
        {
            found.retain(|name, _| wanted.contains_key(name));
        }
        Ok(found.to_string())
    }
}

fn model<F: Fn(&str, bool) -> Result<String, Error>>(size: usize, answer: F) -> Model<F> {
    Model { size, asked: RefCell::default(), answer }
}

#[derive(Default)]
struct Memory {
    saved: RefCell<HashMap<String, String>>,
    /// Stop before this step.
    stop_at: Option<usize>,
    done: RefCell<usize>,
}

impl Desk for Memory {
    fn saved(&self, name: &str) -> Result<Option<String>> {
        Ok(self.saved.borrow().get(name).cloned())
    }

    fn save(&self, name: &str, answer: &str) -> Result<()> {
        self.saved.borrow_mut().insert(name.into(), answer.into());
        Ok(())
    }

    fn progress(&self, done: usize, _: usize) -> Result<()> {
        *self.done.borrow_mut() = done;
        Ok(())
    }

    fn interrupted(&self) -> Result<bool> {
        Ok(self.stop_at.is_some_and(|step| *self.done.borrow() >= step))
    }
}

fn meeting(lines: usize) -> Vec<Utterance> {
    let line = |i: usize| Utterance {
        speaker: if i.is_multiple_of(2) { Speaker::Me } else { Speaker::Others },
        start_ms: i as i64 * 1_000,
        end_ms: i as i64 * 1_000 + 900,
        text: format!("Kwame will send the report number {i} on Friday, and we launch in May."),
        words: Vec::<Word>::new(),
    };
    (0..lines).map(line).collect()
}

const EMPTY: &str = r#"{"topics": [], "decisions": [], "actions": [], "questions": []}"#;

#[test]
fn claims_point_to_lines_that_exist_and_names_were_said() {
    let model = model(10_000, |_, overview| {
        Ok(if overview {
            r#"{"overview": "The launch is in May.", "highlights": ["D1", "D9", "D1", "A2", 5], "duplicates": []}"#
        } else {
            r#"```json
            {"topics": [{"title": "Launch", "points": [{"text": "It is in May.", "line": 2}]},
                        {"title": "Empty", "points": []}],
             "decisions": [{"text": "Launch in May.", "line": "[3]"}, {"text": "Hire", "line": 99}, "Plain", 7,
                           {"text": "Move", "status": "proposed", "line": 1}],
             "actions": [{"text": "Send the report", "owner": "Kwame", "due": "Friday", "line": 1},
                         {"text": "Call the bank", "owner": "Barbara", "due": "tomorrow", "line": 0},
                         {"text": "Book a room", "owner": "me", "due": "None", "line": 4},
                         {"text": " ", "owner": "Me", "due": "", "line": 1}],
             "questions": [{"text": "Who pays?", "answered": false, "line": 1},
                           {"text": "Is it May?", "answered": true, "line": 1}]}
            ```"#
        }
        .into())
    });
    let notes = write(&model, &meeting(5), &Memory::default()).unwrap().unwrap();
    assert_eq!(notes.topics.len(), 1);
    assert_eq!(notes.topics[0].points[0].start_ms, Some(1_000));
    let decisions: Vec<_> =
        notes.decisions.iter().map(|item| (item.text.as_str(), item.start_ms)).collect();
    assert_eq!(decisions, [("Launch in May.", Some(2_000)), ("Hire", None), ("Plain", None)]);
    let actions: Vec<_> = notes
        .actions
        .iter()
        .map(|action| (action.owner.as_deref(), action.due.as_deref(), action.start_ms))
        .collect();
    let expected = [
        (Some("Kwame"), Some("Friday"), Some(0)),
        (None, None, None),
        (Some("Me"), None, Some(3_000)),
    ];
    assert_eq!(actions, expected);
    assert_eq!(notes.questions.len(), 1);
    let highlights: Vec<_> = notes.highlights.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(highlights, ["Launch in May.", "Call the bank"]);
}

#[test]
fn a_long_meeting_is_read_completely_and_in_order() {
    let model = model(3_000, |_, _| Ok(EMPTY.into()));
    write(&model, &meeting(400), &Memory::default()).unwrap().unwrap();
    let asked = model.asked.borrow();
    assert!(asked.len() > 5 && asked.iter().all(|section| section.chars().count() <= 3_000));
    // Each section is asked about three times.
    let sections = asked.iter().step_by(3);
    let lines: Vec<_> = sections.flat_map(|section| section.lines()).collect();
    assert_eq!(lines.len(), 400);
    for (i, line) in lines.iter().enumerate() {
        assert!(line.starts_with(&format!("[{}] ", i + 1)), "{line}");
    }
}

#[test]
fn endless_speech_is_cut_between_letters() {
    let model = model(3_000, |_, _| Ok(EMPTY.into()));
    let mut said = meeting(1);
    said[0].text = (0..5_000).map(|i| format!("é{i} ")).collect();
    write(&model, &said, &Memory::default()).unwrap().unwrap();
    let count: usize =
        model.asked.borrow().iter().step_by(3).map(|part| part.matches('é').count()).sum();
    assert_eq!(count, 5_000);
}

#[test]
fn smaller_sections_are_tried_when_they_do_not_fit() {
    let model = model(
        16_000,
        |text, _| {
            if text.len() > 5_000 { Err(Error::Full) } else { Ok(EMPTY.into()) }
        },
    );
    assert!(write(&model, &meeting(300), &Memory::default()).unwrap().is_some());

    let never = super::tests::model(16_000, |_, _| Err(Error::Full));
    let error = write(&never, &meeting(300), &Memory::default()).unwrap_err();
    assert!(matches!(error.downcast_ref(), Some(Error::Full)));
    assert!(never.asked.borrow().len() < 10);
}

#[test]
fn finished_sections_are_not_asked_about_again() {
    let mut desk = Memory { stop_at: Some(3), ..Memory::default() };
    let first = model(3_000, |_, _| Ok(EMPTY.into()));
    assert_eq!(write(&first, &meeting(200), &desk).unwrap(), None);
    assert_eq!(first.asked.borrow().len(), 3);

    desk.stop_at = None;
    let second = model(3_000, |_, _| Ok(EMPTY.into()));
    assert!(write(&second, &meeting(200), &desk).unwrap().is_some());
    let (first, second) = (first.asked.borrow(), second.asked.borrow());
    assert!(!second.is_empty() && first.iter().all(|section| !second.contains(section)));
}

#[test]
fn nonsense_gets_one_more_chance() {
    let count = RefCell::new(0);
    let model = model(10_000, |_, _| {
        *count.borrow_mut() += 1;
        Ok(if *count.borrow() == 1 { "Sure! Here you go." } else { EMPTY }.into())
    });
    assert!(write(&model, &meeting(5), &Memory::default()).unwrap().is_some());

    let stubborn = super::tests::model(10_000, |_, _| Ok("I would rather not.".into()));
    let error = write(&stubborn, &meeting(5), &Memory::default()).unwrap_err();
    assert!(matches!(error.downcast_ref(), Some(Error::Unreadable)));
    assert_eq!(stubborn.asked.borrow().len(), 2);
}

#[test]
fn only_real_duplicates_go() {
    let model = model(10_000, |_, overview| {
        Ok(if overview {
            r#"{"overview": "x", "highlights": ["D2", "D3"], "duplicates": [
                {"entry": "D2", "same_as": "D1"}, {"entry": "D3", "same_as": "D1"},
                {"entry": "D4", "same_as": "D1"}, {"entry": "D1", "same_as": "D5"},
                {"entry": "A1", "same_as": "D1"}]}"#
        } else {
            r#"{"decisions": [
                {"text": "The launch is on 4 May.", "line": 1},
                {"text": "They launch on 4 May.", "line": 2},
                {"text": "The launch is on 5 May.", "line": 3},
                {"text": "Hire two designers.", "line": 4}],
                "actions": [{"text": "Launch on 4 May", "line": 1}]}"#
        }
        .into())
    });
    let notes = write(&model, &meeting(5), &Memory::default()).unwrap().unwrap();
    let left: Vec<_> = notes.decisions.iter().map(|item| item.text.as_str()).collect();
    assert_eq!(left, ["The launch is on 4 May.", "The launch is on 5 May.", "Hire two designers."]);
    assert_eq!(notes.actions.len(), 1);
    assert_eq!(notes.highlights.len(), 1);
}

#[test]
fn nothing_is_asked_about_a_meeting_without_words() {
    let model = model(10_000, |_, _| panic!("asked"));
    assert_eq!(write(&model, &meeting(1), &Memory::default()).unwrap(), Some(Notes::default()));
    assert_eq!(write(&model, &[], &Memory::default()).unwrap(), Some(Notes::default()));
}

#[test]
fn thinking_aloud_is_ignored() {
    assert_eq!(parse("<think>maybe {\"a\": 2}</think> {\"a\": 1}"), Some(json!({ "a": 1 })));
    assert_eq!(parse("[1, 2]"), None);
    assert_eq!(parse("} {"), None);
    assert_eq!(parse(""), None);
}
