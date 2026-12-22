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

/// Only display runs change. The Markdown used for editing, quoting and
/// resending remains byte-for-byte identical, including on older messages.
fn recognize_links(content: &mut Content) {
    use crate::links;
    if content.card.is_none()
        && content.attachments.is_empty()
        && let Some([device, code, url]) = links::uu_invite(&content.text)
    {
        content.runs = vec![Run {
            text: links::UU_LABEL.into(),
            assist: Some(RemoteInvite {
                device: device.into(),
                code: code.into(),
                url: url.into(),
            }),
            ..Default::default()
        }];
        return;
    }
    if !content
        .runs
        .iter()
        .any(|r| r.url.is_some() || r.text.contains(':'))
    {
        return;
    }
    let mut remaining = links::MAX_LINKS;
    let mut input = std::mem::take(&mut content.runs).into_iter().peekable();
    let out = &mut content.runs;
    out.reserve(input.len());
    while let Some(mut run) = input.next() {
        if let Some(raw) = run.url.take() {
            // Only explicit web links can have a label different from their
            // destination. Never let a server hide an app action behind one.
            run.url = links::destination(&raw)
                .filter(|url| matches!(url.scheme(), "http" | "https"))
                .map(Into::into);
            out.push(run);
            continue;
        }
        if remaining == 0 || run.code || run.mention.is_some() {
            out.push(run);
            continue;
        }
        // Markdown parsers may split a query, escaped punctuation or IPv6
        // literal over several text events without a change of style.
        while let Some(next) = input.next_if(|next| {
            next.url.is_none()
                && next.mention.is_none()
                && !next.code
                && (next.bold, next.italic, next.strike, next.quote)
                    == (run.bold, run.italic, run.strike, run.quote)
        }) {
            run.text.push_str(&next.text);
        }
        let hits = links::find(&run.text);
        if hits.is_empty() {
            out.push(run);
            continue;
        }
        let source = std::mem::take(&mut run.text);
        let mut cursor = 0;
        for (range, target) in hits.into_iter().take(remaining) {
            if cursor < range.start {
                out.push(Run {
                    text: source[cursor..range.start].into(),
                    ..run.clone()
                });
            }
            cursor = range.end;
            out.push(Run {
                text: source[range].into(),
                url: Some(target),
                ..run.clone()
            });
            remaining -= 1;
        }
        if cursor < source.len() {
            run.text = source[cursor..].into();
            out.push(run);
        }
    }
    // One renderer per distinct video within a message. Repeated links keep
    // their original action and text without duplicating a player.
    let mut embedded = Vec::new();
    let mut table = false;
    for run in out {
        if run.code || run.mention.is_some() {
            continue;
        }
        // One card per message. Never turn a hidden Markdown destination,
        // code example, mention, or quoted invitation into a lobby request.
        if !table
            && !run.quote
            && content.card.is_none()
            && let Some(code) = links::table_invite(&run.text)
            && let Some(target) = run.url.as_deref()
            && links::table_invite(target).as_ref() == Some(&code)
            && content.text.contains(&run.text)
        {
            run.table = Some(code);
            table = true;
            continue;
        }
        if let Some(video) = run
            .url
            .as_deref()
            .and_then(|raw| links::bilibili(raw, &run.text))
            && !embedded.contains(&video.src)
            && embedded.len() < links::MAX_LINKS
        {
            embedded.push(video.src.clone());
            run.player = Some(video);
        }
    }
}

#[test]
fn only_locally_recognized_video_links_are_rendered() {
    let raw = "https://www.bilibili.com/video/BV1Y3mfzdEeC/";
    let mut content: Content = serde_json::from_value(json!({
        "text":raw, "runs":[
            {"text":raw,"code":true},
            {"text":"fake","player":{"src":"https://example.com","label":"fake"},"bold":true},
            {"text":raw},
            {"text":"重复","url":raw},
        ]
    }))
    .unwrap();
    recognize_links(&mut content);
    assert_eq!(content.text, raw);
    assert_eq!(
        content.runs.iter().filter(|r| r.player.is_some()).count(),
        1
    );
    let data = serde_json::to_value(&content).unwrap();
    assert_eq!(
        data["runs"][2]["player"]["label"],
        "哔哩哔哩 · BV1Y3mfzdEeC"
    );
    assert_eq!(data["runs"][2]["text"], raw);
    let reloaded: Content = serde_json::from_value(data).unwrap();
    assert!(reloaded.runs.iter().all(|r| r.player.is_none()));
}

