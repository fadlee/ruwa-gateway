//! WhatsApp Business / Cloud API messages and the replies to them, ported
//! from GOWA `pkg/utils/business_message.go`.
//!
//! Those senders put their text in template, buttons, interactive, list,
//! product and order messages instead of `conversation`. The structs here are
//! the webhook objects; [`text`] renders the same data as the plain text used
//! for the webhook `body` and stored message content.
//!
//! Every function expects an unwrapped message (`message::unwrap`).

use serde::Serialize;
use serde_json::Value;

use super::proto::{self, Message, message as pm};
use pm::interactive_message::InteractiveMessage as InteractiveKind;
pub use pm::interactive_message::header::Media;
use pm::template_message::{Format, HydratedFourRowTemplate, hydrated_four_row_template::Title};

/// Real carousels are one level deep; this stops a nested one from being
/// walked forever.
const SUMMARY_MAX_DEPTH: usize = 5;
/// Cap on a rendered interactive summary, in bytes.
const SUMMARY_MAX_BYTES: usize = 16 * 1024;
/// Cap on native-flow `params` forwarded in button webhooks (GOWA v10.11.0).
const MAX_BUTTON_PARAMS_BYTES: usize = 8192;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Button {
    /// `quick_reply`, `url`, `call`, `copy`, or the native-flow name.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub phone_number: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// `buttons`, `template`, or `native_flow` for `quick_reply` buttons (GOWA v10.11.0).
    #[serde(skip_serializing_if = "str::is_empty")]
    pub reply_kind: &'static str,
    /// Raw JSON object params for other native-flow buttons (GOWA v10.11.0).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// `single_select` options.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Row>,
}

/// An option of a list message or a `single_select` button.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Row {
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

/// The `template` and `buttons` webhook objects.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BusinessMessage {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub subtitle: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub header_type: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub footer: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub template_id: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub buttons: Vec<Button>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<BusinessMessage>,
}

/// The `product` webhook object. Prices are the amount x 1000.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Product {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub product_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub currency_code: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub price_amount_1000: i64,
    /// A sale price of zero is a real price, unlike an absent one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sale_price_amount_1000: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub retailer_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub catalog_title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub footer: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub business_owner_jid: String,
}

/// The `selection` webhook object: a tap on a list row, button, template
/// quick reply or native-flow button.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Selection {
    /// `list`, `buttons`, `template` or `interactive`.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub selected_id: String,
}

/// The `interactive_reply` webhook object (GOWA `ExtractInteractiveReply`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct InteractiveReply {
    /// `button`, `list`, `template_button` or `native_flow`.
    pub kind: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub response_json: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn owned(value: &Option<String>) -> String {
    value.clone().unwrap_or_default()
}

/// Go `cmp.Or` for strings: the first non-empty one.
fn or<'a>(a: &'a str, b: &'a str) -> &'a str {
    if a.is_empty() { b } else { a }
}

fn or_owned(a: String, b: &str) -> String {
    if a.is_empty() { b.to_owned() } else { a }
}

fn join_lines<'a>(lines: impl IntoIterator<Item = &'a str>) -> String {
    let lines: Vec<&str> = lines.into_iter().filter(|l| !l.is_empty()).collect();
    lines.join("\n")
}

/// Fields read from a native-flow button's `buttonParamsJson`, an
/// undocumented JSON blob per button type. Anything unreadable stays empty.
#[derive(Default)]
struct FlowParams {
    /// `display_text`, or the `title` picker-style buttons use instead.
    label: String,
    url: String,
    phone_number: String,
    copy_code: String,
    id: String,
    rows: Vec<Row>,
}

impl FlowParams {
    fn parse(raw: &str) -> Self {
        let v: Value = serde_json::from_str(raw).unwrap_or_default();
        let get = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_owned();
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        Self {
            label: or_owned(get(&v, "display_text"), &get(&v, "title")),
            url: get(&v, "url"),
            phone_number: get(&v, "phone_number"),
            copy_code: get(&v, "copy_code"),
            id: get(&v, "id"),
            rows: list(&v["sections"])
                .iter()
                .flat_map(|section| list(&section["rows"]))
                .map(|row| Row {
                    id: get(&row, "id"),
                    title: get(&row, "title"),
                    description: get(&row, "description"),
                })
                .collect(),
        }
    }
}

