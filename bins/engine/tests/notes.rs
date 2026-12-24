//! Runs the engine as a real process with a pretend language model, and gets in its way.

mod common;

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::{engine, finish, open, record};
use seatmate_store::{
    JobState, Meeting, Service, Settings, Speaker, Store, Transcript, Utterance, Writer,
};

const ANSWER: &str = r#"{"topics": [{"title": "T", "points": [{"text": "Point", "line": 1}]}],
    "decisions": [{"text": "Decision", "status": "agreed", "line": 1}], "actions": [],
    "questions": [], "overview": "Overview", "highlights": ["D1"], "duplicates": []}"#;

/// Gives every question the same answer, after a while. Remembers the questions.
struct Model {
    address: String,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Model {
    fn start(delay: Duration) -> Self {
        Self::listen(TcpListener::bind("127.0.0.1:0").unwrap(), delay)
    }

    fn listen(listener: TcpListener, delay: Duration) -> Self {
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let questions = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let questions = Arc::clone(&questions);
                std::thread::spawn(move || answer(stream.unwrap(), &questions, delay));
            }
        });
        Self { address, asked }
    }

    fn count(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

fn answer(stream: TcpStream, questions: &Mutex<Vec<String>>, delay: Duration) {
    let mut stream = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        // The engine may be killed at any moment.
        if stream.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    if stream.read_exact(&mut body).is_err() {
        return;
    }
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    questions.lock().unwrap().push(body["messages"].to_string());
    std::thread::sleep(delay);
    let message = serde_json::json!({ "content": ANSWER });
    let choice = serde_json::json!({ "message": message, "finish_reason": "stop" });
    let reply = serde_json::json!({ "choices": [choice] }).to_string();
    let head =
        format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
    let _ = stream.get_mut().write_all((head + &reply).as_bytes());
}

fn use_model(store: &mut Store, address: &str) {
    let (address, model) = (address.into(), "m".into());
    let writer = Writer { service: Service::Other, address, model, automatic: true };
    store.save_settings(&Settings { writer: Some(writer), ..Settings::default() }).unwrap();
}

/// A transcribed meeting of about `sections` sections, waiting for its notes.
fn talk(store: &mut Store, id: &str, sections: usize) {
    let meeting = Meeting {
        id: id.into(),
        directory: id.into(),
        title: None,
        attendees: None,
        started_unix_ms: 1,
        duration_ms: 1,
        interrupted: false,
        consent: None,
    };
    store.save_meeting(&meeting).unwrap();
    store.enqueue(id, "fake", false).unwrap();
    let job = store.next_job(0).unwrap().unwrap();
    let said = |i: usize| Utterance {
        speaker: Speaker::Me,
        start_ms: i as i64 * 1_000,
        end_ms: i as i64 * 1_000 + 900,
        text: format!("Line {i} of {id} is about the budget and the plan. ").repeat(16),
        words: Vec::new(),
    };
    let transcript = Transcript {
        meeting_id: id.into(),
        model: "fake".into(),
        created_unix_ms: 0,
        utterances: (0..sections * 10).map(said).collect(),
    };
    store.finish_job(&job, &transcript).unwrap();
}

fn state(store: &Store, id: &str) -> (JobState, Option<String>) {
    let notes = store.notes(id).unwrap().unwrap();
    (notes.state, notes.error)
}

fn wait_for(what: &str, done: impl Fn() -> bool) {
    let begun = Instant::now();
    while !done() {
        assert!(begun.elapsed() < Duration::from_secs(20), "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn contents(data_dir: &Path, id: &str) -> String {
    open(data_dir).notes(id).unwrap().unwrap().content.expect("no notes")
}

#[test]
fn a_recording_gets_its_notes_right_after_the_transcript() {
    let folder = tempfile::tempdir().unwrap();
    let model = Model::start(Duration::ZERO);
    use_model(&mut open(folder.path()), &model.address);
    record(folder.path(), "a", 16);
    finish(folder.path(), &[]);
    let notes = contents(folder.path(), "a");
    assert!(notes.contains("Overview") && notes.contains("Decision"), "{notes}");
    assert_eq!(model.count(), 4);
}

#[test]
fn killing_the_engine_costs_one_answer_at_most() {
    let model = Model::start(Duration::from_millis(40));
    let clean = tempfile::tempdir().unwrap();
    let mut store = open(clean.path());
    use_model(&mut store, &model.address);
    talk(&mut store, "a", 6);
    finish(clean.path(), &[]);
    let needed = model.count();
    assert!(needed > 10, "too few questions to interrupt: {needed}");

    let model = Model::start(Duration::from_millis(40));
    let folder = tempfile::tempdir().unwrap();
    let mut store = open(folder.path());
    use_model(&mut store, &model.address);
    talk(&mut store, "a", 6);
    let mut kills = 0;
    for wait in [150, 260, 330, 410] {
        let mut engine = engine(folder.path(), &[]);
        std::thread::sleep(Duration::from_millis(wait));
        kills += usize::from(engine.try_wait().unwrap().is_none());
        engine.kill().unwrap();
        engine.wait().unwrap();
    }
    assert!(kills > 1, "too fast to kill anything");
    finish(folder.path(), &[]);
    assert_eq!(contents(folder.path(), "a"), contents(clean.path(), "a"));

    let mut times = HashMap::<String, usize>::new();
    for question in model.asked.lock().unwrap().iter() {
        *times.entry(question.clone()).or_default() += 1;
    }
    assert_eq!(times.len(), needed);
    assert!(model.count() <= needed + kills, "{} for {needed}, {kills} kills", model.count());
}

#[test]
fn nothing_more_is_sent_once_it_is_turned_off() {
    let model = Model::start(Duration::from_millis(100));
    let folder = tempfile::tempdir().unwrap();
    let mut store = open(folder.path());
    use_model(&mut store, &model.address);
    talk(&mut store, "a", 6);
    let mut engine = engine(folder.path(), &[]);
    wait_for("some questions", || model.count() >= 3);
    store.save_settings(&Settings::default()).unwrap();
    let asked = model.count();
    assert!(engine.wait().unwrap().success());
    assert!(model.count() <= asked + 1, "{} more", model.count() - asked);
    assert_eq!(store.notes("a").unwrap(), None);
}

#[test]
fn another_model_gets_the_rest_of_the_work() {
    let (first, second) = (Model::start(Duration::from_millis(100)), Model::start(Duration::ZERO));
    let folder = tempfile::tempdir().unwrap();
    let mut store = open(folder.path());
    use_model(&mut store, &first.address);
    talk(&mut store, "a", 6);
    let mut engine = engine(folder.path(), &[]);
    wait_for("some questions", || first.count() >= 3);
    use_model(&mut store, &second.address);
    let asked = first.count();
    assert!(engine.wait().unwrap().success());
    assert!(first.count() <= asked + 1);
    assert!(second.count() > 5);
    assert_eq!(state(&store, "a").0, JobState::Done);
}

#[test]
fn deleting_a_meeting_during_its_notes_harms_no_other() {
    let model = Model::start(Duration::from_millis(50));
    let folder = tempfile::tempdir().unwrap();
    let mut store = open(folder.path());
    use_model(&mut store, &model.address);
    talk(&mut store, "a", 6);
    talk(&mut store, "b", 1);
    let mut engine = engine(folder.path(), &[]);
    wait_for("some questions", || model.count() >= 3);
    store.delete("a").unwrap();
    assert!(engine.wait().unwrap().success(), "the engine must carry on");
    assert_eq!(store.notes("a").unwrap(), None);
    assert_eq!(state(&store, "b").0, JobState::Done);
}

#[test]
fn a_transcription_goes_first_and_the_notes_continue() {
    let model = Model::start(Duration::from_millis(50));
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    record(elsewhere.path(), "b", 2);
    let mut store = open(folder.path());
    use_model(&mut store, &model.address);
    talk(&mut store, "a", 6);
    let mut engine = engine(folder.path(), &[]);
    wait_for("some questions", || model.count() >= 3);
    let recordings = folder.path().join("recordings");
    std::fs::create_dir_all(&recordings).unwrap();
    std::fs::rename(elsewhere.path().join("recordings/b"), recordings.join("b")).unwrap();
    store.import(&recordings, "fake").unwrap();
    wait_for("the transcript", || store.transcript("b").unwrap().is_some());
    assert_ne!(state(&store, "a").0, JobState::Done, "it had to wait for the notes");
    assert!(engine.wait().unwrap().success());
    assert_eq!(state(&store, "a").0, JobState::Done);
}

#[test]
fn notes_wait_for_a_server_that_is_not_running() {
    // Free, but nobody listens yet.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    drop(listener);
    let folder = tempfile::tempdir().unwrap();
    let mut store = open(folder.path());
    use_model(&mut store, &format!("http://{address}"));
    talk(&mut store, "a", 1);
    for _ in 0..6 {
        finish(folder.path(), &[]);
        let (state, error) = state(&store, "a");
        assert_eq!(state, JobState::Queued);
        assert!(error.unwrap().contains("cannot be reached"));
        // Asks for another try at once.
        use_model(&mut store, &format!("http://{address}"));
    }
    let _model = Model::listen(TcpListener::bind(address).unwrap(), Duration::ZERO);
    finish(folder.path(), &[]);
    assert_eq!(state(&store, "a"), (JobState::Done, None));
}
