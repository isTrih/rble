use super::*;

impl Controller {
    fn send_admin(&mut self, action: Operation, job: Job) {
        let Some(window) = &self.admin else { return };
        let form = window.global::<Console>();
        if self.manager.pending.is_some() {
            return;
        }
        self.admin_serial = self.admin_serial.wrapping_add(1);
        let request = self.admin_serial;
        if !self.desktop.dispatch(Command::Manage {
            request,
            action: Box::new(action),
        }) {
            return self.admin_error("操作未送出，请稍后重试。");
        }
        self.manager.pending = Some((request, job));
        form.set_busy(true);
        Timer::single_shot(Duration::from_secs(25), move || {
            with_app(|c| {
                if c.manager
                    .pending
                    .as_ref()
                    .is_some_and(|(serial, _)| *serial == request)
                {
                    c.admin_reply(request, None);
                    c.admin_error("响应超时，请刷新确认结果后再试。");
                }
            })
        });
    }
    pub(super) fn load_console(&mut self, append: bool) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        let page = ui.get_panel();
        if !self.manager.access.can_open(page) || form.get_busy() || (append && !form.get_more()) {
            return;
        }
        if page == STATUS {
            return self.send_admin(Operation::Status, Job::List(false));
        }
        let query = if append {
            self.manager.page.query.clone()
        } else {
            form.get_query().trim().to_owned()
        };
        if query.chars().count() > 64 {
            return issue(&ui, "搜索内容不能超过 64 个字。");
        }
        if page == USERS && !self.manager.access.has(1) {
            if query.is_empty() {
                return;
            }
            let Some(member) = positive(&query) else {
                return issue(&ui, "请填写有效的成员 ID。");
            };
            self.manager.page.items =
                vec![json!({"id":member,"nickname":format!("成员 #{member}")})];
            form.set_rows(model(vec![
                self.manager.access.row(USERS, &self.manager.page.items[0]),
            ]));
            self.manager.select(&ui, &form, &member.to_string());
            return;
        }
        if page == MEDIA && !query.is_empty() && positive(&query).is_none() {
            return issue(&ui, "请填写有效的成员 ID。");
        }
        let resource = match page {
            USERS => AdminList::Users,
            ROLES => AdminList::Roles,
            RULES => AdminList::Overrides,
            INVITES => AdminList::Invites,
            MEDIA => AdminList::Media,
            AUDIT => AdminList::Audit,
            _ => return,
        };
        self.manager.page.query = query.clone();
        let cursor = if append {
            self.manager.page.items.last().map_or(0, id)
        } else {
            0
        };
        self.send_admin(
            Operation::List {
                resource,
                cursor,
                q: query,
                user: None,
            },
            Job::List(append),
        );
    }

    pub(super) fn console_reply(&mut self, request: u32, data: Option<Value>) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        let page = ui.get_panel();
        let Some((_, job)) = self.manager.pending.take() else {
            return;
        };
        form.set_busy(false);
        let Some(mut data) = data else { return };
        if !self.manager.access.can_open(page) {
            return;
        }
        match job {
            Job::List(_) if page == STATUS => render_status(&form, &data),
            Job::List(append) => {
                let field = match page {
                    USERS => "users",
                    ROLES => "roles",
                    RULES => "overrides",
                    INVITES => "invites",
                    MEDIA => "items",
                    AUDIT => "audit",
                    _ => return,
                };
                let Some(list) = data[field].as_array() else {
                    return issue(&ui, "列表数据不完整，请刷新。");
                };
                if page == MEDIA {
                    render_quota(&form, &data["totals"]);
                }
                let previous = form.get_selected();
                if !append {
                    self.manager.page.items.clear();
                    self.manager.clear_details(&ui, &form);
                }
                form.set_more(list.len() == 50 && page != ROLES);
                self.manager.page.items.extend(list.iter().cloned());
                form.set_rows(model(
                    self.manager
                        .page
                        .items
                        .iter()
                        .map(|v| self.manager.access.row(page, v))
                        .collect(),
                ));
                if !append {
                    let selected = self
                        .manager
                        .page
                        .items
                        .iter()
                        .find(|v| {
                            if previous.is_empty() {
                                page == ROLES && id(v) == 1
                            } else {
                                previous.parse::<u64>().ok() == Some(id(v))
                            }
                        })
                        .or_else(|| self.manager.page.items.first())
                        .map(id);
                    if let Some(selected) = selected {
                        self.manager.select(&ui, &form, &selected.to_string());
                    }
                }
            }
            Job::Roles => self.manager.assignments(&form, &data),
            Job::Batch => {
                if page != USERS
                    || !self.manager.access.has(4)
                    || self.manager.page.batch.users.is_empty()
                {
                    return;
                }
                let roles = rows(&data, "roles")
                    .filter(|v| id(v) > 2 && self.manager.access.edits_role(v))
                    .cloned()
                    .collect::<Vec<_>>();
                if roles.is_empty() {
                    return issue(&ui, "没有可管理的自建用户组。");
                }
                self.manager.page.batch.begin(&form, &roles);
                self.manager.page.roles = roles;
            }
            Job::Voice(member) => {
                if page != USERS
                    || !self.manager.page.selected.as_ref().is_some_and(|v| {
                        id(v) == member && members::movable(v, &self.manager.access)
                    })
                {
                    return;
                }
                let choices = rows(&data, "destinations")
                    .filter(|v| !text(v, "instance").is_empty())
                    .map(|v| ListRow {
                        key: text(v, "instance").into(),
                        title: text(v, "name").into(),
                        ..Default::default()
                    })
                    .collect::<Vec<_>>();
                if choices.is_empty() || text(&data, "visit").is_empty() {
                    return issue(&ui, "没有可移入的语音频道。");
                }
                form.set_assignments(model(choices));
                form.set_voice_source(text(&data, "name").into());
                form.set_moving(true);
                self.manager.page.voice = data;
            }
            Job::Save => {
                form.set_dirty(false);
                let field = if page == INVITES { "code" } else { "resetCode" };
                if let Some(Value::String(value)) = data.get_mut(field).map(Value::take) {
                    self.manager.secret = Some(Zeroizing::new(value));
                    form.set_secret(
                        if page == INVITES {
                            "邀请码已生成"
                        } else {
                            "密码重置码已生成"
                        }
                        .into(),
                    );
                    form.set_note(
                        format!(
                            "{} 到期。仅可复制一次，60 秒后自动清除。",
                            stamp(&data, "expiresAt")
                        )
                        .into(),
                    );
                    Timer::single_shot(Duration::from_secs(60), move || {
                        with_app(|c| {
                            if c.admin_serial == request && c.manager.secret.is_some() {
                                c.console_action("cancel", "");
                            }
                        })
                    });
                    return;
                }
                ui.set_error(false);
                let mut result = "操作已完成。".to_string();
                if form.get_batch() {
                    self.manager.page.batch = Default::default();
                    self.manager.page.batch.members(&form);
                    form.set_batch(false);
                    result = format!(
                        "已调整 {} 位成员，{} 位无需更改。",
                        number(&data, "affected"),
                        number(&data, "unchanged")
                    );
                } else if form.get_moving() {
                    self.manager.page.voice = Value::Null;
                    form.set_moving(false);
                    result = "已移入所选语音频道。".into();
                }
                ui.set_message(result.into());
                self.load_console(false);
            }
        }
    }

    fn confirm_admin(&mut self, op: &str) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        let secret = self.manager.secret.is_some();
        if secret
            && op == "copy"
            && !self
                .manager
                .secret
                .as_ref()
                .is_some_and(|v| extensions::copy_private(v))
        {
            form.set_note("复制失败，请检查剪贴板权限。".into());
            return;
        }
        let proposal = self.manager.proposal.take();
        self.manager.dismiss(&form);
        if secret {
            ui.set_message(
                if op == "copy" {
                    "已复制，请妥善保存。"
                } else {
                    "已清除。"
                }
                .into(),
            );
            self.load_console(false);
        } else if op == "confirm" {
            match proposal {
                Some(Proposal::Navigate(next)) => self.navigate(next),
                Some(Proposal::Select(key)) => self.manager.select(&ui, &form, &key),
                Some(Proposal::Channel(key)) => self.manage("edit", &key),
                Some(Proposal::Extension(op, key)) => self.extension_action(&op, &key),
                Some(Proposal::Change(action)) => self.send_admin(action, Job::Save),
                None => (),
            }
        }
    }
}

