//! This panel belongs to the voice visit, never to the selected conversation.
use super::{Controller, State, chat};
use crate::{ListRow, Member};
use rble_desktop::{Command, Place, Room, emoji};
use slint::{ComponentHandle, ModelRc, VecModel};

fn target(room: &Room, places: &[Place]) -> Option<chat::Destination> {
    let lane = room
        .navigation
        .iter()
        .find(|l| l.id == Some(room.current))?;
    let dest = chat::Destination {
        channel: room.current,
        instance: lane.instance.clone(),
        topic: None,
    };
    (dest.valid()
        && !lane.voice_only
        && places.iter().any(|p| {
            p.id == Some(dest.channel)
                && p.instance == dest.instance
                && p.mode == chat::Mode::Mixed
                && p.preview.can_browse
        }))
    .then_some(dest)
}

impl Controller {
    #[cfg(feature = "preview")]
    pub(crate) fn panel_messages(&self) -> Vec<String> {
        use slint::Model;
        self.overlay
            .get_recent()
            .iter()
            .map(|r| r.subtitle.to_string())
            .collect()
    }

    pub fn float(&mut self, visible: bool) {
        if !visible {
            self.close_floating_call_menu();
        }
        self.window.global::<State>().set_overlay(visible);
        self.refresh_overlay();
    }

    pub fn toggle_float(&mut self) {
        self.float(!self.overlay.window().is_visible());
    }

    pub fn expand_float(&mut self) {
        self.close_floating_call_menu();
        self.overlay.set_expanded(!self.overlay.get_expanded());
        self.refresh_overlay();
        crate::presentation::size_overlay(&self.overlay);
        crate::presentation::fit_overlay(self.overlay.window());
    }

    pub fn floating_contact(&mut self, key: &str) {
        let floating = self.overlay.window();
        let main = self.window.window();
        let from = self.overlay.global::<State>();
        let target = self.window.global::<State>();
        let src = floating.position();
        let dst = main.position();
        let scale = floating.scale_factor() / main.scale_factor();
        target.set_card_x((src.x - dst.x) as f32 / main.scale_factor() + from.get_card_x() * scale);
        target.set_card_y((src.y - dst.y) as f32 / main.scale_factor() + from.get_card_y() * scale);
        target.set_card_radius(from.get_card_radius() * scale);
        self.contact(key);
    }

    pub fn open_voice_chat(&mut self) {
        if let Some(room) = &self.room {
            let id = room.current;
            self.browse(id as i32, None);
            self.show();
        }
    }

    pub(super) fn refresh_speakers(&self) {
        let speaker = self.room.as_ref().and_then(|r| {
            r.members
                .iter()
                .find(|m| m.member.channel == r.current && self.active.contains(&m.member.session))
        });
        let name = speaker.map_or("", |m| m.display.as_str());
        self.window.global::<State>().set_voice_speaker(name.into());
        self.overlay.set_active(speaker.is_some());
        self.overlay.set_speaker(name.into());
        if self.visible {
            crate::view::speaking_rows(
                self.window.global::<State>().get_voice_people(),
                &self.active,
            );
        } else if self.overlay.get_expanded() {
            crate::view::speaking_rows(self.overlay.get_people(), &self.active);
        }
    }

    // A single model backs the active channel on the left and the expanded
    // panel. It contains no network addresses, drafts or attachment URLs.
    fn voice_people(&self, ui: &State) -> ModelRc<Member> {
        let Some(room) = &self.room else {
            return ModelRc::default();
        };
        let occupants: std::collections::HashMap<_, _> = self
            .inbox
            .places
            .iter()
            .find(|p| p.id == Some(room.current))
            .into_iter()
            .flat_map(|p| p.preview.members.iter())
            .map(|m| (m.id, m))
            .collect();
        let people = room
            .members
            .iter()
            .filter(|p| p.member.channel == room.current)
            .map(|p| {
                let m = &p.member;
                let mine = m.session == room.session;
                let occupant = m
                    .user_id
                    .and_then(|id| occupants.get(&i64::from(id)).copied());
                let labels = occupant
                    .and_then(|o| o.portrait.as_ref())
                    .map(|v| crate::view::portrait(Some(v)))
                    .unwrap_or_else(|| crate::view::labels(&p.equipment));
                let managed = occupant.and_then(|o| o.managed_mute);
                Member {
                    id: m.session as i32,
                    away: occupant.is_some_and(|o| o.away),
                    user_id: m.user_id.unwrap_or_default() as i32,
                    labels,
                    can_moderate: !mine && managed.is_some(),
                    managed_mute: managed.unwrap_or(false),
                    platform: crate::view::platform(occupant.and_then(|o| o.platform.as_deref())),
                    name: p.display.as_str().into(),
                    letter: emoji::initial(&p.display).into(),
                    mine,
                    picture: crate::media::avatar(p.avatar_asset_id),
                    muted: m.muted
                        || m.suppressed
                        || if mine { ui.get_muted() } else { m.self_muted },
                    deaf: m.deafened || if mine { ui.get_deaf() } else { m.self_deafened },
                    talking: self.active.contains(&m.session),
                    ..Default::default()
                }
            })
            .collect::<Vec<_>>();
        let prior = if self.overlay.get_expanded() {
            self.overlay.get_people()
        } else {
            ui.get_voice_people()
        };
        crate::view::update_rows(prior, people)
    }

