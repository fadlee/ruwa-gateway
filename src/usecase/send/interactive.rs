//! `POST /send/interactive` (GOWA v10.8.0 `usecase/interactive.go` and
//! `validations/interactive.go`): experimental native-flow buttons, selection
//! lists, location requests and carousels. Immediate only, never scheduled.
//!
//! GOWA hands whatsmeow the `<biz>` stanza child itself. The SDK derives it
//! from the message (and refuses a second one), so none is added here.

use std::collections::BTreeMap;

use base64::{Engine, alphabet, engine};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, value::RawValue};

use super::{
    SendResponse, SendSettings, deliver,
    media::{is_url, prologue},
    server_time, upload, validate_phone_number,
};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    media::{self, image::PreparedImage},
    usecase::chat::ozzo,
    wa::{
        Server, jid,
        media::Uploaded,
        proto::{self, message::interactive_message as im},
        sdk::{download::MediaType, media::ImageOptions, protobuf::MessageField},
    },
};

const MAX_BODY: usize = 4096;
const MAX_LABEL: usize = 256;
const MAX_PARAMS: usize = 16_384;
const MAX_BUTTONS: usize = 10;
const MAX_IMAGE_BASE64: usize = 2_800_000;
const MAX_IMAGE: usize = 2_000_000;
const MAX_IMAGE_EDGE: u32 = 4096;

