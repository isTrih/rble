//! Offline CZ88 attribution. Never transmit a member address to a remote lookup API.
use crate::{
    Error, Result, Service, events,
    policy::{Actor, Permissions as P},
    users::Page,
};
use czdb_rs::{DbSearcher, IpType};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{fs, net::IpAddr, path::Path, sync::Arc};
use zeroize::Zeroizing;

pub struct RegionDb {
    ipv4: DbSearcher,
    ipv6: DbSearcher,
    version: String,
}
impl RegionDb {
    pub fn open(folder: &Path, key: Zeroizing<String>) -> Result<Self> {
        let bad = || Error::bad("invalid_czdb");
        let version = fs::read_to_string(folder.join("VERSION"))?
            .trim()
            .to_owned();
        if version.len() > 48
            || version.is_empty()
            || !version
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(bad());
        }
        let load = |name: &str, family: IpType| {
            let path = folder.join(name);
            let meta = fs::symlink_metadata(&path)?;
            if !meta.is_file() || meta.len() > 100 * 1024 * 1024 {
                return Err(bad());
            }
            let searcher = DbSearcher::from_file(path, key.trim()).map_err(|_| bad())?;
            if searcher.ip_type() != family {
                return Err(bad());
            }
            Ok(searcher)
        };
        let ipv4 = load("cz88_public_v4.czdb", IpType::Ipv4)?;
        let ipv6 = load("cz88_public_v6.czdb", IpType::Ipv6)?;
        if ipv4.search("8.8.8.8").map_err(|_| bad())?
            != ipv4.search_u32(0x08080808).map_err(|_| bad())?
            || ipv6.search("2001:4860:4860::8888").is_err()
        {
            return Err(bad());
        }
        Ok(Self {
            ipv4,
            ipv6,
            version,
        })
    }
    pub fn version(&self) -> &str {
        &self.version
    }
    fn lookup(&self, ip: IpAddr) -> Option<String> {
        let db = if ip.is_ipv4() { &self.ipv4 } else { &self.ipv6 };
        db.search_ip(ip)
            .ok()
            .filter(|s| !s.is_empty() && *s != "Unknown" && s.len() <= 1024)
            .map(str::to_owned)
    }
}
impl Service {
    pub fn region_version(&self) -> Option<String> {
        self.regions
            .read()
            .ok()?
            .as_ref()
            .map(|db| db.version().to_owned())
    }
    pub fn set_region_db(&self, db: RegionDb) -> Result<()> {
        let old = self
            .regions
            .write()
            .map_err(|_| Error::INTERNAL)?
            .replace(Arc::new(db));
        // Reclaim old tables outside the lock used by login and voice requests.
        drop(old);
        Ok(())
    }
    pub(crate) fn locate(&self, peer: Option<IpAddr>, source: &'static str) -> Access {
        let geo = self.regions.read().ok().and_then(|g| g.clone());
        let ip = peer.map(|v| v.to_canonical());
        let region = ip.and_then(|v| geo.as_ref()?.lookup(v));
        Access {
            source,
            ip,
            region,
            version: geo.map(|d| d.version.clone()),
        }
    }
}
pub(crate) struct Access {
    source: &'static str,
    ip: Option<IpAddr>,
    region: Option<String>,
    version: Option<String>,
}
impl Access {
    pub fn record(&self, db: &Connection, at: i64, id: i64, device: Option<&str>) -> Result<()> {
        if let Some(ip) = self.ip {
            db.execute("INSERT INTO connection_history(account,at,source,device_id,ip,region,database_version)
                VALUES(?,?,?,?,?,?,?)",params![id,at,self.source,device,ip.to_string(),self.region,self.version])?;
        }
        Ok(())
    }
}
pub fn history(
    db: &Connection,
    now: i64,
    actor: &Actor,
    target: Option<i64>,
    page: &Page,
) -> Result<Value> {
    let account = if let Some(id) = target {
        actor.require(P::IP_HISTORY_VIEW)?;
        events::record(
            db,
            now,
            Some(actor.id),
            "security.history_viewed",
            id,
            None,
            json!({}),
        )?;
        id
    } else {
        actor.id
    };
    let mut query = db.prepare(
        "SELECT id,at,source,device_id,ip,region,database_version FROM connection_history
        WHERE account=? AND (?=0 OR id<?) ORDER BY id DESC LIMIT ?",
    )?;
    let items=query.query_map(params![account,page.cursor,page.cursor,page.limit()?],|r|Ok(json!({
        "id":r.get::<_,i64>(0)?,"at":r.get::<_,i64>(1)?,"source":r.get::<_,String>(2)?,
        "device_id":r.get::<_,Option<String>>(3)?,"ip":r.get::<_,String>(4)?,
        "region":r.get::<_,Option<String>>(5)?,"database_version":r.get::<_,Option<String>>(6)?
    })))?.collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(
        json!({"connections":items,"attribution":"IP地址位置数据由纯真CZ88提供支持","source_url":"https://www.cz88.net"}),
    )
}

/// Only the first three geographic components can be public. Never expose
/// the network owner, free-form notes, district, street, or the original line.
pub fn public_region(raw: &str) -> Option<Value> {
    use std::{collections::HashMap, sync::LazyLock};
    static COUNTRIES: LazyLock<HashMap<String, String>> = LazyLock::new(|| {
        serde_json::from_str(include_str!("countries.json")).expect("generated country names")
    });
    let mut fields = raw
        .split('\t')
        .next()?
        .split(['–', '—', '|'])
        .map(str::trim);
    let country = fields.next()?;
    let code = COUNTRIES.get(country)?;
    let flag: String = code
        .bytes()
        .filter_map(|b| char::from_u32(0x1f1e6 + (b - b'A') as u32))
        .collect();
    let clean = |s: &&str| {
        !s.is_empty()
            && s.chars().count() <= 40
            && !s.contains(['.', '/', '@', ':'])
            && s.chars()
                .all(|c| c.is_alphabetic() || matches!(c, ' ' | '·' | '-' | '\''))
    };
    let province = fields.next().filter(clean);
    let city = fields.next().filter(clean);
    let title = match (province, city) {
        (Some(p), _)
            if code == "CN"
                && matches!(p.trim_end_matches('市'), "北京" | "天津" | "上海" | "重庆") =>
        {
            format!("{}市", p.trim_end_matches('市'))
        }
        (Some(p), Some(c)) if p != c => format!("{p}·{c}"),
        (Some(p), _) => p.to_string(),
        _ => country.to_string(),
    };
    Some(json!({"country_code":code,"flag":flag,"area":title,"label":format!("{flag} {title}")}))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Members {
    ids: Vec<i64>,
}

// Publish only the device family and numeric release fields. app_version
// comes from a client and must never be forwarded as free-form profile text.
fn client_label(platform: &str, version: &str) -> Option<String> {
    let platform = match platform {
        "windows" => "win",
        "macos" => "mac",
        "watchos" => "watch",
        "ios" | "android" => platform,
        _ => return None,
    };
    let v = semver::Version::parse(version).ok()?;
    if !v.pre.is_empty() || [v.major, v.minor, v.patch].into_iter().any(|n| n > 99999) {
        return None;
    }
    let mut label = format!("{platform}-{}.{}.{}", v.major, v.minor, v.patch);
    if let Ok(build) = v.build.as_str().parse::<u32>()
        && build > 0
    {
        label.push_str(&format!("({build})"));
    }
    Some(label)
}

pub fn member_cards(db: &Connection, now: i64, query: Members) -> Result<Value> {
    if query.ids.is_empty() || query.ids.len() > 100 {
        return Err(Error::bad("invalid_member_count"));
    }
    let mut statement = db.prepare(
        "SELECT id,nickname,level,profile_revision,
        (SELECT region FROM connection_history WHERE account=accounts.id ORDER BY id DESC LIMIT 1),
        json_type(metadata,'$._rble_away') IS 'true'
        FROM accounts WHERE id=? AND NOT disabled",
    )?;
    // Prefer the actual call device, then the most recently used native
    // login. A remembered login is not evidence that the member is online.
    let mut client = db.prepare_cached(
        "SELECT d.platform,d.app_version FROM sessions s JOIN devices d USING(account,device_id)
         WHERE s.account=?1 AND s.revoked_at IS NULL AND coalesce(s.resume_until,s.expires_at)>?2
         AND d.platform IN ('windows','macos','ios','android','watchos')
         ORDER BY EXISTS(SELECT 1 FROM voice_sessions v WHERE v.account=s.account
                   AND v.parent_session=s.id AND v.joined_at IS NOT NULL AND v.last_seen>?2-5) DESC,
                  d.last_seen DESC,s.rowid DESC LIMIT 1",
    )?;
    let mut members = Vec::new();
    for id in query
        .ids
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
    {
        let mut rows = statement.query([id])?;
        if let Some(row) = rows.next()? {
            let region = row
                .get::<_, Option<String>>(4)?
                .as_deref()
                .and_then(public_region);
            let equipment = crate::cosmetics::public_equipment(db, id, now)?;
            let avatar = crate::media::avatar_id(
                db,
                id,
                equipment
                    .get("avatar")
                    .and_then(|v| v.first())
                    .map(|a| a.asset_id),
            )?;
            let version = client
                .query_row(params![id, now], |r| {
                    Ok(client_label(
                        &r.get::<_, String>(0)?,
                        &r.get::<_, String>(1)?,
                    ))
                })
                .optional()?
                .flatten();
            members.push(
                json!({"id":id,"nickname":row.get::<_,String>(1)?,"level":row.get::<_,i64>(2)?,
                "profile_revision":row.get::<_,i64>(3)?,"location":region,
                "away":row.get::<_,bool>(5)?,"client_version":version,
                "equipment":equipment, "cover_asset_id":crate::media::Slot::Cover.selected(db, id)?, "avatar_asset_id":avatar}),
            );
        }
    }
    Ok(
        json!({"members":members,"attribution":"IP地址位置数据由纯真CZ88提供支持","source_url":"https://www.cz88.net"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn country_city_only() {
        for (raw, label) in [
            ("中国–广东–广州–天河区\t运营商", "🇨🇳 广东·广州"),
            ("中国–北京–北京\t网络", "🇨🇳 北京市"),
            ("中国–上海市–上海市–静安区", "🇨🇳 上海市"),
            ("中国–天津–天津", "🇨🇳 天津市"),
            ("中国–重庆–重庆", "🇨🇳 重庆市"),
            (
                "美国–加利福尼亚州–圣克拉拉–山景城\t运营商",
                "🇺🇸 加利福尼亚州·圣克拉拉",
            ),
            ("澳大利亚\t公司", "🇦🇺 澳大利亚"),
        ] {
            assert_eq!(public_region(raw).unwrap()["label"], label);
        }
        assert!(public_region("IANA\t局域网").is_none());
        assert!(public_region("Unknown").is_none());
        assert!(
            !public_region("中国–北京–192.0.2.1")
                .unwrap()
                .to_string()
                .contains("192.0.2.1")
        );
    }
}
