use crate::{
    LoginWindow, Reading, State, Tester,
    platform::{self, MicRequest},
};
use rble_desktop::{CheckLine, Command, Desktop, SoundPhase, Update};
use slint::ComponentHandle;

#[derive(Default)]
pub struct Panel {
    request: u32,
}

fn reading(line: CheckLine) -> Reading {
    Reading {
        ok: line.ok,
        text: line.text.into(),
    }
}

fn finish(ui: &Tester, status: &str, warning: bool) {
    ui.set_listening(false);
    ui.set_playing(false);
    ui.set_progress(0);
    ui.set_level(0);
    ui.set_status(status.into());
    ui.set_warning(warning);
}

impl Panel {
    pub fn action(&mut self, action: &str, login: &LoginWindow, desktop: &Desktop) {
        let ui = login.global::<Tester>();
        let form = login.global::<State>();
        if !ui.get_opened() && action != "open" {
            return;
        }
        if matches!(action, "cancel" | "close") {
            self.request = self.request.wrapping_add(1);
            desktop.dispatch(Command::CancelCheck);
            ui.set_probing(false);
            if ui.get_listening() {
                finish(&ui, "已停止", false);
            }
            if action == "close" {
                ui.set_opened(false);
            }
            return;
        }
        if form.get_busy() || form.get_signed_in() || ui.get_probing() || ui.get_listening() {
            return;
        }
        self.request = self.request.wrapping_add(1);
        match action {
            "open" => {
                ui.set_accounts(Reading::default());
                ui.set_voice(Reading::default());
                ui.set_udp(Reading::default());
                finish(&ui, "", false);
                ui.set_opened(true);
            }
            "network" => {
                ui.set_probing(true);
                if !desktop.dispatch(Command::CheckConnection {
                    request: self.request,
                    host: form.get_host().to_string(),
                }) {
                    ui.set_probing(false);
                    ui.set_accounts(Reading {
                        ok: false,
                        text: "暂不可用".into(),
                    });
                    ui.set_voice(Reading::default());
                    ui.set_udp(Reading::default());
                }
            }
            "sound" => {
                ui.set_listening(true);
                ui.set_warning(false);
                ui.set_status("正在请求麦克风权限…".into());
                if let Some(granted) = platform::authorize_mic(MicRequest::Test(self.request)) {
                    self.permission(self.request, granted, login, desktop);
                }
            }
            _ => {}
        }
    }

    pub fn permission(&self, request: u32, granted: bool, login: &LoginWindow, desktop: &Desktop) {
        let ui = login.global::<Tester>();
        if request != self.request || !ui.get_opened() || !ui.get_listening() {
            return;
        }
        if !granted {
            finish(&ui, "请在系统设置中允许使用麦克风", true);
        } else if !login.window().is_visible() || login.window().is_minimized() {
            finish(&ui, "已停止", false);
        } else if desktop.dispatch(Command::CheckSound {
            request,
            denoise: ui.get_denoise(),
        }) {
            ui.set_status("正在打开麦克风…".into());
        } else {
            finish(&ui, "无法开始试音，请重试", true);
        }
    }

    pub fn update(&self, event: Update, login: &LoginWindow) {
        let ui = login.global::<Tester>();
        if !ui.get_opened() {
            return;
        }
        match event {
            Update::ConnectionCheck {
                request,
                accounts,
                voice,
                udp,
            } if request == self.request && ui.get_probing() => {
                ui.set_probing(false);
                ui.set_accounts(reading(accounts));
                ui.set_voice(reading(voice));
                ui.set_udp(udp.map(reading).unwrap_or(Reading {
                    ok: false,
                    text: "已跳过".into(),
                }));
            }
            Update::SoundCheck { request, state }
                if request == self.request && ui.get_listening() =>
            {
                use SoundPhase::*;
                match state.phase {
                    Recording | Playing => {
                        let playback = state.phase == Playing;
                        ui.set_status(
                            if playback {
                                "正在回放"
                            } else {
                                "正在录音"
                            }
                            .into(),
                        );
                        ui.set_playing(playback);
                        ui.set_progress(state.progress.into());
                        ui.set_level(state.level.into());
                    }
                    Complete => finish(&ui, "回放完成", false),
                    Quiet => finish(&ui, "输入声音较轻，请靠近麦克风重试", true),
                    InputError => finish(&ui, "请检查麦克风和系统权限", true),
                    OutputError => finish(&ui, "请检查扬声器或耳机", true),
                    CodecError => finish(&ui, "音频处理失败，请重试", true),
                    Timeout => finish(&ui, "设备响应超时，请重试", true),
                }
            }
            _ => {}
        }
    }
}
