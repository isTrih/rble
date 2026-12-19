use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rble_protocol::release::{MIB, PLATFORMS, ROOT};

fn validate(
    bytes: &[u8],
    key: &[u8],
    target: &str,
    running: &str,
    build: u32,
    now: u64,
) -> Result<Option<Offer>> {
    let m = release::verify(bytes, key, now)?.manifest;
    select(&m, target, running, build, now, 0)
}
use ring::{
    rand::SystemRandom,
    signature::{Ed25519KeyPair, KeyPair},
};
use serde_json::{Value, json};

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn fixture(now: u64, dummy: &[u8]) -> Value {
    let hash = digest(dummy);
    let packages = PLATFORMS.map(|(platform,suffix)| {
        let stem = format!("Rble-0.1.0-5-{platform}");
        let full = json!({"file":format!("{stem}{suffix}"),"size":dummy.len(),"sha256":hash});
        let mut result=full.clone();
        if platform!="android-arm64" {
            result["file"]=json!(format!("{stem}-update.{}",if platform=="windows-x64" {"exe"} else {"pkg"}));
        }
        json!({"platform":platform,"version":"0.1.0","build":5,"full":full,
            "deltas":[{"format":"zstd-prefix-v1","from_build":4,
            "base_size":dummy.len(),"base_sha256":hash,
            "patch":{"file":format!("{stem}-from-4.zst"),"size":123,"sha256":hash},"result":result}]})
    });
    json!({"schema":2,"channel":"preview","issued":now,"expires":now+8000,"packages":packages})
}

#[tokio::test]
async fn checks_signed_version_origin_arch_time_and_reuses_validated_installers() {
    let pair = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let signer = Ed25519KeyPair::from_pkcs8(pair.as_ref()).unwrap();
    let dummy = vec![0; MIB as usize];
    let now = clock().unwrap();
    let m = fixture(now, &dummy);
    let encode = |msg: &Value| {
        let bytes = serde_json::to_vec(msg).unwrap();
        serde_json::to_vec(&json!({"payload": B64.encode(&bytes), "signature": B64.encode(signer.sign(&bytes).as_ref())})).unwrap()
    };
    let inspect = |bytes: &[u8], platform: &str, build, now| {
        validate(
            bytes,
            signer.public_key().as_ref(),
            platform,
            "0.1.0",
            build,
            now,
        )
    };
    let bytes = encode(&m);
    for (target, _) in PLATFORMS {
        let offer = inspect(&bytes, target, 4, now).unwrap().unwrap();
        assert_eq!(offer.build(), 5);
        assert!(offer.delta.is_some());
        assert!(
            inspect(&bytes, target, 2, now)
                .unwrap()
                .unwrap()
                .delta
                .is_none()
        );
        assert!(inspect(&bytes, target, 5, now).unwrap().is_none());
        assert!(matches!(inspect(&bytes, target, 6, now), Err(Issue::Stale)));
        assert!(matches!(
            inspect(&bytes, target, 4, now + 8000),
            Err(Issue::Stale)
        ));
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join(offer.file());
        fs::write(&path, &dummy).unwrap();
        let saved = offer
            .download(folder.path(), None, |_| panic!("unexpected download"))
            .await
            .unwrap();
        assert_eq!(saved, path);
        fs::write(&path, vec![1; dummy.len()]).unwrap();
        assert_eq!(offer.verified(&path), Err(Issue::Invalid));
    }
    assert!(inspect(&bytes, "windows-arm64", 4, now).is_err());
    assert!(matches!(
        validate(
            &bytes,
            signer.public_key().as_ref(),
            "windows-x64",
            "1.0.0",
            3,
            now
        ),
        Err(Issue::Stale)
    ));
    assert!(
        validate(
            &bytes,
            &B64.decode(ROOT.trim()).unwrap(),
            "windows-x64",
            "0.1.0",
            4,
            now
        )
        .is_err()
    );
    assert_eq!(B64.decode(ROOT.trim()).unwrap().len(), 32);
    let mut tampered = bytes.clone();
    tampered[24] ^= 1;
    assert!(inspect(&tampered, "windows-x64", 4, now).is_err());
    for (ptr, bad) in [
        ("/packages/0/full/file", json!("../setup.exe")),
        ("/packages/0/full/size", json!(MIB * 200)),
        ("/packages/1/platform", json!("windows-x64")),
        ("/packages/1/deltas/0/from_build", json!(5)),
        (
            "/packages/2/deltas/0/patch/file",
            json!("https://example.invalid/app"),
        ),
        ("/packages/2/deltas/0/patch/size", json!(MIB + 1)),
        ("/packages/2/deltas/0/result/sha256", json!("a".repeat(64))),
        ("/packages/0/deltas/0/format", json!("unknown")),
        ("/packages/1/deltas/0/base_size", json!(MIB * 200)),
        ("/packages/0/deltas/0/result/file", json!("Rble.exe")),
        ("/channel", json!("wrong")),
        ("/issued", json!(now + 905)),
        ("/expires", json!(now + 122 * 86400)),
    ] {
        let mut manifest = m.clone();
        *manifest.pointer_mut(ptr).unwrap() = bad;
        assert!(
            inspect(&encode(&manifest), "windows-x64", 4, now).is_err(),
            "{ptr}"
        );
    }
}

