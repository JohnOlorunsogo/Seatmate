//! Drives the real app in its real window, with the real recorder and simulated sound.
//! Needs the screens: `npm run build` in apps/desktop first.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use objc2::msg_send;
use objc2::runtime::AnyObject;
use objc2_foundation::NSRect;
use seatmate_proto::send;
use seatmate_session::{Event, Info, Recording, SAMPLE_RATE, TrackId};
use seatmate_store::{Meeting, Settings, Speaker, Store, Transcript, Utterance};
use tauri::{AppHandle, Manager};

const LINES: [(Speaker, i64, &str); 4] = [
    (Speaker::Me, 1_000, "Shall we start with the budget?"),
    (Speaker::Others, 6_000, "Tundi has the numbers."),
    (Speaker::Me, 11_000, "Then he goes first."),
    (Speaker::Others, 16_000, "Four percent over, mostly fuel."),
];

fn main() {
    let data = std::env::temp_dir().join(format!("smw{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    // SAFETY: no other thread exists yet.
    unsafe { std::env::set_var("SEATMATE_DATA_DIR", &data) };
    prepare(&data);
    let recorder = Recorder::launch();

    let (done, result) = mpsc::channel();
    let store = data.join("seatmate.db");
    let app =
        seatmate_desktop::build("none".into(), move_aside, Box::<Keys>::default(), move |handle| {
            // Stay out of the way of whoever is using this computer.
            let _ = handle.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let window = Window(handle.clone());
            std::thread::spawn(move || {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    use_the_app(&window, &store);
                }));
                let failed = outcome.is_err();
                done.send(outcome).unwrap();
                if failed {
                    window.0.exit(1);
                }
            });
        });
    app.unwrap().run_return(seatmate_desktop::handle_event);

    let outcome = result.recv_timeout(Duration::from_secs(5)).expect("the app quit by itself");
    let still_recording = send(seatmate_proto::Command::Status).unwrap().recording;
    drop(recorder);
    let _ = std::fs::remove_dir_all(&data);
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    assert_eq!(still_recording, None, "quitting must end the recording");
    println!("window test passed");
}

/// Stands in for the Keychain.
#[derive(Default)]
struct Keys(Mutex<HashMap<String, String>>);

impl seatmate_desktop::Keys for Keys {
    fn get(&self, origin: &str) -> anyhow::Result<Option<String>> {
        Ok(self.0.lock().unwrap().get(origin).cloned())
    }

    fn set(&self, origin: &str, secret: Option<&str>) -> anyhow::Result<()> {
        let mut keys = self.0.lock().unwrap();
        match secret {
            Some(secret) => keys.insert(origin.into(), secret.into()),
            None => keys.remove(origin),
        };
        Ok(())
    }
}

/// Stands in for the Trash.
fn move_aside(folder: &Path) -> anyhow::Result<()> {
    let trash = seatmate_proto::data_dir()?.join("trash");
    std::fs::create_dir_all(&trash)?;
    Ok(std::fs::rename(folder, trash.join(folder.file_name().unwrap()))?)
}

