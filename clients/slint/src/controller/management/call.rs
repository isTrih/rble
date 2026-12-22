//! Moderation belongs to the live roster, including the detached panel.
//! Never infer privileges from a role name or use a voice session as an account.
use super::*;
use rble_desktop::Place;

pub(in crate::controller) struct CallMenu {
    id: u64,
    source: String,
    muted: bool,
    floating: bool,
    pending: Option<u32>,
    applying: bool,
    destinations: Value,
}

fn allowed(places: &[Place], id: u64) -> Option<(&str, &str, bool)> {
    let mut matches = places.iter().filter_map(|place| {
        let m = place
            .preview
            .members
            .iter()
            .find(|o| u64::try_from(o.id) == Ok(id))?;
        Some((
            place.instance.as_str(),
            m.nickname.as_str(),
            m.managed_mute?,
        ))
    });
    let first = matches.next()?;
    (!first.0.is_empty() && matches.next().is_none()).then_some(first)
}

impl CallMenu {
    fn current(&self, places: &[Place]) -> bool {
        allowed(places, self.id)
            .is_some_and(|(source, _, muted)| source == self.source && muted == self.muted)
    }
}

pub(crate) fn bind(ui: &State, floating: bool) {
    ui.on_call_menu(move |op, key| with_app(|app| app.call_action(floating, &op, &key)));
}

