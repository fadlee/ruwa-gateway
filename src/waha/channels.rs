//! Channels (newsletters) in WAHA shapes, after GOWS `toChannel` and WAHA
//! `ChannelsInfoServiceCore` (the search filter lists).

use serde_json::{Value, json};

use super::ids;
use crate::wa::{
    channel_query,
    sdk::{NewsletterMetadata, NewsletterRole, NewsletterVerification},
};

/// WAHA `getChannelInviteLink`.
pub fn invite_link(code: &str) -> String {
    format!("https://whatsapp.com/channel/{code}")
}

/// WAHA `parseChannelInviteLink`: the last path segment, without query
/// string or hash.
pub fn invite_code(link: &str) -> String {
    let path = link.split(['?', '#']).next().unwrap_or_default();
    path.rsplit('/').next().unwrap_or_default().to_owned()
}

/// A media direct path (`/v/t62…`) as a full URL (`getUrlFromDirectPath`).
fn media_url(path: Option<&str>) -> Option<String> {
    let path = path.filter(|p| !p.is_empty())?;
    Some(if path.starts_with('/') {
        format!("https://mmg.whatsapp.net{path}")
    } else {
        path.to_owned()
    })
}

pub fn role_name(role: Option<&NewsletterRole>) -> &'static str {
    match role {
        Some(NewsletterRole::Owner) => "OWNER",
        Some(NewsletterRole::Admin) => "ADMIN",
        Some(NewsletterRole::Subscriber) => "SUBSCRIBER",
        _ => "GUEST",
    }
}

/// `Channel` (GOWS `toChannel`).
pub fn channel_json(n: &NewsletterMetadata) -> Value {
    json!({
        "id": ids::to_cus(&n.jid.to_string()),
        "name": n.name,
        "description": n.description,
        "invite": invite_link(n.invite_code.as_deref().unwrap_or_default()),
        "picture": media_url(n.picture_url.as_deref()),
        "preview": media_url(n.preview_url.as_deref()),
        "verified": matches!(n.verification, NewsletterVerification::Verified),
        "role": role_name(n.role.as_ref()),
        "subscribersCount": n.subscriber_count,
    })
}

/// `ChannelListResult` (GOWS `channelsRawDataToResponse`) from one raw directory
/// page. `None` when WhatsApp sent something else.
pub fn list_result(data: &Value) -> Option<Value> {
    let page = data.as_object()?.values().next()?;
    let info = &page["page_info"];
    let flag = |key: &str| info[key].as_bool().unwrap_or(false);
    let channels: Vec<Value> = page["result"]
        .as_array()?
        .iter()
        .filter_map(channel_query::public_metadata)
        .map(|m| {
            // `ChannelPublicInfo` is a `Channel` without the viewer's role.
            let mut channel = channel_json(&m);
            channel.as_object_mut().map(|c| c.remove("role"));
            channel
        })
        .collect();
    Some(json!({
        "page": {
            "startCursor": info["startCursor"].as_str(),
            "endCursor": info["endCursor"].as_str(),
            "hasNextPage": flag("hasNextPage"),
            "hasPreviousPage": flag("hasPreviousPage"),
        },
        "channels": channels,
    }))
}

/// `ChannelMessage.reactions`: counts by emoji. (WAHA sorts the keys by
/// count; a JSON object's key order carries no meaning, ours is by key.)
pub fn reactions_json(counts: &[(String, u64)]) -> Value {
    Value::Object(
        counts
            .iter()
            .map(|(code, count)| (code.clone(), json!(count)))
            .collect(),
    )
}

/// WAHA `ViewsByValue`.
pub const VIEWS: [(&str, &str); 4] = [
    ("RECOMMENDED", "Explore"),
    ("TRENDING", "Most Active"),
    ("POPULAR", "Popular"),
    ("NEW", "New"),
];

