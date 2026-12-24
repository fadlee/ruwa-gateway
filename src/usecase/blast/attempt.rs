//! Follows one Blast recipient through the normal send path (GOWA
//! `blastAttempt`): it reserves the resolved destination and remembers how
//! far the send got, so the worker knows whether the row may be retried.

use std::sync::{Arc, Mutex};

use crate::{
    error::{ApiError, ApiResult},
    storage::blast::BlastStore,
    wa::Jid,
};

pub const DUPLICATE_CODE: &str = "BLAST_DUPLICATE";
/// Marks an error raised before dispatch that leaves the row in the queue.
pub const HELD_CODE: &str = "BLAST_HELD";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Nothing has been handed to WhatsApp.
    Preparing,
    /// Written to the socket, or possibly so; no answer yet.
    Dispatched,
    Accepted,
    Refused,
}

#[derive(Clone)]
pub struct Attempt {
    store: BlastStore,
    blast_id: String,
    message_id: String,
    stage: Arc<Mutex<Stage>>,
}

tokio::task_local! {
    /// Set while a Blast recipient is dispatched.
    pub(crate) static ATTEMPT: Attempt;
}

impl Attempt {
    pub fn new(store: BlastStore, blast_id: &str, message_id: &str) -> Self {
        Self {
            store,
            blast_id: blast_id.to_owned(),
            message_id: message_id.to_owned(),
            stage: Arc::new(Mutex::new(Stage::Preparing)),
        }
    }

    /// The attempt this send belongs to, if a Blast started it.
    pub fn current() -> Option<Self> {
        ATTEMPT.try_with(Clone::clone).ok()
    }

    pub fn stage(&self) -> Stage {
        *self.stage.lock().expect("attempt stage")
    }

    pub fn set(&self, stage: Stage) {
        *self.stage.lock().expect("attempt stage") = stage;
    }

    /// Never send a Blast twice to one WhatsApp recipient, even from two rows.
    pub async fn reserve(&self, recipient: &Jid) -> ApiResult<()> {
        let jid = recipient.to_non_ad().to_string();
        match self
            .store
            .reserve(&self.blast_id, &self.message_id, &jid)
            .await
        {
            Ok(true) => Ok(()),
            Ok(false) => Err(ApiError::new(
                axum::http::StatusCode::CONFLICT,
                DUPLICATE_CODE,
                "Skipped duplicate WhatsApp recipient.",
            )),
            Err(error) => {
                tracing::warn!(blast = %self.blast_id, %error, "failed to reserve blast recipient");
                Err(held())
            }
        }
    }
}

/// An error that returns the row to the queue.
pub fn held() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::CONFLICT,
        HELD_CODE,
        "the blast recipient was not dispatched",
    )
}
