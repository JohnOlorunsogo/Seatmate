use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use super::*;

type Requests = Arc<Mutex<Vec<(String, Option<String>, Value)>>>;

/// A server that answers each request with a status and a text. Returns its address and what it
/// was asked: path, key and body.
fn server(answer: impl Fn(&str, &Value) -> (u16, String) + Send + 'static) -> (String, Requests) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let requests = Requests::default();
    let seen = Arc::clone(&requests);
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = BufReader::new(stream.unwrap());
            let mut line = String::new();
            stream.read_line(&mut line).unwrap();
            let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
            let (mut length, mut key) = (0, None);
            loop {
                let mut header = String::new();
                stream.read_line(&mut header).unwrap();
                let Some((name, value)) = header.trim().split_once(": ") else { break };
                match name.to_lowercase().as_str() {
                    "content-length" => length = value.parse().unwrap(),
                    "authorization" => key = Some(value.to_owned()),
                    _ => {}
                }
            }
            let mut body = vec![0; length];
            stream.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let (status, text) = answer(&path, &body);
            seen.lock().unwrap().push((path, key, body));
            let length = text.len();
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {length}\r\nLocation: /elsewhere\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.get_mut().write_all((head + &text).as_bytes());
        }
    });
    (address, requests)
}

fn client(service: Service, address: &str, key: Option<&Key>) -> Client {
    let (address, model) = (address.into(), "m".into());
    Client::new(&Writer { service, address, model, automatic: true }, key).unwrap()
}

fn ask(client: &Client) -> Result<String, Error> {
    client.ask(&Question {
        system: "Be brief.",
        user: "Hello",
        schema: json!({ "type": "object" }),
    })
}

fn reply(text: &str) -> (u16, String) {
    let choice = json!({ "message": { "content": text }, "finish_reason": "stop" });
    (200, json!({ "choices": [choice], "usage": { "prompt_tokens": 9 } }).to_string())
}

#[test]
fn a_key_only_goes_to_its_own_server() {
    let (address, requests) = server(|_, _| reply("{}"));
    let secret = String::from("test-key");
    let own = Key { origin: address.clone(), secret: secret.clone() };
    let other = Key { origin: "https://api.example.com".into(), secret };
    ask(&client(Service::Other, &address, Some(&own))).unwrap();
    ask(&client(Service::Other, &address, Some(&other))).unwrap();
    let keys: Vec<_> = requests.lock().unwrap().iter().map(|request| request.1.clone()).collect();
    assert_eq!(keys, [Some("Bearer test-key".into()), None]);
}

#[test]
fn redirects_are_not_followed() {
    let (address, requests) = server(|_, _| (307, String::new()));
    let client = client(Service::Other, &address, None);
    for error in [ask(&client).unwrap_err(), client.models().unwrap_err()] {
        assert!(matches!(error, Error::Refused(_)), "{error}");
    }
    assert!(requests.lock().unwrap().iter().all(|request| request.0 != "/elsewhere"));
}

#[test]
fn simple_servers_get_simple_questions() {
    let (address, requests) = server(|_, body| {
        if body.get("response_format").is_some() {
            (400, r#"{"error": {"message": "response_format is not supported"}}"#.into())
        } else {
            reply("{}")
        }
    });
    let client = client(Service::Other, &address, None);
    ask(&client).unwrap();
    ask(&client).unwrap();
    // Full, plain, and then plain at once.
    assert_eq!(requests.lock().unwrap().len(), 3);
}

#[test]
fn failures_are_told_apart() {
    let long = "The prompt is greater than the context length";
    for (status, message, expected) in [
        (401, "bad key test-key", "Key"),
        (404, "model 'm' not found", "Model"),
        (429, "slow down", "Busy"),
        (503, "loading", "Busy"),
        (400, long, "Full"),
        (500, long, "Full"),
        (418, "teapot", "Refused"),
    ] {
        let text = json!({ "error": { "message": message } }).to_string();
        let (address, _) = server(move |_, _| (status, text.clone()));
        let error = ask(&client(Service::Other, &address, None)).unwrap_err();
        assert!(format!("{error:?}").starts_with(expected), "{status}: {error:?}");
        // What a server says about a key stays out of the database and the window.
        assert!(!error.to_string().contains("test-key"));
    }
    let (address, _) = server(|_, _| (200, "<html>Welcome</html>".into()));
    let error = ask(&client(Service::Other, &address, None)).unwrap_err();
    assert!(matches!(error, Error::Refused(_)), "{error}");

    let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let error = ask(&client(Service::Other, &format!("http://{free}"), None)).unwrap_err();
    assert!(matches!(error, Error::Unreachable(_)), "{error}");
}

#[test]
fn silently_shortened_text_is_noticed() {
    let (address, _) = server(|_, _| reply("{}"));
    let client = client(Service::Other, &address, None);
    let user = "word ".repeat(1_000);
    let question = Question { system: "", user: &user, schema: json!({}) };
    assert!(matches!(client.ask(&question), Err(Error::Full)));
}

#[test]
fn ollama_is_given_enough_room() {
    let (address, requests) = server(|path, _| match path {
        "/api/tags" => {
            let models = json!([{ "name": "m:latest" }, { "name": "nomic-embed-text:latest" }]);
            (200, json!({ "models": models }).to_string())
        }
        _ => {
            let message = json!({ "content": "{}" });
            let answer =
                json!({ "message": message, "done_reason": "stop", "prompt_eval_count": 9 });
            (200, answer.to_string())
        }
    });
    let mut client = client(Service::Ollama, &address, None);
    assert_eq!(client.models().unwrap(), ["m:latest"]);
    client.prepare().unwrap();
    assert_eq!(client.section_chars(), LOCAL_SECTION);
    ask(&client).unwrap();
    let requests = requests.lock().unwrap();
    let (path, _, body) = requests.last().unwrap();
    assert_eq!(path, "/api/chat");
    assert_eq!(body["options"]["num_ctx"], OLLAMA_CONTEXT);
    assert_eq!((&body["think"], &body["stream"]), (&json!(false), &json!(false)));
    assert_eq!(body["format"]["type"], "object");
}

#[test]
fn a_missing_model_is_noticed_before_lm_studio_picks_another() {
    let (address, _) = server(|_, _| (200, json!({ "data": [{ "id": "other" }] }).to_string()));
    let error = client(Service::LmStudio, &address, None).prepare().unwrap_err();
    assert!(matches!(error, Error::Model(_)), "{error}");
}

#[test]
fn lm_studio_says_how_much_fits() {
    let (address, _) = server(|path, _| match path {
        "/v1/models" => (200, json!({ "data": [{ "id": "m" }] }).to_string()),
        "/api/v1/models" => {
            let loaded = json!([{ "config": { "context_length": 4_096 } }]);
            (200, json!({ "models": [{ "key": "m", "loaded_instances": loaded }] }).to_string())
        }
        _ => reply("{}"),
    });
    let mut client = client(Service::LmStudio, &address, None);
    client.prepare().unwrap();
    assert!((2_000..6_000).contains(&client.section_chars()), "{}", client.section_chars());
}
