//! Project the same server-vetted choices into all native permission editors.
//! This is presentation data only. The server rechecks grants on every use.
use crate::{Error, Result, Session};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginAction {
    Enable,
    Disable,
    Reload,
    Uninstall,
}
impl PluginAction {
    pub(super) fn path(&self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Disable => "disable",
            Self::Reload => "reload",
            Self::Uninstall => "uninstall",
        }
    }
}

/// The UI must show the digest of the same bytes it submits for review.
pub fn plugin_file(bytes: &[u8]) -> Result<(String, String)> {
    if !(8..=1024 * 1024).contains(&bytes.len()) || !bytes.starts_with(b"\0asm\x01\0\0\0") {
        return Err(Error::Protocol);
    }
    Ok((
        format!("{:x}", Sha256::digest(bytes)),
        STANDARD.encode(bytes),
    ))
}

const EVENTS: &[(&str, &str)] = &[
    ("account.registered", "成员注册"),
    ("profile.level_changed", "等级变化"),
    ("cosmetics.granted", "发放装扮"),
    ("cosmetics.revoked", "回收装扮"),
    ("cosmetics.expired", "装扮到期"),
    ("cosmetics.equipped", "更改佩戴"),
    ("voice.joined", "加入语音"),
    ("voice.left", "离开语音"),
    ("voice.channel_changed", "语音频道变化"),
    ("voice.duration_recorded", "频道通话时长"),
    ("message.sent", "发送消息"),
    ("message.replied", "回复消息"),
    ("message.edited", "编辑消息"),
    ("message.withdrawn", "撤回消息"),
    ("message.pinned", "置顶消息"),
    ("message.unpinned", "取消置顶"),
    ("topic.created", "新话题"),
    ("topic.updated", "更新话题"),
    ("file.added", "新增文件"),
    ("file.removed", "移除文件"),
    ("config.changed", "云控变更"),
    ("release.changed", "发布变更"),
];

fn options(raw: &Value, plugins: bool, permissions: u64) -> Result<Value> {
    let channels = raw["channels"]
        .as_array()
        .ok_or(Error::Protocol)?
        .iter()
        .map(|row| {
            let name = row["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("频道");
            json!({"key":row["instance"],"label":format!("{name} · #{}",row["id"])})
        })
        .collect::<Vec<_>>();
    let allowed = raw["events"].as_array().ok_or(Error::Protocol)?;
    let events = EVENTS
        .iter()
        .filter(|(name, _)| allowed.iter().any(|a| a == name))
        .map(|(key, label)| json!({"key":key,"label":label}))
        .collect::<Vec<_>>();
    let has = |bit: u32| permissions & (1u64 << bit) != 0;
    let mut powers = vec![
        ("read_text", "读取消息正文"),
        ("send_messages", "发送消息"),
        ("send_cards", "发送通知卡片"),
    ];
    let mut hooks = Vec::new();
    if plugins {
        powers.push(("key_value", "读写插件存储"));
        if has(2) {
            powers.extend([
                ("profile", "修改等级和经验"),
                ("metadata", "读写专属成员数据"),
            ]);
        }
        if has(4) {
            powers.push(("roles", "授予和回收角色"));
        }
        if has(6) {
            powers.push(("cosmetics", "发放和回收装扮"));
        }
        if has(13) {
            hooks.extend([
                ("check_custom_permission", "检查自定义权限"),
                ("before_message_send", "审核消息"),
            ]);
        }
        if has(14) {
            hooks.push(("resolve_client_config", "调整客户端云控"));
        }
    }
    let rows = |entries: Vec<(&str, &str)>| {
        entries
            .into_iter()
            .map(|(key, label)| json!({"key":key,"label":label}))
            .collect::<Vec<_>>()
    };
    Ok(json!({"channels":channels,"events":events,"capabilities":rows(powers),"hooks":rows(hooks)}))
}

impl Session {
    pub(super) async fn extension_inventory(&self, plugins: bool) -> Result<Value> {
        let path = if plugins {
            "admin/plugins"
        } else {
            "admin/bots"
        };
        let (mut list, catalogue): (Value, Value) = tokio::try_join!(
            self.call(Method::GET, path, None),
            self.call(Method::GET, "admin/extensions", None)
        )?;
        if !list["items"].is_array() {
            return Err(Error::Protocol);
        }
        let permissions = self.user.permissions.parse().map_err(|_| Error::Protocol)?;
        list["options"] = options(&catalogue, plugins, permissions)?;
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_editors_only_offer_supported_capabilities() {
        let raw = json!({"channels":[{"id":1,"instance":"public","name":"Lobby"}],"events":["unknown","message.sent"]});
        let bots = options(&raw, false, u64::MAX).unwrap();
        assert_eq!(bots["events"].as_array().unwrap().len(), 1);
        assert_eq!(bots["hooks"], json!([]));
        assert_eq!(bots["capabilities"].as_array().unwrap().len(), 3);
        let guest = options(&raw, true, 1 << 14).unwrap();
        assert_eq!(guest["hooks"].as_array().unwrap().len(), 1);
        assert_eq!(guest["hooks"][0]["key"], "resolve_client_config");
        assert!(!guest.to_string().contains("roles"));
        assert!(plugin_file(&[0; 8]).is_err());
        let (hash, bytes) = plugin_file(b"\0asm\x01\0\0\0").unwrap();
        assert_eq!(hash.len(), 64);
        assert_eq!(STANDARD.decode(bytes).unwrap(), b"\0asm\x01\0\0\0");
    }
}
