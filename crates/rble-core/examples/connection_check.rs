//! Check a server without credentials, a session, media or a microphone.
use rble_core::{Client, Result, ServerAddress};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let server = ServerAddress::new(&std::env::args().nth(1).unwrap_or_default())?;
    let report = Client::new(server, None)?.check_connection().await;
    println!("Account readiness (ms) {:?}", report.accounts_ms);
    println!("Voice greeting (ms) {:?}", report.voice_ms);
    println!("Public UDP echo RTT (ms) {:?}", report.udp_rtt_ms);
    report.accounts_ms?;
    report.voice_ms?;
    Ok(())
}
