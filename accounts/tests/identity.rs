use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, header},
};
use rble_accounts::{Permissions, Seed, Service, Startup, router};
use rusqlite::Connection;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

struct Fixture {
    temp: TempDir,
    service: Service,
    app: Router,
}
const PW: &str = "test-only credential 123";
const SEED: &str = "test-invite-for-local-only";
fn seed() -> Option<Seed> {
    Some(Seed {
        code: SEED.into(),
        uses: 64,
        hours: 24,
    })
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let service = Service::open(
            &temp.path().join("registry.sqlite"),
            &temp.path().join("private"),
            Startup::Initialize,
            seed(),
        )
        .unwrap();
        let app = router(
            service.clone(),
            vec!["https://console.invalid".parse().unwrap()],
        );
        Self { temp, service, app }
    }
    fn db(&self) -> Connection {
        Connection::open(self.temp.path().join("registry.sqlite")).unwrap()
    }
    async fn raw(&self, method: &str, path: &str, token: &str, body: Value) -> (u16, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(format!("/api/v1/{path}"))
            .header(header::CONTENT_TYPE, "application/json");
        if !token.is_empty() {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"))
        }
        let request = builder.body(Body::from(body.to_string())).unwrap();
        let response = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(
            response.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-store"
        );
        let code = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let data = serde_json::from_slice::<Value>(&bytes).unwrap();
        (code.as_u16(), data)
    }
    async fn call(&self, method: &str, path: &str, token: &str, body: Value, status: u16) -> Value {
        let (code, data) = self.raw(method, path, token, body).await;
        assert_eq!(
            code,
            status,
            "{method} {path} failed with {:?}",
            data.get("error")
        );
        data
    }
    async fn get(&self, path: &str, token: &str, status: u16) -> Value {
        self.call("GET", path, token, Value::Null, status).await
    }
    async fn post(&self, path: &str, token: &str, input: Value, status: u16) -> Value {
        self.call("POST", path, token, input, status).await
    }
    async fn register(&self, name: &str, code: &str, status: u16) -> Value {
        self.post("register","",json!({"username":name,"password":PW,"inviteCode":code,"device":{"platform":"macos","device_id":"Mac01","app_version":"1.0.0","icon_pack_version":4}}),status).await
    }
    async fn admin(&self) -> Value {
        let code =
            std::fs::read_to_string(self.temp.path().join("private/first-admin.invite")).unwrap();
        self.register("owner", &code, 201).await
    }
    async fn login(&self, name: &str, password: &str, status: u16) -> Value {
        self.post("login","",json!({"username":name,"password":password,"device":{"device_id":"PC02","platform":"windows"}}),status).await
    }
}
fn token(data: &Value) -> &str {
    data["token"].as_str().unwrap()
}
fn id(data: &Value) -> i64 {
    data["user"]["id"].as_i64().unwrap()
}

#[tokio::test]
async fn bootstrap_registration_privileges_and_safe_audit() {
    let f = Fixture::new();
    let first = f.register("普通用户", SEED, 201).await;
    assert_eq!(first["user"]["role"], "user");
    f.get("admin", token(&first), 403).await;
    f.get("admin/status", token(&first), 403).await;
    f.post("admin/invites", token(&first), json!({}), 403).await;
    f.register("SuperUser", SEED, 400).await;
    f.register("ROOT", SEED, 400).await;
    let admin = f.admin().await;
    assert!(!f.temp.path().join("private/first-admin.invite").exists());
    let a = token(&admin);
    assert_eq!(admin["user"]["role"], "admin");
    f.post(
        &format!("admin/users/{}/disable", id(&admin)),
        a,
        json!({}),
        409,
    )
    .await;
    let state = f.get("admin/status", a, 200).await;
    assert_eq!(state["members"], 2);
    assert_eq!(state["voice_online"], false);
    assert!(state["voice_members"].is_null());
    assert_eq!(state["media_configured"], false);
    let spec: Value = serde_json::from_str(include_str!("../openapi.json")).unwrap();
    let fields = spec["components"]["schemas"]["ServerStatus"]["properties"]
        .as_object()
        .unwrap();
    assert_eq!(state.as_object().unwrap().len(), fields.len());
    assert!(fields.keys().all(|k| state.get(k).is_some()));
    assert!(!state.to_string().contains(a));
    let dashboard = f.get("admin", a, 200).await;
    assert_eq!(dashboard["users"].as_array().unwrap().len(), 2);
    let data = dashboard.to_string();
    for secret in [a, token(&first), SEED, PW, "$argon2", "bootstrap"] {
        assert!(!data.contains(secret))
    }
    f.call("PATCH", "me", token(&first), json!({"level":999}), 400)
        .await;
    let updated = f
        .call(
            "PATCH",
            "me",
            token(&first),
            json!({"nickname":"名字","bio":"资料"}),
            200,
        )
        .await;
    assert_eq!(updated["user"]["nickname"], "名字");
    f.call(
        "PATCH",
        &format!("admin/users/{}", id(&first)),
        a,
        json!({"level":15,"xp":119,"metadata":{"addon":true}}),
        200,
    )
    .await;
    let page = f.get("admin/users?q=Mac01", a, 200).await;
    assert!(page["users"].as_array().unwrap().is_empty());
    let account = f.get("me", token(&first), 200).await;
    assert_eq!(account["user"]["level"], 15);
    assert!(account["user"].get("metadata").is_none());
    assert!(id(&first) >= 1_000_000_000 && id(&first) < 2_000_000_000);
}

#[tokio::test]
async fn invite_is_atomic_and_never_resurrects() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let a = token(&admin);
    let invitation = f
        .post(
            "admin/invites",
            a,
            json!({"label":"single","maxUses":1,"hours":3}),
            201,
        )
        .await;
    let code = invitation["code"].as_str().unwrap();
    f.register("OWNER", code, 409).await;
    // Race both requests before the write transaction, with no assumption about which wins.
    let attempt = async |name: &'static str| {
        let req = Request::post("/api/v1/register")
            .header("content-type", "application/json")
            .body(Body::from(
                json!({"username":name,"password":PW,"invite_code":code}).to_string(),
            ))
            .unwrap();
        f.app.clone().oneshot(req).await.unwrap().status().as_u16()
    };
    let (one, two) = tokio::join!(attempt("user_a"), attempt("user_b"));
    let mut statuses = [one, two];
    statuses.sort();
    assert_eq!(statuses, [201, 400]);
    let invites = f.get("admin/invites", a, 200).await;
    assert_eq!(invites["invites"][0]["used"], 1);
    let item = f.post("admin/invites", a, json!({"max_uses":2}), 201).await;
    f.post(
        &format!("admin/invites/{}/revoke", item["id"]),
        a,
        json!({}),
        200,
    )
    .await;
    f.register("wrong", item["code"].as_str().unwrap(), 400)
        .await;
    f.db()
        .execute(
            "UPDATE invites SET expires_at=0 WHERE source='environment'",
            [],
        )
        .unwrap();
    f.register("expired", SEED, 400).await;
    let reopened = Service::open(
        &f.temp.path().join("registry.sqlite"),
        &f.temp.path().join("private"),
        Startup::Existing,
        seed(),
    )
    .unwrap();
    drop(reopened);
    f.register("expired", SEED, 400).await;
    assert!(!f.temp.path().join("private/first-admin.invite").exists());
}

#[tokio::test]
async fn password_boundaries_preserve_invitations_and_reset_codes() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let invite = f
        .post(
            "admin/invites",
            token(&admin),
            json!({"label":"password bounds","maxUses":1,"hours":1}),
            201,
        )
        .await;
    let register = |password: &str| {
        json!({
            "username":"bounds", "password":password, "invite_code":invite["code"]
        })
    };
    for invalid in [
        "密".repeat(7),
        "a".repeat(129),
        "🦉".repeat(65),
        " ".repeat(8),
        "abc\ndefg".to_owned(),
    ] {
        let response = f.post("register", "", register(&invalid), 400).await;
        assert_eq!(response["error"], "invalid_password");
    }
    let minimum = "密".repeat(8);
    let user = f.post("register", "", register(&minimum), 201).await;
    let maximum = "a".repeat(128);
    for (password, status) in [("shorter", 400), (maximum.as_str(), 200)] {
        f.post(
            "password",
            token(&user),
            json!({"current_password":minimum, "new_password":password}),
            status,
        )
        .await;
    }
    f.login("bounds", &maximum, 200).await;
    let reset = f
        .post(
            &format!("admin/users/{}/reset", id(&user)),
            token(&admin),
            json!({}),
            200,
        )
        .await;
    for (password, status) in [("shorter", 400), ("eight123", 200)] {
        f.post(
            "reset",
            "",
            json!({"reset_code":reset["resetCode"],"new_password":password}),
            status,
        )
        .await;
    }
    f.login("bounds", "eight123", 200).await;
    f.login("owner", PW, 200).await;
}

