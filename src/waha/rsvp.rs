//! Event messages (`📅 Events`) and their responses: every event a session
//! sees is kept with its secret (in the poll store, with no options), so
//! encrypted RSVPs can be opened into `event.response`
//! (`event.response.failed` when they cannot), as GOWS does.

use serde_json::{Value, json};

use super::{
    events::{Me, OurKey},
    message::{self, Source},
    session::{Session, Waha},
};
use crate::{
    events::IncomingMessage,
    storage::waha_session::WahaPoll,
    wa::{
        Jid, message as msgx, proto,
        sdk::{protobuf::Enumeration, wacore::event::decrypt_event_response_with_secret},
    },
};

/// The secret of an event creation message.
pub fn creation(message: &proto::Message) -> Option<Vec<u8>> {
    let base = msgx::unwrap(message);
    base.event_message.as_option()?;
    [message, base]
        .into_iter()
        .find_map(|m| {
            m.message_context_info
                .as_option()
                .and_then(|i| i.message_secret.clone())
        })
        .filter(|s| !s.is_empty())
}

/// Keep an event creation message for later responses.
pub async fn remember(waha: &Waha, session: &Session, m: &IncomingMessage) {
    let Some(secret) = creation(&m.message) else {
        return;
    };
    let creator = if m.is_from_me {
        session
            .device
            .client()
            .and_then(|c| c.pn())
            .map(|j| j.to_non_ad().to_string())
            .unwrap_or_else(|| m.sender.to_non_ad().to_string())
    } else {
        m.sender.to_non_ad().to_string()
    };
    let event = WahaPoll {
        device_id: session.name.clone(),
        message_id: m.id.clone(),
        chat_jid: m.chat.to_non_ad().to_string(),
        creator_jid: creator,
        from_me: m.is_from_me,
        secret,
        options: "[]".into(),
        created_at: m.timestamp,
    };
    if let Err(error) = waha.store.save_poll(event).await {
        tracing::warn!(session = %session.name, %error, "failed to keep event");
    }
}

/// `ParseEventResponseType`.
pub fn response_name(response: i32) -> &'static str {
    match response {
        1 => "GOING",
        2 => "NOT_GOING",
        3 => "MAYBE",
        _ => "UNKNOWN",
    }
}

/// `EventResponse`.
pub fn response_json(r: &proto::message::EventResponseMessage) -> Value {
    json!({
        "response": response_name(r.response.map_or(0, |v| v.to_i32())),
        "timestampMs": r.timestamp_ms,
        "extraGuestCount": r.extra_guest_count.unwrap_or(0),
    })
}

/// `EventResponsePayload` (GOWS `toEventResponsePayload`): the response
/// message as a `WAMessage` plus the event's key and the opened response.
pub fn response_payload(
    m: &IncomingMessage,
    source: Source,
    event: &OurKey,
    me: &Me,
    response: Option<&proto::message::EventResponseMessage>,
) -> Value {
    let mut payload = message::wa_message(m, source);
    payload.insert("eventCreationKey".into(), event.destination(me));
    payload.insert(
        "eventResponse".into(),
        response.map_or(Value::Null, response_json),
    );
    Value::Object(payload)
}

/// Whether the message is an (encrypted) event response.
pub fn is_response(message: &proto::Message) -> bool {
    msgx::unwrap(message)
        .enc_event_response_message
        .as_option()
        .is_some()
}

/// An incoming response → `event.response` or `event.response.failed`.
pub async fn on_response(
    waha: &Waha,
    session: &Session,
    m: &IncomingMessage,
    source: Source,
    me: &Me,
) {
    let base = msgx::unwrap(&m.message);
    let Some(enc) = base.enc_event_response_message.as_option() else {
        return;
    };
    let Some(key) = enc.event_creation_message_key.as_option() else {
        return;
    };
    let event_key = OurKey::new(key, me, &m.chat.to_string());
    let response = open(waha, session, m, enc, &event_key).await;
    let name = if response.is_some() {
        "event.response"
    } else {
        "event.response.failed"
    };
    waha.emit(
        session,
        name,
        response_payload(m, source, &event_key, me, response.as_ref()),
    );
}