#[test]
fn v3_checks_rollout_start_minimum_channel_and_monotonic_revisions() {
    let secret = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let signer = Ed25519KeyPair::from_pkcs8(secret.as_ref()).unwrap();
    let now = clock().unwrap();
    let inspect = |m: &Value| {
        let bytes = serde_json::to_vec(m).unwrap();
        let envelope=serde_json::to_vec(&json!({"payload":B64.encode(&bytes),"signature":B64.encode(signer.sign(&bytes).as_ref())})).unwrap();
        assert!(release::official(&envelope, Channel::Preview, now).is_err());
        release::verify(&envelope, signer.public_key().as_ref(), now)
    };
    let mut m = fixture(now, &vec![0; MIB as usize]);
    m["schema"] = json!(3);
    assert!(inspect(&m).is_err());
    for item in m["packages"].as_array_mut().unwrap() {
        item["policy"] =
            json!({"minimum_build":3,"starts_at":now+10,"rollout_bps":200,"icon_pack_version":2});
    }
    let dir = tempfile::tempdir().unwrap();
    for track in [Channel::Preview, Channel::Beta, Channel::Stable] {
        m["channel"] = json!(track);
        let verified = inspect(&m).unwrap();
        let manifest = verified.manifest;
        assert_eq!(manifest.channel, track);
        let offer =
            |build, bucket, t| select(&manifest, "windows-x64", "0.1.0", build, t, bucket).unwrap();
        assert!(offer(2, 9999, now).is_none());
        assert!(offer(2, 9999, now + 10).unwrap().required());
        assert!(offer(3, 200, now + 10).is_none());
        assert!(!offer(4, 199, now + 10).unwrap().required());
        let bucket = remember(dir.path(), &manifest).unwrap();
        assert!(bucket < 10_000);
        assert_eq!(remember(dir.path(), &manifest).unwrap(), bucket);
        let mut next = manifest.clone();
        next.issued += 1;
        next.packages[1].policy.as_mut().unwrap().rollout_bps = 10_000;
        assert_eq!(remember(dir.path(), &next).unwrap(), bucket);
        assert_eq!(remember(dir.path(), &manifest), Err(Issue::Stale));
        next.issued += 1;
        next.packages[1].full.sha256 = "c".repeat(64);
        assert_eq!(remember(dir.path(), &next), Err(Issue::Stale));
    }
    for (field, value) in [
        ("minimum_build", json!(6)),
        ("minimum_build", json!(0)),
        ("icon_pack_version", json!(0)),
        ("rollout_bps", json!(10001)),
        ("starts_at", json!(now + 8000)),
        ("script", json!("x")),
    ] {
        let mut copy = m.clone();
        copy["packages"][0]["policy"][field] = value;
        assert!(inspect(&copy).is_err());
    }
    m["schema"] = json!(2);
    m["channel"] = json!("preview");
    assert!(inspect(&m).is_err());
}