#[tokio::test]
async fn reissued_reset_replaces_previous_code_and_expires_after_fifteen_minutes() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let member = f.register("recover", SEED, 201).await;
    let path = format!("admin/users/{}/reset", id(&member));
    let first = f.post(&path, token(&admin), json!({}), 200).await;
    let now: i64 = f
        .db()
        .query_row("SELECT unixepoch()", [], |r| r.get(0))
        .unwrap();
    let second = f.post(&path, token(&admin), json!({}), 200).await;
    let until = second["expiresAt"].as_i64().unwrap();
    let after: i64 = f
        .db()
        .query_row("SELECT unixepoch()", [], |r| r.get(0))
        .unwrap();
    assert!((now + 900..=after + 900).contains(&until));
    assert!(first["resetCode"].is_string() && first["resetCode"] != second["resetCode"]);
    let input = |reset: &Value| json!({"resetCode":reset["resetCode"],"newPassword":PW});
    f.post("reset", "", input(&first), 400).await;
    assert_eq!(
        f.db()
            .execute("UPDATE password_resets SET expires_at=unixepoch()", [])
            .unwrap(),
        1
    );
    f.post("reset", "", input(&second), 400).await;
    f.login("recover", PW, 401).await;
    let replacement = f.post(&path, token(&admin), json!({}), 200).await;
    f.post("reset", "", input(&replacement), 200).await;
    f.post("reset", "", input(&replacement), 400).await;
    f.login("recover", PW, 200).await;
}

#[tokio::test]
async fn devices_password_resets_and_disable_are_transactional() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let u = f.register("member", SEED, 201).await;
    let other = f.login("MEMBER", PW, 200).await;
    let list = f.get("me/sessions", token(&u), 200).await;
    assert_eq!(list["sessions"].as_array().unwrap().len(), 2);
    f.call(
        "DELETE",
        &format!("me/sessions/{}", admin["session_id"].as_str().unwrap()),
        token(&u),
        json!({}),
        404,
    )
    .await;
    f.call(
        "DELETE",
        &format!("me/sessions/{}", other["session_id"].as_str().unwrap()),
        token(&u),
        json!({}),
        200,
    )
    .await;
    f.get("me", token(&other), 401).await;
    let new = "new isolated password 123";
    let changed = f
        .post(
            "password",
            token(&u),
            json!({"currentPassword":PW,"newPassword":new}),
            200,
        )
        .await;
    f.get("me", token(&u), 401).await;
    f.login("member", PW, 401).await;
    let path = format!("admin/users/{}", id(&u));
    let reset = f
        .post(&format!("{path}/reset"), token(&admin), json!({}), 200)
        .await;
    f.get("me", token(&changed), 401).await;
    f.login("member", new, 401).await;
    let input = json!({"resetCode":reset["resetCode"],"newPassword":PW});
    f.post("reset", "", input.clone(), 200).await;
    f.post("reset", "", input, 400).await;
    let valid = f.login("member", PW, 200).await;
    f.post(&format!("{path}/disable"), token(&admin), json!({}), 200)
        .await;
    f.login("member", PW, 401).await;
    f.get("me", token(&valid), 401).await;
    f.post(&format!("{path}/enable"), token(&admin), json!({}), 200)
        .await;
    f.get("me", token(&valid), 401).await;
    let restored = f.login("member", PW, 200).await;
    assert_eq!(id(&u), id(&restored));
    f.post("logout", token(&restored), json!({}), 200).await;
    f.get("me", token(&restored), 401).await;
    let db = f.db();
    let phc: String = db
        .query_row(
            "SELECT phc FROM credentials WHERE account=?",
            [id(&u)],
            |r| r.get(0),
        )
        .unwrap();
    assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert!(
        !db.prepare("SELECT 1 FROM sessions WHERE digest=?")
            .unwrap()
            .exists([token(&u)])
            .unwrap()
    );
}

#[tokio::test]
async fn only_the_actual_owner_controls_default_member_permissions_and_overrides() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let delegate = f.register("delegated", SEED, 201).await;
    let member = f.register("ordinary", SEED, 201).await;
    let (a, m) = (token(&owner), token(&member));
    let baseline = Permissions::VOICE_CONNECT
        | Permissions::CHANNEL_VIEW
        | Permissions::MESSAGES_SEND
        | Permissions::THREADS_CREATE;
    let original = baseline | Permissions::MEDIA_UPLOAD;
    let defaults = |permissions: Permissions| {
        json!({
            "name":"Member","priority":0,"permissions":permissions.bits().to_string(),"metadata":{}
        })
    };
    let rules = |role: i64, deny: &str| {
        json!({
            "scope":"channel","resource":0,"subject":"role","subject_id":role,"allow":"0","deny":deny
        })
    };
    let path = "admin/roles/1";
    let check = |data: Value, id: i64| {
        data["roles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|role| role["id"] == id)
            .unwrap()["can_edit_permissions"]
            .as_bool()
            .unwrap()
    };
    let me = f.get("me", m, 200).await;
    assert_eq!(me["user"]["permissions"], original.bits().to_string());
    assert!(!original.contains(Permissions::FILES_UPLOAD));
    assert!(check(f.get("admin/roles", a, 200).await, 1));
    assert!(!check(f.get("admin/roles", a, 200).await, 2));
    let delegated = (Permissions::all() - Permissions::IP_HISTORY_VIEW).bits();
    let role = f
        .post(
            "admin/roles",
            a,
            json!({"name":"Delegated owner", "priority":999999,
        "permissions":delegated.to_string()}),
            200,
        )
        .await;
    f.call(
        "PUT",
        &format!("admin/users/{}/roles/{}", id(&delegate), role["id"]),
        a,
        json!({}),
        200,
    )
    .await;
    let delegate = f.login("delegated", PW, 200).await;
    let d = token(&delegate);
    assert!(!check(f.get("admin/roles", d, 200).await, 1));
    assert!(!check(f.get("admin/roles", d, 200).await, 2));
    for actor in [m, d] {
        f.call("PUT", path, actor, defaults(baseline), 403).await;
        for deny in ["2048", "0"] {
            f.call("PUT", "admin/overrides", actor, rules(1, deny), 403)
                .await;
        }
    }
    for actor in [a, d] {
        f.call("PUT", "admin/roles/2", actor, defaults(original), 403)
            .await;
        f.call("PUT", "admin/overrides", actor, rules(2, "2048"), 403)
            .await;
        f.call(
            "PUT",
            &format!("admin/users/{}/roles/1", id(&member)),
            actor,
            json!({}),
            403,
        )
        .await;
    }
    for (name, value) in [
        ("priority", json!(1)),
        ("name", json!("Staff")),
        ("metadata", json!({"changed":true})),
    ] {
        let mut body = defaults(original);
        body[name] = value;
        f.call("PUT", path, a, body, 403).await;
    }
    f.call(
        "PUT",
        path,
        a,
        defaults(original | Permissions::IP_HISTORY_VIEW),
        403,
    )
    .await;
    f.call("PUT", path, a, defaults(baseline), 200).await;
    assert_eq!(
        f.get("me", m, 200).await["user"]["permissions"],
        baseline.bits().to_string()
    );
    let fresh = f.register("later", SEED, 201).await;
    assert_eq!(
        f.get("me", token(&fresh), 200).await["user"]["permissions"],
        baseline.bits().to_string()
    );
    assert_eq!(
        f.get("me", a, 200).await["user"]["permissions"],
        Permissions::all().bits().to_string()
    );
    f.call("PUT", path, a, defaults(original), 200).await;
    f.call("PUT", "admin/overrides", a, rules(1, "2048"), 200)
        .await;
    f.call("PUT", "admin/overrides", d, rules(1, "0"), 403)
        .await;
    f.call("PUT", "admin/overrides", a, rules(1, "0"), 200)
        .await;
    assert_eq!(
        f.get("me", m, 200).await["user"]["permissions"],
        original.bits().to_string()
    );
}