fn native_flow_button(name: &str, params: &str, fallback_id: &str) -> Button {
    let p = FlowParams::parse(params);
    let mut button = Button {
        text: p.label,
        ..Default::default()
    };
    match name {
        "cta_url" => {
            button.kind = "url".into();
            button.url = p.url;
        }
        "cta_call" => {
            button.kind = "call".into();
            button.phone_number = p.phone_number;
        }
        "cta_copy" => {
            button.kind = "copy".into();
            button.code = p.copy_code;
        }
        _ => {
            button.kind = name.to_owned();
            if name == "quick_reply" {
                button.reply_kind = "native_flow";
            }
            button.id = or_owned(p.id, fallback_id);
            button.rows = p.rows;
            if !matches!(name, "quick_reply" | "single_select")
                && params.len() <= MAX_BUTTON_PARAMS_BYTES
                && let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(params)
                && !obj.is_empty()
            {
                button.params = Some(Value::Object(obj));
            }
        }
    }
    button
}

/// The template in `msg`. Legacy senders wrap it in a
/// `highlyStructuredMessage`; only the hydrated form carries text.
fn template_message(msg: &Message) -> Option<&pm::TemplateMessage> {
    msg.template_message.as_option().or_else(|| {
        msg.highly_structured_message
            .as_option()
            .and_then(|h| h.hydrated_hsm.as_option())
    })
}

fn hydrated(t: &pm::TemplateMessage) -> Option<&HydratedFourRowTemplate> {
    t.hydrated_template.as_option().or(match &t.format {
        Some(Format::HydratedFourRowTemplate(h)) => Some(h),
        _ => None,
    })
}

fn template_button(button: &proto::HydratedTemplateButton) -> Option<Button> {
    use proto::hydrated_template_button::HydratedButton;
    Some(match button.hydrated_button.as_ref()? {
        HydratedButton::QuickReplyButton(b) => Button {
            kind: "quick_reply".into(),
            reply_kind: "template",
            text: owned(&b.display_text),
            id: owned(&b.id),
            ..Default::default()
        },
        HydratedButton::UrlButton(b) => Button {
            kind: "url".into(),
            text: owned(&b.display_text),
            url: owned(&b.url),
            ..Default::default()
        },
        HydratedButton::CallButton(b) => Button {
            kind: "call".into(),
            text: owned(&b.display_text),
            phone_number: owned(&b.phone_number),
            ..Default::default()
        },
        _ => return None,
    })
}

/// GOWA `BuildTemplatePayload`.
pub fn template(msg: &Message) -> Option<BusinessMessage> {
    let t = template_message(msg)?;
    let rows = hydrated(t);
    let template_id = or_owned(
        owned(&t.template_id),
        rows.and_then(|h| h.template_id.as_deref())
            .unwrap_or_default(),
    );
    if let Some(Format::InteractiveMessageTemplate(im)) = &t.format {
        return Some(BusinessMessage {
            template_id,
            ..from_interactive(im)
        });
    }
    if let Some(h) = rows {
        let (title, header_type) = match &h.title {
            Some(Title::HydratedTitleText(title)) => (title.clone(), ""),
            Some(Title::ImageMessage(_)) => (String::new(), "image"),
            Some(Title::VideoMessage(_)) => (String::new(), "video"),
            Some(Title::DocumentMessage(_)) => (String::new(), "document"),
            Some(Title::LocationMessage(_)) => (String::new(), "location"),
            _ => (String::new(), ""),
        };
        return Some(BusinessMessage {
            title,
            header_type,
            body: owned(&h.hydrated_content_text),
            footer: owned(&h.hydrated_footer_text),
            template_id,
            buttons: h
                .hydrated_buttons
                .iter()
                .filter_map(template_button)
                .collect(),
            ..Default::default()
        });
    }
    // A non-hydrated four-row template only has HSM element names.
    (!template_id.is_empty()).then(|| BusinessMessage {
        template_id,
        ..Default::default()
    })
}

