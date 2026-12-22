//! Small animated WebP themes become one bounded sprite sheet. A visible
//! view changes only the source rectangle at a frame boundary. Bigger or
//! unsupported animations keep their static fallback, including in games.
use super::*;
use image::{AnimationDecoder, ImageDecoder, RgbaImage, codecs::webp::WebPDecoder};

const GRID: u32 = 6;
const EDGE: u32 = 320;
#[derive(Debug, Clone, Serialize)]
pub struct Motion {
    pub path: PathBuf,
    pub columns: u32,
    pub width: u32,
    pub height: u32,
    pub delays: Vec<u32>,
}
impl Motion {
    pub(in crate::pictures) fn read(path: &Path, timings: &Path) -> Option<Self> {
        if !fs::symlink_metadata(timings).is_ok_and(|m| m.is_file() && m.len() <= 512)
            || !fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 16 * MIB)
        {
            return None;
        }
        let delays: Vec<u32> = serde_json::from_slice(&fs::read(timings).ok()?).ok()?;
        if !(2..=(GRID * GRID) as usize).contains(&delays.len())
            || delays.iter().any(|d| !(100..=120_000).contains(d))
        {
            return None;
        }
        let (w, h) = image::image_dimensions(path).ok()?;
        let rows = (delays.len() as u32).div_ceil(GRID);
        if w % GRID != 0
            || h % rows != 0
            || !(1..=EDGE).contains(&(w / GRID))
            || !(1..=EDGE).contains(&(h / rows))
        {
            return None;
        }
        Some(Self {
            path: path.into(),
            columns: GRID,
            width: w / GRID,
            height: h / rows,
            delays,
        })
    }
}

pub(in crate::pictures) fn animation_frames<R: std::io::BufRead + std::io::Seek>(
    mut decoder: WebPDecoder<R>,
) -> Result<(Vec<RgbaImage>, Vec<u32>)> {
    let (width, height) = decoder.dimensions();
    if !(1..=1024).contains(&width) || !(1..=1024).contains(&height) {
        return Err(invalid());
    }
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(16 * MIB);
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    decoder.set_limits(limits).map_err(|_| invalid())?;
    let mut frames = Vec::new();
    let mut delays = Vec::new();
    for item in decoder.into_frames() {
        if frames.len() >= (GRID * GRID) as usize
            || (frames.len() as u64 + 1) * u64::from(width) * u64::from(height) > 24_000_000
        {
            return Err(invalid());
        }
        let frame = item.map_err(|_| invalid())?;
        let (num, den) = frame.delay().numer_denom_ms();
        delays.push(
            num.checked_div(den)
                .ok_or_else(invalid)?
                .clamp(100, 120_000),
        );
        let pixels = frame.into_buffer();
        if pixels.dimensions() != (width, height) {
            return Err(invalid());
        }
        frames.push(fit(image::DynamicImage::ImageRgba8(pixels), EDGE).into_rgba8());
    }
    if frames.len() < 2 {
        return Err(invalid());
    }
    Ok((frames, delays))
}

pub(super) fn compile(
    path: &Path,
    timings: &Path,
    meta: &FileMeta,
    data: Vec<u8>,
) -> Result<Motion> {
    if !valid(&data, meta) {
        return Err(invalid());
    }
    let decoder = WebPDecoder::new(Cursor::new(data)).map_err(|_| invalid())?;
    if !decoder.has_animation() || decoder.dimensions() != (meta.width, meta.height) {
        return Err(invalid());
    }
    let (frames, delays) = animation_frames(decoder)?;
    let (w, h) = frames[0].dimensions();
    let mut sheet = RgbaImage::new(w * GRID, h * (frames.len() as u32).div_ceil(GRID));
    for (i, frame) in frames.into_iter().enumerate() {
        image::imageops::replace(
            &mut sheet,
            &frame,
            i64::from(i as u32 % GRID * w),
            i64::from(i as u32 / GRID * h),
        );
    }
    let directory = path.parent().ok_or(Error::Cache)?;
    ensure_account(directory, true)?;
    let mut png = NamedTempFile::new_in(directory)?;
    sheet
        .write_to(png.as_file_mut(), ImageFormat::Png)
        .map_err(|_| Error::Cache)?;
    png.persist(path).map_err(|_| Error::Cache)?;
    let mut info = NamedTempFile::new_in(directory)?;
    serde_json::to_writer(info.as_file_mut(), &delays).map_err(|_| Error::Cache)?;
    info.persist(timings).map_err(|_| Error::Cache)?;
    Ok(Motion {
        path: path.into(),
        columns: GRID,
        width: w,
        height: h,
        delays,
    })
}

