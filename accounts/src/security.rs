use crate::{Error, Result};
use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::{SaltString, rand_core::OsRng},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

#[derive(Default)]
pub(crate) struct Limits {
    buckets: Mutex<HashMap<String, (Instant, u16)>>,
}
impl Limits {
    pub(crate) fn take(&self, key: String, limit: u16) -> Result<()> {
        let mut all = self.buckets.lock().map_err(|_| Error::INTERNAL)?;
        if all.len() >= 10000 && !all.contains_key(&key) {
            all.retain(|_, (since, _)| since.elapsed().as_secs() < 60);
            if all.len() >= 10000 {
                return Err(Error::RATE);
            }
        }
        let entry = all.entry(key).or_insert_with(|| (Instant::now(), 0));
        if entry.0.elapsed().as_secs() >= 60 {
            *entry = (Instant::now(), 0)
        }
        if entry.1 >= limit {
            return Err(Error::RATE);
        }
        entry.1 += 1;
        Ok(())
    }
}

pub fn random_key() -> String {
    let mut bytes = [0; 32];
    OsRng.fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn digest(input: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(input.as_ref()))
}
pub fn valid_key(s: &str) -> bool {
    s.len() == 43
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}
pub fn valid_code(code: &str) -> Result<()> {
    if !(8..=128).contains(&code.len())
        || !code
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Err(Error::bad("invalid_invite"));
    }
    Ok(())
}
pub fn username(name: &str) -> Result<String> {
    let n = name.chars().count();
    let canonical = name.to_ascii_lowercase();
    if !(3..=32).contains(&n)
        || matches!(
            canonical.as_str(),
            "superuser" | "root" | "administrator" | "system" | "rble"
        )
        || !name.chars().enumerate().all(|(i, c)| {
            c.is_ascii_alphanumeric()
                || c == '_'
                || ('\u{4e00}'..='\u{9fff}').contains(&c)
                || (i != 0 && matches!(c, '.' | '-'))
        })
    {
        return Err(Error::bad("invalid_username"));
    }
    Ok(canonical)
}
pub fn valid_text(s: &str, limit: usize) -> bool {
    s.chars().count() <= limit
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}
fn engine() -> Argon2<'static> {
    Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(19456, 2, 1, Some(32)).expect("fixed Argon2 profile"),
    )
}

#[derive(Clone)]
pub struct Passwords {
    slots: Arc<Semaphore>,
    dummy: Arc<String>,
    pub attempts: Arc<Limits>,
}
impl Passwords {
    pub fn new() -> Self {
        let dummy = engine()
            .hash_password(random_key().as_bytes(), &SaltString::generate(&mut OsRng))
            .expect("valid PHC")
            .to_string();
        Self {
            slots: Arc::new(Semaphore::new(2)),
            dummy: Arc::new(dummy),
            attempts: Arc::default(),
        }
    }
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| Error::BUSY)?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            work()
        })
        .await
        .map_err(|_| Error::INTERNAL)?
    }
    pub async fn hash(&self, password: String) -> Result<String> {
        let password = Zeroizing::new(password);
        if !(12..=128).contains(&password.chars().count())
            || password.encode_utf16().count() > 128
            || password.trim().is_empty()
            || password.chars().any(char::is_control)
        {
            return Err(Error::bad("invalid_password"));
        }
        self.run(move || {
            engine()
                .hash_password(password.as_bytes(), &SaltString::generate(&mut OsRng))
                .map(|x| x.to_string())
                .map_err(|_| Error::INTERNAL)
        })
        .await
    }
    pub async fn verify(&self, password: String, stored: Option<String>) -> Result<()> {
        let password = Zeroizing::new(password);
        let dummy = self.dummy.clone();
        self.run(move || {
            let phc = stored.as_deref().unwrap_or(&dummy);
            // Don't accept cost parameters controlled by a damaged or imported database.
            if !phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$") {
                return Err(Error::STORAGE);
            }
            let parsed = PasswordHash::new(phc).map_err(|_| Error::STORAGE)?;
            if engine()
                .verify_password(password.as_bytes(), &parsed)
                .is_err()
                || stored.is_none()
            {
                Err(Error::LOGIN)
            } else {
                Ok(())
            }
        })
        .await
    }
}
