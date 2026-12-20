//! Rble 1.5 control and media transport. One task owns both sockets and packet counters.
use crate::{Error, Result, control as tcp, crypto::Cipher, media as udp};
use bytes::{Buf, BytesMut};
use prost::Message;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    sync::{mpsc, watch},
    task::JoinHandle,
    time::{Instant, sleep_until, timeout},
};
#[cfg(not(target_os = "watchos"))]
use {
    crate::Client,
    tokio::net::{TcpStream, UdpSocket},
    tokio_rustls::{TlsConnector, client::TlsStream},
};
#[cfg(not(target_os = "watchos"))]
type ControlStream = TlsStream<TcpStream>;
#[cfg(target_os = "watchos")]
pub mod apple;
#[cfg(target_os = "watchos")]
use apple::{ControlStream, UdpSocket};

const VERSION: u64 = 1 << 48 | 5 << 32 | 939 << 16;
const MAX_FRAME: usize = 1024 * 1024;
const MAX_MEDIA: usize = 1024;
// A valid 10 ms full-band CELT silence packet. The 1.5 server rejects
// empty Opus payloads even when the end-of-speech flag is set.
const SILENCE: [u8; 3] = [0xf0, 0xff, 0xfe];
// Bounds *local* queuing. Slow links must never replay a backlog of old speech.
pub(crate) const MAX_QUEUE_AGE: Duration = Duration::from_millis(50);
const ACTIVE_PROBE: Duration = Duration::from_millis(140);
const PROBE_MIN_WAIT: Duration = Duration::from_millis(65);
const IDLE_PROBE: Duration = Duration::from_millis(500);
const RESYNC_INTERVAL: Duration = Duration::from_secs(5);
const HEARTBEAT_PERIOD: Duration = Duration::from_secs(4);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(18);
const RESUME_PROBE: Duration = Duration::from_secs(3);

/// Round-trip timing comes from matched encrypted probes. The native server
/// reports cumulative uplink datagrams (including probes) in its TCP heartbeat.
/// Neither number estimates mouth-to-ear latency.
#[derive(Default, Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Quality {
    pub udp_rtt_ms: Option<u32>,
    pub tcp_rtt_ms: Option<u32>,
    pub uplink_good: u32,
    pub uplink_lost: u32,
    pub uplink_late: u32,
    pub udp_fallbacks: u32,
    /// Failed socket operations and unusable incoming datagrams are distinct
    /// from congestion in the local speech queues. No payloads are retained.
    pub udp_io_errors: u32,
    pub udp_rejected: u32,
    /// Local queue overload or expiry only. Mute and channel changes do not count.
    pub local_send_drops: u64,
    pub local_receive_drops: u64,
}
#[derive(Default)]
struct Probe {
    // Newest first. Outstanding probes also count consecutive missed replies.
    pending: [Option<(u64, Instant)>; 3],
    rtt_ms: u32,
    samples: u32,
    mean_ms: f32,
}
impl Probe {
    fn start(&mut self, token: u64) {
        self.pending.rotate_right(1);
        self.pending[0] = Some((token, Instant::now()));
    }
    fn finish(&mut self, token: u64) -> Option<u32> {
        // Delayed responses are valid only until a newer probe succeeds.
        let index = self
            .pending
            .iter()
            .position(|v| v.is_some_and(|(id, _)| id == token))?;
        let (_, sent) = self.pending[index]?;
        self.pending[index..].fill(None);
        self.rtt_ms = sent.elapsed().as_millis().min(u32::MAX as u128) as u32;
        self.samples = self.samples.saturating_add(1);
        // A short moving average for the existing control heartbeat. The
        // probe watchdog still uses the latest exact timing.
        self.mean_ms += (self.rtt_ms as f32 - self.mean_ms) / self.samples.min(4) as f32;
        Some(self.rtt_ms)
    }
    fn report(&self, token: u64, udp: Option<&Probe>) -> tcp::Ping {
        let udp = udp.filter(|p| p.samples > 0);
        tcp::Ping {
            timestamp: Some(token),
            udp_ping_avg: udp.map(|p| p.mean_ms),
            udp_packets: udp.map(|p| p.samples),
            tcp_ping_avg: (self.samples > 0).then_some(self.mean_ms),
            tcp_packets: (self.samples > 0).then_some(self.samples),
            ..Default::default()
        }
    }
    fn overdue(&self) -> bool {
        self.pending.last().is_some_and(Option::is_some)
    }
    fn period(&self, active: bool, udp: bool) -> Duration {
        if !active {
            return IDLE_PROBE;
        }
        if !udp {
            // Keep a long enough window for the first high-latency reply.
            return Duration::from_millis(200);
        }
        if self.pending[0].is_none() {
            return ACTIVE_PROBE;
        }
        // Only send faster while an expected reply is missing. A slower
        // link gets its own response budget before counting a miss.
        Duration::from_millis(u64::from(self.rtt_ms) * 2 + 20).clamp(PROBE_MIN_WAIT, IDLE_PROBE)
    }
}

