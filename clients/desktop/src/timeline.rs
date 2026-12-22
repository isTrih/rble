//! One browsed conversation owns the timeline. Changing selection cancels
//! in-flight reads and writes. WebSocket notifications coalesce into a single
//! revision fetch, without putting message bodies on the voice task.
use super::{Emit, MessageMatch, Place, Update, find::Finder};
use rble_core::{
    Error, MemberCard, Result, Session,
    chat::{self, Destination, Draft, Mode, Snapshot},
};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    time::Duration,
};
use tokio::{
    sync::{mpsc, watch},
    time::sleep,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatRequest {
    pub channel: u32,
    pub instance: String,
    pub topic: Option<i64>,
    pub action: ChatAction,
}
impl ChatRequest {
    fn belongs_to(&self, dest: &Destination) -> bool {
        self.channel == dest.channel && self.instance == dest.instance && self.topic == dest.topic
    }
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatAction {
    Send {
        message: chat::Send,
    },
    Edit {
        id: i64,
        body: Draft,
        nonce: String,
    },
    Withdraw {
        id: i64,
    },
    Pin {
        id: i64,
        pinned: bool,
    },
    Older {
        #[serde(default)]
        before: Option<i64>,
    },
    Remember {
        id: Option<i64>,
        #[serde(default)]
        offset: i32,
    },
    Locate {
        id: i64,
        origin: Option<i64>,
    },
    Find {
        request: u32,
        query: String,
    },
    FindStep {
        request: u32,
        older: bool,
    },
    MoreTopics,
    Seen {
        id: i64,
    },
    StartTopic {
        draft: chat::NewTopic,
        nonce: String,
    },
    TopicSettings {
        id: i64,
        settings: chat::TopicSettings,
    },
    Reload,
}
impl ChatAction {
    fn submission(&self) -> Option<&str> {
        match self {
            Self::Send { message } => Some(&message.nonce),
            Self::Edit { nonce, .. } | Self::StartTopic { nonce, .. } => Some(nonce),
            _ => None,
        }
    }
    pub(super) fn acknowledge(&self, success: bool, emit: &Emit) {
        if let Some(nonce) = self.submission() {
            emit(Update::Submission {
                nonce: nonce.to_owned(),
                success,
            });
        }
    }
}

#[derive(Default, Clone, Copy)]
pub(super) struct Invalidation {
    pub full: u64,
    pub active: u64,
    pub online: bool,
}

const WINDOW: usize = 256;

/// UI coordinates are specific to this installation. No message content,
/// drafts or search strings leave the view or survive a signed-in session.
#[derive(Clone, Copy, Serialize)]
pub struct ReadingPosition {
    pub id: i64,
    pub offset: i32,
    pub latest: i64,
}

pub(super) struct Selection {
    pub current: watch::Sender<Option<Destination>>,
    pub preview: watch::Sender<Option<Destination>>,
    positions: RefCell<VecDeque<(Destination, ReadingPosition)>>,
    mentions: RefCell<VecDeque<(Destination, i64)>>,
}

impl Selection {
    pub fn new() -> Self {
        Self {
            current: watch::Sender::new(None),
            preview: watch::Sender::new(None),
            positions: RefCell::default(),
            mentions: RefCell::default(),
        }
    }

    pub fn restrict(&self, places: &[Place]) {
        let visible = |p: &Place, d: &Destination| {
            p.id == Some(d.channel) && p.instance == d.instance && p.preview.can_browse
        };
        let can_read = |d: &Destination| {
            places.iter().any(|p| {
                visible(p, d)
                    && p.mode != Mode::VoiceOnly
                    && (p.mode != Mode::Forum || d.topic.is_some())
            })
        };
        self.positions.borrow_mut().retain(|(d, _)| can_read(d));
        self.mentions.borrow_mut().retain(|(d, _)| can_read(d));
        self.preview.send_if_modified(|target| {
            target
                .take_if(|d| {
                    !places
                        .iter()
                        .any(|p| visible(p, d) && p.mode == Mode::Mixed)
                })
                .is_some()
        });
        self.current.send_if_modified(|current| {
            current
                .take_if(|d| !places.iter().any(|p| visible(p, d)))
                .is_some()
        });
    }

    // Notification taps can outlive the initial history page. Only accept a
    // message observed on this account's authenticated stream, in this visit's
    // exact channel instance and thread. History still rechecks the server ACL.
    pub(super) fn note_mention(&self, dest: &Destination, id: i64) -> bool {
        let mut items = self.mentions.borrow_mut();
        if items.iter().any(|(_, m)| *m == id) {
            return false;
        }
        if items.len() >= 128 {
            items.pop_front();
        }
        items.push_back((dest.clone(), id));
        true
    }

    fn mentioned(&self, dest: &Destination, id: i64) -> bool {
        self.mentions
            .borrow()
            .iter()
            .any(|(d, m)| d == dest && *m == id)
    }

    fn read(&self, dest: &Destination) -> Option<ReadingPosition> {
        self.positions
            .borrow()
            .iter()
            .find(|(d, _)| d == dest)
            .map(|(_, pos)| *pos)
    }

    fn forget(&self, dest: &Destination) {
        self.positions.borrow_mut().retain(|(d, _)| d != dest);
    }

    fn remember(&self, dest: &Destination, page: &Snapshot, id: Option<i64>, offset: i32) {
        let Some(id) = id else {
            return self.forget(dest);
        };
        if !contains(page, id) {
            return;
        }
        // Moving around in history doesn't acknowledge new arrivals. Keep
        // counting from the first departure until the reader reaches the end.
        let latest = self.read(dest).map_or_else(
            || page.messages.last().map_or(id, |m| m.id),
            |mark| mark.latest,
        );
        self.forget(dest);
        let mut positions = self.positions.borrow_mut();
        if positions.len() >= 32 {
            positions.pop_front();
        }
        positions.push_back((
            dest.clone(),
            ReadingPosition {
                id,
                offset: offset.clamp(-131072, 131072),
                latest,
            },
        ));
    }
}

/// A history page must never consume a newer revision or clear current pins.
/// A delta with no changes deliberately omits the pin list.
fn merge(current: &mut Option<Snapshot>, mut page: Snapshot, older: bool) -> Result<()> {
    if let Some(old) = current.as_mut()
        && (page.delta || older)
    {
        if page.channel.instance != old.channel.instance
            || page.topic.as_ref().map(|t| t.id) != old.topic.as_ref().map(|t| t.id)
            || page.revision < old.revision
            || page.channel.profile.mode != old.channel.profile.mode
        {
            return Err(Error::Protocol);
        }
        let mut messages: BTreeMap<_, _> = std::mem::take(&mut old.messages)
            .into_iter()
            .map(|m| (m.id, m))
            .collect();
        let first = messages.values().find(|m| m.floor != Some(1)).map(|m| m.id);
        for item in page.messages {
            // Updating a much older pinned post must not create a hole in the
            // scrollback. A pinned post is available separately in page.pins.
            if !older && item.floor != Some(1) && first.is_some_and(|id| item.id < id) {
                continue;
            }
            messages.insert(item.id, item);
        }
        if older {
            old.before = page.before;
        } else {
            if page.revision != old.revision {
                old.pins = page.pins;
            }
            old.peer_read = page.peer_read;
            old.access = page.access;
            old.channel = page.channel;
            old.topic = page.topic;
            old.topics = page.topics;
            old.more_topics = page.more_topics;
            old.revision = page.revision;
        }
        while messages.len() > WINDOW {
            if let Some(id) = messages.values().find(|m| m.floor != Some(1)).map(|m| m.id) {
                messages.remove(&id);
            } else {
                break;
            }
        }
        old.messages = messages.into_values().collect();
        if old.messages.len() == WINDOW {
            old.before = None;
        }
    } else {
        if page.delta {
            return Err(Error::Protocol);
        }
        if page.channel.profile.mode == Mode::VoiceOnly {
            page.messages.clear();
            page.pins.clear();
            page.before = None;
        }
        *current = Some(page);
    }
    Ok(())
}

// Refresh the visible author on messages and pins without losing scrollback
// or consuming a later message revision. Cards are already fetched by Room.
fn refresh_authors(snapshot: &mut Snapshot, cards: &BTreeMap<i64, MemberCard>) -> bool {
    let mut changed = false;
    for message in snapshot.messages.iter_mut().chain(&mut snapshot.pins) {
        if let Some(card) = cards.get(&message.author)
            && card.profile_revision > message.profile_revision
        {
            message.profile_revision = card.profile_revision;
            message.nickname.clone_from(&card.nickname);
            message.equipment.clone_from(&card.equipment);
            message.avatar_asset_id = card.avatar_asset_id;
            changed = true;
        }
    }
    changed
}

enum Fetch {
    Full,
    Newer,
    Older(i64),
    Topics(i64),
    None,
}
struct Visit<'a> {
    dest: Destination,
    selection: &'a Selection,
    session: &'a Session,
    emit: &'a Emit,
    snapshot: Option<Snapshot>,
    sent: Option<i64>,
    finder: Finder,
}

fn contains(page: &Snapshot, id: i64) -> bool {
    page.messages.binary_search_by_key(&id, |m| m.id).is_ok()
}

impl ReadingPosition {
    /// A busy chat may have advanced beyond the current 256-message window
    /// while closed or in the tray. Don't mark the entire chat read.
    pub fn resolve(self, page: &Snapshot) -> Option<Self> {
        if contains(page, self.id) {
            return Some(self);
        }
        let row = page
            .messages
            .iter()
            .find(|m| m.id >= self.id && m.floor != Some(1))?;
        Some(Self {
            id: row.id,
            offset: 0,
            ..self
        })
    }
}

fn sent_visible(sent: &mut Option<i64>, page: &Snapshot) -> bool {
    sent.take_if(|id| contains(page, *id)).is_some()
}

impl Visit<'_> {
    fn clear_snapshot(&mut self) {
        self.finder = Finder::default();
        if self.snapshot.take().is_some() {
            (self.emit)(Update::Messages {
                snapshot: None,
                reading: None,
                follow: false,
            });
        }
    }

    fn search_result(&self, result: MessageMatch) {
        (self.emit)(Update::MessageSearch {
            destination: self.dest.clone(),
            result,
        });
    }

    fn position(&self, target: Option<i64>, origin: Option<i64>) {
        (self.emit)(Update::MessagePosition {
            destination: self.dest.clone(),
            target,
            origin,
        });
    }

    // Read through a previously displayed ID using the same authenticated
    // channel and topic. Publish once, never once per intermediate page.
    async fn backfill(&mut self, id: i64) -> Result<()> {
        for _ in 0..8 {
            let Some(page) = self.snapshot.as_ref() else {
                break;
            };
            if contains(page, id) || page.messages.len() >= WINDOW {
                break;
            }
            let Some(before) = page.before.filter(|&cursor| id > 0 && cursor > id) else {
                break;
            };
            let older = match self.session.channel(&self.dest, None, Some(before)).await {
                Ok(page) => page,
                // This can happen mid-lookup, before the roster sees an ACL
                // change. Never republish partially fetched history then.
                Err(e @ Error::Api(403 | 404 | 409, _)) => {
                    self.selection.forget(&self.dest);
                    self.clear_snapshot();
                    return Err(e);
                }
                Err(e) => return Err(e),
            };
            if older.before.is_some_and(|v| v >= before) {
                return Err(Error::Protocol);
            }
            merge(&mut self.snapshot, older, true)?;
        }
        Ok(())
    }

    fn publish(
        &mut self,
        cards: &mut watch::Receiver<BTreeMap<i64, MemberCard>>,
        force: bool,
        reading: Option<ReadingPosition>,
    ) {
        let changed = {
            let data = cards.borrow_and_update();
            self.snapshot
                .as_mut()
                .is_some_and(|page| refresh_authors(page, &data))
        };
        // Deliver the scroll instruction and its rows together. A separate
        // event can arrive after the user has already tapped the new reply.
        let follow = self
            .snapshot
            .as_ref()
            .is_some_and(|s| sent_visible(&mut self.sent, s));
        if follow {
            self.selection.forget(&self.dest);
        }
        if changed || force || follow {
            (self.emit)(Update::Messages {
                snapshot: self.snapshot.clone().map(Box::new),
                reading: reading.filter(|_| !follow),
                follow,
            });
            if let Some(page) = &self.snapshot
                && let Some(result) = self.finder.refresh(page)
            {
                self.search_result(result);
            }
        }
    }
    async fn fetch(
        &mut self,
        request: &Fetch,
        cards: &mut watch::Receiver<BTreeMap<i64, MemberCard>>,
    ) -> Result<()> {
        let (since, before) = match request {
            Fetch::None => return Ok(()),
            Fetch::Topics(before) => {
                let next = self.session.more_topics(&self.dest, *before).await?;
                if let Some(snapshot) = self.snapshot.as_mut() {
                    for t in next.topics {
                        if !snapshot.topics.iter().any(|old| old.id == t.id) {
                            snapshot.topics.push(t)
                        }
                    }
                    snapshot.more_topics = next.more_topics;
                    self.publish(cards, true, None);
                }
                return Ok(());
            }
            Fetch::Full => (None, None),
            Fetch::Newer => (self.snapshot.as_ref().map(|v| v.revision), None),
            Fetch::Older(id) => (None, Some(*id)),
        };
        let page = self.session.channel(&self.dest, since, before).await?;
        if let (Some(cursor), Some(next)) = (before, page.before)
            && next >= cursor
        {
            return Err(Error::Protocol);
        }
        if page.delta
            && since == Some(page.revision)
            && page.messages.is_empty()
            && self.snapshot.as_ref().is_some_and(|s| {
                s.access == page.access
                    && s.peer_read == page.peer_read
                    && s.channel.instance == page.channel.instance
            })
        {
            if self.sent.is_some() {
                self.publish(cards, false, None);
            }
            return Ok(());
        }
        let opening = self.snapshot.is_none();
        let refresh = !page.delta && before.is_none();
        merge(&mut self.snapshot, page, before.is_some())?;
        let mut reading = None;
        if refresh && let Some(mark) = self.selection.read(&self.dest) {
            // A slow history request must not stall the newly opened chat.
            match tokio::time::timeout(Duration::from_millis(1500), self.backfill(mark.id)).await {
                Ok(Err(Error::Timeout | Error::Transport)) | Err(_) | Ok(Ok(())) => (),
                Ok(Err(e)) => return Err(e),
            }
            let restored = self.snapshot.as_ref().and_then(|page| mark.resolve(page));
            if restored.is_none() {
                self.selection.forget(&self.dest);
            }
            // Background refreshes may replace the current page. Refill the
            // working set but let the visible list retain its live offset.
            if opening {
                reading = restored;
            }
        }
        // A card update may already have been consumed before this older
        // history page arrived. Reapply the newest known revision on merge.
        self.publish(cards, true, reading);
        Ok(())
    }
    async fn command(
        &mut self,
        request: &ChatRequest,
        cards: &mut watch::Receiver<BTreeMap<i64, MemberCard>>,
    ) -> Result<Fetch> {
        let Some(view) = self.snapshot.as_ref() else {
            return Err(Error::Api(409, "channel_changed".into()));
        };
        if !request.belongs_to(&self.dest) || view.channel.instance != request.instance {
            // An automatic read receipt can be waiting in the queue when
            // the user opens another conversation. Never send it there.
            if matches!(
                request.action,
                ChatAction::Seen { .. }
                    | ChatAction::Older { .. }
                    | ChatAction::Remember { .. }
                    | ChatAction::Find { .. }
                    | ChatAction::FindStep { .. }
            ) {
                return Ok(Fetch::None);
            }
            return Err(Error::Api(409, "channel_changed".into()));
        }
        match &request.action {
            ChatAction::Reload => return Ok(Fetch::Full),
            ChatAction::MoreTopics => {
                return Ok(view.more_topics.map_or(Fetch::None, Fetch::Topics));
            }
            ChatAction::Seen { id } => {
                self.session.read_through(&self.dest, *id).await?;
                return Ok(Fetch::None);
            }
            ChatAction::StartTopic { draft, .. } => {
                self.session.start_topic(&self.dest, draft).await?;
                return Ok(Fetch::Full);
            }
            ChatAction::TopicSettings { id, settings } => {
                self.session
                    .topic_settings(&self.dest, *id, settings)
                    .await?;
                return Ok(Fetch::Full);
            }
            ChatAction::Older { before } => {
                // A scroll callback for the previous page can be waiting behind
                // the request which just fetched it. Never advance twice.
                return Ok(match view.before {
                    Some(id) if before.is_none_or(|cursor| cursor == id) => Fetch::Older(id),
                    _ => Fetch::None,
                });
            }
            ChatAction::Remember { id, offset } => {
                self.selection.remember(&self.dest, view, *id, *offset);
                return Ok(Fetch::None);
            }
            ChatAction::Find { request, query } => {
                let result = self.finder.start(view, *request, query);
                self.search_result(result);
                return Ok(Fetch::None);
            }
            ChatAction::FindStep { request, older } => {
                if let Some(result) = self.finder.step(*request, *older) {
                    self.search_result(result);
                }
                return Ok(Fetch::None);
            }
            ChatAction::Locate { id, origin } => {
                let referenced = view.messages.iter().chain(&view.pins).any(|row| {
                    Some(row.id) == *origin && row.quote.as_ref().is_some_and(|q| q.id == *id)
                });
                if !contains(view, *id)
                    && !referenced
                    && !view.pins.iter().any(|row| row.id == *id)
                    && !self.selection.mentioned(&self.dest, *id)
                {
                    return Err(Error::Api(409, "channel_changed".into()));
                }
                if !contains(view, *id) {
                    self.backfill(*id).await?;
                    self.publish(cards, true, None);
                }
                if let Some(page) = &self.snapshot
                    && contains(page, *id)
                {
                    self.position(Some(*id), origin.filter(|&source| contains(page, source)));
                } else {
                    (self.emit)(Update::Failure {
                        message: "原消息已移除或超出当前可加载的记录。",
                    });
                }
                return Ok(Fetch::None);
            }
            ChatAction::Pin { id, pinned } => {
                self.session.pin_message(&self.dest, *id, *pinned).await?
            }
            ChatAction::Withdraw { id } => self.session.withdraw_message(&self.dest, *id).await?,
            ChatAction::Edit { id, body, .. } => {
                self.session.edit_message(&self.dest, *id, body).await?
            }
            ChatAction::Send { message } => {
                let result = self.session.send_message(&self.dest, message).await;
                // The same nonce is safe after an ambiguous network outcome.
                let id = if matches!(result, Err(Error::Transport | Error::Timeout)) {
                    self.session.send_message(&self.dest, message).await?
                } else {
                    result?
                };
                self.sent = Some(id);
            }
        }
        Ok(Fetch::Newer)
    }
    async fn run(
        mut self,
        commands: &mut mpsc::Receiver<Box<ChatRequest>>,
        changes: &mut watch::Receiver<Invalidation>,
        cards: &mut watch::Receiver<BTreeMap<i64, MemberCard>>,
    ) -> Result<()> {
        let mut flags = *changes.borrow_and_update();
        let mut next = Some(Fetch::Full);
        let mut failures = 0u8;
        loop {
            if let Some(request) = next.take() {
                match self.fetch(&request, cards).await {
                    Ok(()) => failures = 0,
                    Err(Error::Revoked) => return Err(Error::Revoked),
                    Err(e @ (Error::Transport | Error::Timeout))
                        if matches!(request, Fetch::Older(_)) =>
                    {
                        // Leave the current page and its cursor intact for a retry.
                        (self.emit)(Update::failure(&e));
                    }
                    Err(Error::Api(404, _))
                        if self.dest.topic.is_some() && !matches!(request, Fetch::Topics(_)) =>
                    {
                        self.selection.forget(&self.dest);
                        (self.emit)(Update::Messages {
                            snapshot: None,
                            reading: None,
                            follow: false,
                        });
                        (self.emit)(Update::TopicGone {
                            destination: self.dest.clone(),
                        });
                        // The outer select cancels this visit on navigation. Do
                        // not retry a deleted first post or send to its parent.
                        while let Some(request) = commands.recv().await {
                            request.action.acknowledge(false, self.emit);
                        }
                        return Ok(());
                    }
                    Err(e) => {
                        let pending = matches!(&e,Error::Api(409,s) if s=="voice_required" || s=="channel_changed");
                        if pending || matches!(e, Error::Api(403 | 404, _)) {
                            self.selection.forget(&self.dest);
                        }
                        self.clear_snapshot();
                        if !pending && failures == 0 || failures == 6 {
                            (self.emit)(Update::failure(&e));
                        }
                        let delay = Duration::from_millis((65u64 << failures.min(8)).min(15000));
                        failures = failures.saturating_add(1);
                        sleep(delay).await;
                        next = Some(Fetch::Full);
                        continue;
                    }
                }
            }
            tokio::select! {
                changed=cards.changed()=>{
                    if changed.is_err(){return Ok(())}
                    self.publish(cards, false, None);
                },
                changed=changes.changed()=>{
                    if changed.is_err(){return Ok(())}
                    let update=*changes.borrow_and_update();
                    if update.full!=flags.full {next=Some(Fetch::Full)}else if update.active!=flags.active {next=Some(Fetch::Newer)}
                    flags=update;
                },
                command=commands.recv()=>{
                    let Some(command)=command else{return Ok(())};
                    let result=self.command(&command,cards).await;
                    command.action.acknowledge(result.is_ok(),self.emit);
                    match result {
                        Ok(request)=>next=Some(request),
                        Err(Error::Revoked)=>return Err(Error::Revoked),
                        Err(_) if self.snapshot.is_none()=>next=Some(Fetch::Full),
                        Err(e)=>(self.emit)(Update::failure(&e)),
                    }
                },
                _=sleep(Duration::from_secs(4)),if !flags.online=>next=Some(Fetch::Newer),
            }
        }
    }
}

