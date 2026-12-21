use super::*;

impl Access {
    pub(super) fn has(&self, bit: u32) -> bool {
        self.mask & (1 << bit) != 0
    }
    pub(super) fn owner(&self) -> bool {
        self.roles.contains(&2)
    }
    pub(super) fn sections(&self) -> impl Iterator<Item = (i32, &'static str)> + '_ {
        SECTIONS.iter().copied().filter_map(|(id, title, bits)| {
            (self.account > 0 && self.mask & bits != 0).then_some((id, title))
        })
    }
    pub(super) fn can_open(&self, page: i32) -> bool {
        self.sections().any(|(id, _)| page == id)
    }

    pub(super) fn configure(&self, window: &AdminWindow) {
        let ui = window.global::<State>();
        let form = window.global::<Console>();
        form.set_sections(model(
            self.sections()
                .map(|(id, name)| AdminSection {
                    id,
                    name: name.into(),
                })
                .collect(),
        ));
        form.on_contains_id(|ids, key| {
            use slint::Model;
            ids.iter().any(|item| item == key)
        });
        form.set_can_list(self.has(1));
        form.set_can_users(self.has(2));
        form.set_can_roles(self.has(4));
        form.set_owner(self.owner());
        ui.set_can_catalog(self.has(5));
        ui.set_can_grant(self.has(6));
        ui.set_can_configure(self.has(14));
        ui.set_can_preview_others(self.has(1) && self.has(2));
        ui.set_can_release(self.has(15));
        ui.set_can_plugins(self.has(16));
        ui.set_can_bots(self.has(17));
        ui.set_can_view_ip(self.has(18));
        ui.set_can_manage(self.has(19));
    }
}

impl Access {
    pub(super) fn edits_role(&self, role: &Value) -> bool {
        if !self.has(4) || role["can_edit_permissions"] != true {
            return false;
        }
        match id(role) {
            0 | 2 => false,
            1 => self.owner() && role["protected"] == true,
            _ => role["protected"] == false && number(role, "permissions") & !self.mask == 0,
        }
    }
    pub(super) fn overrides(&self, subject: i32, target: u64, old: u64) -> bool {
        self.has(4)
            && target > 0
            && old & !self.mask == 0
            && (subject == 1 || (subject == 0 && target != 2 && (target != 1 || self.owner())))
    }
    pub(super) fn assigns(&self, role: &Value) -> bool {
        match id(role) {
            0 | 1 => false,
            2 => self.has(4) && self.owner(),
            _ => self.edits_role(role),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_does_not_open_management_and_delegates_see_only_their_sections() {
        let mut actor = Access {
            account: 7,
            roles: vec![1],
            mask: 3841,
        };
        assert!(actor.sections().next().is_none());
        actor.mask |= 1 << 3;
        assert_eq!(actor.sections().collect::<Vec<_>>(), [(INVITES, "邀请码")]);
        assert!(!actor.can_open(ROLES));
        actor.account = 0;
        assert!(actor.sections().next().is_none());
    }

    #[test]
    fn only_an_actual_owner_with_server_approval_edits_the_implicit_role() {
        let mut actor = Access {
            account: 7,
            roles: vec![1, 3],
            mask: 0xffffff,
        };
        let mut member = json!({"id":1,"protected":true,"can_edit_permissions":true});
        let owner = json!({"id":2,"protected":true,"can_edit_permissions":true});
        assert!(!actor.edits_role(&member) && !actor.edits_role(&owner));
        assert!(!actor.overrides(0, 1, 0) && !actor.overrides(0, 2, 0));
        assert!(!actor.assigns(&owner));
        actor.roles.push(2);
        assert!(actor.edits_role(&member));
        assert!(!actor.assigns(&member));
        assert!(actor.overrides(0, 1, 0));
        assert!(!actor.edits_role(&owner) && !actor.overrides(0, 2, 0));
        member["can_edit_permissions"] = Value::Null;
        assert!(!actor.edits_role(&member));
    }

    #[test]
    fn role_authority_and_scoped_overrides_are_not_transferable() {
        let actor = Access {
            account: 9,
            roles: vec![1, 3],
            mask: 1 << 4 | 1 << 11,
        };
        let mut role =
            json!({"id":7,"protected":false,"permissions":"2048","can_edit_permissions":true});
        assert!(actor.edits_role(&role) && actor.assigns(&role));
        role["permissions"] = json!("8388608");
        assert!(!actor.edits_role(&role) && !actor.assigns(&role));
        assert!(!actor.overrides(1, 5, 1 << 23));
        assert!(actor.overrides(1, 5, 1 << 11));
        assert!(!actor.overrides(0, 0, 0));
    }
}