/// WAHA `CategoriesByValue`.
pub const CATEGORIES: [(&str, &str); 12] = [
    ("BUSINESS", "Business"),
    ("ENTERTAINMENT", "Entertainment"),
    ("LIFESTYLE", "Lifestyle"),
    ("NEWS", "News & Information"),
    ("ORGANIZATIONS", "Organizations"),
    ("PEOPLE", "People"),
    ("SPORTS", "Sports"),
    ("SPECIAL_EVENTS", "Special Events"),
    ("SPECIAL_EVENTS_2", "Special Events 2"),
    ("SPECIAL_EVENTS_3", "Special Events 3"),
    ("SPECIAL_EVENTS_4", "Special Events 4"),
    ("SPECIAL_EVENTS_5", "Special Events 5"),
];

/// WAHA `CountriesByCode` (`channels.countries.ts`).
pub const COUNTRIES: [(&str, &str); 263] = [
    ("AC", "Ascension Island"),
    ("AD", "Andorra"),
    ("AE", "United Arab Emirates"),
    ("AF", "Afghanistan"),
    ("AG", "Antigua and Barbuda"),
    ("AI", "Anguilla"),
    ("AL", "Albania"),
    ("AM", "Armenia"),
    ("AO", "Angola"),
    ("AQ", "Antarctica"),
    ("AR", "Argentina"),
    ("AS", "American Samoa"),
    ("AT", "Austria"),
    ("AU", "Australia"),
    ("AW", "Aruba"),
    ("AX", "Åland Islands"),
    ("AZ", "Azerbaijan"),
    ("BA", "Bosnia and Herzegovina"),
    ("BB", "Barbados"),
    ("BD", "Bangladesh"),
    ("BE", "Belgium"),
    ("BF", "Burkina Faso"),
    ("BG", "Bulgaria"),
    ("BH", "Bahrain"),
    ("BI", "Burundi"),
    ("BJ", "Benin"),
    ("BL", "Saint Barthélemy"),
    ("BM", "Bermuda"),
    ("BN", "Brunei Darussalam"),
    ("BO", "Bolivia"),
    ("BQ", "Bonaire, Sint Eustatius and Saba"),
    ("BR", "Brazil"),
    ("BS", "Bahamas"),
    ("BT", "Bhutan"),
    ("BV", "Bouvet Island"),
    ("BW", "Botswana"),
    ("BY", "Belarus"),
    ("BZ", "Belize"),
    ("CA", "Canada"),
    ("CC", "Cocos (Keeling) Islands"),
    ("CD", "Congo - Kinshasa"),
    ("CF", "Central African Republic"),
    ("CG", "Congo - Brazzaville"),
    ("CH", "Switzerland"),
    ("CI", "Côte d’Ivoire"),
    ("CK", "Cook Islands"),
    ("CL", "Chile"),
    ("CM", "Cameroon"),
    ("CN", "China"),
    ("CO", "Colombia"),
    ("CP", "Clipperton Island"),
    ("CR", "Costa Rica"),
    ("CU", "Cuba"),
    ("CV", "Cabo Verde"),
    ("CW", "Curaçao"),
    ("CX", "Christmas Island"),
    ("CY", "Cyprus"),
    ("CZ", "Czechia"),
    ("DE", "Germany"),
    ("DG", "Diego Garcia"),
    ("DJ", "Djibouti"),
    ("DK", "Denmark"),
    ("DM", "Dominica"),
    ("DO", "Dominican Republic"),
    ("DZ", "Algeria"),
    ("EA", "Ceuta and Melilla"),
    ("EC", "Ecuador"),
    ("EE", "Estonia"),
    ("EG", "Egypt"),
    ("EH", "Western Sahara"),
    ("ER", "Eritrea"),
    ("ES", "Spain"),
    ("ET", "Ethiopia"),
    ("EU", "European Union"),
    ("EZ", "Eurozone"),
    ("FI", "Finland"),
    ("FJ", "Fiji"),
    ("FK", "Falkland Islands"),
    ("FM", "Federated States of Micronesia"),
    ("FO", "Faroe Islands"),
    ("FR", "France"),
    ("GA", "Gabon"),
    ("GB", "United Kingdom"),
    ("GD", "Grenada"),
    ("GE", "Georgia"),
    ("GF", "French Guiana"),
    ("GG", "Guernsey"),
    ("GH", "Ghana"),
    ("GI", "Gibraltar"),
    ("GL", "Greenland"),
    ("GM", "Gambia"),
    ("GN", "Guinea"),
    ("GP", "Guadeloupe"),
    ("GQ", "Equatorial Guinea"),
    ("GR", "Greece"),
    ("GS", "South Georgia and South Sandwich Islands"),
    ("GT", "Guatemala"),
    ("GU", "Guam"),
    ("GW", "Guinea-Bissau"),
    ("GY", "Guyana"),
    ("HK", "Hong Kong (SAR)"),
    ("HM", "Heard Island and McDonald Islands"),
    ("HN", "Honduras"),
    ("HR", "Croatia"),
    ("HT", "Haiti"),
    ("HU", "Hungary"),
    ("IC", "Canary Islands"),
    ("ID", "Indonesia"),
    ("IE", "Ireland"),
    ("IL", "Israel"),
    ("IM", "Isle of Man"),
    ("IN", "India"),
    ("IO", "British Indian Ocean Territory"),
    ("IQ", "Iraq"),
    ("IR", "Iran"),
    ("IS", "Iceland"),
    ("IT", "Italy"),
    ("JE", "Jersey"),
    ("JM", "Jamaica"),
    ("JO", "Jordan"),
    ("JP", "Japan"),
    ("KE", "Kenya"),
    ("KG", "Kyrgyzstan"),
    ("KH", "Cambodia"),
    ("KI", "Kiribati"),
    ("KM", "Comoros"),
    ("KN", "Saint Kitts and Nevis"),
    ("KP", "North Korea"),
    ("KR", "South Korea"),
    ("KW", "Kuwait"),
    ("KY", "Cayman Islands"),
    ("KZ", "Kazakhstan"),
    ("LA", "Laos"),
    ("LB", "Lebanon"),
    ("LC", "Saint Lucia"),
    ("LI", "Liechtenstein"),
    ("LK", "Sri Lanka"),
    ("LR", "Liberia"),
    ("LS", "Lesotho"),
    ("LT", "Lithuania"),
    ("LU", "Luxembourg"),
    ("LV", "Latvia"),
    ("LY", "Libya"),
    ("MA", "Morocco"),
    ("MC", "Monaco"),
    ("MD", "Moldova"),
    ("ME", "Montenegro"),
    ("MF", "Saint Martin"),
    ("MG", "Madagascar"),
    ("MH", "Marshall Islands"),
    ("MK", "North Macedonia"),
    ("ML", "Mali"),
    ("MM", "Myanmar (Burma)"),
    ("MN", "Mongolia"),
    ("MO", "Macau (SAR)"),
    ("MP", "Northern Mariana Islands"),
    ("MQ", "Martinique"),
    ("MR", "Mauritania"),
    ("MS", "Montserrat"),
    ("MT", "Malta"),
    ("MU", "Mauritius"),
    ("MV", "Maldives"),
    ("MW", "Malawi"),
    ("MX", "Mexico"),
    ("MY", "Malaysia"),
    ("MZ", "Mozambique"),
    ("NA", "Namibia"),
    ("NC", "New Caledonia"),
    ("NE", "Niger"),
    ("NF", "Norfolk Island"),
    ("NG", "Nigeria"),
    ("NI", "Nicaragua"),
    ("NL", "Netherlands"),
    ("NO", "Norway"),
    ("NP", "Nepal"),
    ("NR", "Nauru"),
    ("NU", "Niue"),
    ("NZ", "New Zealand"),
    ("OM", "Oman"),
    ("PA", "Panama"),
    ("PE", "Peru"),
    ("PF", "French Polynesia"),
    ("PG", "Papua New Guinea"),
    ("PH", "Philippines"),
    ("PK", "Pakistan"),
    ("PL", "Poland"),
    ("PM", "Saint Pierre and Miquelon"),
    ("PN", "Pitcairn Islands"),
    ("PR", "Puerto Rico"),
    ("PS", "Palestinian Territories"),
    ("PT", "Portugal"),
    ("PW", "Palau"),
    ("PY", "Paraguay"),
    ("QA", "Qatar"),
    ("QO", "Outlying Oceania"),
    ("RE", "Réunion"),
    ("RO", "Romania"),
    ("RS", "Serbia"),
    ("RU", "Russia"),
    ("RW", "Rwanda"),
    ("SA", "Saudi Arabia"),
    ("SB", "Solomon Islands"),
    ("SC", "Seychelles"),
    ("SD", "Sudan"),
    ("SE", "Sweden"),
    ("SG", "Singapore"),
    ("SH", "Saint Helena"),
    ("SI", "Slovenia"),
    ("SJ", "Svalbard and Jan Mayen"),
    ("SK", "Slovakia"),
    ("SL", "Sierra Leone"),
    ("SM", "San Marino"),
    ("SN", "Senegal"),
    ("SO", "Somalia"),
    ("SR", "Suriname"),
    ("SS", "South Sudan"),
    ("ST", "São Tomé and Príncipe"),
    ("SV", "El Salvador"),
    ("SX", "Sint Maarten"),
    ("SY", "Syria"),
    ("SZ", "Eswatini"),
    ("TA", "Tristan da Cunha"),
    ("TC", "Turks and Caicos Islands"),
    ("TD", "Chad"),
    ("TF", "French Southern Territories"),
    ("TG", "Togo"),
    ("TH", "Thailand"),
    ("TJ", "Tajikistan"),
    ("TK", "Tokelau"),
    ("TL", "Timor-Leste"),
    ("TM", "Turkmenistan"),
    ("TN", "Tunisia"),
    ("TO", "Tonga"),
    ("TR", "Turkey"),
    ("TT", "Trinidad and Tobago"),
    ("TV", "Tuvalu"),
    ("TW", "Taiwan"),
    ("TZ", "Tanzania"),
    ("UA", "Ukraine"),
    ("UG", "Uganda"),
    ("US", "United States"),
    ("UY", "Uruguay"),
    ("UZ", "Uzbekistan"),
    ("VA", "Vatican City"),
    ("VN", "Vietnam"),
    ("VU", "Vanuatu"),
    ("YE", "Yemen"),
    ("ZA", "South Africa"),
    ("ZM", "Zambia"),
    ("ZW", "Zimbabwe"),
    ("UM", "United States Minor Outlying Islands"),
    ("UN", "United Nations"),
    ("VC", "Saint Vincent and the Grenadines"),
    ("VE", "Venezuela"),
    ("VG", "Virgin Islands (UK)"),
    ("VI", "Virgin Islands (US)"),
    ("WF", "Wallis and Futuna"),
    ("WS", "Samoa"),
    ("XA", "Pseudo-accents"),
    ("XB", "Pseudo-Bidi"),
    ("XK", "Kosovo"),
    ("YT", "Mayotte"),
    ("ZZ", "Unknown region"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invite_links_and_reactions() {
        assert_eq!(
            invite_code("https://www.whatsapp.com/channel/0029Va4K?utm=1#x"),
            "0029Va4K"
        );
        assert_eq!(invite_code("0029Va4K"), "0029Va4K");
        assert_eq!(invite_link("abc"), "https://whatsapp.com/channel/abc");
        assert_eq!(
            media_url(Some("/v/t62/x")).as_deref(),
            Some("https://mmg.whatsapp.net/v/t62/x")
        );
        let r = reactions_json(&[("👍".into(), 1), ("❤️".into(), 5)]);
        assert_eq!(r, json!({"👍": 1, "❤️": 5}));
        assert_eq!(role_name(None), "GUEST");
    }
}
