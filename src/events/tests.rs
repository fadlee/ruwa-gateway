//! Golden tests: each case rebuilds a JSON example from
//! `docs/upstream/webhook-payload.md` and compares field by field.

use std::collections::HashMap;

use serde_json::{Value, json};

use super::*;
use crate::wa::{message as msgx, proto};

const DOC: &str = include_str!("../../docs/upstream/webhook-payload.md");

/// First ```json block after the `### {heading}` line of the upstream doc.
fn doc_example(heading: &str) -> Value {
    let marker = format!("### {heading}\n");
    let start = DOC
        .find(&marker)
        .unwrap_or_else(|| panic!("heading {heading:?} not in doc"));
    let rest = &DOC[start..];
    let open = rest.find("```json\n").expect("json block") + "```json\n".len();
    let close = rest[open..].find("```").expect("block end") + open;
    serde_json::from_str(&rest[open..close]).expect("valid json example")
}

/// Fields GOWA always emits but some doc examples leave out.
const ALWAYS_EMITTED: [&str; 3] = ["sender_display_name", "is_from_me", "timestamp"];

fn assert_matches_doc(actual: &Value, expected: &Value) {
    let (Value::Object(a), Value::Object(e)) = (actual, expected) else {
        assert_eq!(actual, expected);
        return;
    };
    for (key, ev) in e {
        let av = a
            .get(key)
            .unwrap_or_else(|| panic!("missing key {key:?} in {actual:#}"));
        assert_matches_doc(av, ev);
    }
    for key in a.keys() {
        assert!(
            e.contains_key(key) || ALWAYS_EMITTED.contains(&key.as_str()),
            "unexpected key {key:?} in {actual:#}"
        );
    }
}

#[derive(Default)]
struct FakeResolver {
    lids: HashMap<String, String>,
    display: String,
    /// `Some(path)` enables auto-download and returns this path.
    saved: Option<String>,
    ignore_status_media: bool,
}

impl FakeResolver {
    fn new(lids: &[(&str, &str)]) -> Self {
        Self {
            lids: lids
                .iter()
                .map(|(l, p)| (l.to_string(), p.to_string()))
                .collect(),
            display: "Saved Contact".into(),
            saved: None,
            ignore_status_media: false,
        }
    }
}

impl Resolver for FakeResolver {
    async fn pn_for_lid(&self, lid: &Jid) -> Option<Jid> {
        self.lids
            .get(lid.user.as_str())
            .map(|pn| Jid::pn(pn.as_str()))
    }

    async fn display_name(&self, _: &Jid, _: bool, _: &str) -> String {
        self.display.clone()
    }

    fn auto_download(&self) -> bool {
        self.saved.is_some()
    }

    fn ignore_status_media(&self) -> bool {
        self.ignore_status_media
    }

    async fn save_media<'a>(&'a self, _: MediaRef<'a>) -> anyhow::Result<String> {
        self.saved
            .clone()
            .ok_or_else(|| anyhow::anyhow!("disabled"))
    }
}

fn saving(path: &str) -> FakeResolver {
    FakeResolver {
        saved: Some(path.into()),
        ..FakeResolver::new(&[])
    }
}

fn field<T>(set: impl FnOnce(&mut proto::Message, T), value: T) -> proto::Message {
    let mut m = proto::Message::default();
    set(&mut m, value);
    m
}

use crate::wa::sdk::protobuf::MessageField;

fn image(caption: Option<&str>) -> proto::Message {
    let mut i = proto::message::ImageMessage::default();
    i.caption = caption.map(Into::into);
    i.url = Some("https://mmg.whatsapp.net/...".into());
    field(|m, v| m.image_message = MessageField::some(v), i)
}

/// Take a field out of the payload that the example at hand leaves out,
/// although GOWA sends it and the doc describes it elsewhere.
fn take(envelope: &mut Value, key: &str) -> Value {
    let payload = envelope["payload"].as_object_mut().unwrap();
    payload.remove(key).unwrap_or_default()
}

/// Doc examples for media omit `sender_display_name`/`is_from_me`; our
/// fixtures use the doc's sender and push name.
fn media_msg(id: &str, ts: &str, message: proto::Message) -> IncomingMessage {
    incoming(
        id,
        "628987654321@s.whatsapp.net",
        "628123456789@s.whatsapp.net",
        "John Doe",
        ts,
        message,
    )
}

/// The n-th ```json block after a heading.
fn doc_example_n(heading: &str, n: usize) -> Value {
    let marker = format!("### {heading}\n");
    let start = DOC
        .find(&marker)
        .unwrap_or_else(|| panic!("heading {heading:?} not in doc"));
    let mut rest = &DOC[start..];
    for _ in 0..n {
        let open = rest.find("```json\n").unwrap() + 8;
        rest = &rest[open..];
        let close = rest.find("```").unwrap();
        rest = &rest[close + 3..];
    }
    let open = rest.find("```json\n").unwrap() + 8;
    let close = rest[open..].find("```").unwrap() + open;
    serde_json::from_str(&rest[open..close]).unwrap()
}

#[tokio::test]
async fn image_auto_download_without_caption() {
    let r = saving("statics/media/1752404751-ad9e37ac-c658-4fe5-8d25-ba4a3f4d58fd.jpeg");
    let m = media_msg("3EB0C127D7BACC83D6A3", "2025-07-13T11:05:51Z", image(None));
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example_n("Image Message", 0));
}

#[tokio::test]
async fn image_auto_download_with_caption() {
    let r = saving("statics/media/1752404751-ad9e37ac-c658-4fe5-8d25-ba4a3f4d58fd.jpeg");
    let m = media_msg(
        "3EB0C127D7BACC83D6A3",
        "2025-07-13T11:05:51Z",
        image(Some("Check this out!")),
    );
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example_n("Image Message", 1));
}

async fn status_image(r: &FakeResolver) -> Value {
    let m = incoming(
        "S1",
        "status@broadcast",
        "628123456789@s.whatsapp.net",
        "John Doe",
        "2025-07-13T11:05:51Z",
        image(None),
    );
    message_payload(r, &m).await.1["image"].clone()
}

#[tokio::test]
async fn ignore_status_media_keeps_url_form() {
    let path = "statics/media/1-x.jpeg";
    let mut r = saving(path);
    assert_eq!(status_image(&r).await, path);

    r.ignore_status_media = true;
    assert_eq!(
        status_image(&r).await,
        json!({"url": "https://mmg.whatsapp.net/...", "caption": ""})
    );
    // Regular chats still download.
    let m = media_msg("M1", "2025-07-13T11:05:51Z", image(None));
    assert_eq!(message_payload(&r, &m).await.1["image"], path);
}

#[tokio::test]
async fn image_without_auto_download() {
    let r = FakeResolver::new(&[]);
    let m = media_msg(
        "3EB0C127D7BACC83D6A3",
        "2025-07-13T11:05:51Z",
        image(Some("Check this out!")),
    );
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example_n("Image Message", 2));
}

#[tokio::test]
async fn audio_and_sticker_are_plain_paths() {
    let r = saving("statics/media/1752404905-b9393cd1-8546-4df9-8a60-ee3276036aba.ogg");
    let a = field(
        |m, v| m.audio_message = MessageField::some(v),
        proto::message::AudioMessage::default(),
    );
    let m = media_msg("3EB0C127D7BACC83D6A5", "2023-10-15T10:55:00Z", a);
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Audio Message"));

    let r = saving("statics/media/1752404986-ff2464a6-c54c-4e6c-afde-c4c925ce3573.webp");
    let st = field(
        |m, v| m.sticker_message = MessageField::some(v),
        proto::message::StickerMessage::default(),
    );
    let m = media_msg(
        "446AC2BAF2061B53E24CA526DBDFBD4E",
        "2025-07-13T11:09:45Z",
        st,
    );
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Sticker Message"));
}

#[tokio::test]
async fn document_both_modes() {
    let mut d = proto::message::DocumentMessage::default();
    d.caption = Some("Monthly report".into());
    d.file_name = Some("report.pdf".into());
    d.url = Some("https://mmg.whatsapp.net/...".into());
    let msg = field(|m, v| m.document_message = MessageField::some(v), d);
    let m = media_msg("3EB0C127D7BACC83D6A6", "2023-10-15T11:00:00Z", msg);

    let media_info = json!({ "file_name": "report.pdf" });
    let mut actual = message_envelope(
        &saving("statics/media/1752404965-document.pdf"),
        &m,
        "628987654321@s.whatsapp.net",
    )
    .await;
    assert_eq!(take(&mut actual, "media_info"), media_info);
    assert_matches_doc(&actual, &doc_example_n("Document Message", 0));
    let mut actual =
        message_envelope(&FakeResolver::new(&[]), &m, "628987654321@s.whatsapp.net").await;
    assert_eq!(take(&mut actual, "media_info"), media_info);
    assert_matches_doc(&actual, &doc_example_n("Document Message", 1));
}