/// Go's JSON decoder leaves a field at its zero value on `null`.
fn nullable<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct InteractiveRequest {
    #[serde(deserialize_with = "nullable")]
    pub phone: String,
    #[serde(deserialize_with = "nullable")]
    pub body: String,
    #[serde(deserialize_with = "nullable")]
    pub footer: String,
    #[serde(deserialize_with = "nullable")]
    pub buttons: Vec<NativeFlowButton>,
    #[serde(deserialize_with = "nullable")]
    pub cards: Vec<InteractiveCard>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct NativeFlowButton {
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    /// WhatsApp's button-specific JSON, forwarded byte for byte.
    pub params: Option<Box<RawValue>>,
}

impl NativeFlowButton {
    fn params(&self) -> &str {
        self.params.as_deref().map_or("", RawValue::get)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct InteractiveCard {
    #[serde(deserialize_with = "nullable")]
    pub image_base64: String,
    #[serde(deserialize_with = "nullable")]
    pub title: String,
    #[serde(deserialize_with = "nullable")]
    pub body: String,
    #[serde(deserialize_with = "nullable")]
    pub footer: String,
    #[serde(deserialize_with = "nullable")]
    pub buttons: Vec<NativeFlowButton>,
}

fn invalid(message: impl Into<String>) -> ApiError {
    ApiError::validation(message)
}

fn blank(object: &Map<String, Value>, key: &str) -> bool {
    object
        .get(key)
        .and_then(Value::as_str)
        .is_none_or(|text| text.trim().is_empty())
}

fn validate_sections(params: &Map<String, Value>) -> ApiResult<()> {
    let sections = params
        .get("sections")
        .and_then(Value::as_array)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid("single_select requires sections"))?;
    for section in sections {
        let rows = section
            .as_object()
            .ok_or_else(|| invalid("single_select sections must be objects"))?
            .get("rows")
            .and_then(Value::as_array)
            .filter(|r| !r.is_empty())
            .ok_or_else(|| invalid("single_select sections require nonempty rows"))?;
        for row in rows {
            let row = row
                .as_object()
                .ok_or_else(|| invalid("single_select rows must be objects"))?;
            for key in ["id", "title"] {
                if blank(row, key) {
                    return Err(invalid(format!(
                        "single_select rows require nonempty string {key}"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn validate_buttons(buttons: &[NativeFlowButton], carousel: bool) -> ApiResult<()> {
    if buttons.is_empty() || buttons.len() > MAX_BUTTONS {
        return Err(invalid("each message/card needs 1–10 buttons"));
    }
    for button in buttons {
        let raw = button.params();
        let params = (raw.len() <= MAX_PARAMS)
            .then(|| serde_json::from_str::<Map<String, Value>>(raw).ok())
            .flatten()
            .ok_or_else(|| invalid("button params must be a JSON object (max 16384 bytes)"))?;
        let required: &[&str] = match button.name.as_str() {
            "quick_reply" => &["display_text", "id"],
            "cta_url" => &["display_text", "url"],
            "cta_call" => &["display_text", "phone_number"],
            "cta_copy" => &["display_text", "copy_code"],
            "single_select" => {
                validate_sections(&params)?;
                &["title"]
            }
            "send_location" => {
                if buttons.len() != 1 || carousel {
                    return Err(invalid(
                        "send_location must be the only button in a non-carousel message",
                    ));
                }
                &[]
            }
            other => return Err(invalid(format!("unsupported button name {other:?}"))),
        };
        for key in required {
            if blank(&params, key) {
                return Err(invalid(format!("button params requires string {key}")));
            }
        }
        if button.name == "cta_url" && !params["url"].as_str().is_some_and(is_absolute_url) {
            return Err(invalid("cta_url requires an absolute HTTP(S) URL"));
        }
    }
    Ok(())
}

/// Go `url.Parse` with a host: unlike the WHATWG parser, `https:host` and
/// surrounding spaces do not count.
fn is_absolute_url(url: &str) -> bool {
    url.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
    }) && is_url(url)
}

/// Go `base64.StdEncoding`: padded, skips line breaks, tolerates stray
/// trailing bits.
fn decode_base64(encoded: &str) -> Option<Vec<u8>> {
    const GO_STD: engine::GeneralPurpose = engine::GeneralPurpose::new(
        &alphabet::STANDARD,
        engine::GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
    );
    if encoded.contains(['\r', '\n']) {
        return GO_STD.decode(encoded.replace(['\r', '\n'], "")).ok();
    }
    GO_STD.decode(encoded).ok()
}

fn validate_card_image(encoded: &str) -> ApiResult<Vec<u8>> {
    if encoded.len() > MAX_IMAGE_BASE64 {
        return Err(invalid("card image exceeds 2 MB"));
    }
    let data =
        decode_base64(encoded).ok_or_else(|| invalid("card image must be base64 JPEG or PNG"))?;
    if data.len() > MAX_IMAGE.min(media::MAX_IMAGE_SIZE) {
        return Err(invalid(
            "card image exceeds configured image limit or carousel 2 MB limit",
        ));
    }
    if !media::image::jpeg_or_png_size(&data)
        .is_some_and(|(w, h)| w <= MAX_IMAGE_EDGE && h <= MAX_IMAGE_EDGE)
    {
        return Err(invalid(
            "card image must be JPEG/PNG up to 4096 pixels per side",
        ));
    }
    Ok(data)
}

/// GOWA `ValidateInteractive`. Returns the decoded image of each card.
fn validate_interactive(req: &InteractiveRequest) -> ApiResult<Vec<Option<Vec<u8>>>> {
    let mut errors: BTreeMap<&str, String> = BTreeMap::new();
    for (field, value) in [("phone", &req.phone), ("body", &req.body)] {
        if value.is_empty() {
            errors.insert(field, "cannot be blank".into());
        }
    }
    if req.body.len() > MAX_BODY {
        errors.insert("body", "the length must be between 1 and 4096".into());
    }
    if req.footer.len() > MAX_LABEL {
        errors.insert("footer", "the length must be no more than 256".into());
    }
    ozzo(errors)?;
    validate_phone_number(&req.phone)?;
    if req.body.trim().is_empty() {
        return Err(invalid(
            "body is required (max 4096 bytes); footer max 256 bytes",
        ));
    }
    if req.buttons.is_empty() == req.cards.is_empty() {
        return Err(invalid("provide either buttons or cards, not both"));
    }
    if !req.buttons.is_empty() {
        validate_buttons(&req.buttons, false)?;
        return Ok(Vec::new());
    }
    if !(2..=10).contains(&req.cards.len()) {
        return Err(invalid("carousel needs 2–10 cards"));
    }
    let mut images = Vec::with_capacity(req.cards.len());
    for card in &req.cards {
        images.push(if card.image_base64.is_empty() {
            None
        } else {
            Some(validate_card_image(&card.image_base64)?)
        });
        if card.body.trim().is_empty()
            || card.body.len() > MAX_BODY
            || card.title.len() > MAX_LABEL
            || card.footer.len() > MAX_LABEL
        {
            return Err(invalid("invalid carousel card text lengths"));
        }
        validate_buttons(&card.buttons, true)?;
    }
    Ok(images)
}

/// GOWA `nativeFlow`.
fn native_flow(
    body: &str,
    footer: &str,
    buttons: &[NativeFlowButton],
    version: Option<i32>,
) -> proto::message::InteractiveMessage {
    let mut flow = im::NativeFlowMessage::default();
    flow.message_version = version;
    flow.buttons = buttons
        .iter()
        .map(|b| {
            let mut button = im::native_flow_message::NativeFlowButton::default();
            button.name = Some(b.name.clone());
            button.button_params_json = Some(b.params().to_owned());
            button
        })
        .collect();
    let mut message = envelope(body, footer);
    message.interactive_message = Some(im::InteractiveMessage::NativeFlowMessage(Box::new(flow)));
    message
}

fn envelope(body: &str, footer: &str) -> proto::message::InteractiveMessage {
    let mut text = im::Body::default();
    text.text = Some(body.to_owned());
    let mut foot = im::Footer::default();
    foot.text = Some(footer.to_owned());
    let mut message = proto::message::InteractiveMessage::default();
    message.body = MessageField::some(text);
    message.footer = MessageField::some(foot);
    message
}

fn header(title: &str) -> im::Header {
    let mut header = im::Header::default();
    header.title = Some(title.to_owned());
    header.has_media_attachment = Some(false);
    header
}

/// GOWA `buildInteractive`: a location request goes out unwrapped, anything
/// else inside a view-once envelope. `images` holds the uploaded card images.
fn interactive_message(
    req: &InteractiveRequest,
    images: Vec<Option<proto::message::ImageMessage>>,
) -> proto::Message {
    let mut message = proto::Message::default();
    if let [button] = req.buttons.as_slice()
        && button.name == "send_location"
    {
        let mut interactive = native_flow(&req.body, &req.footer, &req.buttons, None);
        let mut head = header("");
        head.subtitle = Some(String::new());
        interactive.header = MessageField::some(head);
        message.interactive_message = MessageField::some(interactive);
        let mut secret = uuid::Uuid::new_v4().as_bytes().to_vec();
        secret.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
        let mut info = proto::MessageContextInfo::default();
        info.device_list_metadata = MessageField::some(proto::DeviceListMetadata::default());
        info.device_list_metadata_version = Some(2);
        info.message_secret = Some(secret);
        message.message_context_info = MessageField::some(info);
        return message;
    }
    let interactive = if req.cards.is_empty() {
        native_flow(&req.body, &req.footer, &req.buttons, Some(3))
    } else {
        let mut images = images.into_iter();
        let mut carousel = im::CarouselMessage::default();
        carousel.message_version = Some(1);
        carousel.cards = req
            .cards
            .iter()
            .map(|c| {
                let mut card = native_flow(&c.body, &c.footer, &c.buttons, Some(3));
                let mut head = header(&c.title);
                if let Some(image) = images.next().flatten() {
                    head.has_media_attachment = Some(true);
                    head.media = Some(im::header::Media::ImageMessage(Box::new(image)));
                }
                card.header = MessageField::some(head);
                card
            })
            .collect();
        let mut interactive = envelope(&req.body, &req.footer);
        interactive.interactive_message =
            Some(im::InteractiveMessage::CarouselMessage(Box::new(carousel)));
        interactive
    };
    let mut inner = proto::Message::default();
    inner.interactive_message = MessageField::some(interactive);
    let mut wrapper = proto::message::FutureProofMessage::default();
    wrapper.message = MessageField::some(inner);
    message.view_once_message = MessageField::some(wrapper);
    message
}

/// The proto of an uploaded card image (GOWA `populateInteractiveCardImage`).
fn card_image(
    uploaded: &Uploaded,
    width: u32,
    height: u32,
    thumbnail: Option<Vec<u8>>,
) -> Option<proto::message::ImageMessage> {
    let mut opts = ImageOptions::default();
    opts.jpeg_thumbnail = thumbnail.map(Into::into);
    let mut message = crate::wa::media::image_message(uploaded, opts);
    let mut image = message.image_message.take()?;
    image.width = Some(width);
    image.height = Some(height);
    Some(image)
}

pub async fn send_interactive(
    device: &DeviceInstance,
    mut req: InteractiveRequest,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    let sources = validate_interactive(&req)?;
    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    if !matches!(recipient.server, Server::Pn | Server::Lid | Server::Group) {
        return Err(invalid(
            "interactive messages require a user or group recipient",
        ));
    }
    let mut images = Vec::with_capacity(sources.len());
    for source in sources {
        let Some(data) = source else {
            images.push(None);
            continue;
        };
        let PreparedImage {
            bytes,
            width,
            height,
            thumbnail,
            ..
        } = tokio::task::spawn_blocking(move || media::image::carousel_card(&data))
            .await
            .map_err(ApiError::internal)?
            .map_err(|_| invalid("invalid card image"))?;
        // GOWA returns the bare upload error here, not UPLOAD_MEDIA_ERROR.
        let uploaded = upload(&client, bytes, MediaType::Image, &recipient)
            .await
            .map_err(|e| ApiError::internal(e.message))?;
        images.push(card_image(&uploaded, width, height, thumbnail));
    }
    let message = interactive_message(&req, images);
    let message_id = deliver(device, &client, &recipient, message, &req.body).await?;
    Ok(SendResponse {
        status: format!(
            "Experimental interactive message accepted for {} at {}; recipient rendering is unverified",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

const MAX_REPLY_ID: usize = 128;
const MAX_REPLY_SELECTED_ID: usize = 512;
const MAX_REPLY_TITLE: usize = 1024;
const MAX_REPLY_DESCRIPTION: usize = 1024;
const MAX_REPLY_NAME: usize = 128;
const MAX_REPLY_PARAMS: usize = 8192;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct InteractiveReplyRequest {
    #[serde(deserialize_with = "nullable")]
    pub phone: String,
    #[serde(deserialize_with = "nullable")]
    pub reply_message_id: String,
    #[serde(deserialize_with = "nullable")]
    pub kind: String,
    #[serde(deserialize_with = "nullable")]
    pub selected_id: String,
    #[serde(deserialize_with = "nullable")]
    pub title: String,
    #[serde(deserialize_with = "nullable")]
    pub description: String,
    pub index: Option<u32>,
    #[serde(deserialize_with = "nullable")]
    pub name: String,
    #[serde(deserialize_with = "nullable")]
    pub params_json: String,
}

fn validate_interactive_reply(req: &InteractiveReplyRequest) -> ApiResult<(&'static str, String)> {
    let mut errors = BTreeMap::new();
    if req.phone.trim().is_empty() {
        errors.insert("phone", "cannot be blank".to_owned());
    }
    if req.reply_message_id.trim().is_empty() {
        errors.insert("reply_message_id", "cannot be blank".to_owned());
    } else if req.reply_message_id.len() > MAX_REPLY_ID {
        errors.insert(
            "reply_message_id",
            format!("must be at most {MAX_REPLY_ID} bytes"),
        );
    }
    if req.title.trim().is_empty() {
        errors.insert("title", "cannot be blank".to_owned());
    } else if req.title.len() > MAX_REPLY_TITLE {
        errors.insert("title", format!("must be at most {MAX_REPLY_TITLE} bytes"));
    }
    if req.description.len() > MAX_REPLY_DESCRIPTION {
        errors.insert(
            "description",
            format!("must be at most {MAX_REPLY_DESCRIPTION} bytes"),
        );
    }
    if req.selected_id.len() > MAX_REPLY_SELECTED_ID {
        errors.insert(
            "selected_id",
            format!("must be at most {MAX_REPLY_SELECTED_ID} bytes"),
        );
    }
    if req.name.len() > MAX_REPLY_NAME {
        errors.insert("name", format!("must be at most {MAX_REPLY_NAME} bytes"));
    }
    let kind = match req.kind.trim() {
        "list" => "list",
        "buttons" | "button" => "buttons",
        "template" | "template_button" => "template",
        "native_flow" => "native_flow",
        "" => {
            errors.insert("kind", "cannot be blank".to_owned());
            ""
        }
        _ => {
            errors.insert(
                "kind",
                "must be list, buttons, template, or native_flow".to_owned(),
            );
            ""
        }
    };
    ozzo(errors)?;

    let mut params_out = req.params_json.clone();
    match kind {
        "list" | "buttons" | "template" => {
            if req.selected_id.trim().is_empty() {
                return Err(invalid("selected_id: cannot be blank."));
            }
        }
        "native_flow" => {
            let name = req.name.trim();
            if name.is_empty() {
                return Err(invalid("name: cannot be blank."));
            }
            let mut obj = if req.params_json.trim().is_empty() {
                Map::new()
            } else {
                let parsed: Value = serde_json::from_str(&req.params_json)
                    .map_err(|_| invalid("params_json must be a valid JSON object"))?;
                match parsed {
                    Value::Object(m) => m,
                    _ => return Err(invalid("params_json must be a JSON object")),
                }
            };
            if matches!(name, "quick_reply" | "single_select") {
                let has_id = obj
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty());
                if !has_id {
                    if req.selected_id.trim().is_empty() {
                        return Err(invalid(
                            "params_json.id or selected_id is required for quick_reply and single_select",
                        ));
                    }
                    obj.insert("id".into(), Value::String(req.selected_id.clone()));
                }
            }
            params_out = serde_json::to_string(&obj).map_err(ApiError::internal)?;
            if params_out.len() > MAX_REPLY_PARAMS {
                return Err(invalid(format!(
                    "params_json must be at most {MAX_REPLY_PARAMS} bytes"
                )));
            }
        }
        _ => {}
    }
    Ok((kind, params_out))
}

/// `POST /send/interactive-reply` (GOWA v10.11.0, experimental).
pub async fn send_interactive_reply(
    device: &DeviceInstance,
    mut req: InteractiveReplyRequest,
    settings: SendSettings,
) -> ApiResult<SendResponse> {
    req.phone = jid::sanitize_phone(&req.phone);
    let (kind, params_json) = validate_interactive_reply(&req)?;
    validate_phone_number(&req.phone)?;

    let (client, recipient) = prologue(device, &req.phone, settings).await?;
    let reply_id = req.reply_message_id.trim();
    let quoted = device
        .chats()
        .get_message(&device.storage_partition(), reply_id)
        .await
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::validation(format!(
                "reply_message_id: message '{reply_id}' not found in this device's chat history."
            ))
        })?;
    let mut ci = proto::ContextInfo::default();
    ci.stanza_id = Some(quoted.id.clone());
    if !quoted.sender.is_empty() {
        ci.participant = Some(quoted.sender.clone());
    }
    if !quoted.content.is_empty() {
        let mut qm = proto::Message::default();
        qm.conversation = Some(quoted.content.clone());
        ci.quoted_message = MessageField::some(qm);
    }

    let mut message = proto::Message::default();
    match kind {
        "list" => {
            use proto::message::list_response_message as lr;
            let mut single = lr::SingleSelectReply::default();
            single.selected_row_id = Some(req.selected_id.clone());
            let mut r = proto::message::ListResponseMessage::default();
            r.title = Some(req.title.clone());
            r.list_type = Some(lr::ListType::SINGLE_SELECT);
            r.single_select_reply = MessageField::some(single);
            if !req.description.is_empty() {
                r.description = Some(req.description.clone());
            }
            r.context_info = MessageField::some(ci);
            message.list_response_message = MessageField::some(r);
        }
        "buttons" => {
            use proto::message::buttons_response_message as br;
            let mut r = proto::message::ButtonsResponseMessage::default();
            r.selected_button_id = Some(req.selected_id.clone());
            r.r#type = Some(br::Type::DISPLAY_TEXT);
            r.response = Some(br::Response::SelectedDisplayText(req.title.clone()));
            r.context_info = MessageField::some(ci);
            message.buttons_response_message = MessageField::some(r);
        }
        "template" => {
            let mut r = proto::message::TemplateButtonReplyMessage::default();
            r.selected_id = Some(req.selected_id.clone());
            r.selected_display_text = Some(req.title.clone());
            r.selected_index = req.index;
            r.context_info = MessageField::some(ci);
            message.template_button_reply_message = MessageField::some(r);
        }
        "native_flow" => {
            use proto::message::interactive_response_message as ir;
            let mut flow = ir::NativeFlowResponseMessage::default();
            flow.name = Some(req.name.trim().to_owned());
            flow.params_json = Some(params_json);
            flow.version = Some(3);
            let mut body = ir::Body::default();
            body.text = Some(req.title.clone());
            let mut r = proto::message::InteractiveResponseMessage::default();
            r.body = MessageField::some(body);
            r.interactive_response_message = Some(
                ir::InteractiveResponseMessage::NativeFlowResponseMessage(Box::new(flow)),
            );
            r.context_info = MessageField::some(ci);
            message.interactive_response_message = MessageField::some(r);
        }
        _ => unreachable!(),
    }

    let message_id = deliver(device, &client, &recipient, message, &req.title).await?;
    Ok(SendResponse {
        status: format!(
            "Interactive reply sent to {} (server timestamp: {})",
            req.phone,
            server_time()
        ),
        message_id,
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use base64::prelude::BASE64_STANDARD;
    use serde_json::json;

    use super::*;

    const REPLY: &str = r#"{"name":"quick_reply","params":{"display_text":"Yes","id":"yes"}}"#;

    fn parse(value: Value) -> InteractiveRequest {
        serde_json::from_str(&value.to_string()).unwrap()
    }

    fn one_button(name: &str, params: &str) -> InteractiveRequest {
        serde_json::from_str(&format!(
            r#"{{"phone":"15551234567","body":"Choose","buttons":[{{"name":"{name}","params":{params}}}]}}"#
        ))
        .unwrap()
    }

    fn error(req: &InteractiveRequest) -> String {
        validate_interactive(req).unwrap_err().message
    }

    #[test]
    fn button_params_follow_gowa() {
        // GOWA `TestValidateInteractive`.
        for (name, params, message) in [
            ("quick_reply", r#"{"display_text":"Yes","id":"yes"}"#, ""),
            (
                "single_select",
                r#"{"title":"Choose","sections":[{"title":"Options","rows":[{"id":"a","title":"A"}]}]}"#,
                "",
            ),
            (
                "single_select",
                r#"{"sections":[{"rows":[{"id":"a","title":"A"}]}]}"#,
                "button params requires string title",
            ),
            (
                "single_select",
                r#"{"title":"Choose"}"#,
                "single_select requires sections",
            ),
            (
                "single_select",
                r#"{"title":"Choose","sections":[null]}"#,
                "single_select sections must be objects",
            ),
            (
                "single_select",
                r#"{"title":"Choose","sections":[{"rows":[]}]}"#,
                "single_select sections require nonempty rows",
            ),
            (
                "single_select",
                r#"{"title":"Choose","sections":[{"rows":[null]}]}"#,
                "single_select rows must be objects",
            ),
            (
                "single_select",
                r#"{"title":"Choose","sections":[{"rows":[{"id":" ","title":"A"}]}]}"#,
                "single_select rows require nonempty string id",
            ),
            (
                "single_select",
                r#"{"title":"Choose","sections":[{"rows":[{"id":"a","title":1}]}]}"#,
                "single_select rows require nonempty string title",
            ),
            ("send_location", "{}", ""),
            (
                "cta_url",
                r#"{"display_text":"Buy","url":"https://example.com"}"#,
                "",
            ),
            (
                "cta_url",
                r#"{"display_text":"Buy","url":"javascript:alert(1)"}"#,
                "cta_url requires an absolute HTTP(S) URL",
            ),
            (
                "cta_url",
                r#"{"display_text":"Buy","url":"https:example.com"}"#,
                "cta_url requires an absolute HTTP(S) URL",
            ),
            (
                "cta_copy",
                r#"{"display_text":"Copy"}"#,
                "button params requires string copy_code",
            ),
            (
                "cta_call",
                r#"{"display_text":"Call"}"#,
                "button params requires string phone_number",
            ),
            ("payment", "{}", "unsupported button name \"payment\""),
            (
                "quick_reply",
                "[]",
                "button params must be a JSON object (max 16384 bytes)",
            ),
            (
                "quick_reply",
                "null",
                "button params must be a JSON object (max 16384 bytes)",
            ),
        ] {
            let result = validate_interactive(&one_button(name, params));
            let got = result.err().map(|e| e.message).unwrap_or_default();
            assert_eq!(got, message, "{name} {params}");
        }
    }

    #[test]
    fn text_limits_count_bytes() {
        let button: Value = serde_json::from_str(REPLY).unwrap();
        let req = |body: String, footer: String| {
            parse(json!({"phone":"15551234567","body":body,"footer":footer,"buttons":[button]}))
        };
        assert!(validate_interactive(&req("é".repeat(2048), "f".repeat(256))).is_ok());
        assert_eq!(
            error(&req("é".repeat(2049), "f".repeat(257))),
            "body: the length must be between 1 and 4096; footer: the length must be no more than 256."
        );
        assert_eq!(
            error(&req("  ".into(), String::new())),
            "body is required (max 4096 bytes); footer max 256 bytes"
        );
    }

    #[test]
    fn carousel_rules() {
        let button: Value = serde_json::from_str(REPLY).unwrap();
        let card = json!({"body":"One","buttons":[button]});
        let req = |cards: Value| parse(json!({"phone":"15551234567","body":"Cards","cards":cards}));
        assert!(validate_interactive(&req(json!([card, card]))).is_ok());
        assert_eq!(error(&req(json!([card]))), "carousel needs 2–10 cards");
        let location = json!({"body":"Two","buttons":[{"name":"send_location","params":{}}]});
        assert_eq!(
            error(&req(json!([card, location]))),
            "send_location must be the only button in a non-carousel message"
        );
        assert_eq!(
            error(&req(json!([card, {"body":" ","buttons":[button]}]))),
            "invalid carousel card text lengths"
        );
        assert_eq!(
            error(&req(json!([card, {"body":"Two"}]))),
            "each message/card needs 1–10 buttons"
        );
        let image = |data: String| json!({"body":"Two","buttons":[button],"image_base64":data});
        let mut png = BASE64_STANDARD.encode(media::image::sample_png(4, 4));
        png.insert(10, '\n');
        let images = validate_interactive(&req(json!([card, image(png)]))).unwrap();
        assert!(images[0].is_none() && images[1].is_some());
        for (data, message) in [
            ("!".to_owned(), "card image must be base64 JPEG or PNG"),
            (
                BASE64_STANDARD.encode("not an image"),
                "card image must be JPEG/PNG up to 4096 pixels per side",
            ),
            (
                BASE64_STANDARD.encode(media::image::sample_png(4097, 1)),
                "card image must be JPEG/PNG up to 4096 pixels per side",
            ),
            (
                BASE64_STANDARD.encode(vec![0; MAX_IMAGE + 1]),
                "card image exceeds configured image limit or carousel 2 MB limit",
            ),
            ("A".repeat(MAX_IMAGE_BASE64 + 1), "card image exceeds 2 MB"),
        ] {
            assert_eq!(error(&req(json!([card, image(data)]))), message);
        }
    }

    fn flow(message: &proto::message::InteractiveMessage) -> &im::NativeFlowMessage {
        match message.interactive_message.as_ref().unwrap() {
            im::InteractiveMessage::NativeFlowMessage(flow) => flow,
            other => panic!("not a native flow: {other:?}"),
        }
    }

    #[test]
    fn buttons_are_wrapped_and_params_kept_verbatim() {
        let params = r#"{ "id":"yes",  "display_text":"Yes" }"#;
        let message = interactive_message(&one_button("quick_reply", params), vec![]);
        assert!(message.interactive_message.is_unset());
        let inner = message.view_once_message.as_option().unwrap();
        let inner = inner.message.as_option().unwrap();
        let interactive = inner.interactive_message.as_option().unwrap();
        assert_eq!(
            interactive.body.as_option().unwrap().text.as_deref(),
            Some("Choose")
        );
        let flow = flow(interactive);
        assert_eq!(flow.message_version, Some(3));
        assert_eq!(flow.buttons[0].name.as_deref(), Some("quick_reply"));
        assert_eq!(flow.buttons[0].button_params_json.as_deref(), Some(params));
    }

    #[test]
    fn location_request_is_unwrapped() {
        // GOWA `TestBuildInteractiveLocation`.
        let message = interactive_message(&one_button("send_location", "{}"), vec![]);
        assert!(message.view_once_message.is_unset());
        let interactive = message.interactive_message.as_option().unwrap();
        let head = interactive.header.as_option().unwrap();
        assert_eq!(head.has_media_attachment, Some(false));
        assert_eq!(flow(interactive).message_version, None);
        let info = message.message_context_info.as_option().unwrap();
        assert!(info.device_list_metadata.is_set());
        assert_eq!(info.device_list_metadata_version, Some(2));
        assert_eq!(info.message_secret.as_ref().map(Vec::len), Some(32));
    }

    #[test]
    fn carousel_cards_carry_their_own_image() {
        let button: Value = serde_json::from_str(REPLY).unwrap();
        let req = parse(
            json!({"phone":"15551234567","body":"Cards","buttons":null,"cards":[
                {"title":"One","body":"A","buttons":[button]},
                {"title":"Two","body":"B","buttons":[button]},
            ]}),
        );
        let uploaded = Uploaded {
            url: "https://mmg.whatsapp.net/1".into(),
            direct_path: "/1".into(),
            file_sha256: vec![1; 32],
            file_length: 9,
            encryption: None,
            streaming_sidecar: None,
            handle: None,
        };
        let image = card_image(&uploaded, 1280, 640, Some(vec![7]));
        let message = interactive_message(&req, vec![None, image]);
        let inner = message.view_once_message.as_option().unwrap();
        let inner = inner.message.as_option().unwrap();
        let interactive = inner.interactive_message.as_option().unwrap();
        let Some(im::InteractiveMessage::CarouselMessage(carousel)) =
            &interactive.interactive_message
        else {
            panic!("not a carousel");
        };
        assert_eq!(carousel.message_version, Some(1));
        let heads: Vec<_> = carousel
            .cards
            .iter()
            .map(|c| c.header.as_option().unwrap())
            .collect();
        assert_eq!(heads[0].has_media_attachment, Some(false));
        assert!(heads[0].media.is_none());
        assert_eq!(heads[1].title.as_deref(), Some("Two"));
        assert_eq!(heads[1].has_media_attachment, Some(true));
        let Some(im::header::Media::ImageMessage(image)) = &heads[1].media else {
            panic!("no card image");
        };
        assert_eq!((image.width, image.height), (Some(1280), Some(640)));
        assert_eq!(image.mimetype.as_deref(), Some("image/jpeg"));
        assert_eq!(image.jpeg_thumbnail.as_deref(), Some(&[7u8][..]));
    }
}
