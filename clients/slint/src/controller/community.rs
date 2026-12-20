use super::{Controller, State, chat, messages, view};
use crate::{Lane, Member};
use rble_desktop::{ChatAction, Command, MessageMatch, Place, emoji};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::collections::VecDeque;

#[derive(Default)]
pub(super) struct Inbox {
    pub(super) places: Vec<Place>,
    current: Option<chat::Destination>,
    drafts: VecDeque<Saved>,
    last_seen: Option<i64>,
    pub(super) reading: Option<rble_desktop::ReadingPosition>,
    pub(super) trail: Vec<i64>,
}

impl Inbox {
    pub(super) fn has_drafts(&self) -> bool {
        !self.drafts.is_empty()
    }

    pub(super) fn topic_drafts(&self, page: &chat::Snapshot) -> Vec<i64> {
        self.drafts
            .iter()
            .filter(|saved| {
                saved.target.channel == page.channel.id
                    && saved.target.instance == page.channel.instance
            })
            .filter_map(|saved| saved.target.topic)
            .collect()
    }
}

struct Saved {
    target: chat::Destination,
    text: SharedString,
    aliases: super::editor::Aliases,
    reply: Option<i64>,
    quote: SharedString,
    editing: SharedString,
    title: SharedString,
    tags: SharedString,
    thread: SharedString,
    composing: bool,
    files: (Vec<chat::Attachment>, bool),
    pending: Option<String>,
}

fn matches(p: &Place, d: &chat::Destination) -> bool {
    p.id == Some(d.channel) && p.instance == d.instance
}

fn lane(p: &Place, draft: bool) -> Lane {
    let view = &p.preview;
    let hint = if !view.can_browse {
        "仅限频道内成员".into()
    } else if !view.announcement.is_empty() {
        format!("公告 · {}", view.announcement)
    } else if !view.members.is_empty() {
        view.members
            .iter()
            .take(4)
            .map(|m| m.nickname.as_str())
            .collect::<Vec<_>>()
            .join("、")
    } else if !view.latest.is_empty() {
        view.latest.clone()
    } else {
        match p.mode {
            chat::Mode::VoiceOnly => "纯语音",
            chat::Mode::Forum => "文字论坛",
            chat::Mode::Mixed => "暂无消息",
            chat::Mode::Direct => "私聊",
        }
        .into()
    };
    Lane {
        id: p.id.map_or(-1, |v| v as i32),
        label: p.name.as_str().into(),
        draft,
        heading: p.id.is_none(),
        avatar: p.avatar.as_str().into(),
        enter: view.can_join,
        browse: view.can_browse,
        forum: p.mode == chat::Mode::Forum,
        voice_only: p.mode == chat::Mode::VoiceOnly,
        depth: 0,
        unread: view.unread.min(100) as i32,
        direct: p.mode == chat::Mode::Direct,
        mentions: view.mentions.min(100) as i32,
        mention_topic: view
            .mention_topic
            .map(|id| id.to_string().into())
            .unwrap_or_default(),
        count: view.members.len() as i32,
        hint: hint.into(),
    }
}

impl Controller {
    pub(super) fn selected_place(&self) -> Option<&Place> {
        let d = self.inbox.current.as_ref()?;
        self.inbox.places.iter().find(|p| matches(p, d))
    }