fn use_the_app(window: &Window, store: &Path) {
    // Without a speech model, Setup comes first.
    window.wait("setup", "document.querySelector('.setup')");
    the_name_stands_beside_the_window_buttons(window);
    window.run(
        "window.refused = [];
         addEventListener('securitypolicyviolation', (e) => refused.push(e.blockedURI))",
    );
    window.click("Budget");
    window.wait("the transcript", "document.querySelectorAll('.transcript li').length === 4");
    window.wait("the title", "document.querySelector('h1 input').value === 'Budget'");

    // Click a line: the real recording plays from there. Muted, but otherwise as usual.
    window.wait("the audio", "document.querySelector('audio').duration > 0");
    window.run("document.querySelector('audio').muted = true");
    let length = window.ask("document.querySelector('audio').duration");
    assert_eq!(length, "20");
    window.run("document.querySelectorAll('.transcript li')[2].click()");
    window.wait(
        "playback from the line",
        "document.querySelector('audio').currentTime > 11.5 && !document.querySelector('audio').paused",
    );
    let current = "document.querySelector('.transcript [aria-current]')?.dataset.start";
    assert_eq!(window.ask(current), "\"11000\"");
    // Moving far ahead makes the player ask for another part of the file.
    window.run(
        "document.querySelector('audio').pause(); document.querySelector('audio').currentTime = 18",
    );
    window.wait("the last line", &format!("{current} === '16000'"));
    assert_eq!(window.ask("document.querySelector('audio').error"), "null");

    // Correct a name, and find it.
    window.run("document.querySelectorAll('.transcript .edit')[1].click()");
    window.wait("the editor", "document.querySelector('.transcript textarea')");
    window.type_into(".transcript textarea", "Tunde has the numbers.");
    window.press(".transcript textarea", "Enter");
    window.wait("the correction", "document.body.innerText.includes('Tunde has the numbers.')");
    let store = Store::open(store).unwrap();
    let text = |line: usize| store.transcript("a").unwrap().unwrap().utterances[line].text.clone();
    assert_eq!(text(1), "Tunde has the numbers.");
    window.run("document.querySelectorAll('.transcript .edit')[0].click()");
    window.wait("the editor", "document.querySelector('.transcript textarea')");
    window.type_into(".transcript textarea", "nonsense");
    window.press(".transcript textarea", "Escape");
    window.wait("the editor to close", "!document.querySelector('.transcript textarea')");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(text(0), LINES[0].2, "Escape must not save");

    window.type_into("input[type=search]", "tunde");
    window.wait("the search result", "document.querySelector('.hit mark')?.innerText === 'Tunde'");
    window.run("document.querySelector('.hit').click()");
    window.wait("the line found", &format!("{current} === '6000'"));
    window.type_into("input[type=search]", "");

    window.type_into("h1 input", "Budget with Tunde");
    window.run("document.querySelector('h1 input').blur()");
    window.wait(
        "the new title",
        "document.querySelector('.meeting strong').innerText === 'Budget with Tunde'",
    );

    summarise(window, &store);

    // The sound check, with both simulated devices audible.
    window.click("Setup");
    window.click("Check the sound");
    window.wait("the sound check", "document.querySelectorAll('.setup li.done').length === 2");

    // Record: only after the question about consent.
    window.click("Record a meeting");
    window.wait("the consent question", "document.querySelector('dialog[open]')");
    assert_eq!(recording(), None);
    window.click("Everyone agreed");
    window.wait("the live levels", "document.querySelectorAll('.lanes rect.others').length > 6");
    window.wait("the timer", "document.querySelector('.timer').innerText === '0:02'");
    window.click("Stop recording");
    window.wait("the new meeting", "document.querySelectorAll('.meeting').length === 2");
    window.wait(
        "its page",
        "document.querySelector('article')?.innerText.includes('everyone agreed')",
    );
    assert_eq!(recording(), None);
    window.wait("its audio", "document.querySelector('audio').duration > 2");
    window.wait("the hint", "document.querySelector('article').innerText.includes('speech model')");

    // Delete the new meeting: only after a question, and it does not come back.
    let folders = |name: &str| {
        let folder = seatmate_proto::data_dir().unwrap().join(name);
        std::fs::read_dir(folder).map_or(0, Iterator::count)
    };
    window.run("document.querySelector('.delete').click()");
    window
        .wait("the question", "document.querySelector('dialog h2')?.innerText.includes('Delete')");
    window.click("Cancel");
    window.wait("the question to close", "!document.querySelector('dialog')");
    assert_eq!((folders("recordings"), folders("trash")), (2, 0));
    window.run("document.querySelector('.delete').click()");
    window.wait("the question again", "document.querySelector('dialog')");
    window.run("document.querySelector('dialog .primary').click()");
    window.wait("one meeting", "document.querySelectorAll('.meeting').length === 1");
    window.wait(
        "the other meeting",
        "document.querySelector('h1 input')?.value === 'Budget with Tunde'",
    );
    assert_eq!((folders("recordings"), folders("trash")), (1, 1));
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(store.meetings().unwrap().len(), 1, "the deleted meeting came back");
    assert_eq!(window.ask("document.querySelectorAll('.meeting').length"), "1");

    // Quitting during a recording asks first.
    window.click("Record a meeting");
    window.click("only me");
    window.wait("the second recording", "document.querySelector('.timer')");
    seatmate_desktop::on_menu(&window.0, "quit");
    window.click("Keep recording");
    window.wait("the question to close", "!document.querySelector('dialog')");
    assert!(recording().is_some());
    assert_eq!(window.ask("refused"), "[]", "the page tried to load something it must not");
    seatmate_desktop::on_menu(&window.0, "quit");
    window.click("Stop and quit");
}

