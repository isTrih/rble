use super::*;
use futures_util::StreamExt;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};

const PUBLIC: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HIDDEN: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OTHER: &str = "cccccccccccccccccccccccccccccccc";
fn app_fixture() -> Fixture {
    let f = Fixture::new();
    f.db().execute("INSERT INTO channels(instance,server,channel,native_guard) VALUES(?1,1,0,0),(?2,1,1,1),(?3,1,2,0)",[PUBLIC,HIDDEN,OTHER]).unwrap();
    f
}
fn message(n: u32, text: &str) -> Value {
    json!({"nonce":format!("{n:016x}"),"body":{"text":text}})
}
fn request() -> Value {
    json!({"name":"Game announcer","valid_days":7,"scope":{"channels":[PUBLIC],
        "events":["message.sent","message.withdrawn","voice.joined","account.registered"],
        "capabilities":["read_text","send_messages","send_cards"]}})
}

#[tokio::test]
async fn level_subscriptions_only_observe_actual_level_changes() {
    let f = app_fixture();
    let owner = f.admin().await;
    let member = f.register("climber", SEED, 201).await;
    let admin = token(&owner);
    let bot = f
        .post(
            "admin/bots",
            admin,
            json!({"name":"Levels","valid_days":7,
        "scope":{"events":["profile.level_changed"]}}),
            200,
        )
        .await;
    let path = format!("admin/users/{}", id(&member));
    for body in [
        json!({"xp":15}),
        json!({"level":8}),
        json!({"level":8,"metadata":{"note":"private"}}),
    ] {
        f.call("PATCH", &path, admin, body, 200).await;
    }
    let events = f.get("bot/events", token(&bot), 200).await;
    assert_eq!(events["items"].as_array().unwrap().len(), 1);
    assert_eq!(events["items"][0]["payload"], json!({"member":id(&member)}));
}

