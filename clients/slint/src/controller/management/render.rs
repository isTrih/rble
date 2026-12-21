use super::*;

fn meta(v: &Value) -> String {
    serde_json::to_string_pretty(&v["metadata"])
        .ok()
        .filter(|_| v["metadata"].is_object())
        .unwrap_or_else(|| "{}".into())
}
fn line(label: &str, value: impl ToString) -> ListRow {
    ListRow {
        title: label.into(),
        subtitle: value.to_string().into(),
        ..Default::default()
    }
}
pub(super) fn role_name(role: &Value) -> &str {
    if id(role) == 1 {
        "默认成员"
    } else {
        text(role, "name")
    }
}
pub(super) fn invite_status(v: &Value) -> &'static str {
    if v["revoked"] == true {
        "已撤销"
    } else if number(v, "used") >= number(v, "maxUses") {
        "已用完"
    } else if v["expiresAt"]
        .as_i64()
        .is_some_and(|t| t <= time::OffsetDateTime::now_utc().unix_timestamp())
    {
        "已过期"
    } else {
        "可用"
    }
}
fn status(v: &Value) -> &'static str {
    if v["disabled"] == true {
        "已停用"
    } else if v["voice_online"] == true {
        "语音中"
    } else if v["ws_online"] == true {
        "在线"
    } else {
        "离线"
    }
}
fn media_kind(v: &Value) -> &'static str {
    match text(v, "purpose") {
        "avatar" => "头像",
        "video" => "视频",
        "image" => "图片",
        "cosmetic" => "装扮",
        "file" => "频道文件",
        "release" => "版本包",
        _ => "素材",
    }
}
fn media_state(v: &Value) -> &'static str {
    match text(v, "state") {
        "confirmed" => "已确认",
        "removed" => "已移除",
        "expired" => "已过期",
        "pending" => "待上传",
        "publishing" => "确认中",
        _ => "待清理",
    }
}
fn rule_name(v: &Value) -> String {
    let scope = match text(v, "scope") {
        "server" => "服务器",
        "channel" => "频道",
        "group" => "分组",
        _ => "资源",
    };
    format!("{scope} #{}", number(v, "resource"))
}
pub(super) fn rule_subject(v: &Value) -> String {
    match (text(v, "subject"), number(v, "subject_id")) {
        ("role", 1) => "默认成员".to_owned(),
        ("role", 2) => "Owner".to_owned(),
        ("role", id) => format!("角色 #{id}"),
        (_, id) => format!("成员 #{id}"),
    }
}

impl Access {
    pub(super) fn row(&self, page: i32, v: &Value) -> ListRow {
        let key = id(v);
        let mut record = match page {
            USERS => line(
                text(v, "nickname"),
                format!("@{}   ·   {}", text(v, "username"), status(v)),
            ),
            ROLES => line(
                role_name(v),
                format!("#{key}    优先级 {}", number(v, "priority")),
            ),
            RULES => line(&rule_subject(v), rule_name(v)),
            INVITES => line(
                if text(v, "label").is_empty() {
                    "邀请码"
                } else {
                    text(v, "label")
                },
                format!(
                    "#{key}   ·   {} / {}   ·   {}",
                    number(v, "used"),
                    number(v, "maxUses"),
                    invite_status(v)
                ),
            ),
            MEDIA => line(
                &format!("{} #{key}    ·   {}", media_kind(v), media_state(v)),
                format!(
                    "{}   ·   成员 {}",
                    crate::controller::library::size(number(v, "bytes")),
                    number(v, "owner")
                ),
            ),
            AUDIT => line(text(v, "action"), stamp(v, "at")),
            _ => ListRow::default(),
        };
        record.key = key.to_string().into();
        record.badge = match page {
            USERS => v["can_assign_roles"] != true || key == self.account as u64,
            ROLES => !self.edits_role(v),
            RULES => !self.overrides(
                i32::from(text(v, "subject") == "user"),
                number(v, "subject_id"),
                number(v, "allow") | number(v, "deny"),
            ),
            _ => false,
        };
        if page == USERS {
            record.initial = rble_desktop::emoji::initial(text(v, "nickname")).into();
            record.portrait =
                view::portrait(serde_json::from_value(v["portrait"].clone()).ok().as_ref());
        }
        record.active = page == USERS
            && (v["voice_online"] == true || v["ws_online"] == true)
            && v["disabled"] != true;
        record
    }
}

