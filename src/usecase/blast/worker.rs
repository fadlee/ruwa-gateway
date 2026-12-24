//! Sends due Blast recipients: at most one per account at a time, with the
//! Blast's interval between the end of one attempt and the next.

use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use tokio::task::JoinHandle;

use super::{
    Attempt, Backend, BlastService, REACHOUT_REASON, Stage, assets,
    attempt::{DUPLICATE_CODE, HELD_CODE},
    dispatch::ATTACHMENT_CODE,
};
use crate::{
    error::ApiError,
    storage::blast::{Action, Blast, CANCELLED, COMPLETED, Due, Finish, Recipient},
};

/// Backstop for scheduled starts, restarts and reconnects.
const TICK: Duration = Duration::from_secs(1);
/// How long a shutdown waits for sends in flight.
const DRAIN: Duration = Duration::from_secs(10);

/// What to record for an attempt.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Finish(Finish),
    /// Not dispatched: back to the queue, holding the account this long.
    Release {
        retry_ms: i64,
    },
}

/// The stored reason is shown to API clients, and an upstream error can hold
/// local paths or signed URLs, so none is passed through.
fn verdict(result: Result<(), ApiError>, stage: Stage, media: bool) -> Verdict {
    let failed = |reason: &str| Verdict::Finish(Finish::Failed(reason.into()));
    let uncertain = || {
        Verdict::Finish(Finish::Unknown(
            "WhatsApp acknowledgment uncertain. Not retried.".into(),
        ))
    };
    let error = match result {
        Ok(()) if stage == Stage::Accepted => return Verdict::Finish(Finish::Sent),
        // Written, but WhatsApp never answered.
        Ok(()) => return uncertain(),
        Err(error) => error,
    };
    match (error.code.as_str(), stage) {
        ("WA_REACHOUT_TIMELOCK", _) => Verdict::Finish(Finish::Restricted(REACHOUT_REASON.into())),
        (_, Stage::Refused) => failed("WhatsApp rejected the message."),
        (_, Stage::Dispatched | Stage::Accepted) => uncertain(),
        (DUPLICATE_CODE, _) => failed("Skipped duplicate WhatsApp recipient."),
        _ if error.retry_after.is_some() => Verdict::Release {
            retry_ms: error.retry_after.unwrap_or_default() as i64 * 1000,
        },
        (HELD_CODE | "DEVICE_NOT_READY", _) => Verdict::Release { retry_ms: 0 },
        ("INVALID_JID", _) => failed("Recipient number is invalid or not registered on WhatsApp."),
        (ATTACHMENT_CODE, _) => failed("Blast attachment is missing or unreadable."),
        _ if media => failed("Could not prepare, upload or send the attachment."),
        _ => failed("Could not send the message."),
    }
}

pub struct Worker<B: Backend> {
    svc: BlastService,
    backend: B,
    /// Slots with a readiness check or a delivery in progress.
    active: Mutex<HashSet<String>>,
    stopping: AtomicBool,
}

/// Frees the slot when its task ends, however it ends.
struct Active<B: Backend>(Arc<Worker<B>>, String);

impl<B: Backend> Drop for Active<B> {
    fn drop(&mut self) {
        self.0.active.lock().expect("active slots").remove(&self.1);
    }
}

impl<B: Backend> Worker<B> {
    pub fn new(svc: BlastService, backend: B) -> Self {
        Self {
            svc,
            backend,
            active: Mutex::default(),
            stopping: AtomicBool::new(false),
        }
    }

    /// Recover from the last run, then send in the background. Call before
    /// the server accepts requests.
    pub async fn start(self: &Arc<Self>) -> anyhow::Result<()> {
        self.svc.store.recover(self.svc.now()).await?;
        let live = self.svc.store.live_ids().await?;
        assets::collect_garbage(&self.svc.root, &live);
        let this = self.clone();
        tokio::spawn(async move {
            while !this.stopping.load(Ordering::SeqCst) {
                this.run_due().await;
                tokio::select! {
                    _ = tokio::time::sleep(TICK) => {}
                    _ = this.svc.wake.notified() => {}
                }
            }
        });
        Ok(())
    }

    /// Claim nothing more and let sends in flight record their outcome.
    pub async fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        let drained = async {
            while !self.active.lock().expect("active slots").is_empty() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        if tokio::time::timeout(DRAIN, drained).await.is_err() {
            tracing::warn!("stopped with a blast send in flight, its outcome will be unknown");
        }
    }

    /// Start one send for every slot that has one due.
    pub(super) async fn run_due(self: &Arc<Self>) -> Vec<JoinHandle<()>> {
        let due = match self.svc.store.due(self.svc.now()).await {
            Ok(due) => due,
            Err(error) => {
                tracing::error!(%error, "failed to check due blasts");
                return Vec::new();
            }
        };
        due.into_iter()
            .filter_map(|due| {
                let slot = due.device_id.clone();
                if !self
                    .active
                    .lock()
                    .expect("active slots")
                    .insert(slot.clone())
                {
                    return None;
                }
                let active = Active(self.clone(), slot);
                Some(tokio::spawn(async move { active.0.run(&due).await }))
            })
            .collect()
    }

