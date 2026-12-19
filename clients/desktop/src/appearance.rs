//! Shared presentation decisions for the native renderers. This module has
//! no voice controls or permission checks. A shortcut never grants access.
use super::{Emit, Update};
use rble_core::{
    Device, Error, Result, Session,
    cache::Cache,
    config::{Font, Shortcut, Snapshot},
    pictures::{Motion, PreviewStore, ResourceFeed, ResourcePack},
};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{
    sync::watch,
    time::{sleep, timeout},
};

#[derive(Clone, Debug, Serialize)]
pub struct Appearance {
    pub revision: i64,
    pub resource_revision: u64,
    pub accent: Option<u32>,
    pub tint: Option<u32>,
    pub font: Option<Font>,
    pub welcome: String,
    pub animations: bool,
    pub member_quality: bool,
    pub shortcuts: Option<Vec<Shortcut>>,
    pub preset_icon_id: String,
    pub icon_update_required: bool,
    pub splash: Option<PathBuf>,
    pub background: Option<PathBuf>,
    pub motion: Option<Motion>,
    pub custom_icon: Option<PathBuf>,
}

fn rgb(value: Option<&str>, dark: bool) -> Option<u32> {
    use rble_core::render::{Tone, readable_rgb};
    let n = u32::from_str_radix(value?.strip_prefix('#')?, 16).ok()?;
    Some(readable_rgb(
        n,
        if dark { Tone::Accent } else { Tone::Tint },
    ))
}

impl Appearance {
    /// Render a validated draft without changing the active session or loading assets.
    pub fn preview(snapshot: &Snapshot) -> Option<Self> {
        snapshot.valid().then(|| Self::from_snapshot(snapshot))
    }

    fn resolve(snapshot: &Snapshot, defaults: Option<&ResourcePack>) -> Self {
        let mut theme = Self::from_snapshot(snapshot);
        let Some(pack) = defaults else { return theme };
        let data = &snapshot.settings;
        let base = &pack.manifest;
        theme.resource_revision = base.revision;
        if data.colors.is_none() {
            let palette = Self::from_snapshot(&Snapshot::new(0, None, base.settings(), false));
            theme.accent = palette.accent;
            theme.tint = palette.tint;
        }
        if theme.font.is_none() {
            theme.font = base.font;
        }
        if data.welcome.is_none() && data.features.as_ref().and_then(|f| f.welcome) != Some(false) {
            theme.welcome = base.welcome.clone().unwrap_or_default();
        }
        if data.splash.is_none() {
            theme.splash = pack.splash.clone();
        }
        if data.background.is_none() {
            theme.background = pack.background.clone();
            if theme.animations {
                theme.motion = pack.motion.clone();
            }
        }
        theme
    }

    fn from_snapshot(snapshot: &Snapshot) -> Self {
        let data = &snapshot.settings;
        let features = data.features.as_ref();
        let colors = data.colors.as_ref();
        let preset = data
            .icon
            .as_ref()
            .and_then(|i| i.preset_icon_id.as_deref())
            .unwrap_or("default");
        let known = rble_core::config::PRESETS.contains(&preset);
        let visible = features.and_then(|f| f.welcome).unwrap_or(true);
        let accent = rgb(colors.and_then(|c| c.accent.as_deref()), true);
        // A light surface paired with a custom accent, unless explicitly set.
        let tint = rgb(colors.and_then(|c| c.tint.as_deref()), false).or_else(|| {
            accent.map(|value| {
                let light = |shift: u32| (235 + ((value >> shift) & 255) * 20 / 255) << shift;
                light(16) | light(8) | light(0)
            })
        });
        Self {
            revision: snapshot.revision,
            resource_revision: 0,
            accent,
            tint,
            font: data.font,
            welcome: data.welcome.clone().filter(|_| visible).unwrap_or_default(),
            animations: features.and_then(|f| f.animations).unwrap_or(true),
            member_quality: features.and_then(|f| f.member_quality).unwrap_or(true),
            shortcuts: data.shortcuts.clone(),
            preset_icon_id: if known { preset } else { "default" }.to_owned(),
            icon_update_required: snapshot.icon_update_required || !known,
            splash: None,
            background: None,
            motion: None,
            custom_icon: None,
        }
    }
}
impl Default for Appearance {
    fn default() -> Self {
        Self::from_snapshot(&Snapshot::new(0, None, Default::default(), false))
    }
}

