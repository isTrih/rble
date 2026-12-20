//! A watchOS call is allowed to use Network.framework during a system VoIP call.
//! Accept bytes only from the host's authenticated TLS connection or its UDP peer.
//! Rble still owns framing, authentication, UDP protection, probes and fallback.
use super::{Link, MAX_MEDIA, Voice, server_version};
use crate::{Error, Result};
use bytes::Bytes;
use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    sync::mpsc,
    time::timeout,
};

type SendPacket = Arc<dyn Fn(bool, &[u8]) -> bool + Send + Sync>;

pub struct Input {
    tls: mpsc::Sender<Bytes>,
    udp: mpsc::Sender<Bytes>,
}
impl Input {
    /// Never block a Network.framework callback. A missing TLS fragment is fatal,
    /// while an overloaded datagram receiver can discard old speech.
    pub fn receive(&self, datagram: bool, data: &[u8]) -> bool {
        if datagram {
            if (5..=MAX_MEDIA + 4).contains(&data.len()) {
                let _ = self.udp.try_send(Bytes::copy_from_slice(data));
            }
            return true;
        }
        (1..=65536).contains(&data.len()) && self.tls.try_send(Bytes::copy_from_slice(data)).is_ok()
    }
}

pub struct Connection {
    tls: ControlStream,
    udp: UdpSocket,
}
impl Connection {
    pub fn open(send: impl Fn(bool, &[u8]) -> bool + Send + Sync + 'static) -> (Input, Self) {
        let (tls, incoming) = mpsc::channel(32);
        let (udp, datagrams) = mpsc::channel(48);
        let send: SendPacket = Arc::new(send);
        (
            Input { tls, udp },
            Self {
                tls: ControlStream {
                    send: send.clone(),
                    remaining: Bytes::new(),
                    incoming,
                },
                udp: UdpSocket { send, datagrams },
            },
        )
    }

    pub async fn connect(self, name: &str, ticket: &str) -> Result<Voice> {
        if name.is_empty() || !ticket.starts_with("rble-v1:") || ticket.len() != 51 {
            return Err(Error::Protocol);
        }
        let link = timeout(Duration::from_secs(12), async {
            let (tcp, buf) = server_version(self.tls).await?;
            Link::authenticate(tcp, buf, Some(self.udp), name, ticket).await
        })
        .await??;
        Ok(Voice::spawn(link))
    }
}

pub(super) struct ControlStream {
    send: SendPacket,
    remaining: Bytes,
    incoming: mpsc::Receiver<Bytes>,
}
impl AsyncRead for ControlStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.remaining.is_empty() {
            let Some(chunk) = std::task::ready!(self.incoming.poll_recv(cx)) else {
                return Poll::Ready(Ok(()));
            };
            self.remaining = chunk;
        }
        let take = buf.remaining().min(self.remaining.len());
        buf.put_slice(&self.remaining.split_to(take));
        Poll::Ready(Ok(()))
    }
}
impl AsyncWrite for ControlStream {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(if (self.send)(false, data) {
            Ok(data.len())
        } else {
            Err(io::ErrorKind::BrokenPipe.into())
        })
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
pub(super) struct UdpSocket {
    send: SendPacket,
    datagrams: mpsc::Receiver<Bytes>,
}
impl UdpSocket {
    pub(super) async fn recv(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let packet = self
            .datagrams
            .recv()
            .await
            .ok_or(io::ErrorKind::ConnectionAborted)?;
        buf[..packet.len()].copy_from_slice(&packet);
        Ok(packet.len())
    }
    pub(super) async fn send(&self, data: &[u8]) -> io::Result<usize> {
        if (self.send)(true, data) {
            Ok(data.len())
        } else {
            Err(io::ErrorKind::NotConnected.into())
        }
    }
}