    async fn run(&self, due: &Due) {
        let Some(account) = self.backend.account(&due.device_id).await else {
            return;
        };
        let store = &self.svc.store;
        if account != due.account {
            let paused = store
                .change_status(&due.device_id, &due.id, Action::Pause)
                .await;
            if let Err(error) = paused {
                tracing::warn!(blast = %due.id, %error, "failed to pause blast after account change");
            }
            return;
        }
        let message_id = self.backend.new_message_id(&due.device_id).await;
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        match store.claim(due, &message_id, self.svc.now()).await {
            Ok(Some((blast, row))) => self.deliver(&blast, &row).await,
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(blast = %due.id, %error, "failed to claim blast recipient");
            }
        }
    }

    async fn deliver(&self, blast: &Blast, row: &Recipient) {
        let attempt = Attempt::new(self.svc.store.clone(), &blast.id, &row.message_id);
        let result = self.backend.send(blast, row, attempt.clone()).await;
        if let Err(error) = &result {
            tracing::warn!(blast = %blast.id, row = row.row_num, error = %error.message, "blast send failed");
        }
        let verdict = verdict(result, attempt.stage(), blast.message_type != "text");
        let finished = self.svc.now();
        if !self.record(blast, row, &verdict, finished).await {
            return;
        }
        if matches!(verdict, Verdict::Finish(_)) {
            // Wake at the deadline itself, so the tick does not add to it.
            let wake = self.svc.wake.clone();
            let interval = Duration::from_secs(blast.interval_seconds.max(0) as u64);
            tokio::spawn(async move {
                tokio::time::sleep(interval).await;
                wake.notify_one();
            });
        }
        if !blast.asset_json.is_empty() {
            let done = match self.svc.store.get(&blast.device_id, &blast.id).await {
                Ok(Some(b)) => [COMPLETED, CANCELLED].contains(&b.status.as_str()),
                Ok(None) => true,
                Err(_) => false,
            };
            if done {
                assets::remove(&self.svc.root, &blast.id, &blast.asset_json);
            }
        }
    }

    /// Store the outcome, retrying only the write: the message is never sent
    /// again. Until it is stored the account stays busy. `false` when the
    /// claim is gone.
    async fn record(&self, blast: &Blast, row: &Recipient, verdict: &Verdict, at: i64) -> bool {
        let store = &self.svc.store;
        let mut delay = Duration::from_secs(1);
        loop {
            let written = match verdict {
                Verdict::Finish(finish) => {
                    store.finish(&blast.id, &row.message_id, finish, at).await
                }
                Verdict::Release { retry_ms } => {
                    store
                        .release(&blast.id, &row.message_id, at, *retry_ms)
                        .await
                }
            };
            match written {
                Ok(recorded) => return recorded,
                Err(error) => {
                    tracing::warn!(blast = %blast.id, %error, "failed to persist blast outcome");
                }
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(retry_ms: i64) -> Verdict {
        Verdict::Release { retry_ms }
    }

    fn failed(reason: &str) -> Verdict {
        Verdict::Finish(Finish::Failed(reason.into()))
    }

    #[test]
    fn verdicts() {
        use Stage::*;
        let unknown = || {
            Verdict::Finish(Finish::Unknown(
                "WhatsApp acknowledgment uncertain. Not retried.".into(),
            ))
        };
        assert_eq!(
            verdict(Ok(()), Accepted, false),
            Verdict::Finish(Finish::Sent)
        );
        assert_eq!(verdict(Ok(()), Dispatched, false), unknown());
        let internal = || Err(ApiError::internal("/secret/path"));
        assert_eq!(verdict(internal(), Dispatched, false), unknown());
        assert_eq!(
            verdict(internal(), Refused, false),
            failed("WhatsApp rejected the message.")
        );
        assert_eq!(
            verdict(internal(), Preparing, false),
            failed("Could not send the message.")
        );
        assert_eq!(
            verdict(internal(), Preparing, true),
            failed("Could not prepare, upload or send the attachment.")
        );
        // Not dispatched, so the row stays in the queue.
        for error in [ApiError::not_connected(), super::super::attempt::held()] {
            assert_eq!(verdict(Err(error), Preparing, true), release(0));
        }
        assert_eq!(
            verdict(
                internal().map_err(|e: ApiError| e.retry_after(90)),
                Preparing,
                false
            ),
            release(90_000)
        );
        assert_eq!(
            verdict(Err(ApiError::invalid_jid("x")), Preparing, false),
            failed("Recipient number is invalid or not registered on WhatsApp.")
        );
        assert_eq!(
            verdict(Err(crate::usecase::send::nack_error("463")), Refused, false),
            Verdict::Finish(Finish::Restricted(REACHOUT_REASON.into()))
        );
    }
}