    pub(super) fn render_people(&self) {
        if !self.visible {
            return;
        }
        let ui = self.window.global::<State>();
        if let Some(room) = &self.room {
            let occupants = self
                .selected_place()
                .map_or(&[][..], |p| p.preview.members.as_slice());
            view::room(&ui, room, &self.active, occupants);
            if ui.get_browsing() == room.current as i32 {
                return;
            }
        }
        let Some(p) = self.selected_place() else {
            ui.set_members(ModelRc::default());
            return;
        };
        let peers = p
            .preview
            .members
            .iter()
            .map(|m| Member {
                name: m.nickname.as_str().into(),
                connection: view::connection(m.quality),
                user_id: i32::try_from(m.id).unwrap_or_default(),
                letter: emoji::initial(&m.nickname).into(),
                mine: m.id == self.account_id,
                location: "语音中".into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        ui.set_members(ModelRc::new(VecModel::from(peers)));
    }

    pub(super) fn render_community(&self) {
        if !self.visible {
            return;
        }
        let ui = self.window.global::<State>();
        ui.set_lanes(ModelRc::new(VecModel::from(
            self.inbox
                .places
                .iter()
                .map(|p| lane(p, self.inbox.drafts.iter().any(|d| matches(p, &d.target))))
                .collect::<Vec<_>>(),
        )));
        ui.set_browsing(self.inbox.current.as_ref().map_or(-1, |d| d.channel as i32));
        if let Some(place) = self.selected_place() {
            ui.set_destination(place.name.as_str().into());
            ui.set_direct(place.mode == chat::Mode::Direct);
            ui.set_may_join(place.preview.can_join);
            ui.set_may_browse(place.preview.can_browse);
            ui.set_voice_only(place.mode == chat::Mode::VoiceOnly);
            ui.set_forum(place.mode == chat::Mode::Forum);
            ui.set_announcement(place.preview.announcement.as_str().into());
            ui.set_description(place.preview.description.as_str().into());
        }
        self.render_people();
    }

    pub(super) fn community(&mut self, items: Vec<Place>) {
        let allowed = |d: &chat::Destination| {
            items
                .iter()
                .any(|p| matches(p, d) && p.preview.can_browse && p.mode != chat::Mode::VoiceOnly)
        };
        self.inbox.drafts.retain(|v| allowed(&v.target));
        let previous = self.selected_place().map(|p| p.preview.can_browse);
        self.inbox.places = items;
        match self.selected_place() {
            Some(p) if Some(p.preview.can_browse) == previous => self.render_community(),
            Some(p) => {
                let channel = p.id.unwrap() as i32;
                self.inbox.current = None;
                self.browse(channel, None);
            }
            None => {
                self.inbox.current = None;
                self.clear_chat();
                if let Some(id) = self
                    .inbox
                    .places
                    .iter()
                    .find(|p| p.preview.can_browse)
                    .and_then(|p| p.id)
                {
                    self.select(id, None);
                } else {
                    self.render_community();
                }
            }
        }
    }

    pub fn browse(&mut self, id: i32, topic: Option<i64>) {
        if let Ok(id) = u32::try_from(id) {
            self.open(0, None);
            self.select(id, topic);
        }
    }

    fn select(&mut self, id: u32, topic: Option<i64>) {
        let Some(p) = self.inbox.places.iter().find(|p| p.id == Some(id)) else {
            return;
        };
        let dest = chat::Destination {
            channel: id,
            instance: p.instance.clone(),
            topic,
        };
        let allowed = p.preview.can_browse;
        if self.inbox.current.as_ref() == Some(&dest) {
            return;
        }
        if !self.desktop.dispatch(Command::Browse {
            destination: allowed.then(|| dest.clone()),
        }) {
            self.update_error("无法打开该频道。");
            return;
        }
        let window = self.window.clone_strong();
        let ui = window.global::<State>();
        // Restore before inserting the outgoing draft. With a full cache the
        // destination may itself be the oldest draft.
        let restored = self
            .inbox
            .drafts
            .iter()
            .position(|d| d.target == dest)
            .and_then(|pos| self.inbox.drafts.remove(pos));
        if let Some(target) = self.inbox.current.take()
            && self.inbox.places.iter().any(|p| {
                matches(p, &target) && p.preview.can_browse && p.mode != chat::Mode::VoiceOnly
            })
            && (!ui.get_draft().is_empty()
                || self.reply.is_some()
                || !ui.get_editing().is_empty()
                || !ui.get_topic_title().is_empty()
                || !ui.get_topic_tags().is_empty()
                || !ui.get_thread_source().is_empty()
                || self.files.parts().is_some())
        {
            if self.inbox.drafts.len() >= 16 {
                self.inbox.drafts.pop_front();
            }
            self.inbox.drafts.push_back(Saved {
                target,
                text: ui.get_draft(),
                aliases: std::mem::take(&mut self.editor.aliases),
                reply: self.reply,
                quote: ui.get_reply(),
                editing: ui.get_editing(),
                title: ui.get_topic_title(),
                tags: ui.get_topic_tags(),
                thread: ui.get_thread_source(),
                composing: ui.get_composing(),
                files: self.files.take_draft(),
                pending: self.pending.take(),
            });
        }
        self.clear_chat();
        if let Some(d) = restored {
            ui.set_draft(d.text);
            self.editor.aliases = d.aliases;
            self.reply = d.reply;
            ui.set_reply(d.quote);
            ui.set_editing(d.editing);
            ui.set_topic_title(d.title);
            ui.set_topic_tags(d.tags);
            ui.set_thread_source(d.thread);
            ui.set_composing(d.composing);
            self.files.restore_draft(&ui, d.files);
            self.pending = d.pending;
            ui.set_pending(self.pending.is_some());
        }
        self.inbox.current = Some(dest);
        self.inbox.last_seen = None;
        self.render_community();
    }

    pub(super) fn topic_gone(&mut self, dest: chat::Destination) {
        self.inbox.drafts.retain(|d| d.target != dest);
        if self.inbox.current.as_ref() == Some(&dest) {
            self.inbox.current = None;
            self.select(dest.channel, None);
            let ui = self.active_ui();
            ui.set_error(false);
            ui.set_message("讨论已移除，已返回频道。".into());
        }
    }

    pub(super) fn submitted_away(&mut self, nonce: &str, success: bool) {
        if let Some(pos) = self
            .inbox
            .drafts
            .iter()
            .position(|d| d.pending.as_deref() == Some(nonce))
        {
            if success {
                self.inbox.drafts.remove(pos);
                self.render_community();
                if self.visible
                    && let Some(page) = &self.snapshot
                {
                    messages::topics(
                        &self.window.global::<State>(),
                        page,
                        &self.inbox.topic_drafts(page),
                    );
                }
            } else {
                self.inbox.drafts[pos].pending = None;
            }
        }
    }

    pub(super) fn messages(
        &mut self,
        snapshot: Option<Box<chat::Snapshot>>,
        reading: Option<rble_desktop::ReadingPosition>,
        follow: bool,
    ) {
        let Some(page) = snapshot else {
            if self.snapshot.take().is_some() {
                let ui = self.window.global::<State>();
                self.inbox.trail.clear();
                self.inbox.reading = None;
                messages::clear_position(&ui);
                ui.set_loaded(false);
                ui.set_can_send(false);
                ui.set_can_upload(false);
                ui.set_posts(ModelRc::default());
                ui.set_pins(ModelRc::default());
                ui.set_topics(ModelRc::default());
                ui.set_can_start(false);
            }
            return;
        };
        if !self.inbox.current.as_ref().is_some_and(|d| {
            d.channel == page.channel.id
                && d.instance == page.channel.instance
                && d.topic == page.topic.as_ref().map(|t| t.id)
        }) {
            return;
        }
        if page.channel.profile.mode == chat::Mode::VoiceOnly
            && self
                .snapshot
                .as_ref()
                .is_none_or(|s| s.channel.profile.mode != chat::Mode::VoiceOnly)
        {
            self.clear_chat();
        }
        if self.snapshot.is_none() || follow {
            self.inbox.reading = reading;
        }
        if follow {
            self.inbox.trail.clear();
        }
        if self.visible {
            let ui = self.window.global::<State>();
            messages::display(&ui, &page, self.account_id, &self.inbox.topic_drafts(&page));
            if follow {
                self.close_find();
                messages::position(&ui, &page, None, None);
            } else if let Some(mark) = reading {
                messages::restore(&ui, &page, mark);
            }
            if !self.inbox.trail.is_empty() {
                if ui.get_return_key().is_empty() {
                    self.inbox.trail.clear();
                } else {
                    self.inbox
                        .trail
                        .retain(|id| page.messages.binary_search_by_key(id, |m| m.id).is_ok());
                    ui.set_return_key(
                        self.inbox
                            .trail
                            .last()
                            .map(ToString::to_string)
                            .unwrap_or_default()
                            .into(),
                    );
                }
            }
        }
        self.snapshot = Some(page);
        self.seen();
    }

    pub(super) fn message_position(
        &mut self,
        destination: chat::Destination,
        target: Option<i64>,
        origin: Option<i64>,
    ) {
        // messages() already validates the channel instance and topic before caching.
        if self.inbox.current.as_ref() != Some(&destination) {
            return;
        }
        if target.is_none() {
            self.inbox.reading = None;
        }
        if self.visible
            && let Some(view) = &self.snapshot
        {
            let ui = self.window.global::<State>();
            if let Some(id) = origin {
                self.inbox.trail.retain(|v| *v != id && Some(*v) != target);
                self.inbox.trail.push(id);
            } else {
                self.inbox.trail.clear();
            }
            messages::position(&ui, view, target, self.inbox.trail.last().copied());
            if target.is_none() {
                self.close_find();
            }
        }
    }

    pub(super) fn close_find(&self) {
        let ui = self.window.global::<State>();
        if ui.get_finding() {
            messages::clear_search(&ui);
            self.chat(ChatAction::Find {
                request: ui.get_find_request() as u32,
                query: String::new(),
            });
        }
    }

    pub(super) fn search_result(&mut self, destination: chat::Destination, result: MessageMatch) {
        let ui = self.window.global::<State>();
        if !ui.get_finding()
            || self.inbox.current.as_ref() != Some(&destination)
            || result.request != ui.get_find_request() as u32
        {
            return;
        }
        ui.set_find_busy(false);
        ui.set_find_index(result.index as i32);
        ui.set_find_total(result.total as i32);
        ui.set_find_key(
            result
                .selected
                .map(|id| id.to_string())
                .unwrap_or_default()
                .into(),
        );
        if result.jump
            && self.visible
            && ui.get_can_find()
            && let (Some(id), Some(page)) = (result.selected, &self.snapshot)
        {
            self.inbox.trail.clear();
            messages::position(&ui, page, Some(id), None);
        }
    }

    pub(super) fn seen(&mut self) {
        let Some(page) = self.snapshot.as_ref() else {
            return;
        };
        let ui = self.window.global::<State>();
        if !self.visible
            || ui.get_restoring()
            || ui.get_panel() != 0
            || ui.get_pins_visible()
            || ui.get_show_topics()
            || ui.get_viewer()
            || ui.get_new_chat()
            || (!ui.get_at_bottom()
                && !(page.channel.profile.mode == chat::Mode::Forum && page.topic.is_none()))
        {
            return;
        }
        let newest = if page.channel.profile.mode == chat::Mode::Forum && page.topic.is_none() {
            page.topics.iter().map(|t| t.id).max()
        } else {
            page.messages.last().map(|m| m.id)
        };
        if let Some(id) = newest
            && self.inbox.last_seen.is_none_or(|old| id > old)
            && self.chat(ChatAction::Seen { id })
        {
            self.inbox.last_seen = Some(id)
        }
    }

    pub(super) fn start_topic(&mut self, source: Option<i64>, post: Option<chat::Send>) {
        let ui = self.window.global::<State>();
        if self.pending.is_some() || !ui.get_can_start() {
            return;
        }
        let title = ui.get_topic_title().trim().to_owned();
        if title.is_empty() {
            self.update_error("请填写标题。");
            return;
        }
        let tags = ui
            .get_topic_tags()
            .split([' ', '，', ','])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let nonce = post.as_ref().map_or_else(chat::nonce, |v| v.nonce.clone());
        let draft = chat::NewTopic {
            title,
            tags,
            post,
            source,
        };
        if self.chat(ChatAction::StartTopic {
            draft,
            nonce: nonce.clone(),
        }) {
            ui.set_pending(true);
            self.pending = Some(nonce);
        }
    }

    pub(super) fn discuss(&mut self, op: &str, key: &str) {
        if op == "more" {
            self.chat(ChatAction::MoreTopics);
            return;
        }
        let Ok(id) = key.parse::<i64>() else { return };
        let Some(view) = &self.snapshot else { return };
        let ui = self.window.global::<State>();
        let topic = view.topic.iter().chain(&view.topics).find(|t| t.id == id);
        match op {
            "thread" if topic.is_some() => self.browse(view.channel.id as i32, Some(id)),
            "thread" if view.access.create_topic => {
                ui.set_thread_source(key.into());
                ui.set_topic_title("".into());
                ui.set_topic_tags("".into());
                ui.set_pins_visible(false);
            }
            "start" if ui.get_thread_source() == key => self.start_topic(Some(id), None),
            _ => {
                let Some(t) = topic else { return };
                let mut settings = chat::TopicSettings::default();
                match op {
                    "topic-pin" if view.access.pin => settings.pinned = Some(!t.pinned),
                    "topic-lock" if view.access.moderate => settings.locked = Some(!t.locked),
                    "topic-archive" if view.access.moderate => {
                        settings.archived = Some(!t.archived)
                    }
                    _ => return,
                }
                self.chat(ChatAction::TopicSettings { id, settings });
            }
        }
    }
}
