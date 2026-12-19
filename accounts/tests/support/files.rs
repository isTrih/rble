use super::*;

fn confirm_for_policy_tests(f: &Fixture, plan: &Value) -> i64 {
    assert_eq!(plan["state"], "upload");
    let id = plan["ticket"]["id"].as_i64().unwrap();
    let db = f.db();
    db.execute(
        "UPDATE upload_intents SET state='confirmed',confirmed_at=unixepoch() WHERE id=?",
        [id],
    )
    .unwrap();
    for part in plan["ticket"]["uploads"].as_array().unwrap() {
        db.execute("INSERT INTO media_objects SELECT id,?2,destination||'/'||?2,'etag' FROM upload_intents WHERE id=?1",
            rusqlite::params![id,part["kind"].as_str().unwrap()]).unwrap();
    }
    id
}

fn file_request(instance: &str, name: &str) -> Value {
    json!({"instance":instance,"name":name,"primary":{"sha256":"a".repeat(64),"mime":"application/octet-stream","bytes":1048579}})
}

#[tokio::test]
async fn download_grants_cannot_starve_voice_or_bypass_their_own_rate_limit() {
    let f = super::super::media::setup(super::super::media::config(512 << 20));
    f.bridge().await;
    f.public_catalog().await;
    let admin = f.admin().await;
    let a = token(&admin);
    let mut data = file_request(ROOT, "large.dat");
    data["primary"]["bytes"] = json!(256 << 20);
    let plan = f.post("files/uploads", a, data, 200).await;
    confirm_for_policy_tests(&f, &plan);
    let folder = f.get(&format!("files?instance={ROOT}"), a, 200).await;
    let id = folder["files"][0]["id"].as_i64().unwrap();
    for i in 0..256 {
        let grant = f
            .get(&format!("files/{id}/download?offset={}", i << 20), a, 200)
            .await;
        assert_eq!(
            grant["range"],
            format!("bytes={}-{}", i << 20, ((i + 1) << 20) - 1)
        );
    }
    f.post("voice/tickets", a, json!({}), 200).await;
    // Private attachments use the same bounded grant lane. Denied requests
    // count too, and exhausting it cannot block another voice ticket.
    for _ in 256..2048 {
        f.get("media/1/parts/primary?offset=0", "", 401).await;
    }
    f.get(&format!("files/{id}/download?offset=0"), a, 429)
        .await;
    f.post("voice/tickets", a, json!({}), 200).await;
    f.get("me", a, 200).await;
}

#[tokio::test]
async fn unmetered_members_have_no_personal_budgets_but_share_one_hard_total() {
    let mut cfg = super::super::media::config(1);
    cfg.total_quota_bytes = Some(3 * 256 * 1024 * 1024 + 25);
    let mut f = super::super::media::setup(cfg);
    f.service = f.service.with_unmetered_members(true);
    f.app = router(f.service.clone(), vec![]);
    f.bridge().await;
    f.public_catalog().await;
    let admin = f.admin().await;
    let user = f.register("member", SEED, 201).await;
    let (a, u) = (token(&admin), token(&user));
    f.post("files/uploads", u, file_request(ROOT, "read-only"), 403)
        .await;
    for n in 0..65 {
        f.post(
            &format!("channels/0/messages?instance={ROOT}"),
            u,
            draft(n, "hello"),
            200,
        )
        .await;
    }
    for n in 0..28 {
        let mut data = file_request(ROOT, &format!("item{n}"));
        data["primary"]["sha256"] = json!(format!("{:064x}", n + 1));
        data["primary"]["bytes"] = if n < 3 { json!(256 << 20) } else { json!(1) };
        let plan = f.post("files/uploads", a, data, 200).await;
        if n == 0 {
            confirm_for_policy_tests(&f, &plan);
        }
    }
    let folder = f.get(&format!("files?instance={ROOT}"), u, 200).await;
    let id = folder["files"][0]["id"].as_i64().unwrap();
    for i in 0..2050 {
        let offset = (i % 256) << 20;
        f.get(&format!("files/{id}/download?offset={offset}"), u, 200)
            .await;
    }
    let usage = f.get("media", a, 200).await;
    assert_eq!(usage["quota_bytes"], 0);
    assert_eq!(usage["pending"], 27);
    let totals = &f.get("admin/media", a, 200).await["totals"];
    assert_eq!(totals["user_quota_bytes"], 0);
    assert_eq!(totals["total_quota_bytes"], 3 * 256 * 1024 * 1024 + 25);
    assert_eq!(
        f.post("files/uploads", a, file_request(ROOT, "over"), 413)
            .await["error"],
        "storage_full"
    );
    f.post("voice/tickets", u, json!({}), 200).await;
    f.post("logout", u, json!({}), 200).await;
    f.get(&format!("files/{id}/download?offset=0"), u, 401)
        .await;
}