async fn visuals(
    session: &Session,
    root: &Path,
    snapshot: &Snapshot,
    mut appearance: Appearance,
    emit: &Emit,
) -> Result<()> {
    if snapshot.resources.is_empty() {
        return Ok(());
    }
    let usage = session.media_usage().await?;
    let base = usage
        .public_base_url
        .as_deref()
        .filter(|_| usage.enabled)
        .ok_or(Error::Protocol)?;
    let store = PreviewStore::new(root, session, base)?;
    let settings = &snapshot.settings;
    let apply = |theme: &Appearance| {
        emit(Update::Appearance {
            theme: Box::new(theme.clone()),
        });
    };
    if let Some(visual) = &settings.splash {
        appearance.splash = store
            .theme_image(session, snapshot, &visual.static_key, false)
            .await
            .ok();
        if appearance.splash.is_some() {
            apply(&appearance);
        }
    }
    if let Some(visual) = &settings.background {
        appearance.background = store
            .theme_image(session, snapshot, &visual.static_key, false)
            .await
            .ok();
        if appearance.background.is_some() {
            apply(&appearance);
        }
    }
    if let Some(key) = settings
        .icon
        .as_ref()
        .and_then(|v| v.custom_icon_key.as_deref())
    {
        appearance.custom_icon = store.theme_image(session, snapshot, key, true).await.ok();
        if appearance.custom_icon.is_some() {
            apply(&appearance);
        }
    }
    if appearance.animations
        && appearance.background.is_some()
        && let Some(key) = settings
            .background
            .as_ref()
            .and_then(|v| v.animated_key.as_deref())
        && let Ok(motion) = store.theme_motion(session, snapshot, key).await
    {
        appearance.motion = Some(motion);
        apply(&appearance);
    }
    Ok(())
}

pub(super) async fn follow(
    session: &Session,
    device: &Device,
    cache: &Cache,
    root: &Path,
    emit: &Emit,
    changes: watch::Receiver<()>,
) -> Result<()> {
    let (tx, mut rx) = watch::channel(Snapshot::new(0, None, Default::default(), false));
    let (published, mut defaults) = watch::channel(None);
    let update = async {
        let changed =
            async |rx: &mut watch::Receiver<Snapshot>,
                   defaults: &mut watch::Receiver<Option<ResourcePack>>| {
                tokio::select! {
                    changed=rx.changed()=>changed,
                    changed=defaults.changed()=>changed,
                }
                .map_err(|_| Error::Disconnected)
            };
        changed(&mut rx, &mut defaults).await?;
        loop {
            let item = rx.borrow_and_update().clone();
            let appearance = Appearance::resolve(&item, defaults.borrow_and_update().as_ref());
            emit(Update::Appearance {
                theme: Box::new(appearance.clone()),
            });
            // Cancel stale visual downloads immediately if the app receives
            // new community settings or a different signed resource pack.
            tokio::select! {
                biased;
                result=changed(&mut rx,&mut defaults)=>result?,
                _=visuals(session, root, &item, appearance, emit)=>changed(&mut rx,&mut defaults).await?,
            }
        }
    };
    tokio::select! {
        result=refresh(session,device,cache,changes.clone(),tx)=>result,
        result=resources(session,root,changes,published)=>result,
        result=update=>result,
    }
}

async fn resources(
    session: &Session,
    root: &Path,
    mut changes: watch::Receiver<()>,
    published: watch::Sender<Option<ResourcePack>>,
) -> Result<()> {
    let Some(feed) = ResourceFeed::new(root, session) else {
        return std::future::pending().await;
    };
    let mut current = feed.restore().await.unwrap_or(None);
    if current.is_some() {
        published.send_replace(current.clone());
    }
    // Keep login and the initial UDP handshake ahead of optional artwork.
    use tokio::time::{Instant, sleep_until};
    const RETRY: Duration = Duration::from_secs(15 * 60);
    const PERIOD: Duration = Duration::from_secs(6 * 3600);
    let mut next = Instant::now() + Duration::from_secs(12);
    let mut earliest = next;
    loop {
        let expiry = current.as_ref().map(|p| {
            Duration::from_secs(
                p.manifest
                    .expires
                    .saturating_sub(super::session::now() as u64),
            )
        });
        let check = async {
            loop {
                tokio::select! {
                    _ = sleep_until(next) => break,
                    changed = changes.changed() => {
                        changed.map_err(|_| Error::Disconnected)?;
                        if Instant::now() >= earliest { break; }
                    }
                }
            }
            Ok::<_, Error>(feed.refresh(current.as_ref()).await)
        };
        // Expiry also wins during a slow download. An expired pack must not
        // remain visible just because the network is offline.
        let result = match expiry {
            Some(limit) => match timeout(limit, check).await {
                Ok(value) => value?,
                Err(_) => {
                    current = None;
                    published.send_replace(None);
                    next = Instant::now();
                    continue;
                }
            },
            None => check.await?,
        };
        let now = Instant::now();
        earliest = now + RETRY;
        next = if result.is_ok() {
            now + PERIOD
        } else {
            earliest
        };
        if let Ok(Some(pack)) = result {
            current = Some(pack);
            published.send_replace(current.clone());
        }
    }
}

