//! `events::Resolver` backed by a live WhatsApp client's LID store and media downloader.

use std::sync::Arc;

use super::{MediaSettings, own_jid};
use crate::{
    device::{self, instance::DeviceInstance},
    events::{IncomingMessage, MediaRef, Resolver},
    storage::chat::{ChatStore, PollDefinition, PollOption},
    usecase::names,
    wa::{Jid, proto, sdk::prelude::Client},
};

/// `Resolver` backed by a live client's LID store and identity.
pub struct ClientResolver {
    client: Arc<Client>,
    media: MediaSettings,
    chats: ChatStore,
    partition: String,
}

impl ClientResolver {
    pub(super) fn new(client: Arc<Client>, media: MediaSettings, device: &DeviceInstance) -> Self {
        Self {
            client,
            media,
            chats: device.chats().clone(),
            partition: device.storage_partition(),
        }
    }
}

impl ClientResolver {
    /// The other address of a user: PN for a LID and LID for a PN.
    async fn alternate(&self, jid: &Jid) -> Option<Jid> {
        let bare = jid.to_non_ad();
        if bare.is_lid() {
            return self.pn_for_lid(&bare).await;
        }
        let entry = self.client.get_lid_pn_entry(&bare).await.ok().flatten()?;
        Some(Jid::lid(&*entry.lid))
    }
}

/// A stored poll that can open votes: its author and secret are known.
fn poll_creator(poll: &PollDefinition) -> Option<Jid> {
    if poll.secret.is_empty() {
        return None;
    }
    poll.creator_jid.parse().ok()
}

impl Resolver for ClientResolver {
    async fn pn_for_lid(&self, lid: &Jid) -> Option<Jid> {
        let entry = self
            .client
            .get_lid_pn_entry(&lid.to_non_ad())
            .await
            .ok()
            .flatten()?;
        Some(Jid::pn(&*entry.phone_number))
    }

    /// GOWA `addSenderDisplayName`: contact store, live push name, user part;
    /// the account's own push name for its messages.
    async fn display_name(&self, sender: &Jid, is_from_me: bool, push_name: &str) -> String {
        let normalized = if sender.is_lid() {
            self.pn_for_lid(sender)
                .await
                .unwrap_or_else(|| sender.clone())
        } else {
            sender.clone()
        }
        .to_non_ad();
        let key = normalized.to_string();
        let contact = self
            .chats
            .contacts(&self.partition, vec![key.clone()])
            .await
            .ok()
            .and_then(|mut m| m.remove(&key));
        let account = names::Account {
            jid: own_jid(&self.client),
            name: self.client.push_name(),
        };
        names::sender_display_name(
            &key,
            Some(&normalized),
            is_from_me,
            &account,
            push_name,
            contact.as_ref(),
        )
    }

    fn auto_download(&self) -> bool {
        self.media.auto_download
    }

    fn ignore_status_media(&self) -> bool {
        self.media.ignore_status_media
    }

    async fn is_group_admin(&self, group: &Jid, user: &Jid, alt: Option<&Jid>) -> bool {
        let Ok(meta) = self.client.groups().fetch_metadata(group).await else {
            return false;
        };
        let matches = |j: &Jid| {
            let j = j.to_non_ad();
            j == user.to_non_ad() || alt.is_some_and(|a| a.to_non_ad() == j)
        };
        meta.participants.iter().any(|p| {
            p.is_admin()
                && (matches(&p.jid)
                    || p.phone_number.as_ref().is_some_and(matches)
                    || p.lid.as_ref().is_some_and(matches))
        })
    }

