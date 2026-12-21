//! Labels (GOWA v10.6.0 `usecase/chat_label.go`). GOWA mirrors labels into
//! its own tables; here they come from the SDK's persisted app-state label
//! projection (`client.labels()`), as in WAHA mode, and writes go out as
//! app-state patches.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    usecase::send::{must_login, resolve_recipient},
    wa::{
        Jid,
        sdk::{
            ChatLabelChange, Client,
            protobuf::Enumeration,
            wacore::types::labels::{ChatLabel, ChatLabelsSyncState, ChatLabelsView},
        },
    },
};

/// Label types that hold chats; the others are WhatsApp's built-in lists.
const CHAT_LABEL_TYPES: [&str; 3] = ["NONE", "CUSTOM", "PREDEFINED"];

/// GOWA `domainChat.Label`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LabelInfo {
    pub id: String,
    pub name: String,
    pub color: i32,
    #[serde(rename = "type")]
    pub kind: String,
}

/// `LabelEditAction.ListType` name, as Go's `String()` (unset = `NONE`).
fn label_type(label: &ChatLabel) -> String {
    match label.list_type {
        None => "NONE".to_owned(),
        Some(n) => label
            .list_type_enum()
            .map(|t| t.proto_name().to_owned())
            .unwrap_or_else(|| n.to_string()),
    }
}

fn info(label: &ChatLabel) -> LabelInfo {
    LabelInfo {
        id: label.id.clone(),
        name: label.name.clone(),
        color: label.color.unwrap_or_default(),
        kind: label_type(label),
    }
}

/// GOWA orders labels `length(id), id`.
fn sort(labels: &mut [LabelInfo]) {
    labels.sort_by(|a, b| (a.id.len(), &a.id).cmp(&(b.id.len(), &b.id)));
}

fn internal(e: impl std::fmt::Display) -> ApiError {
    ApiError::internal(e.to_string())
}

/// Every stored label and membership. A projection that never synced is
/// rebuilt once from WhatsApp (GOWA reads labels once after each start).
async fn view(client: &Client) -> ApiResult<ChatLabelsView> {
    let labels = client.labels();
    let view = labels.view_all().await.map_err(internal)?;
    if view.sync_state != ChatLabelsSyncState::Uninitialized || !client.is_logged_in() {
        return Ok(view);
    }
    let guard = labels.guard().map_err(internal)?;
    guard.rebuild_if_uninitialized().await.map_err(internal)?;
    labels.view_all().await.map_err(internal)
}

/// The label view of a device; `None` without a session (no labels known).
async fn device_view(device: &DeviceInstance) -> ApiResult<Option<ChatLabelsView>> {
    match device.client() {
        Some(client) => view(&client).await.map(Some),
        None => Ok(None),
    }
}

/// The other address of a user chat: LID for a phone JID and back.
pub(crate) async fn counterpart(client: &Client, chat: &Jid) -> Option<Jid> {
    let bare = chat.to_non_ad();
    let entry = client.get_lid_pn_entry(&bare).await.ok().flatten()?;
    let other = if bare.is_lid() {
        Jid::pn(&*entry.phone_number)
    } else {
        Jid::lid(&*entry.lid)
    };
    (other != bare).then_some(other)
}

/// `GET /labels`.
pub async fn list(device: &DeviceInstance) -> ApiResult<Vec<LabelInfo>> {
    let Some(view) = device_view(device).await? else {
        return Ok(Vec::new());
    };
    let mut labels: Vec<LabelInfo> = view.labels.iter().map(info).collect();
    sort(&mut labels);
    Ok(labels)
}

/// GOWA `CreateLabelRequest`.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct CreateLabelRequest {
    pub name: String,
    pub color: i64,
}

/// GOWA `UpdateLabelRequest`.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct UpdateLabelRequest {
    pub name: Option<String>,
    pub color: Option<i64>,
}

/// GOWA `LabelChatRequest`.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(default)]
pub struct LabelChatRequest {
    pub label_id: String,
    pub labeled: Option<bool>,
}

/// GOWA `LabelChatResponse`.
#[derive(Debug, Clone, Serialize)]
pub struct LabelChatResponse {
    pub chat_jid: String,
    pub label_id: String,
    pub labeled: bool,
}

/// `labelColor`: an index into WhatsApp's 20-color palette.
fn color_rule(errors: &mut BTreeMap<&'static str, String>, color: i64) {
    if color < 0 {
        errors.insert("color", "must be no less than 0".into());
    } else if color > 19 {
        errors.insert("color", "must be no greater than 19".into());
    }
}

/// `notBlank`: ozzo `Match(\S)` skips empty values.
fn not_blank(s: &str) -> bool {
    s.is_empty() || !s.trim().is_empty()
}

fn validate_create(req: &CreateLabelRequest) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    if req.name.is_empty() {
        errors.insert("name", "cannot be blank".to_owned());
    } else if !not_blank(&req.name) {
        errors.insert("name", "must not be blank".to_owned());
    }
    color_rule(&mut errors, req.color);
    crate::usecase::chat::ozzo(errors)
}