/// GOWA `BuildButtonsPayload`. Cloud API reply buttons, CTAs and single
/// selects arrive as a top-level interactive message; without them here a
/// client would only see the text summary and could not offer them back.
pub fn buttons(msg: &Message) -> Option<BusinessMessage> {
    use pm::buttons_message::Header;
    let Some(b) = msg.buttons_message.as_option() else {
        return msg
            .interactive_message
            .as_option()
            .map(from_interactive)
            .filter(|out| !out.buttons.is_empty() || !out.cards.is_empty());
    };
    let (title, header_type) = match &b.header {
        Some(Header::Text(title)) => (title.clone(), ""),
        Some(Header::ImageMessage(_)) => (String::new(), "image"),
        Some(Header::VideoMessage(_)) => (String::new(), "video"),
        Some(Header::DocumentMessage(_)) => (String::new(), "document"),
        Some(Header::LocationMessage(_)) => (String::new(), "location"),
        _ => (String::new(), ""),
    };
    let buttons = b
        .buttons
        .iter()
        .map(|button| {
            let id = button.button_id.as_deref().unwrap_or_default();
            match button.native_flow_info.as_option() {
                Some(info) => native_flow_button(
                    info.name.as_deref().unwrap_or_default(),
                    info.params_json.as_deref().unwrap_or_default(),
                    id,
                ),
                None => Button {
                    kind: "quick_reply".into(),
                    reply_kind: "buttons",
                    text: button
                        .button_text
                        .as_option()
                        .and_then(|t| t.display_text.clone())
                        .unwrap_or_default(),
                    id: id.to_owned(),
                    ..Default::default()
                },
            }
        })
        .collect();
    Some(BusinessMessage {
        title,
        header_type,
        body: owned(&b.content_text),
        footer: owned(&b.footer_text),
        buttons,
        ..Default::default()
    })
}

fn body_text(im: &pm::InteractiveMessage) -> &str {
    im.body
        .as_option()
        .and_then(|b| b.text.as_deref())
        .unwrap_or_default()
}

fn footer_text(im: &pm::InteractiveMessage) -> &str {
    im.footer
        .as_option()
        .and_then(|f| f.text.as_deref())
        .unwrap_or_default()
}

fn flow_buttons(
    im: &pm::InteractiveMessage,
) -> &[pm::interactive_message::native_flow_message::NativeFlowButton] {
    match &im.interactive_message {
        Some(InteractiveKind::NativeFlowMessage(flow)) => &flow.buttons,
        _ => &[],
    }
}

fn cards(im: &pm::InteractiveMessage) -> &[pm::InteractiveMessage] {
    match &im.interactive_message {
        Some(InteractiveKind::CarouselMessage(carousel)) => &carousel.cards,
        _ => &[],
    }
}

