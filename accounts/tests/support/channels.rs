use super::*;
use rble_accounts::voice;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

const ROOT: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const LOUNGE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const REUSED: &str = "cccccccccccccccccccccccccccccccc";
const ALICE: &str = "11111111111111111111111111111111";
const BOB: &str = "22222222222222222222222222222222";
const PC: &str = "33333333333333333333333333333333";
const OWNER: &str = "44444444444444444444444444444444";

impl Fixture {
    async fn voice_request(&self, data: Value) -> Value {
        let mut sock = UnixStream::connect(self.temp.path().join("bridge"))
            .await
            .unwrap();
        sock.write_all(format!("{data}\n").as_bytes())
            .await
            .unwrap();
        let mut bytes = Vec::new();
        sock.read_to_end(&mut bytes).await.unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }
    async fn bridge(&self) {
        let listener = voice::bind(&self.temp.path().join("bridge")).await.unwrap();
        tokio::spawn(voice::serve(self.service.clone(), listener));
        assert_eq!(
            self.voice_request(
                json!({"op":"catalog","server":1,"removed":false,"channels":[
            {"id":0,"instance":ROOT,"name":"Root"},{"id":1,"instance":LOUNGE,"name":"Lobby"}]})
            )
            .await["ok"],
            true
        );
    }
    async fn connect(&self, user: &Value, key: &str) -> Value {
        let ticket = self
            .post("voice/tickets", token(user), json!({}), 200)
            .await;
        let reply = self
            .voice_request(json!({"op":"authenticate","server":1,"connection":key,
            "username":user["user"]["username"],"password":ticket["ticket"]}))
            .await;
        assert_eq!(reply["ok"], true);
        reply
    }
    async fn presence(&self, key: &str, seq: i64, instance: &str, text: bool) -> bool {
        let channel = if instance == ROOT { 0 } else { 1 };
        self.voice_request(
            json!({"op":"refresh","server":1,"connections":[{"connection":key,"sequence":seq,
            "channel":channel,"instance":instance,"text":text}]}),
        )
        .await["live"]
            == json!([key])
    }
    async fn admit(&self, user: &Value, key: &str, instance: &str) {
        self.connect(user, key).await;
        assert!(self.presence(key, 1, instance, true).await);
    }
}
fn draft(n: u32, text: &str) -> Value {
    json!({"nonce":format!("{n:016x}"),"body":{"text":text}})
}

#[tokio::test]
async fn one_voice_device_ordered_membership_acl_and_directory() {
    let f = Fixture::new();
    f.bridge().await;
    let admin = f.admin().await;
    let u = f.register("alice", SEED, 201).await;
    let pc = f.login("alice", PW, 200).await;
    let a = token(&admin);
    let m = token(&u);
    f.get("channels/0", m, 409).await;
    f.post("channels/0/messages", m, draft(0, "no voice"), 409)
        .await;
    let layout = json!({"revision":1,"default_channel":LOUNGE,"sections":[{"title":"常用","channels":[LOUNGE,ROOT]},{"title":"比赛","channels":[]}]});
    f.call("PUT", "admin/channels/layout", m, layout.clone(), 403)
        .await;
    f.call(
        "PUT",
        "admin/channels/layout",
        a,
        json!({"revision":1,"default_channel":"常用","sections":[]}),
        400,
    )
    .await;
    f.call(
        "PUT",
        "admin/channels/layout",
        a,
        json!({"revision":1,"sections":[{"title":"x","channels":[ROOT,ROOT]}]}),
        400,
    )
    .await;
    f.call("PUT", "admin/channels/layout", a, layout.clone(), 200)
        .await;
    f.call("PUT", "admin/channels/layout", a, layout, 409).await;
    assert_eq!(f.connect(&u, ALICE).await["default_channel"], LOUNGE);
    f.get("channels/0", m, 409).await;
    assert!(f.presence(ALICE, 1, ROOT, true).await);
    let dir = f.get("channels", m, 200).await;
    assert_eq!(dir["layout"]["sections"][0]["title"], "常用");
    assert_eq!(dir["channels"].as_array().unwrap().len(), 2);
    f.get("channels/0", m, 200).await;
    f.get("channels/0", token(&pc), 409).await;
    f.get("channels/1", m, 409).await;
    assert!(f.presence(ALICE, 3, LOUNGE, false).await);
    assert!(f.presence(ALICE, 2, ROOT, true).await);
    f.get("channels/0", m, 409).await;
    assert_eq!(f.get("channels/1", m, 200).await["access"]["send"], false);
    f.post(
        "channels/1/messages",
        m,
        draft(1, "blocked by native ACL"),
        403,
    )
    .await;
    f.connect(&pc, PC).await;
    f.get("channels/1", m, 200).await;
    assert!(f.presence(PC, 1, ROOT, true).await);
    assert!(!f.presence(ALICE, 4, LOUNGE, true).await);
    f.get("channels/1", m, 409).await;
    let p = token(&pc);
    f.post("channels/0/messages", p, draft(2, "hello"), 200)
        .await;
    f.call("PUT","admin/overrides",a,json!({"scope":"channel","resource":0,"subject":"user","subject_id":id(&u),"allow":"0","deny":"512"}),200).await;
    f.post(
        "channels/0/messages",
        p,
        draft(3, "denied by override"),
        403,
    )
    .await;
    f.call("PUT","admin/overrides",a,json!({"scope":"channel","resource":0,"subject":"user","subject_id":id(&u),"allow":"0","deny":"256"}),200).await;
    f.get("channels/0", p, 403).await;
    f.db()
        .execute("UPDATE voice_sessions SET last_seen=last_seen-8", [])
        .unwrap();
    f.get("channels/0", p, 409).await;
}

