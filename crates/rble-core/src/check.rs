//! One signed-out check, deliberately independent of the authentication and
//! media state machines. Only UDP echoes measure a network round trip.
use crate::{Client, Error, Result, voice};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    net::UdpSocket,
    time::{Instant, timeout},
};

pub struct ConnectionCheck {
    /// Elapsed time for DNS, connect, TLS, HTTP and a valid readiness body.
    pub accounts_ms: Result<u32>,
    /// Elapsed time up through a compatible, authenticated TLS greeting.
    pub voice_ms: Result<u32>,
    /// None when TLS failed. A single public status echo does not verify
    /// encryption, audio relay or the user's channel permissions.
    pub udp_rtt_ms: Option<Result<u32>>,
}

impl Client {
    pub async fn check_connection(&self) -> ConnectionCheck {
        let accounts = async {
            let (_, elapsed) = timed(self.readiness()).await?;
            Ok(elapsed)
        };
        let voice = async {
            let (peer, elapsed) = match timed(async {
                let (tcp, _) = voice::greeting(self).await?;
                Ok(tcp.get_ref().0.peer_addr()?)
            })
            .await
            {
                Ok(result) => result,
                Err(error) => return (Err(error), None),
            };
            // Never send a datagram to an address obtained from a second
            // lookup. Only use the socket peer of the verified TLS endpoint.
            let udp = timeout(Duration::from_millis(1500), echo(peer))
                .await
                .unwrap_or(Err(Error::Timeout));
            (Ok(elapsed), Some(udp))
        };
        let (accounts_ms, (voice_ms, udp_rtt_ms)) = tokio::join!(accounts, voice);
        ConnectionCheck {
            accounts_ms,
            voice_ms,
            udp_rtt_ms,
        }
    }
}

fn milliseconds(start: Instant) -> u32 {
    start.elapsed().as_millis().min(u32::MAX as u128) as u32
}

async fn timed<T>(task: impl Future<Output = Result<T>>) -> Result<(T, u32)> {
    let start = Instant::now();
    let value = timeout(Duration::from_secs(5), task).await??;
    Ok((value, milliseconds(start)))
}

async fn echo(peer: SocketAddr) -> Result<u32> {
    // Legacy Mumble status ping, no media, account ID or session token.
    let socket = UdpSocket::bind(if peer.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    })
    .await?;
    socket.connect(peer).await?;
    let mut request = [0u8; 12];
    request[4..].copy_from_slice(&rand::random::<[u8; 8]>());
    let start = Instant::now();
    socket.send(&request).await?;
    // One surplus byte distinguishes oversized and valid datagrams.
    let mut reply = [0u8; 25];
    for _ in 0..4 {
        let n = socket.recv(&mut reply).await?;
        if n == 24 && reply[4..12] == request[4..] {
            return Ok(milliseconds(start));
        }
    }
    Err(Error::Protocol)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn status_requires_matching_peer_nonce_and_exact_length() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer = server.local_addr().unwrap();
        let responder = async {
            let mut request = [0; 13];
            let (n, from) = server.recv_from(&mut request).await.unwrap();
            assert_eq!(n, 12);
            assert_eq!(&request[..4], &[0; 4]);
            let mut reply = [0; 25];
            reply[4..12].copy_from_slice(&request[4..12]);
            reply[5] ^= 1;
            server.send_to(&reply[..24], from).await.unwrap();
            reply[5] ^= 1;
            server.send_to(&reply[..23], from).await.unwrap();
            server.send_to(&reply, from).await.unwrap();
            server.send_to(&reply[..24], from).await.unwrap();
        };
        let (result, ()) = timeout(Duration::from_secs(2), async {
            tokio::join!(echo(peer), responder)
        })
        .await
        .unwrap();
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn wrong_or_truncated_echoes_cannot_be_reported_as_success() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let peer = server.local_addr().unwrap();
        let responder = async {
            let mut request = [0; 12];
            let (_, from) = server.recv_from(&mut request).await.unwrap();
            let mut reply = [0; 25];
            reply[4..12].copy_from_slice(&request[4..]);
            server.send_to(&reply[..23], from).await.unwrap();
            server.send_to(&reply, from).await.unwrap();
            reply[6] ^= 1;
            for _ in 0..2 {
                server.send_to(&reply[..24], from).await.unwrap();
            }
        };
        let (result, ()) = timeout(Duration::from_secs(2), async {
            tokio::join!(echo(peer), responder)
        })
        .await
        .unwrap();
        assert!(matches!(result, Err(Error::Protocol)));
    }
}
