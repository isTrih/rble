//! C boundary for the watchOS Network.framework and AVAudioEngine adapters.
#![cfg(target_os = "watchos")]

use rble_core::{
    Error,
    audio::watch::Device,
    voice::apple::{Connection, Input},
};
use std::{slice, str, sync::Arc, thread};
use tokio::{runtime, sync::oneshot};
use zeroize::Zeroizing;

type Send = extern "C" fn(usize, bool, *const u8, usize) -> bool;
type Changed = extern "C" fn(usize, u32, u32, bool, bool);
type Link = extern "C" fn(usize, usize, usize, *const u8, usize);

/// # Safety
/// The UTF-8 buffer and callback context must live until this function
/// returns. The callback copies the target before returning to Rust.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_links(
    context: usize,
    bytes: *const u8,
    length: usize,
    explicit: bool,
    emit: Link,
) {
    use rble_core::links;
    if bytes.is_null() || !(1..=16384).contains(&length) {
        return;
    }
    // SAFETY: synchronous, immutable borrow from the caller.
    let Ok(text) = str::from_utf8(unsafe { slice::from_raw_parts(bytes, length) }) else {
        return;
    };
    if explicit {
        if let Some(url) = links::destination(text)
            && matches!(url.scheme(), "http" | "https")
        {
            emit(
                context,
                0,
                length,
                url.as_str().as_ptr(),
                url.as_str().len(),
            );
        }
    } else {
        for (range, target) in links::find(text) {
            emit(
                context,
                range.start,
                range.end,
                target.as_ptr(),
                target.len(),
            );
        }
    }
}

/// # Safety
/// The UTF-8 buffer must be valid for length bytes until this call returns.
/// The callback copies the borrowed, validated URL synchronously.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_invite(
    context: usize,
    bytes: *const u8,
    length: usize,
    emit: Link,
) {
    if bytes.is_null() || !(1..=768).contains(&length) {
        return;
    }
    // SAFETY: immutable borrow for the duration of this call only.
    if let Ok(text) = str::from_utf8(unsafe { slice::from_raw_parts(bytes, length) })
        && let Some([_, _, url]) = rble_core::links::uu_invite(text)
    {
        emit(context, 0, length, url.as_ptr(), url.len());
    }
}

/// Resolve a literal invitation and the two public URLSession responses.
/// With empty lists the caller gets the canonical invitation only.
///
/// # Safety
/// All buffers are borrowed until this call returns. A null list is valid
/// only with zero length. The callback copies the JSON synchronously.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_table(
    context: usize,
    text: *const u8,
    length: usize,
    waiting: *const u8,
    waiting_len: usize,
    playing: *const u8,
    playing_len: usize,
    emit: Link,
) {
    if text.is_null() || !(1..=128).contains(&length) {
        return;
    }
    // SAFETY: the caller guarantees the input buffers live until return.
    let Ok(raw) = str::from_utf8(unsafe { slice::from_raw_parts(text, length) }) else {
        return;
    };
    let Some(code) = rble_core::links::table_invite(raw) else {
        return;
    };
    let data = |ptr: *const u8, len: usize| {
        if ptr.is_null() || len == 0 || len > 256 * 1024 {
            &[][..]
        } else {
            // SAFETY: same borrow as above, never retained by the parser.
            unsafe { slice::from_raw_parts(ptr, len) }
        }
    };
    if let Some(table) = rble_core::tables::from_lists(
        &code,
        data(waiting, waiting_len),
        data(playing, playing_len),
    ) && let Ok(bytes) = serde_json::to_vec(&table)
    {
        emit(context, 0, length, bytes.as_ptr(), bytes.len());
    }
}

pub struct Call {
    audio: Arc<Device>,
    net: Input,
    stop: oneshot::Sender<()>,
    worker: thread::JoinHandle<()>,
}

