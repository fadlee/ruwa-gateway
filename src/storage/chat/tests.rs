use super::*;

const DEV: &str = "628111@s.whatsapp.net";
const CHAT: &str = "628222@s.whatsapp.net";

fn store() -> ChatStore {
    ChatStore::new(Db::open(":memory:").unwrap())
}

fn msg(id: &str, ts: i64, content: &str) -> Message {
    Message {
        id: id.into(),
        chat_jid: CHAT.into(),
        device_id: DEV.into(),
        sender: CHAT.into(),
        content: content.into(),
        timestamp: ts,
        ..Default::default()
    }
}

fn chat(jid: &str, name: &str, last: i64) -> Chat {
    Chat {
        jid: jid.into(),
        device_id: DEV.into(),
        name: name.into(),
        last_message_time: last,
        ..Default::default()
    }
}

#[tokio::test]
async fn all_contacts_sorted_and_device_scoped() {
    let s = store();
    let saved = |first: &str, full: &str| ContactName::Saved {
        first: first.into(),
        full: full.into(),
    };
    s.set_contact_name(DEV, "b@s.whatsapp.net", saved("B", "Bee"))
        .await
        .unwrap();
    s.set_contact_name(DEV, "a@s.whatsapp.net", ContactName::Push("Ay".into()))
        .await
        .unwrap();
    s.set_contact_name("other", "c@s.whatsapp.net", ContactName::Push("Cee".into()))
        .await
        .unwrap();
    let all = s.all_contacts(DEV).await.unwrap();
    let jids: Vec<_> = all.iter().map(|c| c.jid.as_str()).collect();
    assert_eq!(jids, ["a@s.whatsapp.net", "b@s.whatsapp.net"]);
    assert_eq!(all[1].full_name, "Bee");
}

#[tokio::test]
async fn group_chats_and_guarded_rename() {
    let s = store();
    s.store_chat(chat("1@g.us", "Group 1", 20)).await.unwrap();
    s.store_chat(chat("2@g.us", "Team", 10)).await.unwrap();
    s.store_chat(chat("a@s.whatsapp.net", "Alice", 30))
        .await
        .unwrap();
    let groups = s.group_chats(DEV).await.unwrap();
    assert_eq!(
        groups,
        vec![
            ("1@g.us".to_owned(), "Group 1".to_owned()),
            ("2@g.us".to_owned(), "Team".to_owned())
        ]
    );
    assert!(
        s.rename_chat_if(DEV, "1@g.us", "Group 1", "Family")
            .await
            .unwrap()
    );
    // The name moved on: a stale expectation must not overwrite it.
    assert!(
        !s.rename_chat_if(DEV, "1@g.us", "Group 1", "Other")
            .await
            .unwrap()
    );
    assert_eq!(
        s.get_chat(DEV, "1@g.us").await.unwrap().unwrap().name,
        "Family"
    );
    // A server-announced subject always wins, but never creates a chat.
    assert!(s.rename_chat(DEV, "1@g.us", "Renamed").await.unwrap());
    assert!(!s.rename_chat(DEV, "9@g.us", "Ghost").await.unwrap());
    assert_eq!(
        s.get_chat(DEV, "1@g.us").await.unwrap().unwrap().name,
        "Renamed"
    );
    assert!(s.get_chat(DEV, "9@g.us").await.unwrap().is_none());
}

