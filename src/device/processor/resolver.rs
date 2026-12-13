//! `events::Resolver` backed by a live WhatsApp client's LID store and media downloader.

use std::sync::Arc;

use super::{MediaSettings, own_jid};
use crate::{
    device::{self, instance::DeviceInstance},
    events::{MediaRef, Resolver},
    storage::chat::ChatStore,
    usecase::names,
    wa::{Jid, sdk::prelude::Client},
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