impl PreviewStore {
    pub async fn theme_motion(
        &self,
        session: &Session,
        snapshot: &crate::config::Snapshot,
        key: &str,
    ) -> Result<Motion> {
        self.check_account(session)?;
        let meta = snapshot.resources.get(key).ok_or(Error::Protocol)?;
        if !snapshot.valid() {
            return Err(invalid());
        }
        self.visual_motion(session, key, meta.clone()).await
    }

    pub(super) async fn visual_motion(
        &self,
        session: &Session,
        key: &str,
        meta: FileMeta,
    ) -> Result<Motion> {
        if !meta.visual(key)
            || meta.mime != "image/webp"
            || meta.duration_ms == 0
            || meta.width > 1024
            || meta.height > 1024
            || meta.bytes > 8 * MIB
        {
            return Err(invalid());
        }
        let source = Origin::Public(object_url(&self.base, key, "animated")?);
        let rendered = self.renders.path(&self.directory)?;
        let png = rendered.join(format!("{}-motion.png", meta.sha256));
        let timings = rendered.join(format!("{}-motion.json", meta.sha256));
        let raw = self.directory.join(format!("{}.media", meta.sha256));
        let guard = download_gate(&raw).lock_owned().await;
        let (path, info) = (png.clone(), timings.clone());
        let (saved, file) = (raw.clone(), meta.clone());
        let hit = tokio::task::spawn_blocking(move || {
            ensure_account(path.parent().ok_or(Error::Cache)?, false)?;
            if let Some(sheet) = Motion::read(&path, &info) {
                return Ok(Some(sheet));
            }
            verified_visual(&saved, &file)
                .map(|bytes| compile(&path, &info, &file, bytes))
                .transpose()
        })
        .await
        .map_err(|_| Error::Cache)??;
        if let Some(hit) = hit {
            return Ok(hit);
        }
        let mut data = Vec::with_capacity(meta.bytes as usize);
        self.fetch(session, source, &meta, &mut data, None).await?;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            ensure_account(raw.parent().ok_or(Error::Cache)?, true)?;
            let _ = blobs::put(raw.parent().ok_or(Error::Cache)?, &meta, data.as_slice());
            compile(&png, &timings, &meta, data)
        })
        .await
        .map_err(|_| Error::Cache)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animated_webp_is_bounded_and_cache_metadata_does_not_supply_paths() {
        use webp::{AnimEncoder, AnimFrame, WebPConfig};
        let config = WebPConfig::new().unwrap();
        let mut encoder = AnimEncoder::new(32, 16, &config);
        let red = [255, 0, 0, 255].repeat(512);
        let green = [0, 255, 0, 255].repeat(512);
        encoder.add_frame(AnimFrame::from_rgba(&red, 32, 16, 0));
        encoder.add_frame(AnimFrame::from_rgba(&green, 32, 16, 40));
        encoder.add_frame(AnimFrame::from_rgba(&red, 32, 16, 250));
        let raw = encoder.encode().to_vec();
        let meta = FileMeta {
            bytes: raw.len() as u64,
            mime: "image/webp".into(),
            sha256: format!("{:x}", Sha256::digest(&raw)),
            width: 32,
            height: 16,
            duration_ms: 500,
        };
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("cache");
        let path = dir.join(format!("{}-motion.png", meta.sha256));
        let timing = dir.join(format!("{}-motion.json", meta.sha256));
        let sheet = compile(&path, &timing, &meta, raw.clone()).unwrap();
        assert_eq!((sheet.width, sheet.height), (32, 16));
        assert_eq!(sheet.delays.len(), 3);
        assert_eq!(sheet.delays[0], 100);
        assert_eq!(sheet.delays[1], 210);
        assert_eq!(Motion::read(&path, &timing).unwrap().delays, sheet.delays);
        let mut bad = raw;
        bad[5] ^= 1;
        assert!(compile(&path, &timing, &meta, bad).is_err());
        fs::write(&timing, b"[20,30]").unwrap();
        assert!(Motion::read(&path, &timing).is_none());
        assert!(cache_bytes(&dir, false).unwrap() > 0);
        assert_eq!(cache_bytes(&dir, true).unwrap(), 0);
    }
}
