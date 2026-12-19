//! Shared presentation decisions for the native renderers. This module has
//! no voice controls or permission checks. A shortcut never grants access.
use super::{Emit, Update};
use rble_core::{
    Device, Error, Result, Session,
    cache::Cache,
    config::{Font, Shortcut, Snapshot},
    pictures::{Motion, PreviewStore},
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
    let n = u32::from_str_radix(value?.strip_prefix('#')?, 16).ok()?;
    // Bound contrast against both the white and tinted mobile backgrounds.
    let mut color = [(n >> 16) & 255, (n >> 8) & 255, n & 255];
    loop {
        let [r, g, b] = color.map(|byte| {
            let x = byte as f64 / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        });
        let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        if (dark && light <= 0.145) || (!dark && light >= 0.84) {
            break;
        }
        color = color.map(|x| if dark { x * 9 / 10 } else { (x * 9 + 264) / 10 });
    }
    Some((color[0] << 16) | (color[1] << 8) | color[2])
}

impl Appearance {
    /// Render a validated draft without changing the active session or loading assets.
    pub fn preview(snapshot: &Snapshot) -> Option<Self> {
        snapshot.valid().then(|| Self::from_snapshot(snapshot))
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

async fn visuals(session: &Session, root: &Path, snapshot: &Snapshot, emit: &Emit) -> Result<()> {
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
    let mut appearance = Appearance::from_snapshot(snapshot);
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
    let (tx, mut rx) = watch::channel(None);
    let update = async {
        loop {
            let snapshot: Option<Box<Snapshot>> = rx.borrow_and_update().clone();
            if let Some(item) = snapshot {
                // A replacement cancels any previous download before it can
                // hand a stale background or icon to a platform view.
                tokio::select! {
                    biased;
                    _=rx.changed()=>continue,
                    _=visuals(session,root,&item,emit)=>{}
                }
            }
            rx.changed().await.map_err(|_| Error::Disconnected)?;
        }
    };
    tokio::select! {
        result=refresh(session,device,cache,emit,changes,tx)=>result,
        result=update=>result,
    }
}

async fn refresh(
    session: &Session,
    device: &Device,
    cache: &Cache,
    emit: &Emit,
    mut changes: watch::Receiver<()>,
    assets: watch::Sender<Option<Box<Snapshot>>>,
) -> Result<()> {
    let host = session.server();
    let user = session.user.id;
    let mut current = cache
        .client_config(host, user, device, super::session::now())
        .unwrap_or(None);
    let render = |snapshot: &Snapshot| {
        emit(Update::Appearance {
            theme: Box::new(Appearance::from_snapshot(snapshot)),
        });
        assets.send_replace(Some(Box::new(snapshot.clone())));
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
                assets.send_replace(None);
                emit(Update::Appearance {
                    theme: Box::default(),
                });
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