/// # Safety
/// Both strings must be readable for their specified lengths. The host keeps
/// context and callbacks alive until close returns. Callbacks never call close
/// synchronously on the worker, and copy outgoing bytes before returning.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_start(
    context: usize,
    user: *const u8,
    user_len: usize,
    credentials: *const u8,
    length: usize,
    channel: u32,
    send: Send,
    changed: Changed,
) -> *mut Call {
    if user.is_null() || credentials.is_null() || !(1..=128).contains(&user_len) || length != 51 {
        return std::ptr::null_mut();
    }
    // SAFETY: the host supplies two immutable UTF-8 buffers for this call only.
    let (Ok(name), Ok(ticket)) = (
        unsafe { str::from_utf8(slice::from_raw_parts(user, user_len)) },
        unsafe { str::from_utf8(slice::from_raw_parts(credentials, length)) },
    ) else {
        return std::ptr::null_mut();
    };
    let name = name.to_owned();
    let ticket = Zeroizing::new(ticket.to_owned());
    let (net, socket) =
        Connection::open(move |udp, packet| send(context, udp, packet.as_ptr(), packet.len()));
    let (audio, engine) = Device::pair();
    let (stop, closed) = oneshot::channel();
    let Ok(worker) = thread::Builder::new()
        .name("rble.watch".into())
        .stack_size(1024 * 1024)
        .spawn(move || {
            // Match the Network.framework queue while an actual call is
            // running. The system manages the audio render thread separately.
            // SAFETY: this only assigns a documented QoS to the current thread.
            unsafe {
                libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INITIATED, 0);
            }
            let Ok(runtime) = runtime::Builder::new_current_thread().enable_time().build() else {
                changed(context, 2, 0, false, false);
                return;
            };
            runtime.block_on(async move {
                let run = async move {
                    let voice = socket.connect(&name, &ticket).await?;
                    drop(ticket);
                    engine
                        .run(voice, channel, |s| {
                            changed(
                                context,
                                u32::from(s.joined),
                                s.participants,
                                s.blocked,
                                s.udp,
                            )
                        })
                        .await
                };
                tokio::select! {
                    biased;
                    _ = closed => {},
                    result = run => {
                        let code = match result {
                            Err(Error::Revoked | Error::Rejected(_)) => 3,
                            Err(Error::AudioDevice | Error::Codec) => 4,
                            _ => 2,
                        };
                        changed(context, code, 0, false, false);
                    }
                }
            });
        })
    else {
        return std::ptr::null_mut();
    };
    Box::into_raw(Box::new(Call {
        audio,
        net,
        stop,
        worker,
    }))
}

/// # Safety
/// Call is live for the duration and data is readable for length bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_receive(
    call: &Call,
    udp: bool,
    data: *const u8,
    length: usize,
) -> bool {
    if data.is_null() || !(1..=65536).contains(&length) {
        return false;
    }
    // SAFETY: borrowed for the synchronous receive call; the channel owns a copy.
    call.net
        .receive(udp, unsafe { slice::from_raw_parts(data, length) })
}

#[unsafe(no_mangle)]
pub extern "C" fn rble_watch_configure(
    call: &Call,
    rate: u32,
    muted: bool,
    deaf: bool,
    frames: usize,
) {
    call.audio.configure(rate, muted, deaf, frames);
}

#[unsafe(no_mangle)]
pub extern "C" fn rble_watch_short_reads(call: &Call) -> u64 {
    call.audio.diagnostics().1
}

#[unsafe(no_mangle)]
pub extern "C" fn rble_watch_output_frames(call: &Call) -> usize {
    call.audio.diagnostics().0
}

/// # Safety
/// Live call and readable interleaved float samples for the callback duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_capture(
    call: &Call,
    samples: *const f32,
    count: usize,
    stride: usize,
) {
    if samples.is_null() || count > 65536 {
        return;
    }
    // SAFETY: AVAudioSinkNode owns the input buffer until this call returns.
    call.audio
        .capture(unsafe { slice::from_raw_parts(samples, count) }, stride);
}

/// # Safety
/// Live call and exclusive writable float samples for the callback duration.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_render(call: &Call, samples: *mut f32, count: usize) {
    if samples.is_null() || count > 65536 {
        return;
    }
    // SAFETY: AVAudioSourceNode supplies the exclusive mono output buffer.
    call.audio
        .render(unsafe { slice::from_raw_parts_mut(samples, count) });
}

/// # Safety
/// Exactly once per successful start, after all host reads and audio
/// callbacks have ended. No callback can outlive the joined worker.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rble_watch_close(call: *mut Call) {
    if call.is_null() {
        return;
    }
    // SAFETY: exclusive ownership of the pointer returned by rble_watch_start.
    let Call { stop, worker, .. } = *unsafe { Box::from_raw(call) };
    let _ = stop.send(());
    let _ = worker.join();
}