#[tokio::test]
async fn folders_are_scoped_upload_is_independent_and_each_range_rechecks_access() {
    let f = super::super::media::setup(super::super::media::config(4 << 20));
    f.bridge().await;
    let owner = f.admin().await;
    let member = f.register("member", SEED, 201).await;
    let reader = f.register("reader", SEED, 201).await;
    let (a, m, b) = (token(&owner), token(&member), token(&reader));
    assert_eq!(f.get("files", b, 200).await["folders"], json!([]));
    f.public_catalog().await;
    let dir = format!("files?instance={ROOT}");
    let data = file_request(ROOT, "安装程序.exe");
    let upload = "files/uploads";
    let rules = |who: &Value, allow: &str, deny: &str| json!({"scope":"channel","resource":0,"subject":"user","subject_id":id(who),"allow":allow,"deny":deny});
    f.post(upload, m, data.clone(), 403).await;
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rules(&member, "2048", "0"),
        200,
    )
    .await;
    f.post(upload, m, data.clone(), 403).await;
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rules(&member, "8388608", "2048"),
        200,
    )
    .await;
    assert_eq!(f.get(&dir, m, 200).await["current"]["can_upload"], true);
    f.post(upload, m, file_request(LOUNGE, "other"), 403).await;
    for name in [
        "..",
        "../unsafe",
        "a/b",
        "x\\b",
        "foo\u{202e}.txt",
        "NUL.js",
        "a:stream",
        " .png",
        "a.png.",
    ] {
        f.post(upload, m, file_request(ROOT, name), 400).await;
    }
    let mut invalid = data.clone();
    invalid["primary"]["bytes"] = json!((256 << 20) + 1);
    f.post(upload, m, invalid, 400).await;
    let plan = f.post(upload, m, data.clone(), 200).await;
    let uid = plan["ticket"]["id"].as_i64().unwrap();
    assert_eq!(f.get(&dir, b, 200).await["files"], json!([]));
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rules(&member, "0", "8388608"),
        200,
    )
    .await;
    f.post(&format!("media/uploads/{uid}/confirm"), m, json!({}), 403)
        .await;
    f.call(
        "PUT",
        "admin/overrides",
        a,
        rules(&member, "8388608", "2048"),
        200,
    )
    .await;
    confirm_for_policy_tests(&f, &plan);
    let page = f.get(&dir, b, 200).await;
    let file = &page["files"][0];
    assert_eq!(file["name"], "安装程序.exe");
    assert_eq!(file["can_delete"], false);
    assert_eq!(page["current"]["can_upload"], false);
    assert!(!page.to_string().contains("private/"));
    for user in [a, m, b] {
        f.get(&format!("media/{uid}"), user, 404).await;
        f.get(&format!("media/{uid}/parts/primary?offset=0"), user, 404)
            .await;
    }
    let path = format!("files/{}", file["id"]);
    let chunk = |n| format!("{path}/download?offset={n}");
    let grant = f.get(&chunk(0), b, 200).await;
    let url = url::Url::parse(grant["url"].as_str().unwrap()).unwrap();
    assert!(url.path().contains("/private/") && !url.path().contains("exe"));
    assert!(
        url.query_pairs()
            .any(|(key, value)| key == "X-Amz-SignedHeaders" && value == "host;range")
    );
    assert_eq!(grant["range"], "bytes=0-1048575");
    assert_eq!(
        f.get(&chunk(1048576), b, 200).await["range"],
        "bytes=1048576-1048578"
    );
    for invalid in [1, 1048579, 2097152] {
        f.get(&chunk(invalid), b, 400).await;
    }
    f.call("DELETE", &path, b, Value::Null, 403).await;
    f.call("PUT", "admin/overrides", a, rules(&reader, "0", "256"), 200)
        .await;
    f.get(&dir, b, 404).await;
    assert_eq!(
        f.get("files", b, 200).await["folders"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    f.get(&chunk(1048576), b, 404).await;
    assert_eq!(
        f.post(upload, m, data.clone(), 200).await["state"],
        "reused"
    );
    assert_eq!(f.get(&dir, m, 200).await["current"]["count"], 1);
    assert_eq!(
        f.post(upload, m, file_request(ROOT, "无后缀"), 200).await["state"],
        "reused"
    );
    assert_eq!(f.get("media", m, 200).await["used_bytes"], 1048579);
    let other = f.post(upload, a, data, 200).await;
    assert_eq!(other["state"], "upload");
    let cancel = format!("files/uploads/{}", other["ticket"]["id"]);
    f.call("DELETE", &cancel, m, Value::Null, 404).await;
    f.call("DELETE", &cancel, a, Value::Null, 200).await;
    assert_eq!(f.get("media", a, 200).await["reserved_bytes"], 0);
    f.call("DELETE", &path, m, Value::Null, 200).await;
    f.get(&chunk(0), m, 404).await;
    let next = f.get(&dir, m, 200).await;
    let rest = format!("files/{}", next["files"][0]["id"]);
    f.get(&format!("{rest}/download?offset=0"), m, 200).await;
    f.call("DELETE", &rest, a, Value::Null, 200).await;
    assert_eq!(f.get("media", m, 200).await["used_bytes"], 0);
}

#[tokio::test]
async fn media_reuse_requires_matching_variants_and_forwarding_requires_a_readable_message() {
    let f = super::super::media::setup(super::super::media::config(4096));
    f.bridge().await;
    f.public_catalog().await;
    let owner = f.admin().await;
    let alice = f.register("alice", SEED, 201).await;
    let bob = f.register("bob", SEED, 201).await;
    let (a, m, b) = (token(&owner), token(&alice), token(&bob));
    let direct = f
        .call("PUT", &format!("direct/{}", id(&bob)), m, Value::Null, 200)
        .await;
    let key = direct["room"]["instance"].as_str().unwrap();
    f.get(&format!("files?instance={key}"), m, 404).await;
    let grant = |user: &Value| json!({"scope":"server","resource":1,"subject":"user","subject_id":id(user),"allow":"2048","deny":"0"});
    for user in [&alice, &bob] {
        f.call("PUT", "admin/overrides", a, grant(user), 200).await;
    }
    let img = super::super::media::file(b"image");
    let request = |instance: &str, preview: &[u8]| json!({"purpose":"image","channel":instance,"primary":img,"variant":super::super::media::file(preview)});
    let prepare = "media/prepare";
    let private = request(key, b"small");
    let plan = f.post(prepare, m, private.clone(), 200).await;
    let uid = confirm_for_policy_tests(&f, &plan);
    assert_eq!(
        f.post(prepare, m, private.clone(), 200).await["state"],
        "reused"
    );
    for (who, input) in [
        (m, request(key, b"other")),
        (m, request(ROOT, b"small")),
        (b, private),
    ] {
        assert_eq!(f.post(prepare, who, input, 200).await["state"], "upload");
    }
    let send = |n| {
        let mut msg = draft(n, "");
        msg["body"]["attachments"] = json!([{"kind":"image","upload_id":uid}]);
        msg
    };
    let part = format!("media/{uid}/parts/thumbnail?offset=0");
    let target = format!("channels/0/messages?instance={ROOT}");
    let channel = &direct["room"]["id"];
    f.get(&part, b, 404).await;
    f.post(&target, b, send(1), 404).await;
    let original = f
        .post(
            &format!("channels/{channel}/messages?instance={key}"),
            m,
            send(1),
            200,
        )
        .await;
    f.get(&part, a, 404).await;
    f.get(&part, b, 200).await;
    let forward = f.post(&target, b, send(2), 200).await;
    f.get(&part, a, 200).await;
    f.call(
        "DELETE",
        &format!("channels/0/messages/{}?instance={ROOT}", forward["id"]),
        b,
        Value::Null,
        200,
    )
    .await;
    f.get(&part, a, 404).await;
    f.call(
        "DELETE",
        &format!(
            "channels/{channel}/messages/{}?instance={key}",
            original["id"]
        ),
        m,
        Value::Null,
        200,
    )
    .await;
    f.get(&part, b, 404).await;
    f.post(&target, b, send(3), 404).await;
}