/// Chooses a language model and gets a summary. The test plays both the model and the engine.
fn summarise(window: &Window, store: &Store) {
    let (address, keys) = language_model();
    window.run("document.querySelector('.views button').click()");
    window.click("Choose a model");
    window.wait("the choice", "document.querySelector('.choice input:checked')");
    window.run("document.querySelectorAll('.choice input')[3].click()");
    window.wait("the form", "document.querySelector('#address')");
    window.type_into("#address", &address);
    window.type_into("#key", "test-key");
    window.wait("where it goes", "document.querySelector('.where').innerText.includes('stay on')");
    window.type_into("#address", "https://api.example.com");
    window
        .wait("the warning", "document.querySelector('.away')?.innerText.includes('example.com')");
    assert!(keys.lock().unwrap().is_empty(), "a key was sent before anybody asked for it");
    window.type_into("#address", &address);
    window.click("Show models");
    window.wait("the models", "document.querySelectorAll('#model option').length === 3");
    window.run(
        "{ const list = document.querySelector('#model'); list.value = 'one';
           list.dispatchEvent(new Event('change', { bubbles: true })) }",
    );
    window.click("Save");
    window.wait("the trial", "document.querySelector('.setup').innerText.includes('It works')");
    let writer = store.settings().unwrap().writer.unwrap();
    assert_eq!((writer.address, writer.model.as_str()), (address, "one"));
    let keys = keys.lock().unwrap().clone();
    assert!(keys.len() >= 2 && keys.iter().all(|key| key == "Bearer test-key"), "{keys:?}");
    assert_eq!(window.ask("document.querySelector('#key').value"), "\"\"");

    edit_fillers(window, store);

    window.click("Budget with Tunde");
    window.wait("the views", "document.querySelector('.views')");
    window.run("document.querySelector('.views button').click()");
    window.click("Write summary");
    window.wait("the queue", "document.querySelector('.notes').innerText.includes('next in line')");
    assert_eq!(store.next_notes(i64::MAX).unwrap(), Some(("a".into(), 1)));
    store.set_notes_progress("a", 1, 3).unwrap();
    window.wait("the progress", "document.querySelector('.notes progress')?.value === 1");
    let written = r#"{"overview": "Fuel costs more.", "decisions": [{"text": "Tunde goes first.", "start_ms": 11000}]}"#;
    store.finish_notes("a", written, "one").unwrap();
    window.wait(
        "the summary",
        "document.querySelector('.overview')?.innerText === 'Fuel costs more.'",
    );
    window.run("document.querySelector('audio').muted = true");
    window.run("document.querySelector('.notes li .time').click()");
    window.wait("playback", "document.querySelector('audio').currentTime > 11.2");
    window.run("document.querySelector('audio').pause()");
    window.click("Minutes");
    window.wait("the minutes", "document.querySelector('#attendees')");
    window.type_into("#attendees", "Tunde, Amaka");
    window.run("document.querySelector('#attendees').blur()");
    window
        .wait("the names", "document.querySelector('#attendees').defaultValue === 'Tunde, Amaka'");
    assert_eq!(store.meeting("a").unwrap().unwrap().attendees.as_deref(), Some("Tunde, Amaka"));
}