#[test]
fn auto_links_keep_formatting_source_and_boundaries() {
    let mut content: Content = serde_json::from_value(json!({
        "text":"**看 https://rble.example/?a=1&b=2**",
        "runs":[
            {"text":"看 https://rble.example/?a=1","bold":true},
            {"text":"&b=2，继续","bold":true},
            {"text":"steam://open/games","quote":true},
            {"text":" https://code.example","code":true},
            {"text":"tg://mention","mention":{"kind":"member","id":3}},
            {"text":"链接","url":"https://rble.example"},
            {"text":"不要打开","url":"custom://hidden"},
            {"text":"已屏蔽","url":"file:///tmp"}
        ]
    }))
    .unwrap();
    let rendered = |c: &Content| c.runs.iter().map(|r| r.text.as_str()).collect::<String>();
    let original = rendered(&content);
    recognize_links(&mut content);
    assert_eq!(rendered(&content), original);
    assert_eq!(content.text, "**看 https://rble.example/?a=1&b=2**");
    let urls: Vec<_> = content
        .runs
        .iter()
        .filter_map(|r| r.url.as_deref())
        .collect();
    assert_eq!(
        urls,
        [
            "https://rble.example/?a=1&b=2",
            "steam://open/games",
            "https://rble.example/"
        ]
    );
    assert!(content.runs[0..3].iter().all(|r| r.bold));
    assert!(content.runs[3].quote && content.runs[4].code && content.runs[5].mention.is_some());
}

fn redact_invite_summary(text: &mut String) {
    if text.trim_start().starts_with(crate::links::UU_HEADER) {
        *text = crate::links::UU_LABEL.into();
    }
}

#[test]
fn remote_invites_require_complete_literal_official_templates() {
    use crate::links;
    let example = format!(
        "{}完整复制本消息，打开 UU远程「开始协助」即可对我发起远程协助\r\n设备ID：000000000\r\n设备验证码：EXAMPLE\r\n点击链接可直接发起远程协助：https://uuyc.163.com/invite/{}",
        links::UU_HEADER,
        "0".repeat(32)
    );
    let mut message: Content = serde_json::from_value(json!({"text":example, "runs":[]})).unwrap();
    recognize_links(&mut message);
    assert!(message.runs.len() == 1 && message.runs[0].assist.is_some());
    assert_eq!(message.text, example);
    let untrusted: Content =
        serde_json::from_value(serde_json::to_value(message).unwrap()).unwrap();
    assert!(untrusted.runs[0].assist.is_none());
    for text in [
        example.replace("163.com", "163.com.invalid"),
        example.replace("https:", "http:"),
        example.replace("设备验证码", "验证码"),
        example.replace("EXAMPLE", "**EXAMPLE**"),
        format!("{example}?redirect=about:blank"),
        format!("> {example}"),
        format!("{example}\n额外说明"),
    ] {
        assert!(links::uu_invite(&text).is_none());
    }
}

impl Session {
    pub async fn community(&self) -> Result<Community> {
        let mut view: Community = self.call(Method::GET, "community?inbox=true", None).await?;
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
        for preview in view
            .previews
            .values_mut()
            .chain(view.direct.iter_mut().map(|d| &mut d.preview))
        {
            redact_invite_summary(&mut preview.latest);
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
        for topic in page.topics.iter_mut().chain(&mut page.topic) {
            redact_invite_summary(&mut topic.summary);
        }
        for item in page.messages.iter_mut().chain(&mut page.pins) {
            if let Some(summary) = item.quote.as_mut().and_then(|q| q.summary.as_mut()) {
                redact_invite_summary(summary);
            }
            if let Some(content) = &mut item.content {
                recognize_links(content);
            }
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

#[test]
fn table_links_are_literal_local_and_keep_the_source() {
    let origin = crate::links::TABLE_ORIGIN;
    let url = format!("{origin}/?room=a2B");
    let parse = |raw: &str, runs: Value| {
        let mut c: Content = serde_json::from_value(json!({"text":raw,"runs":runs})).unwrap();
        recognize_links(&mut c);
        assert_eq!(c.text, raw);
        c.runs
    };
    let runs = parse(&url, json!([{"text":url}]));
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].table.as_deref(), Some("A2B"));
    assert_eq!(runs[0].url.as_deref(), Some(url.as_str()));
    let text = format!("来玩：{url}，还有 {origin}/?room=XYZ");
    let runs = parse(&text, json!([{"text":text}]));
    assert_eq!(runs.iter().filter(|r| r.table.is_some()).count(), 1);
    assert_eq!(
        runs.iter().map(|r| r.text.as_str()).collect::<String>(),
        text
    );
    for raw in [
        format!("{url}&x=1"),
        format!("{url}234"),
        format!("{origin}/?room=AB"),
        format!("{origin}/?room=泳1"),
        format!("{origin}/x?room=AB2"),
        "http://invalid.example/?room=AB2".to_owned(),
    ] {
        assert!(
            parse(&raw, json!([{"text":raw,"table":"AB2"}]))
                .iter()
                .all(|r| r.table.is_none())
        );
    }
    let runs = parse(
        &url,
        json!([{"text":url,"quote":true},{"text":url,"code":true},
        {"text":"隐藏","url":url,"table":"AA1"},{"text":url,"url":"https://invalid.example"}]),
    );
    assert!(runs.iter().all(|r| r.table.is_none()));
}