#[derive(Clone, Default, Serialize, PartialEq, Eq)]
pub struct Channel {
    pub id: u32,
    pub parent: Option<u32>,
    pub name: String,
    pub position: i32,
    pub can_enter: Option<bool>,
}
#[derive(Clone, Default, Serialize, PartialEq, Eq)]
pub struct Member {
    pub session: u32,
    pub user_id: Option<u32>,
    pub username: String,
    pub channel: u32,
    pub muted: bool,
    pub deafened: bool,
    pub self_muted: bool,
    pub self_deafened: bool,
    pub suppressed: bool,
}
#[derive(Clone, Default, Serialize)]
pub struct Roster {
    pub session: u32,
    /// Local generation of a confirmed channel visit. Even A → B → A must
    /// discard the original A's unplayed audio and unsent microphone frames.
    #[serde(skip)]
    pub visit: u64,
    pub channels: BTreeMap<u32, Channel>,
    pub members: BTreeMap<u32, Member>,
    pub udp: bool,
}
impl Roster {
    pub fn current(&self) -> Option<&Member> {
        self.members.get(&self.session)
    }

    /// A roster refresh, my own room switch or a reconnect is silent.
    pub fn heard_join(&self, previous: &Self) -> bool {
        let Some(me) = self.current() else {
            return false;
        };
        self.session == previous.session
            && self.visit == previous.visit
            && previous.current().is_some_and(|p| p.channel == me.channel)
            && !me.deafened
            && !me.self_deafened
            && self.members.iter().any(|(id, member)| {
                *id != self.session
                    && member.channel == me.channel
                    && previous
                        .members
                        .get(id)
                        .is_none_or(|p| p.channel != me.channel)
            })
    }
}

pub enum Event {
    Changed,
    Audio { packet: udp::Audio, via_udp: bool },
    Denied,
}
enum Command {
    Join(u32),
    Mute(bool, bool),
    Audio(udp::Audio, Instant, u64, u64),
    Tunnel(bool),
}
// Shared only by the voice connection, its send handles and the audio
// worker. No counters tick on successful packets and no UI wakeups occur.
#[derive(Default)]
struct Shared {
    bandwidth: AtomicU32,
    capture: AtomicU64,
    visit: AtomicU64,
    send_drops: AtomicU64,
    receive_drops: AtomicU64,
    #[cfg(all(test, feature = "audio"))]
    dequeue_clock: std::sync::OnceLock<mpsc::Sender<(u64, std::time::Instant)>>,
}
#[derive(Clone)]
pub struct VoiceSender {
    commands: mpsc::Sender<Command>,
    shared: Arc<Shared>,
}
impl VoiceSender {
    /// The isolated driver test drains this bounded probe after playout.
    #[cfg(all(test, feature = "audio"))]
    pub(crate) fn trace_dequeue(&self, frames: usize) -> mpsc::Receiver<(u64, std::time::Instant)> {
        let (tx, rx) = mpsc::channel(frames);
        self.shared.dequeue_clock.set(tx).unwrap();
        rx
    }