#[tokio::test]
async fn role_priority_and_scoped_permissions() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let u = f.register("tester", SEED, 201).await;
    let a = token(&admin);
    let user = id(&u);
    let role = |name: &str, rank: u32, mask: i64| json!({"name":name,"priority":rank,"permissions":mask.to_string(),"metadata":{"source":"test"}});
    let lower = f.post("admin/roles", a, role("lower", 5, 0), 200).await;
    let higher = f
        .post(
            "admin/roles",
            a,
            role("higher", 6, Permissions::INVITES_MANAGE.bits()),
            200,
        )
        .await;
    f.post("admin/roles", a, role("bad", 3, 1 << 35), 400).await;
    for r in [&lower, &higher] {
        f.call(
            "PUT",
            &format!("admin/users/{user}/roles/{}", r["id"]),
            a,
            json!({}),
            200,
        )
        .await;
    }
    f.get("me", token(&u), 401).await;
    let granted = f.login("tester", PW, 200).await;
    let g = token(&granted);
    f.post("admin/invites", g, json!({}), 201).await;
    f.post("admin/roles", g, role("escalate", 9, 2), 403).await;
    let rule = |subject: &str, id: Value, allow: &str, deny: &str| json!({"scope":"server","resource":1,"subject":subject,"subject_id":id,"allow":allow,"deny":deny});
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rule("role", lower["id"].clone(), "0", "1"),
        200,
    )
    .await;
    f.post("voice/tickets", g, json!({}), 403).await;
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rule("role", higher["id"].clone(), "1", "0"),
        200,
    )
    .await;
    f.post("voice/tickets", g, json!({}), 200).await;
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rule("user", json!(user), "0", "1"),
        200,
    )
    .await;
    f.post("voice/tickets", g, json!({}), 403).await;
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rule("user", json!(user), "1", "1"),
        400,
    )
    .await;
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rule("user", json!(user), "4", "0"),
        400,
    )
    .await;
}

fn asset() -> Value {
    json!({"static_key":"decorations/basic.avif","static_format":"avif","width":128,"height":128,
        "animated_key":"decorations/shimmer.riv","animated_format":"rive","render":{"duration_ms":2000,"looping":true,"scale":1.1}})
}
fn item(kind: &str) -> Value {
    let style = match kind {
        "chat_bubble" => {
            json!({"insets":[8,9,10,11],"padding":[4,8,4,8],"text_color":"#121212","link_color":"#123456","corner":asset()})
        }
        "avatar_frame" => json!({"offset":[1.25,-2.0],"layers":[asset()]}),
        "title" => json!({"text":"早期成员","gradient":["#ffffff","#0059ff"]}),
        _ => json!({}),
    };
    json!({"name":"测试","kind":kind,"asset":asset(),"style":style})
}
#[tokio::test]
async fn text_titles_need_no_image_and_preserve_grants_when_restyled() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let member = f.register("title_member", SEED, 201).await;
    let (a, m) = (token(&admin), token(&member));
    let mut title = json!({"name":"值班","kind":"title","style":{"text":"🌙 夜班","color":"#2855BC","background_color":"#F2F6FFEE"}});
    f.post("admin/cosmetics", m, title.clone(), 403).await;
    for kind in [
        "avatar",
        "badge",
        "avatar_frame",
        "chat_bubble",
        "ui_background",
        "profile_background",
    ] {
        let mut bad = item(kind);
        bad["asset"] = Value::Null;
        f.post("admin/cosmetics", a, bad, 400).await;
    }
    for invalid in [
        json!({"text":" "}),
        json!({"text":"星","color":"red"}),
        json!({"text":"星","background_color":"red"}),
        json!({}),
    ] {
        let mut bad = title.clone();
        bad["style"] = invalid;
        f.post("admin/cosmetics", a, bad, 400).await;
    }
    let cosmetic = f.post("admin/cosmetics", a, title.clone(), 200).await;
    let grant = f
        .post(
            &format!("admin/users/{}/grants", id(&member)),
            a,
            json!({"cosmetic_id":cosmetic["id"]}),
            200,
        )
        .await;
    let loadout = f
        .call(
            "PUT",
            "me/equipment",
            m,
            json!({"grant_ids":[grant["id"]]}),
            200,
        )
        .await;
    let worn = &loadout["equipment"]["title"][0];
    assert_eq!(worn["text_only"], true);
    assert_eq!(worn["label"], "🌙 夜班");
    assert_eq!(worn["color"], "#2855BC");
    assert_eq!(worn["background_color"], "#F2F6FFEE");
    assert!(worn.get("image_only").is_none());
    let key = &worn["asset_id"];
    let path = format!("admin/cosmetics/{}", cosmetic["id"]);
    f.call("PUT", &path, a, item("title"), 200).await;
    let illustrated = f.get("me/cosmetics", m, 200).await;
    assert_eq!(illustrated["grants"][0]["text_only"], false);
    assert_eq!(illustrated["equipment"]["title"][0]["asset_id"], *key);
    assert!(
        illustrated["equipment"]["title"][0]
            .get("image_only")
            .is_none()
    );
    let pure = json!({"kind":"title","name":"头衔插画","asset":asset()});
    f.call("PUT", &path, a, pure.clone(), 200).await;
    let inventory = f.get("me/cosmetics", m, 200).await;
    let image = &inventory["equipment"]["title"][0];
    assert_eq!(image["asset_id"], *key);
    assert_eq!(image["image_only"], true);
    assert_eq!(image["label"], "头衔插画");
    assert!(image.get("text_only").is_none());
    assert_eq!(inventory["grants"][0]["image_only"], true);
    assert_eq!(inventory["grants"][0]["label"], image["label"]);
    let mut bad = pure;
    bad["style"] = json!({"background_color":"#102030"});
    f.post("admin/cosmetics", a, bad, 400).await;
    title["asset"] = Value::Null;
    f.call("PUT", &path, a, title, 200).await;
    let card = f
        .post("members/cards", a, json!({"ids":[id(&member)]}), 200)
        .await;
    let public = &card["members"][0]["equipment"]["title"][0];
    assert!(public.get("grant_id").is_none());
    assert_eq!(public["label"], worn["label"]);
    assert_eq!(public["color"], worn["color"]);
    assert_eq!(public["text_only"], true);
    assert_eq!(public["background_color"], worn["background_color"]);
    assert_eq!(public["revision"], 4);
    let meta = f.get(&format!("assets/{key}"), m, 200).await;
    assert!(meta["asset"].is_null());
    assert_eq!(meta["resources"], json!({}));
}

#[tokio::test]
async fn ordered_titles_survive_slot_conflicts_and_partial_revocation() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let member = f.register("titles_member", SEED, 201).await;
    let (a, m) = (token(&admin), token(&member));
    let mut grants = Vec::new();
    let mut items = Vec::new();
    for n in 0..17 {
        let title = json!({"name":format!("奖项{n}"),"kind":"title","style":{"text":format!("🌟 {n}"),"color":"#234567"}});
        let item = f.post("admin/cosmetics", a, title, 200).await;
        let grant = f
            .post(
                &format!("admin/users/{}/grants", id(&member)),
                a,
                json!({"cosmetic_id":item["id"]}),
                200,
            )
            .await;
        grants.push(grant["id"].as_i64().unwrap());
        items.push(item["id"].as_i64().unwrap());
    }
    grants.swap(0, 15);
    let equip = f
        .call(
            "PUT",
            "me/equipment",
            m,
            json!({"grant_ids":&grants[..16]}),
            200,
        )
        .await;
    for (i, grant) in grants.iter().take(16).enumerate() {
        assert_eq!(equip["equipment"]["title"][i]["grant_id"], *grant);
    }
    f.call("PUT", "me/equipment", m, json!({"grant_ids":grants}), 409)
        .await;
    let members = f
        .post("members/cards", a, json!({"ids":[id(&member)]}), 200)
        .await;
    let worn = members["members"][0]["equipment"]["title"]
        .as_array()
        .unwrap();
    assert_eq!(worn.len(), 16);
    assert_eq!(worn[0]["id"], items[15]);
    assert_eq!(worn[15]["label"], "🌟 0");
    f.call(
        "DELETE",
        &format!("admin/grants/{}", grants[1]),
        a,
        json!({}),
        200,
    )
    .await;
    let inventory = f.get("me/cosmetics", m, 200).await;
    let remaining = inventory["equipment"]["title"].as_array().unwrap();
    assert_eq!(remaining.len(), 15);
    assert_eq!(remaining[1]["grant_id"], grants[2]);
}

