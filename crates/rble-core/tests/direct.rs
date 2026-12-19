//! Against a dedicated loopback registry + real S3 store only.
use rble_core::{
    Client, Device, ServerAddress,
    upload::{Encoded, Purpose},
};
use std::{fs, path::PathBuf};

#[tokio::test]
#[ignore = "requires a fresh isolated TLS registry with direct uploads enabled"]
async fn direct_avatar_and_thumbnail() {
    let root = PathBuf::from(std::env::var_os("RBLE_MEDIA_TEST_ROOT").expect("test root"));
    let ca = fs::read(root.join("certificates/ca.pem")).unwrap();
    let client = Client::new(ServerAddress::new("127.0.0.1").unwrap(), Some(&ca)).unwrap();
    let password = fs::read_to_string(root.join("private/test-owner.local")).unwrap();
    let invite = fs::read_to_string(root.join("private/first-admin.invite")).unwrap();
    let owner = client
        .register(
            "local_test_owner",
            password.trim(),
            invite.trim(),
            &Device::native("direct-test".into()),
        )
        .await
        .unwrap();
    assert!(owner.media_usage().await.unwrap().enabled);
    let file = |name: &str| Encoded {
        path: root.join(name),
        mime: "image/png".into(),
        width: 1,
        height: 1,
        duration_ms: 0,
    };
    let avatar = owner
        .upload(Purpose::Avatar, None, file("tiny.png"), None)
        .await
        .unwrap();
    let profile = owner.select_avatar(Some(avatar.id)).await.unwrap();
    let asset = owner.asset(profile.avatar_asset_id.unwrap()).await.unwrap();
    assert_eq!(asset.asset["static_key"], avatar.objects[0].key);
    let image = owner
        .upload(
            Purpose::Image,
            None,
            file("tiny.png"),
            Some(file("tiny.png")),
        )
        .await
        .unwrap();
    assert_eq!(image.objects[1].kind, "thumbnail");
    assert_eq!(
        owner.confirm_upload(image.id).await.unwrap().objects[0].key,
        image.objects[0].key
    );
    let usage = owner.media_usage().await.unwrap();
    assert_eq!(usage.reserved_bytes, 0);
    assert_eq!(
        usage.used_bytes,
        3 * fs::metadata(root.join("tiny.png")).unwrap().len()
    );
    owner.logout().await.unwrap();
}
