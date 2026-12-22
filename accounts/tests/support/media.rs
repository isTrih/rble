use super::*;
use rble_accounts::{Storage, StorageConfig};
use rble_protocol::media::{PutGrant, Ticket};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use sha2::{Digest, Sha256};
use std::time::Duration;

pub(super) fn file(data: &[u8]) -> Value {
    json!({"bytes":data.len(),"sha256":format!("{:x}",Sha256::digest(data)),
        "mime":"image/webp","width":96,"height":96})
}
pub(super) fn config(quota: u64) -> StorageConfig {
    StorageConfig {
        endpoint: "https://s3.invalid".into(),
        region: "us-east-1".into(),
        virtual_host: false,
        public_base_url: "http://cdn.invalid/test/".into(),
        bucket: "rble-test".into(),
        access_key: rand::random::<u64>().to_string(),
        secret_key: rand::random::<u128>().to_string(),
        quota_bytes: quota,
        total_quota_bytes: None,
        allow_http: false,
    }
}
pub(super) fn setup(config: StorageConfig) -> Fixture {
    let mut f = Fixture::new();
    f.service = f.service.with_media(Some(Storage::new(config).unwrap()));
    f.app = router(f.service.clone(), vec![]);
    f
}

#[tokio::test]
async fn permissions_quota_and_signed_headers() {
    let f = setup(config(12));
    let member = f.register("member", SEED, 201).await;
    let admin = f.admin().await;
    let input = json!({"purpose":"avatar","primary":file(b"1234567")});
    f.post("media/uploads", "", input.clone(), 401).await;
    f.post("media/uploads", token(&member), input.clone(), 201)
        .await;
    f.get("admin/media", token(&member), 403).await;
    let a = token(&admin);
    let attempt = || f.raw("POST", "media/uploads", a, input.clone());
    let (first, second) = tokio::join!(attempt(), attempt());
    let mut responses = [first, second];
    responses.sort_by_key(|r| r.0);
    let [(success, one), (failure, two)] = responses;
    assert_eq!([success, failure], [201, 413]);
    assert_eq!(two["error"], "quota_exceeded");
    let ticket: Ticket = serde_json::from_value(one).unwrap();
    assert_eq!(ticket.confirm_until - ticket.expires_at, 720);
    assert_eq!(ticket.uploads.len(), 1);
    let grant = &ticket.uploads[0];
    let url = url::Url::parse(&grant.url).unwrap();
    assert_eq!(url.host_str(), Some("s3.invalid"));
    assert!(url.path().starts_with("/rble-test/incoming/"));
    assert_eq!(grant.headers["content-type"], "image/webp");
    assert_eq!(grant.headers["content-length"], "7");
    assert_eq!(grant.headers["if-none-match"], "*");
    assert!(
        url.query_pairs()
            .any(|(key, v)| key == "X-Amz-SignedHeaders"
                && v == "content-length;content-type;host;if-none-match;x-amz-checksum-sha256")
    );
    assert!(
        url.query_pairs()
            .any(|(key, v)| key == "X-Amz-Expires" && v == "180")
    );
    let quota = f.get("media", a, 200).await;
    assert_eq!(quota["reserved_bytes"], 7);
    assert_eq!(quota["used_bytes"], 0);
    let id = ticket.id;
    f.post(
        &format!("media/uploads/{id}/confirm"),
        token(&member),
        json!({}),
        404,
    )
    .await;
    f.get(&format!("media/{id}"), a, 404).await;
    let stored = f
        .db()
        .query_row("SELECT request FROM upload_intents WHERE id=?", [id], |r| {
            r.get::<_, String>(0)
        })
        .unwrap();
    assert!(!stored.contains("http") && !stored.to_lowercase().contains("signature"));
    f.db()
        .execute(
            "UPDATE upload_intents SET created_at=1,expires_at=2 WHERE id=?",
            [id],
        )
        .unwrap();
    f.post(&format!("media/uploads/{id}/confirm"), a, json!({}), 410)
        .await;
    assert_eq!(f.get("media", a, 200).await["reserved_bytes"], 0);
    f.post("media/uploads", a, input, 201).await;
}