#[tokio::test]
async fn independent_frame_and_bubble_regions_validate_and_round_trip() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let a = token(&admin);
    let fixed =
        json!({"corners":[true, false, false, true],"edges":[[80,320],null,[300,700],null]});
    for kind in ["profile_background", "chat_bubble"] {
        let mut body = item(kind);
        body["style"]["fixed_regions"] = fixed.clone();
        body["style"]["insets"] = json!([8, 15, 12, 21]);
        if kind == "profile_background" {
            body["style"]["frame_outset"] = json!(24);
        }
        f.post("admin/cosmetics", a, body.clone(), 200).await;
        for bad in [
            json!([0, 450]),
            json!([600, 600]),
            json!([500, 300]),
            json!([450, 1000]),
        ] {
            body["style"]["fixed_regions"]["edges"][0] = bad;
            f.post("admin/cosmetics", a, body.clone(), 400).await;
        }
        body["style"]["fixed_regions"] = fixed.clone();
        for invalid in [json!([0, 8, 8, 8]), json!([8, 63, 8, 63])] {
            body["style"]["insets"] = invalid;
            f.post("admin/cosmetics", a, body.clone(), 400).await;
        }
    }
    for (kind, key, value) in [
        ("badge", "fixed_regions", fixed.clone()),
        ("chat_bubble", "frame_outset", json!(8)),
        ("chat_bubble", "frame_outsets", json!([1, 2, 3, 4])),
        ("avatar_frame", "frame_links", json!([false, false])),
        ("profile_background", "frame_outset", json!(49)),
    ] {
        let mut body = item(kind);
        body["style"][key] = value;
        f.post("admin/cosmetics", a, body, 400).await;
    }
    let list = f.get("cosmetics", a, 200).await;
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    for item in items {
        assert_eq!(item["style"]["fixed_regions"], fixed);
        if item["kind"] == "profile_background" {
            assert_eq!(item["style"]["frame_outset"], 24);
            assert_eq!(item["style"]["frame_outsets"], json!([24, 24, 24, 24]));
            assert_eq!(item["style"]["frame_links"], json!([false, false]));
        }
    }
}

#[tokio::test]
async fn profile_frame_outsets_round_trip_and_reject_inconsistent_links() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let a = token(&admin);
    let mut body = item("profile_background");
    let created = f.post("admin/cosmetics", a, body.clone(), 200).await;
    let path = format!("admin/cosmetics/{}", created["id"]);
    let catalog = f.get("cosmetics", a, 200).await;
    assert_eq!(
        catalog["items"][0]["style"]["frame_outsets"],
        json!([16, 16, 16, 16])
    );
    for (edges, links) in [
        ([0, 8, 12, 48], [false, false]),
        ([0, 7, 12, 7], [true, false]),
        ([8, 6, 8, 5], [false, true]),
        ([6, 0, 6, 0], [true, true]),
    ] {
        body["style"] = json!({"frame_outset":1, "frame_outsets":edges, "frame_links":links});
        f.call("PUT", &path, a, body.clone(), 200).await;
        let catalog = f.get("cosmetics", a, 200).await;
        let style = &catalog["items"][0]["style"];
        assert_eq!(style["frame_outsets"], json!(edges));
        assert_eq!(style["frame_links"], json!(links));
        assert_eq!(style["frame_outset"], edges.into_iter().max().unwrap());
    }
    for bad in [
        json!({"frame_outsets":[1,2,3,49]}),
        json!({"frame_outsets":[1,-1,3,4]}),
        json!({"frame_outsets":[1,2,3]}),
        json!({"frame_links":[true]}),
        json!({"frame_links":[true,0]}),
        json!({"frame_outsets":[2,3,2,4],"frame_links":[true,false]}),
        json!({"frame_outsets":[2,3,1,3],"frame_links":[false,true]}),
    ] {
        body["style"] = bad;
        f.call("PUT", &path, a, body.clone(), 400).await;
    }
}

#[tokio::test]
async fn bubble_text_box_validates_source_bounds_and_preserves_legacy_padding() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let a = token(&admin);
    for (kind, x, y, size) in [
        ("badge", 8, 8, 32),
        ("chat_bubble", 0, 0, 0),
        ("chat_bubble", 97, 0, 32),
        ("chat_bubble", 0, 97, 32),
        ("chat_bubble", 65535, 0, 1),
    ] {
        let mut body = item(kind);
        body["style"]["text_box"] = json!({"x":x,"y":y,"size":size});
        f.post("admin/cosmetics", a, body, 400).await;
    }
    let mut body = item("chat_bubble");
    let cell = json!({"x":32,"y":48,"size":32});
    body["style"]["text_box"] = cell.clone();
    body["style"].as_object_mut().unwrap().remove("padding");
    let created = f.post("admin/cosmetics", a, body.clone(), 200).await;
    let path = format!("admin/cosmetics/{}", created["id"]);
    body["style"]["insets"] = json!([25, 35, 10, 14]);
    f.call("PUT", &path, a, body, 200).await;
    let list = f.get("cosmetics", a, 200).await;
    let saved = &list["items"][0]["style"];
    assert_eq!(saved["text_box"], cell);
    assert_eq!(saved["padding"], json!([24, 32, 24, 16]));
    assert_eq!(saved["insets"], json!([25, 35, 10, 14]));
    assert_eq!(saved["text_color"], "#121212");
}

#[tokio::test]
async fn all_cosmetics_validate_ownership_order_and_expiry() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let member = f.register("member", SEED, 201).await;
    let other = f.register("other", SEED, 201).await;
    let (a, m) = (token(&admin), token(&member));
    f.post("admin/cosmetics", m, item("badge"), 403).await;
    let mut invalid = item("chat_bubble");
    invalid["style"]["insets"] = json!([0, 64, 0, 64]);
    f.post("admin/cosmetics", a, invalid, 400).await;
    for (field, value) in [
        ("static_key", "../private"),
        ("static_key", "https://bad.invalid/img"),
        ("static_key", ""),
        ("animated_format", "gif"),
        ("animated_key", "a/../b"),
    ] {
        let mut invalid = item("avatar");
        invalid["asset"][field] = json!(value);
        f.post("admin/cosmetics", a, invalid, 400).await;
    }
    let mut grants = Vec::new();
    for kind in [
        "badge",
        "badge",
        "title",
        "avatar_frame",
        "chat_bubble",
        "profile_background",
        "ui_background",
        "avatar",
    ] {
        let mut creation = item(kind);
        if kind == "badge" {
            creation["name"] = json!(if grants.is_empty() {
                "先锋"
            } else {
                "领航员 🛶"
            });
        }
        let object = f.post("admin/cosmetics", a, creation, 200).await;
        let grant = f
            .post(
                &format!("admin/users/{}/grants", id(&member)),
                a,
                json!({"cosmetic_id":object["id"]}),
                200,
            )
            .await;
        grants.push(grant["id"].as_i64().unwrap());
    }
    let catalog = f.get("cosmetics", m, 200).await;
    assert_eq!(catalog["items"].as_array().unwrap().len(), 8);
    assert_eq!(
        catalog["items"][4]["style"]["corner"]["static_format"],
        "avif"
    );
    let inventory = f.get("me/cosmetics", m, 200).await;
    assert_eq!(inventory["equipment"], json!({}));
    assert_eq!(inventory["grants"].as_array().unwrap().len(), 8);
    grants.swap(0, 1);
    let loadout = json!({"grant_ids":grants});
    f.call("PUT", "me/equipment", token(&other), loadout.clone(), 403)
        .await;
    let equipped = f.call("PUT", "me/equipment", m, loadout, 200).await;
    assert_eq!(equipped["equipment"]["badge"][0]["grant_id"], grants[0]);
    assert_eq!(equipped["equipment"]["badge"][1]["grant_id"], grants[1]);
    let cards = f
        .post(
            "members/cards",
            token(&other),
            json!({"ids":[id(&member)]}),
            200,
        )
        .await;
    let visible = &cards["members"][0]["equipment"];
    assert_eq!(visible["badge"][0]["label"], "领航员 🛶");
    assert_eq!(visible["badge"][1]["label"], "先锋");
    assert_eq!(visible["title"][0]["label"], "早期成员");
    assert!(visible["avatar_frame"][0].get("label").is_none());
    assert_eq!(
        equipped["equipment"]["title"][0]["label"],
        visible["title"][0]["label"]
    );
    assert_eq!(
        equipped["equipment"]["badge"][0]["label"],
        visible["badge"][0]["label"]
    );
    assert!(
        equipped["equipment"]["avatar_frame"][0]
            .get("label")
            .is_none()
    );
    for list in visible.as_object().unwrap().values() {
        for reference in list.as_array().unwrap() {
            assert!(
                reference
                    .as_object()
                    .unwrap()
                    .keys()
                    .all(|key| matches!(key.as_str(), "id" | "asset_id" | "revision" | "label"))
            );
        }
    }
    f.call(
        "PUT",
        "me/equipment",
        m,
        json!({"grant_ids":[grants[0],grants[0]]}),
        409,
    )
    .await;
    let profile = f.get("me", m, 200).await;
    assert_eq!(profile["user"]["equipment"], equipped["equipment"]);
    assert!(profile["user"]["avatar_asset_id"].is_i64());
    f.call(
        "DELETE",
        &format!("admin/grants/{}", grants[0]),
        a,
        json!({}),
        200,
    )
    .await;
    f.db()
        .execute(
            "UPDATE cosmetic_grants SET expires_at=1 WHERE id=?",
            [grants[2]],
        )
        .unwrap();
    let after = f.get("me/cosmetics", m, 200).await;
    assert_eq!(after["equipment"]["badge"].as_array().unwrap().len(), 1);
    assert!(after["equipment"].get("title").is_none());
    f.call(
        "PUT",
        "me/equipment",
        m,
        json!({"grant_ids":[grants[2]]}),
        403,
    )
    .await;
    assert_eq!(after["grants"].as_array().unwrap().len(), 6);
    for _ in 0..2 {
        f.service.cleanup().await.unwrap();
    }
    let db = f.db();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM outbox WHERE type='cosmetics.expired'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    assert!(
        !db.prepare("SELECT 1 FROM equipped_cosmetics WHERE grant_id=?")
            .unwrap()
            .exists([grants[2]])
            .unwrap()
    );
}

