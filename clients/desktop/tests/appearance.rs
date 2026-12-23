//! Prepare only the ephemeral TLS and RustFS lab. All clients then see the
//! same real public references through login, IM and voice member cards.
use rble_core::{
    Client, Device, ServerAddress, Session,
    admin::Operation,
    pictures::{DecorationKey, PreviewStore},
};
use serde_json::{Value, json};
use std::{fs, path::Path};
use webp::{AnimEncoder, AnimFrame, Encoder, WebPConfig};

const SIZE: u32 = 96;
fn pixels(shape: &str, alternate: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as i32 * 2 - 95;
            let dy = y as i32 * 2 - 95;
            let radius = dx * dx + dy * dy;
            let iris = if alternate {
                [18, 170, 137, 255]
            } else {
                [100, 80, 221, 255]
            };
            let color = match shape {
                "rim" if (82 * 82..94 * 94).contains(&radius) => iris,
                "star" if dx.abs() * dy.abs() < 650 && radius < 84 * 84 => [255, 184, 32, 255],
                "pin" if (dx - 60).abs() + (dy + 60).abs() < 31 => [245, 158, 25, 255],
                "face" if radius < 96 * 96 => [91, 194, 201, 255],
                "card" if x < 5 || y < 5 || x >= SIZE - 5 || y >= SIZE - 5 => iris,
                "card" => [149, 188, 252, 160],
                _ => [0; 4],
            };
            bytes.extend_from_slice(&color);
        }
    }
    bytes
}

async fn upload(owner: &Session, dir: &Path, shape: &str) -> Value {
    let image = pixels(shape, false);
    let animated = matches!(shape, "card" | "rim");
    let path = if animated {
        let config = WebPConfig::new().unwrap();
        let mut stream = AnimEncoder::new(SIZE, SIZE, &config);
        let alt = pixels(shape, true);
        stream.add_frame(AnimFrame::from_rgba(&image, SIZE, SIZE, 0));
        stream.add_frame(AnimFrame::from_rgba(&alt, SIZE, SIZE, 360));
        let path = dir.join(format!("{shape}-720.webp"));
        fs::write(&path, stream.encode().as_ref()).unwrap();
        path
    } else {
        let path = dir.join(format!("{shape}.webp"));
        fs::write(
            &path,
            Encoder::from_rgba(&image, SIZE, SIZE)
                .encode_lossless()
                .as_ref(),
        )
        .unwrap();
        path
    };
    let imported = owner.upload_cosmetic(path.clone()).await.unwrap();
    let artwork = imported.artwork().expect("local draft preview");
    assert!(artwork.path.is_file());
    assert_eq!(
        artwork.motion.as_ref().is_some_and(|m| m.path.is_file()),
        animated
    );
    assert_eq!(imported.asset["animated_key"].is_string(), animated);
    if animated {
        let repeated = owner.upload_cosmetic(path).await.unwrap();
        assert_eq!(repeated.asset, imported.asset);
        assert!(repeated.artwork().unwrap().motion.unwrap().path.is_file());
    }
    imported.asset
}

#[tokio::test]
#[ignore = "called by the loopback native UI verifier only"]
async fn equip_lab_owner() {
    let root = std::path::PathBuf::from(std::env::var_os("RBLE_MEDIA_TEST_ROOT").unwrap());
    assert!(
        root.file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("media-")
    );
    let client = Client::new(
        ServerAddress::new("127.0.0.1").unwrap(),
        Some(&fs::read(root.join("certificates/ca.pem")).unwrap()),
    )
    .unwrap();
    let key = fs::read_to_string(root.join("private/test-owner.local")).unwrap();
    let owner = client
        .login(
            "local_test_owner",
            key.trim(),
            &Device::native("appearance-ui".into()),
        )
        .await
        .unwrap();
    let owner = owner.with_upload_cache(&root);
    let rim = upload(&owner, &root, "rim").await;
    let invite = fs::read_to_string(root.join("private/member.invite")).unwrap();
    let member = client
        .register(
            "art_reader",
            &rble_core::chat::nonce(),
            invite.trim(),
            &Device::native("appearance-reader".into()),
        )
        .await
        .unwrap();
    assert!(matches!(
        member.upload_cosmetic(root.join("rim-720.webp")).await,
        Err(rble_core::Error::Api(403, _))
    ));
    member.logout().await.unwrap();
    let star = upload(&owner, &root, "star").await;
    let pin = upload(&owner, &root, "pin").await;
    let face = upload(&owner, &root, "face").await;
    let card = upload(&owner, &root, "card").await;
    let mut grants = Vec::new();
    for (kind, name, asset, style) in [
        ("avatar", "海风", &face, json!({})),
        ("avatar_frame", "双色环", &rim, json!({"layers":[pin]})),
        (
            "title",
            "集结",
            &card,
            json!({"text":"领航员","color":"#F9FFFF","gradient":["#7553DF","#42D6B7"]}),
        ),
        ("badge", "星火", &star, json!({})),
        ("profile_background", "海浪", &card, json!({})),
        ("ui_background", "潮汐", &card, json!({})),
        (
            "chat_bubble",
            "海湾",
            &card,
            json!({"insets":[9,9,9,9],"padding":[8,20,8,12],
            "text_color":"#112450","link_color":"#005799","corner":star}),
        ),
    ] {
        let added = owner
            .administer(Operation::Cosmetic {
                id: None,
                body: json!({"kind":kind,"name":name,"asset":asset,"style":style}),
            })
            .await
            .unwrap();
        let grant = owner
            .administer(Operation::Grant {
                user: owner.user.id as u64,
                cosmetic_id: added["id"].as_u64().unwrap(),
                expires_at: None,
            })
            .await
            .unwrap();
        grants.push(grant["id"].as_i64().unwrap());
    }
    owner.wear(&grants).await.unwrap();
    let profile = owner.profile().await.unwrap();
    assert_eq!(profile.equipment.as_object().unwrap().len(), 7);
    assert_eq!(profile.equipment["title"][0]["label"], "领航员");
    let base = owner.media_usage().await.unwrap().public_base_url.unwrap();
    let store = PreviewStore::new(&root, &owner, &base).unwrap();
    let inventory = owner.inventory().await.unwrap();
    for grant in grants {
        let item = inventory
            .grants
            .iter()
            .find(|g| g.grant_id == grant)
            .unwrap();
        let key = DecorationKey {
            asset_id: item.asset_id,
            revision: item.revision,
            motion: true,
        };
        let art = store.decoration(&owner, key).await.unwrap();
        assert!(art.base.path.is_file());
        assert_eq!(art.kind, item.kind);
        if item.kind == "avatar_frame" {
            assert_eq!(art.layers.len(), 1);
            assert_eq!(art.base.motion.unwrap().delays.len(), 2);
        }
    }
    owner.logout().await.unwrap();
}
