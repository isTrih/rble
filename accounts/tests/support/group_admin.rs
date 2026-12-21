use super::*;

async fn role(f: &Fixture, account: &str, name: &str, priority: i64, mask: i64) -> i64 {
    f.post(
        "admin/roles",
        account,
        json!({"name":name,"priority":priority,"permissions":mask.to_string()}),
        200,
    )
    .await["id"]
        .as_i64()
        .unwrap()
}

#[tokio::test]
async fn grants_track_membership_or_remain_personal_and_preserve_worn_items() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let a = token(&owner);
    let first = f.register("GroupOne", SEED, 201).await;
    let next = f.register("GroupTwo", SEED, 201).await;
    let one = id(&first);
    let two = id(&next);
    let group = role(&f, a, "长夜组", 20, 0).await;
    let into = role(&f, a, "晴空组", 10, 0).await;
    let badge = f.post("admin/cosmetics", a, item("badge"), 200).await["id"].clone();
    let grant = |role, mode: &str| json!({"role_id":role,"cosmetic_id":badge,"mode":mode});
    let users = "admin/roles/batch";
    let endpoint = "admin/role-grants";
    f.post(endpoint, token(&next), grant(group, "individual"), 403)
        .await;
    f.get(endpoint, token(&next), 403).await;
    f.post(users, a, json!({"users":[one],"add":[group]}), 200)
        .await;
    let b = f.post(endpoint, a, grant(group, "bind"), 200).await;
    assert_eq!(b["affected"], 1);
    f.post(endpoint, a, grant(group, "bind"), 409).await;
    assert_eq!(
        f.post(endpoint, a, grant(group, "individual"), 200).await["affected"],
        1
    );
    assert_eq!(
        f.post(endpoint, a, grant(group, "individual"), 200).await["affected"],
        0
    );
    f.post(users, a, json!({"users":[two],"add":[group]}), 200)
        .await;
    let first = f.login("GroupOne", PW, 200).await;
    let second = f.login("GroupTwo", PW, 200).await;
    let inventory = f.get("me/cosmetics", token(&first), 200).await;
    let binding = &inventory["grants"][0]["grant_id"];
    assert_eq!(inventory["grants"][0]["role_bound"], true);
    assert_eq!(inventory["grants"][1]["role_bound"], false);
    assert_eq!(
        f.get("me/cosmetics", token(&second), 200).await["grants"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.call(
        "DELETE",
        &format!("admin/grants/{binding}"),
        a,
        Value::Null,
        409,
    )
    .await;
    for user in [&first, &second] {
        let id = f.get("me/cosmetics", token(user), 200).await["grants"][0]["grant_id"].clone();
        f.call(
            "PUT",
            "me/equipment",
            token(user),
            json!({"grant_ids":[id]}),
            200,
        )
        .await;
    }
    let other = f.post(endpoint, a, grant(into, "bind"), 200).await;
    assert_eq!(other["affected"], 0);
    let result = f
        .post(
            users,
            a,
            json!({"users":[one,two],"add":[into],"remove":[group]}),
            200,
        )
        .await;
    assert_eq!(result["affected"], 2);
    for user in [&first, &second] {
        f.get("me", token(user), 401).await;
    }
    let db = f.db();
    let worn = |u| {
        db.prepare("SELECT 1 FROM equipped_cosmetics WHERE account=?")
            .unwrap()
            .exists([u])
            .unwrap()
    };
    assert!(worn(one) && worn(two));
    let table = f.get(endpoint, a, 200).await;
    assert_eq!(table["grants"].as_array().unwrap().len(), 2);
    assert_eq!(
        table["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == into)
            .unwrap()["members"],
        2
    );
    let revoked = f
        .call(
            "DELETE",
            &format!("{endpoint}/{}", other["id"]),
            a,
            Value::Null,
            200,
        )
        .await;
    assert_eq!(revoked["affected"], 2);
    assert!(worn(one) && !worn(two));
    f.post(users, a, json!({"users":[two],"add":[group]}), 200)
        .await;
    f.call("PUT","admin/overrides",a,json!({"scope":"server","resource":1,"subject":"role","subject_id":group,"allow":"0","deny":"1"}),200).await;
    let deleted = f
        .call(
            "DELETE",
            &format!("admin/roles/{group}"),
            a,
            Value::Null,
            200,
        )
        .await;
    assert_eq!(deleted["affected"], 1);
    // Delete the highest remaining ID too. A re-created role must have a fresh ID.
    f.call(
        "DELETE",
        &format!("admin/roles/{into}"),
        a,
        Value::Null,
        200,
    )
    .await;
    assert!(role(&f, a, "晴空组", 10, 0).await > into);
    assert_eq!(f.get(endpoint, a, 200).await["grants"], json!([]));
    assert_eq!(
        f.get("admin/overrides", a, 200).await["overrides"],
        json!([])
    );
    let owned = |u| {
        db.query_row(
            "SELECT COUNT(*) FROM cosmetic_grants WHERE account=? AND revoked_at IS NULL",
            [u],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!((owned(one), owned(two)), (1, 0));
    assert!(worn(one));
    assert_eq!(
        f.get("admin/users", a, 200).await["users"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
}

#[tokio::test]
async fn default_group_includes_new_accounts_and_expiry_is_not_extended() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let a = token(&owner);
    let id = f.post("admin/cosmetics", a, item("title"), 200).await["id"].clone();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let payload = |e| json!({"role_id":1,"mode":"bind","cosmetic_id":id,"expires_at":e});
    f.post("admin/role-grants", a, payload(now - 1), 400).await;
    let result = f
        .post("admin/role-grants", a, payload(now + 3600), 200)
        .await;
    assert_eq!(result["affected"], 1);
    let member = f.register("NewArrival", SEED, 201).await;
    let items = f.get("me/cosmetics", token(&member), 200).await;
    assert_eq!(items["grants"][0]["expires_at"], now + 3600);
    let group = result["id"].as_i64().unwrap();
    let db = f.db();
    db.execute("UPDATE role_cosmetics SET expires_at=1 WHERE id=?", [group])
        .unwrap();
    db.execute("UPDATE cosmetic_grants SET expires_at=1", [])
        .unwrap();
    let later = f.register("AfterExpiry", SEED, 201).await;
    assert_eq!(
        f.get("me/cosmetics", token(&later), 200).await["grants"],
        json!([])
    );
    let r = f
        .post("admin/role-grants", a, payload(now + 7200), 200)
        .await;
    assert_ne!(r["id"], group);
    assert_eq!(r["affected"], 3);
}

#[tokio::test]
async fn batch_permissions_are_checked_as_a_whole_and_unchanged_sessions_stay_live() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let a = token(&owner);
    let m = f.register("RoleMember", SEED, 201).await;
    let h = f.register("RoleHelper", SEED, 201).await;
    let low = role(&f, a, "Low", 4, 0).await;
    let high = role(&f, a, "High", 50, Permissions::ROLES_MANAGE.bits()).await;
    let users = "admin/roles/batch";
    let ids = json!([id(&m)]);
    f.post(users, token(&m), json!({"users":ids,"add":[low]}), 403)
        .await;
    for role in [1, 2] {
        f.call(
            "DELETE",
            &format!("admin/roles/{role}"),
            a,
            Value::Null,
            403,
        )
        .await;
        f.post(users, a, json!({"users":ids,"add":[low,role]}), 403)
            .await;
    }
    for data in [
        json!({"users":ids,"add":[low],"remove":[low]}),
        json!({"users":[],"add":[low]}),
        json!({"users":[id(&m),id(&m)],"add":[low]}),
        json!({"users":ids,"add":[]}),
    ] {
        f.post(users, a, data, 400).await;
    }
    f.post(users, a, json!({"users":[id(&h)],"add":[high]}), 200)
        .await;
    let delegate = f.login("RoleHelper", PW, 200).await;
    let d = token(&delegate);
    f.post(
        users,
        d,
        json!({"users":[id(&m),id(&owner)],"add":[low]}),
        403,
    )
    .await;
    f.post(users, d, json!({"users":ids,"add":[high]}), 403)
        .await;
    f.call(
        "DELETE",
        &format!("admin/roles/{high}"),
        d,
        Value::Null,
        403,
    )
    .await;
    assert_eq!(
        f.get("me", token(&m), 200).await["user"]["roles"],
        json!([1])
    );
    f.post(users, d, json!({"users":ids,"add":[low]}), 200)
        .await;
    let m = f.login("RoleMember", PW, 200).await;
    assert_eq!(
        f.post(users, d, json!({"users":ids,"add":[low]}), 200)
            .await,
        json!({"affected":0,"unchanged":1})
    );
    f.get("me", token(&m), 200).await;
    // A channel grant outside the delegate's powers also protects the role.
    f.call("PUT","admin/overrides",a,json!({"scope":"server","resource":1,"subject":"role","subject_id":low,"allow":"4096","deny":"0"}),200).await;
    f.call("DELETE", &format!("admin/roles/{low}"), d, Value::Null, 403)
        .await;
    f.post(users, d, json!({"users":ids,"remove":[low]}), 403)
        .await;
}

#[tokio::test]
async fn moderator_moves_require_a_fresh_call_and_native_confirmation() {
    let f = Fixture::new();
    f.bridge().await;
    let owner = f.admin().await;
    let a = token(&owner);
    let user = f.register("VoiceMover", SEED, 201).await;
    let path = format!("admin/users/{}/voice-move", id(&user));
    f.get(&path, a, 409).await;
    f.admit(&user, ALICE, ROOT).await;
    f.get(&path, token(&user), 403).await;
    let options = f.get(&path, a, 200).await;
    assert_eq!(options["destinations"][0]["instance"], LOUNGE);
    assert!(!options.to_string().contains(ALICE));
    let input = json!({"visit":options["visit"],"instance":LOUNGE});
    f.call(
        "PUT",
        &path,
        a,
        json!({"visit":"stale","instance":LOUNGE}),
        409,
    )
    .await;
    let deny = |bit: &str| json!({"scope":"channel","resource":1,"subject":"user","subject_id":id(&user),"allow":"0","deny":bit});
    f.call("PUT", "admin/overrides", a, deny("1"), 200).await;
    assert_eq!(f.get(&path, a, 200).await["destinations"], json!([]));
    f.call("PUT", &path, a, input.clone(), 403).await;
    f.call("PUT", "admin/overrides", a, deny("0"), 200).await;
    let refresh = |sequence: i64, instance: &str| {
        f.voice_request(json!({"op":"refresh","server":1,
        "connections":[{"connection":ALICE,"sequence":sequence,"channel":if instance==ROOT{0}else{1},"instance":instance,"text":true}]}))
    };
    let (_result, ()) = tokio::join!(f.call("PUT", &path, a, input.clone(), 200), async {
        let mut n = 2;
        loop {
            let response = refresh(n, ROOT).await;
            if response["moves"][ALICE].is_object() {
                assert_eq!(
                    response["moves"][ALICE],
                    json!({"source":ROOT,"instance":LOUNGE})
                );
                assert_eq!(refresh(n, ROOT).await["moves"], json!({}));
                let confirmation = refresh(n + 1, LOUNGE).await;
                assert_eq!(confirmation["live"], json!([ALICE]));
                break;
            }
            n += 1;
            assert!(n < 30);
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    });
    f.call("PUT", &path, a, input, 409).await;
    let new = f.get(&path, a, 200).await;
    assert_eq!(new["source"], LOUNGE);
    let (rejected, ()) = tokio::join!(
        f.call(
            "PUT",
            &path,
            a,
            json!({"visit":new["visit"],"instance":ROOT}),
            409
        ),
        async {
            for n in 40..70 {
                if refresh(n, LOUNGE).await["moves"][ALICE].is_object() {
                    refresh(n + 1, LOUNGE).await;
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            panic!("missing one-shot move");
        }
    );
    assert_eq!(rejected["error"], "move_rejected");
    f.get("me", token(&user), 200).await;
}