#[tokio::test]
async fn revoked_websocket_closes_and_other_users_never_leak() {
    use futures_util::StreamExt;
    use tokio::time::{Duration, timeout};
    use tokio_tungstenite::{
        connect_async,
        tungstenite::{Message, client::IntoClientRequest},
    };
    let f = Fixture::new();
    let me = f.register("alice", SEED, 201).await;
    let other = f.register("bobby", SEED, 201).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/api/v1/ws", listener.local_addr().unwrap());
    let app = f.app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert!(connect_async(url.as_str()).await.is_err());
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {}", token(&me)).parse().unwrap(),
    );
    let (mut ws, _) = connect_async(req).await.unwrap();
    let ready = ws.next().await.unwrap().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(ready.to_text().unwrap()).unwrap()["type"],
        "ready"
    );
    f.call("PATCH", "me", token(&other), json!({"bio":"private"}), 200)
        .await;
    f.call(
        "PATCH",
        "me",
        token(&me),
        json!({"nickname":"Alice A"}),
        200,
    )
    .await;
    let event = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let event: Value = serde_json::from_str(event.to_text().unwrap()).unwrap();
    assert_eq!(event["aggregate_id"], id(&me));
    assert_eq!(event["type"], "profile.updated");
    f.post("logout", token(&me), json!({}), 200).await;
    let msg = timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(msg,Message::Close(Some(frame)) if u16::from(frame.code)==4001));
    server.abort();
}

#[tokio::test]
async fn voice_credentials_bind_server_session_and_single_use() {
    use rble_accounts::voice;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixStream,
    };
    let f = Fixture::new();
    let path = f.temp.path().join("voice.sock");
    let listener = voice::bind(&path).await.unwrap();
    let server = tokio::spawn(voice::serve(f.service.clone(), listener));
    let request = async |body: Value| {
        let mut s = UnixStream::connect(&path).await.unwrap();
        s.write_all(format!("{body}\n").as_bytes()).await.unwrap();
        let mut result = String::new();
        s.read_to_string(&mut result).await.unwrap();
        serde_json::from_str::<Value>(&result).unwrap()
    };
    let user = f.register("member", SEED, 201).await;
    let client = token(&user);
    let result = f
        .post("voice/tickets", client, json!({"server":1}), 200)
        .await;
    let ticket = result["ticket"].as_str().unwrap();
    let key = "e".repeat(32);
    let auth = |pw: &str, server: u32| json!({"op":"authenticate","server":server,"username":"Member","password":pw,"connection":key});
    assert_eq!(request(auth(ticket, 2)).await["ok"], false);
    assert_eq!(request(auth(ticket, 1)).await["id"], id(&user));
    assert_eq!(request(auth(ticket, 1)).await["ok"], false);
    let refresh = json!({"op":"refresh","server":1,"connections":[key]});
    assert_eq!(request(refresh.clone()).await["live"], json!([key]));
    f.post("logout", client, json!({}), 200).await;
    assert_eq!(request(refresh).await["live"], json!([]));
    assert_eq!(request(auth("wrong", 1)).await["ok"], false);
    assert_eq!(request(auth(PW, 1)).await["id"], id(&user));
    server.abort();
}

#[tokio::test]
async fn cors_body_size_content_type_and_rate_limits() {
    let f = Fixture::new();
    for (origin, status) in [
        ("https://malicious.invalid", 403),
        ("https://console.invalid", 200),
    ] {
        let req = Request::get("/healthz")
            .header("origin", origin)
            .body(Body::empty())
            .unwrap();
        let resp = f.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status().as_u16(), status);
        if status == 200 {
            assert_eq!(resp.headers()["access-control-allow-origin"], origin)
        }
    }
    let req = Request::post("/api/v1/login")
        .header("content-type", "multipart/form-data")
        .body(Body::empty())
        .unwrap();
    assert_eq!(f.app.clone().oneshot(req).await.unwrap().status(), 415);
    f.post(
        "login",
        "",
        json!({"username":"a".repeat(40000),"password":"b"}),
        413,
    )
    .await;
    for _ in 0..13 {
        f.post("login", "", json!({}), 400).await;
    }
    f.post("login", "", json!({}), 429).await;
}

#[tokio::test]
async fn unmetered_requires_a_live_session_and_never_exempts_public_credentials() {
    let mut f = Fixture::new();
    f.service = f.service.with_unmetered_members(true);
    f.app = router(f.service.clone(), vec![]);
    let account = f.register("member", SEED, 201).await;
    let a = token(&account);
    for _ in 0..300 {
        f.get("me", a, 200).await;
    }
    for _ in 0..15 {
        f.post("login", a, json!({}), 400).await;
    }
    f.post("login", a, json!({}), 429).await;
    let fake = "x".repeat(43);
    for _ in 17..240 {
        f.get("me", &fake, 401).await;
    }
    f.get("me", &fake, 429).await;
    f.get("me", "", 429).await;
    f.get("me", a, 200).await;
    f.get("admin/media", a, 403).await;
    f.post("voice/tickets", a, json!({}), 200).await;
    f.post("logout", a, json!({}), 200).await;
    f.get("me", a, 429).await;
}

#[tokio::test]
async fn address_is_private_and_member_cards_are_coarse() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bob", SEED, 201).await;
    let req = Request::post("/api/v1/login")
        .header("content-type", "application/json")
        .header("x-forwarded-for", "203.0.113.250")
        .extension(axum::extract::ConnectInfo(
            "[::ffff:192.0.2.7]:43210"
                .parse::<std::net::SocketAddr>()
                .unwrap(),
        ))
        .body(Body::from(
            json!({"username":"alice","password":PW}).to_string(),
        ))
        .unwrap();
    assert_eq!(f.app.clone().oneshot(req).await.unwrap().status(), 200);
    f.db()
        .execute(
            "UPDATE connection_history SET region=? WHERE account=?",
            rusqlite::params!["中国–北京–北京–朝阳区\t供应商", id(&alice)],
        )
        .unwrap();
    let mine = f.get("me/connections", token(&alice), 200).await;
    assert_eq!(mine["connections"][0]["ip"], "192.0.2.7");
    let route = format!("admin/users/{}/connections", id(&alice));
    f.get(&route, token(&bob), 403).await;
    let private = f.get(&route, token(&admin), 200).await;
    assert_eq!(private["connections"][0]["ip"], "192.0.2.7");
    let cards = f
        .post(
            "members/cards",
            token(&bob),
            json!({"ids":[id(&alice)]}),
            200,
        )
        .await;
    assert_eq!(cards["members"][0]["location"]["label"], "🇨🇳 北京市");
    for hidden in [
        "192.0.2.7",
        "203.0.113.250",
        "朝阳区",
        "供应商",
        "device_id",
        "grant_id",
    ] {
        assert!(!cards.to_string().contains(hidden));
    }
    let audit = f.get("admin/audit", token(&admin), 200).await;
    assert!(audit.to_string().contains("security.history_viewed"));
    assert!(!audit.to_string().contains("192.0.2.7"));
    assert!(
        !f.db()
            .prepare("SELECT 1 FROM outbox WHERE payload LIKE '%192.0.2.7%'")
            .unwrap()
            .exists([])
            .unwrap()
    );
}

