//! One list per cosmetic. Group-only operators never need a user directory.
use super::{id, number, text};
use crate::{ListRow, State};
use rble_desktop::{Distribution, Operation};
use serde_json::Value;
use slint::{ModelRc, VecModel};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) fn expiry(value: &str) -> Result<(Option<i64>, String), &'static str> {
    if value.trim().is_empty() {
        return Ok((None, "长期".into()));
    }
    let days = number(value)
        .filter(|d| *d <= 36500)
        .ok_or("请填写 1 至 36500 天，或留空。")?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "请检查系统时间。")?;
    Ok((
        Some((now.as_secs() + days * 86400) as i64),
        format!("{days} 天"),
    ))
}

pub(super) struct Groups {
    cosmetic: u64,
    name: String,
    active: bool,
    roles: Vec<Group>,
}

struct Group {
    id: u64,
    label: String,
    bound: Option<(u64, Option<i64>)>,
}

impl Groups {
    pub fn new(item: &Value) -> Self {
        Self {
            cosmetic: id(item),
            name: text(item, "name").into(),
            active: item["active"] == true,
            roles: vec![],
        }
    }
    pub fn open(&mut self, ui: &State<'_>) {
        self.roles.clear();
        ui.set_catalog_group_name(self.name.clone().into());
        ui.set_catalog_group_active(self.active);
        ui.set_catalog_groups(ModelRc::default());
    }
    fn parse(&mut self, data: &Value) {
        let bindings = data["grants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["cosmetic_id"].as_u64() == Some(self.cosmetic) && id(v) > 0)
            .filter_map(|v| Some((v["role_id"].as_u64()?, (id(v), v["expires_at"].as_i64()))))
            .collect::<HashMap<_, _>>();
        self.roles = data["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| id(r) > 0)
            .map(|r| {
                let code = id(r);
                let name = if code == 1 {
                    "默认成员"
                } else {
                    text(r, "name")
                };
                Group {
                    id: code,
                    label: format!("{name} · {} 人", r["members"].as_u64().unwrap_or(0)),
                    bound: bindings.get(&code).copied(),
                }
            })
            .collect();
    }
    pub fn render(&mut self, ui: &State<'_>, data: &Value) {
        self.parse(data);
        ui.set_catalog_groups(ModelRc::new(VecModel::from(
            self.roles
                .iter()
                .map(|r| ListRow {
                    key: r.id.to_string().into(),
                    title: r.label.as_str().into(),
                    active: r.bound.is_some(),
                    subtitle: match r.bound {
                        None => "未绑定".into(),
                        Some((_, None)) => "长期绑定".into(),
                        Some((_, Some(t))) => {
                            format!("已绑定 · {} 到期", crate::view::stamp(t)).into()
                        }
                    },
                    ..Default::default()
                })
                .collect::<Vec<_>>(),
        )));
    }
    pub fn review(
        &self,
        op: &str,
        key: &str,
        days: &str,
    ) -> Result<(Operation, String), &'static str> {
        let role = self
            .roles
            .iter()
            .find(|r| Some(r.id) == number(key))
            .ok_or("请重新选择用户组。")?;
        let target = format!("「{}」与「{}」", self.name, role.label);
        if op == "unbind" {
            let (id, _) = role.bound.ok_or("该用户组未绑定此装扮。")?;
            return Ok((
                Operation::Unbind { id },
                format!("解除{target}的绑定？仅收回该组提供的授权，个人发放不受影响。"),
            ));
        }
        if !self.active {
            return Err("只能发放已上架装扮。");
        }
        let (expires_at, note) = expiry(days)?;
        let (mode, prompt) = match op {
            "bind" if role.bound.is_none() => (
                Distribution::Bind,
                format!("绑定{target}（{note}）？新成员自动获得，离组后收回组内授权。"),
            ),
            "individual" => (
                Distribution::Individual,
                format!(
                    "向「{}」的现有成员逐人发放「{}」（{note}）？离组后仍保留，新成员不会补发。",
                    role.label, self.name
                ),
            ),
            _ => return Err("请刷新绑定状态。"),
        };
        Ok((
            Operation::Distribute {
                role_id: role.id,
                cosmetic_id: self.cosmetic,
                mode,
                expires_at,
            },
            prompt,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_review_listed_groups_and_the_selected_cosmetic() {
        let mut group = Groups::new(&json!({"id":7,"active":true,"name":"星火"}));
        group.parse(&json!({"roles":[{"id":1,"name":"Member","members":5},{"id":3,"name":"玩家","members":2}],
            "grants":[{"id":23,"role_id":1,"cosmetic_id":4},{"id":24,"role_id":3,"cosmetic_id":7}]}));
        assert!(group.review("bind", "4", "").is_err());
        assert!(group.review("bind", "1", "0").is_err());
        assert!(group.review("unbind", "1", "").is_err());
        assert!(matches!(
            group.review("unbind", "3", ""),
            Ok((Operation::Unbind { id: 24 }, _))
        ));
        assert!(matches!(
            group.review("bind", "1", ""),
            Ok((
                Operation::Distribute {
                    role_id: 1,
                    cosmetic_id: 7,
                    mode: Distribution::Bind,
                    expires_at: None
                },
                _
            ))
        ));
        assert!(matches!(
            group.review("individual", "3", "7"),
            Ok((
                Operation::Distribute {
                    mode: Distribution::Individual,
                    expires_at: Some(_),
                    ..
                },
                _
            ))
        ));
    }
}
