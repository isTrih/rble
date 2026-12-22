//! The UI only sees roster changes and speaking transitions. There are no
//! per-packet callbacks, polling timers, or audio buffers on the main thread.
use super::{Emit, Update};
use rble_core::{
    Error, MemberCard, Result, Session,
    audio::{Engine, Options, Playback, Status},
    chat::{Directory, Mode},
    voice::{Channel, Event, Member, Roster, Voice},
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Weak},
    time::Duration,
};
use tokio::{
    sync::watch,
    task::JoinSet,
    time::{Instant, sleep, sleep_until},
};

#[derive(Serialize, Clone)]
pub struct Peer {
    #[serde(flatten)]
    pub member: Member,
    pub display: String,
    pub flag: String,
    pub region: String,
    pub level: Option<i64>,
    pub volume: u16,
    pub avatar_asset_id: Option<i64>,
    pub equipment: rble_core::Equipment,
}
#[derive(Serialize, Clone)]
pub struct Lane {
    #[serde(flatten)]
    pub channel: Channel,
    pub depth: u8,
}
#[derive(Serialize, Clone)]
pub struct Navigation {
    /// A section heading intentionally has no routable voice id.
    pub id: Option<u32>,
    pub name: String,
    pub avatar: String,
    pub icon_upload_id: Option<i64>,
    pub instance: String,
    pub depth: u8,
    pub voice_only: bool,
    pub can_enter: bool,
}
fn navigation(lanes: &[Lane], directory: Option<&Directory>) -> Vec<Navigation> {
    let mut rows = Vec::new();
    let mut known = BTreeMap::new();
    if let Some(dir) = directory {
        for c in &dir.channels {
            known.insert(c.id, c);
        }
    }
    let mut remaining = BTreeMap::new();
    for lane in lanes {
        let c = &lane.channel;
        let info = known.get(&c.id);
        if directory.is_some() && info.is_none() {
            continue;
        }
        remaining.insert(
            c.id,
            Navigation {
                id: Some(c.id),
                depth: lane.depth,
                name: info
                    .map(|v| &v.nickname)
                    .filter(|n| !n.is_empty())
                    .unwrap_or(&c.name)
                    .clone(),
                icon_upload_id: info.and_then(|v| v.icon_upload_id),
                avatar: info.map(|v| v.avatar.clone()).unwrap_or_default(),
                instance: info.map(|v| v.instance.clone()).unwrap_or_default(),
                voice_only: info.is_some_and(|v| v.mode == Mode::VoiceOnly),
                can_enter: c.can_enter != Some(false),
            },
        );
    }
    if let Some(dir) = directory {
        let by_key: BTreeMap<_, _> = dir.channels.iter().map(|c| (&c.instance, c.id)).collect();
        for section in &dir.layout.sections {
            rows.push(Navigation {
                id: None,
                name: section.title.clone(),
                avatar: String::new(),
                icon_upload_id: None,
                instance: String::new(),
                depth: 0,
                voice_only: false,
                can_enter: false,
            });
            for key in &section.channels {
                if let Some(mut row) = by_key.get(key).and_then(|id| remaining.remove(id)) {
                    row.depth = 0;
                    rows.push(row);
                }
            }
        }
    }
    rows.extend(
        lanes
            .iter()
            .filter_map(|lane| remaining.remove(&lane.channel.id)),
    );
    rows
}