fn validate_update(id: &str, req: &UpdateLabelRequest) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    if id.is_empty() {
        errors.insert("label_id", "cannot be blank".to_owned());
    }
    match req.name.as_deref() {
        Some("") => {
            errors.insert("name", "cannot be blank".to_owned());
        }
        Some(name) if !not_blank(name) => {
            errors.insert("name", "must not be blank".to_owned());
        }
        _ => {}
    }
    if let Some(color) = req.color {
        color_rule(&mut errors, color);
    }
    crate::usecase::chat::ozzo(errors)?;
    if req.name.is_none() && req.color.is_none() {
        return Err(ApiError::validation("name or color is required"));
    }
    Ok(())
}

fn require_id(id: &str) -> ApiResult<()> {
    let mut errors = BTreeMap::new();
    if id.is_empty() {
        errors.insert("label_id", "cannot be blank".to_owned());
    }
    crate::usecase::chat::ozzo(errors)
}

fn not_found() -> ApiError {
    ApiError::not_found("label not found")
}

/// A label that can be renamed, recolored or deleted.
fn editable(view: &ChatLabelsView, id: &str) -> ApiResult<ChatLabel> {
    let label = view.label(id).cloned().ok_or_else(not_found)?;
    if label.is_immutable == Some(true) || !CHAT_LABEL_TYPES.contains(&label_type(&label).as_str())
    {
        return Err(ApiError::validation(format!(
            "label {id} is a built-in WhatsApp list and cannot be changed"
        )));
    }
    Ok(label)
}

/// GOWA `nextLabelID`: after the highest numeric id.
fn next_id(labels: &[ChatLabel]) -> String {
    let highest = labels
        .iter()
        .filter_map(|l| l.id.parse::<u64>().ok())
        .max()
        .unwrap_or(0);
    (highest + 1).to_string()
}

/// `POST /labels`.
pub async fn create(device: &DeviceInstance, req: CreateLabelRequest) -> ApiResult<LabelInfo> {
    validate_create(&req)?;
    let client = must_login(device)?;
    let guard = client.labels().guard().map_err(internal)?;
    let view = view(&client).await?;
    let mut label = ChatLabel::custom(next_id(&view.labels), req.name);
    label.color = Some(req.color as i32);
    guard.write_label(&label).await.map_err(internal)?;
    Ok(info(&label))
}

/// `PATCH /labels/{label_id}`: changes only the fields sent and keeps the
/// label's type, order and list settings.
pub async fn update(
    device: &DeviceInstance,
    id: &str,
    req: UpdateLabelRequest,
) -> ApiResult<LabelInfo> {
    validate_update(id, &req)?;
    let client = must_login(device)?;
    let guard = client.labels().guard().map_err(internal)?;
    let view = view(&client).await?;
    let mut label = editable(&view, id)?;
    if let Some(name) = req.name {
        label.name = name;
    }
    if let Some(color) = req.color {
        label.color = Some(color as i32);
    }
    guard.write_label(&label).await.map_err(internal)?;
    Ok(info(&label))
}

/// `DELETE /labels/{label_id}`.
pub async fn delete(device: &DeviceInstance, id: &str) -> ApiResult<()> {
    require_id(id)?;
    let client = must_login(device)?;
    let guard = client.labels().guard().map_err(internal)?;
    let view = view(&client).await?;
    editable(&view, id)?;
    guard.delete_label(id).await.map_err(internal)?;
    Ok(())
}

/// `POST /chat/{chat_jid}/label`. Removal clears both the phone and LID
/// association, since the phone may have labeled either one.
pub async fn label_chat(
    device: &DeviceInstance,
    chat_jid: &str,
    req: LabelChatRequest,
) -> ApiResult<LabelChatResponse> {
    let mut errors = BTreeMap::new();
    if chat_jid.is_empty() {
        errors.insert("chat_jid", "cannot be blank".to_owned());
    }
    if req.label_id.is_empty() {
        errors.insert("label_id", "cannot be blank".to_owned());
    }
    if req.labeled.is_none() {
        errors.insert("labeled", "is required".to_owned());
    }
    crate::usecase::chat::ozzo(errors)?;
    let labeled = req.labeled.unwrap_or_default();
    let client = must_login(device)?;
    let target = resolve_recipient(&client, chat_jid).await?.to_non_ad();
    let guard = client.labels().guard().map_err(internal)?;
    let view = view(&client).await?;
    let label = view.label(&req.label_id).ok_or_else(not_found)?;
    let kind = label_type(label);
    if !CHAT_LABEL_TYPES.contains(&kind.as_str()) {
        return Err(ApiError::validation(format!(
            "label {} is the built-in WhatsApp list {kind}; chats cannot be labeled with it",
            req.label_id
        )));
    }
    let other = if labeled {
        None
    } else {
        counterpart(&client, &target).await
    };
    let mut changes = vec![if labeled {
        ChatLabelChange::Add {
            label_id: &req.label_id,
            chat_jid: &target,
        }
    } else {
        ChatLabelChange::Remove {
            label_id: &req.label_id,
            chat_jid: &target,
        }
    }];
    if let Some(other) = other.as_ref() {
        changes.push(ChatLabelChange::Remove {
            label_id: &req.label_id,
            chat_jid: other,
        });
    }
    guard.apply_chat_labels(&changes).await.map_err(internal)?;
    Ok(LabelChatResponse {
        chat_jid: chat_jid.to_owned(),
        label_id: req.label_id,
        labeled,
    })
}