#[tokio::test]
async fn chats_upsert_filter_and_order() {
    let s = store();
    s.store_chat(chat("a@s.whatsapp.net", "Alice", 10))
        .await
        .unwrap();
    s.store_chat(chat("b@s.whatsapp.net", "Bob_x", 20))
        .await
        .unwrap();
    let mut other = chat("c@s.whatsapp.net", "Carol", 30);
    other.device_id = "other".into();
    s.store_chat(other).await.unwrap();

    let mut renamed = chat("a@s.whatsapp.net", "Alicia", 15);
    renamed.archived = true;
    s.store_chat(renamed).await.unwrap();

    let all = s
        .list_chats(ChatFilter {
            device_id: DEV.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert_eq!(
        all.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["Bob_x", "Alicia"]
    );

    let f = |search: &str, archived| ChatFilter {
        device_id: DEV.into(),
        search_name: search.into(),
        archived,
        ..Default::default()
    };
    assert_eq!(s.count_chats(f("lic", None)).await.unwrap(), 1);
    // `_` is literal, not a wildcard.
    assert_eq!(s.count_chats(f("b_", None)).await.unwrap(), 1);
    assert_eq!(s.count_chats(f("o_x", None)).await.unwrap(), 0);
    assert_eq!(s.count_chats(f("", Some(true))).await.unwrap(), 1);
    assert_eq!(s.count_chats(f("", Some(false))).await.unwrap(), 1);
}

#[tokio::test]
async fn message_replay_keeps_reply_context() {
    let s = store();
    let mut m = msg("1", 100, "hi");
    m.context_metadata = r#"{"replied_to_id":"0"}"#.into();
    s.store_message(m).await.unwrap();
    s.store_message(msg("1", 100, "hi again")).await.unwrap();
    let got = s.get_message(DEV, "1").await.unwrap().unwrap();
    assert_eq!(got.content, "hi again");
    assert_eq!(got.context_metadata, r#"{"replied_to_id":"0"}"#);
    // Empty rows are skipped.
    s.store_message(msg("2", 100, "")).await.unwrap();
    assert!(s.get_message(DEV, "2").await.unwrap().is_none());
    // Other devices cannot see it.
    assert!(s.get_message("other", "1").await.unwrap().is_none());
}

#[tokio::test]
async fn list_messages_newest_first_with_reactions() {
    let s = store();
    s.store_messages(vec![
        msg("1", 100, "a"),
        msg("2", 200, "b"),
        msg("3", 300, "c"),
    ])
    .await
    .unwrap();
    let mut media = msg("4", 400, "");
    media.media_type = "image".into();
    s.store_message(media).await.unwrap();
    let reaction = |reactor: &str, emoji: &str, ts| Reaction {
        message_id: "2".into(),
        chat_jid: CHAT.into(),
        device_id: DEV.into(),
        reactor_jid: reactor.into(),
        emoji: emoji.into(),
        reaction_timestamp: ts,
        ..Default::default()
    };
    s.store_reaction(reaction("x", "👍", 5)).await.unwrap();
    s.store_reaction(reaction("y", "❤️", 3)).await.unwrap();
    s.store_reaction(reaction("x", "😂", 6)).await.unwrap();

    let filter = MessageFilter {
        device_id: DEV.into(),
        chat_jid: CHAT.into(),
        limit: 2,
        offset: 1,
        ..Default::default()
    };
    let page = s.list_messages(filter.clone()).await.unwrap();
    assert_eq!(
        page.iter()
            .map(|m| m.message.id.as_str())
            .collect::<Vec<_>>(),
        ["3", "2"]
    );
    let emojis: Vec<_> = page[1].reactions.iter().map(|r| r.emoji.as_str()).collect();
    assert_eq!(emojis, ["❤️", "😂"]);
    assert_eq!(s.count_messages(filter.clone()).await.unwrap(), 4);

    let media_only = MessageFilter {
        media_only: true,
        limit: 0,
        offset: 0,
        ..filter.clone()
    };
    assert_eq!(s.list_messages(media_only).await.unwrap().len(), 1);
    let ranged = MessageFilter {
        start_time: Some(150),
        end_time: Some(300),
        limit: 0,
        offset: 0,
        ..filter
    };
    assert_eq!(s.count_messages(ranged).await.unwrap(), 2);

    // Empty emoji removes the reaction.
    s.store_reaction(reaction("y", "", 7)).await.unwrap();
    let found = s.search_messages(DEV, CHAT, "B", 10).await.unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].reactions.len(), 1);
    assert!(
        s.search_messages(DEV, CHAT, "  ", 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        s.search_messages(DEV, CHAT, "%", 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn edits_are_authorized_and_survive_sent_replay() {
    let s = store();
    s.store_message(msg("1", 100, "old")).await.unwrap();
    let edit = |event: &str, text: &str| MessageEdit {
        original_message_id: "1".into(),
        edit_event_id: event.into(),
        chat_jid: CHAT.into(),
        device_id: DEV.into(),
        editor: CHAT.into(),
        new_content: text.into(),
        edited_at: 200,
        ..Default::default()
    };
    let out = s
        .apply_edit(edit("e1", "nope"), String::new(), None, |_| false)
        .await
        .unwrap();
    assert_eq!(out, EditOutcome::Rejected);
    let out = s
        .apply_edit(edit("e1", "new"), String::new(), None, |m| m.sender == CHAT)
        .await
        .unwrap();
    assert_eq!(out, EditOutcome::Applied);
    let hist = s.message_edits(DEV, "1").await.unwrap();
    assert_eq!(hist.len(), 1);
    assert_eq!(hist[0].previous_content, "old");

    // A late "sent" write does not roll the edit back.
    s.store_sent_message(msg("1", 100, "old")).await.unwrap();
    assert_eq!(
        s.get_message(DEV, "1").await.unwrap().unwrap().content,
        "new"
    );

    // Unknown original: no stub → rejected; stub → created.
    let mut e = edit("e2", "x");
    e.original_message_id = "9".into();
    assert_eq!(
        s.apply_edit(e.clone(), String::new(), None, |_| true)
            .await
            .unwrap(),
        EditOutcome::Rejected
    );
    let stub = msg("9", 100, "x");
    assert_eq!(
        s.apply_edit(e, String::new(), Some(stub), |_| true)
            .await
            .unwrap(),
        EditOutcome::Applied
    );
    assert!(s.get_message(DEV, "9").await.unwrap().is_some());
}

#[tokio::test]
async fn contact_names_merge() {
    let s = store();
    let j = "628222@s.whatsapp.net";
    s.set_contact_name(DEV, j, ContactName::Push("Bobby".into()))
        .await
        .unwrap();
    s.set_contact_name(
        DEV,
        j,
        ContactName::Saved {
            first: "Bob".into(),
            full: "Bob Smith".into(),
        },
    )
    .await
    .unwrap();
    s.set_contact_name(DEV, j, ContactName::Business("Bob Co".into()))
        .await
        .unwrap();
    let got = s.contacts(DEV, vec![j.into(), "x".into()]).await.unwrap();
    assert_eq!(got.len(), 1);
    let c = &got[j];
    assert_eq!(
        (
            c.full_name.as_str(),
            c.push_name.as_str(),
            c.business_name.as_str()
        ),
        ("Bob Smith", "Bobby", "Bob Co")
    );
    s.store_messages(vec![msg("b", 200, "b"), msg("a", 100, "a")])
        .await
        .unwrap();
    assert_eq!(s.oldest_message(DEV, CHAT).await.unwrap().unwrap().id, "a");
    assert!(s.oldest_message(DEV, "none").await.unwrap().is_none());
}

#[tokio::test]
async fn deletes_cascade() {
    let s = store();
    s.store_chat(chat(CHAT, "Bob", 100)).await.unwrap();
    s.store_message(msg("1", 100, "a")).await.unwrap();
    s.store_message(msg("2", 100, "b")).await.unwrap();
    s.store_reaction(Reaction {
        message_id: "1".into(),
        chat_jid: CHAT.into(),
        device_id: DEV.into(),
        reactor_jid: "x".into(),
        emoji: "👍".into(),
        ..Default::default()
    })
    .await
    .unwrap();
    s.delete_message(DEV, CHAT, "1").await.unwrap();
    assert!(s.get_message(DEV, "1").await.unwrap().is_none());
    s.store_message(msg("1", 100, "a")).await.unwrap();
    let listed = s
        .list_messages(MessageFilter {
            device_id: DEV.into(),
            chat_jid: CHAT.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    assert!(listed.iter().all(|m| m.reactions.is_empty()));

    s.delete_chat(DEV, CHAT).await.unwrap();
    assert!(s.get_chat(DEV, CHAT).await.unwrap().is_none());
    assert!(s.get_message(DEV, "2").await.unwrap().is_none());

    s.store_chat(chat(CHAT, "Bob", 100)).await.unwrap();
    s.store_message(msg("3", 100, "c")).await.unwrap();
    s.delete_device_data(DEV).await.unwrap();
    assert!(s.get_chat(DEV, CHAT).await.unwrap().is_none());
    assert!(s.get_message(DEV, "3").await.unwrap().is_none());
}

#[tokio::test]
async fn newest_message_spans_aliases_and_skips_calls() {
    const LID: &str = "999@lid";
    let s = store();
    s.store_message(msg("a", 100, "pn")).await.unwrap();
    let mut lid = msg("b", 200, "lid");
    lid.chat_jid = LID.into();
    s.store_message(lid).await.unwrap();
    let mut call = msg("c", 300, "");
    call.media_type = "call".into();
    s.store_message(call).await.unwrap();
    let both = vec![CHAT.to_owned(), LID.to_owned()];
    let newest = s.newest_message(DEV, both).await.unwrap().unwrap();
    assert_eq!((newest.id.as_str(), newest.timestamp), ("b", 200));
    let pn = s
        .newest_message(DEV, vec![CHAT.into()])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(pn.id, "a");
    assert!(
        s.newest_message(DEV, vec!["x".into()])
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn delete_chat_history_keeps_later_messages_and_calls() {
    // GOWA v10.5.0 `DeleteChatByDevice`.
    let s = store();
    s.store_chat(chat(CHAT, "Bob", 300)).await.unwrap();
    for (id, ts) in [("1", 100), ("2", 200), ("3", 300)] {
        s.store_message(msg(id, ts, "x")).await.unwrap();
    }
    let mut call = msg("call", 150, "");
    call.media_type = "call".into();
    s.store_message(call).await.unwrap();
    for id in ["1", "3"] {
        s.store_reaction(Reaction {
            message_id: id.into(),
            chat_jid: CHAT.into(),
            device_id: DEV.into(),
            reactor_jid: "x".into(),
            emoji: "👍".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    }
    let now = crate::device::now();
    // Deletion covered messages up to 200: "3" arrived after the anchor.
    s.delete_chat_history(DEV, vec![CHAT.into()], 200, now)
        .await
        .unwrap();
    for (id, kept) in [("1", false), ("2", false), ("3", true), ("call", true)] {
        assert_eq!(
            s.get_message(DEV, id).await.unwrap().is_some(),
            kept,
            "{id}"
        );
    }
    let listed = s
        .list_messages(MessageFilter {
            device_id: DEV.into(),
            chat_jid: CHAT.into(),
            ..Default::default()
        })
        .await
        .unwrap();
    let three = listed.iter().find(|m| m.message.id == "3").unwrap();
    assert_eq!(three.reactions.len(), 1);
    // A message is left, so the chat stays.
    assert!(s.get_chat(DEV, CHAT).await.unwrap().is_some());

    // Covering everything removes the chat; the call log row survives.
    s.delete_chat_history(DEV, vec![CHAT.into()], 300, now)
        .await
        .unwrap();
    assert!(s.get_message(DEV, "3").await.unwrap().is_none());
    assert!(s.get_message(DEV, "call").await.unwrap().is_some());
    assert!(s.get_chat(DEV, CHAT).await.unwrap().is_none());

    // Messages stored after the deletion started are kept.
    s.store_message(msg("4", 50, "late")).await.unwrap();
    s.delete_chat_history(DEV, vec![CHAT.into()], 300, now - 10)
        .await
        .unwrap();
    assert!(s.get_message(DEV, "4").await.unwrap().is_some());
    assert!(s.delete_chat_history(DEV, vec![], 1, 1).await.is_err());
}

#[tokio::test]
async fn poll_definitions_keep_newer_catalogue_and_known_secret() {
    let s = store();
    let def = |question: &str, updated_at: i64, secret: &[u8]| PollDefinition {
        device_id: DEV.into(),
        chat_jid: CHAT.into(),
        poll_message_id: "P1".into(),
        question: question.into(),
        options: vec![PollOption::new("Pizza"), PollOption::new("Sushi")],
        selectable_option_count: 1,
        version: "v3".into(),
        creator_jid: if secret.is_empty() {
            String::new()
        } else {
            CHAT.into()
        },
        secret: secret.to_vec(),
        created_at: 1,
        updated_at,
    };
    s.upsert_poll(def("Lunch?", 1000, &[7; 32])).await.unwrap();
    // An older replay without a secret changes nothing.
    s.upsert_poll(def("Old", 500, &[])).await.unwrap();
    let got = s.poll(DEV, CHAT, "P1").await.unwrap().unwrap();
    assert_eq!((got.question.as_str(), got.secret.len()), ("Lunch?", 32));
    assert_eq!(
        got.options[0].hash,
        "f12958816a49adfa2c6c8de8dd2144c163e92c5e375de964d533187c7d236c36"
    );
    // A newer edit replaces the catalogue but keeps the secret and creator.
    s.upsert_poll(def("Dinner?", 2000, &[])).await.unwrap();
    let got = s.poll_by_id(DEV, "P1").await.unwrap().unwrap();
    assert_eq!(got.question, "Dinner?");
    assert_eq!((got.secret.len(), got.creator_jid.as_str()), (32, CHAT));

    s.append_poll_option(DEV, CHAT, "P1", PollOption::new("Ramen"))
        .await
        .unwrap();
    s.append_poll_option(DEV, CHAT, "P1", PollOption::new("Ramen"))
        .await
        .unwrap();
    let got = s.poll(DEV, CHAT, "P1").await.unwrap().unwrap();
    assert_eq!(got.options.len(), 3);
    assert_eq!(
        got.options[2].hash,
        "8930b1916b28f31f1e9c067cecce8301a2653982e8696f5b78d30229c3e0e988"
    );
    assert!(
        s.append_poll_option(DEV, CHAT, "P2", PollOption::new("x"))
            .await
            .is_err()
    );

    // The same id under a second chat is ambiguous by id alone.
    let mut other = def("Lunch?", 1, &[]);
    other.chat_jid = "999@lid".into();
    s.upsert_poll(other).await.unwrap();
    assert!(s.poll_by_id(DEV, "P1").await.is_err());
    assert!(s.poll(DEV, "x", "P1").await.unwrap().is_none());
}

/// GOWA `testSendPacingStore`.
#[tokio::test]
async fn send_pacing_reads() {
    let s = store();
    const LID: &str = "111@lid";
    const DAY: i64 = 1_797_638_400;
    let hour = |h: i64| DAY + h * 3600;
    let user = |n: &str| format!("628{n}@s.whatsapp.net");
    let row = |id: &str, chat: &str, from_me: bool, at: i64| Message {
        chat_jid: chat.into(),
        is_from_me: from_me,
        ..msg(id, at, "hello")
    };
    let call = |m: Message| Message {
        media_type: "call".into(),
        ..m
    };
    // Untracked until pacing asks.
    assert_eq!(s.outgoing_revision(DEV), 0);
    for m in [
        // An older chat: its first message of the day lands on midnight.
        row("old", &user("000"), true, DAY - 1),
        row("reply", &user("000"), true, DAY),
        // Two messages in the first second are one conversation.
        row("new-1", &user("111"), true, hour(10)),
        call(row("call:0", &user("111"), false, hour(-1))),
        row("new-2", &user("111"), true, hour(10)),
        row("new-lid", LID, true, hour(12)),
        // The contact wrote first, or in the same second.
        row("incoming", &user("222"), false, hour(9)),
        row("answer", &user("222"), true, hour(9) + 60),
        row("tie-answer", &user("444"), true, hour(14)),
        row("tie-incoming", &user("444"), false, hour(14)),
        // Neither a direct chat nor a message.
        row("group", "120363000000000042@g.us", true, hour(11)),
        call(row("call:1", &user("333"), true, hour(13))),
        Message {
            device_id: "other".into(),
            ..row("new-1", &user("111"), true, hour(10))
        },
    ] {
        s.store_message(m).await.unwrap();
    }
    let revision = s.outgoing_revision(DEV);
    assert!(revision > 0);
    s.store_messages(vec![row("received", &user("111"), false, hour(20))])
        .await
        .unwrap();
    s.store_sent_message(row("api", "x@g.us", true, DAY - 5))
        .await
        .unwrap();
    assert_eq!(s.outgoing_revision(DEV), revision);
    s.store_messages(vec![row("phone", "x@g.us", true, DAY - 5)])
        .await
        .unwrap();
    assert!(s.outgoing_revision(DEV) > revision);

    for (since, sent, started) in [(DAY, 7, 2), (hour(10), 5, 2), (hour(24), 0, 0)] {
        assert_eq!(s.sent_ids_since(DEV, since).await.unwrap().len(), sent);
        let starts = s.chat_starts_since(DEV, since).await.unwrap();
        assert_eq!(starts.len(), started);
    }
    for (chat, alias, known) in [
        (user("999"), LID, true),
        (user("333"), "", false),
        (user("999"), "", false),
    ] {
        assert_eq!(
            s.has_chat_history(DEV, &chat, alias).await.unwrap(),
            known,
            "{chat} {alias}"
        );
    }
    let start = |chat: &str, alias: &str, at: i64| ChatStart {
        chat: chat.into(),
        alias: alias.into(),
        at,
    };
    let candidates = [
        start(&user("111"), "", hour(10)),
        start(LID, &user("222"), hour(9)),
        start("222@lid", &user("000"), DAY),
        start(&user("333"), "", hour(14)),
    ];
    assert_eq!(s.count_chat_starts(DEV, &candidates).await.unwrap(), 2);
    assert_eq!(s.count_chat_starts("other", &candidates).await.unwrap(), 4);
    assert_eq!(s.count_chat_starts(DEV, &[]).await.unwrap(), 0);
}

#[tokio::test]
async fn send_pacing_count_uses_its_index() {
    #[derive(QueryableByName)]
    struct Plan {
        #[diesel(sql_type = Text)]
        detail: String,
    }
    let plan = store()
        .db
        .run(|c| {
            diesel::sql_query(format!("EXPLAIN QUERY PLAN {}", pacing_ops::SENT_SINCE))
                .bind::<Text, _>("d")
                .bind::<BigInt, _>(0)
                .load::<Plan>(c)
        })
        .await
        .unwrap();
    assert!(
        plan[0].detail.contains("idx_messages_outgoing"),
        "{}",
        plan[0].detail
    );
}