impl Controller {
    fn call_ui(&self, floating: bool) -> State<'_> {
        if floating {
            self.overlay.global::<State>()
        } else {
            self.window.global::<State>()
        }
    }

    pub(in crate::controller) fn dismiss_call_menu(&mut self) {
        if let Some(menu) = self.call_menu.take() {
            let ui = self.call_ui(menu.floating);
            ui.set_call_name("".into());
            ui.set_call_choices(ModelRc::default());
            ui.set_call_status("".into());
            ui.set_call_busy(false);
        }
    }

    pub(in crate::controller) fn close_floating_call_menu(&mut self) {
        if self.call_menu.as_ref().is_some_and(|m| m.floating) {
            self.dismiss_call_menu();
        }
    }

    pub(in crate::controller) fn reconcile_call_menu(&mut self) {
        if self
            .call_menu
            .as_ref()
            .is_some_and(|m| !m.applying && !m.current(&self.inbox.places))
        {
            self.dismiss_call_menu();
        }
    }

    pub(crate) fn set_pending_mute(&mut self, request: Option<u32>) {
        self.pending_mute = request;
        for floating in [false, true] {
            self.call_ui(floating).set_muting(request.is_some());
        }
    }

    fn call_action(&mut self, floating: bool, op: &str, key: &str) {
        if op == "close" {
            self.dismiss_call_menu();
            return;
        }
        if self.account_id <= 0 || !self.call_ui(floating).get_painting() {
            return;
        }
        if self.call_menu.as_ref().is_some_and(|v| v.applying) {
            return;
        }
        let direct = matches!(op, "mute" | "unmute");
        let action = if direct || op == "open" {
            let Ok(id) = key.parse::<u64>() else { return };
            if id == 0 || id == self.account_id as u64 {
                return;
            }
            self.dismiss_call_menu();
            let Some((instance, name, muted)) = allowed(&self.inbox.places, id) else {
                return;
            };
            if direct {
                if self.pending_mute.is_some() || muted != (op == "unmute") {
                    return;
                }
                return self.send_call_operation(Operation::VoiceMute { id, muted: !muted }, true);
            }
            self.call_menu = Some(CallMenu {
                id,
                source: instance.to_owned(),
                muted,
                floating,
                pending: None,
                applying: false,
                destinations: Value::Null,
            });
            let ui = self.call_ui(floating);
            ui.set_call_name(name.into());
            ui.set_call_status("正在获取可移入的频道…".into());
            Operation::VoiceDestinations { id }
        } else {
            let Some(menu) = &self.call_menu else { return };
            if floating != menu.floating || !menu.current(&self.inbox.places) {
                self.dismiss_call_menu();
                self.update_error("通话状态或权限已变化，请重新选择成员。");
                return;
            }
            match op {
                "move" => {
                    let Ok((action, _)) = members::destination(menu.id, &menu.destinations, key)
                    else {
                        return;
                    };
                    action
                }
                _ => return,
            }
        };
        self.send_call_operation(action, false);
    }

    fn send_call_operation(&mut self, action: Operation, direct: bool) {
        self.admin_serial = self.admin_serial.wrapping_add(1);
        let request = self.admin_serial;
        if direct {
            self.set_pending_mute(Some(request));
        } else if let Some(menu) = self.call_menu.as_mut() {
            menu.applying = matches!(action, Operation::VoiceMove { .. });
            menu.pending = Some(request);
            if menu.applying {
                let floating = menu.floating;
                let ui = self.call_ui(floating);
                ui.set_call_busy(true);
                ui.set_call_status("正在移动…".into());
            }
        } else {
            return;
        }
        if !self.desktop.dispatch(Command::Manage {
            request,
            action: Box::new(action),
        }) {
            self.call_reply(request, None);
            return;
        }
        Timer::single_shot(Duration::from_secs(20), move || {
            with_app(|c| {
                if c.call_pending(request) {
                    c.call_reply(request, None);
                }
            })
        });
    }

    pub(super) fn call_pending(&self, request: u32) -> bool {
        self.pending_mute == Some(request)
            || self
                .call_menu
                .as_ref()
                .is_some_and(|m| m.pending == Some(request))
    }

    pub(super) fn call_reply(&mut self, request: u32, data: Option<Value>) {
        if self.pending_mute == Some(request) {
            self.set_pending_mute(None);
            self.dispatch(Command::RefreshCommunity);
            if data.is_none() {
                self.update_error("未确认闭麦状态，请刷新名单。");
            }
            return;
        }
        if !self.call_pending(request) {
            return;
        }
        let Some(menu) = self.call_menu.as_mut() else {
            return;
        };
        menu.pending = None;
        let floating = menu.floating;
        if menu.applying {
            self.dispatch(Command::RefreshCommunity);
            if data.is_some() {
                self.dismiss_call_menu();
            } else {
                let ui = self.call_ui(floating);
                ui.set_call_status("未确认结果，请关闭后刷新名单。".into());
                ui.set_call_choices(ModelRc::default());
            }
            return;
        }
        let Some(data) = data.filter(|d| {
            text(d, "source") == menu.source
                && !text(d, "visit").is_empty()
                && menu.current(&self.inbox.places)
        }) else {
            self.call_ui(floating)
                .set_call_status("暂无可移入的频道".into());
            return;
        };
        let choices = rows(&data, "destinations")
            .filter(|v| !text(v, "instance").is_empty() && text(v, "instance") != menu.source)
            .map(|v| ListRow {
                key: text(v, "instance").into(),
                title: text(v, "name").into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        menu.destinations = data;
        let ui = self.call_ui(floating);
        ui.set_call_status(
            if choices.is_empty() {
                "暂无可移入的频道"
            } else {
                "移动到语音频道"
            }
            .into(),
        );
        ui.set_call_choices(model(choices));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_live_capabilities_allow_roster_actions() {
        let mut place = Place {
            id: Some(1),
            name: "Test".into(),
            avatar: String::new(),
            icon_upload_id: None,
            instance: "one".into(),
            mode: rble_desktop::chat::Mode::Mixed,
            preview: Default::default(),
        };
        place
            .preview
            .members
            .push(serde_json::from_value(json!({"id":1,"nickname":"Alice"})).unwrap());
        assert!(allowed(std::slice::from_ref(&place), 1).is_none());
        place.preview.members[0].managed_mute = Some(false);
        assert_eq!(
            allowed(std::slice::from_ref(&place), 1),
            Some(("one", "Alice", false))
        );
        let mut next = place.clone();
        next.instance = "two".into();
        assert!(allowed(&[place, next], 1).is_none());
    }
}