/// Every stored form of a labeled chat: as labeled, and its other address.
async fn membership_forms(client: &Client, jid: &Jid) -> Vec<String> {
    let bare = jid.to_non_ad();
    let mut forms = vec![bare.to_string()];
    if let Some(other) = counterpart(client, &bare).await {
        forms.push(other.to_string());
    }
    forms
}

/// The chat JIDs (both forms) carrying `label_id`, for the `/chats` filter.
pub async fn chats_with_label(device: &DeviceInstance, label_id: &str) -> ApiResult<Vec<String>> {
    let (Some(client), Some(view)) = (device.client(), device_view(device).await?) else {
        return Ok(Vec::new());
    };
    let mut out = HashSet::new();
    for jid in view.chats_for_label(label_id) {
        out.extend(membership_forms(&client, jid).await);
    }
    Ok(out.into_iter().collect())
}

/// Label ids per requested chat JID (GOWA `ListChatLabels`), each list
/// ordered like `GET /labels`.
pub async fn labels_for_chats(
    device: &DeviceInstance,
    chats: &[String],
) -> ApiResult<HashMap<String, Vec<String>>> {
    let (Some(client), Some(view)) = (device.client(), device_view(device).await?) else {
        return Ok(HashMap::new());
    };
    let wanted: HashSet<&str> = chats.iter().map(String::as_str).collect();
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for membership in &view.memberships {
        if view.label(&membership.label_id).is_none() {
            continue;
        }
        for form in membership_forms(&client, &membership.chat_jid).await {
            if wanted.contains(form.as_str()) {
                let ids = out.entry(form).or_default();
                if !ids.contains(&membership.label_id) {
                    ids.push(membership.label_id.clone());
                }
            }
        }
    }
    for ids in out.values_mut() {
        ids.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validation_matches_gowa() {
        let create = |name: &str, color: i64| {
            validate_create(&CreateLabelRequest {
                name: name.into(),
                color,
            })
            .map_err(|e| e.message)
        };
        assert!(create("VIP", 0).is_ok());
        assert!(create("VIP", 19).is_ok());
        assert_eq!(create("", 0).unwrap_err(), "name: cannot be blank.");
        assert_eq!(create("  ", 0).unwrap_err(), "name: must not be blank.");
        assert_eq!(
            create("VIP", 20).unwrap_err(),
            "color: must be no greater than 19."
        );
        assert_eq!(
            create("", -1).unwrap_err(),
            "color: must be no less than 0; name: cannot be blank."
        );

        let update = |id: &str, name: Option<&str>, color: Option<i64>| {
            validate_update(
                id,
                &UpdateLabelRequest {
                    name: name.map(Into::into),
                    color,
                },
            )
            .map_err(|e| e.message)
        };
        assert!(update("1", Some("Paid"), None).is_ok());
        assert!(update("1", None, Some(3)).is_ok());
        assert_eq!(
            update("1", None, None).unwrap_err(),
            "name or color is required"
        );
        assert_eq!(
            update("", Some("x"), None).unwrap_err(),
            "label_id: cannot be blank."
        );
        assert_eq!(
            update("1", Some(""), None).unwrap_err(),
            "name: cannot be blank."
        );
    }

    #[test]
    fn types_ids_and_order() {
        let mut custom = ChatLabel::custom("12", "VIP");
        custom.color = Some(4);
        assert_eq!(
            info(&custom),
            LabelInfo {
                id: "12".into(),
                name: "VIP".into(),
                color: 4,
                kind: "CUSTOM".into()
            }
        );
        let mut unread = ChatLabel::new("2", "Unread");
        unread.list_type = Some(1);
        assert_eq!(label_type(&unread), "UNREAD");
        assert_eq!(label_type(&ChatLabel::new("3", "Old")), "NONE");
        assert_eq!(next_id(&[custom.clone(), unread.clone()]), "13");
        assert_eq!(next_id(&[]), "1");

        let view = ChatLabelsView::new(
            ChatLabelsSyncState::Uninitialized,
            vec![custom, unread],
            Vec::new(),
        );
        assert!(editable(&view, "12").is_ok());
        assert_eq!(
            editable(&view, "2").unwrap_err().message,
            "label 2 is a built-in WhatsApp list and cannot be changed"
        );
        assert_eq!(editable(&view, "9").unwrap_err().code, "NOT_FOUND");

        let mut list: Vec<LabelInfo> = ["10", "2", "1"]
            .iter()
            .map(|id| info(&ChatLabel::custom(*id, "x")))
            .collect();
        sort(&mut list);
        let ids: Vec<&str> = list.iter().map(|l| l.id.as_str()).collect();
        assert_eq!(ids, ["1", "2", "10"]);
    }
}