#[tokio::test]
async fn contact_message() {
    let mut c = proto::message::ContactMessage::default();
    c.display_name = Some("3Care".into());
    c.vcard = Some(
        "BEGIN:VCARD\nVERSION:3.0\nN:;3Care;;;\nFN:3Care\nTEL;type=Mobile:+62 132\nEND:VCARD"
            .into(),
    );
    let msg = field(|m, v| m.contact_message = MessageField::some(v), c);
    let m = media_msg(
        "56B3DFF4994284634E7AAFEEF6F1A0A2",
        "2025-07-13T11:10:19Z",
        msg,
    );
    let actual = message_envelope(&FakeResolver::new(&[]), &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Contact Message"));
}

#[tokio::test]
async fn location_message() {
    let mut l = proto::message::LocationMessage::default();
    l.degrees_latitude = Some(-6.2088);
    l.degrees_longitude = Some(106.8456);
    l.name = Some("Jakarta, Indonesia".into());
    l.address = Some("Central Jakarta, DKI Jakarta, Indonesia".into());
    let msg = field(|m, v| m.location_message = MessageField::some(v), l);
    let m = media_msg("3EB0C127D7BACC83D6A9", "2023-10-15T11:15:00Z", msg);
    let actual = message_envelope(&FakeResolver::new(&[]), &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Location Message"));
}

fn v10(mut env: Map<String, Value>, jid: &str) -> Value {
    stamp_v10(&mut env, "my-device", Some(jid), 0);
    Value::Object(env)
}

async fn presence(
    r: &FakeResolver,
    chat: &str,
    sender: &str,
    group: bool,
    state: &'static str,
    media: &'static str,
    ts: &str,
) -> Value {
    let view = ChatPresenceView {
        chat: jid(chat),
        sender: jid(sender),
        is_group: group,
        state,
        media,
    };
    v10(
        chat_presence_envelope(r, &view, "my-device", secs(ts)).await,
        "628123456789@s.whatsapp.net",
    )
}

#[tokio::test]
async fn chat_presence_examples() {
    let r = FakeResolver::new(&[("251556368777322", "628987654321")]);
    let dm = "628987654321@s.whatsapp.net";
    assert_matches_doc(
        &presence(&r, dm, dm, false, "composing", "", "2026-01-22T12:00:00Z").await,
        &doc_example("User Typing"),
    );
    assert_matches_doc(
        &presence(&r, dm, dm, false, "paused", "", "2026-01-22T12:00:05Z").await,
        &doc_example("User Stopped Typing"),
    );
    assert_matches_doc(
        &presence(
            &r,
            dm,
            dm,
            false,
            "composing",
            "audio",
            "2026-01-22T12:01:00Z",
        )
        .await,
        &doc_example("User Recording Audio"),
    );
    let mut expected = doc_example("Group Typing");
    expected["payload"]["chat_id"] = json!("120363402106@g.us");
    assert_matches_doc(
        &presence(
            &r,
            "120363402106@g.us",
            "251556368777322@lid",
            true,
            "composing",
            "",
            "2026-01-22T12:02:00Z",
        )
        .await,
        &expected,
    );
}

#[test]
fn device_temporary_ban() {
    let now = secs("2026-10-28T09:00:00Z");
    let actual = Value::Object(device_envelope(
        DEVICE_TEMPORARY_BAN,
        "org_2",
        Some("628123456789@s.whatsapp.net"),
        temporary_ban_payload(101, 86400, now),
        now,
    ));
    assert_matches_doc(&actual, &doc_example("Device Temporary Ban"));
}

fn jid(s: &str) -> Jid {
    s.parse().unwrap()
}

fn secs(rfc: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(rfc)
        .unwrap()
        .timestamp()
}

fn incoming(
    id: &str,
    chat: &str,
    sender: &str,
    push: &str,
    ts: &str,
    message: proto::Message,
) -> IncomingMessage {
    IncomingMessage {
        id: id.into(),
        chat: jid(chat),
        sender: jid(sender),
        is_from_me: false,
        push_name: push.into(),
        timestamp: secs(ts),
        verified_name: None,
        verified_level: None,
        is_business: false,
        sender_alt: None,
        admin_revoke: false,
        message: Arc::new(message),
    }
}

async fn message_envelope(r: &FakeResolver, m: &IncomingMessage, device_jid: &str) -> Value {
    let (event, payload) = message_payload(r, m).await;
    let mut env = envelope(event, "my-device", payload);
    stamp_v10(&mut env, "my-device", Some(device_jid), m.timestamp);
    Value::Object(env)
}

#[tokio::test]
async fn text_message() {
    let r = FakeResolver::new(&[("251556368777322", "628123456789")]);
    let m = incoming(
        "3EB0C127D7BACC83D6A1",
        "628987654321@s.whatsapp.net",
        "251556368777322@lid",
        "John Doe",
        "2023-10-15T10:30:00Z",
        msgx::conversation("Hello, how are you?"),
    );
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Text Message"));
}

#[tokio::test]
async fn reply_message() {
    let r = FakeResolver::new(&[]);
    let mut ci = proto::ContextInfo::default();
    ci.stanza_id = Some("3EB0C127D7BACC83D6A1".into());
    ci.participant = Some("628987654321@s.whatsapp.net".into());
    ci.quoted_message =
        crate::wa::sdk::protobuf::MessageField::some(msgx::conversation("Hello, how are you?"));
    let m = incoming(
        "3EB0C127D7BACC83D6A2",
        "628987654321@s.whatsapp.net",
        "628123456789@s.whatsapp.net",
        "John Doe",
        "2023-10-15T10:35:00Z",
        msgx::extended_text("I'm doing great, thanks!", ci),
    );
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Reply Message"));
}

#[tokio::test]
async fn mentions() {
    let r = FakeResolver::new(&[("251556368777322", "628111111111")]);
    let mut ci = proto::ContextInfo::default();
    ci.mentioned_jid = vec![
        "628987654321@s.whatsapp.net".into(),
        "251556368777322@lid".into(),
        "628987654321@s.whatsapp.net".into(),
    ];
    let m = incoming(
        "3EB0C127D7BACC83D6A3",
        "120363012345678901@g.us",
        "628123456789@s.whatsapp.net",
        "",
        "2023-10-15T10:36:00Z",
        msgx::extended_text("@628987654321 can you check this, @251556368777322?", ci),
    );
    let mut actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    // One entry per tag, repeats included, unlike `mentions`.
    assert_eq!(
        take(&mut actual, "mentioned_jids"),
        json!([
            "628987654321@s.whatsapp.net",
            "628111111111@s.whatsapp.net",
            "628987654321@s.whatsapp.net",
        ])
    );
    assert_matches_doc(&actual, &doc_example("Mentions"));
}

#[tokio::test]
async fn reaction_message() {
    let r = FakeResolver::new(&[]);
    let mut reaction = proto::message::ReactionMessage::default();
    reaction.text = Some("👍".into());
    let mut key = proto::MessageKey::default();
    key.id = Some("3EB0C127D7BACC83D6A1".into());
    reaction.key = crate::wa::sdk::protobuf::MessageField::some(key);
    let mut message = proto::Message::default();
    message.reaction_message = crate::wa::sdk::protobuf::MessageField::some(reaction);
    let m = incoming(
        "88760C69D1F35FEB239102699AE9XXXX",
        "628987654321@s.whatsapp.net",
        "628123456789@s.whatsapp.net",
        "John Doe",
        "2023-10-15T10:40:00Z",
        message,
    );
    let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Reaction Message"));
}

fn receipt(kind: &str, ts: &str) -> ReceiptView {
    ReceiptView {
        chat: jid("120363402106@g.us"),
        sender: jid("6289685000000@s.whatsapp.net"),
        is_from_me: false,
        message_ids: vec!["3EB00106E8BE0F407E88EC".into()],
        receipt_type: kind.into(),
        timestamp: secs(ts),
    }
}

/// The doc masks numbers with `XXXXX`; swap in our concrete fixture JIDs.
fn unmask(mut v: Value) -> Value {
    v["payload"]["chat_id"] = json!("120363402106@g.us");
    v["payload"]["from"] = json!("6289685000000@s.whatsapp.net");
    if let Some(p) = v["payload"].as_object_mut() {
        p.remove("from_lid");
    }
    v
}

#[tokio::test]
async fn receipt_delivered() {
    let r = FakeResolver::new(&[]);
    let rc = receipt("delivery", "2025-07-18T22:44:20Z");
    let actual = v10(
        receipt_envelope(&r, &rc, "my-device").await,
        "628123456789@s.whatsapp.net",
    );
    assert_matches_doc(&actual, &unmask(doc_example("Message Delivered")));
}

#[tokio::test]
async fn receipt_read() {
    let r = FakeResolver::new(&[]);
    let rc = receipt("read", "2025-07-18T22:44:44Z");
    let actual = v10(
        receipt_envelope(&r, &rc, "my-device").await,
        "628123456789@s.whatsapp.net",
    );
    assert_matches_doc(&actual, &unmask(doc_example("Message Read")));
}

#[test]
fn receipt_forwarding_rules() {
    let mut rc = receipt("delivery", "2025-07-18T22:44:20Z");
    assert!(should_forward_receipt(&rc, false));
    rc.sender = jid("6289685000000:3@s.whatsapp.net");
    assert!(
        !should_forward_receipt(&rc, false),
        "linked-device delivery is dropped"
    );
    rc.receipt_type = "read".into();
    assert!(should_forward_receipt(&rc, false));
    rc.receipt_type = "read-self".into();
    assert!(!should_forward_receipt(&rc, false));
    rc.is_from_me = true;
    assert!(should_forward_receipt(&rc, false));
    rc.receipt_type = "delivery".into();
    rc.is_from_me = false;
    assert!(
        should_forward_receipt(&rc, true),
        "WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS keeps linked-device delivery"
    );
}

#[test]
fn device_logged_out() {
    let actual = Value::Object(device_envelope(
        DEVICE_LOGGED_OUT,
        "org_2",
        Some("628123456789@s.whatsapp.net"),
        logged_out_payload(401, true),
        secs("2026-10-28T09:00:00Z"),
    ));
    assert_matches_doc(&actual, &doc_example("Device Logged Out"));
}

#[tokio::test]
async fn lid_mentions_in_body_are_rewritten() {
    let r = FakeResolver::new(&[("251556368777322", "628111111111")]);
    assert_eq!(
        replace_lid_mentions(&r, "hi @251556368777322 a@251556368777322 @999").await,
        "hi @628111111111 a@251556368777322 @999"
    );
}

fn group_doc(heading: &str) -> Value {
    let mut v = doc_example(heading);
    v["payload"]["chat_id"] = json!("120363402106@g.us");
    if let Some(jids) = v["payload"].get_mut("jids").and_then(Value::as_array_mut) {
        for (i, j) in jids.iter_mut().enumerate() {
            *j = json!(format!("628990000000{i}@s.whatsapp.net"));
        }
    }
    if v["payload"].get("name_set_by").is_some() {
        v["payload"]["name_set_by"] = json!("6289685000000@s.whatsapp.net");
    }
    v
}

#[tokio::test]
async fn group_participants_events() {
    let r = FakeResolver::new(&[("251556368777322", "6289900000001")]);
    let group = jid("120363402106@g.us");
    for (heading, kind, n, ts) in [
        ("Group Member Join", "join", 2, "2025-07-28T10:30:00Z"),
        ("Group Member Leave", "leave", 1, "2025-07-28T10:32:00Z"),
        (
            "Group Member Promotion",
            "promote",
            1,
            "2025-07-28T10:33:00Z",
        ),
        ("Group Member Demotion", "demote", 1, "2025-07-28T10:34:00Z"),
    ] {
        // The second member of a join arrives as a LID and is resolved.
        let jids: Vec<Jid> = (0..n)
            .map(|i| {
                if i == 1 {
                    jid("251556368777322@lid")
                } else {
                    jid(&format!("628990000000{i}@s.whatsapp.net"))
                }
            })
            .collect();
        let actual = v10(
            group_participants_envelope(&r, &group, kind, &jids, "my-device", secs(ts)).await,
            "628123456789@s.whatsapp.net",
        );
        assert_matches_doc(&actual, &group_doc(heading));
    }
}

mod group_info {
    use super::*;
    use crate::wa::sdk::{
        NodeBuilder,
        wacore::{stanza::groups::GroupNotification, types::events::PictureUpdate},
        wacore_binary::Node,
    };

    const GROUP: &str = "120363402106@g.us";
    const LID: &str = "251556368777322@lid";
    const DEVICE: &str = "628123456789@s.whatsapp.net";

    fn resolver() -> FakeResolver {
        FakeResolver::new(&[("251556368777322", "6289685000000")])
    }

    fn tag(name: &'static str) -> NodeBuilder {
        NodeBuilder::new(name)
    }

    /// The payload for one `w:gp2` stanza changed by `LID`.
    async fn payload(children: Vec<Node>) -> Option<Value> {
        let node = tag("notification")
            .attr("type", "w:gp2")
            .attr("from", GROUP)
            .attr("participant", LID)
            .attr("t", secs("2026-12-10T08:00:00Z").to_string())
            .children(children)
            .build();
        let n = GroupNotification::try_from_node_ref(&node.as_node_ref()).unwrap();
        let env = group_info_envelope(&resolver(), &n, DEVICE).await?;
        Some(v10(env, DEVICE))
    }

    #[tokio::test]
    async fn settings_changed_together_are_one_event() {
        let actual = payload(vec![
            tag("ephemeral").attr("expiration", "86400").build(),
            tag("announcement").build(),
        ])
        .await
        .unwrap();
        let mut expected = doc_example("Group Settings Change");
        expected["payload"]["chat_id"] = GROUP.into();
        expected["payload"]["changed_by"] = "6289685000000@s.whatsapp.net".into();
        assert_matches_doc(&actual, &expected);
    }

    #[tokio::test]
    async fn name_change() {
        let subject = |owner_pn: Option<&str>| {
            let mut node = tag("subject")
                .attr("subject", "Project Team")
                .attr("s_o", LID)
                .attr("s_t", "1753698900");
            if let Some(pn) = owner_pn {
                node = node.attr("s_o_pn", pn);
            }
            node.build()
        };
        let mut actual = payload(vec![subject(None)]).await.unwrap();
        let by = "6289685000000@s.whatsapp.net";
        assert_eq!(take(&mut actual, "changes"), json!(["name"]));
        assert_eq!(take(&mut actual, "changed_by"), by);
        let mut expected = doc_example_n("Group Settings Change", 1);
        expected["payload"]["chat_id"] = GROUP.into();
        expected["payload"]["name_set_by"] = by.into();
        expected["timestamp"] = actual["timestamp"].clone();
        assert_matches_doc(&actual, &expected);

        // The phone number WhatsApp sent wins.
        let pn = "6289111111111@s.whatsapp.net";
        let actual = payload(vec![subject(Some(pn))]).await.unwrap();
        assert_eq!(actual["payload"]["name_set_by"], pn);
    }

    #[tokio::test]
    async fn each_setting() {
        let by = "6289685000000@s.whatsapp.net";
        let body = tag("body").string_content("Rules").build();
        let state = |s: &'static str| tag("group_join").attr("state", s).build();
        for (node, change, fields) in [
            (
                tag("description").attr("id", "1").children([body]),
                "topic",
                json!({"topic": "Rules", "topic_deleted": false, "topic_set_by": by}),
            ),
            (
                tag("description")
                    .attr("id", "1")
                    .children([tag("delete").build()]),
                "topic",
                json!({"topic": "", "topic_deleted": true, "topic_set_by": by}),
            ),
            (tag("locked"), "locked", json!({"locked": true})),
            (tag("unlocked"), "locked", json!({"locked": false})),
            (
                tag("not_announcement"),
                "announce",
                json!({"announce": false}),
            ),
            (
                tag("not_ephemeral"),
                "ephemeral",
                json!({"disappearing_timer": 0}),
            ),
            (
                tag("membership_approval_mode").children([state("on")]),
                "join_approval",
                json!({"join_approval_required": true}),
            ),
            (
                tag("membership_approval_mode").children([state("off")]),
                "join_approval",
                json!({"join_approval_required": false}),
            ),
            (
                tag("invite").attr("code", "AbC"),
                "invite_link",
                json!({"invite_link": "https://chat.whatsapp.com/AbC"}),
            ),
            (
                tag("delete").attr("reason", "admin"),
                "deleted",
                json!({"deleted": true, "delete_reason": "admin"}),
            ),
            (tag("suspended"), "suspended", json!({"suspended": true})),
            (tag("unsuspended"), "suspended", json!({"suspended": false})),
        ] {
            let actual = payload(vec![node.build()]).await.unwrap();
            let mut expected = fields;
            expected["chat_id"] = GROUP.into();
            expected["changes"] = json!([change]);
            expected["changed_by"] = by.into();
            assert_eq!(actual["payload"], expected);
        }
    }

    #[tokio::test]
    async fn participants_alone_are_not_a_setting() {
        let member = tag("participant").attr("jid", LID).build();
        let add = tag("add").children([member]).build();
        assert!(payload(vec![add]).await.is_none());
    }

    #[tokio::test]
    async fn photo() {
        let update = |target: &str, removed: bool| {
            PictureUpdate::builder()
                .jid(jid(target))
                .author(jid(LID))
                .timestamp(crate::wa::sdk::Timestamp::from_secs(0).unwrap())
                .removed(removed)
                .picture_id("1700000000".to_owned())
                .build()
        };
        let r = resolver();
        let set = group_picture_envelope(&r, &update(GROUP, false), DEVICE).await;
        assert_eq!(
            set.unwrap()["payload"],
            json!({
                "chat_id": GROUP,
                "changes": ["picture"],
                "picture_removed": false,
                "picture_id": "1700000000",
                "changed_by": "6289685000000@s.whatsapp.net",
            })
        );
        let removed = group_picture_envelope(&r, &update(GROUP, true), DEVICE).await;
        let removed = removed.unwrap();
        assert_eq!(removed["payload"]["picture_removed"], true);
        assert!(removed["payload"].get("picture_id").is_none());
        let user = group_picture_envelope(&r, &update(DEVICE, false), DEVICE).await;
        assert!(user.is_none());
    }
}

#[test]
fn device_disconnected() {
    let env = device_envelope(
        DEVICE_DISCONNECTED,
        "org_2",
        Some("628123456789@s.whatsapp.net"),
        disconnected_payload("connection_lost", true),
        secs("2026-12-10T08:00:00Z"),
    );
    let expected = doc_example("Device Paired, Connected, and Disconnected");
    assert_matches_doc(&Value::Object(env), &expected);
    assert_eq!(
        connect_failure_payload(418, Some("no")),
        json!({"reason": "connect_failure", "auto_reconnect": false, "code": 418, "message": "no"})
    );
    let silent = connect_failure_payload(400, None);
    assert!(silent.get("message").is_none());
}

#[test]
fn group_joined_shape() {
    let env = group_joined_envelope(
        &jid("120363402106@g.us"),
        &jid("628123456789:5@s.whatsapp.net"),
        "invite",
        "Team",
        "628123456789@s.whatsapp.net",
        0,
    );
    assert_eq!(env["event"], "group.joined");
    assert_eq!(
        env["payload"],
        json!({"chat_id":"120363402106@g.us","type":"join","jids":["628123456789@s.whatsapp.net"],"reason":"invite","group_name":"Team"})
    );
}

#[tokio::test]
async fn call_offer_events() {
    let r = FakeResolver::new(&[]);
    let mut view = CallOfferView {
        call_id: "ABC123DEF456".into(),
        from: jid("628987654321@s.whatsapp.net"),
        auto_rejected: false,
        is_call_ended: false,
        terminate_reason: String::new(),
        platform: "android".into(),
        version: "2.24.1.5".into(),
        group: None,
    };
    let device = "628123456789@s.whatsapp.net";
    let ts = secs("2026-02-05T12:00:00Z");
    let actual = v10(
        call_offer_envelope(&r, &view, "my-device", ts).await,
        device,
    );
    assert_matches_doc(&actual, &doc_example("Call Offer"));

    view.auto_rejected = true;
    view.group = Some(jid("120363402106@g.us"));
    let actual = v10(
        call_offer_envelope(&r, &view, "my-device", ts).await,
        device,
    );
    let mut expected = doc_example("Call Offer with Auto-Reject Enabled");
    expected["payload"]["group_jid"] = json!("120363402106@g.us");
    assert_matches_doc(&actual, &expected);

    view.platform.clear();
    view.version.clear();
    let bare = call_offer_envelope(&r, &view, device, ts).await;
    assert!(bare["payload"].get("remote_platform").is_none());
    assert!(bare["payload"].get("remote_version").is_none());
    assert!(bare["payload"].get("is_call_ended").is_none());

    view.is_call_ended = true;
    view.terminate_reason = "timeout".into();
    let ended = call_offer_envelope(&r, &view, device, ts).await;
    assert_eq!(ended["payload"]["is_call_ended"], true);
    assert_eq!(ended["payload"]["terminate_reason"], "timeout");
}

#[tokio::test]
async fn group_invite_message_carries_caption_without_code() {
    let mut invite = proto::message::GroupInviteMessage::default();
    invite.group_jid = Some("120363000@g.us".into());
    invite.invite_code = Some("SECRET_INVITE_CODE".into());
    invite.caption = Some("Join our project group".into());
    let msg = field(
        |m, v| m.group_invite_message = MessageField::some(v),
        invite,
    );
    let incoming = media_msg("INV1", "2026-12-29T00:00:00Z", msg);
    let (_, payload) = message_payload(&FakeResolver::new(&[]), &incoming).await;
    assert_eq!(payload["body"], "Join our project group");
    assert!(
        !Value::Object(payload)
            .to_string()
            .contains("SECRET_INVITE_CODE")
    );
}

#[tokio::test]
async fn presence_events() {
    let r = FakeResolver::new(&[("251556368777322", "628987654321")]);
    let device = "628123456789@s.whatsapp.net";
    let section = DOC
        .split("## Presence Events")
        .nth(1)
        .and_then(|s| s.split("### Presence Event Fields").next())
        .unwrap();
    let blocks: Vec<Value> = section
        .split("```json")
        .skip(1)
        .map(|b| b.split("```").next().unwrap().trim())
        .filter(|b| b.contains("\"event\": \"presence\""))
        .map(|b| serde_json::from_str(b).unwrap())
        .collect();
    assert_eq!(blocks.len(), 2);

    let offline = presence_envelope(
        &r,
        &jid("628987654321@s.whatsapp.net"),
        false,
        Some(secs("2026-01-22T12:04:35Z")),
        "my-device",
        secs("2026-01-22T12:05:00Z"),
    )
    .await;
    assert_matches_doc(&v10(offline, device), &blocks[0]);

    // LID sender is resolved and reported; no last_seen when hidden.
    let online = presence_envelope(
        &r,
        &jid("251556368777322@lid"),
        true,
        None,
        device,
        secs("2026-01-22T12:10:00Z"),
    )
    .await;
    assert_eq!(online["payload"]["from_lid"], "251556368777322@lid");
    let mut online = v10(online, device);
    online["payload"]
        .as_object_mut()
        .unwrap()
        .remove("from_lid");
    assert_matches_doc(&online, &blocks[1]);
}

#[tokio::test]
async fn message_deleted_event() {
    let r = FakeResolver::new(&[]);
    let view = DeletedView {
        id: "3EB0C127D7BACC83D6A1".into(),
        from: jid("628987654321@s.whatsapp.net"),
        event_chat: jid("628987654321@s.whatsapp.net"),
        chat_id: "628987654321@s.whatsapp.net".into(),
        content: "Hello, how are you?".into(),
        sender: "628987654321@s.whatsapp.net".into(),
        timestamp: secs("2025-07-13T10:30:00Z"),
        was_from_me: false,
        media_type: String::new(),
        filename: String::new(),
    };
    let actual = v10(
        message_deleted_envelope(&r, &view, "my-device", secs("2025-07-13T11:12:00Z")).await,
        "628123456789@s.whatsapp.net",
    );
    assert_matches_doc(&actual, &doc_example("Message Deleted"));

    let mut media = view.clone();
    media.media_type = "image".into();
    media.filename = "a.jpg".into();
    media.event_chat = jid("251556368777322@lid");
    let env = message_deleted_envelope(&r, &media, "d", 0).await;
    assert_eq!(env["payload"]["original_media_type"], "image");
    assert_eq!(env["payload"]["original_filename"], "a.jpg");
    assert_eq!(env["payload"]["chat_lid"], "251556368777322@lid");
}

#[tokio::test]
async fn label_events() {
    let device = "628123456789@s.whatsapp.net";
    let edit = label_edit_envelope(
        &LabelEditView {
            label_id: "9".into(),
            name: Some("Important".into()),
            color: Some(2),
            predefined_id: Some(1),
            deleted: Some(false),
            order_index: Some(1),
            is_active: Some(true),
            kind: Some("CUSTOM".into()),
            is_immutable: Some(false),
            mute_end_time_ms: Some(0),
        },
        "my-device",
        secs("2026-01-22T12:03:00Z"),
    );
    let mut expected = doc_example("Label Edit");
    // GOWA emits `predefinedId` (int32) as a JSON number; the doc shows a string.
    expected["payload"]["predefined_id"] = json!(1);
    assert_matches_doc(&v10(edit, device), &expected);

    // Absent fields are omitted.
    let sparse = label_edit_envelope(
        &LabelEditView {
            label_id: "9".into(),
            deleted: Some(true),
            ..Default::default()
        },
        device,
        0,
    );
    assert_eq!(sparse["payload"], json!({"label_id": "9", "deleted": true}));

    let r = FakeResolver::new(&[("251556368777322", "628987654321")]);
    let assoc = label_association_envelope(
        &r,
        "9",
        true,
        &jid("120363402106@g.us"),
        "my-device",
        secs("2026-01-22T12:04:00Z"),
    )
    .await;
    let mut expected = doc_example("Label Association");
    expected["payload"]["chat_id"] = json!("120363402106@g.us");
    assert_matches_doc(&v10(assoc, device), &expected);

    let lid =
        label_association_envelope(&r, "9", false, &jid("251556368777322@lid"), device, 0).await;
    assert_eq!(lid["payload"]["chat_lid"], "251556368777322@lid");
    assert_eq!(lid["payload"]["chat_id"], "628987654321@s.whatsapp.net");
    assert_eq!(lid["payload"]["labeled"], false);
}

#[test]
fn device_reachout_timelock() {
    let actual = Value::Object(device_envelope(
        DEVICE_REACHOUT_TIMELOCK,
        "org_2",
        Some("628123456789@s.whatsapp.net"),
        reachout_timelock_payload(true, "", Some(secs("2026-10-28T21:00:00Z"))),
        secs("2026-10-28T09:00:00Z"),
    ));
    assert_matches_doc(&actual, &doc_example("Device Reach-out Timelock"));
    assert_eq!(
        reachout_timelock_payload(false, "BIZ", None),
        json!({"is_active": false, "enforcement_type": "BIZ"})
    );
}

#[test]
fn newsletter_message_event() {
    let actual = newsletter_message_envelope(
        &jid("120363123456789@newsletter"),
        &[LiveMessageView {
            server_id: 123,
            forwards_count: 42,
            reactions: vec![("👍".into(), 50), ("❤️".into(), 25)],
        }],
        "my-device",
        secs("2026-01-18T12:00:00Z"),
    );
    assert_matches_doc(
        &v10(actual, "628123456789@s.whatsapp.net"),
        &doc_example("Newsletter Message"),
    );

    // Counters of zero and no reactions are omitted.
    let bare = newsletter_message_envelope(
        &jid("1@newsletter"),
        &[LiveMessageView {
            server_id: 7,
            ..Default::default()
        }],
        "",
        0,
    );
    assert_eq!(bare["payload"]["messages"], json!([{"server_id": 7}]));
}

#[test]
fn newsletter_change_events() {
    let id = "120363123456789@newsletter";
    let ts = secs("2026-01-18T12:00:00Z");
    let update = |key: &str, change: Value| json!({ "data": { key: change } });
    let joined = update(
        "xwa2_notify_newsletter_on_join",
        json!({
            "id": id,
            "state": {"type": "ACTIVE"},
            "thread_metadata": {
                "name": {"text": "Tech News Daily"},
                "description": {"text": "Latest tech updates and news"},
            },
        }),
    );
    let left = update(
        "xwa2_notify_newsletter_on_leave",
        json!({"id": id, "role": "SUBSCRIBER"}),
    );
    let mute = update(
        "xwa2_notify_newsletter_on_mute_change",
        json!({"id": id, "mute": "ON"}),
    );
    let setting = |kind: &str| {
        update(
            "xwa2_notify_newsletter_on_user_setting_change",
            json!({"id": id, "setting": {"type": kind, "value": "ON"}}),
        )
    };
    for (heading, name, update) in [
        ("Newsletter Joined", NEWSLETTER_JOINED, joined),
        ("Newsletter Left", NEWSLETTER_LEFT, left),
        ("Newsletter Mute", NEWSLETTER_MUTE, mute),
        (
            "Newsletter Mute",
            NEWSLETTER_MUTE,
            setting("MUTE_ADMIN_ACTIVITY"),
        ),
    ] {
        let (event, env) = newsletter_change_envelope(&update, "my-device", ts).unwrap();
        assert_eq!(event, name);
        assert_matches_doc(
            &v10(env, "628123456789@s.whatsapp.net"),
            &doc_example(heading),
        );
    }

    // An unnamed channel leaves name and description out.
    let bare = update("xwa2_notify_newsletter_on_join", json!({"id": id}));
    let (_, env) = newsletter_change_envelope(&bare, "", ts).unwrap();
    assert_eq!(env["payload"], json!({"newsletter_id": id}));

    // Other mex updates, and a null change, are not channel events.
    for other in [
        update("xwa2_notify_account_reachout_timelock", json!({})),
        update("xwa2_notify_newsletter_on_join", Value::Null),
        setting("MUTE_FOLLOWER_ACTIVITY"),
        Value::Null,
    ] {
        assert!(newsletter_change_envelope(&other, "", ts).is_none());
    }
}

#[test]
fn rfc3339_in_zone_matches_go() {
    assert_eq!(
        rfc3339_in(1_700_000_000, chrono_tz::UTC),
        "2023-11-14T22:13:20Z"
    );
    assert_eq!(
        rfc3339_in(1_700_000_000, chrono_tz::Asia::Jakarta),
        "2023-11-15T05:13:20+07:00"
    );
    // Half-hour offset and DST.
    assert_eq!(
        rfc3339_in(1_700_000_000, chrono_tz::Asia::Kolkata),
        "2023-11-15T03:43:20+05:30"
    );
    assert_eq!(
        rfc3339_in(1_690_000_000, chrono_tz::Europe::Paris),
        "2023-07-22T06:26:40+02:00"
    );
    // A zero-offset zone still prints `Z`, like Go.
    assert_eq!(
        rfc3339_in(1_700_000_000, chrono_tz::Europe::London),
        "2023-11-14T22:13:20Z"
    );
}

/// `WHATSAPP_WEBHOOK_INCLUDE_OUTGOING`: an API-sent text yields the same
/// `message` payload as a phone-sent one (`is_from_me`, our own `from`).
#[tokio::test]
async fn api_sent_message_payload() {
    let r = FakeResolver::new(&[]);
    let m = crate::usecase::send::sent_view(
        "3EB0AAAA",
        &jid("628987654321@s.whatsapp.net"),
        jid("628111111111@s.whatsapp.net"),
        "Me".into(),
        secs("2023-10-15T10:30:00Z"),
        msgx::conversation("sent from the API"),
    );
    let phone = IncomingMessage {
        is_from_me: true,
        ..incoming(
            "3EB0AAAA",
            "628987654321@s.whatsapp.net",
            "628111111111@s.whatsapp.net",
            "Me",
            "2023-10-15T10:30:00Z",
            msgx::conversation("sent from the API"),
        )
    };
    let actual = message_envelope(&r, &m, "628111111111@s.whatsapp.net").await;
    let expected = message_envelope(&r, &phone, "628111111111@s.whatsapp.net").await;
    assert_eq!(actual, expected);
    assert_eq!(actual["event"], "message");
    assert_eq!(actual["payload"]["is_from_me"], true);
    assert_eq!(actual["payload"]["from"], "628111111111@s.whatsapp.net");
    assert_eq!(actual["payload"]["chat_id"], "628987654321@s.whatsapp.net");
    assert_eq!(actual["payload"]["body"], "sent from the API");
}

mod polls {
    //! `### Poll Messages` in `webhook-payload.md`.

    use std::sync::Mutex;

    use super::*;
    use crate::storage::chat::{PollDefinition, PollOption};

    const GROUP: &str = "120363402106@g.us";
    const VOTER: &str = "628123456789@s.whatsapp.net";

    #[derive(Default)]
    struct PollResolver {
        polls: Mutex<Vec<PollDefinition>>,
        /// Hashes a vote opens to; `None`: decryption fails.
        vote: Option<Vec<Vec<u8>>>,
        update: Option<proto::Message>,
    }

    impl Resolver for PollResolver {
        async fn pn_for_lid(&self, _: &Jid) -> Option<Jid> {
            None
        }
        async fn display_name(&self, _: &Jid, _: bool, _: &str) -> String {
            String::new()
        }
        fn auto_download(&self) -> bool {
            false
        }
        async fn save_media<'a>(&'a self, _: MediaRef<'a>) -> anyhow::Result<String> {
            anyhow::bail!("disabled")
        }
        async fn poll_definition(&self, chats: &[String], id: &str) -> Option<PollDefinition> {
            let polls = self.polls.lock().unwrap();
            polls
                .iter()
                .find(|p| p.poll_message_id == id && chats.contains(&p.chat_jid))
                .or_else(|| polls.iter().find(|p| p.poll_message_id == id))
                .cloned()
        }
        async fn save_poll_definition(&self, definition: PollDefinition) {
            let mut polls = self.polls.lock().unwrap();
            polls.retain(|p| p.poll_message_id != definition.poll_message_id);
            polls.push(definition);
        }
        async fn append_poll_option(&self, chat: &str, id: &str, option: PollOption) {
            let mut polls = self.polls.lock().unwrap();
            if let Some(p) = polls
                .iter_mut()
                .find(|p| p.poll_message_id == id && p.chat_jid == chat)
                && !p.options.iter().any(|o| o.hash == option.hash)
            {
                p.options.push(option);
            }
        }
        async fn decrypt_poll_vote(
            &self,
            _: &PollDefinition,
            _: &IncomingMessage,
            _: &[u8],
            _: &[u8],
        ) -> Option<Vec<Vec<u8>>> {
            self.vote.clone()
        }
        async fn decrypt_poll_update(
            &self,
            _: &PollDefinition,
            _: &IncomingMessage,
            _: &proto::message::SecretEncryptedMessage,
        ) -> Option<proto::Message> {
            self.update.clone()
        }
    }

    fn creation(question: &str, options: &[&str]) -> proto::message::PollCreationMessage {
        let mut poll = proto::message::PollCreationMessage::default();
        poll.name = Some(question.into());
        poll.selectable_options_count = Some(1);
        poll.options = options
            .iter()
            .map(|name| {
                let mut o = proto::message::poll_creation_message::Option::default();
                o.option_name = Some((*name).into());
                o
            })
            .collect();
        poll
    }

    fn lunch() -> PollDefinition {
        crate::events::poll_definition(
            "dev",
            GROUP,
            "POLL-1",
            "v3",
            &creation("Lunch?", &["Pizza", "Sushi"]),
            1,
            VOTER,
            Some(vec![1; 32]),
        )
    }

    fn key(id: &str) -> proto::MessageKey {
        let mut k = proto::MessageKey::default();
        k.id = Some(id.into());
        k.remote_jid = Some(GROUP.into());
        k
    }

    fn vote_message() -> proto::Message {
        let mut enc = proto::message::PollEncValue::default();
        enc.enc_payload = Some(vec![1]);
        enc.enc_iv = Some(vec![2; 12]);
        let mut update = proto::message::PollUpdateMessage::default();
        update.poll_creation_message_key = MessageField::some(key("POLL-1"));
        update.vote = MessageField::some(enc);
        field(|m, v| m.poll_update_message = MessageField::some(v), update)
    }

    fn hash(name: &str) -> Vec<u8> {
        crate::wa::sdk::wacore::poll::compute_option_hash(name)
            .as_slice()
            .to_vec()
    }

    async fn payload(r: &PollResolver, id: &str, message: proto::Message) -> Value {
        let m = incoming(id, GROUP, VOTER, "", "2026-12-18T09:00:00Z", message);
        let (event, p) = message_payload(r, &m).await;
        assert_eq!(event, MESSAGE);
        Value::Object(p)
    }

    fn assert_poll(actual: &Value, expected: &Value) {
        assert_eq!(actual["body"], expected["body"]);
        assert_eq!(actual["poll"], expected["poll"]);
    }

    #[tokio::test]
    async fn creation_matches_doc() {
        let doc = doc_example_n("Poll Messages", 0);
        let mut poll = creation("Lunch?", &["Pizza", "Sushi"]);
        poll.selectable_options_count = Some(1);
        let message = field(
            |m, v| m.poll_creation_message_v3 = MessageField::some(v),
            poll,
        );
        let p = payload(&PollResolver::default(), "POLL-1", message).await;
        assert_poll(&p, &doc["payload"]);
    }

    #[tokio::test]
    async fn resolved_vote_matches_doc() {
        let doc = doc_example_n("Poll Messages", 1);
        let r = PollResolver {
            polls: Mutex::new(vec![lunch()]),
            vote: Some(vec![hash("Sushi")]),
            ..Default::default()
        };
        let p = payload(&r, "VOTE-1", vote_message()).await;
        // The doc's resolved vote leaves out the creation-only fields.
        let mut expected = doc["payload"].clone();
        expected["poll"]["selectable_options_count"] = 1.into();
        expected["poll"]["version"] = "v3".into();
        assert_poll(&p, &expected);
    }

    #[tokio::test]
    async fn cleared_vote_matches_doc() {
        let doc = doc_example_n("Poll Messages", 2);
        let mut def = lunch();
        def.question.clear();
        def.options.clear();
        def.selectable_option_count = 0;
        def.version.clear();
        let r = PollResolver {
            polls: Mutex::new(vec![def]),
            vote: Some(vec![]),
            ..Default::default()
        };
        let p = payload(&r, "VOTE-2", vote_message()).await;
        assert_poll(&p, &doc);
    }

    #[tokio::test]
    async fn add_option_matches_doc() {
        let doc = doc_example_n("Poll Messages", 3);
        let r = PollResolver {
            polls: Mutex::new(vec![lunch()]),
            ..Default::default()
        };
        let mut add = proto::message::PollAddOptionMessage::default();
        add.poll_creation_message_key = MessageField::some(key("POLL-1"));
        let mut option = proto::message::poll_creation_message::Option::default();
        option.option_name = Some("Ramen".into());
        add.add_option = MessageField::some(option);
        let message = field(
            |m, v| m.poll_add_option_message = MessageField::some(v),
            add,
        );
        let p = payload(&r, "ADD-1", message).await;
        let mut expected = doc.clone();
        expected["poll"]["selectable_options_count"] = 1.into();
        expected["poll"]["version"] = "v3".into();
        assert_poll(&p, &expected);
    }

    #[tokio::test]
    async fn unresolved_votes_degrade() {
        // No stored definition: nothing opens the vote.
        let p = payload(&PollResolver::default(), "VOTE-3", vote_message()).await;
        assert_eq!(p["body"], "Poll vote: POLL-1 (decrypt failed)");
        assert_eq!(
            p["poll"],
            json!({"type": "vote", "poll_id": "POLL-1", "resolution_status": "decrypt_failed"})
        );
        // A hash outside the catalogue.
        let r = PollResolver {
            polls: Mutex::new(vec![lunch()]),
            vote: Some(vec![hash("Pizza"), hash("Tacos")]),
            ..Default::default()
        };
        let p = payload(&r, "VOTE-4", vote_message()).await;
        assert_eq!(p["body"], "Poll vote: Pizza (partially resolved)");
        assert_eq!(p["poll"]["resolution_status"], "partially_resolved");
        assert_eq!(
            p["poll"]["selected_option_hashes"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn encrypted_edit_replaces_definition() {
        let edited = field(
            |m, v| m.poll_creation_message_v3 = MessageField::some(v),
            creation("Dinner?", &["Pizza", "Soup"]),
        );
        let r = PollResolver {
            polls: Mutex::new(vec![lunch()]),
            update: Some(edited),
            ..Default::default()
        };
        let mut envelope = proto::message::SecretEncryptedMessage::default();
        envelope.target_message_key = MessageField::some(key("POLL-1"));
        envelope.secret_enc_type =
            Some(proto::message::secret_encrypted_message::SecretEncType::POLL_EDIT);
        let message = field(
            |m, v| m.secret_encrypted_message = MessageField::some(v),
            envelope,
        );
        let p = payload(&r, "EDIT-1", message.clone()).await;
        assert_eq!(p["body"], "Poll edited: Dinner?");
        assert_eq!(p["poll"]["type"], "edit");
        assert_eq!(p["poll"]["options"][1]["name"], "Soup");
        assert_eq!(r.polls.lock().unwrap()[0].question, "Dinner?");

        // Without the edit's plaintext: the stored poll, marked failed.
        let r = PollResolver {
            polls: Mutex::new(vec![lunch()]),
            ..Default::default()
        };
        let p = payload(&r, "EDIT-2", message).await;
        assert_eq!(p["body"], "Poll edited: Lunch?");
        assert_eq!(p["poll"]["resolution_status"], "decrypt_failed");
    }
}

/// `### Business Template Message` through `### List / Button Reply`, and
/// `### Interactive Replies and Orders` / `### Order Message`.
mod business {
    use super::*;
    use proto::message as pm;

    /// The first ```json block after a heading that shows only a
    /// `"key": {...}` member instead of a whole document.
    fn doc_member(heading: &str) -> Value {
        let start = DOC.find(&format!("### {heading}\n")).expect("heading");
        let rest = &DOC[start..];
        let open = rest.find("```json\n").expect("json block") + 8;
        let close = rest[open..].find("```").expect("block end") + open;
        serde_json::from_str(&format!("{{{}}}", &rest[open..close])).expect("valid member")
    }

    async fn payload(message: proto::Message) -> Value {
        let m = media_msg("BIZ1", "2026-09-25T10:00:00Z", message);
        Value::Object(message_payload(&FakeResolver::new(&[]), &m).await.1)
    }

    fn some(s: &str) -> Option<String> {
        Some(s.to_owned())
    }

    fn template_button(
        button: proto::hydrated_template_button::HydratedButton,
    ) -> proto::HydratedTemplateButton {
        let mut b = proto::HydratedTemplateButton::default();
        b.hydrated_button = Some(button);
        b
    }

    #[tokio::test]
    async fn template_matches_doc() {
        use pm::template_message::{HydratedFourRowTemplate, hydrated_four_row_template::Title};
        use proto::hydrated_template_button::{self as hb, HydratedButton};

        let mut url = hb::HydratedURLButton::default();
        url.display_text = some("Track order");
        url.url = some("https://acme.example/track/1234");
        let mut call = hb::HydratedCallButton::default();
        call.display_text = some("Call us");
        call.phone_number = some("+15550100");
        let mut quick = hb::HydratedQuickReplyButton::default();
        quick.display_text = some("Stop updates");
        quick.id = some("stop");

        let mut rows = HydratedFourRowTemplate::default();
        rows.title = Some(Title::HydratedTitleText("Order confirmed".into()));
        rows.hydrated_content_text = some("Hi John, your order #1234 has shipped.");
        rows.hydrated_footer_text = some("Acme Store");
        rows.hydrated_buttons = vec![
            template_button(HydratedButton::UrlButton(Box::new(url))),
            template_button(HydratedButton::CallButton(Box::new(call))),
            template_button(HydratedButton::QuickReplyButton(Box::new(quick))),
        ];
        let mut template = pm::TemplateMessage::default();
        template.template_id = some("order_confirmed");
        template.hydrated_template = MessageField::some(rows);

        let m = incoming(
            "3EB0A1B2C3D4E5F60718",
            "628123456789@s.whatsapp.net",
            "628123456789@s.whatsapp.net",
            "Acme Store",
            "2026-09-25T10:00:00Z",
            field(|m, v| m.template_message = MessageField::some(v), template),
        );
        let actual =
            message_envelope(&FakeResolver::new(&[]), &m, "628987654321@s.whatsapp.net").await;
        assert_matches_doc(&actual, &doc_example("Business Template Message"));
    }

    #[tokio::test]
    async fn buttons_match_doc() {
        let button = |id: &str, text: &str| {
            let mut label = pm::buttons_message::button::ButtonText::default();
            label.display_text = some(text);
            let mut b = pm::buttons_message::Button::default();
            b.button_id = some(id);
            b.button_text = MessageField::some(label);
            b
        };
        let mut buttons = pm::ButtonsMessage::default();
        buttons.header = Some(pm::buttons_message::Header::Text("Support".into()));
        buttons.content_text = some("Please choose the service");
        buttons.footer_text = some("Reply with a button");
        let mut nf_info = pm::buttons_message::button::NativeFlowInfo::default();
        nf_info.name = some("quick_reply");
        nf_info.params_json = some(r#"{"display_text":"Support","id":"support"}"#);
        let mut nf_btn = pm::buttons_message::Button::default();
        nf_btn.button_id = some("support");
        nf_btn.native_flow_info = MessageField::some(nf_info);
        buttons.buttons = vec![button("sales", "Sales"), nf_btn];
        let actual = payload(field(
            |m, v| m.buttons_message = MessageField::some(v),
            buttons,
        ))
        .await;
        assert_eq!(actual["buttons"], doc_member("Buttons Message")["buttons"]);
        assert_eq!(
            actual["body"],
            "Support\nPlease choose the service\nReply with a button\n[Sales]\n[Support]"
        );
    }

    /// What `/send/interactive` and Cloud API senders produce: the buttons are
    /// readable next to the `interactive` text.
    #[tokio::test]
    async fn top_level_interactive_fills_buttons() {
        use pm::interactive_message as im;
        let mut button = im::native_flow_message::NativeFlowButton::default();
        button.name = some("quick_reply");
        button.button_params_json = some(r#"{"display_text":"Ya","id":"ya"}"#);
        let mut flow = im::NativeFlowMessage::default();
        flow.buttons = vec![button];
        let mut body = im::Body::default();
        body.text = some("Pilih");
        let mut interactive = pm::InteractiveMessage::default();
        interactive.body = MessageField::some(body);
        interactive.interactive_message =
            Some(im::InteractiveMessage::NativeFlowMessage(Box::new(flow)));
        let actual = payload(field(
            |m, v| m.interactive_message = MessageField::some(v),
            interactive,
        ))
        .await;
        assert_eq!(actual["body"], "Pilih\n[quick_reply] Ya");
        assert_eq!(actual["interactive"], actual["body"]);
        assert_eq!(
            actual["buttons"],
            json!({"body": "Pilih", "buttons": [{"type": "quick_reply", "reply_kind": "native_flow", "text": "Ya", "id": "ya"}]})
        );
        assert!(actual.get("selection").is_none());
    }

    #[tokio::test]
    async fn product_matches_doc() {
        let mut snapshot = pm::product_message::ProductSnapshot::default();
        snapshot.product_id = some("p-77");
        snapshot.title = some("Weekend package");
        snapshot.description = some("2 nights, breakfast included");
        snapshot.currency_code = some("IDR");
        snapshot.price_amount1000 = Some(3_500_000);
        let mut catalog = pm::product_message::CatalogSnapshot::default();
        catalog.title = some("Packages");
        let mut product = pm::ProductMessage::default();
        product.product = MessageField::some(snapshot);
        product.catalog = MessageField::some(catalog);
        product.business_owner_jid = some("628111222333@s.whatsapp.net");
        let actual = payload(field(
            |m, v| m.product_message = MessageField::some(v),
            product,
        ))
        .await;
        assert_eq!(actual["product"], doc_member("Product Message")["product"]);
        assert_eq!(actual["body"], "Product: Weekend package (IDR 3500.00)");
    }

    #[tokio::test]
    async fn list_matches_doc() {
        use pm::list_message as lm;
        let mut row = lm::Row::default();
        row.row_id = some("tea");
        row.title = some("Tea");
        row.description = some("Black tea");
        let mut section = lm::Section::default();
        section.title = some("Drinks");
        section.rows = vec![row];
        let mut list = pm::ListMessage::default();
        list.title = some("Menu");
        list.button_text = some("Choose");
        list.list_type = Some(lm::ListType::SINGLE_SELECT);
        list.sections = vec![section];
        let actual = payload(field(
            |m, v| m.list_message = MessageField::some(v),
            list.clone(),
        ))
        .await;
        assert_eq!(actual["list"], doc_example("List Message"));
        assert_eq!(actual["body"], "List: Menu\n[Tea]");

        // Product lists name their products by section.
        let mut item = lm::Product::default();
        item.product_id = some("p-77");
        let mut products = lm::ProductSection::default();
        products.title = some("Packages");
        products.products = vec![item];
        let mut header = lm::ProductListHeaderImage::default();
        header.product_id = some("p-77");
        let mut info = lm::ProductListInfo::default();
        info.business_owner_jid = some("628111222333@s.whatsapp.net");
        info.header_image = MessageField::some(header);
        info.product_sections = vec![products];
        list.product_list_info = MessageField::some(info);
        let actual = payload(field(|m, v| m.list_message = MessageField::some(v), list)).await;
        assert_eq!(
            actual["list"]["product_list_info"],
            json!({
                "business_owner_jid": "628111222333@s.whatsapp.net",
                "header_product_id": "p-77",
                "product_sections": [{"title": "Packages", "product_ids": ["p-77"]}],
            })
        );
    }

    fn list_reply(id: &str, title: &str, description: &str) -> proto::Message {
        let mut row = pm::list_response_message::SingleSelectReply::default();
        row.selected_row_id = some(id);
        let mut reply = pm::ListResponseMessage::default();
        reply.title = some(title);
        reply.description = some(description);
        reply.single_select_reply = MessageField::some(row);
        field(
            |m, v| m.list_response_message = MessageField::some(v),
            reply,
        )
    }

    #[tokio::test]
    async fn list_reply_matches_doc() {
        let actual = payload(list_reply("row-void-pnr", "Void PNR", "Cancel the booking")).await;
        assert_eq!(
            actual["selection"],
            doc_member("List / Button Reply")["selection"]
        );
        assert_eq!(actual["body"], "Void PNR");
        let bare = payload(list_reply("row-void-pnr", "", "")).await;
        assert_eq!(bare["body"], "Selected option row-void-pnr");

        // The doc example leaves out the `selection` its text says is there.
        let m = incoming(
            "3EB0C127D7BACC83D6B7",
            "628987654321@s.whatsapp.net",
            "628123456789@s.whatsapp.net",
            "Jane Customer",
            "2023-10-15T12:06:00Z",
            list_reply("plan_monthly", "Monthly plan", "Billed every month"),
        );
        let mut actual =
            message_envelope(&FakeResolver::new(&[]), &m, "628987654321@s.whatsapp.net").await;
        let selection = actual["payload"]
            .as_object_mut()
            .unwrap()
            .remove("selection");
        assert_eq!(selection.unwrap()["selected_id"], "plan_monthly");
        assert_matches_doc(&actual, &doc_example("Interactive Replies and Orders"));
    }

    /// Both shapes a phone sent back for `/send/interactive` buttons
    /// (WhatsApp Business Android, 2026-12-22).
    #[tokio::test]
    async fn taps_on_sent_buttons() {
        let mut quoted = pm::ButtonsMessage::default();
        quoted.content_text = some("Pilih");
        let mut ci = proto::ContextInfo::default();
        ci.stanza_id = some("3EB0B8C94EC60316245EDC");
        ci.quoted_message = MessageField::some(field(
            |m, v| m.buttons_message = MessageField::some(v),
            quoted,
        ));
        let mut tap = pm::TemplateButtonReplyMessage::default();
        tap.selected_id = some("ya");
        tap.selected_display_text = some("Ya");
        tap.context_info = MessageField::some(ci);
        let actual = payload(field(
            |m, v| m.template_button_reply_message = MessageField::some(v),
            tap,
        ))
        .await;
        assert_eq!(actual["body"], "Ya");
        assert_eq!(
            actual["selection"],
            json!({"kind": "template", "text": "Ya", "selected_id": "ya"})
        );
        assert_eq!(
            actual["interactive_reply"],
            json!({"kind": "template_button", "id": "ya", "title": "Ya"})
        );
        assert_eq!(actual["replied_to_id"], "3EB0B8C94EC60316245EDC");
        assert_eq!(actual["quoted_body"], "Pilih");

        use pm::interactive_response_message as ir;
        let mut flow = ir::NativeFlowResponseMessage::default();
        flow.name = some("menu_options");
        flow.params_json = some(r#"{"id":"soto"}"#);
        let mut body = ir::Body::default();
        body.text = some("Soto");
        let mut pick = pm::InteractiveResponseMessage::default();
        pick.body = MessageField::some(body);
        pick.interactive_response_message = Some(
            ir::InteractiveResponseMessage::NativeFlowResponseMessage(Box::new(flow)),
        );
        let actual = payload(field(
            |m, v| m.interactive_response_message = MessageField::some(v),
            pick,
        ))
        .await;
        assert_eq!(actual["body"], "Soto");
        assert_eq!(
            actual["selection"],
            json!({"kind": "interactive", "text": "Soto", "selected_id": "soto"})
        );
        assert_eq!(
            actual["interactive_reply"],
            json!({
                "kind": "native_flow",
                "title": "Soto",
                "name": "menu_options",
                "response_json": r#"{"id":"soto"}"#,
            })
        );
    }

    #[tokio::test]
    async fn order_matches_doc() {
        let mut order = pm::OrderMessage::default();
        order.message = some("I'd like these, please");
        order.order_id = some("1234567890");
        order.order_title = some("Jane's Store");
        order.item_count = Some(2);
        order.total_amount1000 = Some(150_000);
        order.total_currency_code = some("BRL");
        let mut m = media_msg(
            "3EB0C127D7BACC83D6B8",
            "2023-10-15T12:07:00Z",
            field(|m, v| m.order_message = MessageField::some(v), order),
        );
        m.push_name = String::new(); // the example has no `from_name`
        let actual =
            message_envelope(&FakeResolver::new(&[]), &m, "628987654321@s.whatsapp.net").await;
        assert_matches_doc(&actual, &doc_example("Order Message"));
    }
}

/// `### Media Album`, `### Meta Ads Referral`, `### Conversion Attribution
/// and Media Metadata` and the interactive header media.
mod metadata {
    use super::*;
    use proto::message as pm;

    fn some(s: &str) -> Option<String> {
        Some(s.into())
    }

    fn text(context: proto::ContextInfo) -> proto::Message {
        msgx::extended_text("hi", context)
    }

    async fn payload(r: &FakeResolver, message: proto::Message) -> Value {
        let m = media_msg("M", "2023-10-15T12:00:00Z", message);
        Value::Object(message_payload(r, &m).await.1)
    }

    fn associated(kind: proto::message_association::AssociationType) -> proto::MessageContextInfo {
        let mut key = proto::MessageKey::default();
        key.id = some("3EB0A1B2C3D4E5F6A7B8");
        let mut association = proto::MessageAssociation::default();
        association.association_type = Some(kind);
        association.parent_message_key = MessageField::some(key);
        let mut info = proto::MessageContextInfo::default();
        info.message_association = MessageField::some(association);
        info
    }

    #[tokio::test]
    async fn album_header_and_item() {
        use proto::message_association::AssociationType;
        let mut album = pm::AlbumMessage::default();
        album.expected_image_count = Some(3);
        album.expected_video_count = Some(1);
        let m = media_msg(
            "3EB0A1B2C3D4E5F6A7B8",
            "2023-10-15T11:42:00Z",
            field(|m, v| m.album_message = MessageField::some(v), album),
        );
        let device = "628987654321@s.whatsapp.net";
        let actual = message_envelope(&FakeResolver::new(&[]), &m, device).await;
        assert_matches_doc(&actual, &doc_example_n("Media Album", 0));

        let mut item = image(None);
        item.message_context_info = MessageField::some(associated(AssociationType::MediaAlbum));
        let m = media_msg("3EB0F1E2D3C4B5A6F7E8", "2023-10-15T11:42:01Z", item.clone());
        let r = saving("statics/media/1752405121-image.jpeg");
        let mut actual = message_envelope(&r, &m, device).await;
        // GOWA v10.12.0 emits both `album_id` and `association` on album items,
        // while the older Media Album doc example only shows `album_id`.
        assert_eq!(
            take(&mut actual, "association"),
            json!({ "type": "media_album", "parent_id": "3EB0A1B2C3D4E5F6A7B8" })
        );
        assert_matches_doc(&actual, &doc_example_n("Media Album", 1));

        // The association can sit outside a wrapper.
        let mut wrapper = pm::FutureProofMessage::default();
        wrapper.message = MessageField::some(image(None));
        let mut wrapped = field(|m, v| m.ephemeral_message = MessageField::some(v), wrapper);
        wrapped.message_context_info = item.message_context_info.clone();
        let actual = payload(&r, wrapped).await;
        assert_eq!(actual["album_id"], "3EB0A1B2C3D4E5F6A7B8");

        item.message_context_info =
            MessageField::some(associated(AssociationType::HdImageDualUpload));
        assert!(payload(&r, item).await.get("album_id").is_none());
    }

    #[tokio::test]
    async fn meta_ads_referral() {
        use proto::context_info::{ExternalAdReplyInfo, external_ad_reply_info as ad};
        let mut info = ExternalAdReplyInfo::default();
        info.ctwa_clid = some("FAKE_CLID_abc123xyz");
        info.source_url = some("https://fb.me/fake-ad-link");
        info.source_id = some("123456789012345");
        info.r#ref = some("landing_page_01");
        info.source_app = some("facebook");
        info.media_type = Some(ad::MediaType::Image);
        info.title = some("Your Dream Farm");
        info.body = some("Discover exclusive rural properties in the countryside.");
        info.thumbnail_url = some("https://example.com/ad-thumbnail.jpg");
        info.original_image_url = some("https://example.com/ad-image.jpg");
        info.show_ad_attribution = Some(true);
        info.click_to_whatsapp_call = Some(false);
        info.contains_auto_reply = Some(false);
        info.automated_greeting_message_shown = Some(true);
        info.greeting_message_body = some("Hello! I want to know more about this ad.");
        info.source_type = some("ad");
        info.ad_type = Some(ad::AdType::Ctwa);
        let mut context = proto::ContextInfo::default();
        context.external_ad_reply = MessageField::some(info);
        let body = "Hello! I would like more information about the property.";
        let mut m = media_msg(
            "3EB0C127D7BACC83D6B4",
            "2023-10-15T12:00:00Z",
            msgx::extended_text(body, context),
        );
        m.push_name = "Jane Customer".into();
        let r = FakeResolver::new(&[]);
        let actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
        let heading = "Meta Ads Referral (Click-to-WhatsApp)";
        assert_matches_doc(&actual, &doc_example(heading));

        let mut empty = proto::ContextInfo::default();
        empty.external_ad_reply = MessageField::some(ExternalAdReplyInfo::default());
        assert!(payload(&r, text(empty)).await.get("referral").is_none());
    }

    #[tokio::test]
    async fn conversion_media_info_and_context() {
        let heading = "Conversion Attribution and Media Metadata";
        let expected = doc_example(heading);
        let mut context = proto::ContextInfo::default();
        context.conversion_source = some("FB_Ads");
        context.conversion_data = Some(vec![1, 2]);
        context.entry_point_conversion_source = some("ctwa_ad");
        context.entry_point_conversion_app = some("instagram");
        context.entry_point_conversion_delay_seconds = Some(4);
        context.forwarding_score = Some(6);
        context.mentioned_jid = vec!["111@lid".into()];
        context.expiration = Some(86400);
        let mut message = image(Some("Is this still available?"));
        let i = message.image_message.as_option_mut().unwrap();
        i.mimetype = some("image/jpeg");
        i.file_length = Some(204_800);
        // SHA-256 of "test", as the example.
        i.file_sha256 = Some(
            base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                expected["payload"]["media_info"]["file_sha256"]
                    .as_str()
                    .unwrap(),
            )
            .unwrap(),
        );
        i.width = Some(1080);
        i.height = Some(1350);
        i.context_info = MessageField::some(context);
        let mut m = media_msg("3EB0C127D7BACC83D6B5", "2023-10-15T12:05:00Z", message);
        m.push_name = "Jane Customer".into();
        let r = FakeResolver::new(&[("111", "628111222333")]);
        let mut actual = message_envelope(&r, &m, "628987654321@s.whatsapp.net").await;
        assert_eq!(
            take(&mut actual, "mentions"),
            json!(["628111222333@s.whatsapp.net"])
        );
        assert_eq!(take(&mut actual, "mentions_lid"), json!(["111@lid"]));
        assert_matches_doc(&actual, &expected);
    }

    /// Only the message's own context counts, and zeroes are left out.
    #[tokio::test]
    async fn absent_metadata_is_omitted() {
        let mut quoted = proto::ContextInfo::default();
        quoted.conversion_source = some("FB_Ads");
        quoted.forwarding_score = Some(3);
        quoted.expiration = Some(86400);
        let mut context = proto::ContextInfo::default();
        context.stanza_id = some("QUOTED1");
        context.forwarding_score = Some(0);
        context.quoted_message = MessageField::some(text(quoted));
        let actual = payload(&FakeResolver::new(&[]), text(context)).await;
        for key in [
            "conversion",
            "media_info",
            "forwarding_score",
            "mentioned_jids",
            "expiration",
            "referral",
            "album_id",
        ] {
            assert!(actual.get(key).is_none(), "{key}");
        }
    }

    #[tokio::test]
    async fn media_info_of_each_kind() {
        let r = FakeResolver::new(&[]);
        let mut video = pm::VideoMessage::default();
        video.seconds = Some(7);
        video.gif_playback = Some(true);
        let expected = json!({"seconds": 7, "gif_playback": true});
        for message in [
            field(
                |m, v| m.video_message = MessageField::some(v),
                video.clone(),
            ),
            field(|m, v| m.ptv_message = MessageField::some(v), video),
        ] {
            assert_eq!(payload(&r, message).await["media_info"], expected);
        }

        let mut audio = pm::AudioMessage::default();
        audio.seconds = Some(3);
        audio.ptt = Some(true);
        let message = field(|m, v| m.audio_message = MessageField::some(v), audio);
        let actual = payload(&r, message).await;
        assert_eq!(actual["media_info"], json!({"seconds": 3, "ptt": true}));

        let mut document = pm::DocumentMessage::default();
        document.file_name = some("a.pdf");
        document.file_length = Some(9);
        let message = field(|m, v| m.document_message = MessageField::some(v), document);
        let actual = payload(&r, message).await;
        let expected = json!({"file_name": "a.pdf", "file_length": 9});
        assert_eq!(actual["media_info"], expected);

        let mut sticker = pm::StickerMessage::default();
        sticker.width = Some(512);
        sticker.is_animated = Some(true);
        sticker.height = Some(0);
        let message = field(|m, v| m.sticker_message = MessageField::some(v), sticker);
        let actual = payload(&r, message).await;
        let expected = json!({"width": 512, "is_animated": true});
        assert_eq!(actual["media_info"], expected);
    }

    #[tokio::test]
    async fn interactive_media_lists_every_header() {
        use pm::interactive_message as im;
        let with_header = |media: im::header::Media| {
            let mut header = im::Header::default();
            header.media = Some(media);
            let mut message = pm::InteractiveMessage::default();
            message.header = MessageField::some(header);
            message
        };
        let mut carousel = im::CarouselMessage::default();
        carousel.cards = vec![
            with_header(im::header::Media::ImageMessage(Box::default())),
            // Not downloadable.
            with_header(im::header::Media::LocationMessage(Box::default())),
            with_header(im::header::Media::VideoMessage(Box::default())),
        ];
        let mut root = with_header(im::header::Media::DocumentMessage(Box::default()));
        root.interactive_message =
            Some(im::InteractiveMessage::CarouselMessage(Box::new(carousel)));
        let message = field(|m, v| m.interactive_message = MessageField::some(v), root);
        let actual = payload(&saving("statics/media/x"), message.clone()).await;
        assert_eq!(
            actual["interactive_media"],
            json!(vec!["statics/media/x"; 3])
        );
        let actual = payload(&FakeResolver::new(&[]), message).await;
        assert!(actual.get("interactive_media").is_none());
    }
}

#[tokio::test]
async fn chat_archive_matches_doc() {
    let marker = "## Chat Archive Events\n";
    let start = DOC.find(marker).expect("Chat Archive Events heading");
    let rest = &DOC[start..];
    let open = rest.find("```json\n").expect("json block") + "```json\n".len();
    let close = rest[open..].find("```").expect("block end") + open;
    let expected: Value = serde_json::from_str(&rest[open..close]).expect("valid json");

    let ts = chrono::DateTime::parse_from_rfc3339("2026-11-30T21:40:12.345Z")
        .unwrap()
        .timestamp_millis();
    let chat: Jid = "628987654321@s.whatsapp.net".parse().unwrap();
    let mut env = chat_archive_envelope(&FakeResolver::new(&[]), &chat, true, false, "", ts).await;
    stamp_v10(
        &mut env,
        "my-device",
        Some("628123456789@s.whatsapp.net"),
        0,
    );
    assert_eq!(Value::Object(env), expected);

    // LID chat resolves chat_id to PN while preserving chat_lid.
    let lid: Jid = "123456789@lid".parse().unwrap();
    let mut lid_env = chat_archive_envelope(
        &FakeResolver::new(&[("123456789", "628987654321")]),
        &lid,
        false,
        false,
        "",
        ts,
    )
    .await;
    stamp_v10(
        &mut lid_env,
        "my-device",
        Some("628123456789@s.whatsapp.net"),
        0,
    );
    assert_eq!(lid_env["payload"]["chat_id"], "628987654321@s.whatsapp.net");
    assert_eq!(lid_env["payload"]["chat_lid"], "123456789@lid");
    assert_eq!(lid_env["payload"]["archived"], false);
}

#[test]
fn device_qr_matches_doc() {
    let expected = doc_example("Device QR");
    let now = chrono::DateTime::parse_from_rfc3339("2026-12-25T09:00:00Z")
        .unwrap()
        .timestamp();
    let payload = qr_payload(
        "code",
        1798185600007,
        Some("https://wa.me/settings/linked_devices#2@AbCdEf..."),
        Some(60),
        now,
    );
    let actual = Value::Object(device_envelope(DEVICE_QR, "org_2", None, payload, now));
    assert_eq!(actual, expected);

    // Non-code statuses omit qr_code and expiry fields.
    let ended = qr_payload("timeout", 1798185600008, None, None, now);
    assert_eq!(
        ended,
        json!({ "status": "timeout", "sequence": 1798185600008i64 })
    );
    assert!(next_device_sequence() < next_device_sequence());
}

#[tokio::test]
async fn group_status_matches_doc() {
    let inner = msgx::conversation("Today's highlight");
    let wrapped = msgx::wrap_group_status(inner);
    assert!(msgx::is_group_status(&wrapped));
    assert_eq!(
        msgx::context_metadata(&wrapped),
        r#"{"is_group_status":true}"#
    );

    let m = IncomingMessage {
        id: "3EB0C127D7BACC83D6C3".into(),
        chat: jid("120363402106123456@g.us"),
        sender: jid("628123456789@s.whatsapp.net"),
        push_name: "John Doe".into(),
        timestamp: secs("2027-01-01T11:40:00Z"),
        message: std::sync::Arc::new(wrapped),
        ..incoming(
            "x",
            "1@s.whatsapp.net",
            "1@s.whatsapp.net",
            "",
            "2027-01-01T11:40:00Z",
            proto::Message::default(),
        )
    };
    let actual = message_envelope(&FakeResolver::new(&[]), &m, "628987654321@s.whatsapp.net").await;
    assert_matches_doc(&actual, &doc_example("Group Status"));

    // WHATSAPP_IGNORE_STATUS_MEDIA=true skips downloading media on group status.
    let mut r = saving("statics/media/nope.jpg");
    r.ignore_status_media = true;
    let status_img = msgx::wrap_group_status(image(Some("hi")));
    let m_img = IncomingMessage {
        message: std::sync::Arc::new(status_img),
        ..m
    };
    let (_, payload) = message_payload(&r, &m_img).await;
    assert_eq!(payload["is_group_status"], true);
    assert!(payload["image"].is_object());
}

#[tokio::test]
async fn linked_messages_match_doc() {
    let mut vid = proto::message::VideoMessage::default();
    vid.url = Some("https://mmg.whatsapp.net/...".into());
    let inner = field(|m, v| m.video_message = MessageField::some(v), vid);

    let mut parent_key = proto::MessageKey::default();
    parent_key.id = Some("3EB0A9B8C7D6E5F4A3B2".into());
    let mut assoc = proto::MessageAssociation::default();
    assoc.association_type = Some(proto::message_association::AssociationType::MotionPhoto);
    assoc.parent_message_key = MessageField::some(parent_key);
    let mut mci = proto::MessageContextInfo::default();
    mci.message_association = MessageField::some(assoc);

    let mut fpm = proto::message::FutureProofMessage::default();
    fpm.message = MessageField::some(inner);
    let mut msg = proto::Message::default();
    msg.associated_child_message = MessageField::some(fpm);
    msg.message_context_info = MessageField::some(mci);

    assert_eq!(
        serde_json::from_str::<Value>(&msgx::context_metadata(&msg)).unwrap(),
        json!({"association": {"type": "motion_photo", "parent_id": "3EB0A9B8C7D6E5F4A3B2"}})
    );
    // `payload.raw.message` preserves the `associatedChildMessage` envelope.
    let raw = crate::wa::raw::message_json(&msg).unwrap();
    assert!(raw.get("associatedChildMessage").is_some());

    let m = IncomingMessage {
        id: "3EB0D4C3B2A1F0E9D8C7".into(),
        chat: jid("120363012345678901@g.us"),
        sender: jid("628123456789@s.whatsapp.net"),
        push_name: "John Doe".into(),
        timestamp: secs("2023-10-15T11:42:02Z"),
        message: std::sync::Arc::new(msg),
        ..incoming(
            "x",
            "1@s.whatsapp.net",
            "1@s.whatsapp.net",
            "",
            "2023-10-15T11:42:02Z",
            proto::Message::default(),
        )
    };
    let actual = message_envelope(
        &saving("statics/media/1752405122-video.mp4"),
        &m,
        "628987654321@s.whatsapp.net",
    )
    .await;
    assert_matches_doc(&actual, &doc_example("Linked Messages"));
}
