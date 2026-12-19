use super::*;
use futures_util::StreamExt;
use rble_protocol::config::Snapshot;
use tokio_tungstenite::{connect_async, tungstenite::client::IntoClientRequest};

#[tokio::test]
async fn targeted_preview_publish_invalidate_and_rollback() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let me = f.register("ConfigTest", SEED, 201).await;
    let other = f.register("SecondConfig", SEED, 201).await;
    let (a, u, account) = (token(&owner), token(&me), id(&me));
    let rules = json!([
        {"id":"device","target":{"kind":"device","account":account,"device_id":"Mac01"},"priority":-9,
            "settings":{"welcome":"我的设备","colors":{"tint":null},"shortcuts":["files"]}},
        {"id":"self","target":{"kind":"user","account":account},"settings":{"welcome":"仅此成员","font":"rounded"}},
        {"id":"app","target":{"kind":"platform","platform":"macos","version":">=1.0.0, <2.0.0"},"settings":{"welcome":"设备","colors":{"accent":"#006655"}}},
        {"id":"wrong","target":{"kind":"platform","platform":"macos","version":">=2"},"settings":{"welcome":"版本过低"}},
        {"id":"group","target":{"kind":"group","members":[account]},"priority":1,"settings":{"features":{"animations":false}}},
        {"id":"level","target":{"kind":"level","min":1,"max":3},"settings":{"colors":{"accent":"#0055aa"}}},
        {"id":"member","target":{"kind":"role","role":1},"settings":{"features":{"animations":true}}},
        {"id":"all","priority":1000,"target":{"kind":"global"},"settings":{"colors":{"accent":"#345678","tint":"#223344"},"features":{"member_quality":true},"shortcuts":["profile","sound"]}},
        {"id":"off","target":{"kind":"global"},"rollout":0,"settings":{"font":"mono"}}
    ]);
    let publish = json!({"expected_revision":0,"rules":rules});
    let preview = json!({"account":account,"device_id":"Mac01","rules":rules});
    f.get("admin/config", u, 403).await;
    f.call("PUT", "admin/config", u, publish.clone(), 403).await;
    f.post("admin/config/preview", u, preview.clone(), 403)
        .await;
    f.post(
        "admin/config/rollback",
        u,
        json!({"expected_revision":0,"revision":0}),
        403,
    )
    .await;
    let before = f.get("client-config", u, 200).await;
    assert_eq!(before["revision"], 0);
    let plan = f.post("admin/config/preview", a, preview, 200).await;
    assert_eq!(
        plan["matched"],
        json!(["all", "level", "member", "group", "app", "self", "device"])
    );
    assert_eq!(f.get("client-config", u, 200).await, before);

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut req = format!("ws://{}/api/v1/ws", listener.local_addr().unwrap())
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {u}").parse().unwrap(),
    );
    let app = f.app.clone();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let (mut ws, _) = connect_async(req).await.unwrap();
    assert!(
        ws.next()
            .await
            .unwrap()
            .unwrap()
            .to_text()
            .unwrap()
            .contains("ready")
    );
    let saved = f.call("PUT", "admin/config", a, publish.clone(), 200).await;
    let event = tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            let m = ws.next().await.unwrap().unwrap();
            if m.is_text() {
                break serde_json::from_str::<Value>(m.to_text().unwrap()).unwrap();
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(event["type"], "config.changed");
    assert_eq!(event["payload"], json!({}));
    assert!(!event.to_string().contains("Mac01"));
    assert!(event.get("actor").is_none());
    server.abort();

    assert_eq!(saved["revision"], 1);
    assert_eq!(saved["history"].as_array().unwrap().len(), 1);
    assert_eq!(f.get("admin/config", a, 200).await, saved);
    f.call("PUT", "admin/config", a, publish, 409).await;
    let value = f.get("client-config", u, 200).await;
    let actual: Snapshot = serde_json::from_value(value.clone()).unwrap();
    assert!(actual.valid());
    assert_eq!(value["settings"], plan["snapshot"]["settings"]);
    let v = &value["settings"];
    assert_eq!(v["welcome"], "我的设备");
    assert_eq!(v["colors"], json!({"accent":"#006655","tint":null}));
    assert_eq!(v["shortcuts"], json!(["files"]));
    assert_eq!(v["features"]["member_quality"], true);
    assert_eq!(v["features"]["animations"], false);
    assert_eq!(v["font"], "rounded");
    let stranger = f
        .get(
            &format!("client-config?account={account}&device_id=Mac01"),
            token(&other),
            200,
        )
        .await;
    assert_eq!(stranger["settings"]["welcome"], "设备");
    assert_eq!(stranger["settings"]["features"]["animations"], true);
    assert!(stranger.get("rules").is_none());
    let tag = format!("\"{}\"", actual.checksum);
    for (key, status) in [(u, 304), (token(&other), 200), ("not-a-session", 401)] {
        let req = Request::get("/api/v1/client-config")
            .header(header::IF_NONE_MATCH, &tag)
            .header(header::AUTHORIZATION, format!("Bearer {key}"))
            .body(Body::empty())
            .unwrap();
        let r = f.app.clone().oneshot(req).await.unwrap();
        assert_eq!(r.status().as_u16(), status);
        if status == 304 {
            assert_eq!(r.headers()[header::ETAG], tag);
            assert!(to_bytes(r.into_body(), 16).await.unwrap().is_empty());
        }
    }
    let next = f
        .post(
            "admin/config/rollback",
            a,
            json!({"expected_revision":1,"revision":0}),
            200,
        )
        .await;
    assert_eq!(next["revision"], 2);
    assert_eq!(next["history"][0]["restored_from"], 0);
    assert_eq!(
        f.get("client-config", u, 200).await["settings"],
        before["settings"]
    );
    f.post(
        "admin/config/rollback",
        a,
        json!({"expected_revision":1,"revision":0}),
        409,
    )
    .await;
    let next = f
        .post(
            "admin/config/rollback",
            a,
            json!({"expected_revision":2,"revision":1}),
            200,
        )
        .await;
    assert_eq!(next["revision"], 3);
    assert_eq!(next["rules"], saved["rules"]);
    assert_eq!(
        f.get("client-config", u, 200).await["settings"],
        value["settings"]
    );
}

