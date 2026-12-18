//! Current-channel data. No persistent local chat or IP history is stored.
use crate::{Error, Result, Session};
pub use rble_protocol::chat::*;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Id {
    id: i64,
}
fn admin_path(instance: &str) -> Result<String> {
    if instance.len() != 32 || !instance.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Protocol);
    }
    Ok(format!("admin/channels/{instance}"))
}
pub fn nonce() -> String {
    format!("{:032x}", rand::random::<u128>())
}

impl Session {
    pub async fn directory(&self) -> Result<Directory> {
        self.call(Method::GET, "channels", None).await
    }
    pub async fn admin_directory(&self) -> Result<Directory> {
        self.call(Method::GET, "admin/channels", None).await
    }
    pub async fn layout(&self, layout: &Layout) -> Result<Layout> {
        self.call(Method::PUT, "admin/channels/layout", Some(json!(layout)))
            .await
    }
    pub async fn channel_profile(&self, instance: &str) -> Result<Channel> {
        self.call(Method::GET, &admin_path(instance)?, None).await
    }
    pub async fn configure_channel(&self, instance: &str, profile: &Profile) -> Result<Channel> {
        self.call(Method::PUT, &admin_path(instance)?, Some(json!(profile)))
            .await
    }
    pub async fn channel(
        &self,
        id: u32,
        since: Option<i64>,
        before: Option<i64>,
    ) -> Result<Snapshot> {
        let query = match (since, before) {
            (Some(_), Some(_)) => return Err(Error::Protocol),
            (Some(r), None) => format!("?since={r}"),
            (None, Some(b)) => format!("?before={b}"),
            _ => String::new(),
        };
        let page: Snapshot = self
            .call(Method::GET, &format!("channels/{id}{query}"), None)
            .await?;
        if page.channel.id != id
            || page.messages.len() > 32
            || page.pins.len() > 12
            || page.revision < 1
            || (page.delta && since.is_none())
            || page.messages.windows(2).any(|m| m[0].id >= m[1].id)
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }
    pub async fn send_message(&self, channel: u32, message: &Send) -> Result<i64> {
        Ok(self
            .call::<Id>(
                Method::POST,
                &format!("channels/{channel}/messages"),
                Some(json!(message)),
            )
            .await?
            .id)
    }
    pub async fn edit_message(&self, channel: u32, id: i64, body: &Draft) -> Result<()> {
        self.call::<Value>(
            Method::PATCH,
            &format!("channels/{channel}/messages/{id}"),
            Some(json!(body)),
        )
        .await?;
        Ok(())
    }
    pub async fn withdraw_message(&self, channel: u32, id: i64) -> Result<()> {
        self.call::<Value>(
            Method::DELETE,
            &format!("channels/{channel}/messages/{id}"),
            None,
        )
        .await?;
        Ok(())
    }
    pub async fn pin_message(&self, channel: u32, id: i64, pin: bool) -> Result<()> {
        self.call::<Value>(
            if pin { Method::PUT } else { Method::DELETE },
            &format!("channels/{channel}/messages/{id}/pin"),
            None,
        )
        .await?;
        Ok(())
    }
}

impl Session {
    pub async fn create_channel(&self, name: &str) -> Result<ChannelJob> {
        self.call(Method::POST, "admin/channels", Some(json!({"name":name})))
            .await
    }
    pub async fn archive_channel(&self, instance: &str) -> Result<ChannelJob> {
        self.call(
            Method::POST,
            &format!("{}/archive", admin_path(instance)?),
            None,
        )
        .await
    }
    pub async fn channel_job(&self, id: i64) -> Result<ChannelJob> {
        self.call(Method::GET, &format!("admin/channels/jobs/{id}"), None)
            .await
    }
}
