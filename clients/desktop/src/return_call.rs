//! One short-lived handoff for a user-confirmed desktop upgrade. No login
//! token, audio data, or key-down state ever travels through the installer.
use crate::{Place, Room, ServerAddress, chat};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReturnCall {
    host: String,
    account: i64,
    build: u32,
    created: u64,
    destination: chat::Destination,
    pub muted: bool,
    pub deaf: bool,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl ReturnCall {
    pub fn capture(
        room: &Room,
        host: &str,
        account: i64,
        build: u32,
        muted: bool,
        deaf: bool,
    ) -> Option<Self> {
        let instance = room
            .navigation
            .iter()
            .find(|p| p.id == Some(room.current))?
            .instance
            .clone();
        let destination = chat::Destination {
            channel: room.current,
            instance,
            topic: None,
        };
        let host = ServerAddress::new(host).ok()?.host().to_owned();
        (destination.valid() && account > 0).then(|| Self {
            host,
            account,
            build,
            created: now(),
            destination,
            muted,
            deaf,
        })
    }
    fn valid(&self, build: u32, time: u64) -> bool {
        self.build == build
            && self.destination.valid()
            && self.destination.topic.is_none()
            && self.account > 0
            && time.checked_sub(self.created).is_some_and(|age| age <= 900)
    }
    pub fn matches_user(&self, host: &str, account: i64) -> bool {
        self.account == account && ServerAddress::new(host).is_ok_and(|s| s.host() == self.host)
    }
    /// Never follow a reused numeric channel id, a permission change or a
    /// handoff to a different device. Opening the app normally cannot rejoin.
    pub fn target(&self, places: &[Place]) -> Option<u32> {
        if !self.valid(self.build, now())
            || places
                .iter()
                .any(|p| p.preview.members.iter().any(|m| m.id == self.account))
        {
            return None;
        }
        places
            .iter()
            .find(|p| {
                p.id == Some(self.destination.channel)
                    && p.instance == self.destination.instance
                    && p.preview.can_join
                    && matches!(p.mode, chat::Mode::Mixed | chat::Mode::VoiceOnly)
            })
            .and_then(|p| p.id)
    }
    pub fn arrived(&self, room: &Room) -> bool {
        room.current == self.destination.channel
            && room.navigation.iter().any(|lane| {
                lane.id == Some(room.current) && lane.instance == self.destination.instance
            })
    }
    pub fn fresh_for_mic(&self) -> bool {
        !self.muted
            && now()
                .checked_sub(self.created)
                .is_some_and(|age| age <= 300)
    }
}

#[cfg(any(windows, target_os = "macos"))]
impl ReturnCall {
    fn entry() -> keyring::Result<keyring::Entry> {
        keyring::Entry::new("top.trih.rble.update", "return-call")
    }
    pub fn save(&self) -> bool {
        let Ok(data) = serde_json::to_string(self) else {
            return false;
        };
        Self::entry().and_then(|e| e.set_password(&data)).is_ok()
    }
    pub fn clear() {
        if let Ok(e) = Self::entry() {
            let _ = e.delete_credential();
        }
    }
    pub fn consume(build: u32) -> Option<Self> {
        let entry = Self::entry().ok()?;
        let data = entry.get_password().ok()?;
        entry.delete_credential().ok()?;
        let call: Self = serde_json::from_str(&data).ok()?;
        call.valid(build, now()).then_some(call)
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
impl ReturnCall {
    pub fn save(&self) -> bool {
        false
    }
    pub fn clear() {}
    pub fn consume(_: u32) -> Option<Self> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn return_is_bound_to_account_origin_instance_build_and_time() {
        let mut call = ReturnCall {
            host: "example.org".into(),
            account: 30,
            build: 8,
            created: now(),
            destination: chat::Destination {
                channel: 3,
                instance: "a".repeat(32),
                topic: None,
            },
            muted: true,
            deaf: false,
        };
        let mut places: Vec<Place> = vec![Place {
            id: Some(3),
            instance: call.destination.instance.clone(),
            name: "Voice".into(),
            avatar: String::new(),
            icon_upload_id: None,
            mode: chat::Mode::Mixed,
            preview: chat::Preview {
                can_join: true,
                ..Default::default()
            },
        }];
        assert_eq!(call.target(&places), Some(3));
        assert!(call.matches_user("example.org", 30));
        assert!(!call.matches_user("other.example.org", 30));
        assert!(!call.matches_user("example.org", 31));
        assert!(!call.valid(7, call.created));
        assert!(!call.valid(8, call.created + 901));
        assert!(!call.valid(8, call.created - 1));
        assert!(!call.fresh_for_mic());
        call.muted = false;
        assert!(call.fresh_for_mic());
        places[0].preview.can_join = false;
        assert_eq!(call.target(&places), None);
        places[0].preview.can_join = true;
        places[0].preview.members.push(chat::Occupant {
            id: 30,
            portrait: None,
            managed_mute: None,
            away: false,
            nickname: "Member".into(),
            platform: Some("ios".into()),
            quality: None,
        });
        assert_eq!(call.target(&places), None);
        places[0].preview.members.clear();
        places[0].instance = "b".repeat(32);
        assert_eq!(call.target(&places), None);
    }
}
