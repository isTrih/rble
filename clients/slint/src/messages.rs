//! Slint projection for the server's validated runs. HTML, remote resources
//! and application callbacks are never interpreted by the client.
use crate::{ListRow, Post, State, TableRoom, view};
use rble_desktop::{
    chat::{Draft, Message, Mode, Run, Snapshot, Topic},
    emoji,
};
use slint::{Model, ModelRc, SharedString, StyledText, VecModel};

fn styled(runs: &[Run], plain: &str) -> StyledText {
    let mut out = String::new();
    // The parser can split one heading into several identical runs (entities,
    // nested **bold**, mentions). Adjacent Markdown fences would be visible.
    for group in runs.chunk_by(|a, b| {
        a.bold == b.bold
            && a.italic == b.italic
            && a.strike == b.strike
            && !a.quote
            && !b.quote
            && !a.code
            && !b.code
            && a.url == b.url
            && a.player.is_none()
            && b.player.is_none()
    }) {
        let run = &group[0];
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
            // Give even a single very long, unbroken URL safe break points.
            // Never alter the link destination, copy text, search text or drafts.
            let text = group.iter().flat_map(|part| {
                part.player
                    .as_ref()
                    .map_or(&part.text, |v| &v.label)
                    .chars()
            });
            let mut unbroken = 0;
            for c in text {
                if run.url.is_some() && c.is_ascii_alphanumeric() {
                    if unbroken == 10 {
                        out.push('\u{200b}');
                        unbroken = 0;
                    }
                    unbroken += 1;
                } else {
                    unbroken = 0;
                }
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
            out.push_str(
                &link
                    .replace('&', "&amp;")
                    .replace('>', "%3E")
                    .replace('<', "%3C"),
            );
            out.push_str(">)");
        }
    }
    StyledText::from_markdown(&out).unwrap_or_else(|_| StyledText::from_plain_text(plain))
}
// Compare adjacent records in the current snapshot, including the record
// after an edit or withdrawal. Topic floors and pins always keep their author.
fn groups(previous: &Message, item: &Message) -> bool {
    previous.author == item.author
        && previous.platform == item.platform
        && previous.nickname == item.nickname
        && previous.avatar_asset_id == item.avatar_asset_id
        && previous.profile_revision == item.profile_revision
        && previous.equipment == item.equipment
        && previous.created_at >= 0
        && item.created_at >= previous.created_at
        && item.created_at - previous.created_at < 300
        && [previous, item].into_iter().all(|m| {
            !m.pinned
                && m.floor.is_none()
                && m.quote.is_none()
                && m.content.as_ref().is_some_and(|c| c.card.is_none())
        })
}