#[derive(Serialize, Clone)]
pub struct Room {
    pub session: u32,
    pub current: u32,
    pub channels: Vec<Lane>,
    pub navigation: Vec<Navigation>,
    pub members: Vec<Peer>,
    pub udp: bool,
}
impl Room {
    fn view(roster: &Roster, cards: &BTreeMap<i64, MemberCard>, intent: &Intent) -> Self {
        let mut members: Vec<_> = roster
            .members
            .values()
            .map(|m| {
                let card = m.user_id.and_then(|id| cards.get(&i64::from(id)));
                let location = card.and_then(|c| c.location.as_ref());
                Peer {
                    member: m.clone(),
                    avatar_asset_id: card.and_then(|c| c.avatar_asset_id),
                    volume: m
                        .user_id
                        .and_then(|id| intent.levels.get(&id))
                        .copied()
                        .unwrap_or(100),
                    display: card
                        .map(|c| c.nickname.clone())
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| m.username.clone()),
                    flag: location.map(|v| v.flag.clone()).unwrap_or_default(),
                    region: location.map(|v| v.area.clone()).unwrap_or_default(),
                    level: card.map(|c| c.level),
                    equipment: card.map(|c| c.equipment.clone()).unwrap_or_default(),
                }
            })
            .collect();
        members.sort_by(|a, b| {
            a.member
                .channel
                .cmp(&b.member.channel)
                .then_with(|| a.display.cmp(&b.display))
        });
        let mut tree: BTreeMap<u32, Vec<&Channel>> = BTreeMap::new();
        for c in roster.channels.values().filter(|c| c.id != 0) {
            tree.entry(c.parent.unwrap_or(0)).or_default().push(c);
        }
        for children in tree.values_mut() {
            children.sort_by(|a, b| {
                a.position
                    .cmp(&b.position)
                    .then_with(|| a.name.cmp(&b.name))
            });
        }
        let mut stack = vec![(0, 0u8)];
        let mut visited = BTreeSet::new();
        let mut channels = Vec::with_capacity(roster.channels.len());
        while let Some((id, depth)) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            if let Some(channel) = roster.channels.get(&id) {
                channels.push(Lane {
                    channel: channel.clone(),
                    depth,
                });
            }
            if let Some(list) = tree.get(&id) {
                stack.extend(
                    list.iter()
                        .rev()
                        .map(|channel| (channel.id, (depth + 1).min(8))),
                );
            }
        }
        Self {
            session: roster.session,
            current: roster.current().map_or(0, |m| m.channel),
            navigation: navigation(&channels, intent.directory.as_deref()),
            channels,
            members,
            udp: roster.udp,
        }
    }
}

#[derive(Clone)]
pub(super) struct Intent {
    pub enabled: bool,
    pub channel: Option<u32>,
    pub audio: Options,
    pub engine: Weak<Engine>,
    pub cutoff: u64,
    pub levels: Arc<BTreeMap<u32, u16>>,
    pub directory: Option<Arc<Directory>>,
    pub tunnel: bool,
    pub refresh: u64,
    pub changed_member: Option<i64>,
    pub diagnostics: u64,
    pub routing: bool,
    pub route: u64,
    pub attempt: u64,
    pub wake: u64,
}
impl Default for Intent {
    fn default() -> Self {
        Self {
            enabled: false,
            channel: None,
            audio: Options::listen_only(),
            engine: Weak::new(),
            cutoff: 0,
            levels: Default::default(),
            directory: None,
            tunnel: false,
            refresh: 0,
            changed_member: None,
            diagnostics: 0,
            routing: false,
            route: 0,
            attempt: 0,
            wake: 0,
        }
    }
}
impl Intent {
    // The watch channel can coalesce a release immediately followed by a
    // press. Close the live gate at dispatch, even in that case. Never keep
    // the voice connection alive from the UI or the preferences task.
    pub(super) fn suspend(&mut self, silence_output: bool) {
        self.cutoff = self.cutoff.wrapping_add(1);
        if let Some(engine) = self.engine.upgrade() {
            engine.suspend(silence_output);
        }
    }
    fn apply_input(
        &self,
        audio: &Engine,
        rx: &watch::Receiver<Self>,
        roster: &Roster,
        switching: bool,
    ) {
        // Hold this short read guard through configure. An earlier roster
        // update cannot undo a concurrent UI-side release or leave.
        let latest = rx.borrow();
        if latest.enabled && self.cutoff == latest.cutoff {
            audio.configure(self.effective(roster, switching));
        }
    }
    pub(super) fn leave(&mut self) {
        self.suspend(true);
        self.routing = false;
        self.enabled = false;
        self.channel = None;
        self.audio.pressed = false;
        self.audio.muted = true;
        self.audio.clear_safety_pause();
    }

