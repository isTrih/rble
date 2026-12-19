//! Data-only defaults. The feed never accepts a URL, object key, remote
//! command, permission bit, installer or script. Object names are derived.
use crate::release::{Channel, Issue, MIB, ORIGIN, ROOT, signed_payload};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
type Result<T> = std::result::Result<T, Issue>;
use crate::{
    config::{Colors, Font, Settings},
    media::FileMeta,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: String,
    pub channel: Channel,
    pub revision: u64,
    pub issued: u64,
    pub expires: u64,
    pub colors: Option<Colors>,
    pub font: Option<Font>,
    pub welcome: Option<String>,
    pub splash: Option<FileMeta>,
    pub background: Option<FileMeta>,
    pub animation: Option<FileMeta>,
}

impl Manifest {
    pub fn url(channel: Channel) -> String {
        format!("{ORIGIN}/resources-{}-v1.json", channel.name())
    }
    pub fn active(&self, now: u64) -> bool {
        self.issued <= now.saturating_add(900) && now < self.expires
    }
    // An expired installed manifest still serves as the rollback floor.
    pub fn follows(&self, previous: &Self) -> bool {
        self == previous
            || (self.channel == previous.channel
                && self.revision > previous.revision
                && self.issued >= previous.issued)
    }
    pub fn settings(&self) -> Settings {
        Settings {
            colors: self.colors.clone(),
            font: self.font,
            welcome: self.welcome.clone(),
            ..Default::default()
        }
    }
    fn valid(&self) -> bool {
        let still = |f: &FileMeta| {
            f.visual("/primary")
                && f.bytes <= 12 * MIB
                && matches!(f.mime.as_str(), "image/png" | "image/webp" | "image/jpeg")
        };
        self.schema == "rble.resources.v1"
            && (1..=9_007_199_254_740_991).contains(&self.revision)
            && self.issued > 0
            && self.expires > self.issued
            && self.expires - self.issued <= 121 * 86400
            && self.settings().valid()
            && self.splash.as_ref().is_none_or(still)
            && self.background.as_ref().is_none_or(still)
            && self.animation.as_ref().is_none_or(|a| {
                a.visual("/animated")
                    && a.mime == "image/webp"
                    && a.bytes <= 8 * MIB
                    && a.width <= 1024
                    && a.height <= 1024
                    && self.background.as_ref().is_some_and(|s| {
                        s.sha256 != a.sha256
                            && u64::from(a.width) * u64::from(s.height)
                                == u64::from(a.height) * u64::from(s.width)
                    })
            })
    }
}

/// The on-disk record and a fresh network response always use the same trust root.
/// Check `active` before activating. An expired record may only be used as a floor.
pub fn authenticated(bytes: &[u8], channel: Channel) -> Result<Manifest> {
    let key = B64.decode(ROOT.trim()).map_err(|_| Issue::Invalid)?;
    verify(bytes, channel, &key)
}

/// Verify against an already trusted key. Production clients use authenticated().
pub fn verify(bytes: &[u8], channel: Channel, key: &[u8]) -> Result<Manifest> {
    let (payload, _) = signed_payload(bytes, key)?;
    let manifest: Manifest = serde_json::from_slice(&payload).map_err(|_| Issue::Invalid)?;
    if manifest.channel != channel || !manifest.valid() {
        return Err(Issue::Invalid);
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use serde_json::{Value, json};

    #[test]
    fn signed_defaults_reject_code_untrusted_keys_and_invalid_images() {
        let key = Ed25519KeyPair::from_seed_unchecked(&[14; 32]).unwrap();
        let signed = |data: Value| {
            let payload = serde_json::to_vec(&data).unwrap();
            serde_json::to_vec(
                &json!({"payload":B64.encode(&payload),"signature":B64.encode(key.sign(&payload))}),
            )
            .unwrap()
        };
        let art = json!({"mime":"image/png","bytes":8192,"sha256":"a".repeat(64),"width":128,"height":64});
        let base = json!({"schema":"rble.resources.v1","channel":"preview","revision":1,"issued":1000,
            "expires":2500,"colors":{"accent":"#515BE2"},"background":art});
        let parse = |raw: &[u8]| verify(raw, Channel::Preview, key.public_key().as_ref());
        let raw = signed(base.clone());
        let good = parse(&raw).unwrap();
        assert!(good.active(1400));
        assert!(!good.active(2500));
        assert!(!good.active(10));
        assert!(authenticated(&raw, Channel::Preview).is_err());
        assert!(verify(&raw, Channel::Beta, key.public_key().as_ref()).is_err());
        assert!(crate::release::verify(&raw, key.public_key().as_ref(), 1600).is_err());
        let mut tampered = raw;
        tampered[20] ^= 1;
        assert!(parse(&tampered).is_err());
        for (field, bad) in [
            ("command", json!("launch")),
            ("packages", json!([])),
            ("welcome", json!("bad\nline")),
            ("revision", json!(0)),
            ("expires", json!(1000 + 122 * 86400)),
            ("schema", json!("rble.resources.v2")),
            ("font", json!("remote")),
            ("colors", json!({"accent":"#F01"})),
            ("animation", art.clone()),
        ] {
            let mut next = base.clone();
            next[field] = bad;
            assert!(parse(&signed(next)).is_err(), "{field}");
        }
        for (field, bad) in [
            ("width", json!(5000)),
            ("bytes", json!(13 * MIB)),
            ("duration_ms", json!(10)),
            ("sha256", json!("../object")),
            ("mime", json!("image/svg+xml")),
            ("url", json!("file:///")),
        ] {
            let mut next = base.clone();
            next["background"][field] = bad;
            assert!(parse(&signed(next)).is_err(), "{field}");
        }
        let mut animated = base;
        animated["animation"] = json!({"mime":"image/webp","bytes":1000,"sha256":"b".repeat(64),"width":64,"height":32,"duration_ms":500});
        assert!(parse(&signed(animated.clone())).is_ok());
        animated["animation"]["width"] = json!(63);
        assert!(parse(&signed(animated)).is_err());
    }
}