fn legacy() -> (TempDir, Connection) {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("registry.sqlite");
    let db = Connection::open(&path).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    db.execute_batch(include_str!("legacy.sql")).unwrap();
    (temp, db)
}

#[tokio::test]
async fn legacy_phc_preserves_ids_password_and_audit_but_revokes_secrets() {
    use argon2::{Algorithm, Argon2, Params, Version};
    use sha2::{Digest, Sha256};
    let (temp, db) = legacy();
    let salt = [27u8; 16];
    let mut digest = [0u8; 32];
    Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(19456, 2, 1, Some(32)).unwrap(),
    )
    .hash_password_into(PW.as_bytes(), &salt, &mut digest)
    .unwrap();
    db.execute(
        "INSERT INTO accounts VALUES(1234567890,'LegacyAdmin','legacyadmin','admin',?,?,0,3,10,12)",
        rusqlite::params![salt.as_slice(), digest.as_slice()],
    )
    .unwrap();
    let hash = format!("{:x}", Sha256::digest(SEED));
    db.execute(
        "INSERT INTO invites VALUES(9,?,'original','environment',2,1,NULL,0,9)",
        [hash],
    )
    .unwrap();
    db.execute_batch(
        "INSERT INTO audit VALUES(12,10,1234567890,'register',9);
        INSERT INTO sessions VALUES('invalidated',1234567890,12345678900);
        INSERT INTO resets VALUES(1234567890,'invalidated',12345678900);",
    )
    .unwrap();
    drop(db);
    verify_legacy(temp).await;
}

async fn verify_legacy(temp: TempDir) {
    let path = temp.path().join("registry.sqlite");
    let private = temp.path().join("private");
    let original = Connection::open(&path).unwrap();
    let owner: i64 = original
        .query_row(
            "SELECT id FROM accounts WHERE username='LegacyAdmin'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let audits: i64 = original
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    let users: i64 = original
        .query_row("SELECT count(*) FROM accounts", [], |r| r.get(0))
        .unwrap();
    drop(original);
    assert!(Service::open(&path, &private, Startup::Existing, None).is_err());
    drop(Service::open(&path, &private, Startup::ImportLegacy, None).unwrap());
    assert!(!private.join("first-admin.invite").exists());
    assert!(Service::open(&path, &private, Startup::ImportLegacy, None).is_err());
    let service = Service::open(&path, &private, Startup::Existing, None).unwrap();
    let app = router(service.clone(), vec![]);
    let f = Fixture { app, temp, service };
    let db = f.db();
    let count = |sql| db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(count("SELECT count(*) FROM sessions"), 0);
    assert_eq!(count("SELECT count(*) FROM password_resets"), 0);
    assert_eq!(
        count("SELECT count(*) FROM audit_log WHERE request_id LIKE 'legacy-%'"),
        audits
    );
    assert_eq!(
        count("SELECT count(*) FROM sqlite_schema WHERE name LIKE 'legacy_%'"),
        0
    );
    assert_eq!(count("SELECT count(*) FROM accounts"), users);
    assert_eq!(
        count("SELECT count(*) FROM invite_uses"),
        count("SELECT sum(used) FROM invites")
    );
    assert_eq!(
        count("SELECT count(*) FROM invites WHERE source='bootstrap'"),
        0
    );
    let logged_in = f.login("LEGACYadmin", PW, 200).await;
    assert_eq!(id(&logged_in), owner);
    assert_eq!(logged_in["user"]["role"], "admin");
    f.get("admin/users", token(&logged_in), 200).await;
    if users > 1 {
        f.login("跨端成员", PW, 200).await;
        f.login("DisabledLegacy", PW, 401).await;
        f.login("PendingLegacy", PW, 401).await;
    }
    f.register("NewAfterImport", SEED, 201).await;
}

#[tokio::test]
#[ignore = "requires a synthetic fixture created by the original Node prototype"]
async fn actual_node_registry() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::copy(
        std::env::var_os("RBLE_LEGACY_FIXTURE").expect("fixture"),
        temp.path().join("registry.sqlite"),
    )
    .unwrap();
    verify_legacy(temp).await;
}

#[test]
fn rejected_legacy_is_rolled_back_and_initialization_is_retryable() {
    let (temp, db) = legacy();
    let path = temp.path().join("registry.sqlite");
    let private = temp.path().join("private");
    db.execute_batch("INSERT INTO accounts VALUES(1234567890,'MixedCase','wrong','user',zeroblob(16),zeroblob(32),0,1,10,NULL)").unwrap();
    assert!(Service::open(&path, &private, Startup::ImportLegacy, None).is_err());
    assert_eq!(
        db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT role FROM accounts", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "user"
    );
    assert!(!private.join("first-admin.invite").exists());
    assert!(Service::open(&path, &private, Startup::Initialize, None).is_err());
    let new_path = temp.path().join("new.sqlite");
    let invalid = Some(Seed {
        code: "bad".into(),
        uses: 0,
        hours: 0,
    });
    assert!(Service::open(&new_path, &private, Startup::Initialize, invalid).is_err());
    assert!(!new_path.exists() && !private.join("first-admin.invite").exists());
    drop(Service::open(&new_path, &private, Startup::Initialize, None).unwrap());
    let db = Connection::open(&new_path).unwrap();
    db.execute(
        "UPDATE schema_migrations SET checksum='changed' WHERE version=2",
        [],
    )
    .unwrap();
    assert!(Service::open(&new_path, &private, Startup::Existing, None).is_err());
    db.pragma_update(None, "user_version", 999).unwrap();
    assert!(Service::open(&new_path, &private, Startup::Existing, None).is_err());
}

#[tokio::test]
async fn websocket_ticket_is_bound_to_origin_session_and_one_upgrade() {
    use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
    let f = Fixture::new();
    let me = f.register("WebAdminTest", SEED, 201).await;
    let key = token(&me);
    let allowed = "https://console.invalid";
    let app = router(
        f.service.clone(),
        vec![
            allowed.parse().unwrap(),
            "https://second.invalid".parse().unwrap(),
        ],
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/api/v1/ws", listener.local_addr().unwrap());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    f.post("ws/tickets", key, json!({}), 403).await;
    let issue = async || {
        let req = Request::post("/api/v1/ws/tickets")
            .header(header::ORIGIN, allowed)
            .header(header::AUTHORIZATION, format!("Bearer {key}"))
            .body(Body::empty())
            .unwrap();
        let resp = f.app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), 200);
        let body: Value =
            serde_json::from_slice(&to_bytes(resp.into_body(), 1024).await.unwrap()).unwrap();
        body["ticket"].as_str().unwrap().to_owned()
    };
    let request = |origin: &str, ticket: &str| {
        let mut req = url.as_str().into_client_request().unwrap();
        req.headers_mut()
            .insert(header::ORIGIN, origin.parse().unwrap());
        req.headers_mut().insert(
            header::SEC_WEBSOCKET_PROTOCOL,
            format!("rble.v1, rble.ticket.{ticket}").parse().unwrap(),
        );
        req
    };
    let first = issue().await;
    let second = issue().await;
    assert!(connect_async(request(allowed, &first)).await.is_err());
    assert!(
        connect_async(request("https://second.invalid", &second))
            .await
            .is_err()
    );
    assert!(
        connect_async(request("https://forbidden.invalid", &second))
            .await
            .is_err()
    );
    let mut ambiguous = request(allowed, &second);
    ambiguous.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {key}").parse().unwrap(),
    );
    assert!(connect_async(ambiguous).await.is_err());
    let result = connect_async(request(allowed, &second)).await;
    assert!(result.is_ok());
    let (_socket, resp) = result.unwrap();
    assert_eq!(resp.headers()[header::SEC_WEBSOCKET_PROTOCOL], "rble.v1");
    assert!(connect_async(request(allowed, &second)).await.is_err());
    let third = issue().await;
    f.db()
        .execute("UPDATE ws_tickets SET expires_at=0", [])
        .unwrap();
    assert!(connect_async(request(allowed, &third)).await.is_err());
    let last = issue().await;
    f.post("logout", key, json!({}), 200).await;
    assert!(connect_async(request(allowed, &last)).await.is_err());
    server.abort();
}

