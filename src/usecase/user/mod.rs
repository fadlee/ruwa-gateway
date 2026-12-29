//! `/user/check` and `/user/info` (GOWA `usecase/user.go`).

mod avatar;
mod business;
mod contacts;

pub use avatar::{AvatarQuery, avatar, change_avatar, picture_url};
pub(crate) use business::newsletter_value;
pub use business::{BusinessProfileQuery, ChannelView, HoursRow, business_profile, my_newsletters};
pub use contacts::{my_contacts, my_contacts_detailed, person_contacts};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::send::{must_login, required, resolve_recipient};
use crate::{
    device::DeviceInstance,
    error::{ApiError, ApiResult},
    wa::{
        Jid, Server, jid,
        sdk::{
            PushNameOutcome,
            privacy_settings::{PrivacyCategory, PrivacyValue},
        },
    },
};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct BlockRequest {
    pub phone: String,
}

#[derive(Debug, Serialize)]
pub struct BlocklistItem {
    pub jid: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lid: String,
}

pub async fn block(device: &DeviceInstance, req: BlockRequest) -> ApiResult<Value> {
    let phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &phone)])?;
    let client = must_login(device)?;
    let target = resolve_recipient(&client, &phone).await?;
    client
        .blocking()
        .block(&target)
        .await
        .map_err(ApiError::internal)?;
    let list = my_blocklist(device).await?;
    Ok(json!({ "jids": list }))
}

pub async fn unblock(device: &DeviceInstance, req: BlockRequest) -> ApiResult<Value> {
    let phone = jid::sanitize_phone(&req.phone);
    required(&[("phone", &phone)])?;
    let client = must_login(device)?;
    let target = resolve_recipient(&client, &phone).await?;
    client
        .blocking()
        .unblock(&target)
        .await
        .map_err(ApiError::internal)?;
    let list = my_blocklist(device).await?;
    Ok(json!({ "jids": list }))
}

pub async fn my_blocklist(device: &DeviceInstance) -> ApiResult<Vec<BlocklistItem>> {
    let client = must_login(device)?;
    let entries = client
        .blocking()
        .get_blocklist()
        .await
        .map_err(ApiError::internal)?;
    let mut items: Vec<BlocklistItem> = entries
        .into_iter()
        .map(|e| {
            let j = e.jid.to_non_ad();
            if j.is_lid() {
                BlocklistItem {
                    jid: j.to_string(),
                    lid: j.to_string(),
                }
            } else {
                BlocklistItem {
                    jid: j.to_string(),
                    lid: String::new(),
                }
            }
        })
        .collect();
    items.sort_by(|a, b| a.jid.cmp(&b.jid));
    items.dedup_by(|a, b| a.jid == b.jid);
    Ok(items)
}

#[derive(Debug, Serialize)]
pub struct CheckResponse {
    pub is_on_whatsapp: bool,
}

/// GOWA `IsOnWhatsApp`: non-phone JIDs (groups, LIDs, ...) count as present.
pub async fn check(device: &DeviceInstance, phone: &str) -> ApiResult<CheckResponse> {
    let client = must_login(device)?;
    let parsed = jid::parse_jid(&jid::sanitize_phone(phone)).map_err(ApiError::invalid_jid)?;
    if !jid::is_pn_user(&parsed) {
        return Ok(CheckResponse {
            is_on_whatsapp: true,
        });
    }
    let bare = Jid::pn(parsed.user.trim_start_matches('+'));
    if bare.user.is_empty() {
        return Ok(CheckResponse {
            is_on_whatsapp: false,
        });
    }
    let results = client
        .contacts()
        .is_on_whatsapp(std::slice::from_ref(&bare))
        .await
        .map_err(|e| {
            ApiError::internal(format!("failed to check {} on WhatsApp: {e}", bare.user))
        })?;
    Ok(CheckResponse {
        is_on_whatsapp: results.iter().any(|r| r.is_registered),
    })
}

