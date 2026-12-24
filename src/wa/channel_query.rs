//! Channel queries whatsapp-rust has no helper for: counter updates (whatsmeow
//! `GetNewsletterMessageUpdates`) and the public directory (GOWA
//! `newsletter_directory.go`).

use serde_json::{Value, json};
use whatsapp_rust::{
    MexError, NodeBuilder, mex_operation,
    prelude::Client,
    request::InfoQuery,
    wacore::iq::mex_operations::{
        fetch_newsletter_directory_list, fetch_newsletter_directory_search_results,
    },
    wacore_binary::{NodeContent, NodeRef},
};

use super::Jid;

/// Counters of one channel message. Missing attributes stay empty.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counters {
    pub server_id: u64,
    pub message_id: String,
    pub kind: String,
    /// Unix seconds, 0 when absent.
    pub timestamp: i64,
    pub views: u64,
    pub forwards: u64,
    pub reactions: Vec<(String, u64)>,
}

/// Counters of the messages after server ID `after`. WhatsApp does not answer
/// at all without `after`, so it is not optional.
pub async fn message_updates(
    client: &Client,
    channel: &Jid,
    count: u32,
    after: u64,
    since: Option<i64>,
) -> Result<Vec<Counters>, String> {
    let mut node = NodeBuilder::new("message_updates")
        .attr("count", count.to_string())
        .attr("after", after.to_string());
    if let Some(since) = since {
        node = node.attr("since", since.to_string());
    }
    let content = NodeContent::Nodes(vec![node.build()]);
    let response = client
        .send_iq(InfoQuery::get("newsletter", channel.clone(), Some(content)))
        .await
        .map_err(|e| e.to_string())?;
    parse_updates(response.get())
}

fn parse_updates(response: &NodeRef<'_>) -> Result<Vec<Counters>, String> {
    let messages = response
        .get_optional_child("message_updates")
        .and_then(|n| n.get_optional_child("messages"))
        .ok_or("missing <messages> in newsletter response")?;
    let rows = messages.children().unwrap_or_default();
    Ok(rows
        .iter()
        .filter(|n| n.tag.as_ref() == "message")
        .map(counters)
        .collect())
}

fn counters(node: &NodeRef<'_>) -> Counters {
    let text = |key: &str| {
        node.get_attr(key)
            .map(|v| v.as_str().into_owned())
            .unwrap_or_default()
    };
    let count = |n: &NodeRef<'_>| {
        n.get_attr("count")
            .and_then(|v| v.as_str().parse().ok())
            .unwrap_or(0)
    };
    let child = |tag: &str| node.get_optional_child(tag).map(count).unwrap_or(0);
    let reactions = node
        .get_optional_child("reactions")
        .and_then(|n| n.children())
        .unwrap_or_default()
        .iter()
        .filter_map(|r| Some((r.get_attr("code")?.as_str().into_owned(), count(r))))
        .collect();
    Counters {
        server_id: text("server_id").parse().unwrap_or(0),
        message_id: text("id"),
        kind: text("type"),
        timestamp: text("t").parse().unwrap_or(0),
        views: child("views_count"),
        forwards: child("forwards_count"),
        reactions,
    }
}

/// What to list from the public channel directory.
#[derive(Debug, Clone, Default)]
pub struct DirectoryQuery {
    /// Searches by name when not empty; `view` and `countries` are then unused.
    pub search: String,
    pub view: String,
    pub countries: Vec<String>,
    pub categories: Vec<String>,
    pub limit: i64,
    /// Opaque `endCursor` of the previous page.
    pub cursor: String,
}

/// GraphQL variables of a directory query. Built by hand because the SDK's
/// generated type declares `country_codes` as one string, not a list.
fn directory_variables(q: &DirectoryQuery) -> Value {
    let mut input = json!({ "limit": q.limit });
    if !q.cursor.is_empty() {
        input["start_cursor"] = q.cursor.clone().into();
    }
    if q.search.is_empty() {
        input["view"] = q.view.clone().into();
        input["filters"] = json!({
            "country_codes": q.countries,
            "categories": q.categories,
        });
    } else {
        input["search_text"] = q.search.clone().into();
        input["categories"] = q.categories.clone().into();
    }
    json!({ "input": input, "fetch_status_metadata": false })
}

/// One raw directory page: `{"<query name>": {"result": […], "page_info": {…}}}`.
pub async fn directory(client: &Client, q: &DirectoryQuery) -> Result<Value, MexError> {
    let variables = directory_variables(q);
    let request = if q.search.is_empty() {
        mex_operation!(fetch_newsletter_directory_list).raw_request(variables)
    } else {
        mex_operation!(fetch_newsletter_directory_search_results).raw_request(variables)
    };
    let response = client.mex().execute(request).await?;
    Ok(response.data.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_counter_updates() {
        let reaction = |code: &str, n: &str| {
            NodeBuilder::new("reaction")
                .attr("code", code)
                .attr("count", n)
                .build()
        };
        let full = NodeBuilder::new("message")
            .attr("server_id", "1828")
            .attr("id", "3A74")
            .attr("type", "text")
            .attr("t", "1700000000")
            .children([
                NodeBuilder::new("views_count").attr("count", "10").build(),
                NodeBuilder::new("forwards_count")
                    .attr("count", "3")
                    .build(),
                NodeBuilder::new("reactions")
                    .children([reaction("👍", "5"), reaction("❤️", "2")])
                    .build(),
            ])
            .build();
        let bare = NodeBuilder::new("message").attr("server_id", "7").build();
        let messages = NodeBuilder::new("messages").children([full, bare]).build();
        let iq = NodeBuilder::new("iq")
            .children([NodeBuilder::new("message_updates")
                .children([messages])
                .build()])
            .build();
        assert_eq!(
            parse_updates(&iq.as_node_ref()).unwrap(),
            [
                Counters {
                    server_id: 1828,
                    message_id: "3A74".into(),
                    kind: "text".into(),
                    timestamp: 1_700_000_000,
                    views: 10,
                    forwards: 3,
                    reactions: vec![("👍".into(), 5), ("❤️".into(), 2)],
                },
                Counters {
                    server_id: 7,
                    ..Default::default()
                },
            ]
        );

        let empty = NodeBuilder::new("iq")
            .children([NodeBuilder::new("message_updates")
                .children([NodeBuilder::new("messages").build()])
                .build()])
            .build();
        assert_eq!(parse_updates(&empty.as_node_ref()).unwrap(), []);
        assert!(parse_updates(&NodeBuilder::new("iq").build().as_node_ref()).is_err());
    }

    #[test]
    fn directory_variables_like_gowa() {
        let browse = DirectoryQuery {
            view: "POPULAR".into(),
            countries: vec!["ID".into(), "BR".into()],
            limit: 25,
            ..Default::default()
        };
        assert_eq!(
            directory_variables(&browse),
            json!({
                "input": {
                    "limit": 25,
                    "view": "POPULAR",
                    "filters": {"country_codes": ["ID", "BR"], "categories": []},
                },
                "fetch_status_metadata": false,
            })
        );
        let search = DirectoryQuery {
            search: "news".into(),
            categories: vec!["SPORTS".into()],
            limit: 5,
            cursor: " A+/=%25 ".into(),
            ..browse
        };
        assert_eq!(
            directory_variables(&search),
            json!({
                "input": {
                    "limit": 5,
                    "start_cursor": " A+/=%25 ",
                    "search_text": "news",
                    "categories": ["SPORTS"],
                },
                "fetch_status_metadata": false,
            })
        );
    }
}