    pub(super) fn refresh_overlay(&self) {
        let ui = self.window.global::<State>();
        let panel = &self.overlay;
        let shown = ui.get_overlay() && ui.get_connected();
        let floating = panel.global::<State>();
        let expanded = shown && panel.get_expanded();
        if !expanded && floating.get_painting() && !self.visible {
            crate::media::ornaments::clear(&ui);
        }
        floating.set_theme_font(ui.get_theme_font());
        floating.set_theme_animations(ui.get_theme_animations());
        floating.set_game(ui.get_playing());
        floating.set_painting(expanded);
        floating.set_media_ready(ui.get_media_ready());
        let lane = self.room.as_ref().and_then(|room| {
            room.navigation
                .iter()
                .find(|lane| lane.id == Some(room.current))
        });
        let people = if self.visible || shown && panel.get_expanded() {
            self.voice_people(&ui)
        } else {
            ModelRc::default()
        };
        if self.visible {
            ui.set_voice_instance(lane.map_or("", |l| l.instance.as_str()).into());
            ui.set_voice_people(people.clone());
        }
        self.tray.set_floating(shown);
        if !shown {
            if panel.window().is_visible() {
                let _ = panel.hide();
            }
            panel.set_expanded(false);
            panel.set_people(ModelRc::default());
            panel.set_channel("".into());
            panel.set_detail("".into());
            self.refresh_speakers();
            self.refresh_excerpt();
            return;
        }
        if let Some(room) = &self.room {
            let name = lane.map_or("语音频道", |l| l.name.as_str());
            let members = room
                .members
                .iter()
                .filter(|p| p.member.channel == room.current);
            panel.set_channel(name.into());
            panel.set_detail(
                format!(
                    "{} 人  ·  {} 加入",
                    members.clone().count(),
                    self.joined_at.as_ref().map_or("—", |(_, t)| t.as_str())
                )
                .into(),
            );
            panel.set_people(if panel.get_expanded() {
                people
            } else {
                ModelRc::default()
            });
        }
        self.refresh_speakers();
        panel.set_muted(ui.get_muted());
        panel.set_deaf(ui.get_deaf());
        if !panel.window().is_visible() && crate::presentation::show_overlay(panel).is_err() {
            ui.set_overlay(false);
            self.tray.set_floating(false);
            panel.set_expanded(false);
            self.update_error("未能打开语音悬浮窗，请重试。");
        }
        self.refresh_excerpt();
    }

    pub(super) fn refresh_excerpt(&self) {
        let wanted = self
            .room
            .as_ref()
            .filter(|_| self.overlay.get_expanded())
            .and_then(|room| target(room, &self.inbox.places));
        self.overlay.set_chat_available(wanted.is_some());
        let page = self.snapshot.as_deref().filter(|p| {
            wanted.as_ref().is_some_and(|dest| {
                p.topic.is_none()
                    && p.channel.id == dest.channel
                    && p.channel.instance == dest.instance
            })
        });
        let remote = wanted.filter(|_| page.is_none());
        if *self.preview_target.borrow() != remote {
            self.overlay.set_recent(ModelRc::default());
            if self.desktop.dispatch(Command::VoicePreview {
                destination: remote.clone(),
            }) {
                self.preview_target.replace(remote);
            }
        }
        if let Some(page) = page {
            self.set_recent(rble_desktop::excerpts(page));
        } else if !self.overlay.get_chat_available() {
            self.overlay.set_recent(ModelRc::default());
        }
    }

    pub(super) fn voice_excerpt(&self, dest: chat::Destination, items: Vec<(String, String)>) {
        if self.overlay.get_expanded()
            && self.preview_target.borrow().as_ref() == Some(&dest)
            && self
                .room
                .as_ref()
                .and_then(|r| target(r, &self.inbox.places))
                == Some(dest)
        {
            self.set_recent(items);
        }
    }

    fn set_recent(&self, lines: Vec<(String, String)>) {
        let rows = lines
            .into_iter()
            .map(|(name, body)| ListRow {
                title: name.into(),
                subtitle: body.into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        self.overlay.set_recent(ModelRc::new(VecModel::from(rows)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_only_reads_the_visible_mixed_lane_of_the_same_voice_visit() {
        let instance = "a".repeat(32);
        let room = Room {
            session: 9,
            current: 4,
            channels: vec![],
            members: vec![],
            udp: true,
            navigation: vec![rble_desktop::Navigation {
                id: Some(4),
                name: "A".into(),
                avatar: String::new(),
                icon_upload_id: None,
                instance: instance.clone(),
                depth: 0,
                voice_only: false,
                can_enter: true,
            }],
        };
        let mut place = Place {
            id: Some(4),
            name: "A".into(),
            instance: instance.clone(),
            avatar: String::new(),
            icon_upload_id: None,
            mode: chat::Mode::Mixed,
            preview: chat::Preview {
                can_browse: true,
                ..Default::default()
            },
        };
        let readable = |lane: &Place| target(&room, std::slice::from_ref(lane)).is_some();
        assert!(readable(&place));
        place.id = Some(5);
        assert!(!readable(&place));
        place.id = Some(4);
        place.instance = "b".repeat(32);
        assert!(!readable(&place));
        place.instance = instance;
        for mode in [chat::Mode::VoiceOnly, chat::Mode::Forum, chat::Mode::Direct] {
            place.mode = mode;
            assert!(!readable(&place));
        }
        place.mode = chat::Mode::Mixed;
        place.preview.can_browse = false;
        assert!(!readable(&place));
    }
}