/// GOWA v10 `InfoResponseDataDevice` (snake_case).
#[derive(Debug, Serialize)]
pub struct InfoDevice {
    pub user: String,
    pub agent: u8,
    pub device: String,
    pub server: String,
    pub ad: String,
}

#[derive(Debug, Serialize)]
pub struct InfoData {
    pub name: String,
    pub verified_name: String,
    pub status: String,
    pub picture_id: String,
    pub devices: Option<Vec<InfoDevice>>,
}

#[derive(Debug, Serialize)]
pub struct InfoResponse {
    pub data: Option<Vec<InfoData>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolved_phone: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub resolved_lid: String,
}

/// GOWA `GetPlatformName`.
pub fn platform_name(device: u16) -> &'static str {
    match device {
        0 => "UNKNOWN",
        1 => "CHROME",
        2 => "FIREFOX",
        3 => "IE",
        4 => "OPERA",
        5 => "SAFARI",
        6 => "EDGE",
        7 => "DESKTOP",
        8 => "IPAD",
        9 => "ANDROID_TABLET",
        10 => "OHANA",
        11 => "ALOHA",
        12 => "CATALINA",
        13 => "TCL_TV",
        14 => "IOS_PHONE",
        15 => "IOS_CATALYST",
        16 => "ANDROID_PHONE",
        17 => "ANDROID_AMBIGUOUS",
        18 => "WEAR_OS",
        19 => "AR_WRIST",
        20 => "AR_DEVICE",
        21 => "UWP",
        22 => "VR",
        _ => "UNKNOWN",
    }
}

fn info_device(j: &Jid) -> InfoDevice {
    InfoDevice {
        user: j.user.to_string(),
        agent: j.agent,
        device: platform_name(j.device).to_owned(),
        server: j.server.as_str().to_owned(),
        ad: format!("{}.{}:{}@{}", j.user, j.agent, j.device, j.server.as_str()),
    }
}

pub async fn info(device: &DeviceInstance, phone: &str) -> ApiResult<InfoResponse> {
    let phone = jid::sanitize_phone(phone);
    required(&[("phone", &phone)])?;
    let client = must_login(device)?;
    let recipient = resolve_recipient(&client, &phone).await?;

    let was_lid = jid::parse_jid(&phone).is_ok_and(|j| j.is_lid());
    let mut response = InfoResponse {
        data: None,
        resolved_phone: String::new(),
        resolved_lid: String::new(),
    };
    if was_lid && jid::is_pn_user(&recipient) {
        response.resolved_phone = recipient.user.to_string();
    }

    let infos = client
        .contacts()
        .get_user_info(std::slice::from_ref(&recipient))
        .await
        .map_err(ApiError::internal)?;
    let devices = client
        .signal()
        .get_user_devices(std::slice::from_ref(&recipient))
        .await
        .unwrap_or_default();

    let mut data = Vec::new();
    for (_, info) in infos {
        if jid::is_pn_user(&recipient)
            && let Some(lid) = &info.lid
        {
            response.resolved_lid = lid.to_non_ad().to_string();
        }
        let devices: Vec<_> = devices.iter().map(info_device).collect();
        data.push(InfoData {
            // Contact names come from chat storage (Fase 3).
            name: String::new(),
            verified_name: info
                .verified_name
                .as_ref()
                .and_then(|v| v.name.clone())
                .unwrap_or_default(),
            status: info.status.unwrap_or_default(),
            picture_id: info.picture_id.unwrap_or_default(),
            devices: (!devices.is_empty()).then_some(devices),
        });
    }
    response.data = (!data.is_empty()).then_some(data);
    Ok(response)
}

/// `GET /user/my/privacy` (GOWA `MyPrivacySetting`).
pub async fn my_privacy(device: &DeviceInstance) -> ApiResult<Value> {
    let client = must_login(device)?;
    let settings = client
        .fetch_privacy_settings()
        .await
        .map_err(ApiError::internal)?;
    Ok(privacy_json(&settings))
}