fn project(item: &Message, me: i64, at: &str) -> Post {
    let mut post = Post {
        platform: view::platform(item.platform.as_deref()),
        picture: crate::media::avatar(item.avatar_asset_id),
        labels: view::labels(&item.equipment),
        key: item.id.to_string().into(),
        author: item.nickname.as_str().into(),
        author_id: item.author.to_string().into(),
        initial: emoji::initial(&item.nickname).into(),
        at: at.into(),
        edited: item.edited_at.is_some(),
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
    post.files = crate::media::message_tiles(&content.attachments, &content.image_sizes);
    if let Some(q) = &item.quote {
        post.quote_key = q.id.to_string().into();
        post.quote = format!(
            "{}  ·  {}",
            q.nickname,
            q.summary.as_deref().unwrap_or("原消息已撤回")
        )
        .into();
    }
    let text: String = content.runs.iter().map(|r| r.text.as_str()).collect();
    if item.pinned {
        let summary = text.split_whitespace().collect::<Vec<_>>().join(" ");
        post.pin_summary = if !summary.is_empty() {
            summary.chars().take(150).collect::<String>().into()
        } else if let Some(card) = &content.card {
            card.title.as_str().into()
        } else if content.attachments.first().is_some_and(|a| a.is_video()) {
            "视频".into()
        } else {
            "图片".into()
        };
    }
    let mut videos = content
        .runs
        .iter()
        .filter_map(|r| r.player.as_ref())
        .peekable();
    if videos.peek().is_some() {
        post.players = ModelRc::new(VecModel::from(
            videos
                .map(|v| v.src.as_str().into())
                .collect::<Vec<SharedString>>(),
        ));
    }
    post.simple = content.runs.iter().all(|r| {
        !r.bold
            && !r.code
            && !r.strike
            && !r.italic
            && r.url.is_none()
            && !r.quote
            && r.mention.is_none()
    });
    if post.simple
        && !text.contains('\n')
        && text.chars().count() < 21
        && emoji::runs(&text).iter().any(|(_, is_emoji)| *is_emoji)
    {
        post.emoji_line = text.as_str().into();
    }
    if !post.simple {
        post.body = styled(&content.runs, &text);
    }
    if let Some(code) = content.runs.iter().find_map(|r| r.table.as_deref()) {
        post.table_code = code.into();
        post.table_only = content
            .runs
            .iter()
            .all(|r| r.table.is_some() || r.text.trim().is_empty())
            && content.attachments.is_empty();
        if post.table_only {
            post.pin_summary = format!("桌游邀请 · {code}").into();
        }
    }
    if let Some(invite) = content.runs.first().and_then(|r| r.assist.as_ref()) {
        post.assist_id = invite.device.as_str().into();
        post.assist_url = invite.url.as_str().into();
    }
    // Copy server-validated targets before presentation adds break points,
    // substitutes a player caption, or escapes Markdown.
    let mut urls = std::collections::HashSet::new();
    let mut links = Vec::new();
    for url in content
        .runs
        .iter()
        .filter_map(|r| r.url.as_deref())
        .chain(content.card.iter().filter_map(|c| c.url.as_deref()))
    {
        if url.is_empty() || !urls.insert(url) {
            continue;
        }
        let mut label = url.chars().take(44).collect::<String>();
        if label.len() < url.len() {
            label.push('…');
        }
        links.push(ListRow {
            key: url.into(),
            title: format!("{}  {label}", links.len() + 1).into(),
            ..Default::default()
        });
    }
    if !links.is_empty() {
        post.links = ModelRc::new(VecModel::from(links));
    }
    post.plain = text.into();
    if let Some(card) = &content.card {
        post.card_title = format!(
            "{}{}{}",
            card.icon,
            if card.icon.is_empty() { "" } else { " " },
            card.title
        )
        .into();
        post.card_url = card
            .url
            .as_deref()
            .and_then(crate::platform::web_target)
            .unwrap_or_default()
            .into();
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
        draft: false,
    }
}
// Keep volatile public lobby data out of message text and stored snapshots.
pub fn update_table(ui: &State, table: rble_desktop::tables::Table) {
    let entry = TableRoom {
        code: table.code.into(),
        game: table.game.into(),
        host: table.host.into(),
        seats: table.seats.into(),
        phase: table.state.into(),
        target: table.target.into(),
    };
    let model = ui.get_tables();
    if model.iter().any(|r| r == entry) {
        return;
    }
    let rows = std::iter::once(entry.clone())
        .chain(model.iter().filter(|r| r.code != entry.code))
        .take(64)
        .collect::<Vec<_>>();
    ui.set_tables(ModelRc::new(VecModel::from(rows)));
}

pub fn topics(ui: &State, view: &Snapshot, drafts: &[i64]) {
    ui.set_topics(ModelRc::new(VecModel::from(
        view.topics
            .iter()
            .map(|t| crate::Discussion {
                draft: drafts.contains(&t.id),
                ..discussion(t)
            })
            .collect::<Vec<_>>(),
    )));
}
pub fn display(ui: &State, view: &Snapshot, me: i64, drafts: &[i64]) {
    topics(ui, view, drafts);
    ui.set_topic(view.topic.as_ref().map(discussion).unwrap_or_default());
    ui.set_more_topics(view.more_topics.is_some());
    ui.set_can_start(view.access.create_topic);
    ui.set_forum(view.channel.profile.mode == Mode::Forum);
    let following = ui.get_at_bottom() && !ui.get_pins_visible() && !ui.get_finding();
    let old = ui.get_posts();
    let last = old
        .row_count()
        .checked_sub(1)
        .and_then(|i| old.row_data(i))
        .and_then(|p| p.key.parse::<i64>().ok());
    let profile = &view.channel.profile;
    ui.set_loaded(true);
    ui.set_voice_only(profile.mode == Mode::VoiceOnly);
    ui.set_announcement(profile.announcement.as_str().into());
    ui.set_description(profile.description.as_str().into());
    ui.set_can_upload(view.access.upload);
    ui.set_can_send(view.access.send);
    ui.set_can_pin(view.access.pin);
    ui.set_can_moderate(view.access.moderate);
    ui.set_older_cursor(
        view.before
            .map(|id| id.to_string())
            .unwrap_or_default()
            .into(),
    );
    let mut previous_day = String::new();
    let posts = view
        .messages
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let stamp = view::stamp(v.created_at);
            let (day, time) = stamp.split_once(' ').unwrap_or_default();
            let threaded = view.topic.is_some() || v.floor.is_some();
            let mut post = project(
                v,
                me,
                if threaded {
                    stamp.get(5..).unwrap_or(&stamp)
                } else {
                    time
                },
            );
            if !threaded && !day.is_empty() {
                if previous_day != day {
                    post.day = day.into();
                    previous_day.clear();
                    previous_day.push_str(day);
                } else if i > 0 {
                    post.grouped = groups(&view.messages[i - 1], v);
                }
            }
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
    let appended = view
        .messages
        .iter()
        .rev()
        .take_while(|m| last.is_none_or(|id| m.id > id))
        .count();
    // Replacing the model resets Slint's variable-height viewport to an
    // estimated index. Reconcile sorted message IDs so an append, edit, or
    // older page preserves the exact row and offset being read.
    if let Some(rows) = old.as_any().downcast_ref::<VecModel<Post>>() {
        for (i, post) in posts.into_iter().enumerate() {
            let id = view.messages[i].id;
            while rows
                .row_data(i)
                .is_some_and(|v| v.key.parse::<i64>().is_ok_and(|k| k < id))
            {
                rows.remove(i);
            }
            if let Some(existing) = rows.row_data(i) {
                if existing.key != post.key {
                    rows.insert(i, post);
                } else if existing != post {
                    rows.set_row_data(i, post);
                }
            } else {
                rows.push(post);
            }
        }
        while rows.row_count() > view.messages.len() {
            rows.remove(rows.row_count() - 1);
        }
    } else {
        ui.set_posts(ModelRc::new(VecModel::from(posts)));
    }
    ui.set_pins(ModelRc::new(VecModel::from(
        view.pins
            .iter()
            .map(|v| project(v, me, &view::stamp(v.created_at)))
            .collect::<Vec<_>>(),
    )));
    let videos = ui
        .get_posts()
        .iter()
        .chain(ui.get_pins().iter())
        .any(|post| post.players.row_count() > 0);
    if videos || ui.get_has_players() {
        ui.set_has_players(videos);
        ui.invoke_arrange_players();
    }
    if view.pins.is_empty() {
        ui.set_pins_visible(false)
    }
    if appended > 0 {
        ui.set_at_bottom(false);
        if last.is_none() && view.topic.is_none() || last.is_some() && following {
            position(ui, view, None, None);
        } else if last.is_some() {
            ui.set_new_count((ui.get_new_count() + appended as i32).min(100));
        }
    }
}

pub fn position(ui: &State, view: &Snapshot, target: Option<i64>, origin: Option<i64>) {
    let index = if let Some(id) = target {
        let Ok(index) = view.messages.binary_search_by_key(&id, |m| m.id) else {
            return;
        };
        index as i32
    } else {
        -1
    };
    ui.set_pins_visible(false);
    ui.set_show_topics(false);
    ui.set_restoring(false);
    ui.set_target_index(index);
    ui.set_target_key(target.map(|id| id.to_string()).unwrap_or_default().into());
    ui.set_return_key(origin.map(|id| id.to_string()).unwrap_or_default().into());
    ui.set_scroll_request(ui.get_scroll_request().wrapping_add(1));
}

pub fn restore(ui: &State, view: &Snapshot, mark: rble_desktop::ReadingPosition) {
    position(ui, view, Some(mark.id), None);
    ui.set_reading_key(mark.id.to_string().into());
    ui.set_reading_offset(mark.offset);
    // A sample scheduled by the previous viewport must not move the seek.
    ui.set_target_offset(mark.offset);
    ui.set_restoring(true);
    ui.set_at_bottom(false);
    ui.set_new_count(
        view.messages
            .iter()
            .filter(|m| m.id > mark.latest && m.content.is_some())
            .count()
            .min(100) as i32,
    );
}

pub fn clear_search(ui: &State) {
    ui.set_finding(false);
    ui.set_find_text("".into());
    ui.set_find_index(0);
    ui.set_find_total(0);
    ui.set_find_key("".into());
    ui.set_find_busy(false);
    ui.set_find_request(ui.get_find_request().wrapping_add(1));
}

pub fn clear_position(ui: &State) {
    clear_search(ui);
    ui.set_restoring(false);
    ui.set_reading_key("".into());
    ui.set_reading_offset(0);
    ui.set_new_count(0);
    ui.set_at_bottom(false);
    ui.set_target_index(-1);
    ui.set_target_key("".into());
    ui.set_return_key("".into());
    ui.set_highlight_key("".into());
}
pub fn clear(ui: &State) {
    ui.set_has_players(false);
    ui.invoke_clear_players();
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
    ui.set_discard("".into());
    ui.set_older_cursor("".into());
    clear_position(ui);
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

#[cfg(test)]
mod tests {
    use super::*;
    use rble_desktop::chat::{Content, Quote};

    fn plain() -> Message {
        Message {
            id: 1,
            author: 1,
            platform: None,
            nickname: "Trih".into(),
            profile_revision: 1,
            equipment: Default::default(),
            avatar_asset_id: None,
            created_at: 100,
            edited_at: None,
            floor: None,
            pinned: false,
            quote: None,
            content: Some(Content {
                image_sizes: vec![],
                text: "ok".into(),
                runs: vec![],
                card: None,
                attachments: vec![],
            }),
        }
    }

    #[test]
    fn headings_keep_adjacent_bold_text_without_literal_fences() {
        let bold = |text: &str| Run {
            text: text.to_owned(),
            bold: true,
            ..Default::default()
        };
        let plain = |text: &str| Run {
            text: text.to_owned(),
            ..Default::default()
        };
        let runs = [
            bold("一起 "),
            bold("出发"),
            bold("吧"),
            plain("\n"),
            plain("正文"),
        ];
        assert_eq!(
            styled(&runs, "一起 出发吧\n正文"),
            StyledText::from_markdown("**一起 出发吧**  \n正文").unwrap()
        );
    }

    #[test]
    fn copy_targets_are_verbatim_ordered_and_unique() {
        let mut msg = plain();
        let urls = [
            "https://rble.example/aabcdefghijklm?x=1&n=2#p",
            "tg://resolve?domain=rble",
        ];
        let c = msg.content.as_mut().unwrap();
        c.runs = [urls[0], urls[0], urls[1]]
            .into_iter()
            .map(|url| Run {
                text: "打开".into(),
                url: Some(url.into()),
                ..Default::default()
            })
            .collect();
        let post = project(&msg, 2, "");
        assert_eq!(post.plain, "打开打开打开");
        assert_eq!(post.links.row_count(), 2);
        for (i, target) in urls.into_iter().enumerate() {
            assert_eq!(post.links.row_data(i).unwrap().key, target);
        }
    }

    #[test]
    fn styled_text_keeps_complete_urls_and_literal_labels() {
        for target in [
            "https://rble.example/a_(b)?k=1&copy;&n=2",
            "tg://resolve?domain=rble",
            "my.app://open/42#page",
        ] {
            let run = Run {
                text: "打开 [文档]".into(),
                url: Some(target.into()),
                ..Default::default()
            };
            // Compare the whole Slint style, including the actual link destination.
            let expected = format!(r"[打开 \[文档\]]({})", target.replace('&', "&#38;"));
            let projected = styled(&[run], "打开 [文档]");
            assert_eq!(projected, StyledText::from_markdown(&expected).unwrap());
            assert_ne!(projected, StyledText::from_plain_text("打开 [文档]"));
        }
    }

    #[test]
    fn adjacent_messages_keep_context_on_both_sides_of_a_group() {
        let first = plain();
        let mut next = Message {
            id: 2,
            created_at: 399,
            ..plain()
        };
        assert!(groups(&first, &next));
        assert!(!groups(&next, &first));
        next.created_at = 400;
        assert!(!groups(&first, &next));
        for separate in [
            Message {
                platform: Some("watchos".into()),
                ..plain()
            },
            Message {
                author: 2,
                ..plain()
            },
            Message {
                nickname: "新昵称".into(),
                ..plain()
            },
            Message {
                pinned: true,
                ..plain()
            },
            Message {
                floor: Some(2),
                ..plain()
            },
            Message {
                content: None,
                ..plain()
            },
            Message {
                quote: Some(Quote {
                    id: 1,
                    nickname: "Trih".into(),
                    summary: None,
                }),
                ..plain()
            },
        ] {
            assert!(!groups(&first, &separate) && !groups(&separate, &first));
        }
    }
}
