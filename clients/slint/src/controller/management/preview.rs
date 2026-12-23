use super::*;

impl Controller {
    // Move the disposable credential straight to the login smoke test. Never
    // copy a lab code to the operator's real clipboard or to a snapshot.
    pub(crate) fn take_fixture_code(&mut self) -> Zeroizing<String> {
        assert_eq!(self.window.global::<State>().get_host(), "127.0.0.1");
        let value = self.manager.secret.take().expect("fixture action failed");
        let window = self.admin.as_ref().unwrap();
        self.manager.dismiss(&window.global::<Console>());
        value
    }
}

pub(crate) fn preview(window: &AdminWindow, page: i32, scenario: &str) {
    use slint::Model;
    let owner = scenario != "delegate";
    let access = Access {
        account: 4,
        mask: if owner {
            0xffffff
        } else {
            0xffffff & !(1 << 18)
        },
        roles: vec![1, if owner { 2 } else { 3 }],
    };
    let mut manager = Manager {
        access,
        ..Default::default()
    };
    manager.access.configure(window);
    let ui = window.global::<State>();
    ui.on_thumbnail(crate::media::thumbnail::sample);
    ui.on_pieces(view::pieces);
    ui.on_title_paint(|hex| view::title_paint(&hex));
    super::super::catalog::bind_editor(&ui);
    ui.set_panel(page);
    ui.set_nickname("Trih".into());
    let form = window.global::<Console>();
    manager.clear(&ui, &form);
    form.set_heading(section_title(page).into());
    manager.page.items = match page {
        ROLES => vec![
            json!({"id":2,"priority":1000000,"name":"Owner","protected":true,"can_edit_permissions":false,"permissions":"16777215","metadata":{}}),
            json!({"id":3,"priority":50,"name":"频道管理员","protected":false,"can_edit_permissions":owner,"permissions":"1052161","metadata":{}}),
            json!({"id":1,"priority":0,"name":"Member","protected":true,"can_edit_permissions":owner,"permissions":"3841","metadata":{}}),
        ],
        USERS => vec![
            json!({"id":1,"username":"lark","nickname":"云雀 🐣","level":7,"xp":52,"voice_online":true,"can_assign_roles":true,"can_voice_mute":true,"ws_online":true,"bio":"周末一起打游戏","devices":[{"platform":"Windows","app_version":"0.1.0","icon_pack_version":2}],"lastLoginAt":1797595200,"metadata":{}}),
            json!({"id":2,"username":"mocha","nickname":"摩卡","level":4,"xp":11,"can_assign_roles":true,"ws_online":true}),
            json!({"id":4,"username":"trih","nickname":"Trih","level":12,"xp":365,"ws_online":false}),
        ],
        RULES => vec![
            json!({"id":1,"scope":"channel","subject":"role","subject_id":1,"resource":101,"allow":"2048","deny":"8388608"}),
        ],
        INVITES => vec![
            json!({"id":1,"label":"周末联赛","used":4,"maxUses":10,"createdAt":1797595200,"expiresAt":2100000000}),
        ],
        MEDIA => {
            render_quota(
                &form,
                &json!({"used_bytes":4194304,"user_quota_bytes":0,"total_quota_bytes":21474836480u64}),
            );
            vec![
                json!({"id":1,"owner":3,"bytes":4194304,"state":"confirmed","purpose":"image","created_at":1797595200,"confirmed_at":1797595201}),
            ]
        }
        STATUS => {
            render_status(
                &form,
                &json!({"members":29,"voice_members":7,"messaging_members":16,"voice_online":true,"voice_channels":7,"forums":2,"version":"0.1.0","media_configured":true,"schema":18,"uptime_seconds":67920,"observed_at":1797595200}),
            );
            return;
        }
        _ => return,
    };
    form.set_rows(model(
        manager
            .page
            .items
            .iter()
            .map(|v| manager.access.row(page, v))
            .collect(),
    ));
    manager.select(&ui, &form, "1");
    if scenario == "group-batch" {
        for user in &manager.page.items[..2] {
            manager.page.batch.toggle(user).unwrap();
        }
        manager.page.batch.members(&form);
        let roles = [
            json!({"id":3,"name":"联赛队员"}),
            json!({"id":4,"name":"解说"}),
            json!({"id":5,"name":"临时分组"}),
        ];
        manager.page.batch.begin(&form, &roles);
        manager
            .page
            .batch
            .change(&form, &roles, "join", "3")
            .unwrap();
        manager
            .page
            .batch
            .change(&form, &roles, "leave", "5")
            .unwrap();
    }
    if scenario == "reset-confirm" {
        let (action, title, note) = manager.operation(USERS, &form, "reset", "").unwrap();
        manager.ask(&form, Proposal::Change(action), &title, note, true);
    }
    if page == ROLES {
        assert_eq!(form.get_editable(), owner);
        let permissions = form.get_permissions();
        assert_eq!(permissions.row_count(), 24);
        assert_eq!(permissions.row_data(11).unwrap().mode, 1);
        assert_eq!(permissions.row_data(23).unwrap().mode, 0);
        assert_eq!(permissions.row_data(11).unwrap().editable, owner);
        assert!(!permissions.row_data(18).unwrap().editable);
    }
}
