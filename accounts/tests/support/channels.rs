use super::*;
use rble_accounts::voice;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
};

#[path = "group_admin.rs"]
mod group_admin;

#[path = "files.rs"]
mod files;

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
async fn moderation_restricts_voice_without_revoking_device_or_overriding_owner() {
    let f = Fixture::new();
    f.bridge().await;
    let admin = f.admin().await;
    let user = f.register("alice", SEED, 201).await;
    f.public_catalog().await;
    let path = format!("admin/users/{}/voice-mute", id(&user));
    let mute = json!({"muted":true});
    f.call("PUT", &path, token(&user), mute.clone(), 403).await;
    f.call(
        "PUT",
        &format!("admin/users/{}/voice-mute", id(&admin)),
        token(&admin),
        mute.clone(),
        409,
    )
    .await;
    f.admit(&user, ALICE, ROOT).await;
    let member = |view: Value| view["previews"][ROOT]["members"][0].clone();
    assert_eq!(
        member(f.get("community", token(&admin), 200).await)["managed_mute"],
        false
    );
    assert!(
        member(f.get("community", token(&user), 200).await)
            .get("managed_mute")
            .is_none()
    );
    let refresh = json!({"op":"refresh","server":1,"connections":[{"connection":ALICE,"sequence":2,
          "channel":0,"instance":ROOT,"text":true}]});
    for _ in 0..2 {
        f.call("PUT", &path, token(&admin), mute.clone(), 200).await;
    }
    let users = f
        .get(&format!("admin/users?q={}", id(&user)), token(&admin), 200)
        .await;
    assert_eq!(users["users"][0]["voice_muted"], true);
    assert_eq!(
        member(f.get("community", token(&admin), 200).await)["managed_mute"],
        true
    );
    assert!(
        member(f.get("community", token(&user), 200).await)
            .get("managed_mute")
            .is_none()
    );
    assert_eq!(users["users"][0]["can_voice_mute"], true);
    let reply = f.voice_request(refresh.clone()).await;
    assert_eq!(reply["live"], json!([ALICE]));
    assert_eq!(reply["muted"], json!([ALICE]));
    assert_eq!(f.connect(&user, PC).await["voice_muted"], true);
    f.call("PUT", &path, token(&admin), json!({"muted":false}), 200)
        .await;
    assert_eq!(f.voice_request(refresh).await["muted"], json!([]));
    assert!(f.presence(PC, 1, ROOT, true).await);
    assert_eq!(
        f.db()
            .query_row(
                "SELECT count(*) FROM audit_log WHERE action IN ('voice.muted','voice.unmuted')",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    f.call("PUT", &path, token(&admin), mute.clone(), 200).await;
    f.post(
        &format!("admin/users/{}/promote", id(&user)),
        token(&admin),
        json!({}),
        200,
    )
    .await;
    f.call("PUT", &path, token(&admin), mute, 403).await;
    assert_eq!(
        f.db()
            .query_row("SELECT count(*) FROM voice_mutes", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn watch_handoff_is_explicit_and_bound_to_the_observed_call() {
    let f = Fixture::new();
    f.bridge().await;
    let user = f.register("alice", SEED, 201).await;
    let watch = f
        .post(
            "login",
            "",
            json!({"username":"alice","password":PW,"remember":true,
        "device":{"device_id":"separate-watch","platform":"watchos","app_version":"0.2.0"}}),
            200,
        )
        .await;
    let pc = f.login("alice", PW, 200).await;
    let m = token(&watch);
    f.admit(&user, ALICE, ROOT).await;
    f.post("voice/tickets", m, json!({"instance":LOUNGE}), 409)
        .await;
    assert!(f.presence(ALICE, 2, ROOT, true).await);
    let ticket = f
        .post(
            "voice/tickets",
            m,
            json!({"instance":LOUNGE,"takeover":true}),
            200,
        )
        .await;
    f.admit(&pc, PC, ROOT).await;
    let failed = f
        .voice_request(json!({"op":"authenticate","server":1,"connection":BOB,
        "username":"alice","password":ticket["ticket"]}))
        .await;
    assert_ne!(failed["ok"], true);
    assert!(f.presence(PC, 2, ROOT, true).await);
    let new = f
        .post(
            "voice/tickets",
            m,
            json!({"instance":LOUNGE,"takeover":true}),
            200,
        )
        .await;
    let accepted = f
        .voice_request(json!({"op":"authenticate","server":1,"connection":BOB,
        "username":"alice","password":new["ticket"]}))
        .await;
    assert_eq!(accepted["strict_channel"], true);
    assert_eq!(accepted["default_channel"], LOUNGE);
    assert!(f.presence(PC, 3, ROOT, true).await);
    assert!(f.presence(BOB, 1, LOUNGE, true).await);
    assert!(!f.presence(PC, 4, ROOT, true).await);
    assert_eq!(
        f.db()
            .query_row("SELECT count(*) FROM voice_ticket_routes", [], |r| r
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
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
async fn markdown_from_desktop_roundtrips_through_send_and_edit() {
    let f = Fixture::new();
    f.bridge().await;
    let admin = f.admin().await;
    f.admit(&admin, OWNER, ROOT).await;
    let a = token(&admin);
    let path = "channels/0/messages";
    for (n, text) in ["# xxx", "**xxx**", "# **xxx**"].into_iter().enumerate() {
        f.post(path, a, draft(n as u32 + 1, text), 200).await;
    }
    let state = f.get("channels/0", a, 200).await;
    let messages = state["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    for message in messages {
        assert_eq!(
            message["content"]["runs"],
            json!([{"text":"xxx","bold":true}])
        );
    }
    let msg = format!("{path}/{}", messages[0]["id"]);
    f.call(
        "PATCH",
        &msg,
        a,
        json!({"text":"# 标题\r\n正文 **加粗**"}),
        200,
    )
    .await;
    let state = f.get("channels/0", a, 200).await;
    let body = &state["messages"][0]["content"];
    assert_eq!(body["text"], "# 标题\n正文 **加粗**");
    assert_eq!(body["runs"][0]["bold"], true);
    assert_eq!(body["runs"][2]["text"], "正文 ");
    assert_eq!(body["runs"][3]["bold"], true);
    for (text, error) in [
        ("x".repeat(4001), "message_too_long"),
        ("**x** ".repeat(200), "message_too_complex"),
        ("# <script>x</script>".into(), "unsupported_format"),
        ("# [bad](javascript:x)".into(), "invalid_link"),
    ] {
        assert_eq!(
            f.call("PATCH", &msg, a, json!({"text":text}), 400).await["error"],
            error
        );
    }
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
    f.post(path, u, first.clone(), 403).await;
    f.post(path, a, first.clone(), 403).await;
    let card = first["body"]["card"].take();
    let original = f.post(path, u, first.clone(), 200).await;
    assert_eq!(f.post(path, u, first.clone(), 200).await, original);
    first["body"]["card"] = card.clone();
    first["body"]["card"]["actions"] = json!([{"action_id":"run"}]);
    f.post(path, u, first, 400).await;
    let msg = format!("{path}/{}", original["id"]);
    f.call("PATCH", &msg, u, json!({"text":"test","card":card}), 403)
        .await;
    // Retain the pre-migration content reader for legacy and application cards.
    f.db().execute("UPDATE messages SET content=json_set(content,'$.card',json(?)),summary='比赛通知' WHERE id=?",
       rusqlite::params![card.to_string(),original["id"].as_i64().unwrap()]).unwrap();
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
    f.call(
        "PATCH",
        &msg,
        u,
        json!({"text":"remove card by omission"}),
        403,
    )
    .await;
    // Restore a plain historical message for the quote/delta assertions.
    f.db()
        .execute(
            "UPDATE messages SET content=json_remove(content,'$.card') WHERE id=?",
            [original["id"].as_i64().unwrap()],
        )
        .unwrap();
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
        draft(2, &format!("next message @{{member:{}}}", id(&v))),
        200,
    )
    .await;
    for (member, expected) in [(&mut different, true), (&mut active, false)] {
        let payload = timeout(Duration::from_secs(2), async {
            loop {
                let evt = member.next().await.unwrap().unwrap();
                let raw = evt.to_text().unwrap();
                assert!(!raw.contains("next message"));
                let data: Value = serde_json::from_str(raw).unwrap();
                if data["type"] == "message.sent" {
                    break data["payload"].clone();
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(payload["mentioned"] == true, expected);
        assert_eq!(payload["instance"] == ROOT, expected);
    }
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
    let refresh = timeout(Duration::from_secs(2), active.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(refresh.to_text().unwrap().contains("presence.changed"));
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
    assert_eq!(f.get("channels/0", m, 200).await["access"]["upload"], true);
    f.post("media/uploads", m, input.clone(), 201).await;
    f.call(
        "PUT",
        "admin/roles/1",
        a,
        json!({"name":"Member","priority":0,"permissions":"1793"}),
        200,
    )
    .await;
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
    f.call(
        "PUT",
        "admin/overrides",
        a,
        json!({"scope":"channel","resource":0,"subject":"user",
        "subject_id":id(&alice),"allow":"0","deny":"2048"}),
        200,
    )
    .await;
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
    let mut image = super::media::file(b"preview");
    image["width"] = json!(1280);
    image["height"] = json!(720);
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
    let sizes = json!([{"upload_id":uid,"width":1280,"height":720}]);
    assert_eq!(page["messages"][0]["content"]["image_sizes"], sizes);
    f.call("PUT", &format!("{msg}/pin"), a, Value::Null, 200)
        .await;
    let fresh = f
        .get(&format!("channels/0?since={}", page["revision"]), b, 200)
        .await;
    assert_eq!(fresh["messages"][0]["content"]["image_sizes"], sizes);
    assert_eq!(fresh["pins"][0]["content"]["image_sizes"], sizes);
    let mut forged = post(7, json!([file]));
    forged["body"]["image_sizes"] = sizes.clone();
    f.post(path, m, forged, 400).await;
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
    assert_eq!(before["messages"][3]["content"]["image_sizes"], sizes);
    assert!(
        before["messages"][2]["content"]
            .get("image_sizes")
            .is_none()
    );
    f.call("DELETE", &format!("admin/{media}"), a, Value::Null, 200)
        .await;
    f.get(&media, b, 404).await;
    let delta = f
        .get(&format!("channels/0?since={}", before["revision"]), b, 200)
        .await;
    assert_eq!(delta["messages"][0]["content"]["attachments"], json!([]));
    assert!(
        delta["messages"]
            .as_array()
            .unwrap()
            .iter()
            .all(|m| m["content"].get("image_sizes").is_none())
    );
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

impl Fixture {
    async fn public_catalog(&self) {
        let reply = self
            .voice_request(
                json!({"op":"catalog","server":1,"removed":false,"channels":[
            {"id":0,"instance":ROOT,"name":"Root","native_guard":false},
            {"id":1,"instance":LOUNGE,"name":"Lobby","native_guard":false}]}),
            )
            .await;
        assert_eq!(reply["ok"], true);
    }
}

#[tokio::test]
async fn message_and_voice_platforms_follow_their_own_sessions() {
    let f = Fixture::new();
    f.bridge().await;
    let mac = f.register("alice", SEED, 201).await;
    let pc = f.login("alice", PW, 200).await;
    f.admit(&mac, ALICE, ROOT).await;
    f.public_catalog().await;
    let target = format!("channels/0/messages?instance={ROOT}");
    let get = format!("channels/0?instance={ROOT}");
    let mut forged = draft(0, "spoofed");
    forged["platform"] = json!("android");
    f.post(&target, token(&pc), forged, 400).await;
    let first = f.post(&target, token(&pc), draft(1, "desktop"), 200).await;
    let sent = f.post(&target, token(&mac), draft(2, "laptop"), 200).await;
    let edit = format!("channels/0/messages/{}?instance={ROOT}", first["id"]);
    f.call(
        "PATCH",
        &edit,
        token(&mac),
        json!({"text":"corrected"}),
        200,
    )
    .await;
    let page = f.get(&get, token(&mac), 200).await;
    assert_eq!(page["messages"][0]["platform"], "windows");
    assert_eq!(page["messages"][1]["platform"], "macos");
    assert_eq!(page["messages"][1]["id"], sent["id"]);
    assert!(!page.to_string().contains("device_id"));
    let active = f.get("community", token(&pc), 200).await;
    assert_eq!(active["previews"][ROOT]["members"][0]["platform"], "macos");
    f.admit(&pc, PC, ROOT).await;
    let moved = f.get("community", token(&mac), 200).await;
    assert_eq!(moved["previews"][ROOT]["members"][0]["platform"], "windows");
    assert!(!moved.to_string().contains("device_id"));
    f.call("DELETE", &edit, token(&mac), Value::Null, 200).await;
    assert!(
        f.get(&get, token(&mac), 200).await["messages"][0]
            .get("platform")
            .is_none()
    );
}

#[tokio::test]
async fn voice_quality_is_ephemeral_filtered_and_never_breaks_admission() {
    let f = Fixture::new();
    f.bridge().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bobby", SEED, 201).await;
    let b = token(&bob);
    f.admit(&alice, ALICE, ROOT).await;
    let refresh = |seq: i64, q: Value| {
        f.voice_request(json!({"op":"refresh","server":1,
        "connections":[{"connection":ALICE,"sequence":seq,"channel":0,"instance":ROOT,
            "text":true,"quality":q}]}))
    };
    let quality = json!({"transport":"udp","rtt_ms":32,"loss_per_mille":12,"late_per_mille":1});
    assert_eq!(refresh(2, quality.clone()).await["live"], json!([ALICE]));
    assert_eq!(
        f.get("community", b, 200).await["previews"][ROOT]["members"],
        json!([])
    );
    f.public_catalog().await;
    let mut expected = quality.clone();
    expected["grade"] = json!("fair");
    assert_eq!(
        f.get("community", b, 200).await["previews"][ROOT]["members"][0]["quality"],
        expected
    );
    assert!(f.presence(ALICE, 1, ROOT, true).await);
    assert_eq!(
        f.get("community", b, 200).await["previews"][ROOT]["members"][0]["quality"],
        expected
    );
    for (i, bad) in [
        json!({"transport":"udp","rtt_ms":10001}),
        json!({"transport":"udp","rtt_ms":1,"loss_per_mille":10}),
        json!({"transport":"udp","rtt_ms":25,"grade":"good"}),
        json!({"transport":"udp","rtt_ms":1,"loss_per_mille":1001,"late_per_mille":0}),
        json!({"transport":"tls","rtt_ms":20,"loss_per_mille":0,"late_per_mille":0}),
        json!("unknown"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(refresh(i as i64 + 3, bad).await["live"], json!([ALICE]));
        assert_eq!(
            f.get("community", b, 200).await["previews"][ROOT]["members"],
            json!([{"id":id(&alice),"nickname":"alice","platform":"macos"}])
        );
    }
    assert_eq!(
        refresh(9, json!({"transport":"tls","rtt_ms":215})).await["live"],
        json!([ALICE])
    );
    assert_eq!(
        f.get("community", b, 200).await["previews"][ROOT]["members"][0]["quality"]["grade"],
        "poor"
    );
    assert!(f.presence(ALICE, 10, ROOT, true).await);
    assert_eq!(
        f.get("community", b, 200).await["previews"][ROOT]["members"],
        json!([{"id":id(&alice),"nickname":"alice","platform":"macos"}])
    );
    assert_eq!(refresh(11, quality).await["live"], json!([ALICE]));
    f.db()
        .execute("UPDATE voice_sessions SET last_seen=last_seen-7", [])
        .unwrap();
    assert_eq!(
        f.get("community", b, 200).await["previews"][ROOT]["members"],
        json!([])
    );
}

#[tokio::test]
async fn browse_and_send_without_voice_or_in_another_channel() {
    let f = Fixture::new();
    f.bridge().await;
    let owner = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bobby", SEED, 201).await;
    let (a, m, b) = (token(&owner), token(&alice), token(&bob));
    f.admit(&bob, BOB, LOUNGE).await;
    let profile = json!({"revision":1,"nickname":"训练","avatar":"🎮","mode":"mixed","announcement":"晚八点","description":"团队"});
    f.call("PUT", &format!("admin/channels/{LOUNGE}"), a, profile, 200)
        .await;
    let locked = f.get("community", m, 200).await;
    assert_eq!(locked["previews"][LOUNGE]["can_browse"], false);
    assert!(!locked.to_string().contains("bobby") && !locked.to_string().contains("晚八点"));
    f.public_catalog().await;
    let first = f.get("community", m, 200).await;
    let lounge = &first["previews"][LOUNGE];
    assert_eq!(
        lounge["members"],
        json!([{"id":id(&bob),"nickname":"bobby","platform":"macos"}])
    );
    assert_eq!(lounge["announcement"], "晚八点");
    assert!(!first.to_string().contains("device_id"));
    let post = format!("channels/1/messages?instance={LOUNGE}");
    let sent = f.post(&post, m, draft(1, "先到大厅"), 200).await;
    let peek = f.get("community", b, 200).await;
    assert_eq!(peek["previews"][LOUNGE]["unread"], 1);
    assert_eq!(peek["previews"][LOUNGE]["latest"], "先到大厅");
    assert_eq!(peek["previews"][LOUNGE]["latest_id"], sent["id"]);
    assert_eq!(peek["previews"][LOUNGE]["latest_by"], "alice");
    assert!(peek["previews"][LOUNGE]["latest_at"].as_i64().unwrap() > 0);
    f.call(
        "PUT",
        &format!("channels/1/read/{}?instance={LOUNGE}", sent["id"]),
        b,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        f.get("community", b, 200).await["previews"][LOUNGE]["unread"],
        0
    );
    f.admit(&alice, ALICE, ROOT).await;
    f.post(&post, m, draft(2, "边通话边打字"), 200).await;
    assert_eq!(
        f.get("channels/1", m, 200).await["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        f.get("community", b, 200).await["previews"][ROOT]["members"][0]["id"],
        id(&alice)
    );
    f.post(
        &format!("channels/1/messages?instance={ROOT}"),
        m,
        draft(3, "旧实例"),
        409,
    )
    .await;
    let rule = |deny: &str| json!({"scope":"channel","resource":1,"subject":"user","subject_id":id(&alice),"allow":"0","deny":deny});
    f.call("PUT", "admin/overrides", a, rule("1"), 200).await;
    assert_eq!(
        f.get("community", m, 200).await["previews"][LOUNGE]["can_join"],
        false
    );
    f.post(&post, m, draft(4, "仅文字"), 200).await;
    f.call("PUT", "admin/overrides", a, rule("512"), 200).await;
    f.post(&post, m, draft(5, "被禁言"), 403).await;
    f.call("PUT", "admin/overrides", a, rule("256"), 200).await;
    assert!(
        !f.get("community", m, 200)
            .await
            .to_string()
            .contains(LOUNGE)
    );
    f.get("channels/1", m, 403).await;
}

#[tokio::test]
async fn retired_creator_preserves_archive_rights_only_for_managed_channels() {
    let f = Fixture::new();
    f.bridge().await;
    let owner = f.admin().await;
    let a = token(&owner);
    let created = f
        .post(
            "admin/channels",
            a,
            json!({"name":"论坛","forum":true}),
            202,
        )
        .await;
    let instance = created["instance"].as_str().unwrap();
    let db = f.db();
    assert!(
        db.execute("UPDATE channel_jobs SET actor=NULL", [])
            .is_err()
    );
    assert_eq!(
        db.execute(
            "UPDATE channel_jobs SET actor=NULL,session_id='' WHERE instance=?",
            [instance],
        )
        .unwrap(),
        1
    );
    for change in ["state='pending'", "action='archive'", "session_id='stale'"] {
        assert!(
            db.execute(&format!("UPDATE channel_jobs SET {change}"), [])
                .is_err()
        );
    }
    let member = f.register("alice", SEED, 201).await;
    let route = format!("admin/channels/{instance}/archive");
    f.post(&route, token(&member), json!({}), 403).await;
    f.post(
        &format!("admin/channels/{LOUNGE}/archive"),
        a,
        json!({}),
        409,
    )
    .await;
    f.post(&route, a, json!({}), 202).await;
}

#[tokio::test]
async fn text_forums_and_message_threads_share_moderation_but_not_the_timeline() {
    let f = Fixture::new();
    f.bridge().await;
    f.public_catalog().await;
    let owner = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let (a, m) = (token(&owner), token(&alice));
    let create = json!({"name":"战术讨论","forum":true});
    f.post("admin/channels", m, create.clone(), 403).await;
    let job = f.post("admin/channels", a, create, 202).await;
    assert_eq!(job["state"], "applied");
    let key = job["instance"].as_str().unwrap();
    let community = f.get("community", m, 200).await;
    let forum = community["channels"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["instance"] == key)
        .unwrap();
    assert_eq!(forum["mode"], "forum");
    assert_eq!(community["previews"][key]["can_join"], false);
    assert!(!f.get("channels", m, 200).await.to_string().contains(key));
    f.call(
        "PUT",
        "admin/channels/layout",
        a,
        json!({"revision":1,"default_channel":key,"sections":[]}),
        400,
    )
    .await;
    let route = format!("channels/{}", forum["id"]);
    let url = format!("{route}/topics?instance={key}");
    let page = f.get(&route, m, 200).await;
    assert_eq!(page["access"]["send"], false);
    assert_eq!(page["access"]["create_topic"], true);
    f.post(&format!("{route}/messages"), m, draft(1, "不允许"), 409)
        .await;
    let input = json!({"post":draft(2,"**第一楼**"),"title":"集合时间","tags":["训练"]});
    let topic = f.post(&url, m, input.clone(), 200).await["id"]
        .as_i64()
        .unwrap();
    assert_eq!(f.post(&url, m, input.clone(), 200).await["id"], topic);
    f.post(
        &url,
        m,
        json!({"post":draft(3,"第二个帖子"),"title":"战术"}),
        200,
    )
    .await;
    let replies = format!("{route}/messages?topic={topic}&instance={key}");
    let reply = f.post(&replies, m, draft(4, "收到"), 200).await["id"]
        .as_i64()
        .unwrap();
    let board = f.get(&route, m, 200).await;
    let preview = &f.get("community", a, 200).await["previews"][key];
    assert_eq!(preview["latest_id"], reply);
    assert_eq!(preview["latest"], "收到");
    assert_eq!(preview["unread"], 3);
    f.call(
        "PUT",
        &format!("{route}/read/{reply}?instance={key}&topic={topic}"),
        a,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        f.get("community", a, 200).await["previews"][key]["unread"],
        1
    );
    assert_eq!(board["messages"], json!([]));
    assert_eq!(board["topics"][0]["id"], topic);
    assert_eq!(board["topics"][0]["replies"], 1);
    assert_eq!(board["topics"][0]["tags"], json!(["训练"]));
    let detail = f.get(&format!("{route}?topic={topic}"), m, 200).await;
    assert_eq!(detail["messages"][0]["content"]["runs"][0]["bold"], true);
    assert_eq!(detail["messages"][1]["content"]["text"], "收到");
    let patch = format!("{route}/topics/{topic}");
    let moderation = json!({"locked":true,"pinned":true});
    f.call("PATCH", &patch, m, moderation.clone(), 403).await;
    f.call("PATCH", &patch, a, moderation, 200).await;
    f.post(&replies, m, draft(5, "已锁定"), 409).await;
    f.call(
        "PATCH",
        &format!("{route}/messages/{reply}"),
        m,
        json!({"text":"已锁定"}),
        409,
    )
    .await;
    f.call(
        "PATCH",
        &patch,
        a,
        json!({"locked":false,"archived":true}),
        200,
    )
    .await;
    f.post(&replies, m, draft(6, "已归档"), 409).await;
    f.call(
        "DELETE",
        &format!("{route}/messages/{topic}"),
        a,
        Value::Null,
        200,
    )
    .await;
    f.get(&format!("{route}?topic={topic}"), m, 404).await;
    let preview = &f.get("community", a, 200).await["previews"][key];
    assert_eq!(preview["latest"], "第二个帖子");
    assert_ne!(preview["latest_id"], reply);
    for suffix in [String::new(), format!("?topic={topic}")] {
        f.call(
            "PATCH",
            &format!("{route}/messages/{reply}{suffix}"),
            m,
            json!({"text":"已删除"}),
            404,
        )
        .await;
    }
    f.post(&replies, m, draft(31, "已删除"), 404).await;
    assert!(!f.get(&route, m, 200).await.to_string().contains("集合时间"));
    let source = f
        .post("channels/0/messages", m, draft(7, "普通频道"), 200)
        .await;
    f.post(
        "channels/0/topics",
        m,
        json!({"title":"复盘","source":source["id"]}),
        200,
    )
    .await;
    f.post(
        &format!("channels/0/messages?topic={}", source["id"]),
        m,
        draft(8, "楼层"),
        200,
    )
    .await;
    let timeline = f.get("channels/0", m, 200).await;
    assert_eq!(timeline["messages"].as_array().unwrap().len(), 1);
    assert_eq!(timeline["topics"][0]["replies"], 1);
    f.post(&format!("admin/channels/{key}/archive"), a, json!({}), 202)
        .await;
    f.get(&route, m, 404).await;
}

#[tokio::test]
async fn portrait_is_scoped_to_visible_members_and_tracks_unequip() {
    let f = Fixture::new();
    f.bridge().await;
    let owner = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bob", SEED, 201).await;
    let (a, b, admin) = (token(&alice), token(&bob), token(&owner));
    let mut worn = Vec::new();
    for kind in ["avatar", "avatar_frame", "badge"] {
        let cosmetic = f.post("admin/cosmetics", admin, item(kind), 200).await;
        let grant = f
            .post(
                &format!("admin/users/{}/grants", id(&bob)),
                admin,
                json!({"cosmetic_id":cosmetic["id"]}),
                200,
            )
            .await;
        worn.push(grant["id"].clone());
    }
    let equip = f
        .call("PUT", "me/equipment", b, json!({"grant_ids":worn}), 200)
        .await;
    f.admit(&bob, BOB, ROOT).await;
    let guarded = f.get("community", a, 200).await;
    assert_eq!(guarded["previews"][ROOT]["members"], json!([]));
    f.public_catalog().await;
    let open = f
        .call("PUT", &format!("direct/{}", id(&bob)), a, Value::Null, 200)
        .await;
    let portrait = &open["preview"]["portrait"];
    assert_eq!(
        portrait["avatar_asset_id"],
        equip["equipment"]["avatar"][0]["asset_id"]
    );
    assert_eq!(portrait["equipment"]["avatar_frame"][0]["revision"], 1);
    assert!(portrait["equipment"].get("badge").is_none());
    for private in ["grant_id", "expires_at", "username", "device_id"] {
        assert!(!portrait.to_string().contains(private));
    }
    let inbox = f.get("community?inbox=true", a, 200).await;
    assert_eq!(&inbox["previews"][ROOT]["members"][0]["portrait"], portrait);
    assert_eq!(&inbox["direct"][0]["preview"]["portrait"], portrait);
    assert_eq!(
        &f.get("community/targets?q=bob", a, 200).await[0]["portrait"],
        portrait
    );
    assert_eq!(
        &f.get("admin/users?q=bob", admin, 200).await["users"][0]["portrait"],
        portrait
    );
    f.call("PUT", "me/equipment", b, json!({"grant_ids":[]}), 200)
        .await;
    let inbox = f.get("community?inbox=true", a, 200).await;
    assert!(
        inbox["previews"][ROOT]["members"][0]
            .get("portrait")
            .is_none()
    );
    assert!(inbox["direct"][0]["preview"].get("portrait").is_none());
}

#[tokio::test]
async fn private_pair_cannot_be_read_or_moderated_by_an_outsider() {
    let f = Fixture::new();
    f.bridge().await;
    f.public_catalog().await;
    let owner = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bob", SEED, 201).await;
    let (a, b, admin) = (token(&alice), token(&bob), token(&owner));
    let peer = format!("direct/{}", id(&bob));
    f.call("PUT", &peer, b, Value::Null, 404).await;
    let pair = f.call("PUT", &peer, a, Value::Null, 200).await;
    assert_eq!(pair["preview"]["peer_id"], id(&bob));
    for away in [true, false] {
        f.call("PATCH", "me", b, json!({"away":away}), 200).await;
        let inbox = f.get("community?inbox=true", a, 200).await;
        assert_eq!(
            inbox["direct"][0]["preview"]["peer_away"]
                .as_bool()
                .unwrap_or(false),
            away
        );
        assert_eq!(inbox["direct"][0]["preview"]["unread"], 0);
    }
    let key = pair["room"]["instance"].as_str().unwrap();
    let channel = pair["room"]["id"].as_u64().unwrap();
    assert!(channel >= 2_100_000_000);
    let base = format!("channels/{channel}");
    let route = format!("{base}?instance={key}");
    let post = format!("{base}/messages?instance={key}");
    assert!(
        !f.get("community?inbox=true", b, 200)
            .await
            .to_string()
            .contains(key)
    );
    assert!(!f.get("community", a, 200).await.to_string().contains(key));
    assert!(
        !f.get("admin/channels", admin, 200)
            .await
            .to_string()
            .contains(key)
    );
    f.get(&route, admin, 404).await;
    f.get(&base, b, 404).await;
    f.post(&post, admin, draft(1, "no"), 404).await;
    let sent = f.post(&post, a, draft(1, "内部私聊"), 200).await["id"]
        .as_i64()
        .unwrap();
    assert_eq!(
        f.get("community?inbox=true", b, 200).await["direct"][0]["preview"]["unread"],
        1
    );
    let reciprocal = f
        .call(
            "PUT",
            &format!("direct/{}", id(&alice)),
            b,
            Value::Null,
            200,
        )
        .await;
    assert_eq!(reciprocal["preview"]["peer_id"], id(&alice));
    assert_eq!(reciprocal["room"]["instance"], key);
    assert_eq!(reciprocal["preview"]["latest_by"], "alice");
    assert_eq!(reciprocal["preview"]["latest_id"], sent);
    assert!(
        !f.get("community?inbox=true", admin, 200)
            .await
            .to_string()
            .contains("内部私聊")
    );
    f.call(
        "DELETE",
        &format!("{base}/messages/{sent}?instance={key}"),
        admin,
        Value::Null,
        404,
    )
    .await;
    f.call(
        "PUT",
        &format!("{base}/messages/{sent}/pin?instance={key}"),
        a,
        Value::Null,
        403,
    )
    .await;
    let page = f.get(&route, a, 200).await;
    assert!(page["peer_read"].is_null());
    f.call(
        "PUT",
        &format!("{base}/read/{sent}?instance={key}"),
        b,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        f.get(&format!("{route}&since={}", page["revision"]), a, 200)
            .await["peer_read"],
        sent
    );
    assert_eq!(
        f.get("community?inbox=true", b, 200).await["direct"][0]["preview"]["unread"],
        0
    );
    f.db()
        .execute("UPDATE accounts SET disabled=1 WHERE id=?", [id(&bob)])
        .unwrap();
    f.get(&route, a, 404).await;
    assert!(
        !f.get("community?inbox=true", a, 200)
            .await
            .to_string()
            .contains(key)
    );
}

#[tokio::test]
async fn mention_candidates_enforce_the_browsed_channel_and_stable_read_cursor() {
    let f = Fixture::new();
    f.bridge().await;
    let owner = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bob", SEED, 201).await;
    let (a, b, admin) = (token(&alice), token(&bob), token(&owner));
    let targets = format!("community/targets?instance={LOUNGE}&q=bob");
    let post = format!("channels/1/messages?instance={LOUNGE}");
    let tag = format!("@{{member:{}}}", id(&bob));
    f.admit(&alice, ALICE, LOUNGE).await;
    f.admit(&bob, BOB, ROOT).await;
    assert_eq!(f.get(&targets, a, 200).await, json!([]));
    f.post(&post, a, draft(1, &tag), 404).await;
    f.public_catalog().await;
    let choice = f.get(&targets, a, 200).await;
    assert_eq!(choice[0]["target"]["id"], id(&bob));
    assert_eq!(choice[0]["name"], "bob");
    f.post(&post, a, draft(2, "@{all}"), 403).await;
    f.post(
        &post,
        a,
        draft(3, &format!("`{tag}` [{tag}](https://example.invalid)")),
        200,
    )
    .await;
    let mentions = || async {
        f.get("community", b, 200).await["previews"][LOUNGE]["mentions"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(mentions().await, 0);
    let msg = f
        .post(&post, a, draft(4, &format!("**{tag}** {tag}")), 200)
        .await["id"]
        .as_i64()
        .unwrap();
    assert_eq!(mentions().await, 1);
    let rows = f.get("channels/1", b, 200).await;
    assert_eq!(rows["messages"][1]["content"]["runs"][0]["text"], "@bob");
    f.call(
        "PUT",
        &format!("channels/1/read/{msg}?instance={LOUNGE}"),
        b,
        Value::Null,
        200,
    )
    .await;
    f.call(
        "PATCH",
        &format!("channels/1/messages/{msg}?instance={LOUNGE}"),
        a,
        json!({"text":tag}),
        200,
    )
    .await;
    assert_eq!(mentions().await, 0);
    f.call("PUT","admin/overrides",admin,json!({"scope":"channel","resource":1,"subject":"user","subject_id":id(&bob),"allow":"0","deny":"256"}),200).await;
    assert_eq!(f.get(&targets, a, 200).await, json!([]));
    f.post(&post, a, draft(5, &tag), 404).await;
    f.post(&post, admin, draft(6, "@{all}"), 200).await;
    assert_eq!(
        f.db()
            .query_row(
                "SELECT count(*) FROM message_mentions WHERE account=?",
                [id(&bob)],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn thread_keeps_its_opener_and_numbers_after_withdrawal_and_pagination() {
    let f = Fixture::new();
    f.bridge().await;
    f.public_catalog().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bob", SEED, 201).await;
    let (a, b) = (token(&alice), token(&bob));
    let first = f
        .post("channels/1/messages", a, draft(1, "第一楼"), 200)
        .await["id"]
        .as_i64()
        .unwrap();
    f.post(
        "channels/1/topics",
        a,
        json!({"title":"讨论","source":first,"tags":[]}),
        200,
    )
    .await;
    let to = format!("topic={first}&instance={LOUNGE}");
    let mut last = first;
    for n in 2..=36 {
        let text = if n == 35 {
            format!("@{{member:{}}}", id(&bob))
        } else {
            format!("第{n}楼")
        };
        last = f
            .post(
                &format!("channels/1/messages?{to}"),
                a,
                draft(n, &text),
                200,
            )
            .await["id"]
            .as_i64()
            .unwrap();
    }
    f.call(
        "DELETE",
        &format!("channels/1/messages/{}?{to}", last - 4),
        a,
        Value::Null,
        200,
    )
    .await;
    let view = f.get(&format!("channels/1?{to}"), b, 200).await;
    assert_eq!(view["opener"]["floor"], 1);
    assert_eq!(view["messages"][31]["floor"], 36);
    assert!(view["messages"][27]["content"].is_null());
    assert_eq!(view["messages"][27]["floor"], 32);
    f.call(
        "PUT",
        &format!("channels/1/read/{first}?instance={LOUNGE}"),
        b,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        f.get("community", b, 200).await["previews"][LOUNGE]["mention_topic"],
        first
    );
    f.call(
        "PUT",
        &format!("channels/1/read/{last}?{to}"),
        b,
        Value::Null,
        200,
    )
    .await;
    assert_eq!(
        f.get("community", b, 200).await["previews"][LOUNGE]["mentions"],
        0
    );
}

#[tokio::test]
async fn bot_only_sees_time_spent_in_its_authorized_channel_instance() {
    let f = Fixture::new();
    f.bridge().await;
    f.public_catalog().await;
    let admin = f.admin().await;
    let alice = f.register("VoiceMember", SEED, 201).await;
    let bot=f.post("admin/bots", token(&admin),json!({"name":"Voice stats","valid_days":30,
        "scope":{"channels":[LOUNGE],"events":["voice.joined","voice.channel_changed","voice.duration_recorded","voice.left"]}}),200).await;
    f.admit(&alice, ALICE, ROOT).await;
    let db = f.db();
    db.execute(
        "UPDATE voice_sessions SET joined_at=joined_at-150,instance_since=instance_since-150",
        [],
    )
    .unwrap();
    assert!(f.presence(ALICE, 2, LOUNGE, true).await);
    // Do not reset the channel clock on an ACL refresh or an old heartbeat.
    db.execute(
        "UPDATE voice_sessions SET instance_since=instance_since-20",
        [],
    )
    .unwrap();
    assert!(f.presence(ALICE, 3, LOUNGE, false).await);
    assert!(f.presence(ALICE, 2, ROOT, true).await);
    assert_eq!(
        f.voice_request(json!({"op":"leave","server":1,"connection":ALICE}))
            .await["ok"],
        true
    );
    let page = f.get("bot/events", token(&bot), 200).await;
    let rows = page["items"].as_array().unwrap();
    assert!(!rows.is_empty());
    assert!(
        rows.iter()
            .all(|r| r["payload"]["instance"] == LOUNGE && r["payload"]["member"] == id(&alice))
    );
    let seconds = rows
        .iter()
        .filter(|r| r["type"] == "voice.duration_recorded")
        .map(|r| r["payload"]["seconds"].as_i64().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(seconds.len(), 1);
    assert!((20..=25).contains(&seconds[0]));
    assert_eq!(db.query_row("SELECT count(*) FROM outbox WHERE type='voice.duration_recorded' AND json_extract(payload,'$.seconds')>=150",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    f.voice_request(json!({"op":"catalog","server":1,"removed":false,
        "channels":[{"id":1,"instance":REUSED,"name":"New","native_guard":false}]}))
        .await;
    assert_eq!(
        f.get("bot/events", token(&bot), 200).await["items"],
        json!([])
    );
}