    pub fn max_bandwidth(&self) -> u32 {
        self.shared.bandwidth.load(Ordering::Relaxed)
    }
    pub async fn join(&self, channel: u32) -> Result<()> {
        self.commands
            .send(Command::Join(channel))
            .await
            .map_err(|_| Error::Disconnected)
    }
    pub async fn mute(&self, mute: bool, deaf: bool) -> Result<()> {
        self.commands
            .send(Command::Mute(mute || deaf, deaf))
            .await
            .map_err(|_| Error::Disconnected)
    }
    pub async fn tunnel_only(&self, enabled: bool) -> Result<()> {
        self.commands
            .send(Command::Tunnel(enabled))
            .await
            .map_err(|_| Error::Disconnected)
    }
    /// Audio workers never wait for network backpressure. Drop stale frames on overload.
    pub fn send_opus(&self, frame: u64, data: Vec<u8>, last: bool) -> Result<bool> {
        self.send_captured(
            self.capture_epoch(),
            self.shared.visit.load(Ordering::Acquire),
            frame,
            data,
            last,
            0,
        )
    }
    pub(crate) fn capture_epoch(&self) -> u64 {
        self.shared.capture.load(Ordering::Acquire)
    }
    #[cfg(feature = "voice-codec")]
    pub(crate) fn invalidate_capture(&self) {
        self.shared.capture.fetch_add(1, Ordering::AcqRel);
    }
    #[cfg(feature = "audio")]
    pub(crate) fn receive_drops(&self, count: usize) {
        self.shared
            .receive_drops
            .fetch_add(count as u64, Ordering::Relaxed);
    }
    pub(crate) fn send_captured(
        &self,
        epoch: u64,
        visit: u64,
        frame: u64,
        data: Vec<u8>,
        last: bool,
        speech_db: u32,
    ) -> Result<bool> {
        if data.len() > MAX_MEDIA - 32 || (data.is_empty() && !last) {
            return Err(Error::Protocol);
        }
        let audio = udp::Audio {
            header: Some(udp::audio::Header::Target(0)),
            frame_number: frame,
            opus_data: if data.is_empty() {
                SILENCE.to_vec()
            } else {
                data
            },
            is_terminator: last,
            rble_speech_db: if last { 0 } else { speech_db },
            ..Default::default()
        };
        match self
            .commands
            .try_send(Command::Audio(audio, Instant::now(), epoch, visit))
        {
            Ok(()) => Ok(true),
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.shared.send_drops.fetch_add(1, Ordering::Relaxed);
                Ok(false)
            }
            Err(mpsc::error::TrySendError::Closed(_)) => Err(Error::Disconnected),
        }
    }
}
// Keep the transport timestamp through the mixer queue. An intervening UI
// wake-up must not give a delayed packet a second full freshness window.
struct Incoming {
    at: Instant,
    visit: u64,
    event: Event,
}
impl Incoming {
    fn stale(&self, shared: &Shared) -> bool {
        if !matches!(self.event, Event::Audio { .. }) {
            return false;
        }
        if self.visit != shared.visit.load(Ordering::Acquire) {
            return true;
        }
        if self.at.elapsed() > MAX_QUEUE_AGE {
            shared.receive_drops.fetch_add(1, Ordering::Relaxed);
            return true;
        }
        false
    }
}
pub struct Voice {
    sender: VoiceSender,
    roster: watch::Receiver<Roster>,
    quality: watch::Receiver<Quality>,
    events: mpsc::Receiver<Incoming>,
    worker: Option<JoinHandle<Result<()>>>,
}
impl Drop for Voice {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort()
        }
    }
}
impl Voice {
    #[cfg(not(target_os = "watchos"))]
    pub async fn connect(client: &Client, username: &str, credential: &str) -> Result<Self> {
        let link = timeout(
            Duration::from_secs(12),
            Link::handshake(client, username, credential),
        )
        .await??;
        Ok(Self::spawn(link))
    }
    fn spawn(mut link: Link) -> Self {
        let (tx, commands) = mpsc::channel(16);
        let (updates, roster) = watch::channel(link.roster.clone());
        let (out, events) = mpsc::channel(64);
        let quality = link.quality.subscribe();
        let sender = VoiceSender {
            commands: tx,
            shared: link.shared.clone(),
        };
        let worker = tokio::spawn(async move { link.run(commands, updates, out).await });
        Self {
            sender,
            roster,
            quality,
            events,
            worker: Some(worker),
        }
    }
    pub fn sender(&self) -> VoiceSender {
        self.sender.clone()
    }
    pub fn roster(&self) -> Roster {
        self.roster.borrow().clone()
    }
    /// Read on demand. There are no periodic UI events.
    pub fn quality(&self) -> Quality {
        Quality {
            local_send_drops: self.sender.shared.send_drops.load(Ordering::Relaxed),
            local_receive_drops: self.sender.shared.receive_drops.load(Ordering::Relaxed),
            ..*self.quality.borrow()
        }
    }
    /// Cancellation-safe. Dropping Voice terminates the transport even when an audio worker holds a sender.
    pub async fn next(&mut self) -> Result<Event> {
        self.next_timed().await.map(|(_, event)| event)
    }
    /// Receive the original socket-task timestamp, including time spent
    /// in the bounded event queue. Use this for native playout.
    pub async fn next_timed(&mut self) -> Result<(std::time::Instant, Event)> {
        let Some(worker) = self.worker.as_mut() else {
            return Err(Error::Disconnected);
        };
        loop {
            tokio::select! {
                // Apply coalesced moves before delivering their media.
                biased;
                changed=self.roster.changed()=>if changed.is_ok(){
                    return Ok((std::time::Instant::now(), Event::Changed))
                }else{break},
                event=self.events.recv()=>match event{
                    Some(packet) if packet.stale(&self.sender.shared)=>continue,
                    Some(packet)=>return Ok((packet.at.into_std(),packet.event)),
                    None=>break,
                },
            }
        }
        let result = worker.await;
        self.worker = None;
        Err(result
            .ok()
            .and_then(Result::err)
            .unwrap_or(Error::Disconnected))
    }
}

// The process itself can be suspended between ticks. After a local scheduling
// gap, probe an existing TLS connection once before throwing it away. A dead
// path must not earn another extension until a fresh, matching reply arrives.
struct Heartbeat {
    probe: Probe,
    next: Instant,
    expires: Instant,
    previous: Instant,
    recovering: bool,
}

impl Heartbeat {
    fn new(now: Instant) -> Self {
        Self {
            probe: Probe::default(),
            next: now,
            expires: now + HEARTBEAT_TIMEOUT,
            previous: now,
            recovering: false,
        }
    }
    fn tick(&mut self, now: Instant) -> Result<bool> {
        let gap = now.duration_since(self.previous);
        self.previous = now;
        if !self.recovering && gap > HEARTBEAT_PERIOD && now + RESUME_PROBE >= self.expires {
            self.recovering = true;
            self.expires = now + RESUME_PROBE;
            self.next = now;
            self.probe = Probe::default();
        }
        if now >= self.expires {
            return Err(Error::Timeout);
        }
        if now < self.next {
            return Ok(false);
        }
        self.next = now + HEARTBEAT_PERIOD;
        Ok(true)
    }
    fn reply(&mut self, id: u64) -> Option<u32> {
        let rtt = self.probe.finish(id)?;
        self.expires = Instant::now() + HEARTBEAT_TIMEOUT;
        self.recovering = false;
        Some(rtt)
    }
}

struct Link {
    tcp: ControlStream,
    buf: BytesMut,
    udp: Option<UdpSocket>,
    wire: Vec<u8>,
    cipher: Option<Cipher>,
    roster: Roster,
    force_tunnel: bool,
    last_udp: Option<Instant>,
    last_media: Option<Instant>,
    probe: Probe,
    heartbeat: Heartbeat,
    read_paused: bool,
    retry_marker: bool,
    last_sync: Option<Instant>,
    quality: watch::Sender<Quality>,
    shared: Arc<Shared>,
}
async fn frame(
    stream: &mut (impl AsyncRead + Unpin),
    buf: &mut BytesMut,
) -> Result<(u16, bytes::Bytes)> {
    loop {
        if buf.len() >= 6 {
            let kind = u16::from_be_bytes([buf[0], buf[1]]);
            let n = u32::from_be_bytes(buf[2..6].try_into().expect("header")) as usize;
            if n > MAX_FRAME || (kind == 1 && n > MAX_MEDIA) {
                return Err(Error::Protocol);
            }
            if buf.len() >= 6 + n {
                buf.advance(6);
                return Ok((kind, buf.split_to(n).freeze()));
            }
        }
        if stream.read_buf(buf).await? == 0 {
            return Err(Error::Disconnected);
        }
    }
}
async fn receive_udp(udp: Option<&mut UdpSocket>, buffer: &mut [u8]) -> std::io::Result<usize> {
    match udp {
        Some(socket) => socket.recv(buffer).await,
        None => std::future::pending().await,
    }
}
// RFC 4594 telephony, expedited forwarding. Only voice UDP uses this
// class. Never require elevated privileges or change a system-wide policy.
#[cfg(not(target_os = "watchos"))]
const VOICE_CLASS: u32 = 46 << 2;

