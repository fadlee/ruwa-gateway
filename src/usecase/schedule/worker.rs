//! Background worker for scheduled sends: recovers interrupted leases and
//! claims due rows on a 5-second tick.

use std::{sync::Arc, time::Duration};

use super::{Backend, Failure, MAX_ATTEMPTS, ScheduleService, next_run};
use crate::{
    storage::schedule::{ACTIVE, COMPLETED, PAUSED, RUNNING, ScheduledSend},
    usecase::send::Pinned,
};

const LEASE_SECS: i64 = 120;
const TICK: Duration = Duration::from_secs(5);
const OFFLINE_RETRY_SECS: i64 = 30;

/// Exponential retry delay: 15 s · 2^attempts, capped at 5 min.
pub(super) fn retry_delay(attempts: i32) -> i64 {
    (15i64 << attempts.clamp(0, 8)).min(300)
}

pub struct Worker<B: Backend> {
    svc: ScheduleService,
    backend: B,
}

impl<B: Backend> Worker<B> {
    pub fn new(svc: ScheduleService, backend: B) -> Self {
        Self { svc, backend }
    }

    /// Spawn the loop: every 5 s recover interrupted work, then drain what is due.
    pub fn start(self: Arc<Self>) {
        tokio::spawn(async move {
            self.svc.garbage_collect_assets().await;
            let mut tick = tokio::time::interval(TICK);
            loop {
                tick.tick().await;
                self.process_due().await;
            }
        });
    }

    pub async fn process_due(&self) {
        self.recover_interrupted().await;
        loop {
            let now = self.svc.now();
            let token = uuid::Uuid::new_v4().to_string();
            match self
                .svc
                .store()
                .claim_next(now, now + LEASE_SECS, &token)
                .await
            {
                Ok(Some(job)) => {
                    if let Err(error) = self.process_job(job.clone()).await {
                        tracing::warn!(schedule = %job.id, %error, "scheduled send failed");
                    }
                }
                Ok(None) => return,
                Err(error) => {
                    tracing::error!(%error, "scheduled send worker failed to claim jobs");
                    return;
                }
            }
        }
    }

    /// Return occurrences whose lease lapsed to the queue. The slot and the
    /// occurrence count stay, so a recurring job resumes the interrupted
    /// occurrence. A pinned occurrence is charged an attempt, so a send that
    /// keeps taking the process down runs out of budget.
    pub async fn recover_interrupted(&self) {
        const REASON: &str = "execution interrupted before completion";
        loop {
            let now = self.svc.now();
            let token = uuid::Uuid::new_v4().to_string();
            let job = match self
                .svc
                .store()
                .claim_expired(now, now + LEASE_SECS, &token)
                .await
            {
                Ok(Some(job)) => job,
                Ok(None) => return,
                Err(error) => {
                    tracing::warn!(%error, "scheduled send worker failed to recover interrupted jobs");
                    return;
                }
            };
            let attempts = job.attempts + i32::from(!job.pending_message_id.is_empty());
            let result = if attempts >= MAX_ATTEMPTS {
                self.skip_occurrence(&job, REASON).await
            } else {
                self.svc
                    .store()
                    .retry(&job.id, &job.lease_token, REASON, attempts, job.next_run_at)
                    .await
            };
            if let Err(error) = result {
                tracing::warn!(schedule = %job.id, %error, "failed to recover interrupted job");
            }
        }
    }

    async fn process_job(&self, job: ScheduledSend) -> anyhow::Result<()> {
        let now = self.svc.now();
        // An occurrence delayed by an offline device or retries must not go out
        // once the series has ended.
        if job.end_at.is_some_and(|end| now > end) {
            let changed = self
                .svc
                .store()
                .set_status(&job.device_id, &job.id, &[RUNNING], COMPLETED, None)
                .await?;
            if changed {
                self.svc.cleanup_assets(&job.id);
            }
            return Ok(());
        }
        if !self.backend.device_ready(&job.device_id).await {
            // Waiting for the device is not the job's fault: no attempt is charged.
            return self
                .svc
                .store()
                .retry(
                    &job.id,
                    &job.lease_token,
                    "device is offline",
                    job.attempts,
                    now + OFFLINE_RETRY_SECS,
                )
                .await;
        }
        self.deliver(job).await
    }

