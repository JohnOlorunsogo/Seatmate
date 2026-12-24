use std::cell::Cell;
use std::time::Duration;

use seatmate_store::{Service, Writer};
use serde_json::{Value, json};
use ureq::Agent;

use crate::{Address, Ask, Error, Key, Place, Question};

/// A large model on a small computer may need this long for one section.
const LONGEST_ANSWER: Duration = Duration::from_secs(15 * 60);
const LONGEST_LOOKUP: Duration = Duration::from_secs(10);
/// What to ask Ollama for. By default it gives 4,096 tokens on many computers.
const OLLAMA_CONTEXT: u32 = 16_384;
/// For servers that do not say.
const USUAL_CONTEXT: u32 = 8_192;
/// Tokens for the instructions.
const INSTRUCTIONS: u32 = 900;
const LONGEST_REPLY: u32 = 3_000;
/// Small models lose track of longer sections, even if they fit.
const LOCAL_SECTION: usize = 8_000;
const ONLINE_SECTION: usize = 40_000;

pub struct Client {
    service: Service,
    model: String,
    address: Address,
    name: String,
    secret: Option<String>,
    agent: Agent,
    section_chars: usize,
    /// Tokens an answer may have, for servers on the own network.
    reply_tokens: Option<u32>,
    /// The server refuses the optional settings.
    plain: Cell<bool>,
}

impl Client {
    /// Uses the key only if it belongs to this address.
    pub fn new(writer: &Writer, key: Option<&Key>) -> Result<Self, Error> {
        let address = Address::of(writer)?;
        let mut config = Agent::config_builder()
            .http_status_as_error(false)
            // The key and the meeting go to the address the user gave, and nowhere else.
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent("Seatmate")
            .timeout_connect(Some(LONGEST_LOOKUP))
            .timeout_global(Some(LONGEST_ANSWER));
        if address.place != Place::Internet {
            config = config.proxy(None);
        }
        let name = match writer.service {
            Service::LmStudio => "LM Studio".into(),
            Service::Ollama => "Ollama".into(),
            Service::Other => address.host.clone(),
        };
        Ok(Self {
            service: writer.service,
            model: writer.model.trim().into(),
            secret: key.filter(|key| key.origin == address.origin).map(|key| key.secret.clone()),
            agent: config.build().into(),
            section_chars: ONLINE_SECTION,
            reply_tokens: None,
            plain: Cell::new(false),
            name,
            address,
        })
    }

    /// The models to choose from.
    pub fn models(&self) -> Result<Vec<String>, Error> {
        let (list, id) = match self.service {
            Service::Ollama => (self.get(&self.address.at("/api/tags"))?["models"].take(), "name"),
            _ => (self.get(&self.address.at("/models"))?["data"].take(), "id"),
        };
        let list = list.as_array().ok_or_else(|| self.refused("does not list its models"))?;
        let names = list.iter().filter_map(|model| model[id].as_str());
        // These turn text into numbers and cannot write.
        Ok(names.filter(|name| !name.contains("embed")).map(str::to_owned).collect())
    }

    /// Finds out how much the model can take in. Loads it if necessary.
    pub fn prepare(&mut self) -> Result<(), Error> {
        if self.model.is_empty() {
            return Err(Error::Model("no model is chosen".into()));
        }
        // LM Studio would silently use another model instead of a missing one. Online services
        // do not always list all of theirs, but do complain.
        if self.service != Service::Other {
            let known = self.models()?;
            let same =
                |name: &String| *name == self.model || *name == format!("{}:latest", self.model);
            if !known.iter().any(same) {
                return Err(Error::Model(format!("{} has no model {}", self.name, self.model)));
            }
        }
        if self.address.place == Place::Internet {
            return Ok(());
        }
        let context = match self.service {
            Service::LmStudio => match self.loaded_context() {
                Some(context) => context,
                None => {
                    self.chat("", "Say yes.", None, Some(1))?;
                    self.loaded_context().unwrap_or(USUAL_CONTEXT)
                }
            },
            Service::Ollama => OLLAMA_CONTEXT,
            Service::Other => USUAL_CONTEXT,
        };
        let reply = LONGEST_REPLY.min(context * 2 / 5);
        // Three characters per token is a careful guess for European languages.
        let room = context.saturating_sub(reply + INSTRUCTIONS) as usize * 3;
        self.section_chars = room.min(LOCAL_SECTION);
        self.reply_tokens = Some(reply);
        Ok(())
    }

    fn loaded_context(&self) -> Option<u32> {
        let models = self.get(&self.address.root("/api/v1/models")).ok()?["models"].take();
        let loaded = models.as_array()?.iter().filter(|model| model["key"] == self.model.as_str());
        let contexts = loaded
            .filter_map(|model| model["loaded_instances"].as_array())
            .flatten()
            .filter_map(|instance| instance["config"]["context_length"].as_u64());
        u32::try_from(contexts.min()?).ok()
    }

