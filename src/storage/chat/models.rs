//! SQLite schema tables and row/filter models for chat storage.

use diesel::prelude::*;

diesel::table! {
    chats (jid, device_id) {
        jid -> Text,
        device_id -> Text,
        name -> Text,
        last_message_time -> BigInt,
        ephemeral_expiration -> Integer,
        archived -> Bool,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    messages (id, chat_jid, device_id) {
        id -> Text,
        chat_jid -> Text,
        device_id -> Text,
        sender -> Text,
        content -> Text,
        timestamp -> BigInt,
        is_from_me -> Bool,
        media_type -> Text,
        call_metadata -> Text,
        filename -> Text,
        url -> Text,
        direct_path -> Text,
        media_key -> Nullable<Binary>,
        file_sha256 -> Nullable<Binary>,
        file_enc_sha256 -> Nullable<Binary>,
        file_length -> BigInt,
        referral_metadata -> Text,
        context_metadata -> Text,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    message_reactions (message_id, reactor_jid, device_id) {
        message_id -> Text,
        chat_jid -> Text,
        device_id -> Text,
        reactor_jid -> Text,
        emoji -> Text,
        is_from_me -> Bool,
        reaction_timestamp -> BigInt,
        created_at -> BigInt,
        updated_at -> BigInt,
    }
}

diesel::table! {
    message_edits (original_message_id, edit_event_id, device_id) {
        original_message_id -> Text,
        edit_event_id -> Text,
        chat_jid -> Text,
        device_id -> Text,
        editor -> Text,
        previous_content -> Text,
        new_content -> Text,
        edited_at -> BigInt,
        created_at -> BigInt,
    }
}

diesel::table! {
    contacts (device_id, jid) {
        device_id -> Text,
        jid -> Text,
        first_name -> Text,
        full_name -> Text,
        push_name -> Text,
        business_name -> Text,
        updated_at -> BigInt,
    }
}

diesel::allow_tables_to_appear_in_same_query!(
    chats,
    messages,
    message_reactions,
    message_edits,
    contacts
);

/// Query cap GOWA applies to `limit`.
pub const MAX_LIMIT: i64 = 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Queryable, Selectable)]
#[diesel(table_name = chats)]
pub struct Chat {
    pub jid: String,
    pub device_id: String,
    pub name: String,
    pub last_message_time: i64,
    pub ephemeral_expiration: i32,
    pub archived: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Queryable, Selectable)]
#[diesel(table_name = messages)]
pub struct Message {
    pub id: String,
    pub chat_jid: String,
    pub device_id: String,
    pub sender: String,
    pub content: String,
    pub timestamp: i64,
    pub is_from_me: bool,
    pub media_type: String,
    pub call_metadata: String,
    pub filename: String,
    pub url: String,
    pub direct_path: String,
    pub media_key: Option<Vec<u8>>,
    pub file_sha256: Option<Vec<u8>>,
    pub file_enc_sha256: Option<Vec<u8>>,
    pub file_length: i64,
    pub referral_metadata: String,
    pub context_metadata: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Message {
    /// GOWA skips rows with neither text nor media.
    pub(super) fn is_empty(&self) -> bool {
        self.content.is_empty() && self.media_type.is_empty()
    }
}

/// A message with its reactions, as list queries return it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageWithReactions {
    pub message: Message,
    pub reactions: Vec<Reaction>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Queryable, Selectable, Insertable)]
#[diesel(table_name = message_reactions)]
pub struct Reaction {
    pub message_id: String,
    pub chat_jid: String,
    pub device_id: String,
    pub reactor_jid: String,
    pub emoji: String,
    pub is_from_me: bool,
    pub reaction_timestamp: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Queryable, Selectable, Insertable)]
#[diesel(table_name = message_edits)]
pub struct MessageEdit {
    pub original_message_id: String,
    pub edit_event_id: String,
    pub chat_jid: String,
    pub device_id: String,
    pub editor: String,
    pub previous_content: String,
    pub new_content: String,
    pub edited_at: i64,
    pub created_at: i64,
}

/// whatsmeow `ContactInfo` (minus `Found`: a stored row is found).
#[derive(Debug, Clone, Default, PartialEq, Eq, Queryable, Selectable)]
#[diesel(table_name = contacts)]
pub struct Contact {
    pub device_id: String,
    pub jid: String,
    pub first_name: String,
    pub full_name: String,
    pub push_name: String,
    pub business_name: String,
    pub updated_at: i64,
}

/// Which name a contact update sets.
#[derive(Debug, Clone)]
pub enum ContactName {
    /// App-state contact action (address book entry).
    Saved {
        first: String,
        full: String,
    },
    Push(String),
    Business(String),
}

/// GOWA `ChatFilter`.
#[derive(Debug, Clone, Default)]
pub struct ChatFilter {
    pub device_id: String,
    pub limit: i64,
    pub offset: i64,
    pub search_name: String,
    pub has_media: bool,
    pub archived: Option<bool>,
    /// Only these chat JIDs (the `label_id` filter).
    pub jids: Option<Vec<String>>,
}

/// GOWA `MessageFilter`.
#[derive(Debug, Clone, Default)]
pub struct MessageFilter {
    pub device_id: String,
    pub chat_jid: String,
    pub limit: i64,
    pub offset: i64,
    pub start_time: Option<i64>,
    pub end_time: Option<i64>,
    pub media_only: bool,
    pub is_from_me: Option<bool>,
}

/// Outcome of [`ChatStore::apply_edit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditOutcome {
    Applied,
    /// The editor is not the author, or the original is unknown and the
    /// edit came from a peer (GOWA refuses to create a stub for it).
    Rejected,
}