#[tokio::test]
async fn privileged_accounts_cannot_be_taken_over_by_partial_admins() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let a = token(&owner);
    let moderator = f.register("Moderator", SEED, 201).await;
    let publisher = f.register("Publisher", SEED, 201).await;
    let role = |name: &str, rank: u32, mask: Permissions| json!({"name":name,"priority":rank,"permissions":mask.bits().to_string()});
    f.post(
        "admin/roles",
        a,
        role("IP", 12, Permissions::IP_HISTORY_VIEW),
        403,
    )
    .await;
    for (user, settings) in [
        (
            &moderator,
            role(
                "Account manager",
                75,
                Permissions::USERS_MANAGE | Permissions::ROLES_MANAGE | Permissions::MEMBERS_VIEW,
            ),
        ),
        (
            &publisher,
            role("Release publisher", 10, Permissions::RELEASE_PUBLISH),
        ),
    ] {
        let r = f.post("admin/roles", a, settings, 200).await;
        f.call(
            "PUT",
            &format!("admin/users/{}/roles/{}", id(user), r["id"]),
            a,
            json!({}),
            200,
        )
        .await;
    }
    let m = f.login("Moderator", PW, 200).await;
    let m = token(&m);
    for target in [id(&publisher), id(&owner)] {
        f.post(&format!("admin/users/{target}/reset"), m, json!({}), 403)
            .await;
        f.get(&format!("admin/users/{target}/connections"), m, 403)
            .await;
        f.post(&format!("admin/users/{target}/promote"), m, json!({}), 403)
            .await;
    }
    f.post(
        "admin/roles",
        m,
        role("OwnRank", 75, Permissions::MEMBERS_VIEW),
        403,
    )
    .await;
    f.post(
        "admin/roles",
        m,
        role("NewPermission", 10, Permissions::AUDIT_READ),
        403,
    )
    .await;
    f.post("admin/users/1/disable", m, json!({}), 404).await;
    f.login("Publisher", PW, 200).await;
}

#[tokio::test]
async fn password_limit_is_per_account_and_does_not_return_input_on_errors() {
    let f = Fixture::new();
    let user = f.register("Bounded", SEED, 201).await;
    for i in 0..12 {
        f.login(
            if i % 2 == 0 { "bounded" } else { "BOUNDED" },
            "incorrect",
            401,
        )
        .await;
    }
    f.login("Bounded", PW, 429).await;
    f.login("Different", PW, 401).await;
    let invalid = f
        .get("me/connections?cursor=sensitive", token(&user), 400)
        .await;
    assert!(!invalid.to_string().contains("sensitive"));
}

#[tokio::test]
async fn release_management_has_no_member_access_or_arbitrary_sources() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let user = f.register("ReleaseGuest", SEED, 201).await;
    let (a, u) = (token(&admin), token(&user));
    assert_eq!(
        f.get("admin/releases", a, 200).await,
        json!({"items":[],"history":[]})
    );
    f.get("admin/releases", u, 403).await;
    f.post(
        "admin/releases/preview",
        u,
        json!({"channel":"preview"}),
        403,
    )
    .await;
    f.call(
        "PUT",
        "admin/releases",
        u,
        json!({"channel":"preview","expected_revision":0,"digest":"a".repeat(64)}),
        403,
    )
    .await;
    for body in [
        json!({"channel":"preview","url":"https://untrusted.invalid"}),
        json!({"channel":"../beta"}),
        json!({"channel":"testflight"}),
    ] {
        f.post("admin/releases/preview", a, body, 400).await;
    }
    f.call(
        "PUT",
        "admin/releases",
        a,
        json!({"channel":"preview","expected_revision":-1,"digest":""}),
        400,
    )
    .await;
}

#[tokio::test]
async fn openapi_matches_live_routes_and_requires_bearer() {
    let f = Fixture::new();
    let request = Request::get("/openapi.json").body(Body::empty()).unwrap();
    let result = f.app.clone().oneshot(request).await.unwrap();
    assert_eq!(result.status(), 200);
    let doc: Value =
        serde_json::from_slice(&to_bytes(result.into_body(), 512 * 1024).await.unwrap()).unwrap();
    assert_eq!(doc["openapi"], "3.1.0");
    let routes = [
        include_str!("../src/api.rs"),
        include_str!("../src/releases.rs"),
        include_str!("../src/extensions/mod.rs"),
        include_str!("../src/extensions/bots.rs"),
        include_str!("../src/extensions/plugins.rs"),
    ]
    .into_iter()
    .flat_map(|source| source.split(".route(").skip(1))
    .filter_map(|call| call.split('"').nth(1))
    .collect::<std::collections::HashSet<_>>();
    let paths = doc["paths"].as_object().unwrap();
    assert_eq!(paths.len(), routes.len());
    for route in routes {
        assert!(
            paths.contains_key(route) || paths.contains_key(&format!("/api/v1{route}")),
            "Undocumented route {route}"
        );
    }
    for (path, operations) in paths {
        let uri = path
            .replace("{id}", "1234567890")
            .replace("{channel}", "0")
            .replace("{instance}", "00000000000000000000000000000001")
            .replace("{action}", "disable")
            .replace("{role}", "3")
            .replace("{member}", "1")
            .replace("{kind}", "primary");
        for (method, op) in operations.as_object().unwrap() {
            let request = Request::builder()
                .method(method.to_ascii_uppercase().as_str())
                .uri(&uri)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap();
            let response = f.app.clone().oneshot(request).await.unwrap();
            let status = match path.as_str() {
                "/api/v1/login" | "/api/v1/register" | "/api/v1/reset" | "/api/v1/ws" => 400,
                "/healthz" | "/readyz" | "/openapi.json" => 200,
                _ => 401,
            };
            assert_eq!(response.status().as_u16(), status, "{method} {path}");
            if status == 401 {
                assert_eq!(
                    op["security"],
                    if path.starts_with("/api/v1/bot/") {
                        json!([{"botBearer":[]}])
                    } else {
                        json!([{"bearer":[]}])
                    }
                )
            }
            if let Some(schema) =
                op["requestBody"]["content"]["application/json"]["schema"]["$ref"].as_str()
            {
                assert!(
                    doc.pointer(schema.trim_start_matches('#')).is_some(),
                    "{method} {path}"
                );
            }
            if path.starts_with("/api/v1/admin") {
                assert!(op["x-rble-permission"].is_string(), "{method} {path}");
            }
        }
    }
}

#[path = "support/channels.rs"]
mod channels;
#[path = "support/config.rs"]
mod config;
#[path = "support/extensions.rs"]
mod extensions;
#[path = "support/media.rs"]
mod media;

#[tokio::test]
async fn remembered_devices_rotate_grants_without_storing_plaintext_or_reviving_revoked_sessions() {
    let f = Fixture::new();
    let device = json!({"device_id":"install_1","platform":"macos","app_version":"1.0","icon_pack_version":1});
    let u=f.post("register","",json!({"username":"renewal","password":PW,"device":device,"invite_code":SEED,"remember":true}),201).await;
    let grant = u["resume_token"].as_str().unwrap();
    let session = u["session_id"].as_str().unwrap();
    assert_ne!(grant, token(&u));
    f.get("me", grant, 401).await;
    let req = json!({"device":device});
    let route = "session/resume";
    f.post(route, token(&u), req.clone(), 401).await;
    f.post(
        route,
        grant,
        json!({"device":{"device_id":"different","platform":"macos"}}),
        401,
    )
    .await;
    f.post(
        route,
        grant,
        json!({"device":{"device_id":"install_1","platform":"ios"}}),
        401,
    )
    .await;
    assert!(
        !f.db()
            .prepare("SELECT 1 FROM sessions WHERE resume_digest=? OR digest=?")
            .unwrap()
            .exists([grant, grant])
            .unwrap()
    );
    let live = f
        .post(
            route,
            grant,
            json!({"device":device,"active_token":token(&u)}),
            200,
        )
        .await;
    assert!(token(&live) == token(&u));
    let rotated = live["resume_token"].as_str().unwrap();
    assert!(grant != rotated);
    f.post(route, grant, req.clone(), 401).await;
    f.db()
        .execute("UPDATE sessions SET expires_at=0 WHERE id=?", [session])
        .unwrap();
    f.service.cleanup().await.unwrap();
    f.get("me", token(&live), 401).await;
    f.post(
        route,
        rotated,
        json!({"device":device,"active_token":token(&u)}),
        401,
    )
    .await;
    let cold = f.post(route, rotated, req.clone(), 200).await;
    assert_eq!(cold["resume_until"], u["resume_until"]);
    assert!(cold["session_id"] == u["session_id"] && token(&cold) != token(&u));
    f.get("me", token(&cold), 200).await;
    let key = cold["resume_token"].as_str().unwrap();
    f.post("logout", token(&cold), json!({}), 200).await;
    f.post(route, key, req.clone(), 401).await;
    let user = f.login("renewal", PW, 200).await;
    assert!(user["resume_token"].is_null());
    let admin = f.admin().await;
    let other = f
        .post(
            "login",
            "",
            json!({"username":"renewal","password":PW,"device":device,"remember":true}),
            200,
        )
        .await;
    let recovery = other["resume_token"].as_str().unwrap();
    f.post(
        &format!("admin/users/{}/disable", id(&u)),
        token(&admin),
        json!({}),
        200,
    )
    .await;
    f.post(route, recovery, req, 401).await;
}