    pub(super) fn refresh_cards(&mut self, member: Option<i64>) {
        self.refresh = self.refresh.wrapping_add(1);
        self.changed_member = member;
    }
    fn apply_levels(&self, audio: &Engine, roster: &Roster) {
        let levels = roster
            .members
            .values()
            .filter_map(|m| self.levels.get(&m.user_id?).map(|v| (m.session, *v)))
            .collect();
        audio.set_levels(levels);
    }
    fn effective(&self, roster: &Roster, switching: bool) -> Options {
        let mut options = self.audio.clone();
        if self.routing {
            options.muted = true;
            options.deaf = true;
            return options;
        }
        // Keep the input stream warm, but no samples may enter the encoder
        // until the relay confirms the actual destination. Do not change the
        // user's mute, output or PTT preferences.
        if switching {
            options.push_to_talk = true;
            options.pressed = false;
        }
        if let Some(me) = roster.current() {
            options.muted |= me.muted || me.suppressed || me.deafened;
            options.deaf |= me.deafened;
        } else {
            options.muted = true;
        }
        options
    }
}

#[derive(Default)]
struct Speakers {
    live: BTreeMap<u32, Instant>,
    local: Option<u32>,
    sent: Vec<u32>,
}
impl Speakers {
    fn publish(&mut self, emit: &Emit) {
        let mut sessions: Vec<_> = self.live.keys().copied().collect();
        sessions.extend(self.local);
        if sessions != self.sent {
            self.sent = sessions.clone();
            emit(Update::Speaking { sessions });
        }
    }
    fn received(&mut self, id: u32, stop: bool, emit: &Emit) {
        // The decoder already consumed this packet. Bridge short VAD gaps only
        // in the visual indicator. A terminator alone must never light a row.
        if stop {
            if let Some(until) = self.live.get_mut(&id) {
                *until = Instant::now() + Duration::from_millis(210);
            }
        } else if self
            .live
            .insert(id, Instant::now() + Duration::from_millis(320))
            .is_none()
        {
            self.publish(emit)
        }
    }
}
async fn expire(at: Option<Instant>) {
    match at {
        Some(t) => sleep_until(t).await,
        None => std::future::pending().await,
    }
}

enum Refresh {
    Roster,
    All,
    Member(i64),
}
struct Cards {
    trace: super::diagnostics::Trace,
    session: Session,
    ids: BTreeSet<i64>,
    data: watch::Sender<BTreeMap<i64, MemberCard>>,
    dirty: BTreeSet<i64>,
    pending: JoinSet<Result<Vec<MemberCard>>>,
}
impl Cards {
    fn load(&mut self, roster: &Roster, refresh: Refresh) {
        let ids: BTreeSet<_> = roster
            .members
            .values()
            .filter_map(|m| m.user_id.map(i64::from))
            .collect();
        match refresh {
            Refresh::Roster if ids == self.ids => return,
            Refresh::Roster => {}
            Refresh::All => self.dirty.clone_from(&ids),
            Refresh::Member(id) => {
                if !ids.contains(&id) {
                    return;
                }
                self.dirty.insert(id);
            }
        }
        self.ids = ids;
        self.dirty.retain(|id| self.ids.contains(id));
        self.data.send_if_modified(|cards| {
            let len = cards.len();
            cards.retain(|id, _| self.ids.contains(id));
            len != cards.len()
        });
        // Drop completed results as well as cancelling outstanding requests.
        // An already completed response must not win after an invalidation.
        self.pending = JoinSet::new();
        let wanted = {
            let data = self.data.borrow();
            self.ids
                .iter()
                .filter(|id| self.dirty.contains(id) || !data.contains_key(id))
                .copied()
                .collect::<Vec<_>>()
        };
        if !wanted.is_empty() {
            let session = self.session.clone();
            self.pending.spawn(async move {
                sleep(Duration::from_millis(100)).await;
                session.members(&wanted).await
            });
        }
    }
    fn display(&self, roster: &Roster, intent: &Intent, moving: &Option<Move>, emit: &Emit) {
        // Rejoining can land in the default room while the server applies
        // the last destination. Do not publish this as a new channel visit.
        if moving.is_some() {
            return;
        }
        let room = Room::view(roster, &self.data.borrow(), intent);
        emit(Update::Voice {
            phase: "connected",
            room: Some(Box::new(room)),
        })
    }
}
// UserState requests share a server-side leaky bucket. Keep a single
// in-flight move, coalesce later clicks and retry only the latest destination
// if the server silently ignored the request. Never retry a denied move.
struct Move {
    sent: u32,
    wanted: u32,
    deadline: Instant,
    retried: bool,
}
impl Move {
    fn new(id: u32) -> Self {
        Self {
            sent: id,
            wanted: id,
            deadline: Instant::now() + Duration::from_millis(1200),
            retried: false,
        }
    }
    fn queued(&self, current: Option<u32>) -> Option<Self> {
        (self.wanted != self.sent && Some(self.wanted) != current).then(|| Self::new(self.wanted))
    }
}
fn stalled(before: Playback, after: Playback, options: &Options) -> bool {
    (!options.deaf && before.output_callbacks == after.output_callbacks)
        || (!options.muted && before.input_callbacks == after.input_callbacks)
}