    async fn poll_definition(&self, chats: &[String], poll_id: &str) -> Option<PollDefinition> {
        if poll_id.is_empty() {
            return None;
        }
        for chat in chats {
            match self.chats.poll(&self.partition, chat, poll_id).await {
                Ok(Some(found)) => return Some(found),
                Ok(None) => {}
                Err(error) => tracing::warn!(%poll_id, %chat, %error, "failed to load poll"),
            }
        }
        match self.chats.poll_by_id(&self.partition, poll_id).await {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%poll_id, %error, "failed to resolve poll by id");
                None
            }
        }
    }

    async fn save_poll_definition(&self, mut definition: PollDefinition) {
        if definition.device_id.is_empty() {
            definition.device_id = self.partition.clone();
        }
        let id = definition.poll_message_id.clone();
        if let Err(error) = self.chats.upsert_poll(definition).await {
            tracing::warn!(poll_id = %id, %error, "failed to store edited poll");
        }
    }

    async fn append_poll_option(&self, chat: &str, poll_id: &str, option: PollOption) {
        if let Err(error) = self
            .chats
            .append_poll_option(&self.partition, chat, poll_id, option)
            .await
        {
            tracing::warn!(%poll_id, %error, "failed to append poll option");
        }
    }

    async fn decrypt_poll_vote(
        &self,
        poll: &PollDefinition,
        vote: &IncomingMessage,
        enc_payload: &[u8],
        enc_iv: &[u8],
    ) -> Option<Vec<Vec<u8>>> {
        use crate::wa::sdk::wacore::poll::PollVoteCiphertext;
        let creator = poll_creator(poll)?;
        let ciphertext = PollVoteCiphertext {
            enc_payload,
            enc_iv,
        };
        let secret = crate::wa::sdk::MessageSecret::try_from(poll.secret.as_slice()).ok()?;
        match self
            .client
            .polls()
            .decrypt_vote_raw(
                ciphertext,
                &secret,
                &poll.poll_message_id,
                &creator,
                &vote.sender,
            )
            .await
        {
            Ok(hashes) => Some(hashes.into_iter().map(|h| h.as_slice().to_vec()).collect()),
            Err(error) => {
                tracing::warn!(id = %vote.id, poll_id = %poll.poll_message_id, %error, "failed to decrypt poll vote");
                None
            }
        }
    }

    async fn decrypt_poll_update(
        &self,
        poll: &PollDefinition,
        update: &IncomingMessage,
        envelope: &proto::message::SecretEncryptedMessage,
    ) -> Option<proto::Message> {
        use crate::wa::sdk::features::message_edit::{
            SecretEncKind, decrypt_secret_encrypted_with_fallback,
        };
        use proto::message::secret_encrypted_message::SecretEncType as T;
        let creator = poll_creator(poll)?;
        let kind = match envelope.secret_enc_type? {
            T::POLL_EDIT => SecretEncKind::PollEdit,
            T::POLL_ADD_OPTION => SecretEncKind::PollAddOption,
            _ => return None,
        };
        let secret = crate::wa::sdk::MessageSecret::try_from(poll.secret.as_slice()).ok()?;
        let creator_alt = self.alternate(&creator).await;
        match decrypt_secret_encrypted_with_fallback(
            envelope.enc_payload.as_deref()?,
            envelope.enc_iv.as_deref()?,
            &secret,
            kind,
            &poll.poll_message_id,
            &creator,
            &update.sender,
            creator_alt.as_ref(),
            update.sender_alt.as_ref(),
        ) {
            Ok(message) => Some(message),
            Err(error) => {
                tracing::warn!(id = %update.id, poll_id = %poll.poll_message_id, %error, "failed to decrypt poll update");
                None
            }
        }
    }

    async fn save_media<'a>(&'a self, media: MediaRef<'a>) -> anyhow::Result<String> {
        use crate::wa::sdk::download::{DownloadLimits, Downloadable};

        let (source, mime, filename, length): (&dyn Downloadable, String, String, u64) = match media
        {
            MediaRef::Image(m) => (
                m,
                m.mimetype.clone().unwrap_or_default(),
                String::new(),
                m.file_length.unwrap_or(0),
            ),
            MediaRef::Video(m) => (
                m,
                m.mimetype.clone().unwrap_or_default(),
                String::new(),
                m.file_length.unwrap_or(0),
            ),
            MediaRef::Audio(m) => (
                m,
                m.mimetype.clone().unwrap_or_default(),
                String::new(),
                m.file_length.unwrap_or(0),
            ),
            MediaRef::Sticker(m) => (
                m,
                m.mimetype.clone().unwrap_or_default(),
                String::new(),
                m.file_length.unwrap_or(0),
            ),
            MediaRef::Document(m) => (
                m,
                m.mimetype.clone().unwrap_or_default(),
                m.file_name.clone().unwrap_or_default(),
                m.file_length.unwrap_or(0),
            ),
        };
        if length > crate::media::MAX_DOWNLOAD_SIZE {
            anyhow::bail!(
                "file size exceeds the maximum limit of {} bytes",
                crate::media::MAX_DOWNLOAD_SIZE
            );
        }
        let bytes = self
            .client
            .download(source, DownloadLimits::default())
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let mime = if mime.is_empty() {
            crate::media::detect_mime(&bytes, &filename)
        } else {
            mime
        };
        let name = format!(
            "{}-{}{}",
            device::now(),
            uuid::Uuid::new_v4(),
            crate::media::extension_for(&filename, &mime)
        );
        let path = self.media.dir.join(&name);
        tokio::fs::write(&path, &bytes).await?;
        Ok(path.to_string_lossy().into_owned())
    }
}
