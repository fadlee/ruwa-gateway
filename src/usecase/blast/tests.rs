use std::sync::atomic::{AtomicI64, Ordering};

use super::{attempt::held, *};
use crate::{
    device::DeviceOptions,
    storage::{
        Db,
        registry::{DeviceRecord, Registry},
    },
    usecase::send::nack_error,
    webhook::{Dispatcher, WebhookConfig},
};

const ACCOUNT: &str = "15550000000@s.whatsapp.net";
const START: i64 = 1_800_000_000_000;

type SendFn = Box<dyn Fn(usize, &Recipient, &Attempt) -> ApiResult<()> + Send + Sync>;

/// Records sends and answers with `send`.
struct Fake {
    account: Mutex<Option<String>>,
    sent: Mutex<Vec<(String, String)>>,
    send: SendFn,
}

impl Backend for Arc<Fake> {
    async fn account(&self, _: &str) -> Option<String> {
        self.account.lock().unwrap().clone()
    }

    async fn new_message_id(&self, _: &str) -> String {
        uuid::Uuid::new_v4().to_string()
    }

    async fn send(&self, _: &Blast, row: &Recipient, attempt: Attempt) -> ApiResult<()> {
        let n = {
            let mut sent = self.sent.lock().unwrap();
            sent.push((row.message_id.clone(), row.message.clone()));
            sent.len()
        };
        (self.send)(n, row, &attempt)
    }
}

struct Fixture {
    svc: BlastService,
    device: Arc<DeviceInstance>,
    fake: Arc<Fake>,
    worker: Arc<Worker<Arc<Fake>>>,
    now: Arc<AtomicI64>,
    dir: tempfile::TempDir,
}

fn accepted(_: usize, _: &Recipient, attempt: &Attempt) -> ApiResult<()> {
    attempt.set(Stage::Accepted);
    Ok(())
}

async fn fixture(
    send: impl Fn(usize, &Recipient, &Attempt) -> ApiResult<()> + Send + Sync + 'static,
) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open(":memory:").unwrap();
    let registry = Registry::new(db.clone());
    for slot in ["slot-a", "slot-b"] {
        let mut record = DeviceRecord::new(slot, slot, 1);
        record.jid = ACCOUNT.into();
        registry.insert(record).await.unwrap();
    }
    let options = DeviceOptions {
        root: dir.path().join("devices"),
        qr_dir: dir.path().join("qr"),
        os: "Chrome".into(),
        media_dir: dir.path().join("media"),
        auto_download_media: false,
        ignore_status_media: false,
        all_device_receipts: false,
        auto_reject_call: false,
        auto_mark_read: false,
        auto_reply: String::new(),
        presence: Default::default(),
        proxy: None,
        include_outgoing: false,
        include_raw: false,
        create_default: false,
        restore_paired: false,
        full_history: None,
        pacing: None,
    };
    let webhook = Dispatcher::new(WebhookConfig::default()).unwrap();
    let devices = DeviceManager::bootstrap(options, db, webhook, None)
        .await
        .unwrap();
    let now = Arc::new(AtomicI64::new(START));
    let clock = now.clone();
    let svc = BlastService::with_clock(
        devices.clone(),
        dir.path().join("blasts"),
        Arc::new(move || clock.load(Ordering::SeqCst)),
    );
    let fake = Arc::new(Fake {
        account: Mutex::new(Some(ACCOUNT.into())),
        sent: Mutex::default(),
        send: Box::new(send),
    });
    Fixture {
        worker: Arc::new(Worker::new(svc.clone(), fake.clone())),
        device: devices.get("slot-a").await.unwrap(),
        svc,
        fake,
        now,
        dir,
    }
}

fn request(count: usize) -> BlastRequest {
    let mut csv = "phone,name\n".to_owned();
    for i in 1..=count {
        csv.push_str(&format!("1555{i:07},Person {i}\n"));
    }
    BlastRequest {
        name: "Greetings".into(),
        message_type: "text".into(),
        template: "Hi {{name}}".into(),
        csv: Upload {
            filename: "people.csv".into(),
            content_type: "text/csv".into(),
            bytes: csv.into_bytes(),
        },
        ..Default::default()
    }
}

impl Fixture {
    async fn create(&self, req: BlastRequest) -> String {
        let blast = self.svc.create(&self.device, req, None).await.unwrap();
        blast["id"].as_str().unwrap().to_owned()
    }

