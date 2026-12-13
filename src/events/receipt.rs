//! Message receipt (`message.ack`) webhook envelopes.

use serde_json::{Map, Value, json};

use super::{MESSAGE_ACK, ReceiptView, Resolver, from_fields, rfc3339};

/// GOWA `shouldForwardReceipt`: every device of a contact acknowledges
/// delivery, so linked-device delivery receipts are dropped unless
/// `all_devices` (`WHATSAPP_WEBHOOK_ALL_DEVICE_RECEIPTS`).
pub fn should_forward_receipt(r: &ReceiptView, all_devices: bool) -> bool {
    if all_devices || r.sender.device == 0 {
        return true;
    }
    match r.receipt_type.as_str() {
        "read" | "played" => true,
        "read-self" => r.is_from_me,
        _ => false,
    }
}

fn receipt_description(receipt_type: &str) -> &'static str {
    match receipt_type {
        "delivered" => {
            "means the message was delivered to the device (but the user might not have noticed)."
        }
        "sender" => "sent by your other devices when a message you sent is delivered to them.",
        "retry" => "the message was delivered to the device, but decrypting the message failed.",
        "read" => "the user opened the chat and saw the message.",
        "read-self" => {
            "the current user read a message from a different device, and has read receipts disabled in privacy settings."
        }
        "played" => {
            "This is dispatched for both incoming and outgoing messages when played. If the current user opened the media,\n\tit means the media should be removed from all devices. If a recipient opened the media, it's just a notification\n\tfor the sender that the media was viewed."
        }
        "played-self" => {
            "probably means the current user opened a view-once media message from a different device,\n\tand has read receipts disabled in privacy settings."
        }
        _ => "unknown receipt type",
    }
}

/// Full `message.ack` envelope (GOWA `createReceiptPayload`). Unlike message
/// events it carries a top-level `timestamp`.
pub async fn receipt_envelope<R: Resolver>(
    r: &R,
    rc: &ReceiptView,
    device_id: &str,
) -> Map<String, Value> {
    let mut p = Map::new();
    if !rc.message_ids.is_empty() {
        p.insert("ids".into(), json!(rc.message_ids));
    }
    from_fields(r, &rc.chat, &rc.sender, &mut p).await;
    p.insert(
        "sender_display_name".into(),
        r.display_name(&rc.sender, false, "").await.into(),
    );
    let receipt_type = match rc.receipt_type.as_str() {
        "" | "delivery" => "delivered",
        other => other,
    };
    p.insert("receipt_type".into(), receipt_type.into());
    p.insert(
        "receipt_type_description".into(),
        receipt_description(receipt_type).into(),
    );

    let mut env = Map::new();
    env.insert("event".into(), MESSAGE_ACK.into());
    env.insert("timestamp".into(), rfc3339(rc.timestamp).into());
    if !device_id.is_empty() {
        env.insert("device_id".into(), device_id.into());
    }
    env.insert("payload".into(), Value::Object(p));
    env
}