#[tokio::test]
async fn policies_reject_unbounded_or_opaque_payloads() {
    let f = setup(config(1024 * 1024));
    let admin = f.admin().await;
    let a = token(&admin);
    let still = file(b"photo");
    let mut gif = still.clone();
    gif["mime"] = json!("image/gif");
    let mut huge = still.clone();
    huge["bytes"] = json!(1024 * 1024 * 1024u64);
    let mut hash = still.clone();
    hash["sha256"] = json!("0".repeat(63));
    for bad in [
        json!({"purpose":"avatar","primary":gif}),
        json!({"purpose":"image","primary":still}),
        json!({"purpose":"video","primary":still,"variant":still}),
        json!({"purpose":"avatar","primary":huge}),
        json!({"purpose":"avatar","primary":hash}),
        json!({"purpose":"avatar","primary":still,"data":"binary"}),
        json!({"purpose":"avatar","primary":still,"channel":"1".repeat(32)}),
        json!({"purpose":"avatar","primary":still,"variant":still}),
        json!({"purpose":"cosmetic","primary":still,"object_key":"arbitrary"}),
    ] {
        f.post("media/uploads", a, bad, 400).await;
    }
    let request = Request::post("/api/v1/media/uploads")
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::AUTHORIZATION, format!("Bearer {a}"))
        .body(Body::from("bytes"))
        .unwrap();
    assert_eq!(f.app.clone().oneshot(request).await.unwrap().status(), 415);
    assert_eq!(f.get("media", a, 200).await["reserved_bytes"], 0);
    for i in 0..9 {
        f.post(
            "media/uploads",
            a,
            json!({"purpose":"avatar","primary":still}),
            if i < 8 { 201 } else { 429 },
        )
        .await;
    }
}

async fn direct(http: &reqwest::Client, grant: &PutGrant, bytes: &[u8], mime: &str) -> u16 {
    let mut put = http.put(&grant.url);
    for (k, v) in &grant.headers {
        if k != "content-length" && k != "content-type" {
            put = put.header(k, v);
        }
    }
    put.header("content-type", mime)
        .body(bytes.to_vec())
        .send()
        .await
        .unwrap_or_else(|_| panic!("direct PUT transport failed"))
        .status()
        .as_u16()
}