/// The non-AD JID and its LID/PN counterpart, when known.
async fn forms(session: &Session, jid: &Jid) -> Vec<String> {
    let jid = jid.to_non_ad();
    let mut out = vec![jid.to_string()];
    if let Some(client) = session.device.client()
        && let Ok(Some(entry)) = client.get_lid_pn_entry(&jid).await
    {
        let other = if jid.is_lid() {
            Jid::pn(&*entry.phone_number)
        } else {
            Jid::lid(&*entry.lid)
        };
        let other = other.to_string();
        if !out.contains(&other) {
            out.push(other);
        }
    }
    out
}

async fn open(
    waha: &Waha,
    session: &Session,
    m: &IncomingMessage,
    enc: &proto::message::EncEventResponseMessage,
    event_key: &OurKey,
) -> Option<proto::message::EventResponseMessage> {
    let stored = waha.store.poll(&session.name, &event_key.id).await.ok()??;
    let creator: Jid = stored.creator_jid.parse().ok()?;
    // The creator and responder JIDs key the decryption; either side may
    // have used the PN or the LID form, so try each pair.
    let creators = forms(session, &creator).await;
    let responders = forms(session, &m.sender).await;
    open_stored(&stored, enc, &creators, &responders)
}

/// Decrypt an RSVP with a kept event, trying every creator × responder form.
pub fn open_stored(
    stored: &WahaPoll,
    enc: &proto::message::EncEventResponseMessage,
    creators: &[String],
    responders: &[String],
) -> Option<proto::message::EventResponseMessage> {
    let payload = enc.enc_payload.as_deref()?;
    let iv = enc.enc_iv.as_deref()?;
    for c in creators {
        for r in responders {
            if let Ok(response) = decrypt_event_response_with_secret(
                payload,
                iv,
                &stored.secret,
                &stored.message_id,
                c,
                r,
            ) {
                return Some(response);
            }
        }
    }
    None
}

/// The `EventMessage` for `POST /api/{session}/events` (GOWS `sendEvent`:
/// a location carries only its name) with a fresh message secret.
/// `isCanceled` must be set: WhatsApp mobile silently drops an event without
/// it (delivered, never shown).
pub fn build(event: &EventInput, context: proto::ContextInfo) -> proto::Message {
    let mut e = proto::message::EventMessage::default();
    e.is_canceled = Some(false);
    e.name = Some(event.name.clone());
    e.description = event.description.clone();
    e.start_time = Some(event.start_time);
    e.end_time = event.end_time;
    e.extra_guests_allowed = event.extra_guests_allowed;
    if let Some(name) = &event.location {
        let mut location = proto::message::LocationMessage::default();
        location.name = Some(name.clone());
        location.degrees_latitude = Some(0.0);
        location.degrees_longitude = Some(0.0);
        e.location = crate::wa::sdk::protobuf::MessageField::some(location);
    }
    if context != proto::ContextInfo::default() {
        e.context_info = crate::wa::sdk::protobuf::MessageField::some(context);
    }
    let mut secret = uuid::Uuid::new_v4().as_bytes().to_vec();
    secret.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    let mut info = proto::MessageContextInfo::default();
    info.message_secret = Some(secret);
    let mut message = proto::Message::default();
    message.event_message = crate::wa::sdk::protobuf::MessageField::some(e);
    message.message_context_info = crate::wa::sdk::protobuf::MessageField::some(info);
    message
}

/// A validated `EventMessage` body.
#[derive(Debug, Clone, PartialEq)]
pub struct EventInput {
    pub name: String,
    pub description: Option<String>,
    pub start_time: i64,
    pub end_time: Option<i64>,
    pub location: Option<String>,
    pub extra_guests_allowed: Option<bool>,
}