/// The window has no title bar: macOS draws its three buttons on top of the page.
fn the_name_stands_beside_the_window_buttons(window: &Window) {
    let (send, receive) = mpsc::channel();
    let webview = window.0.get_webview_window("main").unwrap();
    let main = webview.clone();
    let measure = move || {
        let window = main.ns_window().unwrap().cast::<AnyObject>();
        // SAFETY: this runs on the main thread, and the window outlives it. Button 2 is the
        // rightmost, for zooming.
        let (button, page) = unsafe {
            let button: *mut AnyObject = msg_send![window, standardWindowButton: 2_usize];
            let bounds: NSRect = msg_send![button, bounds];
            let nowhere = std::ptr::null_mut::<AnyObject>();
            let button: NSRect = msg_send![button, convertRect: bounds, toView: nowhere];
            let page: *mut AnyObject = msg_send![window, contentView];
            let page: NSRect = msg_send![page, frame];
            (button, page)
        };
        let middle = page.size.height - button.origin.y - button.size.height / 2.0;
        send.send((button.origin.x + button.size.width, middle)).unwrap();
    };
    webview.run_on_main_thread(measure).unwrap();
    let (right, middle) = receive.recv_timeout(Duration::from_secs(5)).unwrap();
    let logo = |side: &str| -> f64 {
        let place =
            format!("document.querySelector('.brand .mark').getBoundingClientRect().{side}");
        window.ask(&place).parse().unwrap()
    };
    let (left, center) = (logo("left"), f64::midpoint(logo("top"), logo("bottom")));
    println!("window buttons end at {right}, {middle}; the logo starts at {left}, {center}");
    assert!((6.0..20.0).contains(&(left - right)), "buttons end at {right}, logo at {left}");
    assert!((middle - center).abs() < 1.5, "buttons at {middle}, logo at {center}");
}

/// Adds to the list of filler words, takes from it, and goes back to the original.
fn edit_fillers(window: &Window, store: &Store) {
    let words = || store.settings().unwrap().fillers;
    let wait = |what: &str, done: &dyn Fn(&[String]) -> bool| {
        let begun = Instant::now();
        while !done(&words()) {
            assert!(begun.elapsed() < Duration::from_secs(10), "{what}: {:?}", words());
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    let add = |text: &str| {
        window.type_into(".words input", text);
        window.wait("the button", "document.querySelector('.words form button:enabled')");
        window.run("document.querySelector('.words form button').click()");
    };
    let has = |words: &[String], word: &str| words.iter().any(|other| other == word);
    add("Basically, sort of");
    wait("two more", &|words| has(words, "Basically") && has(words, "sort of"));
    // Two changes in a row must both count.
    window.run(
        "document.querySelector('[aria-label=\"Remove um\"]').click();
         setTimeout(() => document.querySelector('[aria-label=\"Remove uh\"]').click(), 0)",
    );
    wait("two fewer", &|words| !has(words, "um") && !has(words, "uh") && has(words, "Basically"));
    add("like");
    wait("a word that moves", &|words| has(words, "like"));
    assert!(!store.settings().unwrap().comma_fillers.contains(&"like".into()));
    window.click("Restore the original list");
    let usual = Settings::default();
    wait("the original", &|words| words == usual.fillers);
    let saved = store.settings().unwrap();
    assert_eq!(saved.comma_fillers, usual.comma_fillers);
    assert!(saved.writer.is_some(), "the language model must stay");
}

type Seen = Arc<Mutex<Vec<String>>>;

/// A server with two language models. Returns its address and the keys it was given.
fn language_model() -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let keys = Seen::default();
    let seen = Arc::clone(&keys);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                stream.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                match line.trim().split_once(": ") {
                    Some((name, value)) if name.eq_ignore_ascii_case("authorization") => {
                        seen.lock().unwrap().push(value.into());
                    }
                    Some((name, value)) if name.eq_ignore_ascii_case("content-length") => {
                        length = value.parse().unwrap();
                    }
                    _ => {}
                }
                head += &line;
            }
            stream.read_exact(&mut vec![0; length]).unwrap();
            let reply = if head.contains("/models") {
                r#"{"data": [{"id": "one"}, {"id": "two"}, {"id": "text-embedding"}]}"#
            } else {
                r#"{"choices": [{"message": {"content": "{}"}, "finish_reason": "stop"}]}"#
            };
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply.len()
            );
            stream.get_mut().write_all((head + reply).as_bytes()).unwrap();
        }
    });
    (address, keys)
}

fn recording() -> Option<String> {
    send(seatmate_proto::Command::Status).unwrap().recording.map(|recording| recording.id)
}

struct Window(AppHandle);