#[tokio::test]
async fn windows_mobile_icons_and_invalid_inputs() {
    let f = Fixture::new();
    let owner = f.admin().await;
    let me = f.register("TimedConfig", SEED, 201).await;
    let (a, account) = (token(&owner), id(&me));
    let rules = json!([{"id":"holiday","target":{"kind":"global"},"starts_at":100,"ends_at":200,
        "settings":{"welcome":"节日","icon":{"preset_icon_id":"festival","min_icon_pack_version":5}}}]);
    for (at, active, next) in [
        (99, false, json!(100)),
        (100, true, json!(200)),
        (199, true, json!(200)),
        (200, false, Value::Null),
    ] {
        let v = f
            .post(
                "admin/config/preview",
                a,
                json!({"account":account,"device_id":"Mac01","at":at,"rules":rules}),
                200,
            )
            .await;
        assert_eq!(v["snapshot"]["next_change"], next);
        assert_eq!(v["snapshot"]["settings"]["welcome"].is_string(), active);
        assert_eq!(v["snapshot"]["icon_update_required"], false);
    }
    for (platform, packs, expected) in [("android", 4, "default"), ("ios", 5, "festival")] {
        f.post("login","",json!({"username":"TimedConfig","password":PW,"device":{"device_id":platform,"platform":platform,"app_version":"1.0.0","icon_pack_version":packs}}),200).await;
        let v = f
            .post(
                "admin/config/preview",
                a,
                json!({"account":account,"device_id":platform,"at":120,"rules":rules}),
                200,
            )
            .await;
        assert_eq!(
            v["snapshot"]["settings"]["icon"]["preset_icon_id"],
            expected
        );
        assert_eq!(v["snapshot"]["icon_update_required"], packs < 5);
    }
    for bad in [
        json!({"id":"bad name"}),
        json!({"ends_at":100}),
        json!({"rollout":10001}),
        json!({"settings":{"features":{"override_admin":true}}}),
        json!({"settings":{"voice":{"enabled":false}}}),
        json!({"settings":{"welcome":"\u{202e}bidi"}}),
        json!({"settings":{"background":{"static_key":"media/unknown/primary"}}}),
        json!({"settings":{"icon":{"custom_icon_key":"https://other.invalid/x"}}}),
        json!({"settings":{"shortcuts":["files","files"]}}),
        json!({"target":{"kind":"platform","platform":"ios","version":"?"}}),
        json!({"target":{"kind":"group","members":[account,account]}}),
        json!({"target":{"kind":"level","min":5,"max":1}}),
        json!({"target":{"kind":"global","admin":true}}),
    ] {
        let mut invalid = rules.clone();
        invalid[0]
            .as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        f.call(
            "PUT",
            "admin/config",
            a,
            json!({"expected_revision":0,"rules":invalid}),
            400,
        )
        .await;
    }
    f.call(
        "PUT",
        "admin/config",
        a,
        json!({"expected_revision":0,"rules":[rules[0],rules[0]]}),
        400,
    )
    .await;
    assert_eq!(f.get("admin/config", a, 200).await["revision"], 0);
}

