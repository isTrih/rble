//! Signed-out, user-initiated checks. The session owns availability. The UI
//! can always stop the device without waiting for HTTP, SQLite or the actor.
use super::{Configuration, Emit, Update};
use rble_core::{Error, Result, audio::SoundCheck};
use serde::Serialize;
use std::sync::Mutex;
use tokio::{runtime::Handle, task::AbortHandle};

#[derive(Clone, Serialize)]
pub struct CheckLine {
    pub ok: bool,
    pub text: String,
}

impl CheckLine {
    fn endpoint(result: Result<u32>) -> Self {
        let text = match result {
            Ok(0) => "< 1 ms".into(),
            Ok(ms) => format!("{ms} ms"),
            Err(Error::Timeout) => "连接超时".into(),
            Err(Error::Certificate) => "证书未通过".into(),
            Err(Error::InvalidHost) => "地址无效".into(),
            Err(Error::Api(_, _)) => "服务未就绪".into(),
            Err(Error::Protocol) => "协议不匹配".into(),
            Err(_) => "连接失败".into(),
        };
        Self {
            ok: result.is_ok(),
            text,
        }
    }
}

#[derive(Default)]
enum Mode {
    #[default]
    Disabled,
    Idle,
    Network(AbortHandle),
    Audio {
        _guard: SoundCheck,
    },
}
impl Drop for Mode {
    fn drop(&mut self) {
        if let Self::Network(task) = self {
            task.abort();
        }
        // Dropping the SoundCheck closes its gate synchronously.
    }
}

pub(super) struct Checks {
    mode: Mutex<Mode>,
    runtime: Handle,
    emit: Emit,
    config: Configuration,
}

impl Checks {
    pub fn new(config: Configuration, runtime: Handle, emit: Emit) -> Self {
        Self {
            config,
            runtime,
            emit,
            mode: Mutex::default(),
        }
    }
    pub fn available(&self, allowed: bool) {
        if let Ok(mut mode) = self.mode.lock() {
            *mode = if allowed { Mode::Idle } else { Mode::Disabled };
        }
    }
    pub fn cancel(&self) {
        if let Ok(mut mode) = self.mode.lock()
            && !matches!(*mode, Mode::Disabled)
        {
            *mode = Mode::Idle;
        }
    }
    pub fn connection(&self, request: u32, host: String) -> bool {
        let Ok(mut mode) = self.mode.lock() else {
            return false;
        };
        if matches!(*mode, Mode::Disabled) {
            return false;
        }
        let emit = self.emit.clone();
        let config = self.config.clone();
        *mode = Mode::Network(
            self.runtime
                .spawn(async move {
                    let (accounts, voice, udp) = match config.client(&host) {
                        Ok(client) => {
                            let check = client.check_connection().await;
                            let udp = check.udp_rtt_ms.map(|result| match result {
                                Ok(ms) => CheckLine::endpoint(Ok(ms)),
                                Err(_) => CheckLine {
                                    ok: false,
                                    text: "未响应".into(),
                                },
                            });
                            (
                                CheckLine::endpoint(check.accounts_ms),
                                CheckLine::endpoint(check.voice_ms),
                                udp,
                            )
                        }
                        Err(error) => {
                            let failed = CheckLine::endpoint(Err(error));
                            (failed.clone(), failed, None)
                        }
                    };
                    emit(Update::ConnectionCheck {
                        request,
                        accounts,
                        voice,
                        udp,
                    });
                })
                .abort_handle(),
        );
        true
    }
    pub fn sound(&self, request: u32, denoise: bool) -> bool {
        let Ok(mut mode) = self.mode.lock() else {
            return false;
        };
        if matches!(*mode, Mode::Disabled) {
            return false;
        }
        *mode = Mode::Idle;
        let emit = self.emit.clone();
        let Ok(handle) = SoundCheck::start(denoise, move |state| {
            emit(Update::SoundCheck { request, state })
        }) else {
            return false;
        };
        *mode = Mode::Audio { _guard: handle };
        true
    }
}