fn privacy_json(settings: &crate::wa::sdk::privacy_settings::PrivacySettingsResponse) -> Value {
    let value = |category: PrivacyCategory| {
        settings
            .get_value(&category)
            .map(privacy_value)
            .unwrap_or_default()
    };
    json!({
        "group_add": value(PrivacyCategory::GroupAdd),
        "last_seen": value(PrivacyCategory::Last),
        "status": value(PrivacyCategory::Status),
        "profile": value(PrivacyCategory::Profile),
        "read_receipts": value(PrivacyCategory::ReadReceipts),
        "online": value(PrivacyCategory::Online),
        "call_add": value(PrivacyCategory::CallAdd),
        "messages": value(PrivacyCategory::Messages),
        "defense": value(PrivacyCategory::DefenseMode),
        "stickers": value(PrivacyCategory::Other("stickers".into())),
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ChangePrivacyRequest {
    pub setting: String,
    pub value: String,
}

fn parse_privacy_category(setting: &str) -> Option<PrivacyCategory> {
    Some(match setting {
        "group_add" => PrivacyCategory::GroupAdd,
        "last_seen" => PrivacyCategory::Last,
        "status" => PrivacyCategory::Status,
        "profile" => PrivacyCategory::Profile,
        "read_receipts" => PrivacyCategory::ReadReceipts,
        "online" => PrivacyCategory::Online,
        "call_add" => PrivacyCategory::CallAdd,
        "messages" => PrivacyCategory::Messages,
        "defense" => PrivacyCategory::DefenseMode,
        "stickers" => PrivacyCategory::Other("stickers".into()),
        _ => return None,
    })
}

fn parse_privacy_value(value: &str) -> Option<PrivacyValue> {
    Some(match value {
        "all" => PrivacyValue::All,
        "contacts" => PrivacyValue::Contacts,
        "contact_blacklist" => PrivacyValue::ContactBlacklist,
        "contact_allowlist" => PrivacyValue::Other("contact_allowlist".into()),
        "match_last_seen" => PrivacyValue::MatchLastSeen,
        "known" => PrivacyValue::Known,
        "none" => PrivacyValue::None,
        "on_standard" => PrivacyValue::OnStandard,
        "off" => PrivacyValue::Off,
        _ => return None,
    })
}

fn is_allowed_privacy_pair(setting: &str, value: &str) -> bool {
    match setting {
        "group_add" | "last_seen" | "status" | "profile" => {
            matches!(value, "all" | "contacts" | "contact_blacklist" | "none")
        }
        "read_receipts" => matches!(value, "all" | "none"),
        "online" => matches!(value, "all" | "match_last_seen"),
        "call_add" => matches!(value, "all" | "known"),
        "messages" => matches!(value, "all" | "contacts"),
        "defense" => matches!(value, "on_standard" | "off"),
        "stickers" => matches!(value, "contacts" | "contact_allowlist" | "none"),
        _ => false,
    }
}

/// `POST /user/my/privacy` (GOWA v10.10.0 `ChangePrivacySetting`).
pub async fn change_privacy(
    device: &DeviceInstance,
    req: ChangePrivacyRequest,
) -> ApiResult<Value> {
    let setting = req.setting.trim();
    let value = req.value.trim();
    let mut errors = std::collections::BTreeMap::new();
    if setting.is_empty() {
        errors.insert("setting", "cannot be blank".to_owned());
    }
    if value.is_empty() {
        errors.insert("value", "cannot be blank".to_owned());
    }
    crate::usecase::chat::ozzo(errors)?;
    let Some(cat) = parse_privacy_category(setting) else {
        return Err(ApiError::validation(format!(
            "setting: unsupported privacy setting '{setting}'."
        )));
    };
    let Some(val) = parse_privacy_value(value) else {
        return Err(ApiError::validation(format!(
            "value: unsupported privacy value '{value}'."
        )));
    };
    if !is_allowed_privacy_pair(setting, value) {
        return Err(ApiError::validation(format!(
            "value: '{value}' is not allowed for setting '{setting}'."
        )));
    }
    let client = must_login(device)?;
    client
        .set_privacy_setting(cat, val)
        .await
        .map_err(ApiError::internal)?;
    let settings = client
        .fetch_privacy_settings()
        .await
        .map_err(ApiError::internal)?;
    Ok(privacy_json(&settings))
}

#[derive(Debug, Serialize)]
pub struct LidResponse {
    pub lid: String,
    pub pn: String,
}

/// `GET /user/lid` (GOWA v10.10.0 `UserLID`).
pub async fn user_lid(device: &DeviceInstance, phone: &str) -> ApiResult<LidResponse> {
    let phone = jid::sanitize_phone(phone);
    required(&[("phone", &phone)])?;
    let client = must_login(device)?;
    let parsed = jid::parse_jid(&phone).map_err(ApiError::invalid_jid)?;
    if parsed.is_lid() {
        let lid = parsed.to_non_ad();
        let entry = client
            .get_lid_pn_entry(&lid)
            .await
            .map_err(ApiError::internal)?;
        let Some(entry) = entry else {
            return Err(ApiError::new(
                axum::http::StatusCode::NOT_FOUND,
                "NOT_FOUND",
                "LID mapping not found",
            ));
        };
        return Ok(LidResponse {
            lid: lid.to_string(),
            pn: Jid::pn(&*entry.phone_number).to_string(),
        });
    }
    if !jid::is_pn_user(&parsed) {
        return Err(ApiError::invalid_jid(format!(
            "phone {phone} is not a valid user JID"
        )));
    }
    let pn = parsed.to_non_ad();
    if let Ok(Some(entry)) = client.get_lid_pn_entry(&pn).await {
        return Ok(LidResponse {
            lid: Jid::lid(&*entry.lid).to_string(),
            pn: Jid::pn(&*entry.phone_number).to_string(),
        });
    }
    let bare = Jid::pn(pn.user.trim_start_matches('+'));
    let results = client
        .contacts()
        .is_on_whatsapp(std::slice::from_ref(&bare))
        .await
        .map_err(|e| {
            ApiError::new(
                axum::http::StatusCode::SERVICE_UNAVAILABLE,
                "RECIPIENT_LOOKUP_FAILED",
                format!("failed to look up {phone} on WhatsApp: {e}"),
            )
        })?;
    let Some(reg) = results.into_iter().find(|r| r.is_registered) else {
        return Err(ApiError::invalid_jid(format!(
            "Phone {phone} is not on whatsapp"
        )));
    };
    let resolved_pn = reg.jid.to_non_ad();
    if let Ok(Some(entry)) = client.get_lid_pn_entry(&resolved_pn).await {
        return Ok(LidResponse {
            lid: Jid::lid(&*entry.lid).to_string(),
            pn: Jid::pn(&*entry.phone_number).to_string(),
        });
    }
    let infos = client
        .contacts()
        .get_user_info(std::slice::from_ref(&resolved_pn))
        .await
        .map_err(ApiError::internal)?;
    if let Some((_, info)) = infos.into_iter().next()
        && let Some(lid) = info.lid
    {
        return Ok(LidResponse {
            lid: lid.to_non_ad().to_string(),
            pn: resolved_pn.to_string(),
        });
    }
    Err(ApiError::new(
        axum::http::StatusCode::NOT_FOUND,
        "NOT_FOUND",
        "LID mapping not found",
    ))
}

fn privacy_value(value: &PrivacyValue) -> String {
    match value {
        PrivacyValue::All => "all".into(),
        PrivacyValue::Contacts => "contacts".into(),
        PrivacyValue::None => "none".into(),
        PrivacyValue::ContactBlacklist => "contact_blacklist".into(),
        PrivacyValue::MatchLastSeen => "match_last_seen".into(),
        PrivacyValue::Known => "known".into(),
        PrivacyValue::Off => "off".into(),
        PrivacyValue::OnStandard => "on_standard".into(),
        PrivacyValue::Other(other) => other.clone(),
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct PushNameRequest {
    #[serde(default)]
    pub push_name: String,
}

/// `POST /user/pushname` (GOWA `ChangePushName`; no validation there). An empty
/// name is refused by whatsapp-rust and surfaces as a 500.
pub async fn change_push_name(device: &DeviceInstance, req: PushNameRequest) -> ApiResult<()> {
    let client = must_login(device)?;
    let outcome = client
        .profile()
        .set_push_name(&req.push_name)
        .await
        .map_err(ApiError::internal)?;
    // GOWA returns the app-state error; the name is only half applied then.
    if let PushNameOutcome::SyncPending { source } = outcome {
        return Err(ApiError::internal(source));
    }
    Ok(())
}

#[derive(Debug, Default, Deserialize)]
pub struct AboutRequest {
    #[serde(default)]
    pub about: String,
}

/// `POST /user/about` (GOWA v10.5.0 `ChangeAbout`): the profile About text,
/// trimmed, 1–139 characters; validated before the login check.
pub async fn change_about(device: &DeviceInstance, req: AboutRequest) -> ApiResult<()> {
    let about = req.about.trim();
    let mut errors = std::collections::BTreeMap::new();
    let len = about.chars().count();
    if len == 0 {
        errors.insert("about", "cannot be blank".to_owned());
    } else if len > 139 {
        errors.insert("about", "the length must be between 1 and 139".to_owned());
    }
    crate::usecase::chat::ozzo(errors)?;
    let client = must_login(device)?;
    client
        .profile()
        .set_status_text(about)
        .await
        .map_err(ApiError::internal)
}

/// `DELETE /user/avatar` (GOWA v10.6.0 `RemoveAvatar`): remove this
/// account's profile photo.
pub async fn remove_avatar(device: &DeviceInstance) -> ApiResult<()> {
    let client = must_login(device)?;
    client
        .profile()
        .remove_profile_picture()
        .await
        .map(|_| ())
        .map_err(ApiError::internal)
}

#[derive(Debug, Default, Deserialize)]
pub struct SubscribeRequest {
    #[serde(default)]
    pub phone: String,
}

/// `POST /user/presence/subscribe` (GOWA `SubscribePresence`): individual users
/// only; a group or newsletter JID is refused instead of a false success.
pub async fn subscribe_presence(
    device: &DeviceInstance,
    req: SubscribeRequest,
) -> ApiResult<Value> {
    required(&[("phone", req.phone.trim())])?;
    let client = must_login(device)?;
    let phone = jid::sanitize_phone(req.phone.trim());
    let target = resolve_recipient(&client, &phone).await?;
    if target.server != Server::Pn {
        return Err(ApiError::invalid_jid(format!(
            "presence subscription requires a user phone number, got non-user JID {}",
            target.to_non_ad()
        )));
    }
    client
        .presence()
        .subscribe(target.clone())
        .await
        .map_err(ApiError::internal)?;
    Ok(json!({ "subscribed": true, "jid": target.to_non_ad().to_string() }))
}

#[cfg(test)]
mod tests {
    use axum::http::StatusCode;

    use super::{
        avatar::{Fetched, combine, parse_flag},
        contacts::{non_blank, person_contacts},
        *,
    };
    use crate::{storage::chat::Contact, wa::sdk::ProfilePicture};

    #[test]
    fn ad_string_like_whatsmeow() {
        let j: Jid = "628123:3@s.whatsapp.net".parse().unwrap();
        let d = info_device(&j);
        assert_eq!(d.ad, "628123.0:3@s.whatsapp.net");
        assert_eq!(d.device, "IE");
        let v = serde_json::to_value(&d).unwrap();
        assert!(v.get("user").is_some() && v.get("ad").is_some());
    }

    fn contact(jid: &str, full: &str) -> Contact {
        Contact {
            jid: jid.into(),
            full_name: full.into(),
            ..Default::default()
        }
    }

    #[test]
    fn person_contacts_filter_dedupe_and_sort() {
        let all = [
            contact("628222@s.whatsapp.net", "Bob"),
            contact("628111:5@s.whatsapp.net", "Alice device 5"),
            contact("628111:2@s.whatsapp.net", "Alice device 2"),
            contact("628111@s.whatsapp.net", "Alice"),
            contact("999@lid", "Lid person"),
            contact("1203@g.us", "A group"),
            contact("status@broadcast", "Broadcast"),
            contact("13135550123@s.whatsapp.net", "Meta AI"),
            contact("not a jid", "Junk"),
        ];
        let rows = person_contacts(&all);
        let keys: Vec<_> = rows.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            ["628111@s.whatsapp.net", "628222@s.whatsapp.net", "999@lid"]
        );
        // The bare key beats any device-suffixed one.
        assert_eq!(rows[0].1.full_name, "Alice");

        let no_bare = [
            contact("628111:5@s.whatsapp.net", "five"),
            contact("628111:2@s.whatsapp.net", "two"),
        ];
        assert_eq!(person_contacts(&no_bare)[0].1.full_name, "two");
    }

    #[test]
    fn privacy_values_use_wire_names() {
        assert_eq!(
            privacy_value(&PrivacyValue::ContactBlacklist),
            "contact_blacklist"
        );
        assert_eq!(privacy_value(&PrivacyValue::All), "all");
        assert_eq!(privacy_value(&PrivacyValue::Other("x".into())), "x");
        assert_eq!(non_blank("  "), None);
        assert_eq!(non_blank(" a "), Some(" a "));
    }

    fn pic(id: &str) -> ProfilePicture {
        ProfilePicture {
            id: id.into(),
            url: format!("https://pps/{id}"),
            direct_path: None,
            hash: None,
        }
    }

    #[test]
    fn avatar_flags_like_strconv_parse_bool() {
        assert!(parse_flag("f", "true").unwrap());
        assert!(parse_flag("f", "T").unwrap());
        assert!(parse_flag("f", "1").unwrap());
        assert!(!parse_flag("f", "").unwrap());
        assert!(!parse_flag("f", "False").unwrap());
        assert_eq!(
            parse_flag("f", "yes").unwrap_err().code,
            "INTERNAL_SERVER_ERROR"
        );
    }

    #[test]
    fn avatar_errors_use_gowa_codes() {
        let hidden = Fetched::Hidden.into_result().unwrap_err();
        assert_eq!(
            (hidden.status, hidden.code.as_str(), hidden.message.as_str()),
            (
                StatusCode::FORBIDDEN,
                "AVATAR_HIDDEN",
                "the user has hidden their profile picture from you"
            )
        );
        let unset = Fetched::NotSet.into_result().unwrap_err();
        assert_eq!(unset.status, StatusCode::NOT_FOUND);
        assert_eq!(unset.code, "AVATAR_NOT_SET");
        let slow = Fetched::Timeout.into_result().unwrap_err();
        assert_eq!(
            (slow.status, slow.code.as_str(), slow.message.as_str()),
            (
                StatusCode::REQUEST_TIMEOUT,
                "CONTEXT_ERROR",
                "Error timeout get avatar!"
            )
        );
        assert_eq!(
            Fetched::Failed("boom".into())
                .into_result()
                .unwrap_err()
                .message,
            "boom"
        );
    }

    #[test]
    fn community_fallback_only_classifies_when_both_agree() {
        assert_eq!(
            combine(Fetched::NotSet, Fetched::Found(pic("1")))
                .unwrap()
                .id,
            "1"
        );
        assert_eq!(
            combine(Fetched::NotSet, Fetched::NotSet).unwrap_err().code,
            "AVATAR_NOT_SET"
        );
        assert_eq!(
            combine(Fetched::Hidden, Fetched::Hidden).unwrap_err().code,
            "AVATAR_HIDDEN"
        );
        // Disagreement: the fallback's error, unclassified (a plain 500).
        let mixed = combine(Fetched::Hidden, Fetched::NotSet).unwrap_err();
        assert_eq!(mixed.code, "INTERNAL_SERVER_ERROR");
        assert_eq!(
            mixed.message,
            "that user or group does not have a profile picture"
        );
        assert_eq!(
            combine(Fetched::NotSet, Fetched::Timeout).unwrap_err().code,
            "CONTEXT_ERROR"
        );
    }
}