#[tokio::test]
async fn cards_shared_pins_edits_quotes_and_withdrawal_are_channel_scoped() {
    let f = Fixture::new();
    f.bridge().await;
    let admin = f.admin().await;
    let user = f.register("alice", SEED, 201).await;
    let other = f.register("bobby", SEED, 201).await;
    f.admit(&admin, OWNER, ROOT).await;
    f.admit(&user, ALICE, ROOT).await;
    f.admit(&other, BOB, LOUNGE).await;
    let (a, u, b) = (token(&admin), token(&user), token(&other));
    let path = "channels/0/messages";
    let mut first = draft(1, "**hello** ~~there~~");
    first["body"]["card"] = json!({"title":"比赛通知","icon":"🎮","fields":[{"label":"队伍","value":"蓝队"}],"url":"https://example.org"});
    let original = f.post(path, u, first.clone(), 200).await;
    assert_eq!(f.post(path, u, first.clone(), 200).await, original);
    first["body"]["card"]["actions"] = json!([{"action_id":"run"}]);
    f.post(path, u, first, 400).await;
    let msg = format!("{path}/{}", original["id"]);
    let pin = format!("{msg}/pin");
    f.call("PUT", &pin, u, Value::Null, 403).await;
    f.call("PUT", &pin, a, Value::Null, 200).await;
    f.call("PUT", &pin, a, Value::Null, 200).await;
    let state = f.get("channels/0", u, 200).await;
    assert_eq!(state["messages"].as_array().unwrap().len(), 1);
    assert_eq!(state["pins"][0]["content"]["runs"][0]["bold"], true);
    assert_eq!(state["pins"][0]["content"]["card"]["title"], "比赛通知");
    let mut quote = draft(2, "**收到**");
    quote["reply_to"] = original["id"].clone();
    f.post("channels/1/messages", b, quote.clone(), 404).await;
    f.post(path, a, quote, 200).await;
    let reply = f.get("channels/0", u, 200).await;
    assert_eq!(reply["messages"][1]["quote"]["summary"], "比赛通知");
    f.call(
        "PATCH",
        &msg,
        a,
        json!({"text":"admin cannot impersonate"}),
        403,
    )
    .await;
    f.call("PATCH", &msg, u, json!({"text":"*changed*"}), 200)
        .await;
    let delta = f
        .get(&format!("channels/0?since={}", reply["revision"]), u, 200)
        .await;
    assert_eq!(delta["delta"], true);
    assert_eq!(delta["messages"][1]["quote"]["summary"], "changed");
    f.call("DELETE", &pin, a, Value::Null, 200).await;
    assert_eq!(f.get("channels/0", u, 200).await["pins"], json!([]));
    f.call("PUT", &pin, a, Value::Null, 200).await;
    f.call("DELETE", &msg, a, Value::Null, 200).await;
    let after = f.get("channels/0", u, 200).await;
    assert_eq!(after["pins"], json!([]));
    assert!(after["messages"][0]["content"].is_null());
    assert!(after["messages"][1]["quote"]["summary"].is_null());
    assert!(!after.to_string().contains("changed"));
    assert!(
        !f.db()
            .prepare(
                "SELECT 1 FROM outbox WHERE payload LIKE '%比赛通知%' OR payload LIKE '%changed%'"
            )
            .unwrap()
            .exists([])
            .unwrap()
    );
}