#[tokio::test]
async fn bot_tokens_cannot_be_member_sessions_or_elevate_permissions() {
    let f = app_fixture();
    let a = f.admin().await;
    let m = f.register("member", SEED, 201).await;
    f.post("admin/bots", token(&m), request(), 403).await;
    f.get("admin/bots", token(&m), 403).await;
    f.get("admin/extensions", token(&m), 403).await;
    let options = f.get("admin/extensions", token(&a), 200).await;
    assert_eq!(options["channels"].as_array().unwrap().len(), 2);
    assert!(!options.to_string().contains(HIDDEN));
    f.get("bot/me", token(&a), 401).await;
    let mut i = request();
    i["scope"]["channels"] = json!([HIDDEN]);
    f.post("admin/bots", token(&a), i.clone(), 404).await;
    i["scope"]["channels"] = json!([PUBLIC]);
    i["scope"]["capabilities"] = json!(["roles"]);
    f.post("admin/bots", token(&a), i.clone(), 400).await;
    i["scope"]["capabilities"] = json!([]);
    i["scope"]["events"] = json!(["session.created"]);
    f.post("admin/bots", token(&a), i, 400).await;
    let bot = f.post("admin/bots", token(&a), request(), 200).await;
    let b = token(&bot);
    let author = bot["id"].as_i64().unwrap();
    f.get("me", b, 401).await;
    f.post("voice/tickets", b, json!({}), 401).await;
    f.get("admin/bots", b, 401).await;
    f.get("admin/users", b, 401).await;
    f.call(
        "PUT",
        &format!("direct/{author}"),
        token(&m),
        json!({}),
        404,
    )
    .await;
    f.post(
        &format!("admin/users/{author}/enable"),
        token(&a),
        json!({}),
        404,
    )
    .await;
    let list = f.get("admin/bots", token(&a), 200).await;
    assert_eq!(list["items"][0]["id"], author);
    for output in [
        list,
        f.get("admin/audit", token(&a), 200).await,
        f.get("admin/users", token(&a), 200).await,
    ] {
        assert!(!output.to_string().contains(b));
        assert!(!output.to_string().contains("token_digest"));
    }
    let db = f.db();
    assert!(
        !db.prepare("SELECT 1 FROM credentials WHERE account=?")
            .unwrap()
            .exists([author])
            .unwrap()
    );
    assert!(
        db.execute("UPDATE accounts SET disabled=0 WHERE id=?", [author])
            .is_err()
    );
    assert!(
        db.execute("INSERT INTO user_roles VALUES(?,2)", [author])
            .is_err()
    );
    assert_eq!(
        db.query_row(
            "SELECT length(token_digest) FROM extensions WHERE id=?",
            [author],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        64
    );
    let path = format!("admin/bots/{author}");
    let rotate = format!("{path}/rotate");
    let old = f.get("bot/me", b, 200).await;
    assert_eq!(old["revision"], 1);
    let next = f
        .post(
            &rotate,
            token(&a),
            json!({"revision":1,"valid_days":1}),
            200,
        )
        .await;
    f.post(
        &rotate,
        token(&a),
        json!({"revision":1,"valid_days":2}),
        409,
    )
    .await;
    f.get("bot/events", b, 401).await;
    f.get("bot/events", token(&next), 200).await;
    db.execute("UPDATE extensions SET expires_at=1 WHERE id=?", [author])
        .unwrap();
    f.get("bot/events", token(&next), 401).await;
    f.call("DELETE", &path, token(&m), Value::Null, 403).await;
    f.call("DELETE", &path, token(&a), Value::Null, 200).await;
    f.post(
        &rotate,
        token(&a),
        json!({"revision":2,"valid_days":1}),
        404,
    )
    .await;
}

#[tokio::test]
async fn bot_feed_respects_current_channel_access_redaction_and_immutable_author() {
    let f = app_fixture();
    let a = f.admin().await;
    let m = f.register("regular", SEED, 201).await;
    let u = token(&m);
    f.post("channels/0/messages", u, message(1, "prior"), 200)
        .await;
    let bot = f.post("admin/bots", token(&a), request(), 200).await;
    let b = token(&bot);
    let mut scope = request();
    scope["name"] = json!("Read notices");
    scope["scope"]["capabilities"] = json!([]);
    let blind = f.post("admin/bots", token(&a), scope, 200).await;
    f.register("newbie", SEED, 201).await;
    let first = f
        .post("channels/0/messages", u, message(2, "visible"), 200)
        .await;
    f.post("channels/2/messages", u, message(3, "other room"), 200)
        .await;
    let mut card = message(4, "hello");
    card["body"]["card"] = json!({"title":"result","icon":"🎮","fields":[{"label":"队伍","value":"蓝队"}],"url":"https://example.org"});
    f.post("channels/0/messages", u, card.clone(), 403).await;
    let mut send = json!({"instance":PUBLIC,"channel":0,"message":card});
    f.post("bot/messages", token(&blind), send.clone(), 403)
        .await;
    let res = f.post("bot/messages", b, send.clone(), 200).await;
    assert_eq!(f.post("bot/messages", b, send.clone(), 200).await, res);
    let page = f.get("channels/0", u, 200).await;
    let item = page["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["id"] == res["id"])
        .unwrap();
    assert_eq!(item["author"], bot["id"]);
    assert_eq!(item["nickname"], "[Bot] Game announcer");
    assert_eq!(item["content"]["card"]["title"], "result");
    send["message"]["body"]["card"]["url"] = json!("javascript:alert(1)");
    f.post("bot/messages", b, send.clone(), 400).await;
    send["instance"] = json!(OTHER);
    send["channel"] = json!(2);
    f.post("bot/messages", b, send.clone(), 403).await;
    let events = f.get("bot/events?cursor=0", b, 200).await;
    let items = events["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["type"], "account.registered");
    assert_eq!(items[1]["payload"]["text"], "visible");
    let data = events.to_string();
    for key in [
        "bootstrap",
        "prior",
        "other room",
        "hello",
        "device_id",
        "request_id",
        "nickname",
        "token",
    ] {
        assert!(!data.contains(key))
    }
    assert!(
        !f.get("bot/events", token(&blind), 200)
            .await
            .to_string()
            .contains("visible")
    );
    f.call(
        "DELETE",
        &format!("channels/0/messages/{}", first["id"]),
        u,
        Value::Null,
        200,
    )
    .await;
    assert!(
        !f.get("bot/events", b, 200)
            .await
            .to_string()
            .contains("visible")
    );
    f.db()
        .execute(
            "UPDATE channels SET native_guard=1 WHERE instance=?",
            [PUBLIC],
        )
        .unwrap();
    assert_eq!(
        f.get("bot/events", b, 200).await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.db()
        .execute("UPDATE accounts SET disabled=1 WHERE id=?", [id(&a)])
        .unwrap();
    f.get("bot/events", b, 401).await;
}

#[tokio::test]
async fn bot_websocket_replays_then_closes_on_rotation() {
    let f = app_fixture();
    let a = f.admin().await;
    let bot = f.post("admin/bots", token(&a), request(), 200).await;
    f.post("channels/0/messages", token(&a), message(5, "replay"), 200)
        .await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "ws://{}/api/v1/bot/ws?cursor=0",
        listener.local_addr().unwrap()
    );
    let app = f.app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    assert!(connect_async(url.as_str()).await.is_err());
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {}", token(&bot)).parse().unwrap(),
    );
    let (mut ws, _) = connect_async(req).await.expect("internal socket");
    tokio::time::timeout(std::time::Duration::from_secs(5),async {
        assert!(ws.next().await.unwrap().unwrap().to_text().unwrap().contains("ready"));
        assert!(ws.next().await.unwrap().unwrap().to_text().unwrap().contains("replay"));
        f.post(&format!("admin/bots/{}/rotate",bot["id"]),token(&a),json!({"revision":1,"valid_days":2}),200).await;
        assert!(matches!(ws.next().await.unwrap().unwrap(),Message::Close(Some(frame)) if u16::from(frame.code)==4001));
    }).await.unwrap();
    server.abort();
}

use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};

#[tokio::test]
#[ignore = "build both sdk/wasm release examples first"]
async fn sdk_examples_run_on_the_real_host() {
    let f = app_fixture();
    let owner = f.admin().await;
    let worker = tokio::spawn(f.service.clone().run_extensions());
    let fixture = |name: &str, mut manifest: Value| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../sdk/wasm/target/wasm32-unknown-unknown/release/examples")
            .join(format!("{name}.wasm"));
        let bytes = std::fs::read(path).unwrap();
        manifest["version"] = json!("1.0.0");
        manifest["abi"] = json!(1);
        manifest["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
        json!({"name":name,"revision":0,"module":STANDARD.encode(bytes),"manifest":manifest})
    };
    let reward = fixture(
        "welcome",
        json!({"scope":{"events":["account.registered"],
        "capabilities":["profile","key_value"]},"config":{"xp":12}}),
    );
    let filter = fixture(
        "moderation",
        json!({"scope":{"channels":[PUBLIC],"capabilities":["read_text"]},
        "hooks":["before_message_send"],"config":{"blocked":"forbidden"}}),
    );
    for plugin in [reward, filter] {
        f.post("admin/plugins", token(&owner), plugin, 200).await;
    }
    let newcomer = f.register("example", SEED, 201).await;
    wait_for(|| xp(&f.db(), id(&newcomer)) == 12).await;
    f.post(
        "channels/0/messages",
        token(&newcomer),
        message(1, "forbidden"),
        403,
    )
    .await;
    f.post(
        "channels/0/messages",
        token(&newcomer),
        message(2, "welcome"),
        200,
    )
    .await;
    worker.abort();
}

fn wasm(actions: Vec<Value>, output: Value) -> Value {
    use std::fmt::Write;
    let mut source = String::from(
        r#"(module
        (import "rble_v1" "emit" (func $emit (param i32 i32)))
        (memory (export "memory") 2)
        (func (export "rble_alloc") (param i32) (result i32) i32.const 32768)"#,
    );
    let mut code = String::new();
    let mut offset = 64u64;
    for (index, v) in actions.iter().chain([&output]).enumerate() {
        let text = v.to_string();
        let bytes = text
            .bytes()
            .map(|v| format!("\\{v:02x}"))
            .collect::<String>();
        writeln!(source, r#"(data (i32.const {offset}) "{bytes}")"#).unwrap();
        if index < actions.len() {
            writeln!(
                code,
                "i32.const {offset} i32.const {} call $emit",
                text.len()
            )
            .unwrap();
        } else {
            writeln!(code, "i64.const {}", (offset << 32) + text.len() as u64).unwrap();
        }
        offset += text.len() as u64;
    }
    // The warm-up envelope is deliberately shorter than a real event.
    writeln!(
        source,
        r#"(func (export "rble_handle") (param i32 i32) (result i64)
        local.get 1 i32.const 55 i32.lt_u if i64.const 0 return end {code}))"#
    )
    .unwrap();
    let bytes = wat::parse_str(&source).unwrap();
    let hash = format!("{:x}", Sha256::digest(&bytes));
    json!({"name":"Welcome","revision":0,"module":STANDARD.encode(bytes),
        "manifest":{"version":"1.0.0","abi":1,"sha256":hash,
        "scope":{"capabilities":["profile","key_value","metadata"],"events":["account.registered"]}}})
}