#[cfg(not(target_os = "watchos"))]
async fn connect_udp(peer: std::net::SocketAddr) -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind(if peer.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    })
    .await?;
    // Apply the hint to every new socket, including NAT recovery. A
    // platform or network ignoring DSCP must never force a TCP fallback.
    if peer.is_ipv4() {
        let _ = socket.set_tos_v4(VOICE_CLASS);
    }
    #[cfg(unix)]
    if peer.is_ipv6() {
        let _ = rustix::net::sockopt::set_ipv6_tclass(&socket, VOICE_CLASS);
    }
    socket.connect(peer).await?;
    Ok(socket)
}
// Stop before writing any application data. The signed-out check and the
// real authenticated link must agree on both TLS trust and protocol version.
#[cfg(not(target_os = "watchos"))]
pub(crate) async fn greeting(client: &Client) -> Result<(ControlStream, BytesMut)> {
    let socket = TcpStream::connect((client.server.host(), client.server.voice_port())).await?;
    socket.set_nodelay(true)?;
    let tcp = TlsConnector::from(client.tls.clone())
        .connect(client.server.server_name()?, socket)
        .await
        .map_err(|_| Error::Certificate)?;
    server_version(tcp).await
}

async fn server_version(mut tcp: ControlStream) -> Result<(ControlStream, BytesMut)> {
    let mut buf = BytesMut::with_capacity(8192);
    let (kind, raw) = frame(&mut tcp, &mut buf).await?;
    if kind != 0 || tcp::Version::decode(raw)?.version_v2.unwrap_or_default() < (1 << 48 | 5 << 32)
    {
        return Err(Error::Protocol);
    }
    Ok((tcp, buf))
}