    fn chat(
        &self,
        system: &str,
        user: &str,
        schema: Option<&Value>,
        reply_tokens: Option<u32>,
    ) -> Result<String, Error> {
        let messages = json!([
            { "role": "system", "content": system },
            { "role": "user", "content": user },
        ]);
        if self.service == Service::Ollama {
            let mut body = json!({
                "model": self.model,
                "messages": messages,
                "stream": false,
                "think": false,
                "options": {
                    "num_ctx": OLLAMA_CONTEXT,
                    "num_predict": reply_tokens,
                    "temperature": 0.2,
                },
            });
            if let Some(schema) = schema {
                body["format"] = schema.clone();
            }
            let answer = self.post(&self.address.at("/api/chat"), &body)?;
            check_length(system, user, &answer["prompt_eval_count"], &answer["done_reason"])?;
            return Ok(answer["message"]["content"].as_str().unwrap_or_default().into());
        }

        let url = self.address.at("/chat/completions");
        let plain = json!({ "model": self.model, "messages": messages });
        let mut full = plain.clone();
        full["temperature"] = json!(0.2);
        if let Some(schema) = schema {
            full["response_format"] = json!({
                "type": "json_schema",
                "json_schema": { "name": "notes", "strict": true, "schema": schema },
            });
        }
        if let Some(tokens) = reply_tokens {
            full["max_tokens"] = json!(tokens);
        }
        if self.service == Service::LmStudio {
            // Thinking first takes several times as long.
            full["reasoning_effort"] = json!("none");
        }
        let answer = match self.post(&url, if self.plain.get() { &plain } else { &full }) {
            // Not every service and model knows every setting. The instructions alone will do.
            Err(Error::Refused(_)) if !self.plain.get() => {
                let answer = self.post(&url, &plain)?;
                self.plain.set(true);
                answer
            }
            answer => answer?,
        };
        let choice = &answer["choices"][0];
        check_length(system, user, &answer["usage"]["prompt_tokens"], &choice["finish_reason"])?;
        Ok(choice["message"]["content"].as_str().unwrap_or_default().into())
    }

    fn get(&self, url: &str) -> Result<Value, Error> {
        let mut request = self.agent.get(url).config().timeout_global(Some(LONGEST_LOOKUP)).build();
        if let Some(secret) = &self.secret {
            request = request.header("Authorization", format!("Bearer {secret}"));
        }
        self.read(request.call())
    }

    fn post(&self, url: &str, body: &Value) -> Result<Value, Error> {
        let mut request = self.agent.post(url).header("Content-Type", "application/json");
        if let Some(secret) = &self.secret {
            request = request.header("Authorization", format!("Bearer {secret}"));
        }
        self.read(request.send(body.to_string()))
    }

    fn read(
        &self,
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<Value, Error> {
        let lost = |error: ureq::Error| match error {
            ureq::Error::Timeout(ureq::Timeout::Connect | ureq::Timeout::Resolve)
            | ureq::Error::HostNotFound
            | ureq::Error::ConnectionFailed
            | ureq::Error::Io(_) => Error::Unreachable(self.name.clone()),
            ureq::Error::Timeout(_) => Error::Busy(format!("{} took too long", self.name)),
            other => self.refused(&format!("could not be used: {other}")),
        };
        let mut response = response.map_err(lost)?;
        let status = response.status().as_u16();
        let text = response.body_mut().read_to_string().map_err(lost)?;
        if (200..300).contains(&status) {
            return serde_json::from_str(&text)
                .map_err(|_| self.refused("did not answer like a language model server"));
        }
        let reason = reason(&text);
        let lower = reason.to_lowercase();
        Err(match status {
            401 | 403 => Error::Key(self.name.clone()),
            300..400 => self.refused("points to another address. Enter that one instead"),
            400 | 413 | 422 | 500
                if lower.contains("context") || lower.contains("too long") || status == 413 =>
            {
                Error::Full
            }
            404 if lower.contains("model") => Error::Model(format!("{}: {reason}", self.name)),
            408 | 429 | 500.. => Error::Busy(format!("{} answered {status}: {reason}", self.name)),
            _ => self.refused(&format!("answered {status}: {reason}")),
        })
    }

    fn refused(&self, what: &str) -> Error {
        Error::Refused(format!("{} {what}", self.name))
    }
}

impl Ask for Client {
    fn section_chars(&self) -> usize {
        self.section_chars
    }

    fn ask(&self, question: &Question<'_>) -> Result<String, Error> {
        self.chat(question.system, question.user, Some(&question.schema), self.reply_tokens)
    }
}

/// Some servers cut off what does not fit and say nothing.
fn check_length(system: &str, user: &str, seen: &Value, reason: &Value) -> Result<(), Error> {
    let chars = system.chars().count() + user.chars().count();
    let cut = seen.as_u64().is_some_and(|tokens| tokens > 0 && tokens * 8 < chars as u64);
    if cut || reason == "length" { Err(Error::Full) } else { Ok(()) }
}

/// The message in an error, whatever its form.
fn reason(text: &str) -> String {
    let parsed: Value = serde_json::from_str(text).unwrap_or_default();
    let found = [&parsed["error"]["message"], &parsed["error"], &parsed["message"]]
        .into_iter()
        .find_map(Value::as_str);
    let message = found.unwrap_or("no explanation");
    message.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

#[cfg(test)]
mod tests;