/// class-validator over `EventMessageRequest.event`: error messages, or the
/// event.
pub fn parse_event(event: Option<&Value>) -> Result<EventInput, Vec<String>> {
    let mut errors = Vec::new();
    let Some(event) = event.filter(|e| !e.is_null()) else {
        return Err(vec!["event should not be empty".into()]);
    };
    let Some(event) = event.as_object() else {
        return Err(vec![
            "nested property event must be either object or array".into(),
        ]);
    };
    let string = |key: &str, errors: &mut Vec<String>, required: bool| match event.get(key) {
        None | Some(Value::Null) if !required => None,
        Some(Value::String(s)) if !(required && s.is_empty()) => Some(s.clone()),
        Some(Value::String(_)) => {
            errors.push(format!("event.{key} should not be empty"));
            None
        }
        None | Some(Value::Null) => {
            errors.push(format!("event.{key} should not be empty"));
            errors.push(format!("event.{key} must be a string"));
            None
        }
        Some(_) => {
            errors.push(format!("event.{key} must be a string"));
            None
        }
    };
    let number = |key: &str, errors: &mut Vec<String>, required: bool| match event.get(key) {
        None | Some(Value::Null) if !required => None,
        Some(Value::Number(n)) => n.as_f64().map(|f| f as i64),
        None | Some(Value::Null) => {
            errors.push(format!("event.{key} should not be empty"));
            errors.push(format!(
                "event.{key} must be a number conforming to the specified constraints"
            ));
            None
        }
        Some(_) => {
            errors.push(format!(
                "event.{key} must be a number conforming to the specified constraints"
            ));
            None
        }
    };
    let name = string("name", &mut errors, true);
    let description = string("description", &mut errors, false);
    let start_time = number("startTime", &mut errors, true);
    let end_time = number("endTime", &mut errors, false);
    let location = match event.get("location") {
        None | Some(Value::Null) => None,
        Some(Value::Object(l)) => match l.get("name") {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::String(_)) => {
                errors.push("event.location.name should not be empty".into());
                None
            }
            _ => {
                errors.push("event.location.name should not be empty".into());
                errors.push("event.location.name must be a string".into());
                None
            }
        },
        Some(_) => {
            errors.push("event.nested property location must be either object or array".into());
            None
        }
    };
    let extra_guests_allowed = match event.get("extraGuestsAllowed") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => {
            errors.push("event.extraGuestsAllowed must be a boolean value".into());
            None
        }
    };
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(EventInput {
        name: name.unwrap_or_default(),
        description,
        start_time: start_time.unwrap_or_default(),
        end_time,
        location,
        extra_guests_allowed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_validation_and_build() {
        assert_eq!(
            parse_event(None).unwrap_err(),
            vec!["event should not be empty".to_owned()]
        );
        let errors = parse_event(Some(&json!({"name": "", "location": {}}))).unwrap_err();
        assert_eq!(
            errors,
            vec![
                "event.name should not be empty",
                "event.startTime should not be empty",
                "event.startTime must be a number conforming to the specified constraints",
                "event.location.name should not be empty",
                "event.location.name must be a string",
            ]
        );
        let input = parse_event(Some(&json!({
            "name": "Launch",
            "startTime": 2063137000,
            "location": {"name": "Studio"},
            "extraGuestsAllowed": true,
        })))
        .unwrap();
        let message = build(&input, proto::ContextInfo::default());
        let e = message.event_message.as_option().unwrap();
        assert_eq!(e.name.as_deref(), Some("Launch"));
        assert_eq!(e.is_canceled, Some(false));
        assert_eq!(e.start_time, Some(2063137000));
        assert_eq!(
            e.location.as_option().unwrap().name.as_deref(),
            Some("Studio")
        );
        assert_eq!(creation(&message).map(|s| s.len()), Some(32));
        assert_eq!(response_name(2), "NOT_GOING");
        assert_eq!(response_name(9), "UNKNOWN");
    }
}
