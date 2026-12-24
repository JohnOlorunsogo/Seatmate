//! Writes the summary and minutes of a meeting with a language model of the user's choice: on
//! this Mac through LM Studio or Ollama, or online with their own key.

mod address;
mod client;
mod minutes;
mod write;

use serde::{Deserialize, Serialize};

pub use address::{Address, Place};
pub use client::Client;
pub use minutes::{About, minutes};
pub use write::{Ask, Desk, Question, sample, write};

/// A key and the only place it may be sent to.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Key {
    pub origin: String,
    pub secret: String,
}

/// What a meeting came to. Every item says where in the recording it comes from.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Notes {
    pub overview: String,
    pub highlights: Vec<Item>,
    pub topics: Vec<Topic>,
    pub decisions: Vec<Item>,
    pub actions: Vec<Action>,
    /// Left open.
    pub questions: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub text: String,
    /// Missing if the model gave no line that exists.
    pub start_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    pub title: String,
    pub points: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Action {
    pub text: String,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub start_ms: Option<i64>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Address(String),
    /// Nobody answers. Later somebody may.
    #[error("{0} cannot be reached")]
    Unreachable(String),
    #[error("{0} does not accept the key")]
    Key(String),
    #[error("{0}")]
    Model(String),
    /// The question or the answer does not fit.
    #[error("the model cannot take in enough text at once")]
    Full,
    /// Worth another try.
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    Refused(String),
    #[error("the model's answer was not usable")]
    Unreadable,
}