async fn connected(
    mut cards: Cards,
    mut voice: Voice,
    controls: &watch::Sender<Intent>,
    rx: &mut watch::Receiver<Intent>,
    emit: &Emit,
    last_channel: &mut Option<u32>,
    current: &watch::Sender<Option<u32>>,
) -> Result<()> {
    let mut roster = voice.roster();
    let mut intent = rx.borrow_and_update().clone();
    if !intent.enabled {
        return Ok(());
    }
    let sender = voice.sender();
    let (mute, deaf) = intent.audio.wire_mute();
    sender.mute(mute, deaf).await?;
    if intent.tunnel {
        sender.tunnel_only(true).await?;
    }
    let initial = roster.current().map(|me| me.channel);
    let mut moving = intent
        .channel
        .or(*last_channel)
        .filter(|id| Some(*id) != initial && roster.channels.contains_key(id))
        .map(Move::new);
    if let Some(request) = &moving {
        sender.join(request.sent).await?;
    }
    let mut mute_check = Some(Instant::now() + Duration::from_millis(1500));
    // Publish the emergency stop before ever allowing capture.
    let audio = Arc::new(Engine::start(
        sender.clone(),
        roster.visit,
        intent.effective(&roster, true),
    )?);
    controls.send_modify(|v| v.engine = Arc::downgrade(&audio));
    intent.apply_input(&audio, rx, &roster, moving.is_some());
    *last_channel = initial;
    if moving.is_none() {
        current.send_replace(initial);
    }
    intent.apply_levels(&audio, &roster);
    let mut status = audio.status();
    let mut sample_at = Instant::now() + Duration::from_secs(5);
    let mut wake_check = None;
    let mut speakers = Speakers::default();
    cards.load(&roster, Refresh::All);
    cards.display(&roster, &intent, &moving, emit);
    loop {
        let deadline = speakers.live.values().min().copied();
        tokio::select! {
            result=rx.changed()=>{
                if result.is_err(){return Ok(());}
                let desired=rx.borrow_and_update().clone();
                if !desired.enabled{return Ok(());}
                let destination=desired.channel.filter(|id| desired.attempt!=intent.attempt && (moving.is_some() || Some(*id)!=*last_channel));
                if let Some(channel)=destination {
                    if let Some(request)=&mut moving {
                        request.wanted=channel;
                    } else {
                        moving=Some(Move::new(channel));
                        desired.apply_input(&audio,rx,&roster,true);
                        current.send_replace(None);
                        sender.join(channel).await?;
                    }
                }
                if desired.route!=intent.route {audio.reopen_devices();}
                if desired.wake != intent.wake {
                    // A system audio interruption can leave a valid handle
                    // with no callbacks. Check once, off the audio thread.
                    wake_check=Some((Instant::now()+Duration::from_millis(650),audio.playback()));
                } else if desired.route!=intent.route || desired.audio!=intent.audio {
                    wake_check=None;
                }
                if desired.audio!=intent.audio || desired.cutoff!=intent.cutoff {
                    desired.apply_input(&audio,rx,&roster,moving.is_some());
                    if desired.audio.wire_mute()!=intent.audio.wire_mute(){
                        let (mute,deaf)=desired.audio.wire_mute();
                        sender.mute(mute,deaf).await?;
                        mute_check=Some(Instant::now()+Duration::from_millis(1500));
                    }
                }
                if desired.tunnel!=intent.tunnel {sender.tunnel_only(desired.tunnel).await?;}
                let volume=!Arc::ptr_eq(&desired.levels,&intent.levels);
                if volume {desired.apply_levels(&audio,&roster);}
                if volume || desired.directory.as_ref().map(Arc::as_ptr)!=intent.directory.as_ref().map(Arc::as_ptr) {
                    cards.display(&roster,&desired,&moving,emit);
                }
                if desired.refresh!=intent.refresh {
                    // Several updates may coalesce into a single watch wake-up.
                    // Never drop all but the final member in such a burst.
                    if desired.refresh==intent.refresh.wrapping_add(1)
                        && let Some(id)=desired.changed_member {
                        cards.load(&roster, Refresh::Member(id));
                    } else {
                        cards.load(&roster, Refresh::All);
                    }
                }
                if desired.diagnostics!=intent.diagnostics {
                    emit(Update::Quality { state:crate::Diagnostics { network:voice.quality(), playback:audio.playback() } });
                }
                intent=desired;
            },
            _=sleep_until(sample_at)=>{
                // One local sample, no extra Pings, disk or UI callbacks.
                cards.trace.sample(crate::Diagnostics { network:voice.quality(),playback:audio.playback() });
                sample_at=Instant::now()+Duration::from_secs(5);
            },
            _=expire(wake_check.map(|(until,_)|until))=>{
                if let Some((_,before))=wake_check.take()
                    && stalled(before,audio.playback(),&intent.effective(&roster,moving.is_some())) {
                    audio.reopen_devices();
                }
            },
            incoming=voice.next_timed()=>match incoming?{
                (_, Event::Changed)=>{
                    let visit = roster.visit;
                    let next = voice.roster();
                    if moving.is_none() && intent.audio.join_sound && next.heard_join(&roster) {
                        audio.joined();
                    }
                    roster=next;
                    let channel=roster.current().map(|m|m.channel);
                    let switched = *last_channel != channel || visit != roster.visit;
                    if switched {
                        *last_channel=channel;
                        audio.switch_channel(roster.visit);
                        if moving.is_none(){current.send_replace(channel);}
                        speakers.live.clear();
                        speakers.local=None;
                    }
                    if let Some(request)=&moving && Some(request.sent)==channel {
                        moving=request.queued(channel);
                        if let Some(next)=&moving {sender.join(next.sent).await?;}
                        else {current.send_replace(channel);}
                    }
                    if roster.current().is_some_and(|m|(m.self_muted,m.self_deafened)==intent.audio.wire_mute()) {
                        mute_check=None;
                    }
                    intent.apply_input(&audio,rx,&roster,moving.is_some());
                    intent.apply_levels(&audio,&roster);
                    speakers.live.retain(|id,_|roster.members.get(id).is_some_and(|p|Some(p.channel)==channel));
                    speakers.publish(emit);
                    // The previous subscription did not cover the new room.
                    cards.load(&roster, if switched { Refresh::All } else { Refresh::Roster });
                    cards.display(&roster,&intent,&moving,emit);
                }
                (_, Event::Denied)=>{
                    if let Some(request)=moving.take() {
                        if let Some(next)=request.queued(*last_channel) {
                            sender.join(next.sent).await?;
                            moving=Some(next);
                            continue;
                        }
                        current.send_replace(*last_channel);
                        intent.apply_input(&audio,rx,&roster,false);
                        cards.display(&roster,&intent,&moving,emit);
                    }
                    emit(Update::Failure{message:"当前账号没有进入或发言的频道权限。"});
                }
                (at, Event::Audio{packet,..})=>{
                    let id=packet.sender_session;
                    if id!=roster.session && roster.members.get(&id).is_some_and(|p|Some(p.channel)==*last_channel) {
                        let stop = packet.is_terminator;
                        audio.receive(at, packet);
                        speakers.received(id,stop,emit);
                    }
                }
            },
            result=cards.pending.join_next(),if !cards.pending.is_empty()=>{
                match result{
                    Some(Ok(Ok(items)))=>{
                        cards.data.send_modify(|data| {
                            for id in &cards.dirty { data.remove(id); }
                            for card in items {
                                if cards.ids.contains(&card.id) {
                                    data.insert(card.id,card);
                                }
                            }
                        });
                        cards.dirty.clear();
                        cards.display(&roster,&intent,&moving,emit);
                    },
                    Some(Ok(Err(Error::Revoked)))=>return Err(Error::Revoked),
                    _=>{}
                }
            },
            changed=status.changed()=>{
                if changed.is_err(){return Err(Error::AudioDevice);}
                let state=*status.borrow_and_update();
                speakers.local=state.speaking.then_some(roster.session);
                speakers.publish(emit);
                emit(Update::Audio{state});
            },
            _=expire(moving.as_ref().map(|m|m.deadline))=>{
                if let Some(request)=moving.take(){
                    if Some(request.wanted)==*last_channel {
                        current.send_replace(*last_channel);
                        intent.apply_input(&audio,rx,&roster,false);
                        cards.display(&roster,&intent,&moving,emit);
                    } else if !request.retried || request.wanted!=request.sent {
                        sender.join(request.wanted).await?;
                        moving=Some(Move{retried:true,deadline:Instant::now()+Duration::from_secs(4),..Move::new(request.wanted)});
                    } else {
                        // No confirmed destination. End this connection with
                        // the microphone gated instead of speaking into an
                        // unknown room.
                        return Err(Error::Protocol);
                    }
                }
            },
            _=expire(mute_check)=>{
                mute_check=None;
                let (mute,deaf)=intent.audio.wire_mute();
                if roster.current().is_some_and(|m|(m.self_muted,m.self_deafened)!=(mute,deaf)){
                    sender.mute(mute,deaf).await?;
                }
            },
            _=expire(deadline)=>{
                speakers.live.retain(|_,at|*at>Instant::now());
                speakers.publish(emit);
            }
        }
    }
}

