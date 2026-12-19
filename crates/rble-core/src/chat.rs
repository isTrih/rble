//! Instance-bound IM. Browsing is independent of the current voice connection.
use crate::{Error, Result, Session};
pub use rble_protocol::chat::*;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The channel number alone is insufficient when Murmur reuses a slot.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub channel: u32,
    pub instance: String,
    pub topic: Option<i64>,
}
impl Destination {
    pub fn valid(&self) -> bool {
        self.instance.len() == 32
            && self.instance.bytes().all(|v| v.is_ascii_hexdigit())
            && self.topic.is_none_or(|t| t > 0)
    }
    fn route(&self, suffix: &str) -> Result<String> {
        let mut route = format!("channels/{}{suffix}", self.channel);
        if self.instance.is_empty() && self.topic.is_none() {
            return Ok(route);
        }
        if !self.valid() {
            return Err(Error::Protocol);
        }
        route.push_str(&format!("?instance={}", self.instance));
        if let Some(id) = self.topic {
            route.push_str(&format!("&topic={id}"))
        }
        Ok(route)
    }
}
impl From<u32> for Destination {
    fn from(channel: u32) -> Self {
        Self {
            channel,
            instance: String::new(),
            topic: None,
        }
    }
}
impl From<&Destination> for Destination {
    fn from(d: &Destination) -> Self {
        d.clone()
    }
}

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
    pub async fn community(&self) -> Result<Community> {
        let view: Community = self.call(Method::GET, "community?inbox=true", None).await?;
        if view.direct.iter().any(|d| {
            d.room.id < 2_100_000_000
                || d.room.id > i32::MAX as u32
                || d.room.mode != Mode::Direct
                || d.preview.can_join
                || admin_path(&d.room.instance).is_err()
        }) || view
            .directory
            .channels
            .iter()
            .any(|c| !view.previews.contains_key(&c.instance) || admin_path(&c.instance).is_err())
        {
            return Err(Error::Protocol);
        }
        Ok(view)
    }
    pub async fn targets(&self, instance: Option<&str>, q: &str) -> Result<Vec<TargetChoice>> {
        let mut route = String::from("community/targets?q=");
        if q.chars().count() > 64 {
            return Err(Error::Protocol);
        }
        route.extend(form_urlencoded::byte_serialize(q.as_bytes()));
        if let Some(key) = instance {
            admin_path(key)?;
            route.push_str("&instance=");
            route.push_str(key);
        }
        let choices: Vec<TargetChoice> = self.call(Method::GET, &route, None).await?;
        if choices.len() > 48 || choices.iter().any(|v| v.name.chars().count() > 96) {
            return Err(Error::Protocol);
        }
        Ok(choices)
    }
    pub async fn direct(&self, member: i64) -> Result<Direct> {
        let direct: Direct = self
            .call(Method::PUT, &format!("direct/{member}"), None)
            .await?;
        if direct.room.id < 2_100_000_000
            || direct.room.id > i32::MAX as u32
            || direct.room.mode != Mode::Direct
            || direct.preview.can_join
        {
            return Err(Error::Protocol);
        }
        admin_path(&direct.room.instance)?;
        Ok(direct)
    }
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
        target: impl Into<Destination>,
        since: Option<i64>,
        before: Option<i64>,
    ) -> Result<Snapshot> {
        let dest = target.into();
        let mut route = dest.route("")?;
        let query = match (since, before) {
            (Some(_), Some(_)) => return Err(Error::Protocol),
            (Some(r), None) => format!("since={r}"),
            (None, Some(b)) => format!("before={b}"),
            _ => String::new(),
        };
        if !query.is_empty() {
            route.push(if route.contains('?') { '&' } else { '?' });
            route.push_str(&query);
        }
        let mut page: Snapshot = self.call(Method::GET, &route, None).await?;
        if page.channel.id != dest.channel
            || (!dest.instance.is_empty() && dest.instance != page.channel.instance)
            || page.topic.as_ref().map(|t| t.id) != dest.topic
            || page.topics.len() > 32
            || page.messages.len() > 32
            || page.pins.len() > 12
            || page.revision < 1
            || (page.delta && since.is_none())
            || page.messages.windows(2).any(|m| m[0].id >= m[1].id)
        {
            return Err(Error::Protocol);
        }
        if let Some(first) = page.opener.take() {
            if Some(first.id) != dest.topic
                || first.floor != Some(1)
                || page.messages.first().is_some_and(|m| m.id <= first.id)
            {
                return Err(Error::Protocol);
            }
            page.messages.insert(0, *first);
        }
        Ok(page)
    }
    pub async fn send_message(
        &self,
        channel: impl Into<Destination>,
        message: &Send,
    ) -> Result<i64> {
        Ok(self
            .call::<Id>(
                Method::POST,
                &channel.into().route("/messages")?,
                Some(json!(message)),
            )
            .await?
            .id)
    }
    pub async fn edit_message(
        &self,
        channel: impl Into<Destination>,
        id: i64,
        body: &Draft,
    ) -> Result<()> {
        self.call::<Value>(
            Method::PATCH,
            &channel.into().route(&format!("/messages/{id}"))?,
            Some(json!(body)),
        )
        .await?;
        Ok(())
    }
    pub async fn withdraw_message(&self, channel: impl Into<Destination>, id: i64) -> Result<()> {
        self.call::<Value>(
            Method::DELETE,
            &channel.into().route(&format!("/messages/{id}"))?,
            None,
        )
        .await?;
        Ok(())
    }
    pub async fn pin_message(
        &self,
        channel: impl Into<Destination>,
        id: i64,
        pin: bool,
    ) -> Result<()> {
        self.call::<Value>(
            if pin { Method::PUT } else { Method::DELETE },
            &channel.into().route(&format!("/messages/{id}/pin"))?,
            None,
        )
        .await?;
        Ok(())
    }
}

impl Session {
    pub async fn read_through(&self, dest: &Destination, id: i64) -> Result<()> {
        self.call::<Value>(Method::PUT, &dest.route(&format!("/read/{id}"))?, None)
            .await?;
        Ok(())
    }
    pub async fn more_topics(&self, dest: &Destination, before: i64) -> Result<Snapshot> {
        if !dest.valid() || dest.topic.is_some() || before <= 0 {
            return Err(Error::Protocol);
        }
        let route = format!("{}&topics_before={before}", dest.route("")?);
        let page: Snapshot = self.call(Method::GET, &route, None).await?;
        if page.channel.instance != dest.instance
            || page.channel.id != dest.channel
            || page.topics.len() > 32
        {
            return Err(Error::Protocol);
        }
        Ok(page)
    }
    pub async fn start_topic(&self, dest: &Destination, draft: &NewTopic) -> Result<i64> {
        Ok(self
            .call::<Id>(Method::POST, &dest.route("/topics")?, Some(json!(draft)))
            .await?
            .id)
    }
    pub async fn topic_settings(
        &self,
        dest: &Destination,
        id: i64,
        settings: &TopicSettings,
    ) -> Result<()> {
        let mut base = dest.clone();
        base.topic = None;
        self.call::<Id>(
            Method::PATCH,
            &base.route(&format!("/topics/{id}"))?,
            Some(json!(settings)),
        )
        .await?;
        Ok(())
    }
    pub async fn create_forum(&self, name: &str) -> Result<ChannelJob> {
        self.call(
            Method::POST,
            "admin/channels",
            Some(json!({"name":name,"forum":true})),
        )
        .await
    }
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
