//! A live line to an engine: what a person can do with an agent beside sending it a message and waiting.
//!
//! It is opt-in. A caller that puts a [`Line`] into [`crate::WorkerTask::live`] gets the two-way protocol of the
//! engine (Claude Code's streamed input, Codex's app server, ACP) and finds the handle in the line as soon as the
//! engine answers. Without one, an adapter works as it always did: bots and runs are not touched by this.

use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// What this engine, in this version, can do. A screen offers only what is true here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Offers {
    /// A message can reach the agent while it works.
    pub steer: bool,
    /// It can ask the person questions with choices.
    pub questions: bool,
    /// A command or an edit can wait for a yes.
    pub approvals: bool,
    pub compact: bool,
    /// The conversation can go on from an earlier message, in a session of its own.
    pub fork: bool,
}

/// How full the context is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextUse {
    pub used: u64,
    /// `None` when the engine does not say how much fits.
    pub window: Option<u64>,
}

/// A line of the agent's own to-do list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub state: StepState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepState {
    Waiting,
    Doing,
    Done,
}

/// A question to the person, with the choices the agent offers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    /// The engine's own name for it, which its answer has to carry.
    pub id: String,
    pub title: String,
    pub text: String,
    pub choices: Vec<Choice>,
    pub several: bool,
    /// The person may write something else.
    pub free: bool,
    /// The answer is a secret: it is not shown while typed and never kept.
    pub secret: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub about: String,
}

/// What the person said to one [`Question`]: labels of choices, or their own words.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub id: String,
    pub words: Vec<String>,
}

/// A command or a skill of the engine itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub about: String,
    /// What comes after it, as the engine words it.
    pub hint: String,
    pub skill: bool,
}

/// A model as the engine lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub about: String,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub standard: bool,
}

/// The handle. Every call may come while a turn runs, from any task, and never waits for that turn.
/// A call the engine does not know is an error that says so in a plain sentence.
#[async_trait]
pub trait Live: Send + Sync {
    fn offers(&self) -> Offers;

    /// Give the agent a message while it works. An error means it did not get it: then the caller sends it as the next
    /// message. Never both, and never neither.
    async fn steer(&self, text: String) -> anyhow::Result<()>;

    /// Ask the engine to stop this turn. The turn then ends by itself, and the session stays usable.
    async fn interrupt(&self) -> anyhow::Result<()>;

    /// Make the conversation shorter. Only between turns.
    async fn compact(&self) -> anyhow::Result<()>;

    async fn context(&self) -> anyhow::Result<ContextUse>;

    async fn commands(&self) -> anyhow::Result<Vec<Command>>;

    async fn models(&self) -> anyhow::Result<Vec<Model>>;

    /// A new session that remembers everything up to `mark`, an earlier [`crate::HarnessEvent::Mark`]. Returns its id, to resume by.
    async fn fork(&self, mark: &str) -> anyhow::Result<String>;

    /// Limits of the account as the engine reports them, untranslated. `Null` when it does not.
    async fn limits(&self) -> anyhow::Result<Value>;
}

/// Where an adapter puts the handle once the engine has answered.
#[derive(Clone, Default)]
pub struct Line(Arc<tokio::sync::watch::Sender<Option<Arc<dyn Live>>>>);

impl Line {
    pub fn set(&self, live: Option<Arc<dyn Live>>) {
        self.0.send_replace(live);
    }

    pub fn get(&self) -> Option<Arc<dyn Live>> {
        self.0.borrow().clone()
    }

    /// Told of every handle that comes or goes.
    pub fn watch(&self) -> tokio::sync::watch::Receiver<Option<Arc<dyn Live>>> {
        self.0.subscribe()
    }
}

impl std::fmt::Debug for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Line({})", if self.get().is_some() { "open" } else { "closed" })
    }
}