pub(super) fn render_status(form: &Console<'_>, v: &Value) {
    form.set_rows(model(vec![
        line("有效账号", number(v, "members")),
        line("消息在线", number(v, "messaging_members")),
        line(
            "语音在线",
            if v["voice_online"] == true {
                number(v, "voice_members").to_string()
            } else {
                "—".into()
            },
        ),
    ]));
    let uptime = number(v, "uptime_seconds");
    form.set_summary(format!("最近采样   {}", stamp(v, "observed_at")).into());
    form.set_details(model(vec![
        line(
            "语音服务",
            if v["voice_online"] == true {
                "在线"
            } else {
                "未收到近期心跳"
            },
        ),
        line("语音频道", number(v, "voice_channels")),
        line("文字论坛", number(v, "forums")),
        line("待处理任务", number(v, "pending_jobs")),
        line("账号服务", text(v, "version")),
        line(
            "已运行",
            format!(
                "{} 天 {} 小时 {} 分钟",
                uptime / 86400,
                uptime / 3600 % 24,
                uptime / 60 % 60
            ),
        ),
        line(
            "媒体存储",
            if v["media_configured"] == true {
                "已配置"
            } else {
                "未配置"
            },
        ),
        line("归属地版本", text(v, "region_version")),
        line("数据库版本", number(v, "schema")),
    ]));
}

pub(super) fn render_quota(form: &Console<'_>, v: &Value) {
    use crate::controller::library::size;
    let used = size(number(v, "used_bytes"));
    let capacity = v["total_quota_bytes"]
        .as_u64()
        .map(size)
        .unwrap_or_else(|| "未设置总配额".into());
    let user = match v["user_quota_bytes"].as_u64() {
        None => "未启用直传".into(),
        Some(0) => "无个人配额".into(),
        Some(n) => format!("每人 {}", size(n)),
    };
    form.set_summary(
        format!(
            "已用 {used} / {capacity}    ·    预留 {}    ·    {user}    ·    待清理 {}",
            size(number(v, "reserved_bytes")),
            number(v, "awaiting_cleanup")
        )
        .into(),
    );
}

impl Manager {
    pub(super) fn render_permissions(&self, page: i32, form: &Console<'_>) {
        let rule = page == RULES;
        if rule {
            let old = self
                .page
                .selected
                .as_ref()
                .map_or(0, |v| number(v, "allow") | number(v, "deny"));
            form.set_editable(self.access.overrides(
                form.get_subject(),
                form.get_target().parse().unwrap_or(0),
                old,
            ));
        }
        form.set_permissions(model(
            BITS.iter()
                .enumerate()
                .filter_map(|(index, &name)| {
                    let index = index as u32;
                    if rule && !SCOPED.contains(&index) {
                        return None;
                    }
                    let flag = 1u64 << index;
                    Some(PermissionRow {
                        bit: index.to_string().into(),
                        name: name.into(),
                        mode: if self.page.deny & flag != 0 {
                            2
                        } else {
                            i32::from(self.page.allow & flag != 0)
                        },
                        editable: form.get_editable() && index != 18 && self.access.has(index),
                    })
                })
                .collect(),
        ));
    }