/// Header media of an interactive message and of every carousel card, in
/// order (GOWA `collectInteractiveMedia`).
pub fn header_media(im: &pm::InteractiveMessage) -> Vec<&Media> {
    fn walk<'a>(im: &'a pm::InteractiveMessage, depth: usize, out: &mut Vec<&'a Media>) {
        out.extend(im.header.as_option().and_then(|h| h.media.as_ref()));
        if depth < SUMMARY_MAX_DEPTH {
            for card in cards(im) {
                walk(card, depth + 1, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(im, 0, &mut out);
    out
}

/// GOWA `interactiveAsBusinessMessage`; carousel cards are mapped recursively.
fn from_interactive(im: &pm::InteractiveMessage) -> BusinessMessage {
    let header = im.header.as_option();
    BusinessMessage {
        title: header.map(|h| owned(&h.title)).unwrap_or_default(),
        subtitle: header.map(|h| owned(&h.subtitle)).unwrap_or_default(),
        header_type: match header.and_then(|h| h.media.as_ref()) {
            Some(Media::ImageMessage(_)) => "image",
            Some(Media::VideoMessage(_)) => "video",
            Some(Media::DocumentMessage(_)) => "document",
            Some(Media::LocationMessage(_)) => "location",
            Some(Media::ProductMessage(_)) => "product",
            _ => "",
        },
        body: body_text(im).to_owned(),
        footer: footer_text(im).to_owned(),
        template_id: String::new(),
        buttons: flow_buttons(im)
            .iter()
            .map(|b| {
                native_flow_button(
                    b.name.as_deref().unwrap_or_default(),
                    b.button_params_json.as_deref().unwrap_or_default(),
                    "",
                )
            })
            .collect(),
        cards: cards(im).iter().map(from_interactive).collect(),
    }
}

/// GOWA `BuildProductPayload`.
pub fn product(msg: &Message) -> Option<Product> {
    let m = msg.product_message.as_option()?;
    let mut out = Product {
        catalog_title: m
            .catalog
            .as_option()
            .and_then(|c| c.title.clone())
            .unwrap_or_default(),
        body: owned(&m.body),
        footer: owned(&m.footer),
        business_owner_jid: owned(&m.business_owner_jid),
        ..Default::default()
    };
    if let Some(p) = m.product.as_option() {
        out.product_id = owned(&p.product_id);
        out.title = owned(&p.title);
        out.description = owned(&p.description);
        out.currency_code = owned(&p.currency_code);
        out.price_amount_1000 = p.price_amount1000.unwrap_or_default();
        out.sale_price_amount_1000 = p.sale_price_amount1000;
        out.retailer_id = owned(&p.retailer_id);
        out.url = owned(&p.url);
    }
    Some(out)
}

fn native_flow_reply(
    reply: &pm::InteractiveResponseMessage,
) -> Option<&pm::interactive_response_message::NativeFlowResponseMessage> {
    use pm::interactive_response_message::InteractiveResponseMessage as Kind;
    match reply.interactive_response_message.as_ref()? {
        Kind::NativeFlowResponseMessage(flow) => Some(flow),
        #[allow(unreachable_patterns)] // non-exhaustive upstream
        _ => None,
    }
}

fn button_reply_text(reply: &pm::ButtonsResponseMessage) -> String {
    use pm::buttons_response_message::Response;
    match &reply.response {
        Some(Response::SelectedDisplayText(text)) => text.clone(),
        _ => String::new(),
    }
}

fn selected_row(reply: &pm::ListResponseMessage) -> String {
    reply
        .single_select_reply
        .as_option()
        .and_then(|r| r.selected_row_id.clone())
        .unwrap_or_default()
}

fn reply_body(reply: &pm::InteractiveResponseMessage) -> String {
    reply
        .body
        .as_option()
        .and_then(|b| b.text.clone())
        .unwrap_or_default()
}

/// GOWA `BuildSelectionPayload`.
pub fn selection(msg: &Message) -> Option<Selection> {
    if let Some(r) = msg.list_response_message.as_option() {
        return Some(Selection {
            kind: "list",
            text: owned(&r.title),
            description: owned(&r.description),
            selected_id: selected_row(r),
        });
    }
    if let Some(r) = msg.buttons_response_message.as_option() {
        return Some(Selection {
            kind: "buttons",
            text: button_reply_text(r),
            selected_id: owned(&r.selected_button_id),
            ..Default::default()
        });
    }
    if let Some(r) = msg.template_button_reply_message.as_option() {
        return Some(Selection {
            kind: "template",
            text: owned(&r.selected_display_text),
            selected_id: owned(&r.selected_id),
            ..Default::default()
        });
    }
    let r = msg.interactive_response_message.as_option()?;
    let params = native_flow_reply(r).and_then(|f| f.params_json.as_deref());
    Some(Selection {
        kind: "interactive",
        text: reply_body(r),
        selected_id: FlowParams::parse(params.unwrap_or_default()).id,
        ..Default::default()
    })
}

/// GOWA `ExtractInteractiveReply`: the same tap as [`selection`], with the
/// native flow's name and raw response.
pub fn interactive_reply(msg: &Message) -> Option<InteractiveReply> {
    if let Some(r) = msg.buttons_response_message.as_option() {
        return Some(InteractiveReply {
            kind: "button",
            id: owned(&r.selected_button_id),
            title: button_reply_text(r),
            ..Default::default()
        });
    }
    if let Some(r) = msg.list_response_message.as_option() {
        return Some(InteractiveReply {
            kind: "list",
            id: selected_row(r),
            title: owned(&r.title),
            description: owned(&r.description),
            ..Default::default()
        });
    }
    if let Some(r) = msg.template_button_reply_message.as_option() {
        return Some(InteractiveReply {
            kind: "template_button",
            id: owned(&r.selected_id),
            title: owned(&r.selected_display_text),
            ..Default::default()
        });
    }
    let r = msg.interactive_response_message.as_option()?;
    let flow = native_flow_reply(r)?;
    Some(InteractiveReply {
        kind: "native_flow",
        title: reply_body(r),
        name: owned(&flow.name),
        response_json: owned(&flow.params_json),
        ..Default::default()
    })
}

/// GOWA `extractBusinessMessageText`: a business message, or a reply to one,
/// as plain text. One without any text gets a placeholder so it still shows
/// up in the chat.
pub fn text(msg: &Message) -> Option<String> {
    if let Some(t) = template_message(msg) {
        if let Some(Format::InteractiveMessageTemplate(im)) = &t.format {
            return Some(interactive_summary(im));
        }
        let lines = template(msg).map(|t| lines(&t)).unwrap_or_default();
        return Some(or_owned(lines, "Template message"));
    }
    if let Some(im) = msg.interactive_message.as_option() {
        return Some(interactive_summary(im));
    }
    if let Some(b) = buttons(msg) {
        return Some(or_owned(lines(&b), "Buttons message"));
    }
    if let Some(list) = msg.list_message.as_option() {
        let title = list.title.as_deref().unwrap_or_default();
        let rendered = BusinessMessage {
            title: prefixed("List: ", title),
            body: owned(&list.description),
            footer: owned(&list.footer_text),
            buttons: list
                .sections
                .iter()
                .flat_map(|s| &s.rows)
                .map(|row| Button {
                    text: owned(&row.title),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        return Some(or_owned(lines(&rendered), "List message"));
    }
    if let Some(p) = product(msg) {
        let mut line = or_owned(prefixed("Product: ", &p.title), "Product");
        let price = p.sale_price_amount_1000.unwrap_or(p.price_amount_1000);
        let priced = price > 0 || (price == 0 && p.sale_price_amount_1000.is_some());
        if priced && !p.currency_code.is_empty() {
            let major = price as f64 / 1000.0;
            line.push_str(&format!(" ({} {major:.2})", p.currency_code));
        }
        return Some(join_lines([line.as_str(), &p.body, &p.footer]));
    }
    if let Some(order) = msg.order_message.as_option() {
        let title = prefixed("Order: ", order.order_title.as_deref().unwrap_or_default());
        let message = order.message.as_deref().unwrap_or_default();
        return Some(or_owned(join_lines([&title, message]), "Order message"));
    }
    let s = selection(msg)?;
    let mut text = or_owned(s.text, &s.description);
    // Recent clients send list and native-flow replies with only the id.
    if text.is_empty() && !s.selected_id.is_empty() {
        text = format!("Selected option {}", s.selected_id);
    }
    Some(or_owned(text, "Selection message"))
}

fn prefixed(prefix: &str, value: &str) -> String {
    if value.is_empty() {
        String::new()
    } else {
        format!("{prefix}{value}")
    }
}

/// `🔗 Label: target` for the call-to-action buttons.
fn cta_line(kind: &str, label: &str, target: &str) -> Option<String> {
    let (icon, fallback) = match kind {
        "url" | "cta_url" => ("🔗", "Link"),
        "call" | "cta_call" => ("📞", "Call"),
        "copy" | "cta_copy" => ("📋", "Copy code"),
        _ => return None,
    };
    (!target.is_empty()).then(|| format!("{icon} {}: {target}", or(label, fallback)))
}

/// GOWA `businessMessageLines`: the rows, then one line per button.
fn lines(m: &BusinessMessage) -> String {
    let buttons: Vec<String> = m
        .buttons
        .iter()
        .map(|b| {
            let target = [&b.url, &b.phone_number, &b.code]
                .into_iter()
                .find(|t| !t.is_empty())
                .map_or("", String::as_str);
            cta_line(&b.kind, &b.text, target).unwrap_or_else(|| match or(&b.text, &b.kind) {
                "" => String::new(),
                label => format!("[{label}]"),
            })
        })
        .collect();
    join_lines(
        [&m.title, &m.body, &m.footer]
            .into_iter()
            .chain(&buttons)
            .map(String::as_str),
    )
}

/// GOWA `FormatInteractiveMessageSummary`: an interactive message as plain
/// text, for the webhook `interactive` field and chat storage.
pub fn interactive_summary(im: &pm::InteractiveMessage) -> String {
    let mut out = String::new();
    write_summary(&mut out, im, 0, "");
    or_owned(out, "Interactive message")
}

/// Nested cards are written into the one buffer, with their `Card N: ` prefix
/// on the first line, instead of being copied at every level.
fn write_summary(out: &mut String, im: &pm::InteractiveMessage, depth: usize, prefix: &str) {
    if depth >= SUMMARY_MAX_DEPTH || out.len() >= SUMMARY_MAX_BYTES {
        return;
    }
    let mut first = true;
    let mut part = |out: &mut String, text: &str| {
        if text.is_empty() || out.len() >= SUMMARY_MAX_BYTES {
            return;
        }
        append(out, if first { prefix } else { "\n" });
        first = false;
        append(out, text);
    };
    if let Some(h) = im.header.as_option() {
        part(out, h.title.as_deref().unwrap_or_default());
        part(out, h.subtitle.as_deref().unwrap_or_default());
        part(out, header_caption(h));
    }
    part(out, body_text(im));
    part(out, footer_text(im));
    for button in flow_buttons(im) {
        // Stop before formatting: a full summary drops the rest anyway.
        if out.len() >= SUMMARY_MAX_BYTES {
            break;
        }
        part(out, &summary_button(button));
    }
    // Carousels put their buttons on each card, itself an interactive message.
    for (i, card) in cards(im).iter().enumerate() {
        if out.len() >= SUMMARY_MAX_BYTES || !has_content(card, depth + 1) {
            continue;
        }
        let card_prefix = format!("Card {}: ", i + 1);
        if first {
            first = false;
            write_summary(out, card, depth + 1, &format!("{prefix}{card_prefix}"));
        } else {
            append(out, "\n");
            write_summary(out, card, depth + 1, &card_prefix);
        }
    }
}

fn has_content(im: &pm::InteractiveMessage, depth: usize) -> bool {
    let filled = |s: &Option<String>| s.as_deref().is_some_and(|s| !s.is_empty());
    depth < SUMMARY_MAX_DEPTH
        && (im.header.as_option().is_some_and(|h| {
            filled(&h.title) || filled(&h.subtitle) || !header_caption(h).is_empty()
        }) || !body_text(im).is_empty()
            || !footer_text(im).is_empty()
            || !flow_buttons(im).is_empty()
            || cards(im).iter().any(|card| has_content(card, depth + 1)))
}

fn append(out: &mut String, text: &str) {
    let mut cut = text.len().min(SUMMARY_MAX_BYTES.saturating_sub(out.len()));
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    out.push_str(&text[..cut]);
}

fn header_caption(h: &pm::interactive_message::Header) -> &str {
    match &h.media {
        Some(Media::ImageMessage(m)) => m.caption.as_deref(),
        Some(Media::VideoMessage(m)) => m.caption.as_deref(),
        Some(Media::DocumentMessage(m)) => m.caption.as_deref(),
        _ => None,
    }
    .unwrap_or_default()
}

/// GOWA `formatNativeFlowButton`: unlike [`lines`], other buttons keep their
/// native-flow name (`[quick_reply] Yes`).
fn summary_button(b: &pm::interactive_message::native_flow_message::NativeFlowButton) -> String {
    let name = b.name.as_deref().unwrap_or_default();
    let p = FlowParams::parse(b.button_params_json.as_deref().unwrap_or_default());
    let target = match name {
        "cta_url" => &p.url,
        "cta_call" => &p.phone_number,
        "cta_copy" => &p.copy_code,
        _ => "",
    };
    cta_line(name, &p.label, target).unwrap_or_else(|| match p.label.as_str() {
        "" => format!("[{name}]"),
        label => format!("[{name}] {label}"),
    })
}

#[cfg(test)]
mod tests {
    //! Cases ported from GOWA `business_message_test.go`; the shapes shown in
    //! `webhook-payload.md` are golden tests in `events/tests.rs`.

    use super::*;
    use crate::wa::{message as msgx, sdk::protobuf::MessageField};
    use pm::interactive_message as im;

    fn some(s: &str) -> Option<String> {
        Some(s.to_owned())
    }

    fn flow_button(name: &str, params: &str) -> im::native_flow_message::NativeFlowButton {
        let mut b = im::native_flow_message::NativeFlowButton::default();
        b.name = some(name);
        b.button_params_json = some(params);
        b
    }

    fn interactive(
        title: &str,
        body: &str,
        buttons: Vec<im::native_flow_message::NativeFlowButton>,
    ) -> pm::InteractiveMessage {
        let mut header = im::Header::default();
        header.title = some(title);
        let mut text = im::Body::default();
        text.text = some(body);
        let mut flow = im::NativeFlowMessage::default();
        flow.buttons = buttons;
        let mut m = pm::InteractiveMessage::default();
        m.header = MessageField::some(header);
        m.body = MessageField::some(text);
        m.interactive_message = Some(InteractiveKind::NativeFlowMessage(Box::new(flow)));
        m
    }

    fn carousel(cards: Vec<pm::InteractiveMessage>) -> pm::InteractiveMessage {
        let mut c = im::CarouselMessage::default();
        c.cards = cards;
        let mut m = pm::InteractiveMessage::default();
        m.interactive_message = Some(InteractiveKind::CarouselMessage(Box::new(c)));
        m
    }

    fn rows(body: &str) -> HydratedFourRowTemplate {
        let mut h = HydratedFourRowTemplate::default();
        h.hydrated_content_text = some(body);
        h
    }

    fn with_template(t: pm::TemplateMessage) -> Message {
        let mut m = Message::default();
        m.template_message = MessageField::some(t);
        m
    }

    #[test]
    fn template_forms() {
        let mut t = pm::TemplateMessage::default();
        t.format = Some(Format::HydratedFourRowTemplate(Box::new(rows(
            "Your code is 482913",
        ))));
        assert_eq!(
            text(&with_template(t.clone())).unwrap(),
            "Your code is 482913"
        );

        // Legacy HSM wrapper; the non-hydrated one has no text at all.
        let mut hsm = pm::HighlyStructuredMessage::default();
        hsm.element_name = some("order_confirmation");
        let mut m = Message::default();
        m.highly_structured_message = MessageField::some(hsm.clone());
        assert_eq!(text(&m), None);
        hsm.hydrated_hsm = MessageField::some(t);
        m.highly_structured_message = MessageField::some(hsm);
        assert_eq!(text(&m).unwrap(), "Your code is 482913");

        // Media header only.
        let mut only_image = HydratedFourRowTemplate::default();
        only_image.title = Some(Title::ImageMessage(Box::default()));
        let mut t = pm::TemplateMessage::default();
        t.hydrated_template = MessageField::some(only_image);
        let m = with_template(t);
        assert_eq!(text(&m).unwrap(), "Template message");
        assert_eq!(template(&m).unwrap().header_type, "image");

        // Non-hydrated: only the id is known.
        let mut t = pm::TemplateMessage::default();
        t.template_id = some("otp");
        t.format = Some(Format::FourRowTemplate(Box::default()));
        let m = with_template(t);
        assert_eq!(text(&m).unwrap(), "Template message");
        assert_eq!(template(&m).unwrap().template_id, "otp");
    }

    /// The text and the object must describe the interactive form, not the
    /// hydrated fallback next to it.
    #[test]
    fn template_wrapping_interactive() {
        let mut fallback = rows("fallback");
        fallback.template_id = some("promo");
        let mut t = pm::TemplateMessage::default();
        t.hydrated_template = MessageField::some(fallback);
        t.format = Some(Format::InteractiveMessageTemplate(Box::new(interactive(
            "Promo",
            "20% off today",
            vec![flow_button(
                "cta_copy",
                r#"{"display_text":"Copy code","copy_code":"SAVE20"}"#,
            )],
        ))));
        let m = with_template(t);
        assert_eq!(
            text(&m).unwrap(),
            "Promo\n20% off today\n📋 Copy code: SAVE20"
        );
        let out = template(&m).unwrap();
        assert_eq!(
            (out.title.as_str(), out.template_id.as_str()),
            ("Promo", "promo")
        );
        assert_eq!(out.buttons[0].kind, "copy");
        assert_eq!(out.buttons[0].code, "SAVE20");
    }

    #[test]
    fn carousel_keeps_cards_and_ids() {
        let card = |body: &str, id: &str| {
            let params = format!(r#"{{"display_text":"Book","id":"{id}"}}"#);
            let mut c = interactive("Offer", body, vec![flow_button("quick_reply", &params)]);
            let mut header = im::Header::default();
            header.title = some("Offer");
            header.media = Some(Media::ImageMessage(Box::default()));
            c.header = MessageField::some(header);
            c
        };
        let mut root = carousel(vec![card("Two nights", "book-2"), card("Four", "book-4")]);
        let mut body = im::Body::default();
        body.text = some("Pick a package");
        root.body = MessageField::some(body);
        assert_eq!(
            interactive_summary(&root),
            "Pick a package\nCard 1: Offer\nTwo nights\n[quick_reply] Book\n\
             Card 2: Offer\nFour\n[quick_reply] Book"
        );
        let mut m = Message::default();
        m.interactive_message = MessageField::some(root);
        let out = buttons(&m).unwrap();
        assert_eq!(out.cards.len(), 2);
        assert_eq!(out.cards[1].header_type, "image");
        assert_eq!(out.cards[1].buttons[0].id, "book-4");
    }

    #[test]
    fn interactive_without_buttons_is_text_only() {
        let mut m = Message::default();
        m.interactive_message = MessageField::some(interactive("", "só texto", vec![]));
        assert_eq!(buttons(&m), None);
        assert_eq!(text(&m).unwrap(), "só texto");
        m.interactive_message = MessageField::some(pm::InteractiveMessage::default());
        assert_eq!(text(&m).unwrap(), "Interactive message");
    }

    #[test]
    fn single_select_rows_and_fallbacks() {
        let b = native_flow_button(
            "single_select",
            r#"{"title":"Choose","sections":[{"rows":[{"id":"void","title":"Void PNR"},
                {"id":"status","title":"Booking status","description":"By PNR"}]}]}"#,
            "menu",
        );
        assert_eq!(
            (b.kind.as_str(), b.text.as_str(), b.id.as_str()),
            ("single_select", "Choose", "menu")
        );
        assert_eq!(b.rows.len(), 2);
        assert_eq!(b.rows[1].description, "By PNR");

        // Unreadable params leave the name; an incomplete CTA is not a link.
        let unnamed = BusinessMessage {
            buttons: vec![native_flow_button("review_and_pay", "not json", "")],
            ..Default::default()
        };
        assert_eq!(lines(&unnamed), "[review_and_pay]");
        assert_eq!(summary_button(&flow_button("cta_url", "{}")), "[cta_url]");
        assert_eq!(
            summary_button(&flow_button("cta_call", r#"{"phone_number":"+62"}"#)),
            "📞 Call: +62"
        );
    }

    #[test]
    fn placeholders_and_wrappers() {
        let mut m = Message::default();
        m.buttons_message = MessageField::some(pm::ButtonsMessage::default());
        assert_eq!(text(&m).unwrap(), "Buttons message");
        let mut m = Message::default();
        m.list_message = MessageField::some(pm::ListMessage::default());
        assert_eq!(text(&m).unwrap(), "List message");
        let mut m = Message::default();
        m.order_message = MessageField::some(pm::OrderMessage::default());
        assert_eq!(text(&m).unwrap(), "Order message");
        let mut m = Message::default();
        m.product_message = MessageField::some(pm::ProductMessage::default());
        assert_eq!(text(&m).unwrap(), "Product");
        let mut m = Message::default();
        m.list_response_message = MessageField::some(pm::ListResponseMessage::default());
        assert_eq!(text(&m).unwrap(), "Selection message");
        assert_eq!(text(&msgx::conversation("hi")), None);

        // Chat storage sees raw, still-wrapped messages from history sync.
        let mut inner = Message::default();
        inner.interactive_message = MessageField::some(interactive("", "How can we help?", vec![]));
        let mut wrapper = pm::FutureProofMessage::default();
        wrapper.message = MessageField::some(inner);
        let mut m = Message::default();
        m.view_once_message = MessageField::some(wrapper);
        assert_eq!(msgx::storage_text(&m), "How can we help?");
    }

    #[test]
    fn sale_price() {
        for (sale, want) in [
            (None, "Product: Sample (USD 10.00)"),
            (Some(0), "Product: Sample (USD 0.00)"),
            (Some(7500), "Product: Sample (USD 7.50)"),
        ] {
            let mut snapshot = pm::product_message::ProductSnapshot::default();
            snapshot.title = some("Sample");
            snapshot.currency_code = some("USD");
            snapshot.price_amount1000 = Some(10_000);
            snapshot.sale_price_amount1000 = sale;
            let mut p = pm::ProductMessage::default();
            p.product = MessageField::some(snapshot);
            let mut m = Message::default();
            m.product_message = MessageField::some(p);
            assert_eq!(text(&m).unwrap(), want);
            let json = serde_json::to_value(product(&m)).unwrap();
            assert_eq!(
                json.get("sale_price_amount_1000").and_then(Value::as_i64),
                sale
            );
        }
    }

    #[test]
    fn summary_is_bounded() {
        let nest = |body: &str, levels: usize| {
            (0..levels).fold(interactive("", body, vec![]), |m, _| carousel(vec![m]))
        };
        assert_eq!(interactive_summary(&nest("Shoes", 1)), "Card 1: Shoes");
        assert_eq!(
            interactive_summary(&nest("LeafText", 12)),
            "Interactive message"
        );

        // Cut on a character boundary.
        let long = format!("A{}", "é".repeat(SUMMARY_MAX_BYTES));
        let got = interactive_summary(&interactive("", &long, vec![]));
        assert_eq!(got.len(), SUMMARY_MAX_BYTES - 1);

        // A full body leaves no room for buttons.
        let full = "B".repeat(SUMMARY_MAX_BYTES);
        let button = flow_button("cta_url", r#"{"url":"https://acme.example"}"#);
        let got = interactive_summary(&interactive("", &full, vec![button; 1000]));
        assert_eq!(got, full);
    }

    #[test]
    fn native_flow_other_button_forwards_bounded_object_params() {
        let pay = native_flow_button(
            "payment_info",
            r#"{"display_text":"Pay","merchant":"Acme","pix":"123"}"#,
            "",
        );
        assert_eq!(pay.kind, "payment_info");
        assert_eq!(
            pay.params,
            Some(serde_json::json!({"display_text":"Pay","merchant":"Acme","pix":"123"}))
        );
        assert!(
            native_flow_button("quick_reply", r#"{"display_text":"Yes","id":"1"}"#, "")
                .params
                .is_none()
        );
        assert!(
            native_flow_button("single_select", r#"{"title":"Pick","sections":[]}"#, "")
                .params
                .is_none()
        );
        assert!(
            native_flow_button("payment_info", "{}", "")
                .params
                .is_none()
        );
        assert!(
            native_flow_button("payment_info", "[]", "")
                .params
                .is_none()
        );
        let huge = format!(r#"{{"k":"{}"}}"#, "x".repeat(MAX_BUTTON_PARAMS_BYTES));
        assert!(
            native_flow_button("payment_info", &huge, "")
                .params
                .is_none()
        );
    }
}