async fn refresh(
    session: &Session,
    device: &Device,
    cache: &Cache,
    mut changes: watch::Receiver<()>,
    assets: watch::Sender<Snapshot>,
) -> Result<()> {
    let host = session.server();
    let user = session.user.id;
    let mut current = cache
        .client_config(host, user, device, super::session::now())
        .unwrap_or(None);
    let render = |snapshot: &Snapshot| {
        assets.send_replace(snapshot.clone());
    };
    if let Some(cached) = &current {
        render(cached)
    }
    loop {
        // Old servers and invalid responses leave the last usable presentation
        // intact. The voice driver and the WebSocket do not await this request.
        let result = timeout(
            Duration::from_secs(8),
            session.client_config(current.as_ref()),
        )
        .await;
        let now = super::session::now();
        let mut delay = match result {
            Ok(Ok(Some(value))) if value.next_change.is_none_or(|at| at > now) => {
                let _ = cache.save_client_config(host, user, device, &value);
                render(&value);
                current = Some(value);
                1800
            }
            Ok(Ok(None)) => 1800,
            _ => 120,
        };
        if let Some(at) = current.as_ref().and_then(|v| v.next_change) {
            if at <= now {
                current = None;
                assets.send_replace(Snapshot::new(0, None, Default::default(), false));
                delay = 30;
            } else {
                delay = delay.min(at - now);
            }
        }
        tokio::select! {
            _=sleep(Duration::from_secs(delay as u64))=>{},
            change=changes.changed()=>{
                change.map_err(|_|rble_core::Error::Disconnected)?;
                // Coalesce bursts of profile or policy invalidations.
                sleep(Duration::from_millis(150)).await;
                changes.borrow_and_update();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn community_defaults_and_member_choices_win_over_signed_art() {
        let manifest=serde_json::from_value(serde_json::json!({"schema":"rble.resources.v1","channel":"preview",
            "issued":1,"expires":20,"revision":7,"font":"rounded","welcome":"集合","colors":{"accent":"#005777"}})).unwrap();
        let pack = ResourcePack {
            manifest,
            splash: Some("banner.png".into()),
            background: Some("night.png".into()),
            motion: None,
        };
        let mut snapshot = Snapshot::new(9, None, Default::default(), false);
        let view = Appearance::resolve(&snapshot, Some(&pack));
        assert_eq!(view.resource_revision, 7);
        assert_eq!(view.accent, Some(0x005777));
        assert_eq!(view.welcome, "集合");
        assert_eq!(view.background, pack.background);
        snapshot.settings=serde_json::from_value(serde_json::json!({
            "font":"system","colors":{"accent":"#103579"},"background":{"static_key":"media/example/primary"},
            "features":{"welcome":false,"animations":false}
        })).unwrap();
        let view = Appearance::resolve(&snapshot, Some(&pack));
        assert_eq!(view.revision, 9);
        assert_eq!(view.accent, Some(0x103579));
        assert_eq!(view.font, Some(Font::System));
        assert!(view.welcome.is_empty() && !view.animations && view.background.is_none());
        assert_eq!(view.splash, pack.splash);
        assert_eq!(Appearance::resolve(&snapshot, None).resource_revision, 0);
    }
    #[test]
    fn preserves_readability_and_local_fallback() {
        assert!(rgb(Some("#ffffff"), true).unwrap() < 0x777777);
        assert!(rgb(Some("#000000"), false).unwrap() > 0xdddddd);
        assert_eq!(rgb(Some("#003366"), true), Some(0x003366));
        assert_eq!(rgb(None, true), None);
        let mut settings = rble_core::config::Settings {
            welcome: Some("活动".into()),
            ..Default::default()
        };
        settings.features = Some(rble_core::config::Features {
            welcome: Some(false),
            ..Default::default()
        });
        let theme = Appearance::from_snapshot(&Snapshot::new(1, None, settings, false));
        assert_eq!(theme.welcome, "");
        assert!(theme.member_quality);
    }
}