#[tokio::test]
async fn publisher_cannot_inspect_other_devices_and_rollout_is_stable() {
    let f = Fixture::new();
    let admin = f.admin().await;
    let subject = f.register("Publisher", SEED, 201).await;
    let a = token(&admin);
    let role = f
        .post(
            "admin/roles",
            a,
            json!({"name":"Theme","priority":10,
        "permissions":Permissions::CONFIG_PUBLISH.bits().to_string()}),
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
    let who = f.login("Publisher", PW, 200).await;
    let p = token(&who);
    f.get("admin/config", p, 200).await;
    f.post(
        "admin/config/preview",
        p,
        json!({"account":id(&admin),"device_id":"Mac01"}),
        403,
    )
    .await;
    f.post(
        "admin/config/preview",
        p,
        json!({"account":id(&subject),"device_id":"PC02"}),
        200,
    )
    .await;
    let mut rules = Vec::new();
    for i in 0..48 {
        rules.push(json!({"id":format!("group-{i}"),"rollout":5000,
            "target":{"kind":"global"},"settings":{"font":"mono"}}));
    }
    let first = f
        .post(
            "admin/config/preview",
            p,
            json!({"account":id(&subject),"device_id":"PC02","rules":rules}),
            200,
        )
        .await;
    f.call(
        "PUT",
        "admin/config",
        p,
        json!({"expected_revision":0,"rules":rules}),
        200,
    )
    .await;
    let second = f
        .post(
            "admin/config/preview",
            p,
            json!({"account":id(&subject),"device_id":"Mac01"}),
            200,
        )
        .await;
    assert_eq!(first["matched"], second["matched"]);
    let selected = first["matched"].as_array().unwrap();
    for rule in &mut rules {
        rule["rollout"] = json!(8000);
    }
    let third = f
        .post(
            "admin/config/preview",
            p,
            json!({"account":id(&subject),"device_id":"Mac01","rules":rules}),
            200,
        )
        .await;
    assert!(
        selected
            .iter()
            .all(|id| third["matched"].as_array().unwrap().contains(id))
    );
}

#[tokio::test]
async fn withdrawals_change_the_digest_even_without_a_new_publication() {
    let f = media::setup(media::config(4096));
    let admin = f.admin().await;
    let a = token(&admin);
    let mut keys = Vec::new();
    let mut ids = Vec::new();
    for purpose in ["cosmetic", "icon", "avatar"] {
        let mut input = json!({"primary":media::file(purpose.as_bytes()),"purpose":purpose});
        if purpose == "cosmetic" {
            let mut anim = media::file(b"animation");
            anim["duration_ms"] = json!(2000);
            input["variant"] = anim;
        }
        let upload = f.post("media/uploads", a, input, 201).await;
        let id = upload["id"].as_i64().unwrap();
        ids.push(id);
        let db = f.db();
        db.execute(
            "UPDATE upload_intents SET state='confirmed',confirmed_at=unixepoch() WHERE id=?",
            [id],
        )
        .unwrap();
        let key: String = db
            .query_row(
                "SELECT destination FROM upload_intents WHERE id=?",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        for kind in ["primary", "animated"] {
            if kind == "animated" && purpose != "cosmetic" {
                continue;
            }
            db.execute(
                "INSERT INTO media_objects VALUES(?,?,?,'etag')",
                rusqlite::params![id, kind, format!("{key}/{kind}")],
            )
            .unwrap();
        }
        keys.push(key);
    }
    let mut rules = json!([{"id":"theme","target":{"kind":"global"},
        "settings":{"background":{"static_key":format!("{}/primary",keys[0]),"animated_key":format!("{}/animated",keys[0])},
            "icon":{"preset_icon_id":"mint","custom_icon_key":format!("{}/primary",keys[1])}}}]);
    let publish = json!({"expected_revision":0,"rules":rules});
    rules[0]["settings"]["icon"]["custom_icon_key"] = json!(format!("{}/primary", keys[2]));
    f.call(
        "PUT",
        "admin/config",
        a,
        json!({"expected_revision":0,"rules":rules}),
        400,
    )
    .await;
    f.call("PUT", "admin/config", a, publish, 200).await;
    let read = || async {
        serde_json::from_value::<Snapshot>(f.get("client-config", a, 200).await).unwrap()
    };
    let before = read().await;
    assert!(before.valid());
    assert_eq!(before.resources.len(), 3);
    let member=f.post("login","",json!({"username":"owner","password":PW,"device":{"device_id":"ios1","platform":"ios"}}),200).await;
    let phone: Snapshot =
        serde_json::from_value(f.get("client-config", token(&member), 200).await).unwrap();
    assert!(phone.valid());
    assert_eq!(phone.resources.len(), 2);
    assert!(phone.settings.icon.unwrap().custom_icon_key.is_none());
    for id in ids {
        f.call("DELETE", &format!("admin/media/{id}"), a, Value::Null, 200)
            .await;
    }
    let after = read().await;
    assert!(after.valid());
    assert_eq!(before.revision, after.revision);
    assert_ne!(before.checksum, after.checksum);
    assert!(after.resources.is_empty());
    assert!(after.settings.background.is_none());
    let count: i64 = f
        .db()
        .query_row(
            "SELECT count(*) FROM outbox WHERE type='config.changed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 3);
}