pub(super) async fn run(
    session: &Session,
    selection: &Selection,
    mut changes: watch::Receiver<Invalidation>,
    mut commands: mpsc::Receiver<Box<ChatRequest>>,
    mut cards: watch::Receiver<BTreeMap<i64, MemberCard>>,
    emit: &Emit,
) -> Result<()> {
    let mut current = selection.current.subscribe();
    loop {
        let active = current.borrow_and_update().clone();
        emit(Update::Messages {
            snapshot: None,
            reading: None,
            follow: false,
        });
        let work = async {
            if let Some(dest) = active {
                Visit {
                    dest,
                    selection,
                    session,
                    snapshot: None,
                    sent: None,
                    finder: Finder::default(),
                    emit,
                }
                .run(&mut commands, &mut changes, &mut cards)
                .await
            } else {
                while let Some(command) = commands.recv().await {
                    command.action.acknowledge(false, emit);
                }
                Ok(())
            }
        };
        tokio::select! {
            biased;
            changed=current.changed()=>if changed.is_err(){return Ok(())},
            result=work=>return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mention_navigation_is_bound_to_session_channel_and_thread() {
        let selected = Selection::new();
        let mut dest = Destination {
            channel: 2,
            instance: "room".into(),
            topic: Some(9),
        };
        assert!(selected.note_mention(&dest, 11));
        assert!(!selected.note_mention(&dest, 11));
        assert!(selected.mentioned(&dest, 11));
        assert!(!Selection::new().mentioned(&dest, 11));
        dest.topic = None;
        assert!(!selected.mentioned(&dest, 11));
        dest.topic = Some(9);
        selected.restrict(&[]);
        assert!(!selected.mentioned(&dest, 11));
    }

    #[test]
    fn queued_receipts_never_target_another_instance_or_topic() {
        let read = ChatRequest {
            channel: 4,
            instance: "before".into(),
            topic: Some(10),
            action: ChatAction::Seen { id: 13 },
        };
        let mut dest = Destination {
            channel: 4,
            instance: "before".into(),
            topic: Some(10),
        };
        assert!(read.belongs_to(&dest));
        dest.topic = None;
        assert!(!read.belongs_to(&dest));
        dest.topic = Some(10);
        dest.instance = "after".into();
        assert!(!read.belongs_to(&dest));
        dest.instance = "before".into();
        dest.channel = 5;
        assert!(!read.belongs_to(&dest));
    }

    fn message(id: i64) -> chat::Message {
        chat::Message {
            floor: None,
            id,
            author: 2,
            platform: None,
            profile_revision: 1,
            nickname: "成员".into(),
            equipment: Default::default(),
            avatar_asset_id: None,
            created_at: 1,
            edited_at: None,
            content: None,
            quote: None,
            pinned: false,
        }
    }
    fn page(revision: i64, ids: &[i64]) -> Snapshot {
        Snapshot {
            channel: chat::Channel {
                icon_upload_id: None,
                id: 0,
                instance: "room-a".into(),
                profile: Default::default(),
            },
            access: Default::default(),
            revision,
            messages: ids.iter().map(|&id| message(id)).collect(),
            pins: vec![],
            before: ids.first().copied(),
            delta: false,
            topics: vec![],
            topic: None,
            more_topics: None,
            peer_read: None,
            opener: None,
        }
    }
    #[test]
    fn voice_excerpts_are_bounded_and_exclude_withdrawals_and_private_conversations() {
        let mut view = page(1, &[1, 2, 3, 4, 5]);
        for message in &mut view.messages {
            if message.id == 4 {
                continue;
            }
            message.content = Some(chat::Content {
                image_sizes: vec![],
                text: "not the markdown source".into(),
                runs: vec![chat::Run {
                    text: format!("   消息\n  {}", message.id),
                    url: Some("https://example.org/".into()),
                    ..Default::default()
                }],
                card: None,
                attachments: vec![],
            });
        }
        let excerpts = super::super::excerpts;
        let result = excerpts(&view);
        assert_eq!(
            result.iter().map(|row| row.1.as_str()).collect::<Vec<_>>(),
            ["消息 2", "消息 3", "消息 5"]
        );
        for mode in [Mode::Direct, Mode::Forum, Mode::VoiceOnly] {
            view.channel.profile.mode = mode;
            assert!(excerpts(&view).is_empty());
        }
    }

    #[test]
    fn reading_is_bounded_to_a_session_instance_topic_and_authorized_rows() {
        let marks = Selection::new();
        let mut dest = Destination {
            channel: 0,
            instance: "room-a".into(),
            topic: None,
        };
        let view = page(1, &[3, 6, 7]);
        marks.remember(&dest, &view, Some(3), 42);
        marks.remember(&dest, &view, Some(4), 90);
        let saved = marks.read(&dest).unwrap();
        assert_eq!((saved.id, saved.offset, saved.latest), (3, 42, 7));
        let updated = page(2, &[3, 6, 7, 9, 10]);
        marks.remember(&dest, &updated, Some(6), 42);
        assert_eq!(marks.read(&dest).unwrap().latest, 7);
        marks.remember(&dest, &updated, None, 0);
        marks.remember(&dest, &updated, Some(6), 42);
        assert_eq!(marks.read(&dest).unwrap().latest, 10);
        assert!(Selection::new().read(&dest).is_none());
        let shifted = saved.resolve(&page(2, &[9, 10])).unwrap();
        assert_eq!((shifted.id, shifted.offset, shifted.latest), (9, 0, 7));
        assert!(saved.resolve(&page(3, &[])).is_none());
        dest.topic = Some(7);
        assert!(marks.read(&dest).is_none());
        marks.remember(&dest, &view, Some(6), i32::MAX);
        assert_eq!(marks.read(&dest).unwrap().offset, 131072);
        dest.topic = None;
        let mut place = Place {
            id: Some(0),
            instance: "room-a".into(),
            name: String::new(),
            avatar: String::new(),
            icon_upload_id: None,
            mode: Mode::Mixed,
            preview: chat::Preview {
                can_browse: true,
                ..Default::default()
            },
        };
        marks.restrict(std::slice::from_ref(&place));
        assert_eq!(marks.read(&dest).unwrap().offset, 42);
        marks.current.send_replace(Some(dest.clone()));
        marks.preview.send_replace(Some(dest.clone()));
        place.mode = Mode::VoiceOnly;
        marks.restrict(std::slice::from_ref(&place));
        assert!(marks.read(&dest).is_none());
        assert!(marks.current.borrow().is_some());
        assert!(marks.preview.borrow().is_none());
        place.mode = Mode::Mixed;
        marks.remember(&dest, &view, Some(6), 12);
        place.preview.can_browse = false;
        marks.restrict(&[place]);
        assert!(marks.read(&dest).is_none());
        assert!(marks.current.borrow().is_none());
        for id in 1..=40 {
            dest.topic = Some(id);
            marks.remember(&dest, &view, Some(6), 0);
        }
        assert_eq!(marks.positions.borrow().len(), 32);
        marks.remember(&dest, &view, None, 0);
        assert!(marks.read(&dest).is_none());
        dest.topic = Some(39);
        dest.instance = "room-b".into();
        assert!(marks.read(&dest).is_none());
    }

    #[test]
    fn find_is_local_and_uses_only_visible_runs_not_urls_quotes_pins_or_raw_ids() {
        let mut view = page(1, &[2, 6, 8]);
        let mut row = message(6);
        row.content = Some(chat::Content {
            image_sizes: vec![],
            text: "[Voice](https://secret.invalid)@{member:42}".into(),
            runs: vec![
                chat::Run {
                    text: "Voice".into(),
                    url: Some("https://secret.invalid".into()),
                    ..Default::default()
                },
                chat::Run {
                    text: "@三氢🌙".into(),
                    bold: true,
                    ..Default::default()
                },
            ],
            attachments: vec![],
            card: None,
        });
        row.quote = Some(chat::Quote {
            id: 2,
            nickname: "旧名字".into(),
            summary: Some("撤回的内容".into()),
        });
        view.messages[1] = row.clone();
        row.id = 1;
        row.nickname = "仅置顶".into();
        view.pins.push(row);
        let mut finder = Finder::default();
        for word in ["  voICE@三氢🌙 ", "成员", "氢"] {
            let result = finder.start(&view, 5, word);
            assert_eq!(
                (result.index, result.total, result.selected),
                (1, 1, Some(6))
            );
            assert!(result.jump);
        }
        for word in [
            "secret",
            "member",
            "旧名字",
            "撤回",
            "仅置顶",
            "   ",
            &"x".repeat(4097),
        ] {
            assert_eq!(finder.start(&view, 7, word).total, 0);
        }
        assert!(finder.step(7, true).is_none());
    }

    #[test]
    fn find_steps_wrap_and_refresh_keeps_the_selected_id_without_scrolling() {
        let mut view = page(3, &[3, 6, 9]);
        for row in &mut view.messages {
            row.content = Some(chat::Content {
                image_sizes: vec![],
                text: String::new(),
                runs: vec![],
                attachments: vec![],
                card: Some(chat::Card {
                    title: "活动".into(),
                    ..Default::default()
                }),
            });
        }
        let mut finder = Finder::default();
        assert_eq!(finder.start(&view, 34, "活动").selected, Some(9));
        assert!(finder.step(33, false).is_none());
        assert_eq!(finder.step(34, false).unwrap().selected, Some(3));
        assert_eq!(finder.step(34, true).unwrap().selected, Some(9));
        assert_eq!(finder.step(34, true).unwrap().selected, Some(6));
        assert!(finder.refresh(&view).is_none());
        view.messages.push(chat::Message {
            id: 12,
            ..view.messages[0].clone()
        });
        let update = finder.refresh(&view).unwrap();
        assert_eq!(
            (update.index, update.total, update.selected),
            (3, 4, Some(6))
        );
        assert!(!update.jump);
        view.messages[1].content = None;
        let gone = finder.refresh(&view).unwrap();
        assert!(!gone.jump);
        assert_eq!((gone.index, gone.total, gone.selected), (0, 3, None));
        assert_eq!(finder.step(34, true).unwrap().selected, Some(12));
        finder.start(&view, 35, "");
        assert!(finder.step(34, true).is_none() && finder.refresh(&view).is_none());
    }

    #[test]
    fn follow_only_the_confirmed_send_once_after_it_enters_the_timeline() {
        let mut sent = Some(102);
        assert!(!sent_visible(&mut sent, &page(11, &[99, 101])));
        assert!(!sent_visible(&mut sent, &page(12, &[99, 101, 103])));
        let merged = page(13, &[99, 101, 102, 103]);
        assert!(sent_visible(&mut sent, &merged));
        assert!(!sent_visible(&mut sent, &merged));
        assert!(!sent_visible(&mut None, &merged));
    }
    #[test]
    fn a_card_updates_matching_authors_and_pins_without_rolling_back_newer_messages() {
        let mut loaded = page(12, &[4, 5, 6]);
        loaded.pins.push(message(1));
        loaded.messages[1].author = 3;
        loaded.messages[2].profile_revision = 4;
        let equipment: rble_core::Equipment = serde_json::from_value(
            serde_json::json!({"title":[{"id":1,"asset_id":1,"revision":1,"label":"队长"}]}),
        )
        .unwrap();
        let cards = BTreeMap::from([(
            2,
            MemberCard {
                client_version: None,
                cover_asset_id: None,
                away: false,
                id: 2,
                nickname: "新昵称".into(),
                level: 1,
                profile_revision: 3,
                location: None,
                equipment: equipment.clone(),
                avatar_asset_id: Some(23),
            },
        )]);
        assert!(refresh_authors(&mut loaded, &cards));
        assert_eq!(loaded.messages[0].equipment, equipment);
        assert_eq!(loaded.pins[0].avatar_asset_id, Some(23));
        assert_eq!(loaded.pins[0].nickname, "新昵称");
        assert_eq!(loaded.messages[1].nickname, "成员");
        assert_eq!(loaded.messages[2].profile_revision, 4);
        assert_eq!((loaded.revision, loaded.before), (12, Some(4)));
        assert!(!refresh_authors(&mut loaded, &cards));
    }
    #[test]
    fn paging_does_not_swallow_updates_or_make_holes() {
        let mut state = Some(page(4, &[8, 9]));
        state.as_mut().unwrap().pins.push(message(1));
        merge(&mut state, page(6, &[6, 7]), true).unwrap();
        let pending = state.as_ref().unwrap();
        assert_eq!(pending.revision, 4);
        assert_eq!(pending.pins.len(), 1);
        let mut delta = page(6, &[1, 8, 10]);
        delta.delta = true;
        delta.messages[1].edited_at = Some(9);
        merge(&mut state, delta, false).unwrap();
        let view = state.unwrap();
        assert!(view.pins.is_empty());
        assert_eq!(
            view.messages.iter().map(|m| m.id).collect::<Vec<_>>(),
            vec![6, 7, 8, 9, 10]
        );
        assert_eq!(view.messages[2].edited_at, Some(9));
        assert_eq!(view.before, Some(6));
    }
    #[test]
    fn clearing_voice_only_and_replaced_instances() {
        let mut state = Some(page(4, &[8, 9]));
        let mut stale = page(5, &[10]);
        stale.delta = true;
        stale.channel.instance = "room-b".into();
        assert!(merge(&mut state, stale, false).is_err());
        let mut silent = page(7, &[11]);
        silent.pins.push(message(4));
        silent.channel.profile.mode = Mode::VoiceOnly;
        merge(&mut state, silent, false).unwrap();
        let view = state.unwrap();
        assert!(view.messages.is_empty() && view.pins.is_empty() && view.before.is_none());
    }
}
