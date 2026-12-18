//! Installation preferences only. Sessions go to the platform vault. Never cache
//! connection histories, authorization data, passwords, tickets or member IPs.
use crate::{Device, Error, Result, ServerAddress};
use rusqlite::{Connection, OptionalExtension, params};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub struct Cache(Connection);
impl Cache {
    pub fn open(file: &Path) -> Result<Self> {
        let db = Connection::open(file).map_err(|_| Error::Cache)?;
        db.busy_timeout(Duration::from_secs(2))
            .map_err(|_| Error::Cache)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF;
            PRAGMA cache_size=-256;
            PRAGMA secure_delete=ON;
            CREATE TABLE IF NOT EXISTS hosts(
                host TEXT PRIMARY KEY, device_id TEXT NOT NULL, recent INTEGER NOT NULL DEFAULT 0,
                auto_resume INTEGER NOT NULL DEFAULT 0
            ) STRICT;
            CREATE TABLE IF NOT EXISTS playback_levels(
                host TEXT NOT NULL, listener INTEGER NOT NULL, member INTEGER NOT NULL,
                percent INTEGER NOT NULL CHECK(percent BETWEEN 0 AND 200),
                PRIMARY KEY(host,listener,member)
            ) STRICT, WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS audio_preferences(
                host TEXT NOT NULL, listener INTEGER NOT NULL, settings TEXT NOT NULL,
                PRIMARY KEY(host,listener)
            ) STRICT, WITHOUT ROWID;",
        )
        .map_err(|_| Error::Cache)?;
        Ok(Self(db))
    }
    /// An installation gets an unrelated opaque ID for each server.
    pub fn device(&self, server: &ServerAddress) -> Result<Device> {
        self.0
            .execute(
                "INSERT INTO hosts(host,device_id) VALUES(?,?) ON CONFLICT DO NOTHING",
                params![server.host(), format!("{:032x}", rand::random::<u128>())],
            )
            .map_err(|_| Error::Cache)?;
        let id: String = self
            .0
            .query_row(
                "SELECT device_id FROM hosts WHERE host=?",
                [server.host()],
                |r| r.get(0),
            )
            .map_err(|_| Error::Cache)?;
        Ok(Device::native(id))
    }
    pub fn levels(&self, server: &ServerAddress, listener: i64) -> Result<BTreeMap<u32, u16>> {
        let mut q = self
            .0
            .prepare("SELECT member,percent FROM playback_levels WHERE host=? AND listener=?")
            .map_err(|_| Error::Cache)?;
        let rows = q
            .query_map(params![server.host(), listener], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(|_| Error::Cache)?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|_| Error::Cache)
    }
    pub fn set_level(
        &self,
        server: &ServerAddress,
        listener: i64,
        member: u32,
        percent: u16,
    ) -> Result<()> {
        if member == 0 || i64::from(member) == listener || percent > 200 {
            return Err(Error::Protocol);
        }
        if percent == 100 {
            self.0.execute(
                "DELETE FROM playback_levels WHERE host=? AND listener=? AND member=?",
                params![server.host(), listener, member],
            )
        } else {
            self.0.execute(
                "INSERT INTO playback_levels VALUES(?,?,?,?)
                ON CONFLICT(host,listener,member) DO UPDATE SET percent=excluded.percent",
                params![server.host(), listener, member, percent],
            )
        }
        .map_err(|_| Error::Cache)?;
        Ok(())
    }
    #[cfg(feature = "audio")]
    pub fn audio(&self, server: &ServerAddress, listener: i64) -> Result<crate::audio::Options> {
        let row: Option<String> = self
            .0
            .query_row(
                "SELECT settings FROM audio_preferences WHERE host=? AND listener=?",
                params![server.host(), listener],
                |r| r.get(0),
            )
            .optional()
            .map_err(|_| Error::Cache)?;
        let mut options: crate::audio::Options = row
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // Never automatically open a microphone on cold startup.
        options.muted = true;
        options.pressed = false;
        Ok(options)
    }
    #[cfg(feature = "audio")]
    pub fn set_audio(
        &self,
        server: &ServerAddress,
        listener: i64,
        options: &crate::audio::Options,
    ) -> Result<()> {
        let text = serde_json::to_string(options).map_err(|_| Error::Cache)?;
        if text.len() > 4096 {
            return Err(Error::Cache);
        }
        self.0
            .execute(
                "INSERT INTO audio_preferences VALUES(?,?,?)
            ON CONFLICT(host,listener) DO UPDATE SET settings=excluded.settings",
                params![server.host(), listener, text],
            )
            .map_err(|_| Error::Cache)?;
        Ok(())
    }
    pub fn remember(&mut self, server: &ServerAddress, auto_resume: bool) -> Result<()> {
        let tx = self.0.transaction().map_err(|_| Error::Cache)?;
        tx.execute("UPDATE hosts SET recent=0 WHERE recent=1", [])
            .map_err(|_| Error::Cache)?;
        let n = tx
            .execute(
                "UPDATE hosts SET recent=1,auto_resume=? WHERE host=?",
                params![auto_resume, server.host()],
            )
            .map_err(|_| Error::Cache)?;
        if n != 1 {
            return Err(Error::Cache);
        }
        tx.commit().map_err(|_| Error::Cache)
    }
    pub fn recent(&self) -> Result<Option<(ServerAddress, bool)>> {
        let row: Option<(String, bool)> = self
            .0
            .query_row(
                "SELECT host,auto_resume FROM hosts WHERE recent=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| Error::Cache)?;
        row.map(|(host, remember)| Ok((ServerAddress::new(&host)?, remember)))
            .transpose()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn levels_are_isolated_by_server_listener_and_stable_member_id() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prefs.sqlite");
        let a = ServerAddress::default();
        let b = ServerAddress::new("example.org").unwrap();
        let cache = Cache::open(&file).unwrap();
        assert!(cache.set_level(&a, 1, 1, 30).is_err());
        assert!(cache.set_level(&a, 1, 2, 201).is_err());
        cache.set_level(&a, 1, 2, 0).unwrap();
        cache.set_level(&a, 1, 3, 155).unwrap();
        drop(cache);
        let cache = Cache::open(&file).unwrap();
        assert!(cache.levels(&b, 1).unwrap().is_empty());
        assert!(cache.levels(&a, 2).unwrap().is_empty());
        assert_eq!(
            cache.levels(&a, 1).unwrap(),
            BTreeMap::from([(2, 0), (3, 155)])
        );
        cache.set_level(&a, 1, 2, 100).unwrap();
        assert_eq!(cache.levels(&a, 1).unwrap(), BTreeMap::from([(3, 155)]));
    }
    #[cfg(feature = "audio")]
    #[test]
    fn cold_start_never_reopens_a_live_mic() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::open(&dir.path().join("prefs.sqlite")).unwrap();
        let server = ServerAddress::default();
        let options = crate::audio::Options {
            muted: false,
            pressed: true,
            push_to_talk: true,
            ptt_key: "F9".into(),
            deaf: true,
            ..Default::default()
        };
        cache.set_audio(&server, 1, &options).unwrap();
        let stored = cache.audio(&server, 1).unwrap();
        assert!(stored.deaf && stored.push_to_talk && stored.muted && !stored.pressed);
        assert_eq!(stored.ptt_key, "F9");
        assert_eq!(
            cache.audio(&server, 2).unwrap(),
            crate::audio::Options::default()
        );
    }
    #[test]
    fn isolated_device_ids_and_opt_in_resume() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("prefs.sqlite");
        let a = ServerAddress::default();
        let b = ServerAddress::new("example.org").unwrap();
        let mut cache = Cache::open(&file).unwrap();
        let device = cache.device(&a).unwrap();
        assert!(rble_protocol::DEVICE_PLATFORMS.contains(&device.platform.as_str()));
        let id = device.device_id;
        assert_ne!(id, cache.device(&b).unwrap().device_id);
        assert!(cache.recent().unwrap().is_none());
        cache.remember(&a, true).unwrap();
        drop(cache);
        let mut cache = Cache::open(&file).unwrap();
        assert_eq!(cache.recent().unwrap(), Some((a.clone(), true)));
        assert_eq!(cache.device(&a).unwrap().device_id, id);
        cache.remember(&b, false).unwrap();
        assert_eq!(cache.recent().unwrap(), Some((b, false)));
    }
}