impl Link {
    #[cfg(not(target_os = "watchos"))]
    async fn handshake(client: &Client, username: &str, credential: &str) -> Result<Self> {
        let (tcp, buf) = greeting(client).await?;
        let udp = connect_udp(tcp.get_ref().0.peer_addr()?).await.ok();
        Self::authenticate(tcp, buf, udp, username, credential).await
    }
    async fn authenticate(
        tcp: ControlStream,
        buf: BytesMut,
        udp: Option<UdpSocket>,
        username: &str,
        credential: &str,
    ) -> Result<Self> {
        let mut link = Self {
            tcp,
            udp,
            cipher: None,
            wire: Vec::with_capacity(MAX_MEDIA + 6),
            buf,
            roster: Roster::default(),
            force_tunnel: false,
            last_udp: None,
            last_media: None,
            probe: Probe::default(),
            heartbeat: Heartbeat::new(Instant::now()),
            read_paused: false,
            retry_marker: false,
            last_sync: None,
            quality: watch::Sender::new(Quality::default()),
            shared: Arc::default(),
        };
        link.send(
            0,
            &tcp::Version {
                version_v2: Some(VERSION),
                release: Some("Rble".into()),
                os: Some(std::env::consts::OS.into()),
                ..Default::default()
            },
        )
        .await?;
        link.send(
            2,
            &tcp::Authenticate {
                username: Some(username.into()),
                password: Some(credential.into()),
                opus: Some(true),
                ..Default::default()
            },
        )
        .await?;
        let mut total = 0;
        while link.roster.session == 0 {
            let (kind, data) = frame(&mut link.tcp, &mut link.buf).await?;
            total += data.len() + 6;
            if total > 8 * 1024 * 1024 {
                return Err(Error::Protocol);
            }
            link.control(kind, data).await?;
        }
        if link.cipher.is_none() || !link.roster.channels.contains_key(&0) {
            return Err(Error::Protocol);
        }
        Ok(link)
    }
    async fn send(&mut self, kind: u16, msg: &impl Message) -> Result<()> {
        self.write(kind, &msg.encode_to_vec()).await
    }
    async fn write(&mut self, kind: u16, body: &[u8]) -> Result<()> {
        if body.len() > MAX_FRAME {
            return Err(Error::Protocol);
        }
        // Keep control traffic (including authentication) out of the
        // reusable voice buffer. A blocked UDP send can reuse it for TLS.
        let mut control = Vec::new();
        let frame = if kind == 1 {
            &mut self.wire
        } else {
            &mut control
        };
        frame.clear();
        frame.reserve(6 + body.len());
        frame.extend_from_slice(&kind.to_be_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
        frame.extend_from_slice(body);
        timeout(Duration::from_secs(4), self.tcp.write_all(frame)).await??;
        Ok(())
    }
    async fn datagram(&mut self, plain: &[u8]) -> bool {
        if !self.force_tunnel
            && let (Some(udp), Some(cipher)) = (&self.udp, &mut self.cipher)
            && let Some(packet) = cipher.seal_into(plain, &mut self.wire)
        {
            if matches!(timeout(Duration::from_millis(10), udp.send(packet)).await, Ok(Ok(n)) if n == packet.len())
            {
                return true;
            }
            self.pause_udp();
        }
        false
    }
    // A transient ICMP error must not permanently disable UDP. Keep the
    // socket (and NAT binding), then try again on the next probe tick.
    fn pause_udp(&mut self) {
        self.quality
            .send_modify(|q| q.udp_io_errors = q.udp_io_errors.saturating_add(1));
        self.read_paused = true;
        self.last_udp = None;
        self.probe = Probe::default();
    }
    async fn request_sync(&mut self) -> Result<()> {
        if self
            .last_sync
            .is_none_or(|t| t.elapsed() >= RESYNC_INTERVAL)
        {
            self.last_sync = Some(Instant::now());
            self.send(15, &tcp::CryptSetup::default()).await?;
        }
        Ok(())
    }
    // The native server changes its *return* route on a client audio
    // packet. A listen-only user may never send one. Select UDP using the
    // private server-loopback target, or a tunneled ping for TCP.
    async fn select_return_route(&mut self, udp: bool) -> Result<()> {
        if udp {
            let marker = udp::Audio {
                header: Some(udp::audio::Header::Target(31)),
                opus_data: SILENCE.to_vec(),
                is_terminator: true,
                ..Default::default()
            };
            let mut payload = vec![0];
            marker.encode(&mut payload).map_err(|_| Error::Protocol)?;
            if !self.datagram(&payload).await {
                self.last_udp = None;
            }
        } else {
            let mut ping = vec![1];
            udp::Ping {
                timestamp: 1,
                ..Default::default()
            }
            .encode(&mut ping)
            .map_err(|_| Error::Protocol)?;
            self.write(1, &ping).await?;
        }
        Ok(())
    }
    async fn command(&mut self, cmd: Command, media: &mut Vec<u8>) -> Result<()> {
        match cmd {
            Command::Join(id) => {
                self.send(
                    9,
                    &tcp::UserState {
                        session: Some(self.roster.session),
                        channel_id: Some(id),
                        ..Default::default()
                    },
                )
                .await?
            }
            Command::Mute(mute, deaf) => {
                self.send(
                    9,
                    &tcp::UserState {
                        session: Some(self.roster.session),
                        self_mute: Some(mute),
                        self_deaf: Some(deaf),
                        ..Default::default()
                    },
                )
                .await?
            }
            Command::Audio(audio, at, epoch, visit) => {
                // Already encoded speech may still be in the bounded network
                // queue when PTT is released or a channel change starts.
                if epoch != self.shared.capture.load(Ordering::Acquire)
                    || visit != self.roster.visit
                {
                    return Ok(());
                }
                if at.elapsed() > MAX_QUEUE_AGE {
                    self.shared.send_drops.fetch_add(1, Ordering::Relaxed);
                    return Ok(());
                }
                #[cfg(all(test, feature = "audio"))]
                if let Some(tx) = self.shared.dequeue_clock.get() {
                    tx.try_send((audio.frame_number, std::time::Instant::now()))
                        .unwrap();
                }
                self.last_media = Some(at);
                media.clear();
                media.push(0);
                audio.encode(media).map_err(|_| Error::Protocol)?;
                if !self.roster.udp || !self.datagram(media).await {
                    self.last_udp = None;
                    self.write(1, media).await?
                }
            }
            Command::Tunnel(force) => {
                self.force_tunnel = force;
                self.last_udp = None;
                self.probe = Probe::default();
                if force && !self.roster.udp {
                    self.select_return_route(false).await?;
                }
            }
        }
        Ok(())
    }
    async fn control(&mut self, kind: u16, data: bytes::Bytes) -> Result<Option<Event>> {
        match kind {
            1 => {
                let audio = decode_audio(&data, false);
                if self.roster.udp && audio.is_some() {
                    self.retry_marker = true;
                }
                return Ok(audio);
            }
            3 => {
                let reply = tcp::Ping::decode(data)?;
                if let Some(rtt) = reply.timestamp.and_then(|id| self.heartbeat.reply(id)) {
                    self.quality.send_modify(|q| {
                        q.tcp_rtt_ms = Some(rtt);
                        q.uplink_good = reply.good.unwrap_or_default();
                        q.uplink_lost = reply.lost.unwrap_or_default();
                        q.uplink_late = reply.late.unwrap_or_default();
                    });
                }
                return Ok(None);
            }
            4 => {
                return Err(Error::Rejected(
                    tcp::Reject::decode(data)?.r#type.unwrap_or_default(),
                ));
            }
            5 => {
                let sync = tcp::ServerSync::decode(data)?;
                self.shared
                    .bandwidth
                    .store(sync.max_bandwidth.unwrap_or_default(), Ordering::Relaxed);
                self.roster.session = sync.session.filter(|&v| v != 0).ok_or(Error::Protocol)?
            }
            24 => {
                if let Some(bps) = tcp::ServerConfig::decode(data)?.max_bandwidth {
                    self.shared.bandwidth.store(bps, Ordering::Relaxed);
                }
                return Ok(None);
            }
            6 => {
                self.roster
                    .channels
                    .remove(&tcp::ChannelRemove::decode(data)?.channel_id);
            }
            7 => {
                let msg = tcp::ChannelState::decode(data)?;
                let id = msg.channel_id.ok_or(Error::Protocol)?;
                let channel = self.roster.channels.entry(id).or_insert_with(|| Channel {
                    id,
                    ..Default::default()
                });
                if let Some(name) = msg.name {
                    channel.name = name
                }
                if msg.parent.is_some() {
                    channel.parent = msg.parent
                }
                if let Some(pos) = msg.position {
                    channel.position = pos
                }
                if msg.can_enter.is_some() {
                    channel.can_enter = msg.can_enter
                }
            }
            8 => {
                let who = tcp::UserRemove::decode(data)?;
                if who.session == self.roster.session {
                    return Err(Error::Revoked);
                }
                self.roster.members.remove(&who.session);
            }
            9 => {
                let msg = tcp::UserState::decode(data)?;
                let Some(session) = msg.session else {
                    return Ok(None);
                };
                let user = self
                    .roster
                    .members
                    .entry(session)
                    .or_insert_with(|| Member {
                        session,
                        ..Default::default()
                    });
                if let Some(name) = msg.name {
                    user.username = name
                }
                if msg.user_id.is_some() {
                    user.user_id = msg.user_id
                }
                if let Some(id) = msg.channel_id {
                    if session == self.roster.session && user.channel != id {
                        self.roster.visit = self.roster.visit.wrapping_add(1);
                        self.shared
                            .visit
                            .store(self.roster.visit, Ordering::Release);
                        self.shared.capture.fetch_add(1, Ordering::AcqRel);
                    }
                    user.channel = id
                }
                if let Some(v) = msg.self_mute {
                    user.self_muted = v
                }
                if let Some(v) = msg.self_deaf {
                    user.self_deafened = v
                }
                if let Some(v) = msg.mute {
                    user.muted = v
                }
                if let Some(v) = msg.deaf {
                    user.deafened = v
                }
                if let Some(v) = msg.suppress {
                    user.suppressed = v
                }
            }
            12 => return Ok(Some(Event::Denied)),
            15 => {
                let setup = tcp::CryptSetup::decode(data)?;
                if setup.key.is_some() {
                    self.cipher = Some(Cipher::new(&setup)?)
                } else if let Some(cipher) = &mut self.cipher {
                    if let Some(nonce) = setup.server_nonce {
                        cipher.reset_incoming(&nonce)?
                    } else {
                        let nonce = cipher.client_nonce();
                        self.send(
                            15,
                            &tcp::CryptSetup {
                                client_nonce: Some(nonce),
                                ..Default::default()
                            },
                        )
                        .await?;
                    }
                }
                return Ok(None);
            }
            _ => return Ok(None),
        }
        if self.roster.channels.len() > 4096 || self.roster.members.len() > 4096 {
            return Err(Error::Protocol);
        }
        Ok(Some(Event::Changed))
    }
    async fn run(
        &mut self,
        mut commands: mpsc::Receiver<Command>,
        updates: watch::Sender<Roster>,
        events: mpsc::Sender<Incoming>,
    ) -> Result<()> {
        let mut last_tick: Option<Instant> = None;
        let mut buf = [0; MAX_MEDIA + 5];
        let mut media = Vec::with_capacity(MAX_MEDIA);
        loop {
            // Recompute on the first audio packet after idle without waiting
            // out the remaining idle period. An answer cancels the fast retry.
            let active = !self.force_tunnel
                && self
                    .last_media
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(5));
            let period = self.probe.period(active, self.roster.udp);
            let deadline = last_tick.map_or_else(Instant::now, |at| at + period);
            let update = tokio::select! {
                packet=frame(&mut self.tcp,&mut self.buf)=>{
                    let (kind,msg)=packet?;
                    self.control(kind,msg).await?
                }
                datagram=receive_udp(self.udp.as_mut(),&mut buf), if !self.read_paused=>{
                    match datagram{
                        Ok(n) if (5..=MAX_MEDIA+4).contains(&n)=>{
                            if let Some(plain)=self.cipher.as_mut().and_then(|c|c.open(&mut buf[..n])){
                                // Inbound speech alone cannot prove the send path works.
                                if plain.first()==Some(&1) && let Ok(reply)=udp::Ping::decode(&plain[1..])
                                    && let Some(rtt)=self.probe.finish(reply.timestamp) {
                                    self.last_udp=Some(Instant::now());
                                    self.quality.send_modify(|q| q.udp_rtt_ms=Some(rtt));
                                    // A listener never sends mic data to reselect
                                    // the UDP return route if a marker was lost.
                                    if self.roster.udp && std::mem::take(&mut self.retry_marker) {
                                        self.select_return_route(true).await?;
                                    }
                                }
                                if self.roster.udp && plain.first()==Some(&0) {
                                    self.retry_marker=false;
                                    decode_audio(plain,true)
                                } else { None }
                            }else{
                                self.quality.send_modify(|q| q.udp_rejected = q.udp_rejected.saturating_add(1));
                                // A long receive gap may put the server outside the
                                // 8-bit packet window. Ask only via verified TLS.
                                if !self.force_tunnel && self.last_udp.is_none() {self.request_sync().await?;}
                                None
                            }
                        }
                        Err(_)=>{self.pause_udp();None}
                        Ok(_)=>{
                            self.quality.send_modify(|q| q.udp_rejected = q.udp_rejected.saturating_add(1));
                            None
                        },
                    }
                }
                command=commands.recv()=>{
                    let Some(command)=command else{return Ok(())};
                    if matches!(command,Command::Tunnel(false)) { last_tick = None; }
                    self.command(command, &mut media).await?;
                    None
                }
                _=sleep_until(deadline)=>{
                    last_tick = Some(Instant::now());
                    let timestamp=rand::random::<u64>()|1;
                    if self.heartbeat.tick(Instant::now())? {
                        self.heartbeat.probe.start(timestamp);
                        let report=self.heartbeat.probe.report(timestamp,self.roster.udp.then_some(&self.probe));
                        self.send(3,&report).await?;
                    }
                    // A single late reply (including one spanning an idle to
                    // active transition) must never be enough to switch paths.
                    if self.roster.udp && self.probe.overdue() {
                        self.last_udp=None;
                        self.probe = Probe::default();
                    }
                    if !self.force_tunnel {
                        self.read_paused=false;
                        #[cfg(not(target_os = "watchos"))]
                        if self.udp.is_none() {
                            self.udp=connect_udp(self.tcp.get_ref().0.peer_addr()?).await.ok();
                        }
                        media.clear();
                        media.push(1);
                        udp::Ping{timestamp,..Default::default()}.encode(&mut media).map_err(|_|Error::Protocol)?;
                        self.probe.start(timestamp);
                        if !self.datagram(&media).await { self.probe=Probe::default(); }
                    }
                    None
                }
            };
            let udp = !self.force_tunnel && self.last_udp.is_some();
            let changed = udp != self.roster.udp || matches!(update, Some(Event::Changed));
            if udp != self.roster.udp {
                self.retry_marker = false;
                self.select_return_route(udp).await?;
                if self.last_udp.is_none() {
                    self.quality.send_modify(|q| {
                        q.udp_rtt_ms = None;
                        if !self.force_tunnel {
                            q.udp_fallbacks = q.udp_fallbacks.saturating_add(1);
                        }
                    });
                    if !self.force_tunnel {
                        self.request_sync().await?;
                    }
                }
                self.roster.udp = self.last_udp.is_some();
            }
            if changed {
                updates.send_replace(self.roster.clone());
            }
            if let Some(event) = update
                && !matches!(event, Event::Changed)
                && !matches!(&event,Event::Audio{packet,..} if packet.sender_session==self.roster.session)
            {
                let now = Instant::now();
                if matches!(event, Event::Audio { .. }) {
                    self.last_media = Some(now);
                }
                if let Err(mpsc::error::TrySendError::Full(Incoming {
                    event: Event::Audio { .. },
                    ..
                })) = events.try_send(Incoming {
                    at: now,
                    visit: self.roster.visit,
                    event,
                }) {
                    self.shared.receive_drops.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }
}
fn decode_audio(plain: &[u8], via_udp: bool) -> Option<Event> {
    if plain.first() != Some(&0) {
        return None;
    }
    let packet = udp::Audio::decode(&plain[1..]).ok()?;
    if packet.sender_session == 0 || (packet.opus_data.is_empty() && !packet.is_terminator) {
        return None;
    }
    Some(Event::Audio { packet, via_udp })
}

#[cfg(test)]
mod recovery;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_arrivals_in_the_same_active_visit_chime() {
        let mut a = Roster {
            session: 1,
            visit: 4,
            ..Roster::default()
        };
        a.members.insert(
            1,
            Member {
                session: 1,
                ..Member::default()
            },
        );
        assert!(!a.heard_join(&Roster::default()));
        let mut b = a.clone();
        b.members.insert(
            2,
            Member {
                session: 2,
                channel: 1,
                ..Member::default()
            },
        );
        assert!(!b.heard_join(&a));
        let mut c = b.clone();
        c.members.get_mut(&2).unwrap().channel = 0;
        assert!(c.heard_join(&b) && c.heard_join(&a));
        assert!(!c.heard_join(&c) && !a.heard_join(&c));
        c.visit += 1;
        assert!(!c.heard_join(&b));
    }
    #[tokio::test]
    async fn voice_class_is_socket_local_on_loopback() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let receiver = match UdpSocket::bind(address).await {
                Ok(socket) => socket,
                Err(_) if address.starts_with('[') => continue, // host has no IPv6
                Err(err) => panic!("IPv4 loopback failed: {err}"),
            };
            let peer = receiver.local_addr().unwrap();
            let sender = connect_udp(peer).await.unwrap();
            #[cfg(unix)]
            {
                let class = |socket: &UdpSocket| {
                    if peer.is_ipv4() {
                        socket.tos_v4().unwrap()
                    } else {
                        rustix::net::sockopt::ipv6_tclass(socket).unwrap()
                    }
                };
                assert_eq!(class(&sender), VOICE_CLASS);
                assert_eq!(class(&receiver), 0);
            }
            sender.send(b"v").await.unwrap();
            let mut data = [0; 1];
            let n = timeout(Duration::from_secs(1), receiver.recv(&mut data))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&data[..n], b"v");
        }
    }
    #[test]
    fn scheduling_gap_gets_one_fresh_probe_without_hiding_an_outage() {
        let start = Instant::now();
        let mut normal = Heartbeat::new(start);
        for s in 0..18 {
            assert_eq!(
                normal.tick(start + Duration::from_secs(s)).unwrap(),
                s % 4 == 0
            );
        }
        assert!(matches!(
            normal.tick(start + HEARTBEAT_TIMEOUT),
            Err(Error::Timeout)
        ));
        let resume = start + Duration::from_secs(30);
        let mut paused = Heartbeat::new(start);
        assert!(paused.tick(start).unwrap());
        paused.probe.start(1);
        assert!(paused.tick(resume).unwrap());
        paused.probe.start(2);
        assert_eq!(paused.reply(1), None);
        assert!(!paused.tick(resume + Duration::from_secs(2)).unwrap());
        assert!(matches!(
            paused.tick(resume + RESUME_PROBE),
            Err(Error::Timeout)
        ));
        assert!(matches!(
            paused.tick(resume + HEARTBEAT_TIMEOUT),
            Err(Error::Timeout)
        ));

        let mut live = Heartbeat::new(start - HEARTBEAT_TIMEOUT);
        assert!(live.tick(start).unwrap());
        live.probe.start(3);
        assert!(live.reply(3).is_some());
        assert!(!live.recovering);
        assert!(!live.tick(start + RESUME_PROBE).unwrap());
        assert!(live.tick(start + HEARTBEAT_PERIOD).unwrap());
    }
    #[test]
    fn heartbeat_omits_unmeasured_and_inactive_paths() {
        let tcp = Probe::default();
        let udp = Probe {
            mean_ms: 33.,
            samples: 6,
            ..Default::default()
        };
        let msg = tcp.report(3, Some(&udp));
        assert_eq!(msg.udp_packets, Some(6));
        assert_eq!(msg.udp_ping_avg, Some(33.));
        assert_eq!(msg.tcp_ping_avg, None);
        assert_eq!(udp.report(4, None).udp_ping_avg, None);
        assert_eq!(tcp.report(5, Some(&tcp)).udp_packets, None);
    }
    #[test]
    fn only_matching_probes_update_the_clock_once() {
        let mut probe = Probe::default();
        probe.start(23);
        probe.start(31);
        assert_eq!(probe.finish(42), None);
        assert!(probe.finish(23).is_some());
        assert_eq!(probe.finish(23), None);
        assert!(probe.finish(31).is_some());
        assert_eq!(probe.finish(31), None);
        probe.start(37);
        probe.start(39);
        assert!(probe.finish(39).is_some());
        assert_eq!(probe.finish(37), None);
    }
    #[test]
    fn active_retries_are_bounded_and_adapt_to_the_path() {
        let mut p = Probe::default();
        assert_eq!(p.period(false, true), IDLE_PROBE);
        assert_eq!(p.period(true, true), ACTIVE_PROBE);
        p.start(1);
        assert_eq!(p.period(true, true), PROBE_MIN_WAIT);
        p.start(2);
        assert!(!p.overdue());
        p.start(3);
        assert!(p.overdue());
        assert!(p.finish(1).is_some());
        assert!(!p.overdue());
        assert!(p.finish(3).is_some());
        assert_eq!(p.finish(2), None);
        p.start(4);
        p.rtt_ms = 185;
        assert!(p.period(true, true) > Duration::from_millis(370));
        p.rtt_ms = 3000;
        assert_eq!(p.period(true, true), IDLE_PROBE);
    }
    #[test]
    fn age_and_visit_checks_only_filter_media() {
        let now = Instant::now();
        let event = |at| Incoming {
            at,
            visit: 3,
            event: Event::Audio {
                packet: udp::Audio::default(),
                via_udp: true,
            },
        };
        let stale = now - MAX_QUEUE_AGE - Duration::from_millis(1);
        let shared = Shared::default();
        assert!(event(now).stale(&shared));
        assert_eq!(shared.receive_drops.load(Ordering::Relaxed), 0);
        shared.visit.store(3, Ordering::Release);
        assert!(event(stale).stale(&shared));
        assert!(!event(now).stale(&shared));
        assert!(
            !Incoming {
                at: stale,
                visit: 3,
                event: Event::Denied
            }
            .stale(&shared)
        );
        assert_eq!(shared.receive_drops.load(Ordering::Relaxed), 1);
    }
    #[test]
    fn full_send_queue_is_counted_without_blocking() {
        let (commands, _receiver) = mpsc::channel(1);
        let sender = VoiceSender {
            commands,
            shared: Arc::default(),
        };
        assert!(sender.send_opus(1, SILENCE.to_vec(), false).unwrap());
        assert!(!sender.send_opus(2, SILENCE.to_vec(), false).unwrap());
        assert_eq!(sender.shared.send_drops.load(Ordering::Relaxed), 1);
    }
    #[test]
    fn wire_end_marker_decodes_as_one_silent_tick() {
        let mut decoder = opus::Decoder::new(48000, opus::Channels::Mono).unwrap();
        let mut pcm = [0.; 480];
        assert_eq!(
            decoder.decode_float(&SILENCE, &mut pcm, false).unwrap(),
            480
        );
        assert!(pcm.iter().all(|s| s.abs() < 0.001));
    }
    #[tokio::test]
    async fn fragmented_and_oversized_headers() {
        let (mut tx, mut rx) = tokio::io::duplex(32);
        let mut data = BytesMut::new();
        tx.write_all(&[0, 9, 0, 0]).await.unwrap();
        assert!(
            timeout(Duration::from_millis(5), frame(&mut rx, &mut data))
                .await
                .is_err()
        );
        tx.write_all(&[0, 1, 23]).await.unwrap();
        let (kind, payload) = frame(&mut rx, &mut data).await.unwrap();
        assert_eq!((kind, payload[0]), (9, 23));
        tx.write_all(&[0, 9, 255, 255, 255, 255]).await.unwrap();
        assert!(matches!(
            frame(&mut rx, &mut data).await,
            Err(Error::Protocol)
        ));
    }
}
