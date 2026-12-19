//! Signed binary releases. Both the administrator preview and every updater
//! verify the original payload against the same pinned Ed25519 public key.
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use ring::signature::{ED25519, UnparsedPublicKey};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const ORIGIN: &str = "https://chat.trih.top:64740/rble-media/media/releases";
pub const ROOT: &str = include_str!("release-public.txt");
pub const MAX_INDEX: usize = 32 * 1024;
pub const MIB: u64 = 1 << 20;
pub const PLATFORMS: [(&str, &str); 3] = [
    ("windows-x64", "-setup.exe"),
    ("macos-arm64", ".pkg"),
    ("android-arm64", ".apk"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    Preview,
    Beta,
    Stable,
}
impl Channel {
    pub fn name(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Beta => "beta",
            Self::Stable => "stable",
        }
    }
    pub fn url(self) -> String {
        format!("{ORIGIN}/updates-{}-v3.json", self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Issue {
    Invalid,
    Stale,
}
type Result<T> = std::result::Result<T, Issue>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub schema: u8,
    pub channel: Channel,
    pub issued: u64,
    pub expires: u64,
    pub packages: Vec<Package>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub platform: String,
    pub version: String,
    pub build: u32,
    pub full: Artifact,
    pub deltas: Vec<Delta>,
    // Only the legacy, preview-only V2 feed omits the policy.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "policy"
    )]
    pub policy: Option<Policy>,
}
fn policy<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> std::result::Result<Option<Policy>, D::Error> {
    Policy::deserialize(input).map(Some)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    pub minimum_build: u32,
    pub icon_pack_version: u32,
    pub rollout_bps: u16,
    pub starts_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Artifact {
    pub file: String,
    pub size: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Delta {
    pub format: String,
    pub from_build: u32,
    pub base_size: u64,
    pub base_sha256: String,
    pub patch: Artifact,
    pub result: Artifact,
}

fn hash_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

impl Artifact {
    fn matches(&self, expected: &str) -> bool {
        self.file == expected && (1..=160 * MIB).contains(&self.size) && hash_ok(&self.sha256)
    }
}

pub struct Verified {
    pub manifest: Manifest,
    /// Hash of the signed payload. JSON envelope whitespace has no meaning.
    pub digest: String,
    pub signature: String,
}

pub fn official(bytes: &[u8], channel: Channel, now: u64) -> Result<Verified> {
    let key = B64.decode(ROOT.trim()).map_err(|_| Issue::Invalid)?;
    let verified = verify(bytes, &key, now)?;
    if verified.manifest.schema != 3 || verified.manifest.channel != channel {
        return Err(Issue::Invalid);
    }
    Ok(verified)
}

/// Verify a release against an already trusted public key. Production callers
/// use official() exclusively. The key must never come from a network response.
pub fn verify(bytes: &[u8], key: &[u8], now: u64) -> Result<Verified> {
    let (payload, signature) = signed_payload(bytes, key)?;
    parse(payload, signature, now)
}

// Binary and data feeds have disjoint, strictly typed payloads. Always verify
// the exact bytes received before interpreting a channel, filename or URL.
pub(crate) fn signed_payload(bytes: &[u8], key: &[u8]) -> Result<(Vec<u8>, String)> {
    if bytes.len() > MAX_INDEX || key.len() != 32 {
        return Err(Issue::Invalid);
    }
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| Issue::Invalid)?;
    let payload = B64.decode(envelope.payload).map_err(|_| Issue::Invalid)?;
    let sig = B64
        .decode(&envelope.signature)
        .map_err(|_| Issue::Invalid)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(&payload, &sig)
        .map_err(|_| Issue::Invalid)?;
    Ok((payload, envelope.signature))
}
fn parse(payload: Vec<u8>, signature: String, now: u64) -> Result<Verified> {
    let m: Manifest = serde_json::from_slice(&payload).map_err(|_| Issue::Invalid)?;
    if !matches!(m.schema, 2 | 3)
        || (m.schema == 2 && m.channel != Channel::Preview)
        || m.packages.len() != PLATFORMS.len()
    {
        return Err(Issue::Invalid);
    }
    if m.issued > now.saturating_add(900)
        || m.expires <= now
        || m.expires <= m.issued
        || m.expires - m.issued > 121 * 86400
    {
        return Err(Issue::Stale);
    }

    for (platform, suffix) in PLATFORMS {
        let p = m
            .packages
            .iter()
            .find(|p| p.platform == platform)
            .ok_or(Issue::Invalid)?;
        let v = Version::parse(&p.version).map_err(|_| Issue::Invalid)?;
        let stem = format!("Rble-{v}-{}-{platform}", p.build);
        if p.build == 0
            || !v.build.is_empty()
            || !v.pre.is_empty()
            || p.full.size < MIB
            || !p.full.matches(&format!("{stem}{suffix}"))
            || p.deltas.len() > 4
        {
            return Err(Issue::Invalid);
        }
        for (i, d) in p.deltas.iter().enumerate() {
            let valid_result = match platform {
                "android-arm64" => d.result == p.full,
                "windows-x64" => d.result.matches(&format!("{stem}-update.exe")),
                _ => d.result.matches(&format!("{stem}-update.pkg")),
            };
            if d.format != "zstd-prefix-v1"
                || d.from_build == 0
                || d.from_build >= p.build
                || p.deltas[..i].iter().any(|x| x.from_build == d.from_build)
                || !hash_ok(&d.base_sha256)
                || !(MIB..=96 * MIB).contains(&d.base_size)
                || !d
                    .patch
                    .matches(&format!("{stem}-from-{}.zst", d.from_build))
                || d.patch.size >= p.full.size
                || !valid_result
                || d.result.size < MIB
            {
                return Err(Issue::Invalid);
            }
        }

        match (m.schema, p.policy) {
            (2, None) => (),
            (3, Some(rule))
                if (1..=p.build).contains(&rule.minimum_build)
                    && rule.icon_pack_version > 0
                    && rule.rollout_bps <= 10_000
                    && rule.starts_at < m.expires
                    && rule.starts_at > 0 => {}
            _ => return Err(Issue::Invalid),
        }
    }
    Ok(Verified {
        manifest: m,
        digest: format!("{:x}", Sha256::digest(&payload)),
        signature,
    })
}

impl Package {
    fn follows(&self, old: &Self) -> bool {
        if self.build == old.build {
            return self.version == old.version
                && self.full == old.full
                && self.deltas == old.deltas
                && self.policy.map(|v| v.icon_pack_version)
                    == old.policy.map(|v| v.icon_pack_version);
        }
        let (Ok(previous), Ok(next)) =
            (Version::parse(&old.version), Version::parse(&self.version))
        else {
            return false;
        };
        self.build > old.build && next >= previous
    }
}

impl Manifest {
    /// Rollout may change. A published build and its icon mapping are immutable.
    pub fn follows(&self, old: &Self) -> bool {
        self.schema == old.schema
            && self.channel == old.channel
            && self.issued > old.issued
            && old.packages.iter().all(|prior| {
                self.packages
                    .iter()
                    .find(|p| p.platform == prior.platform)
                    .is_some_and(|p| p.follows(prior))
            })
    }
}
