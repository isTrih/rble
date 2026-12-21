use super::render::rule_subject;
use super::*;

type Review = (Operation, String, &'static str);

fn metadata(s: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(s).ok()?;
    (value.is_object() && value.to_string().len() <= 4096).then_some(value)
}

impl Manager {
    pub(super) fn operation(
        &self,
        page: i32,
        form: &Console<'_>,
        op: &str,
        key: &str,
    ) -> Result<Review, &'static str> {
        const DENIED: &str = "没有执行此操作的权限。";
        if !self.access.can_open(page) {
            return Err(DENIED);
        }
        let v = self.page.selected.as_ref().unwrap_or(&Value::Null);
        let target = id(v);
        let creating = form.get_creating() && self.page.selected.is_none();
        if !creating && target == 0 {
            return Err("请先选择记录。");
        }
        let label = form.get_label().trim().to_owned();
        let level = form.get_level().trim().parse::<u32>().ok();
        let xp = form.get_xp().trim().parse::<u64>().ok();
        let editable = target > 0 && target != self.access.account as u64;
        match (page, op) {
            (ROLES, "remove")
                if target > 2 && self.access.edits_role(v) && !creating && !form.get_dirty() =>
            {
                Ok((
                    Operation::DeleteRole { id: target },
                    format!(
                        "删除用户组「{}」？涉及 {} 位成员",
                        role_name(v),
                        number(v, "member_count")
                    ),
                    "同时移除该组的权限覆写和装扮绑定。受影响成员需要重新登录，个人授权保留。",
                ))
            }
            (ROLES, "save") if creating || self.access.edits_role(v) => {
                let member = target == 1;
                if label.is_empty()
                    || label.chars().count() > 48
                    || label.chars().any(char::is_control)
                {
                    return Err("角色名称应为 1 至 48 个字符。");
                }
                let priority = level
                    .filter(|n| {
                        if member {
                            *n == 0
                        } else {
                            (1..=999999).contains(n)
                        }
                    })
                    .ok_or("自定义角色优先级为 1 至 999999。")?;
                let permissions = self.page.allow;
                if permissions & !self.access.mask != 0 || permissions & (1 << 18) != 0 {
                    return Err(DENIED);
                }
                let meta = metadata(&form.get_metadata())
                    .ok_or("扩展资料须为不超过 4096 字节的 JSON 对象。")?;
                if member && (label != "Member" || meta != v["metadata"]) {
                    return Err(DENIED);
                }
                let body = json!({"name":label,"priority":priority,"metadata":meta,"permissions":permissions.to_string()});
                let action = Operation::Role {
                    id: (!creating).then_some(target),
                    body,
                };
                if member {
                    Ok((
                        action,
                        "应用默认成员权限？".into(),
                        "所有现有成员和新成员都会受影响。已有频道和个人的权限覆写仍然有效。",
                    ))
                } else {
                    Ok((
                        action,
                        format!("保存角色「{label}」？"),
                        "该角色的权限将应用于所有持有者。",
                    ))
                }
            }
            (RULES, "save" | "remove") => {
                let scope = SCOPES
                    .get(form.get_scope() as usize)
                    .ok_or("请选择范围。")?;
                let subject = SUBJECTS
                    .get(form.get_subject() as usize)
                    .ok_or("请选择对象类型。")?;
                let resource = form
                    .get_resource()
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .filter(|n| *n >= 0)
                    .ok_or("请输入有效的资源 ID。")?;
                let subject_id = positive(&form.get_target()).ok_or("请输入有效的对象 ID。")?;
                if !self.access.overrides(
                    form.get_subject(),
                    subject_id,
                    number(v, "allow") | number(v, "deny"),
                ) {
                    return Err(DENIED);
                }
                if !creating
                    && (text(v, "scope") != *scope
                        || text(v, "subject") != *subject
                        || number(v, "subject_id") != subject_id
                        || number(v, "resource") != resource as u64)
                {
                    return Err("规则对象已变化，请重新选择。");
                }
                let remove = op == "remove";
                let (allow, deny) = if remove {
                    (0, 0)
                } else {
                    (self.page.allow, self.page.deny)
                };
                let valid = SCOPED.iter().fold(0u64, |bits, index| bits | (1 << index));
                if (allow | deny) & !(valid & self.access.mask) != 0 || allow & deny != 0 {
                    return Err(DENIED);
                }
                if (remove && creating) || (!remove && allow | deny == 0) {
                    return Err("请选择允许或拒绝的权限，或移除整条覆写。");
                }
                let body = json!({"scope":scope,"resource":resource,"subject":subject,"subject_id":subject_id,"allow":allow.to_string(),"deny":deny.to_string()});
                let title = format!(
                    "{}「{}」的权限覆写？",
                    if remove { "移除" } else { "保存" },
                    rule_subject(&body)
                );
                Ok((
                    Operation::Override { body },
                    title,
                    if remove {
                        "移除后恢复继承。"
                    } else {
                        "仅在选定的范围内生效。"
                    },
                ))
            }
            (INVITES, "save") if creating => {
                let max_uses = level
                    .filter(|n| (1..=1000).contains(n))
                    .ok_or("使用次数为 1 至 1000。")?;
                let hours = xp
                    .filter(|n| (1..=8760).contains(n))
                    .ok_or("有效期为 1 至 8760 小时。")? as u32;
                Ok((
                    Operation::Invite {
                        label,
                        max_uses,
                        hours,
                    },
                    format!("生成可用 {max_uses} 次的邀请？"),
                    "生成后请立即复制，系统不会再次提供原文。",
                ))
            }
            (INVITES, "remove") if !creating && invite_status(v) == "可用" => Ok((
                Operation::RevokeInvite { id: target },
                format!("撤销邀请 #{target}？"),
                "此邀请将永久失效。",
            )),
            (MEDIA, "remove") if v["state"] == "confirmed" => Ok((
                Operation::RemoveMedia { id: target },
                format!("移除媒体 #{target}？"),
                "相关消息、装扮和资源引用可能同时失效。该操作无法撤销。",
            )),
            (USERS, "assign" | "unassign")
                if editable && form.get_showing_roles() && self.access.has(4) =>
            {
                let role = positive(key).ok_or(DENIED)?;
                let item = self
                    .page
                    .roles
                    .iter()
                    .find(|r| id(r) == role)
                    .filter(|r| self.access.assigns(r))
                    .ok_or(DENIED)?;
                let grant = op == "assign";
                if self.access.has(1) && rows(v, "roles").any(|r| r.as_u64() == Some(role)) == grant
                {
                    return Err("成员角色已变化，请刷新。");
                }
                Ok((
                    Operation::Assign {
                        user: target,
                        role,
                        grant,
                    },
                    if grant {
                        format!("将「{}」授予成员 #{target}？", role_name(item))
                    } else {
                        format!("移除成员 #{target} 的「{}」角色？", role_name(item))
                    },
                    "变更角色后，该成员需要重新登录。",
                ))
            }
            (USERS, "save") if editable && self.access.has(2) => {
                let mut body = json!({});
                if !form.get_level().is_empty() {
                    body["level"] = json!(
                        level
                            .filter(|n| *n <= 1_000_000)
                            .ok_or("等级范围为 0 至 1000000。")?
                    );
                }
                if !form.get_xp().is_empty() {
                    body["xp"] = json!(
                        xp.filter(|n| *n <= 9_007_199_254_740_991)
                            .ok_or("请输入有效的经验值。")?
                    );
                }
                if !form.get_metadata().is_empty() {
                    body["metadata"] =
                        metadata(&form.get_metadata()).ok_or("请输入有效的扩展资料 JSON 对象。")?;
                }
                if body == json!({}) {
                    return Err("请填写要修改的资料。");
                }
                Ok((
                    Operation::Level { id: target, body },
                    format!("保存成员 #{target} 的资料？"),
                    "等级、经验与扩展资料可能影响已有规则。",
                ))
            }
            (USERS, "voice-mute")
                if editable && self.access.has(2) && v["can_voice_mute"] == true =>
            {
                let muted = v["voice_muted"] != true;
                let label = if muted {
                    "全服禁麦"
                } else {
                    "解除禁麦"
                };
                Ok((
                    Operation::VoiceMute { id: target, muted },
                    format!("{label} · 成员 #{target}？"),
                    "对该成员所有设备生效，保留通话和收听。解除限制不会打开成员主动关闭的麦克风。",
                ))
            }
            (USERS, "disable" | "enable" | "signout" | "reset")
                if editable && self.access.has(2) =>
            {
                let (action, label) = match op {
                    "disable" => (AccountAction::Disable, "禁用"),
                    "enable" => (AccountAction::Enable, "启用"),
                    "signout" => (AccountAction::Signout, "强制下线"),
                    _ => (AccountAction::Reset, "重置密码"),
                };
                let note = match op {
                    "reset" => {
                        "旧密码和所有会话将立即失效。请核实身份，将 15 分钟内有效的一次性重置码私下交给本人。"
                    }
                    "enable" => "该成员将可以再次登录。",
                    _ => "该成员的现有会话将失效。",
                };
                let name = text(v, "username");
                let who = if name.is_empty() {
                    format!("成员 #{target}")
                } else {
                    format!("@{name} · #{target}")
                };
                Ok((
                    Operation::Account { id: target, action },
                    format!("{label} · {who}？"),
                    note,
                ))
            }
            _ => Err(DENIED),
        }
    }
}