    async fn get(&self, id: &str) -> Value {
        self.svc.get(&self.device, id).await.unwrap()
    }

    /// One worker pass, waiting for its sends.
    async fn tick(&self) {
        for send in self.worker.run_due().await {
            send.await.unwrap();
        }
    }

    fn advance(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::SeqCst);
    }

    fn calls(&self) -> usize {
        self.fake.sent.lock().unwrap().len()
    }
}

#[tokio::test]
async fn preview_create_and_replay() {
    let f = fixture(accepted).await;
    let p = f.svc.preview(&f.device, request(20)).await.unwrap();
    assert_eq!((p.previews.len(), p.estimated_duration_seconds), (3, 38));
    assert_eq!(p.sender_ref, sender_ref(&f.device));
    let empty = f.svc.list(&f.device, &Filter::default()).await.unwrap();
    assert_eq!(empty["pagination"]["total"], 0);

    let mut req = request(20);
    req.sender_ref = p.sender_ref;
    let first = f.svc.create(&f.device, req.clone(), Some("abc")).await;
    let first = first.unwrap();
    assert_eq!(
        (&first["pending"], &first["total"]),
        (&json!(20), &json!(20))
    );
    assert_eq!(first["interval_seconds"], 2);
    assert_eq!(first["scheduled_at"], "2027-01-15T08:00:00Z");
    let again = f.svc.create(&f.device, req.clone(), Some("abc")).await;
    assert_eq!(again.unwrap()["id"], first["id"]);
    req.template = "changed".into();
    let reused = f.svc.create(&f.device, req.clone(), Some("abc")).await;
    assert_eq!(reused.unwrap_err().code, "IDEMPOTENCY_KEY_REUSED");
    req.sender_ref = "other".into();
    let error = f.svc.create(&f.device, req, None).await.unwrap_err();
    assert_eq!(error.code, "DEVICE_NOT_READY");

    let id = first["id"].as_str().unwrap();
    let filter = Filter::default();
    let page = f.svc.recipients(&f.device, id, &filter).await.unwrap();
    assert_eq!(page["data"].as_array().unwrap().len(), 20);
    assert_eq!(
        page["data"][0],
        json!({"row": 2, "phone": "15550000001", "message": "Hi Person 1", "status": "pending"})
    );
    let other = f.svc.devices.get("slot-b").await.unwrap();
    let error = f.svc.get(&other, id).await.unwrap_err();
    assert_eq!(
        (error.code.as_str(), error.message.as_str()),
        ("NOT_FOUND", "blast not found")
    );
}

#[tokio::test]
async fn one_recipient_per_interval_until_cancelled() {
    let f = fixture(accepted).await;
    let id = f.create(request(20)).await;
    *f.fake.account.lock().unwrap() = None;
    f.tick().await;
    assert_eq!(f.calls(), 0, "offline");
    *f.fake.account.lock().unwrap() = Some(ACCOUNT.into());
    for i in 1..=5 {
        f.tick().await;
        f.advance(1999);
        f.tick().await;
        assert_eq!(f.calls(), i);
        f.advance(1);
    }
    let sent = f.fake.sent.lock().unwrap().clone();
    assert_eq!(sent[4].1, "Hi Person 5");
    let ids: std::collections::HashSet<_> = sent.iter().map(|(id, _)| id).collect();
    assert_eq!(ids.len(), 5);
    let b = f.svc.action(&f.device, &id, Action::Cancel).await.unwrap();
    assert_eq!(
        (&b["sent"], &b["cancelled"], &b["status"]),
        (&json!(5), &json!(15), &json!("cancelled"))
    );
    f.advance(60_000);
    f.tick().await;
    assert_eq!(f.calls(), 5);
    let error = f.svc.action(&f.device, &id, Action::Resume).await;
    assert_eq!(
        error.unwrap_err().message,
        "cannot resume this blast in its current state"
    );
}

#[tokio::test]
async fn a_pacing_refusal_keeps_the_row_and_holds_the_account() {
    let f = fixture(|n, row, attempt| {
        if n == 1 {
            return Err(ApiError::internal("limited").retry_after(3600));
        }
        accepted(n, row, attempt)
    })
    .await;
    let id = f.create(request(1)).await;
    f.tick().await;
    let b = f.get(&id).await;
    assert_eq!((&b["pending"], &b["status"]), (&json!(1), &json!("queued")));
    f.advance(3_599_999);
    f.tick().await;
    assert_eq!(f.calls(), 1);
    f.advance(1);
    f.tick().await;
    let b = f.get(&id).await;
    assert_eq!((&b["sent"], &b["status"]), (&json!(1), &json!("completed")));
}