    pub(super) fn select(&mut self, ui: &State<'_>, form: &Console<'_>, key: &str) {
        let page = ui.get_panel();
        if key.is_empty() && !matches!(page, ROLES | RULES | INVITES) {
            return;
        }
        let target = if key.is_empty() {
            None
        } else {
            let Ok(chosen) = key.parse::<u64>() else {
                return;
            };
            let Some(item) = self.page.items.iter().find(|v| id(v) == chosen) else {
                return;
            };
            Some(item.clone())
        };
        self.clear_details(ui, form);
        let creating = target.is_none();
        form.set_creating(creating);
        self.page.selected = target;
        let v = self.page.selected.as_ref().unwrap_or(&Value::Null);
        let selected = id(v);
        if !creating {
            let row = self.access.row(page, v);
            form.set_selected(row.key);
            form.set_title(row.title);
            form.set_subtitle(row.subtitle);
        }
        match page {
            USERS => {
                let me = self.access.account as u64 == selected;
                form.set_is_me(me);
                form.set_disabled(v["disabled"] == true);
                form.set_editable(self.access.has(2) && !me);
                let mut details = vec![line("成员 ID", selected)];
                if self.access.has(1) {
                    form.set_subtitle(
                        format!("@{}    ·    {}", text(v, "username"), status(v)).into(),
                    );
                    details.extend([
                        line(
                            "等级与经验",
                            format!("Lv.{}   ·   {} XP", number(v, "level"), number(v, "xp")),
                        ),
                        line("最近登录", stamp(v, "lastLoginAt")),
                    ]);
                    if !text(v, "bio").is_empty() {
                        details.push(line("简介", text(v, "bio")));
                    }
                    for device in rows(v, "devices") {
                        details.push(line(
                            text(device, "platform"),
                            format!(
                                "{}   ·   图标库 {}",
                                text(device, "app_version"),
                                number(device, "icon_pack_version")
                            ),
                        ));
                    }
                    form.set_level(number(v, "level").to_string().into());
                    form.set_xp(number(v, "xp").to_string().into());
                    form.set_metadata(meta(v).into());
                } else {
                    form.set_title(format!("成员 #{selected}").into());
                    form.set_subtitle("按 ID 管理".into());
                }
                form.set_details(model(details));
            }
            ROLES => {
                form.set_editable(self.access.has(4) && (creating || self.access.edits_role(v)));
                if creating {
                    form.set_title("创建角色".into());
                }
                form.set_label(text(v, "name").into());
                form.set_level(if creating {
                    "10".into()
                } else {
                    number(v, "priority").to_string().into()
                });
                form.set_metadata(meta(v).into());
                self.page.allow = number(v, "permissions");
                self.render_permissions(page, form);
            }
            RULES => {
                if creating {
                    form.set_title("新建覆写".into());
                }
                form.set_subject(i32::from(text(v, "subject") == "user"));
                form.set_scope(
                    SCOPES
                        .iter()
                        .position(|s| *s == text(v, "scope"))
                        .unwrap_or(0) as i32,
                );
                form.set_resource(number(v, "resource").to_string().into());
                if !creating {
                    form.set_target(number(v, "subject_id").to_string().into());
                } else if self.access.owner() {
                    form.set_target("1".into());
                }
                self.page.allow = number(v, "allow");
                self.page.deny = number(v, "deny");
                self.render_permissions(page, form);
            }
            INVITES => {
                form.set_editable(creating || invite_status(v) == "可用");
                if creating {
                    form.set_title("生成邀请码".into());
                    form.set_level("1".into());
                    form.set_xp("24".into());
                } else {
                    form.set_details(model(vec![
                        line("状态", invite_status(v)),
                        line(
                            "使用次数",
                            format!("{} / {}", number(v, "used"), number(v, "maxUses")),
                        ),
                        line("创建时间", stamp(v, "createdAt")),
                        line("有效期至", stamp(v, "expiresAt")),
                    ]));
                }
            }
            MEDIA => {
                form.set_editable(v["state"] == "confirmed");
                form.set_details(model(vec![
                    line("记录 ID", selected),
                    line("上传成员", number(v, "owner")),
                    line("大小", crate::controller::library::size(number(v, "bytes"))),
                    line("创建时间", stamp(v, "created_at")),
                    line("确认时间", stamp(v, "confirmed_at")),
                    line(
                        "待清理",
                        if v["cleanup_pending"] == true {
                            "是"
                        } else {
                            "否"
                        },
                    ),
                ]));
            }
            AUDIT => {
                form.set_details(model(vec![
                    line("记录 ID", selected),
                    line(
                        "操作人",
                        v["actor"]
                            .as_u64()
                            .map_or_else(|| "系统".into(), |n| n.to_string()),
                    ),
                    line(
                        "操作对象",
                        v["target"]
                            .as_u64()
                            .map_or_else(|| "—".into(), |n| n.to_string()),
                    ),
                    line("结果", text(v, "result")),
                    line("请求 ID", text(v, "request_id")),
                ]));
            }
            _ => {}
        }
    }
    pub(super) fn assignments(&mut self, form: &Console<'_>, v: &Value) {
        let Some(user) = &self.page.selected else {
            return;
        };
        self.page.roles = rows(v, "roles").cloned().collect();
        form.set_assignments(model(
            self.page
                .roles
                .iter()
                .map(|r| {
                    let active =
                        id(r) == 1 || rows(user, "roles").any(|item| item.as_u64() == Some(id(r)));
                    ListRow {
                        key: id(r).to_string().into(),
                        title: role_name(r).into(),
                        subtitle: if active { "已分配" } else { "只读" }.into(),
                        badge: !self.access.assigns(r),
                        active,
                        ..Default::default()
                    }
                })
                .collect(),
        ));
        form.set_showing_roles(true);
    }
}