impl Controller {
    pub(super) fn console_action(&mut self, op: &str, key: &str) {
        let Some(window) = self.admin.as_ref().map(ComponentHandle::clone_strong) else {
            return;
        };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        let page = ui.get_panel();
        if !self.manager.access.can_open(page) {
            return;
        }
        if self.manager.secret.is_some() || self.manager.proposal.is_some() {
            if matches!(op, "confirm" | "cancel" | "copy") {
                self.confirm_admin(op);
            }
            return;
        }
        if form.get_busy() {
            return;
        }
        ui.set_message("".into());
        ui.set_error(false);
        if op == "refresh" {
            return self.try_navigate(page);
        }
        if page < USERS {
            return;
        }
        let member = self.manager.page.selected.as_ref().map_or(0, id);
        let me = member == self.account_id as u64;
        if page == USERS
            && form.get_dirty()
            && matches!(
                op,
                "reset"
                    | "disable"
                    | "enable"
                    | "signout"
                    | "voice-mute"
                    | "destinations"
                    | "batch"
                    | "assignments"
                    | "assign"
                    | "unassign"
            )
        {
            return issue(&ui, "请先保存资料，或刷新以放弃修改。");
        }
        if page == USERS && form.get_batch() {
            let batch = &mut self.manager.page.batch;
            match op {
                "keep" | "join" | "leave" => {
                    if let Err(note) = batch.change(&form, &self.manager.page.roles, op, key) {
                        issue(&ui, note)
                    }
                }
                "apply-batch" => match batch.review(&self.manager.page.roles, &self.manager.access)
                {
                    Ok((action, title)) => self.manager.ask(
                        &form,
                        Proposal::Change(action),
                        &title,
                        "仅分组发生变化的成员需要重新登录，正在进行的通话会断开。",
                        true,
                    ),
                    Err(note) => issue(&ui, note),
                },
                "back" => self.manager.select(&ui, &form, &form.get_selected()),
                _ => {}
            }
            return;
        }
        match op {
            "mark" | "clear-marks"
                if page == USERS && self.manager.access.has(1) && self.manager.access.has(4) =>
            {
                if op == "clear-marks" {
                    self.manager.page.batch = Default::default();
                } else {
                    let Some(user) =
                        self.manager.page.items.iter().find(|r| {
                            Some(id(r)) == positive(key) && id(r) != self.account_id as u64
                        })
                    else {
                        return;
                    };
                    if let Err(note) = self.manager.page.batch.toggle(user) {
                        return issue(&ui, note);
                    }
                }
                self.manager.page.batch.members(&form);
            }
            "batch"
                if page == USERS
                    && self.manager.access.has(4)
                    && self.manager.access.has(1)
                    && !self.manager.page.batch.users.is_empty() =>
            {
                self.send_admin(
                    Operation::List {
                        resource: AdminList::Roles,
                        cursor: 0,
                        q: String::new(),
                        user: None,
                    },
                    Job::Batch,
                );
            }
            "destinations"
                if page == USERS
                    && self
                        .manager
                        .page
                        .selected
                        .as_ref()
                        .is_some_and(|v| members::movable(v, &self.manager.access)) =>
            {
                self.send_admin(
                    Operation::VoiceDestinations { id: member },
                    Job::Voice(member),
                );
            }
            "move"
                if page == USERS
                    && form.get_moving()
                    && self
                        .manager
                        .page
                        .selected
                        .as_ref()
                        .is_some_and(|v| members::movable(v, &self.manager.access)) =>
            {
                match members::destination(member, &self.manager.page.voice, key) {
                    Ok((action, note)) => self.manager.ask(
                        &form,
                        Proposal::Change(action),
                        &format!("移动「{}」的语音？", form.get_title()),
                        &note,
                        false,
                    ),
                    Err(reason) => issue(&ui, reason),
                }
            }
            "search" if matches!(page, USERS | MEDIA) => {
                if form.get_dirty() {
                    return issue(&ui, "请先保存修改，或刷新以放弃修改。");
                }
                self.load_console(false);
            }
            "more" => self.load_console(true),
            "select" | "new" => {
                if op == "select" && key == form.get_selected().as_str() {
                    return;
                }
                if form.get_dirty() {
                    self.manager
                        .discard(&form, Proposal::Select(key.to_owned()));
                } else {
                    self.manager.select(&ui, &form, key);
                }
            }
            "subject" if page == RULES && form.get_creating() => {
                form.set_dirty(true);
                self.manager.render_permissions(page, &form);
            }
            "toggle" | "inherit" | "allow" | "deny"
                if form.get_editable() && matches!(page, ROLES | RULES) =>
            {
                let Ok(bit) = key.parse::<u32>() else { return };
                if bit >= BITS.len() as u32 || bit == 18 || !self.manager.access.has(bit) {
                    return;
                }
                let flag = 1u64 << bit;
                if page == ROLES && op == "toggle" {
                    self.manager.page.allow ^= flag;
                } else if page == RULES && SCOPED.contains(&bit) && op != "toggle" {
                    self.manager.page.allow &= !flag;
                    self.manager.page.deny &= !flag;
                    if op == "allow" {
                        self.manager.page.allow |= flag;
                    }
                    if op == "deny" {
                        self.manager.page.deny |= flag;
                    }
                } else {
                    return;
                }
                form.set_dirty(true);
                self.manager.render_permissions(page, &form);
            }
            "assignments" if page == USERS && self.manager.access.has(4) && member != 0 && !me => {
                self.send_admin(
                    Operation::List {
                        resource: AdminList::Roles,
                        cursor: 0,
                        q: String::new(),
                        user: None,
                    },
                    Job::Roles,
                );
            }
            "back" if page == USERS => {
                form.set_moving(false);
                self.manager.page.voice = Value::Null;
                form.set_showing_roles(false);
                form.set_showing_history(false);
                self.manager.page.history.clear();
                ui.set_history(ModelRc::default());
                ui.set_reveal(false);
                ui.set_more_history(false);
            }
            "history" | "history-more"
                if page == USERS && member != 0 && (me || self.manager.access.has(18)) =>
            {
                let cursor = if op == "history" {
                    self.manager.page.history.clear();
                    ui.set_history(ModelRc::default());
                    ui.set_reveal(false);
                    ui.set_more_history(false);
                    form.set_showing_history(true);
                    0
                } else if ui.get_more_history() {
                    self.manager.page.history.last().map_or(0, |v| v.id)
                } else {
                    return;
                };
                self.dispatch(Command::History {
                    user_id: Some(member as i64),
                    cursor,
                });
            }
            "reveal"
                if page == USERS
                    && form.get_showing_history()
                    && (me || self.manager.access.has(18)) =>
            {
                ui.set_reveal(!ui.get_reveal());
                view::history(&ui, &self.manager.page.history);
            }
            "grants" if page == USERS && self.manager.access.has(6) && member != 0 => {
                if form.get_dirty() {
                    return issue(&ui, "请先保存修改，或刷新以放弃修改。");
                }
                self.navigate(11);
                ui.set_catalog_target(member.to_string().into());
            }
            "save" | "remove" | "assign" | "unassign" | "disable" | "enable" | "signout"
            | "reset" | "voice-mute" => {
                let result = self.manager.operation(page, &form, op, key);
                match result {
                    Ok((action, title, note)) => {
                        self.manager
                            .ask(&form, Proposal::Change(action), &title, note, true)
                    }
                    Err(reason) => issue(&ui, reason),
                }
            }
            _ => (),
        }
    }
    pub(in crate::controller) fn admin_history(
        &mut self,
        user: i64,
        cursor: i64,
        more: bool,
        items: &[ConnectionRecord],
    ) {
        let Some(window) = &self.admin else { return };
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        if ui.get_panel() == USERS
            && form.get_showing_history()
            && self.manager.page.selected.as_ref().map(id) == Some(user as u64)
            && (self.account_id == user || self.manager.access.has(18))
            && self.manager.page.history.last().map_or(0, |v| v.id) == cursor
        {
            self.manager.page.history.extend_from_slice(items);
            ui.set_more_history(more);
            view::history(&ui, &self.manager.page.history);
        }
    }
}
