//! Slint projection for the server's validated runs. HTML, remote resources
//! and application callbacks are never interpreted by the client.
use crate::{ListRow, Post, State, view};
use rble_desktop::{
    chat::{Draft, Message, Mode, Run, Snapshot, Topic},
    emoji,
};
use slint::{Model, ModelRc, SharedString, StyledText, VecModel};

fn styled(runs: &[Run], plain: &str) -> StyledText {
    let mut out = String::new();
    for run in runs {
        if run.quote && (out.is_empty() || out.ends_with('\n')) {
            out.push_str("▎ ")
        }
        if run.url.is_some() {
            out.push('[')
        }
        if run.bold {
            out.push_str("**")
        }
        if run.italic {
            out.push('*')
        }
        if run.strike {
            out.push_str("~~")
        }
        if run.code {
            // A delimiter one longer than every literal backtick run.
            let size = 1 + run
                .text
                .split(|c| c != '`')
                .map(str::len)
                .max()
                .unwrap_or(0);
            let fence = "`".repeat(size);
            out.push_str(&fence);
            out.push(' ');
            out.push_str(&run.text);
            out.push(' ');
            out.push_str(&fence);
        } else {
            for c in run.text.chars() {
                if c == '\n' {
                    out.push_str("  ");
                }
                if c.is_ascii_punctuation() {
                    out.push('\\');
                }
                out.push(c);
            }
        }
        if run.strike {
            out.push_str("~~")
        }
        if run.italic {
            out.push('*')
        }
        if run.bold {
            out.push_str("**")
        }
        if let Some(link) = &run.url {
            out.push_str("](<");
            out.push_str(&link.replace('>', "%3E").replace('<', "%3C"));
            out.push_str(">)");
        }
    }
    StyledText::from_markdown(&out).unwrap_or_else(|_| StyledText::from_plain_text(plain))
}
fn project(item: &Message, me: i64) -> Post {
    let at = view::stamp(item.created_at);
    let mut post = Post {
        picture: crate::media::avatar(item.avatar_asset_id),
        labels: view::labels(&item.equipment),
        key: item.id.to_string().into(),
        author: item.nickname.as_str().into(),
        initial: emoji::initial(&item.nickname).into(),
        at: format!(
            "{}{}",
            at.get(5..).unwrap_or(&at),
            if item.edited_at.is_some() {
                "  ·  已编辑"
            } else {
                ""
            }
        )
        .into(),
        mine: item.author == me,
        removed: item.content.is_none(),
        pinned: item.pinned,
        floor: item
            .floor
            .and_then(|v| v.try_into().ok())
            .unwrap_or_default(),
        ..Default::default()
    };
    let Some(content) = &item.content else {
        return post;
    };
    post.files = crate::media::tiles(&content.attachments);
    if let Some(q) = &item.quote {
        post.quote = format!(
            "{}  ·  {}",
            q.nickname,
            q.summary.as_deref().unwrap_or("原消息已撤回")
        )
        .into();
    }
    let text: String = content.runs.iter().map(|r| r.text.as_str()).collect();
    if content.runs.len() == 1
        && !text.contains('\n')
        && text.chars().count() < 21
        && content
            .runs
            .iter()
            .all(|r| !r.bold && !r.code && !r.strike && !r.italic && r.url.is_none() && !r.quote)
        && emoji::runs(&text).iter().any(|(_, is_emoji)| *is_emoji)
    {
        post.emoji_line = text.as_str().into();
    }
    post.body = styled(&content.runs, &text);
    post.plain = text.into();
    if let Some(card) = &content.card {
        post.card_title = format!(
            "{}{}{}",
            card.icon,
            if card.icon.is_empty() { "" } else { " " },
            card.title
        )
        .into();
        post.card_url = card.url.as_deref().unwrap_or_default().into();
        post.card_fields = ModelRc::new(VecModel::from(
            card.fields
                .iter()
                .map(|v| ListRow {
                    title: v.label.as_str().into(),
                    subtitle: v.value.as_str().into(),
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        ));
    }
    post
}
fn discussion(t: &Topic) -> crate::Discussion {
    crate::Discussion {
        key: t.id.to_string().into(),
        title: t.title.as_str().into(),
        summary: t.summary.as_str().into(),
        tags: t
            .tags
            .iter()
            .map(|tag| format!("#{tag}"))
            .collect::<Vec<_>>()
            .join("  ")
            .into(),
        detail: format!(
            "{}  ·  {} 条回复{}{}",
            t.nickname,
            t.replies,
            if t.locked { "  ·  锁定" } else { "" },
            if t.archived { "  ·  归档" } else { "" }
        )
        .into(),
        pinned: t.pinned,
        locked: t.locked,
        archived: t.archived,
    }
}
pub fn display(ui: &State, view: &Snapshot, me: i64) {
    ui.set_topics(ModelRc::new(VecModel::from(
        view.topics.iter().map(discussion).collect::<Vec<_>>(),
    )));
    ui.set_topic(view.topic.as_ref().map(discussion).unwrap_or_default());
    ui.set_more_topics(view.more_topics.is_some());
    ui.set_can_start(view.access.create_topic);
    ui.set_forum(view.channel.profile.mode == Mode::Forum);
    let old = ui.get_posts();
    let last = old
        .row_count()
        .checked_sub(1)
        .and_then(|i| old.row_data(i))
        .map(|p| p.key);
    let profile = &view.channel.profile;
    ui.set_loaded(true);
    ui.set_voice_only(profile.mode == Mode::VoiceOnly);
    ui.set_announcement(profile.announcement.as_str().into());
    ui.set_description(profile.description.as_str().into());
    ui.set_can_upload(view.access.upload);
    ui.set_can_send(view.access.send);
    ui.set_can_pin(view.access.pin);
    ui.set_can_moderate(view.access.moderate);
    ui.set_older(view.before.is_some());
    let posts = view
        .messages
        .iter()
        .map(|v| {
            let mut post = project(v, me);
            post.owner = view.topic.as_ref().is_some_and(|t| t.author == v.author);
            if profile.mode == Mode::Direct && post.mine && !post.removed {
                post.read = if view.peer_read.is_some_and(|id| id >= v.id) {
                    "已读"
                } else {
                    "未读"
                }
                .into();
            }
            post
        })
        .collect::<Vec<_>>();
    let newer = last != posts.last().map(|v| v.key.clone());
    ui.set_posts(ModelRc::new(VecModel::from(posts)));
    ui.set_pins(ModelRc::new(VecModel::from(
        view.pins.iter().map(|v| project(v, me)).collect::<Vec<_>>(),
    )));
    if view.pins.is_empty() {
        ui.set_pins_visible(false)
    }
    if newer
        && (view.topic.is_none() && (last.is_none() || ui.get_at_bottom())
            || last.is_some() && view.messages.last().is_some_and(|m| m.author == me))
    {
        ui.set_scroll_end(ui.get_scroll_end().wrapping_add(1));
    }
}
pub fn clear(ui: &State) {
    ui.set_posts(ModelRc::default());
    ui.set_pins(ModelRc::default());
    ui.set_announcement("".into());
    ui.set_description("".into());
    ui.set_loaded(false);
    ui.set_forum(false);
    ui.set_can_start(false);
    ui.set_topic(Default::default());
    ui.set_topics(ModelRc::default());
    ui.set_more_topics(false);
    ui.set_show_topics(false);
    ui.set_can_upload(false);
    ui.set_can_send(false);
    ui.set_can_pin(false);
    ui.set_can_moderate(false);
    ui.set_pins_visible(false);
    ui.set_details(false);
    ui.set_discard("".into());
    ui.set_pending_link("".into());
    ui.set_older(false);
    ui.set_at_bottom(false);
    ui.set_voice_only(false);
    reset(ui);
}
pub fn reset(ui: &State) {
    ui.set_pending(false);
    ui.set_reply("".into());
    ui.set_editing("".into());
    ui.set_draft("".into());
    ui.set_composing(false);
    ui.set_thread_source("".into());
    ui.set_topic_title("".into());
    ui.set_topic_tags("".into());
    ui.set_picker(false);
}
pub fn draft(ui: &State) -> Option<Draft> {
    let text = ui.get_draft().trim().to_owned();
    (!text.is_empty() || ui.get_files().row_count() > 0).then_some(Draft {
        text,
        card: None,
        attachments: None,
    })
}
pub fn edit(ui: &State, item: &Message) {
    let Some(content) = &item.content else { return };
    reset(ui);
    ui.set_editing(item.id.to_string().into());
    ui.set_draft(content.text.as_str().into());
}
pub fn emoji_list() -> ModelRc<SharedString> {
    "😀 😃 😄 😆 😂 🥹 🥰 😍 🤩 😎 🥳 😜 😋 🤭 🫠 🫶 🤔 🫡 🥺 😭 🥱 😴 😇 😵‍💫 😸 🐣 🐥 🐶 🦊 🐼 🐧 🦆 👋 👍 👌 ✌️ 👏 💪 🙌 🤝 ✨ 🎉 ❤️ 🩷 🔥 🏆 🎮 🎧 🎤 🎵 🎶 🚀 🍕 🍔 🍿 ☕ 🍵 🌙 🌟 ✅".split_whitespace().map(Into::into).collect::<Vec<_>>().as_slice().into()
}
