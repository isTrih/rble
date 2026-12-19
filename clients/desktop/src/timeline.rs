//! Only the current voice visit owns a timeline. Switching channels cancels
//! in-flight reads and writes. WebSocket notifications coalesce into a single
//! revision fetch, without putting message bodies on the voice task.
use super::{Emit, Update, room::Intent};
use rble_core::{
    Error, MemberCard, Result, Session,
    chat::{self, Draft, Mode, Snapshot},
};
use serde::Deserialize;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::sleep,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatRequest {
    pub channel: u32,
    pub instance: String,
    pub action: ChatAction,
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatAction {
    Send { message: chat::Send },
    Edit { id: i64, body: Draft, nonce: String },
    Withdraw { id: i64 },
    Pin { id: i64, pinned: bool },
    Older,
    Reload,
}
impl ChatAction {
    fn submission(&self) -> Option<&str> {
        match self {
            Self::Send { message } => Some(&message.nonce),
            Self::Edit { nonce, .. } => Some(nonce),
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
    pub online: bool,
}

const WINDOW: usize = 256;
/// A history page must never consume a newer revision or clear current pins.
/// A delta with no changes deliberately omits the pin list.
fn merge(current: &mut Option<Snapshot>, mut page: Snapshot, older: bool) -> Result<()> {
    if let Some(old) = current.as_mut()
        && (page.delta || older)
    {
        if page.channel.instance != old.channel.instance
            || page.revision < old.revision
            || page.channel.profile.mode != old.channel.profile.mode
        {
            return Err(Error::Protocol);
        }
        let mut messages: BTreeMap<_, _> = std::mem::take(&mut old.messages)
            .into_iter()
            .map(|m| (m.id, m))
            .collect();
        let first = messages.first_key_value().map(|(id, _)| *id);
        for item in page.messages {
            // Updating a much older pinned post must not create a hole in the
            // scrollback. A pinned post is available separately in page.pins.
            if !older && first.is_some_and(|id| item.id < id) {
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
            old.access = page.access;
            old.channel = page.channel;
            old.revision = page.revision;
        }
        while messages.len() > WINDOW {
            messages.pop_first();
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
}
struct Visit<'a> {
    id: u32,
    session: &'a Session,
    voice: &'a watch::Sender<Intent>,
    emit: &'a Emit,
    snapshot: Option<Snapshot>,
}
impl Visit<'_> {
    fn publish(&mut self, cards: &mut watch::Receiver<BTreeMap<i64, MemberCard>>, force: bool) {
        let changed = {
            let data = cards.borrow_and_update();
            self.snapshot
                .as_mut()
                .is_some_and(|page| refresh_authors(page, &data))
        };
        if changed || force {
            (self.emit)(Update::Messages {
                snapshot: self.snapshot.clone().map(Box::new),
            });
        }
    }
    async fn fetch(
        &mut self,
        request: &Fetch,
        cards: &mut watch::Receiver<BTreeMap<i64, MemberCard>>,
    ) -> Result<()> {
        let (since, before) = match request {
            Fetch::Full => (None, None),
            Fetch::Newer => (self.snapshot.as_ref().map(|v| v.revision), None),
            Fetch::Older(id) => (None, Some(*id)),
        };
        let read = self.session.channel(self.id, since, before);
        let page = if matches!(request, Fetch::Full) {
            let (page, directory) = tokio::try_join!(read, self.session.directory())?;
            self.voice
                .send_modify(|v| v.directory = Some(Arc::new(directory)));
            page
        } else {
            read.await?
        };
        if page.delta
            && since == Some(page.revision)
            && page.messages.is_empty()
            && self.snapshot.as_ref().is_some_and(|s| {
                s.access == page.access && s.channel.instance == page.channel.instance
            })
        {
            return Ok(());
        }
        merge(&mut self.snapshot, page, before.is_some())?;
        // A card update may already have been consumed before this older
        // history page arrived. Reapply the newest known revision on merge.
        self.publish(cards, true);
        Ok(())
    }
    async fn command(&self, request: &ChatRequest) -> Result<Fetch> {
        let Some(view) = self.snapshot.as_ref() else {
            return Err(Error::Api(409, "voice_required".into()));
        };
        if request.channel != self.id || view.channel.instance != request.instance {
            return Err(Error::Api(409, "channel_changed".into()));
        }
        match &request.action {
            ChatAction::Reload => return Ok(Fetch::Full),
            ChatAction::Older => return Ok(view.before.map_or(Fetch::Newer, Fetch::Older)),
            ChatAction::Pin { id, pinned } => {
                self.session.pin_message(self.id, *id, *pinned).await?
            }
            ChatAction::Withdraw { id } => self.session.withdraw_message(self.id, *id).await?,
            ChatAction::Edit { id, body, .. } => {
                self.session.edit_message(self.id, *id, body).await?
            }
            ChatAction::Send { message } => {
                let result = self.session.send_message(self.id, message).await;
                // The same nonce is safe after an ambiguous network outcome.
                if matches!(result, Err(Error::Transport | Error::Timeout)) {
                    self.session.send_message(self.id, message).await?;
                } else {
                    result?;
                }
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
                    Err(e) => {
                        let pending = matches!(&e,Error::Api(409,s) if s=="voice_required" || s=="channel_changed");
                        if self.snapshot.take().is_some() {
                            (self.emit)(Update::Messages { snapshot: None });
                        }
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
                    self.publish(cards, false);
                },
                changed=changes.changed()=>{
                    if changed.is_err(){return Ok(())}
                    let update=*changes.borrow_and_update();
                    next=Some(if update.full!=flags.full {Fetch::Full}else{Fetch::Newer});
                    flags=update;
                },
                command=commands.recv()=>{
                    let Some(command)=command else{return Ok(())};
                    let result=self.command(&command).await;
                    command.action.acknowledge(result.is_ok(),self.emit);
                    match result {
                        Ok(request)=>next=Some(request),
                        Err(Error::Revoked)=>return Err(Error::Revoked),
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
    mut current: watch::Receiver<Option<u32>>,
    voice: &watch::Sender<Intent>,
    mut changes: watch::Receiver<Invalidation>,
    mut commands: mpsc::Receiver<Box<ChatRequest>>,
    mut cards: watch::Receiver<BTreeMap<i64, MemberCard>>,
    emit: &Emit,
) -> Result<()> {
    loop {
        let active = *current.borrow_and_update();
        emit(Update::Messages { snapshot: None });
        let work = async {
            if let Some(id) = active {
                Visit {
                    id,
                    session,
                    voice,
                    snapshot: None,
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
    fn message(id: i64) -> chat::Message {
        chat::Message {
            id,
            author: 2,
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
        }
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
