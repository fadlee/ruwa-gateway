//! Labels in WAHA shapes (`Label`, `LabelChatAssociation`), after GOWS
//! `labels.gows.ts` and `labels.dto.ts`. Labels live in the SDK's app-state
//! label projection (`client.labels()`).

use serde_json::{Value, json};

use super::ids;
use crate::wa::sdk::{
    protobuf::Enumeration,
    wacore::types::{
        events::{LabelAssociationUpdate, LabelEditUpdate},
        labels::ChatLabel,
    },
};

/// WhatsApp's label palette (`labels.dto.ts` `Colors`): `color` indexes it.
pub const COLORS: [&str; 20] = [
    "#ff9485", "#64c4ff", "#ffd429", "#dfaef0", "#99b6c1", "#55ccb3", "#ff9dff", "#d3a91d",
    "#6d7cce", "#d7e752", "#00d0e2", "#ffc5c7", "#93ceac", "#f74848", "#00a0f2", "#83e422",
    "#ffaf04", "#b5ebff", "#9ba6ff", "#9368cf",
];

/// `LabelListType.CUSTOM`.
pub const LIST_CUSTOM: i32 = 5;

/// `Label.toHex`: out-of-palette colors are black.
pub fn to_hex(color: Option<i32>) -> Option<&'static str> {
    let color = color?;
    Some(
        usize::try_from(color)
            .ok()
            .and_then(|i| COLORS.get(i).copied())
            .unwrap_or("#000000"),
    )
}

/// `Label` from its parts.
pub fn label(
    id: &str,
    name: Option<&str>,
    color: Option<i32>,
    list_type: Option<i32>,
    is_active: Option<bool>,
) -> Value {
    json!({
        "id": id,
        "name": name,
        "color": color,
        "colorHex": to_hex(color),
        "type": list_type,
        "isActive": is_active,
    })
}

/// `Label` for a stored label (GOWS `toLabel`).
pub fn label_json(l: &ChatLabel) -> Value {
    label(&l.id, Some(&l.name), l.color, l.list_type, l.is_active)
}

/// Sorted like WAHA: by the numeric id (`parseInt`), non-numeric last.
pub fn sort(labels: &mut [Value]) {
    labels.sort_by_key(|l| {
        l["id"]
            .as_str()
            .and_then(|id| id.parse::<i64>().ok())
            .unwrap_or(i64::MAX)
    });
}

/// `findLabelByName`: trimmed, case-insensitive, any list type.
pub fn find_by_name<'a>(labels: &'a [ChatLabel], name: &str) -> Option<&'a ChatLabel> {
    let wanted = name.trim().to_lowercase();
    labels
        .iter()
        .find(|l| l.name.trim().to_lowercase() == wanted)
}

/// A user label counted against WAHA's limit of 20 (`type` none/0/CUSTOM).
pub fn is_user_label(l: &ChatLabel) -> bool {
    matches!(l.list_type, None | Some(0) | Some(LIST_CUSTOM))
}

/// GOWS `createLabel`: highest numeric id + 1, starting at 1.
pub fn next_id(labels: &[ChatLabel]) -> String {
    let highest = labels
        .iter()
        .filter_map(|l| l.id.parse::<i64>().ok())
        .max()
        .unwrap_or(0);
    (highest + 1).to_string()
}

/// `LabelEdit` → `label.upsert` or `label.deleted` (GOWS `eventToLabelDTO`);
/// `None` during a full sync, as GOWS `exclude(isFromFullSync)`.
pub fn edit_event(update: &LabelEditUpdate) -> Option<(&'static str, Value)> {
    if update.sync_origin.is_full_sync() {
        return None;
    }
    let a = &update.action;
    let event = if a.deleted == Some(true) {
        "label.deleted"
    } else {
        "label.upsert"
    };
    Some((
        event,
        label(
            &update.label_id,
            a.name.as_deref(),
            a.color,
            a.r#type.map(|t| t.to_i32()),
            a.is_active,
        ),
    ))
}

/// `LabelAssociationChat` → `label.chat.added` / `label.chat.deleted`
/// (GOWS `eventToLabelChatAssociationDTO`: `label` is always `null`).
pub fn association_event(update: &LabelAssociationUpdate) -> Option<(&'static str, Value)> {
    if update.sync_origin.is_full_sync() {
        return None;
    }
    let event = if update.action.labeled == Some(true) {
        "label.chat.added"
    } else {
        "label.chat.deleted"
    };
    Some((
        event,
        json!({
            "labelId": update.label_id,
            "label": Value::Null,
            "chatId": ids::to_cus(&update.chat_jid.to_string()),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_ids() {
        assert_eq!(to_hex(Some(0)), Some("#ff9485"));
        assert_eq!(to_hex(Some(19)), Some("#9368cf"));
        assert_eq!(to_hex(Some(25)), Some("#000000"));
        assert_eq!(to_hex(None), None);
        let labels = vec![ChatLabel::custom("2", "A"), ChatLabel::custom("x", "B")];
        assert_eq!(next_id(&labels), "3");
        assert_eq!(next_id(&[]), "1");
        assert_eq!(find_by_name(&labels, "  a ").unwrap().id, "2");
        let mut values = vec![json!({"id": "10"}), json!({"id": "x"}), json!({"id": "2"})];
        sort(&mut values);
        assert_eq!(
            values,
            vec![json!({"id": "2"}), json!({"id": "10"}), json!({"id": "x"})]
        );
    }
}