#[tokio::test]
async fn failures_settle_the_row_once() {
    type Case = (fn(&Attempt) -> ApiResult<()>, &'static str, &'static str);
    let cases: [Case; 4] = [
        (|_| Err(ApiError::internal("x")), "failed", "running"),
        (
            |a| {
                a.set(Stage::Dispatched);
                Ok(())
            },
            "unknown",
            "running",
        ),
        (
            |a| {
                a.set(Stage::Refused);
                Err(nack_error("463"))
            },
            "failed",
            "paused",
        ),
        (|_| Err(held()), "pending", "queued"),
    ];
    for (answer, row, status) in cases {
        let f = fixture(move |_, _, attempt| answer(attempt)).await;
        let id = f.create(request(2)).await;
        f.tick().await;
        let b = f.get(&id).await;
        assert_eq!(b["status"], status, "{row}");
        let expected = if row == "pending" { 2 } else { 1 };
        assert_eq!(b[row], expected, "{b}");
        assert_eq!(b["sending"], 0);
        assert_eq!(b.get("last_error").is_some(), row != "pending");
    }
}

#[tokio::test]
async fn another_account_in_the_slot_pauses_the_blast() {
    let f = fixture(accepted).await;
    let id = f.create(request(2)).await;
    *f.fake.account.lock().unwrap() = Some("12025550123@s.whatsapp.net".into());
    f.tick().await;
    let b = f.get(&id).await;
    assert_eq!((&b["status"], &b["pending"]), (&json!("paused"), &json!(2)));
    assert_eq!(f.calls(), 0);
}

#[tokio::test]
async fn numbers_of_one_recipient_are_sent_once() {
    let f = fixture(accepted).await;
    let id = f.create(request(2)).await;
    let due = f.svc.store.due(START).await.unwrap().remove(0);
    let jid: crate::wa::Jid = "15559999999@s.whatsapp.net".parse().unwrap();
    for (message_id, expected) in [("A", None), ("B", Some("BLAST_DUPLICATE"))] {
        let store = &f.svc.store;
        let at = START + 10_000 * i64::from(message_id == "B");
        store.claim(&due, message_id, at).await.unwrap().unwrap();
        // One claim at a time per account.
        assert!(store.claim(&due, "C", at).await.unwrap().is_none());
        let attempt = Attempt::new(store.clone(), &id, message_id);
        let error = attempt.reserve(&jid).await.err().map(|e| e.code);
        assert_eq!(error.as_deref(), expected);
        assert!(
            store
                .finish(&id, message_id, &crate::storage::blast::Finish::Sent, at)
                .await
                .unwrap()
        );
        assert!(
            !store
                .finish(&id, message_id, &crate::storage::blast::Finish::Sent, at)
                .await
                .unwrap()
        );
    }
}

#[tokio::test]
async fn an_interrupted_send_is_never_replayed() {
    let f = fixture(accepted).await;
    let id = f.create(request(2)).await;
    let due = f.svc.store.due(START).await.unwrap().remove(0);
    f.svc.store.claim(&due, "A", START).await.unwrap().unwrap();
    f.svc.store.recover(START).await.unwrap();
    let b = f.get(&id).await;
    assert_eq!(
        (&b["unknown"], &b["pending"], &b["sending"]),
        (&json!(1), &json!(1), &json!(0))
    );
    f.advance(2000);
    f.tick().await;
    assert_eq!(f.fake.sent.lock().unwrap()[0].1, "Hi Person 2");
}

#[tokio::test]
async fn a_paused_head_blocks_the_next_blast_of_its_slot() {
    let f = fixture(accepted).await;
    let first = f.create(request(2)).await;
    f.advance(1);
    let second = f.create(request(1)).await;
    f.svc
        .action(&f.device, &first, Action::Pause)
        .await
        .unwrap();
    f.tick().await;
    assert_eq!(f.calls(), 0);
    f.svc
        .action(&f.device, &first, Action::Resume)
        .await
        .unwrap();
    for _ in 0..3 {
        f.tick().await;
        f.advance(2000);
    }
    assert_eq!(f.get(&first).await["status"], "completed");
    assert_eq!(f.get(&second).await["status"], "completed");
}