#[tokio::test]
#[ignore = "Run with bun --no-env-file ops/test-media.ts and a local RustFS binary"]
async fn real_store() {
    let port: u16 = std::env::var("RBLE_TEST_PORT").unwrap().parse().unwrap();
    let read = |k: &str| std::fs::read_to_string(std::env::var_os(k).unwrap()).unwrap();
    let c = StorageConfig {
        endpoint: format!("http://127.0.0.1:{port}"),
        allow_http: true,
        access_key: read("MEDIA_S3_ACCESS_KEY_FILE"),
        secret_key: read("MEDIA_S3_SECRET_KEY_FILE"),
        ..config(1024)
    };
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let bucket = Bucket::new(
        c.endpoint.parse().unwrap(),
        UrlStyle::Path,
        c.bucket.clone(),
        c.region.clone(),
    )
    .unwrap();
    let credentials = Credentials::new(c.access_key.clone(), c.secret_key.clone());
    let create = bucket
        .create_bucket(&credentials)
        .sign(Duration::from_secs(40));
    let rc = http
        .put(create)
        .header("content-length", "0")
        .send()
        .await
        .unwrap_or_else(|_| panic!("create failed"))
        .status();
    assert!(rc.is_success(), "create bucket status {rc}");
    let f = setup(c);
    let admin = f.admin().await;
    let a = token(&admin);
    let input = json!({"purpose":"image","primary":file(b"picture"),"variant":file(b"small")});
    let ticket: Ticket =
        serde_json::from_value(f.post("media/uploads", a, input, 201).await).unwrap();
    let confirm = format!("media/uploads/{}/confirm", ticket.id);
    f.post(&confirm, a, json!({}), 409).await;
    let primary = &ticket.uploads[0];
    assert!(
        direct(&http, primary, b"picture", "image/png").await >= 400,
        "type not enforced"
    );
    assert!(
        direct(&http, primary, b"pictures", "image/webp").await >= 400,
        "size not enforced"
    );
    assert!(
        direct(&http, primary, b"changed", "image/webp").await >= 400,
        "checksum not enforced"
    );
    assert_eq!(direct(&http, primary, b"picture", "image/webp").await, 200);
    assert_eq!(direct(&http, primary, b"picture", "image/webp").await, 412);
    f.post(&confirm, a, json!({}), 409).await;
    assert_eq!(
        direct(&http, &ticket.uploads[1], b"small", "image/webp").await,
        200
    );
    let attempt = || f.raw("POST", &confirm, a, json!({}));
    let (first, second) = tokio::join!(attempt(), attempt());
    let mut responses = [first, second];
    responses.sort_by_key(|r| r.0);
    let [(ok, media), (other, result)] = responses;
    assert_eq!(ok, 200);
    match other {
        200 => assert_eq!(result, media),
        409 => assert_eq!(result["error"], "confirmation_in_progress"),
        _ => panic!("unexpected concurrent confirmation status {other}"),
    }
    assert_eq!(media["objects"][1]["kind"], "thumbnail");
    assert_eq!(media["public_base_url"], "http://cdn.invalid/test");
    assert_eq!(media, f.post(&confirm, a, json!({}), 200).await);
    assert_eq!(f.get("media", a, 200).await["used_bytes"], 12);
    let key = media["objects"][0]["key"].as_str().unwrap();
    assert!(key.starts_with("media/"));
    let get = bucket
        .get_object(Some(&credentials), key)
        .sign(Duration::from_secs(30));
    let res = http
        .get(get)
        .send()
        .await
        .unwrap_or_else(|_| panic!("client download failed"));
    assert_eq!(&res.bytes().await.unwrap()[..], b"picture");
    let db = f.db();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM outbox WHERE type='media.confirmed'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    let resource = format!("admin/media/{}", ticket.id);
    f.call("DELETE", &resource, a, Value::Null, 200).await;
    f.get(&format!("media/{}", ticket.id), a, 404).await;
    verify_asset_lifecycle(&f, &admin, &http).await;
    let worker = tokio::spawn(f.service.clone().clean_media());
    for _ in 0..50 {
        if db
            .query_row(
                "SELECT cleanup_after IS NULL FROM upload_intents WHERE id=?",
                [ticket.id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    worker.abort();
    let head = bucket
        .head_object(Some(&credentials), key)
        .sign(Duration::from_secs(30));
    assert_eq!(
        http.head(head)
            .send()
            .await
            .unwrap_or_else(|_| panic!("head failed"))
            .status(),
        404
    );
}

async fn verify_asset_lifecycle(f: &Fixture, admin: &Value, http: &reqwest::Client) {
    let a = token(admin);
    let other = f.register("viewer", SEED, 201).await;
    let m = token(&other);
    for purpose in ["avatar", "cosmetic"] {
        let mut animation = file(b"animation");
        animation["mime"] = json!("application/vnd.rive");
        animation["duration_ms"] = json!(800);
        let ticket: Ticket = serde_json::from_value(
            f.post(
                "media/uploads",
                a,
                json!({"purpose":purpose,"primary":file(b"still"),"variant":animation}),
                201,
            )
            .await,
        )
        .unwrap();
        let upload = ticket.id;
        let select = json!({"upload_id":upload});
        f.call("PUT", "me/avatar", a, select.clone(), 404).await;
        f.call("PUT", "me/avatar", m, select.clone(), 403).await;
        assert_eq!(
            direct(http, &ticket.uploads[0], b"still", "image/webp").await,
            200
        );
        assert_eq!(
            direct(
                http,
                &ticket.uploads[1],
                b"animation",
                "application/vnd.rive"
            )
            .await,
            200
        );
        let result = f
            .post(
                &format!("media/uploads/{upload}/confirm"),
                a,
                json!({}),
                200,
            )
            .await;
        let mut badge = item("badge");
        badge["asset"] = json!({"static_key":result["objects"][0]["key"],"static_format":"webp",
            "animated_key":result["objects"][1]["key"],"animated_format":"rive","width":96,"height":96});
        let key = if purpose == "avatar" {
            f.post("admin/cosmetics", a, badge, 400).await;
            let updated = f.call("PUT", "me/avatar", a, select.clone(), 200).await;
            let key = updated["user"]["avatar_asset_id"].as_i64().unwrap();
            assert_eq!(
                updated,
                f.call("PUT", "me/avatar", a, select.clone(), 200).await
            );
            let cards = f
                .post("members/cards", m, json!({"ids":[id(admin)]}), 200)
                .await;
            assert_eq!(cards["members"][0]["avatar_asset_id"], key);
            f.call("DELETE", "me/avatar", a, Value::Null, 200).await;
            f.get(&format!("assets/{key}"), m, 404).await;
            assert_eq!(
                updated["user"]["avatar_asset_id"],
                f.call("PUT", "me/avatar", a, select, 200).await["user"]["avatar_asset_id"]
            );
            key
        } else {
            f.call("PUT", "me/avatar", a, select, 404).await;
            let mut fake = badge.clone();
            fake["asset"]["width"] = json!(200);
            f.post("admin/cosmetics", a, fake, 400).await;
            let cosmetic = f.post("admin/cosmetics", a, badge, 200).await;
            let grant = f
                .post(
                    &format!("admin/users/{}/grants", id(&other)),
                    a,
                    json!({"cosmetic_id":cosmetic["id"]}),
                    200,
                )
                .await;
            let outfit = f
                .call(
                    "PUT",
                    "me/equipment",
                    m,
                    json!({"grant_ids":[grant["id"]]}),
                    200,
                )
                .await;
            outfit["equipment"]["badge"][0]["asset_id"]
                .as_i64()
                .unwrap()
        };
        let descriptor = f.get(&format!("assets/{key}"), m, 200).await;
        assert_eq!(descriptor["asset"]["animated_format"], "rive");
        let resources = descriptor["resources"].as_object().unwrap();
        assert_eq!(resources.len(), 2);
        for item in result["objects"].as_array().unwrap() {
            assert_eq!(resources[item["key"].as_str().unwrap()], item["metadata"]);
        }
        assert_eq!(descriptor["static_file"], result["objects"][0]["metadata"]);
        let cosmetic = &descriptor["cosmetic"];
        if purpose == "avatar" {
            assert!(cosmetic.is_null());
        } else {
            assert_eq!(cosmetic["kind"], "badge");
            assert_eq!(cosmetic["revision"], 1);
            assert!(cosmetic["style"].is_object());
            assert_eq!(cosmetic.as_object().unwrap().len(), 4);
        }
        assert_eq!(
            descriptor["asset"]["static_key"],
            result["objects"][0]["key"]
        );
        f.get(&format!("media/{upload}"), m, 404).await;
        f.call(
            "DELETE",
            &format!("admin/media/{upload}"),
            m,
            Value::Null,
            403,
        )
        .await;
        f.call(
            "DELETE",
            &format!("admin/media/{upload}"),
            a,
            Value::Null,
            200,
        )
        .await;
        f.get(&format!("assets/{key}"), m, 404).await;
        assert!(f.get("me", a, 200).await["user"]["avatar_asset_id"].is_null());
        assert!(
            f.get("me", m, 200).await["user"]["equipment"]
                .get("badge")
                .is_none()
        );
    }
    let stats = f.get(&format!("admin/media?q={}", id(admin)), a, 200).await;
    assert_eq!(stats["totals"]["used_bytes"], 0);
    assert_eq!(stats["totals"]["awaiting_cleanup"], 3);
    assert_eq!(
        f.get(&format!("admin/media?q={}", id(&other)), a, 200)
            .await["items"],
        json!([])
    );
}

#[tokio::test]
async fn aggregate_media_limit_is_atomic_across_uploaders() {
    let mut c = config(11);
    c.total_quota_bytes = Some(12);
    let f = setup(c);
    let owner = f.admin().await;
    let subscriber = f.register("reader", SEED, 201).await;
    let a = token(&owner);
    let role = f
        .post(
            "admin/roles",
            a,
            json!({"name":"uploader","priority":10,"permissions":"2048"}),
            200,
        )
        .await;
    f.call(
        "PUT",
        &format!("admin/users/{}/roles/{}", id(&subscriber), role["id"]),
        a,
        json!({}),
        200,
    )
    .await;
    let renewed = f.login("reader", PW, 200).await;
    let submit = |who| {
        f.raw(
            "POST",
            "media/uploads",
            who,
            json!({"purpose":"avatar","primary":file(b"1234567")}),
        )
    };
    let (one, two) = tokio::join!(submit(a), submit(token(&renewed)));
    let mut responses = [one, two];
    responses.sort_by_key(|r| r.0);
    assert_eq!(responses[0].0, 201);
    assert_eq!(responses[1].0, 413);
    assert_eq!(responses[1].1["error"], "storage_full");
    let report = f.get("admin/media", a, 200).await;
    assert_eq!(report["totals"]["user_quota_bytes"], 11);
    assert_eq!(report["totals"]["total_quota_bytes"], 12);
    assert_eq!(report["totals"]["reserved_bytes"], 7);
    let id = responses[0].1["id"].as_i64().unwrap();
    f.db()
        .execute(
            "UPDATE upload_intents SET state='removed',cleanup_after=1 WHERE id=?",
            [id],
        )
        .unwrap();
    assert_eq!(submit(a).await.0, 413);
    f.db()
        .execute(
            "UPDATE upload_intents SET cleanup_after=NULL WHERE id=?",
            [id],
        )
        .unwrap();
    assert_eq!(submit(a).await.0, 201);
}

#[tokio::test]
async fn channel_icons_require_management_binding_visibility_and_revision() {
    let f = setup(config(1024));
    let admin = f.admin().await;
    let member = f.register("visitor", SEED, 201).await;
    let a = token(&admin);
    let m = token(&member);
    let room = "a".repeat(32);
    let alternate = "b".repeat(32);
    f.db().execute("INSERT INTO channels(instance,server,channel,native_guard) VALUES(?1,1,30,0),(?2,1,31,0)",[&room,&alternate]).unwrap();
    let mut input = json!({"purpose":"channel_icon","channel":room,"primary":file(b"icon")});
    f.post("media/uploads", m, input.clone(), 403).await;
    let ticket = f.post("media/uploads", a, input.clone(), 201).await;
    input["primary"]["height"] = json!(48);
    f.post("media/uploads", a, input, 400).await;
    let id = ticket["id"].as_i64().unwrap();
    let route = format!("admin/channels/{room}");
    let path = format!("media/{id}");
    let mut profile = f.get(&route, a, 200).await["profile"].clone();
    profile["icon_upload_id"] = json!(id);
    profile["avatar"] = json!("🎧");
    f.call("PUT", &route, a, profile.clone(), 404).await;
    let db = f.db();
    db.execute(
        "UPDATE upload_intents SET state='confirmed',confirmed_at=created_at WHERE id=?",
        [id],
    )
    .unwrap();
    db.execute("INSERT INTO media_objects SELECT id,'primary',destination||'/primary','stub' FROM upload_intents WHERE id=?",[id]).unwrap();
    f.call(
        "PUT",
        &format!("admin/channels/{alternate}"),
        a,
        profile.clone(),
        404,
    )
    .await;
    f.get(&path, m, 404).await;
    let chosen = f.call("PUT", &route, a, profile.clone(), 200).await;
    assert_eq!(chosen["icon_upload_id"], id);
    f.call("PUT", &route, a, profile, 409).await;
    let read = f.get(&path, m, 200).await;
    assert!(
        read["objects"][0]["key"]
            .as_str()
            .unwrap()
            .starts_with("private/")
    );
    assert_eq!(
        f.get("channels", m, 200).await["channels"][0]["icon_upload_id"],
        id
    );
    let saved = f
        .call("PUT", &route, a, chosen["profile"].clone(), 200)
        .await;
    assert_eq!(saved["icon_upload_id"], id);
    let mut clear = saved["profile"].clone();
    clear["icon_upload_id"] = json!(0);
    let empty = f.call("PUT", &route, a, clear, 200).await;
    assert!(empty["icon_upload_id"].is_null());
    assert_eq!(empty["profile"]["avatar"], "🎧");
    f.get(&path, m, 404).await;
    let mut restore = empty["profile"].clone();
    restore["icon_upload_id"] = json!(id);
    f.call("PUT", &route, a, restore, 200).await;
    f.call("DELETE", &format!("admin/media/{id}"), a, Value::Null, 200)
        .await;
    assert!(f.get(&route, a, 200).await["icon_upload_id"].is_null());
}

#[tokio::test]
async fn profile_cover_is_an_independent_owned_slot() {
    let f = setup(config(1024));
    let first = f.admin().await;
    let member = f.register("daylight", SEED, 201).await;
    let me = token(&member);
    let other = token(&first);
    let mut input = json!({"purpose":"profile_cover","primary":file(b"hill")});
    input["primary"]["width"] = json!(240);
    let mut invalid = input.clone();
    invalid["variant"] = file(b"extraneous");
    f.post("media/uploads", me, invalid, 400).await;
    let ticket = f.post("media/uploads", me, input, 201).await;
    let upload = ticket["id"].as_i64().unwrap();
    let select = json!({"upload_id":upload});
    f.call("PUT", "me/cover", me, select.clone(), 404).await;
    // Supply a confirmed object in the fixture. No network credentials or
    // object storage are needed to exercise selection and visibility.
    let db = f.db();
    db.execute(
        "UPDATE upload_intents SET state='confirmed',confirmed_at=created_at WHERE id=?",
        [upload],
    )
    .unwrap();
    db.execute("INSERT INTO media_objects SELECT id,'primary',destination||'/primary','stub' FROM upload_intents WHERE id=?", [upload]).unwrap();
    f.call("PUT", "me/cover", other, select.clone(), 404).await;
    f.call("PUT", "me/avatar", me, select.clone(), 404).await;
    let chosen = f.call("PUT", "me/cover", me, select.clone(), 200).await;
    let asset = chosen["user"]["cover_asset_id"].as_i64().unwrap();
    assert!(chosen["user"]["avatar_asset_id"].is_null());
    assert_eq!(
        chosen["user"]["profile_revision"],
        f.call("PUT", "me/cover", me, select.clone(), 200).await["user"]["profile_revision"]
    );
    let cards = f
        .post("members/cards", other, json!({"ids":[id(&member)]}), 200)
        .await;
    assert_eq!(cards["members"][0]["cover_asset_id"], asset);
    let path = format!("assets/{asset}");
    let artwork = f.get(&path, other, 200).await;
    assert_eq!(artwork["profile_cover"], true);
    assert_eq!(artwork["static_file"]["width"], 240);
    f.call("DELETE", "me/cover", me, Value::Null, 200).await;
    f.get(&path, other, 404).await;
    assert_eq!(
        f.call("PUT", "me/cover", me, select, 200).await["user"]["cover_asset_id"],
        asset
    );
    f.call(
        "DELETE",
        &format!("admin/media/{upload}"),
        other,
        Value::Null,
        200,
    )
    .await;
    f.get(&path, other, 404).await;
    assert!(f.get("me", me, 200).await["user"]["cover_asset_id"].is_null());
}