#[tokio::test]
async fn pure_voice_and_reused_channel_numbers_cannot_leak_history() {
    let f = Fixture::new();
    f.bridge().await;
    let admin = f.admin().await;
    let u = f.register("alice", SEED, 201).await;
    f.admit(&u, ALICE, LOUNGE).await;
    let (a, m) = (token(&admin), token(&u));
    f.post("channels/1/messages", m, draft(1, "confidential"), 200)
        .await;
    let path = format!("admin/channels/{LOUNGE}");
    let profile = json!({"revision":1,"nickname":"大厅","avatar":"🎮","mode":"voice_only","announcement":"集合","description":"说明"});
    f.call("PUT", &path, m, profile.clone(), 403).await;
    f.call("PUT", &path, a, profile.clone(), 200).await;
    f.call("PUT", &path, a, profile, 409).await;
    let state = f.get("channels/1", m, 200).await;
    assert_eq!(state["channel"]["profile"]["avatar"], "🎮");
    assert_eq!(state["messages"], json!([]));
    assert_eq!(state["access"]["send"], false);
    f.post("channels/1/messages", m, draft(2, "secret"), 409)
        .await;
    f.call("PUT", "channels/1/messages/1/pin", m, Value::Null, 409)
        .await;
    f.voice_request(json!({"op":"catalog","server":1,"removed":false,"channels":[{"id":1,"instance":REUSED,"name":"New"}]})).await;
    f.get("channels/1", m, 409).await;
    assert!(f.presence(ALICE, 2, REUSED, true).await);
    let new = f.get("channels/1", m, 200).await;
    assert_eq!(new["messages"], json!([]));
    assert_eq!(new["access"]["send"], true);
    assert_eq!(new["channel"]["profile"]["nickname"], "");
    f.get(&path, a, 404).await;
}

#[tokio::test]
async fn websocket_invalidations_only_reach_the_active_channel_and_never_carry_text() {
    use futures_util::StreamExt;
    use tokio::time::{Duration, timeout};
    use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
    let f = Fixture::new();
    f.bridge().await;
    let u = f.register("alice", SEED, 201).await;
    let v = f.register("bobby", SEED, 201).await;
    let other = f.login("alice", PW, 200).await;
    f.admit(&u, ALICE, ROOT).await;
    f.admit(&v, BOB, LOUNGE).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/api/v1/ws", listener.local_addr().unwrap());
    let app = f.app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let open = async |member: &Value| {
        let mut req = url.as_str().into_client_request().unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", token(member)).parse().unwrap(),
        );
        let (mut sock, _) = connect_async(req).await.unwrap();
        assert!(
            sock.next()
                .await
                .unwrap()
                .unwrap()
                .to_text()
                .unwrap()
                .contains("ready")
        );
        sock
    };
    let (mut active, mut different, mut inactive) = tokio::join!(open(&u), open(&v), open(&other));
    f.post(
        "channels/0/messages",
        token(&u),
        draft(1, "test-content-only"),
        200,
    )
    .await;
    let evt = timeout(Duration::from_secs(3), active.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let raw = evt.to_text().unwrap();
    assert!(raw.contains("message.sent") && !raw.contains("test-content-only"));
    let timeout_short = Duration::from_millis(150);
    assert!(timeout(timeout_short, different.next()).await.is_err());
    assert!(timeout(timeout_short, inactive.next()).await.is_err());
    f.presence(BOB, 2, ROOT, true).await;
    f.post(
        "channels/0/messages",
        token(&u),
        draft(2, "next message"),
        200,
    )
    .await;
    timeout(Duration::from_secs(2), async {
        while !different
            .next()
            .await
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap()
            .contains("message.sent")
        {}
    })
    .await
    .unwrap();
    server.abort();
}