#[tokio::test]
async fn a_restriction_pauses_every_blast_of_the_account() {
    let f = fixture(accepted).await;
    let id = f.create(request(1)).await;
    f.svc.store.pause_account(ACCOUNT, "restricted").await;
    f.tick().await;
    let b = f.get(&id).await;
    assert_eq!(
        (&b["status"], &b["last_error"]),
        (&json!("paused"), &json!("restricted"))
    );
    f.svc.action(&f.device, &id, Action::Resume).await.unwrap();
    f.tick().await;
    let b = f.get(&id).await;
    assert_eq!(b["status"], "completed");
    assert!(b.get("last_error").is_none());
}

fn file_request(count: usize) -> BlastRequest {
    BlastRequest {
        message_type: "file".into(),
        media: Some(Upload {
            filename: "a.pdf".into(),
            content_type: "application/pdf".into(),
            bytes: b"%PDF".to_vec(),
        }),
        ..request(count)
    }
}

#[tokio::test]
async fn attachments_live_as_long_as_their_blast() {
    let f = fixture(accepted).await;
    let files = || {
        std::fs::read_dir(f.dir.path().join("blasts"))
            .unwrap()
            .count()
    };
    f.create(file_request(1)).await;
    let cancelled = f.create(file_request(1)).await;
    f.create(file_request(1)).await;
    assert_eq!(files(), 3);
    f.svc
        .action(&f.device, &cancelled, Action::Cancel)
        .await
        .unwrap();
    assert_eq!(files(), 2);
    f.tick().await;
    assert_eq!(files(), 1);
    f.svc.delete_device("slot-a").await;
    assert_eq!(files(), 0);
}

#[tokio::test]
async fn a_replaced_slot_starts_empty() {
    let f = fixture(accepted).await;
    f.svc.devices.remove("slot-a").await.unwrap();
    f.svc.devices.create("slot-a").await.unwrap();
    let error = f.svc.create(&f.device, request(1), None).await.unwrap_err();
    // The old instance lost its account when the slot was removed.
    assert_eq!(error.code, "DEVICE_NOT_READY");
    let error = f
        .svc
        .action(&f.device, "x", Action::Pause)
        .await
        .unwrap_err();
    assert_eq!(error.code, "NOT_FOUND");
}

#[tokio::test]
async fn validation() {
    let f = fixture(accepted).await;
    let refused = async |req: BlastRequest| {
        let error = f.svc.create(&f.device, req, None).await.unwrap_err();
        assert_eq!(error.code, "VALIDATION_ERROR");
        error.message
    };
    let with = |change: fn(&mut BlastRequest)| {
        let mut req = request(1);
        change(&mut req);
        req
    };
    for (change, message) in [
        (
            (|r| r.csv.filename = "a.txt".into()) as fn(&mut BlastRequest),
            "recipients_csv must be a CSV file",
        ),
        (
            |r| {
                r.name.clear();
                r.message_type.clear();
            },
            "MessageType: cannot be blank; Name: cannot be blank.",
        ),
        (
            |r| r.message_type = "audio".into(),
            "MessageType: must be a valid value.",
        ),
        (|r| r.name = " ".into(), "name is required"),
        (
            |r| r.interval_seconds = Some(1),
            "interval_seconds must be between 2 and 60",
        ),
        (
            |r| r.interval_seconds = Some(61),
            "interval_seconds must be between 2 and 60",
        ),
        (
            |r| r.template = " ".into(),
            "text requires a template and no attachment",
        ),
        (
            |r| r.message_type = "image".into(),
            "a nonempty image attachment is required",
        ),
        (
            |r| {
                *r = BlastRequest {
                    message_type: "image".into(),
                    ..file_request(1)
                }
            },
            "your image is not allowed. please use jpg/jpeg/png",
        ),
        (
            |r| {
                *r = file_request(1);
                r.message_type = "image".into();
                r.media.as_mut().unwrap().content_type = "image/png".into();
            },
            "image must be a decodable JPEG or PNG within the image size limits",
        ),
        (
            |r| r.scheduled_at = "2020-01-01T00:00:00Z".into(),
            "timezone is required for scheduled sends",
        ),
        (
            |r| r.csv.bytes.extend_from_slice(b"0812,x\n"),
            "cannot start blast: 1 valid, 1 invalid recipients. Check the CSV preview",
        ),
    ] {
        assert_eq!(refused(with(change)).await, message);
    }
}