#[tokio::test]
async fn console_is_opt_in_origin_bound_and_ephemeral() {
    use rble_accounts::router_with_admin;
    const ORIGIN: &str = "https://console.invalid";
    const CORS: &str = "https://client.invalid";
    let f = Fixture::new();
    let app = router_with_admin(
        f.service.clone(),
        vec![CORS.parse().unwrap()],
        Some(ORIGIN.parse().unwrap()),
    );
    let get = |path: &str| Request::get(path).body(Body::empty()).unwrap();
    assert_eq!(
        f.app
            .clone()
            .oneshot(get("/admin/"))
            .await
            .unwrap()
            .status(),
        404
    );
    for path in [
        "/admin/",
        "/admin/app.js",
        "/admin/bubble.js",
        "/admin/people.js",
        "/admin/config.js",
        "/admin/releases.js",
        "/admin/extensions.js",
        "/admin/admin.css",
        "/admin/rble.svg",
    ] {
        let result = app.clone().oneshot(get(path)).await.unwrap();
        assert_eq!(result.status(), 200);
        let headers = result.headers();
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("script-src 'self'") && csp.contains("frame-ancestors 'none'"));
        assert!(!csp.contains("unsafe-"));
    }
    assert_eq!(
        app.clone()
            .oneshot(get("/admin/.env"))
            .await
            .unwrap()
            .status(),
        404
    );
    let owner = f.admin().await;
    f.register("visitor", SEED, 201).await;
    let request = |origin: &str, username: &str, remember: bool| {
        Request::post("/api/v1/login")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ORIGIN, origin)
            .body(Body::from(
                json!({"username":username,"password":PW,"admin_console":true,
            "remember":remember,"device":{"device_id":"Mac01"}})
                .to_string(),
            ))
            .unwrap()
    };
    assert_eq!(
        f.app
            .clone()
            .oneshot(request(ORIGIN, "owner", false))
            .await
            .unwrap()
            .status(),
        403
    );
    for (origin, name, remember, expected) in [
        (CORS, "owner", false, 403),
        ("https://unlisted.invalid", "owner", false, 403),
        (ORIGIN, "visitor", false, 403),
        (ORIGIN, "owner", true, 400),
    ] {
        let response = app
            .clone()
            .oneshot(request(origin, name, remember))
            .await
            .unwrap();
        assert_eq!(response.status(), expected);
    }
    let response = app.oneshot(request(ORIGIN, "owner", false)).await.unwrap();
    assert_eq!(response.status(), 200);
    let data: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 1 << 16).await.unwrap()).unwrap();
    assert!(data["resume_token"].is_null() && data["resume_until"].is_null());
    assert!(data["device_id"] != owner["device_id"]);
    let sessions = f.get("me/sessions", token(&owner), 200).await;
    assert_eq!(sessions["sessions"].as_array().unwrap().len(), 2);
    let web = f.get("me/sessions", token(&data), 200).await;
    let admin = web["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["current"] == true)
        .unwrap();
    assert_eq!(admin["platform"], "web_admin");
    assert!(admin["expires_at"].as_i64().unwrap() - admin["created_at"].as_i64().unwrap() <= 3600);
    f.post("logout", token(&data), json!({}), 200).await;
    f.get("admin/users", token(&data), 401).await;
    f.get("admin/users", token(&owner), 200).await;
}

#[tokio::test]
async fn session_capacity_preserves_active_voice_until_explicit_revocation() {
    let f = Fixture::new();
    let original = f.admin().await;
    let sid = original["session_id"].as_str().unwrap();
    f.db().execute("INSERT INTO voice_sessions(connection,server,account,parent_session,revision,joined_at,last_seen)
        SELECT 'live',1,account,id,revision,unixepoch(),unixepoch() FROM sessions WHERE id=?",[sid]).unwrap();
    let mut oldest = None;
    for i in 1..=8 {
        let result = f
            .post(
                "login",
                "",
                json!({"username":"owner","password":PW,
            "device":{"device_id":format!("desktop-{i}"),"platform":"windows"}}),
                200,
            )
            .await;
        if i == 1 {
            oldest = Some(result);
        }
    }
    let active = f.get("me/sessions", token(&original), 200).await;
    assert_eq!(active["sessions"].as_array().unwrap().len(), 8);
    f.get("me", token(&oldest.unwrap()), 401).await;
    f.post("logout", token(&original), json!({}), 200).await;
    f.get("me", token(&original), 401).await;
}

#[tokio::test]
async fn delegates_cannot_remove_denials_outside_their_permissions() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let a = token(&owner);
    let subject = f.register("limited", SEED, 201).await;
    let role = f
        .post(
            "admin/roles",
            a,
            json!({"name":"Delegate","priority":11,
        "permissions":Permissions::ROLES_MANAGE.bits().to_string()}),
            200,
        )
        .await;
    f.call(
        "PUT",
        &format!("admin/users/{}/roles/{}", id(&subject), role["id"]),
        a,
        json!({}),
        200,
    )
    .await;
    let moderator = f.login("limited", PW, 200).await;
    let m = token(&moderator);
    let rule = |deny: i64| {
        json!({"scope":"channel","resource":101,"subject":"role","subject_id":1,
        "allow":"0","deny":deny.to_string()})
    };
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rule(Permissions::MESSAGES_PIN.bits()),
        200,
    )
    .await;
    f.call("PUT", "admin/overrides", m, rule(0), 403).await;
    f.call(
        "PUT",
        "admin/overrides",
        m,
        rule(Permissions::VOICE_CONNECT.bits()),
        403,
    )
    .await;
    let rules = f.get("admin/overrides?limit=1", m, 200).await;
    let first = &rules["overrides"][0];
    assert_eq!(first["deny"], Permissions::MESSAGES_PIN.bits().to_string());
    let end = f
        .get(&format!("admin/overrides?cursor={}", first["id"]), m, 200)
        .await;
    assert_eq!(end["overrides"], json!([]));
    f.call("PUT", "admin/overrides", a, rule(0), 200).await;
    assert_eq!(
        f.get("admin/overrides", a, 200).await["overrides"],
        json!([])
    );
}

#[tokio::test]
async fn member_card_separates_own_status_from_metadata_and_scrubs_device_text() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let m = f
        .post(
            "register",
            "",
            json!({"username":"CardUser","password":PW,"inviteCode":SEED,
        "device":{"platform":"windows","device_id":"private_device","app_version":"0.2.0+19"}}),
            201,
        )
        .await;
    let target = format!("admin/users/{}", id(&m));
    let query = json!({"ids":[id(&m)]});
    assert_eq!(m["user"]["away"], false);
    f.call("PATCH", "me", token(&m), json!({"away":true}), 200)
        .await;
    f.call(
        "PATCH",
        &target,
        token(&admin),
        json!({"metadata":{"tag":"private"}}),
        200,
    )
    .await;
    f.call(
        "PATCH",
        &target,
        token(&admin),
        json!({"metadata":{"_rble_away":false}}),
        400,
    )
    .await;
    let data = f
        .post("members/cards", token(&admin), query.clone(), 200)
        .await;
    let card = &data["members"][0];
    assert_eq!(card["away"], true);
    assert_eq!(card["client_version"], "win-0.2.0(19)");
    assert!(!card.to_string().contains("private"));
    let me = f
        .call("PATCH", "me", token(&m), json!({"away":false}), 200)
        .await;
    assert_eq!(me["user"]["away"], false);
    let metadata: String = f
        .db()
        .query_row("SELECT metadata FROM accounts WHERE id=?", [id(&m)], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&metadata).unwrap(),
        json!({"tag":"private"})
    );
    f.db()
        .execute(
            "UPDATE devices SET app_version='0.2.0+private' WHERE account=?",
            [id(&m)],
        )
        .unwrap();
    let data = f
        .post("members/cards", token(&admin), query.clone(), 200)
        .await;
    assert_eq!(data["members"][0]["client_version"], "win-0.2.0");
    f.post("logout", token(&m), json!({}), 200).await;
    let data = f.post("members/cards", token(&admin), query, 200).await;
    assert!(data["members"][0]["client_version"].is_null());
}