async fn wait_for(mut test: impl FnMut() -> bool) {
    tokio::time::timeout(std::time::Duration::from_secs(6), async {
        while !test() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("condition");
}
fn xp(db: &Connection, id: i64) -> i64 {
    db.query_row("SELECT xp FROM accounts WHERE id=?", [id], |r| r.get(0))
        .unwrap()
}

#[tokio::test]
async fn plugin_activation_reload_disabled_interval_and_persistent_progress() {
    let f = app_fixture();
    let a = f.admin().await;
    let u = f.register("Before", SEED, 201).await;
    let worker = tokio::spawn(f.service.clone().run_extensions());
    let mut req = wasm(
        vec![
            json!({"op":"kv","key":"status","value":"ok"}),
            json!({"op":"metadata","value":{"joined":true}}),
            json!({"op":"reward","xp":30,"level":2}),
        ],
        json!({}),
    );
    let path = "admin/plugins";
    f.post(path, token(&u), req.clone(), 403).await;
    f.get(path, token(&u), 403).await;
    let mut invalid = req.clone();
    invalid["manifest"]["sha256"] = json!("0".repeat(64));
    f.post(path, token(&a), invalid.clone(), 400).await;
    let created = f.post(path, token(&a), req.clone(), 200).await;
    let plugin = created["id"].as_i64().unwrap();
    let route = format!("{path}/{plugin}");
    let db = f.db();
    let bob = f.register("During", SEED, 201).await;
    wait_for(|| xp(&db, id(&bob)) == 30).await;
    assert_eq!(xp(&db, id(&u)), 0);
    let data: String = db
        .query_row(
            "SELECT metadata FROM accounts WHERE id=?",
            [id(&bob)],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&data).unwrap()[format!("plugin_{plugin}")]["joined"],
        true
    );
    assert_eq!(
        db.query_row("SELECT state FROM plugins WHERE id=?", [plugin], |r| r
            .get::<_, String>(
            0
        ))
        .unwrap(),
        r#"{"status":"ok"}"#
    );
    let info = f.get(path, token(&a), 200).await;
    assert!(!info.to_string().contains(req["module"].as_str().unwrap()));
    assert_eq!(info["items"][0]["status"]["calls"], 1);
    invalid["revision"] = json!(1);
    f.call("PUT", &route, token(&a), invalid, 400).await;
    let still = f.register("StillWorks", SEED, 201).await;
    wait_for(|| xp(&db, id(&still)) == 30).await;
    f.post(
        &format!("{route}/disable"),
        token(&a),
        json!({"revision":1}),
        200,
    )
    .await;
    let disabled = f.register("Disabled", SEED, 201).await;
    f.post(
        &format!("{route}/enable"),
        token(&a),
        json!({"revision":2}),
        200,
    )
    .await;
    f.post(
        &format!("{route}/reload"),
        token(&a),
        json!({"revision":3}),
        200,
    )
    .await;
    req = wasm(vec![json!({"op":"reward","xp":8})], json!({}));
    req["revision"] = json!(3);
    f.call("PUT", &route, token(&a), req.clone(), 409).await;
    req["revision"] = json!(4);
    f.call("PUT", &route, token(&a), req, 200).await;
    let next = f.register("After", SEED, 201).await;
    wait_for(|| xp(&db, id(&next)) == 8).await;
    assert_eq!(xp(&db, id(&disabled)), 0);
    worker.abort();
    let _ = worker.await;
    let offline = f.register("Backlog", SEED, 201).await;
    assert_eq!(xp(&db, id(&offline)), 0);
    let reopened = Service::open(
        &f.temp.path().join("registry.sqlite"),
        &f.temp.path().join("private"),
        Startup::Existing,
        None,
    )
    .unwrap();
    let replay = tokio::spawn(reopened.run_extensions());
    wait_for(|| xp(&db, id(&offline)) == 8).await;
    assert_eq!(xp(&db, id(&next)), 8);
    assert_eq!(xp(&db, id(&bob)), 30);
    replay.abort();
    f.post(
        &format!("{route}/uninstall"),
        token(&u),
        json!({"revision":5}),
        403,
    )
    .await;
    f.post(
        &format!("{route}/uninstall"),
        token(&a),
        json!({"revision":5}),
        200,
    )
    .await;
    assert_eq!(f.get(path, token(&a), 200).await["items"], json!([]));
    assert!(
        !db.prepare("SELECT 1 FROM plugins")
            .unwrap()
            .exists([])
            .unwrap()
    );
}

#[tokio::test]
async fn plugin_bad_command_rolls_back_entire_event_and_trips_breaker() {
    let f = app_fixture();
    let a = f.admin().await;
    let worker = tokio::spawn(f.service.clone().run_extensions());
    let req = wasm(
        vec![
            json!({"op":"kv","key":"partial","value":true}),
            json!({"op":"reward","xp":90}),
            json!({"op":"role","grant":true,"id":2}),
        ],
        json!({}),
    );
    f.post("admin/plugins", token(&a), req, 200).await;
    let m = f.register("Target", SEED, 201).await;
    let db = f.db();
    wait_for(|| {
        db.query_row("SELECT failures FROM plugins", [], |r| r.get::<_, i64>(0))
            .unwrap()
            == 3
    })
    .await;
    assert_eq!(xp(&db, id(&m)), 0);
    assert!(
        !db.prepare("SELECT 1 FROM user_roles WHERE account=? AND role=2")
            .unwrap()
            .exists([id(&m)])
            .unwrap()
    );
    assert_eq!(
        db.query_row("SELECT state FROM plugins", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "{}"
    );
    let info = f.get("admin/plugins", token(&a), 200).await;
    let item = &info["items"][0];
    assert_eq!(item["status"]["tripped"], true);
    assert_eq!(item["errors"].as_array().unwrap().len(), 3);
    assert!(
        item["errors"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["code"] == "plugin_rejected")
    );
    f.post(
        "channels/0/messages",
        token(&m),
        message(15, "still running"),
        200,
    )
    .await;
    worker.abort();
}

fn hook(hook: &str, output: Value) -> Value {
    let mut req = wasm(vec![], output);
    req["manifest"]["hooks"] = json!([hook]);
    req["manifest"]["scope"] = json!({"channels":[PUBLIC],"capabilities":["read_text"]});
    req
}

#[tokio::test]
async fn synchronous_guards_veto_public_writes_without_seeing_direct_messages_or_granting_access() {
    let f = app_fixture();
    let a = f.admin().await;
    let m = f.register("Writer", SEED, 201).await;
    let (admin, user) = (token(&a), token(&m));
    let p = "admin/plugins";
    let prior = f
        .post("channels/0/messages", user, message(1, "original"), 200)
        .await;
    let mut rule = hook("before_message_send", json!({"allow":false}));
    rule["manifest"]["scope"]["capabilities"] = json!([]);
    f.post(p, admin, rule, 403).await;
    let first = f
        .post(
            p,
            admin,
            hook("before_message_send", json!({"allow":false})),
            200,
        )
        .await;
    let path = format!("{p}/{}", first["id"]);
    let blocked = f
        .post("channels/0/messages", user, message(2, "blocked"), 403)
        .await;
    assert_eq!(blocked["error"], "plugin_denied");
    f.call(
        "PATCH",
        &format!("channels/0/messages/{}", prior["id"]),
        user,
        json!({"text":"edit"}),
        403,
    )
    .await;
    f.post(
        "channels/0/topics",
        user,
        json!({"source":prior["id"],"title":"thread"}),
        403,
    )
    .await;
    f.post("channels/2/messages", user, message(3, "unrelated"), 200)
        .await;
    let pair = f
        .call("PUT", &format!("direct/{}", id(&a)), user, Value::Null, 200)
        .await;
    let dm = format!(
        "channels/{}/messages?instance={}",
        pair["room"]["id"],
        pair["room"]["instance"].as_str().unwrap()
    );
    f.post(&dm, user, message(4, "private"), 200).await;
    assert_eq!(f.get(p, admin, 200).await["items"][0]["status"]["calls"], 3);
    let mut allowed = hook("check_custom_permission", json!({"allow":true}));
    allowed["revision"] = json!(1);
    f.call("PUT", &path, admin, allowed, 200).await;
    f.post("channels/0/messages", user, message(5, "works"), 200)
        .await;
    f.post("channels/1/messages", user, message(6, "guarded"), 409)
        .await;
    f.db()
        .execute(
            "INSERT INTO permission_overrides(scope,resource,subject,subject_id,allow,deny)
        VALUES('channel',0,'user',?,0,512)",
            [id(&m)],
        )
        .unwrap();
    f.post("channels/0/messages", user, message(7, "still denied"), 403)
        .await;
    let mut fail = hook("check_custom_permission", json!({}));
    fail["revision"] = json!(2);
    f.call("PUT", &path, admin, fail, 200).await;
    for n in 9..14 {
        if n == 11 {
            // An old error followed by a recent one must not trip the breaker
            // on the next failure. Count only the rolling minute.
            f.db().execute("UPDATE plugin_errors SET at=unixepoch()-90 WHERE id=(SELECT min(id) FROM plugin_errors)",[]).unwrap();
        }
        let err = f
            .post("channels/0/messages", admin, message(n, "fail closed"), 409)
            .await;
        assert_eq!(err["error"], "plugin_unavailable");
        if n == 11 {
            let status = f.get(p, admin, 200).await["items"][0]["status"].clone();
            assert_eq!(status["failures"], 2);
            assert_eq!(status["tripped"], false);
        }
    }
    assert_eq!(
        f.get(p, admin, 200).await["items"][0]["status"]["tripped"],
        true
    );
    f.post(
        &format!("{path}/disable"),
        admin,
        json!({"revision":3}),
        200,
    )
    .await;
    f.post("channels/0/messages", admin, message(13, "recovered"), 200)
        .await;
}

#[tokio::test]
async fn config_guest_cannot_introduce_unconfirmed_assets_or_unknown_settings() {
    let f = app_fixture();
    let a = f.admin().await;
    let admin = token(&a);
    let p = "admin/plugins";
    let base = f.get("client-config", admin, 200).await;
    let rule = hook(
        "resolve_client_config",
        json!({"settings":{"welcome":"活动开始","colors":{"accent":"#004433"}}}),
    );
    let plugin = f.post(p, admin, rule, 200).await;
    let path = format!("{p}/{}", plugin["id"]);
    let active = f.get("client-config", admin, 200).await;
    assert_eq!(active["settings"]["welcome"], "活动开始");
    assert_ne!(active["checksum"], base["checksum"]);
    let preview = f
        .post(
            "admin/config/preview",
            admin,
            json!({"account":id(&a),"device_id":"Mac01"}),
            200,
        )
        .await;
    assert_eq!(preview["snapshot"], active);
    assert!(preview.get("who").is_none());
    assert_eq!(f.get(p, admin, 200).await["items"][0]["status"]["calls"], 1);
    assert!(
        serde_json::from_value::<rble_protocol::config::Snapshot>(active)
            .unwrap()
            .valid()
    );
    for (idx, settings) in [
        json!({"icon":{"custom_icon_key":"media/icon/unconfirmed.png"}}),
        json!({"microphone_enabled":true}),
        json!({"colors":{"accent":"red"}}),
    ]
    .into_iter()
    .enumerate()
    {
        let mut rule = hook("resolve_client_config", json!({"settings":settings}));
        rule["revision"] = json!(idx + 1);
        f.call("PUT", &path, admin, rule, 200).await;
        assert_eq!(f.get("client-config", admin, 200).await, base);
        assert_eq!(
            f.get(p, admin, 200).await["items"][0]["status"]["failures"],
            1
        );
    }
}

#[tokio::test]
async fn plugin_can_reward_only_whitelisted_non_admin_roles_and_source_scoped_cosmetics() {
    let f = app_fixture();
    let a = f.admin().await;
    let admin = token(&a);
    let worker = tokio::spawn(f.service.clone().run_extensions());
    let role = f
        .post(
            "admin/roles",
            admin,
            json!({"name":"Club","priority":5,"permissions":"256"}),
            200,
        )
        .await["id"]
        .clone();
    let asset = f.post("admin/cosmetics", admin, item("badge"), 200).await["id"].clone();
    let mut module = wasm(
        vec![
            json!({"op":"role","id":role,"grant":true}),
            json!({"op":"cosmetic","id":asset,"grant":true,"seconds":3600}),
        ],
        json!({}),
    );
    module["manifest"]["scope"]["capabilities"] = json!(["roles", "cosmetics"]);
    module["manifest"]["roles"] = json!([2]);
    module["manifest"]["cosmetics"] = json!([asset]);
    f.post("admin/plugins", admin, module.clone(), 403).await;
    module["manifest"]["roles"] = json!([role]);
    let first = f.post("admin/plugins", admin, module, 200).await;
    let db = f.db();
    let u = f.register("Reward", SEED, 201).await;
    wait_for(||db.prepare("SELECT 1 FROM cosmetic_grants WHERE account=? AND source='plugin' AND expires_at>granted_at")
        .unwrap().exists([id(&u)]).unwrap()).await;
    assert!(
        db.prepare("SELECT 1 FROM plugin_roles WHERE account=? AND plugin=?")
            .unwrap()
            .exists([id(&u), first["id"].as_i64().unwrap()])
            .unwrap()
    );
    f.call(
        "PUT",
        &format!("admin/users/{}/roles/{}", id(&u), role),
        admin,
        Value::Null,
        200,
    )
    .await;
    assert!(
        !db.prepare("SELECT 1 FROM plugin_roles WHERE account=?")
            .unwrap()
            .exists([id(&u)])
            .unwrap()
    );
    // All role assignment paths invalidate existing sessions.
    f.get("me", token(&u), 401).await;
    worker.abort();
}

#[tokio::test]
async fn replacing_a_module_cannot_replay_old_events_under_a_new_grant() {
    let f = app_fixture();
    let owner = f.admin().await;
    let a = token(&owner);
    let mut req = wasm(vec![json!({"op":"reward","xp":2})], json!({}));
    let installed = f.post("admin/plugins", a, req.clone(), 200).await;
    let path = format!("admin/plugins/{}", installed["id"]);
    let u = f.register("Pending", SEED, 201).await;
    f.post(&format!("{path}/reload"), a, json!({"revision":1}), 200)
        .await;
    req["revision"] = json!(2);
    req.as_object_mut().unwrap().remove("module");
    f.call("PUT", &path, a, req.clone(), 200).await;
    let worker = tokio::spawn(f.service.clone().run_extensions());
    let db = f.db();
    wait_for(|| xp(&db, id(&u)) == 2).await;
    worker.abort();
    let _ = worker.await;
    let paused = f.register("PreviousScope", SEED, 201).await;
    req["revision"] = json!(3);
    req["manifest"]["scope"]["capabilities"] = json!(["profile"]);
    f.call("PUT", &path, a, req, 200).await;
    let later = f.register("NewScope", SEED, 201).await;
    let worker = tokio::spawn(f.service.clone().run_extensions());
    wait_for(|| xp(&db, id(&later)) == 2).await;
    assert_eq!(xp(&db, id(&paused)), 0);
    assert_eq!(xp(&db, id(&u)), 2);
    worker.abort();
}

#[tokio::test]
async fn veto_covers_bot_cards_and_automatic_messages_before_any_side_effects() {
    let f = app_fixture();
    let owner = f.admin().await;
    let a = token(&owner);
    f.post(
        "admin/plugins",
        a,
        hook("before_message_send", json!({"allow":false})),
        200,
    )
    .await;
    let bot = f.post("admin/bots", a, request(), 200).await;
    let mut post = json!({"channel":0,"instance":PUBLIC,"message":message(1,"macro")});
    post["message"]["body"]["card"] = json!({"title":"Status"});
    assert_eq!(
        f.post("bot/messages", token(&bot), post.clone(), 403).await["error"],
        "plugin_denied"
    );
    let mut guest = wasm(
        vec![
            json!({"op":"reward","xp":14}),
            json!({"op":"send","post":post}),
        ],
        json!({}),
    );
    guest["name"] = json!("System");
    guest["manifest"]["scope"] = json!({"events":["account.registered"],"channels":[PUBLIC],
        "capabilities":["profile","send_messages","send_cards"]});
    f.post("admin/plugins", a, guest, 200).await;
    let worker = tokio::spawn(f.service.clone().run_extensions());
    let bob = f.register("Denied", SEED, 201).await;
    let db = f.db();
    wait_for(|| {
        db.prepare("SELECT 1 FROM plugins WHERE failures>=3 AND error_code='plugin_denied'")
            .unwrap()
            .exists([])
            .unwrap()
    })
    .await;
    assert_eq!(xp(&db, id(&bob)), 0);
    assert_eq!(
        db.query_row("SELECT count(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    worker.abort();
}

#[tokio::test]
async fn only_authorized_wasm_uploads_can_exceed_the_normal_json_limit() {
    let f = app_fixture();
    let admin = f.admin().await;
    let member = f.register("Reader", SEED, 201).await;
    let mut plugin = wasm(vec![], json!({}));
    let mut bytes = STANDARD.decode(plugin["module"].as_str().unwrap()).unwrap();
    // A custom section containing an empty name and 65535 zero bytes.
    bytes.extend([0, 128, 128, 4]);
    bytes.resize(bytes.len() + 65536, 0);
    plugin["module"] = json!(STANDARD.encode(&bytes));
    plugin["manifest"]["sha256"] = json!(format!("{:x}", Sha256::digest(&bytes)));
    f.post("admin/plugins", token(&member), plugin.clone(), 403)
        .await;
    f.post("admin/plugins", token(&admin), plugin.clone(), 200)
        .await;
    f.post("admin/bots", token(&admin), plugin, 413).await;
}