#[tokio::test]
async fn appearance_refresh_is_public_only_in_the_current_room_even_on_replay() {
    use futures_util::StreamExt;
    use tokio::time::{Duration, timeout};
    use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};
    let f = Fixture::new();
    f.bridge().await;
    let admin = f.admin().await;
    let author = f.register("alice", SEED, 201).await;
    let listener = f.register("bobby", SEED, 201).await;
    let idle = f.login("bobby", PW, 200).await;
    f.admit(&author, ALICE, LOUNGE).await;
    f.admit(&listener, BOB, LOUNGE).await;
    let (a, m) = (token(&admin), token(&author));
    let cursor: i64 = f
        .db()
        .query_row("SELECT max(cursor) FROM outbox", [], |r| r.get(0))
        .unwrap();
    let title = f.post("admin/cosmetics", a, item("title"), 200).await;
    let grant = f
        .post(
            &format!("admin/users/{}/grants", id(&author)),
            a,
            json!({"cosmetic_id":title["id"]}),
            200,
        )
        .await;
    let wear = json!({"grant_ids":[grant["id"]]});
    for _ in 0..2 {
        f.call("PUT", "me/equipment", m, wear.clone(), 200).await;
    }
    f.post(
        "channels/1/messages",
        m,
        draft(1, "private transcript"),
        200,
    )
    .await;
    let state = f.get("channels/1", token(&listener), 200).await;
    assert_eq!(
        state["messages"][0]["equipment"]["title"][0]["label"],
        "早期成员"
    );
    assert!(!state.to_string().contains("grant_id"));
    f.call("PUT",&format!("admin/channels/{LOUNGE}"),a,
        json!({"revision":1,"nickname":"休息","avatar":"","mode":"voice_only","announcement":"","description":""}),200).await;

    let endpoint = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "ws://{}/api/v1/ws?cursor={cursor}",
        endpoint.local_addr().unwrap()
    );
    let app = f.app.clone();
    let server = tokio::spawn(async move { axum::serve(endpoint, app).await.unwrap() });
    let open = async |member: &Value| {
        let mut req = url.as_str().into_client_request().unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {}", token(member)).parse().unwrap(),
        );
        let (mut ws, _) = connect_async(req).await.unwrap();
        let ready = ws.next().await.unwrap().unwrap();
        assert!(ready.to_text().unwrap().contains("ready"));
        ws
    };
    let (mut active, mut absent) = tokio::join!(open(&listener), open(&idle));
    f.call(
        "DELETE",
        &format!("admin/grants/{}", grant["id"]),
        a,
        Value::Null,
        200,
    )
    .await;
    // One public change for actual wear, one for revoke. The grant and
    // repeated identical loadout must produce no extra room notification.
    let mut revisions = Vec::new();
    let mut directory = false;
    timeout(Duration::from_secs(3), async {
        while revisions.len() < 2 || !directory {
            let packet = active.next().await.unwrap().unwrap();
            let msg: Value = serde_json::from_str(packet.to_text().unwrap()).unwrap();
            match msg["type"].as_str() {
                Some("directory.changed") => directory = true,
                Some("appearance.changed") => {
                    assert_eq!(msg["aggregate_id"], id(&author));
                    assert_eq!(msg["payload"], json!({}));
                    assert!(!msg.to_string().contains("早期成员"));
                    revisions.push(msg["aggregate_revision"].as_i64().unwrap());
                }
                _ => panic!("unrelated event in a voice-only room"),
            }
        }
    })
    .await
    .unwrap();
    assert!(revisions[1] > revisions[0]);
    let first = timeout(Duration::from_secs(2), absent.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(first.to_text().unwrap().contains("directory.changed"));
    for ws in [&mut active, &mut absent] {
        assert!(
            timeout(Duration::from_millis(120), ws.next())
                .await
                .is_err()
        );
    }
    assert!(f.presence(BOB, 2, ROOT, true).await);
    let moved = timeout(Duration::from_secs(2), active.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let moved: Value = serde_json::from_str(moved.to_text().unwrap()).unwrap();
    assert_eq!(moved["type"], "voice.channel_changed");
    f.call("PATCH", "me", m, json!({"nickname":"新昵称"}), 200)
        .await;
    assert!(
        timeout(Duration::from_millis(120), active.next())
            .await
            .is_err()
    );
    server.abort();
}

#[tokio::test]
async fn history_pagination_recovery_and_public_pin_cap() {
    let f = Fixture::new();
    f.bridge().await;
    let admin = f.admin().await;
    let a = token(&admin);
    f.admit(&admin, OWNER, ROOT).await;
    for n in 1..=40 {
        f.post("channels/0/messages", a, draft(n, "page"), 200)
            .await;
        if n <= 13 {
            f.call(
                "PUT",
                &format!("channels/0/messages/{n}/pin"),
                a,
                Value::Null,
                if n == 13 { 409 } else { 200 },
            )
            .await;
        }
    }
    let first = f.get("channels/0?since=1", a, 200).await;
    assert_eq!(first["delta"], false);
    assert_eq!(first["pins"].as_array().unwrap().len(), 12);
    assert_eq!(first["messages"][0]["id"], 9);
    let older = f
        .get(&format!("channels/0?before={}", first["before"]), a, 200)
        .await;
    assert_eq!(older["messages"].as_array().unwrap().len(), 8);
    assert!(older["before"].is_null());
    f.get("channels/0?before=0", a, 400).await;
    f.get("channels/0?since=1&before=2", a, 400).await;
}

#[tokio::test]
async fn media_grants_follow_active_voice_and_effective_upload_policy() {
    let f = super::media::setup(super::media::config(1024));
    f.bridge().await;
    let owner = f.admin().await;
    let member = f.register("uploader", SEED, 201).await;
    let (a, m) = (token(&owner), token(&member));
    let image = super::media::file(b"small");
    let input = json!({"purpose":"image","channel":ROOT,"primary":image,"variant":image});
    f.post("media/uploads", m, input.clone(), 409).await;
    f.admit(&member, ALICE, ROOT).await;
    f.post("media/uploads", m, input.clone(), 403).await;
    let policy = |allow: &str, deny: &str| json!({"scope":"channel","resource":0,"subject":"user","subject_id":id(&member),"allow":allow,"deny":deny});
    f.call("PUT", "admin/overrides", a, policy("2048", "0"), 200)
        .await;
    let ticket = f.post("media/uploads", m, input.clone(), 201).await;
    let confirm = format!("media/uploads/{}/confirm", ticket["id"]);
    f.post(
        "media/uploads",
        m,
        json!({"purpose":"avatar","primary":image}),
        403,
    )
    .await;
    f.call("PUT", "admin/overrides", a, policy("0", "2048"), 200)
        .await;
    f.post(&confirm, m, json!({}), 403).await;
    f.call("PUT", "admin/overrides", a, policy("2048", "0"), 200)
        .await;
    assert!(f.presence(ALICE, 2, LOUNGE, true).await);
    f.post(&confirm, m, json!({}), 409).await;
    f.post("media/uploads", m, input, 409).await;
    f.post(
        &format!("admin/users/{}/disable", id(&member)),
        a,
        json!({}),
        200,
    )
    .await;
    f.post(&confirm, m, json!({}), 401).await;
    assert_eq!(
        f.db()
            .query_row("SELECT max(attempt) FROM upload_intents", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn attachments_require_the_real_publisher_room_and_an_active_post() {
    let f = super::media::setup(super::media::config(1024));
    f.bridge().await;
    let admin = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bobby", SEED, 201).await;
    f.admit(&admin, OWNER, ROOT).await;
    f.admit(&alice, ALICE, ROOT).await;
    f.admit(&bob, BOB, LOUNGE).await;
    let (a, m, b) = (token(&admin), token(&alice), token(&bob));
    let path = "channels/0/messages";
    let post = |n, items: Value| {
        let mut msg = draft(n, "");
        msg["body"]["attachments"] = items;
        msg
    };
    let external = json!({"kind":"external_image","url":"https://cdn.invalid/photo.webp"});
    f.post(path, m, post(1, json!([external])), 403).await;
    assert_eq!(f.get("channels/0", m, 200).await["access"]["upload"], false);
    let allow = json!({"scope":"channel","resource":0,"subject":"user","subject_id":id(&alice),"allow":"2048","deny":"0"});
    f.call("PUT", "admin/overrides", a, allow, 200).await;
    for url in [
        "data:image/png;base64,AAAA",
        "file:///tmp/example",
        "https://user@cdn.invalid/p",
        "javascript:void(0)",
    ] {
        f.post(
            path,
            m,
            post(1, json!([{"kind":"external_image","url":url}])),
            400,
        )
        .await;
    }
    f.post(path, m, post(1, json!([external, external])), 400)
        .await;
    let image = super::media::file(b"preview");
    let upload = f
        .post(
            "media/uploads",
            m,
            json!({"purpose":"image","channel":ROOT,"primary":image,"variant":image}),
            201,
        )
        .await;
    let uid = upload["id"].as_i64().unwrap();
    let file = json!({"kind":"image","upload_id":uid});
    let media = format!("media/{uid}");
    f.post(path, m, post(1, json!([file])), 404).await;
    // Confirmation behavior is covered by the real S3 fixture. Seed only the
    // post-confirmation state needed for these membership and moderation checks.
    let db = f.db();
    db.execute(
        "UPDATE upload_intents SET state='confirmed',confirmed_at=unixepoch() WHERE id=?",
        [uid],
    )
    .unwrap();
    for part in ["primary", "thumbnail"] {
        db.execute(
            "INSERT INTO media_objects VALUES(?1,?2,'media/object/'||?2,'etag')",
            rusqlite::params![uid, part],
        )
        .unwrap();
    }
    f.post(path, a, post(1, json!([file])), 404).await;
    f.post(
        path,
        m,
        post(1, json!([{"kind":"video","upload_id":uid}])),
        404,
    )
    .await;
    assert!(
        f.get("channels/0", m, 200).await["messages"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let key = f.post(path, m, post(1, json!([file])), 200).await["id"].clone();
    let msg = format!("{path}/{key}");
    f.get(&media, b, 404).await;
    assert!(f.presence(BOB, 2, ROOT, true).await);
    assert_eq!(f.get(&media, b, 200).await["id"], uid);
    f.call("PATCH", &msg, m, json!({"text":"caption"}), 200)
        .await;
    let page = f.get("channels/0", b, 200).await;
    assert_eq!(page["messages"][0]["content"]["attachments"], json!([file]));
    f.call(
        "PATCH",
        &msg,
        m,
        json!({"text":"invalid","attachments":[{"kind":"image","upload_id":uid+1}]}),
        404,
    )
    .await;
    f.get(&media, b, 200).await;
    f.call("DELETE", &msg, m, Value::Null, 200).await;
    f.get(&media, b, 404).await;
    let second = f.post(path, m, post(2, json!([file])), 200).await;
    let mut reply = draft(3, "quote");
    reply["reply_to"] = second["id"].clone();
    f.post(path, b, reply, 200).await;
    f.post(path, m, post(4, json!([file, external])), 200).await;
    let before = f.get("channels/0", b, 200).await;
    assert_eq!(before["messages"][2]["quote"]["summary"], "[图片]");
    f.call("DELETE", &format!("admin/{media}"), a, Value::Null, 200)
        .await;
    f.get(&media, b, 404).await;
    let delta = f
        .get(&format!("channels/0?since={}", before["revision"]), b, 200)
        .await;
    assert_eq!(delta["messages"][0]["content"]["attachments"], json!([]));
    assert_eq!(delta["messages"][1]["quote"]["summary"], "[附件已撤下]");
    assert_eq!(
        delta["messages"][2]["content"]["attachments"],
        json!([external])
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM message_uploads", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