impl Window {
    /// The value of an expression, as JSON.
    fn ask(&self, expression: &str) -> String {
        // Catching errors here gives a readable failure instead of silence.
        let script = format!(
            "(() => {{ try {{ return {expression} }} catch (e) {{ return String(e) }} }})()"
        );
        let begun = Instant::now();
        loop {
            let (send, receive) = mpsc::channel();
            let window = self.0.get_webview_window("main").unwrap();
            window.eval_with_callback(&script, move |value| drop(send.send(value))).unwrap();
            // Until the page has loaded, questions are dropped without an answer.
            match receive.recv_timeout(Duration::from_secs(5)) {
                Ok(value) if !value.is_empty() => return value,
                _ => assert!(begun.elapsed() < Duration::from_secs(20), "the window is silent"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn run(&self, script: &str) {
        self.0.get_webview_window("main").unwrap().eval(script).unwrap();
    }

    fn wait(&self, what: &str, condition: &str) {
        let begun = Instant::now();
        while self.ask(&format!("({condition}) ? 'yes' : 'no'")) != "\"yes\"" {
            if begun.elapsed() > Duration::from_secs(15) {
                let page = self.ask("document.body.innerText");
                panic!("waited too long for {what}. The window shows: {page}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn click(&self, label: &str) {
        let button = format!(
            "[...document.querySelectorAll('button:enabled')].find((b) => b.innerText.includes('{label}'))"
        );
        self.wait(label, &button);
        self.run(&format!("{button}.click()"));
    }

    /// Changes a field the way typing does, which React notices.
    fn type_into(&self, field: &str, text: &str) {
        self.run(&format!(
            "{{ const field = document.querySelector('{field}'); field.focus();
                Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), 'value').set.call(field, '{text}');
                field.dispatchEvent(new Event('input', {{ bubbles: true }})) }}"
        ));
    }

    fn press(&self, field: &str, key: &str) {
        self.run(&format!(
            "document.querySelector('{field}').dispatchEvent(new KeyboardEvent('keydown', {{ key: '{key}', bubbles: true }}))"
        ));
    }
}

/// A transcribed meeting of 20 seconds.
fn prepare(data: &Path) {
    let info = Info {
        format: 1,
        id: "a".into(),
        started_unix_ms: 1_790_000_000_000,
        started_host_ns: 0,
        boot_id: String::new(),
        consent: None,
    };
    let recording = Recording::create(&data.join("recordings/a"), info).unwrap();
    let mut log = recording.event_log().unwrap();
    for (track, hz) in [(TrackId::Mic, 300.0), (TrackId::System, 700.0)] {
        let step = TAU * hz / SAMPLE_RATE as f32;
        let tone: Vec<f32> = (0..20 * SAMPLE_RATE).map(|i| 0.1 * (step * i as f32).sin()).collect();
        let mut writer = recording.start_segment(&mut log, track, 0, 0, 0).unwrap();
        writer.push(&tone).unwrap();
        writer.finish().unwrap();
    }
    log.append(&Event::Stopped { at: 0, reason: "user".into() }).unwrap();

    let mut store = Store::open(&data.join("seatmate.db")).unwrap();
    let meeting = Meeting {
        id: "a".into(),
        directory: "a".into(),
        title: Some("Budget".into()),
        attendees: None,
        started_unix_ms: 1_790_000_000_000,
        duration_ms: 20_000,
        interrupted: false,
        consent: None,
    };
    store.save_meeting(&meeting).unwrap();
    store.enqueue("a", seatmate_models::DEFAULT, false).unwrap();
    let job = store.next_job(0).unwrap().unwrap();
    let utterances = LINES.map(|(speaker, start_ms, text)| Utterance {
        speaker,
        start_ms,
        end_ms: start_ms + 3_000,
        text: text.into(),
        words: Vec::new(),
    });
    let transcript = Transcript {
        meeting_id: "a".into(),
        model: seatmate_models::DEFAULT.into(),
        created_unix_ms: 0,
        utterances: utterances.into(),
    };
    store.finish_job(&job, &transcript).unwrap();
}

struct Recorder(Child);

impl Recorder {
    fn launch() -> Self {
        let built = Command::new(env!("CARGO"))
            .args(["build", "--quiet", "-p", "seatmate-recorder", "--example", "fake_recorder"])
            .status()
            .unwrap();
        assert!(built.success());
        let test = std::env::current_exe().unwrap();
        let program: PathBuf = test.parent().unwrap().with_file_name("examples/fake_recorder");
        let recorder = Self(Command::new(program).spawn().unwrap());
        let begun = Instant::now();
        while send(seatmate_proto::Command::Status).is_err() {
            assert!(begun.elapsed() < Duration::from_secs(10), "the recorder does not start");
            std::thread::sleep(Duration::from_millis(50));
        }
        recorder
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
