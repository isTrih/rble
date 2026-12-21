//! Selection survives paging and searching. Authority and call visits are
//! always checked again by the server before applying a reviewed operation.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Batch {
    pub users: BTreeMap<u64, String>,
    changes: BTreeMap<u64, bool>,
}

impl Batch {
    pub fn toggle(&mut self, user: &Value) -> Result<(), &'static str> {
        let key = id(user);
        if key == 0 || user["can_assign_roles"] != true {
            return Err("不能修改该成员的用户组。");
        }
        if self.users.remove(&key).is_none() {
            if self.users.len() >= 100 {
                return Err("一次最多选择 100 人。");
            }
            self.users
                .insert(key, format!("{} · #{key}", text(user, "nickname")));
        }
        Ok(())
    }
    pub fn members(&self, form: &Console<'_>) {
        form.set_marked(model(
            self.users.keys().map(|v| v.to_string().into()).collect(),
        ));
        form.set_recipients(model(
            self.users.values().map(|v| v.as_str().into()).collect(),
        ));
    }
    pub fn begin(&mut self, form: &Console<'_>, roles: &[Value]) {
        self.changes.clear();
        form.set_batch(true);
        self.render(form, roles);
    }
    fn render(&self, form: &Console<'_>, roles: &[Value]) {
        form.set_assignments(model(
            roles
                .iter()
                .map(|r| {
                    let mode = self.changes.get(&id(r));
                    ListRow {
                        key: id(r).to_string().into(),
                        title: role_name(r).into(),
                        active: mode == Some(&true),
                        badge: mode == Some(&false),
                        ..Default::default()
                    }
                })
                .collect(),
        ));
        form.set_dirty(!self.changes.is_empty());
    }
    pub fn change(
        &mut self,
        form: &Console<'_>,
        roles: &[Value],
        op: &str,
        key: &str,
    ) -> Result<(), &'static str> {
        let code = positive(key)
            .filter(|k| *k > 2 && roles.iter().any(|r| id(r) == *k))
            .ok_or("请重新选择自建用户组。")?;
        if op == "keep" {
            self.changes.remove(&code);
        } else {
            if !self.changes.contains_key(&code) && self.changes.len() >= 16 {
                return Err("一次最多调整 16 个用户组。");
            }
            self.changes.insert(code, op == "join");
        }
        self.render(form, roles);
        Ok(())
    }
    pub fn review(
        &self,
        roles: &[Value],
        access: &Access,
    ) -> Result<(Operation, String), &'static str> {
        if !access.has(4)
            || !(1..=100).contains(&self.users.len())
            || self.users.contains_key(&(access.account as u64))
            || !(1..=16).contains(&self.changes.len())
        {
            return Err("请先选择成员和用户组。");
        }
        let mut add = vec![];
        let mut remove = vec![];
        for (&code, &join) in &self.changes {
            if code <= 2 || !roles.iter().any(|r| id(r) == code && access.edits_role(r)) {
                return Err("用户组权限已变更，请刷新。");
            }
            if join {
                add.push(code)
            } else {
                remove.push(code)
            }
        }
        let summary = format!(
            "为 {} 位成员加入 {} 个组、移出 {} 个组？",
            self.users.len(),
            add.len(),
            remove.len()
        );
        Ok((
            Operation::BatchRoles {
                users: self.users.keys().copied().collect(),
                add,
                remove,
            },
            summary,
        ))
    }
}

pub(super) fn movable(v: &Value, actor: &Access) -> bool {
    actor.has(2)
        && id(v) > 0
        && id(v) != actor.account as u64
        && v["can_voice_mute"] == true
        && v["voice_online"] == true
}

pub(super) fn destination(
    target: u64,
    data: &Value,
    key: &str,
) -> Result<(Operation, String), &'static str> {
    let visit = text(data, "visit");
    let dest = rows(data, "destinations")
        .find(|r| text(r, "instance") == key && !key.is_empty())
        .filter(|_| !visit.is_empty() && key != text(data, "source"))
        .ok_or("通话可能已变，请重新选择目标频道。")?;
    Ok((
        Operation::VoiceMove {
            id: target,
            visit: visit.into(),
            instance: key.into(),
        },
        format!(
            "从「{}」移动到「{}」",
            text(data, "name"),
            text(dest, "name")
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn batch_only_changes_explicit_custom_roles_for_selected_members() {
        let access = Access {
            account: 9,
            mask: 0xffffff,
            roles: vec![2],
        };
        let roles = [
            json!({"id":3,"protected":false,"can_edit_permissions":true}),
            json!({"id":5,"protected":false,"can_edit_permissions":true}),
        ];
        let mut batch = Batch::default();
        assert!(batch.toggle(&json!({"id":7})).is_err());
        for n in [8, 15, 12, 12] {
            batch
                .toggle(&json!({"id":n,"can_assign_roles":true}))
                .unwrap();
        }
        batch.changes.extend([(3, true), (5, false)]);
        let (Operation::BatchRoles { users, add, remove }, _) =
            batch.review(&roles, &access).unwrap()
        else {
            panic!()
        };
        assert_eq!((users, add, remove), (vec![8, 15], vec![3], vec![5]));
        batch.changes.insert(1, true);
        assert!(batch.review(&roles, &access).is_err());
    }
    #[test]
    fn voice_request_uses_only_the_current_visit_and_offered_destinations() {
        let data = json!({"visit":"call-a","source":"a","name":"甲","destinations":[{"instance":"b","name":"乙"}]});
        assert!(destination(4, &data, "x").is_err());
        assert!(destination(4, &data, "a").is_err());
        let (
            Operation::VoiceMove {
                id,
                instance,
                visit,
            },
            _,
        ) = destination(4, &data, "b").unwrap()
        else {
            panic!()
        };
        assert_eq!((id, instance.as_str(), visit.as_str()), (4, "b", "call-a"));
    }
}