#[test]
fn patch_checks_installed_bytes_and_bounds_output_before_atomic_replace() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let source = dir.join("current");
    let base = b"rble preexisting application data".repeat(2048);
    let mut next = base.clone();
    next.extend_from_slice(b"new contents");
    let mut encoder = zstd::stream::write::Encoder::with_ref_prefix(Vec::new(), 3, &base).unwrap();
    encoder.write_all(&next).unwrap();
    let bytes = encoder.finish().unwrap();
    let artifact = |name: &str, bytes: &[u8]| Artifact {
        file: name.to_owned(),
        size: bytes.len() as u64,
        sha256: digest(bytes),
    };
    let mut delta = Delta {
        format: "zstd-prefix-v1".to_owned(),
        from_build: 1,
        base_size: base.len() as u64,
        base_sha256: digest(&base),
        patch: artifact("patch", &bytes),
        result: artifact("next", &next),
    };
    let patch = || {
        let mut temp = NamedTempFile::new_in(dir).unwrap();
        temp.write_all(&bytes).unwrap();
        temp
    };
    fs::write(&source, &base).unwrap();
    assert!(delta.matches_base(&source));
    let prefix = delta.base(&source).unwrap();
    let path = delta.apply(&prefix, patch(), dir).unwrap();
    assert_eq!(fs::read(&path).unwrap(), next);
    fs::write(&source, vec![2; base.len()]).unwrap();
    assert!(!delta.matches_base(&source));
    assert!(delta.base(&source).is_err());
    delta.result.size -= 1;
    assert!(delta.apply(&prefix, patch(), dir).is_err());
    delta.result.size += 1;
    delta.result.sha256 = "a".repeat(64);
    assert!(delta.apply(&prefix, patch(), dir).is_err());
    assert_eq!(fs::read(&path).unwrap(), next);
}

// Release verification never executes packages or changes the user's installation.
#[test]
#[ignore = "requires the local release staging directory and installed bases"]
fn signed_release_roundtrips() {
    let dir = PathBuf::from(std::env::var_os("RBLE_RELEASE_DIR").unwrap());
    let base = PathBuf::from(std::env::var_os("RBLE_DELTA_BASES").unwrap());
    let index = fs::read(dir.join("updates-v2.json")).unwrap();
    let key = B64.decode(ROOT.trim()).unwrap();
    let v3 = fs::read(dir.join("updates-preview-v3.json")).unwrap();
    let current = release::official(&v3, Channel::Preview, clock().unwrap()).unwrap();
    let legacy = release::verify(&index, &key, clock().unwrap()).unwrap();
    let mut packages = current.manifest.packages.clone();
    for p in &mut packages {
        let rule = p.policy.take().unwrap();
        assert_eq!(rule.rollout_bps, 10_000);
        assert_eq!(rule.icon_pack_version, 2);
        assert_eq!(rule.minimum_build, 1);
    }
    assert_eq!(packages, legacy.manifest.packages);
    for (platform, _) in PLATFORMS {
        let offer = validate(&index, &key, platform, "0.0.0", 0, clock().unwrap())
            .unwrap()
            .unwrap();
        let offer = validate(
            &index,
            &key,
            platform,
            "0.0.0",
            offer.build() - 1,
            clock().unwrap(),
        )
        .unwrap()
        .unwrap();
        let folder = tempfile::tempdir().unwrap();
        offer
            .verified(&dir.join(offer.folder).join(offer.file()))
            .unwrap();
        let delta = offer.delta.as_ref().unwrap();
        let installed = base.join(format!("{platform}.bin"));
        assert!(delta.matches_base(&installed));
        let mut patch = NamedTempFile::new_in(folder.path()).unwrap();
        io::copy(
            &mut fs::File::open(dir.join("patches").join(&delta.patch.file)).unwrap(),
            &mut patch,
        )
        .unwrap();
        delta.patch.verify_contents(patch.path()).unwrap();
        let result = delta
            .apply(&delta.base(&installed).unwrap(), patch, folder.path())
            .unwrap();
        offer.verified(&result).unwrap();
        println!("{platform} full and delta verified {}", offer.name());
    }
}

#[tokio::test]
#[ignore = "requires published installers and network access"]
async fn published_installers_match_trusted_index() {
    for (platform, _) in PLATFORMS {
        let dir = tempfile::tempdir().unwrap();
        let offer = check(platform, "0.0.0", 0, dir.path())
            .await
            .unwrap()
            .unwrap();
        let path = offer.download(dir.path(), None, |_| {}).await.unwrap();
        offer.verified(&path).unwrap();
        println!("{platform} full verified {}", offer.name());
        if let Some(root) = std::env::var_os("RBLE_DELTA_BASES") {
            let older = check(platform, "0.0.0", offer.build() - 1, dir.path())
                .await
                .unwrap()
                .unwrap();
            let base = PathBuf::from(root).join(format!("{platform}.bin"));
            let tmp = tempfile::tempdir().unwrap();
            let path = older
                .download(tmp.path(), Some(&base), |n| {
                    assert_ne!(n, 0, "unexpected fallback")
                })
                .await
                .unwrap();
            older.verified(&path).unwrap();
            assert!(path.ends_with(&older.delta.unwrap().result.file));
            println!("{platform} delta verified {}", offer.name());
        }
    }
}