pub(super) async fn run(
    session: &Session,
    controls: watch::Sender<Intent>,
    current: watch::Sender<Option<u32>>,
    data: watch::Sender<BTreeMap<i64, MemberCard>>,
    emit: &Emit,
    trace: &super::diagnostics::Trace,
) -> Result<()> {
    let mut rx = controls.subscribe();
    let mut wait = 1;
    let mut last_channel = None;
    loop {
        let intent = rx.borrow_and_update().clone();
        if !intent.enabled {
            last_channel = None;
            wait = 1;
            if rx.changed().await.is_err() {
                return Ok(());
            }
            continue;
        }
        emit(Update::Voice {
            phase: if wait == 1 {
                "connecting"
            } else {
                "reconnecting"
            },
            room: None,
        });
        let result = tokio::select! {
            result=session.voice()=>result,
            _=rx.wait_for(|v|!v.enabled)=>{emit(Update::Voice{phase:"offline",room:None});continue;},
        };
        let result = match result {
            Ok(link) => {
                wait = 1;
                let cards = Cards {
                    trace: trace.clone(),
                    session: session.clone(),
                    ids: BTreeSet::new(),
                    data: data.clone(),
                    dirty: BTreeSet::new(),
                    pending: JoinSet::new(),
                };
                connected(
                    cards,
                    link,
                    &controls,
                    &mut rx,
                    emit,
                    &mut last_channel,
                    &current,
                )
                .await
            }
            Err(Error::Revoked) => return Err(Error::Revoked),
            Err(e) => Err(e),
        };
        current.send_replace(None);
        data.send_modify(BTreeMap::clear);
        emit(Update::Speaking { sessions: vec![] });
        emit(Update::Audio {
            state: Status::default(),
        });
        match result {
            Err(Error::Transport | Error::Disconnected | Error::Timeout) => {
                emit(Update::Voice {
                    phase: "reconnecting",
                    room: None,
                });
                tokio::select! {
                    _=sleep(Duration::from_secs(wait))=>wait=(wait*2).min(30),
                    _=rx.wait_for(|v|!v.enabled || v.attempt!=intent.attempt || v.wake!=intent.wake)=>wait=1,
                }
                if !rx.borrow().enabled {
                    emit(Update::Voice {
                        phase: "offline",
                        room: None,
                    });
                }
            }
            other => {
                // A new manual connection must never inherit a live mic from
                // a rejected or revoked one. A normal move never reaches here.
                if other.is_err() {
                    controls.send_modify(Intent::leave);
                }
                emit(Update::Voice {
                    phase: "offline",
                    room: None,
                });
                match other {
                    Err(Error::Revoked) => emit(Update::Failure {
                        message: "语音连接已结束。此账号在同一语音服仅允许一台设备在线。",
                    }),
                    Err(e) => emit(Update::failure(&e)),
                    Ok(()) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rble_core::chat::{Layout, Listing, Section};
    #[test]
    fn foreground_checks_only_enabled_endpoints() {
        let old = Playback::default();
        let mut live = Playback {
            output_callbacks: 1,
            ..old
        };
        let mut settings = Options::listen_only();
        assert!(!stalled(old, live, &settings));
        assert!(stalled(live, live, &settings));
        settings.deaf = true;
        assert!(!stalled(live, live, &settings));
        settings.muted = false;
        assert!(stalled(old, live, &settings));
        live.input_callbacks = 1;
        assert!(!stalled(old, live, &settings));
    }
    #[test]
    fn headings_have_no_route_and_unknown_channels_are_filtered() {
        let lanes: Vec<_> = [0, 3, 4, 5]
            .into_iter()
            .map(|id| Lane {
                channel: Channel {
                    id,
                    name: format!("{id}"),
                    ..Default::default()
                },
                depth: 1,
            })
            .collect();
        let directory = Directory {
            channels: [0, 3, 4]
                .into_iter()
                .map(|id| Listing {
                    id,
                    name: String::new(),
                    instance: id.to_string(),
                    avatar: "🎙️".into(),
                    icon_upload_id: None,
                    nickname: format!("房间 {id}"),
                    mode: Mode::VoiceOnly,
                })
                .collect(),
            layout: Layout {
                sections: vec![Section {
                    title: "分组".into(),
                    channels: vec!["4".into(), "3".into()],
                }],
                ..Default::default()
            },
        };
        let rows = navigation(&lanes, Some(&directory));
        assert_eq!(
            rows.iter().map(|v| v.id).collect::<Vec<_>>(),
            [None, Some(4), Some(3), Some(0)]
        );
        assert!(!rows[0].can_enter && rows[1].voice_only);
        assert_eq!(rows[1].name, "房间 4");
    }
    #[test]
    fn forced_mute_does_not_change_local_preferences() {
        let intent = Intent {
            audio: Options {
                muted: false,
                deaf: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut r = Roster {
            session: 1,
            ..Default::default()
        };
        r.members.insert(
            1,
            Member {
                session: 1,
                suppressed: true,
                ..Default::default()
            },
        );
        let forced = intent.effective(&r, false);
        assert!(forced.deaf && forced.muted);
        let me = r.members.get_mut(&1).unwrap();
        me.channel = 2;
        me.suppressed = false;
        let restored = intent.effective(&r, false);
        assert_eq!(restored, intent.audio);
        assert_eq!(restored.wire_mute(), (false, false));
        let pending = intent.effective(&r, true);
        assert!(pending.push_to_talk && !pending.pressed && !pending.muted && pending.deaf);
        assert_eq!(intent.effective(&r, false), restored);
        let mut changing = intent.clone();
        changing.audio.deaf = false;
        changing.routing = true;
        let stopped = changing.effective(&r, false);
        assert!(stopped.deaf && stopped.muted);
        assert!(!changing.audio.deaf && !changing.audio.muted);
        changing.routing = false;
        assert_eq!(changing.effective(&r, false), changing.audio);
    }
}