    async fn deliver(&self, mut job: ScheduledSend) -> anyhow::Result<()> {
        let store = self.svc.store();
        // Pin the identity of this occurrence before dispatching.
        let message_id = if job.pending_message_id.is_empty() {
            self.backend.new_message_id(&job.device_id).await
        } else {
            job.pending_message_id.clone()
        };
        let poll_secret = if job.message_type == "poll" {
            job.pending_poll_secret.clone().or_else(|| {
                let mut secret = uuid::Uuid::new_v4().as_bytes().to_vec();
                secret.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
                Some(secret)
            })
        } else {
            None
        };
        let held = store
            .set_pending_attempt(
                &job.id,
                &job.lease_token,
                &message_id,
                poll_secret.clone(),
                self.svc.now(),
            )
            .await?;
        if !held {
            anyhow::bail!("scheduled send is no longer claimed by this worker");
        }
        job.pending_message_id = message_id.clone();
        job.pending_poll_secret = poll_secret.clone();

        let pinned = Pinned {
            message_id,
            poll_secret,
        };
        match self.backend.dispatch(&job, pinned).await {
            Ok(sent_id) => {
                let count = job.occurrence_count + 1;
                let next = next_run(&job, count, self.svc.now());
                let status = if next.is_some() { ACTIVE } else { COMPLETED };
                store
                    .complete(&job.id, &job.lease_token, status, &sent_id, count, next)
                    .await?;
                if status == COMPLETED && !self.still_pending(&job).await {
                    self.svc.cleanup_assets(&job.id);
                }
                Ok(())
            }
            Err(Failure::Permanent(reason)) => {
                store.fail(&job.id, &job.lease_token, &reason).await?;
                if !self.still_pending(&job).await {
                    self.svc.cleanup_assets(&job.id);
                }
                anyhow::bail!(reason)
            }
            Err(Failure::Deferred(reason, secs)) => {
                let at = self.svc.now() + secs;
                store.defer(&job.id, &job.lease_token, &reason, at).await?;
                anyhow::bail!(reason)
            }
            Err(Failure::Transient(reason)) => {
                if job.attempts + 1 >= MAX_ATTEMPTS {
                    self.skip_occurrence(&job, &reason).await?;
                } else {
                    let at = self.svc.now() + retry_delay(job.attempts);
                    store
                        .retry(&job.id, &job.lease_token, &reason, job.attempts + 1, at)
                        .await?;
                }
                anyhow::bail!(reason)
            }
        }
    }

    /// Whether another worker may still send this job (our lease lapsed, so
    /// our terminal transition may not have been recorded).
    async fn still_pending(&self, job: &ScheduledSend) -> bool {
        match self.svc.store().get(&job.device_id, &job.id).await {
            Ok(Some(stored)) => matches!(stored.status.as_str(), ACTIVE | RUNNING | PAUSED),
            Ok(None) => false,
            Err(_) => true,
        }
    }

    /// Give up on the current occurrence: a recurring job moves on to its
    /// next slot with a fresh attempt budget, anything else fails.
    async fn skip_occurrence(&self, job: &ScheduledSend, reason: &str) -> anyhow::Result<()> {
        if let Some(next) = next_run(job, job.occurrence_count, self.svc.now()) {
            return self
                .svc
                .store()
                .retry(&job.id, &job.lease_token, reason, 0, next)
                .await;
        }
        self.svc
            .store()
            .fail(&job.id, &job.lease_token, reason)
            .await?;
        if !self.still_pending(job).await {
            self.svc.cleanup_assets(&job.id);
        }
        Ok(())
    }
}
