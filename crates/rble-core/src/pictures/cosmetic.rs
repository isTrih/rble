//! Convert an administrator's local image into a mandatory static WebP
//! and, only for animated WebP, a bounded, metadata-free motion layer.
use super::*;
use image::codecs::webp::WebPDecoder;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Clone, Serialize)]
pub struct ImportedCosmetic {
    pub asset: Value,
    pub preview: Option<PathBuf>,
    #[serde(skip)]
    animation: Option<Motion>,
}

impl ImportedCosmetic {
    /// Only expose files produced from the verified local upload. An edited
    /// object key must never become a local path.
    pub fn artwork(&self) -> Option<Artwork> {
        Some(Artwork {
            path: self.preview.clone()?,
            width: self.asset["width"].as_u64()?.try_into().ok()?,
            height: self.asset["height"].as_u64()?.try_into().ok()?,
            scale: 1.,
            dx: 0.,
            dy: 0.,
            opacity: 1.,
            looping: self.asset["render"]["looping"] == true,
            can_animate: self.animation.is_some(),
            motion: self.animation.clone(),
        })
    }
}

fn prepare_cosmetic(path: &Path) -> Result<Picture> {
    let file = File::open(path)?;
    let info = file.metadata()?;
    if !info.is_file() || !(1..=32 * MIB).contains(&info.len()) {
        return Err(invalid());
    }
    let reader = ImageReader::new(BufReader::new(file)).with_guessed_format()?;
    let dir = workspace(path)?;
    let output = dir.path().join("primary.webp");
    if reader.format() == Some(ImageFormat::WebP) {
        let decoder = WebPDecoder::new(reader.into_inner()).map_err(|_| invalid())?;
        if decoder.has_animation() {
            let (frames, delays) = cache::animation_frames(decoder)?;
            let (width, height) = frames[0].dimensions();
            let mut config = webp::WebPConfig::new().map_err(|_| invalid())?;
            config.quality = WEBP_QUALITY;
            let mut encoder = webp::AnimEncoder::new(width, height, &config);
            let mut duration = 0;
            for (frame, delay) in frames.iter().zip(delays) {
                encoder.add_frame(webp::AnimFrame::from_rgba(
                    frame,
                    width,
                    height,
                    duration as i32,
                ));
                duration += delay;
            }
            if duration > 120_000 {
                return Err(invalid());
            }
            let data = encoder.try_encode().map_err(|_| invalid())?;
            if data.is_empty() || data.len() as u64 > 8 * MIB {
                return Err(invalid());
            }
            // A single-color sequence can collapse to a still during encoding.
            let motion = WebPDecoder::new(std::io::Cursor::new(&*data)).map_err(|_| invalid())?;
            let variant = if motion.has_animation() {
                let target = dir.path().join("animated.webp");
                std::fs::write(&target, &*data)?;
                Some(Encoded {
                    path: target,
                    mime: "image/webp".into(),
                    width,
                    height,
                    duration_ms: duration,
                })
            } else {
                None
            };
            let main = encode(
                &DynamicImage::ImageRgba8(frames.into_iter().next().ok_or_else(invalid)?),
                output,
                12 * MIB,
            )?;
            return Ok(Picture {
                _directory: dir,
                main,
                preview: variant,
            });
        }
    }
    let still = fit(decode(BufReader::new(File::open(path)?), None)?, 2048);
    Ok(Picture {
        _directory: dir,
        main: encode(&still, output, 12 * MIB)?,
        preview: None,
    })
}

impl Session {
    /// Only called from a local administrative file picker. Server permissions
    /// are checked before granting a PUT, including when a digest is reused.
    pub async fn upload_cosmetic(&self, path: PathBuf) -> Result<ImportedCosmetic> {
        let picture = tokio::task::spawn_blocking(move || prepare_cosmetic(&path))
            .await
            .map_err(|_| invalid())??;
        let main = picture.main.path.clone();
        let variant = picture.preview.as_ref().map(|p| p.path.clone());
        let media = self
            .upload_prepared(Purpose::Cosmetic, None, picture.main, picture.preview)
            .await?;
        let base = media.objects.first().ok_or(Error::Protocol)?;
        let mut asset = json!({"static_key":base.key,"static_format":"webp",
            "width":base.metadata.width,"height":base.metadata.height,"render":{}});
        if let Some(moving) = media.objects.get(1) {
            asset["animated_key"] = json!(moving.key);
            asset["animated_format"] = json!("animated_webp");
            asset["render"] = json!({"looping":true, "duration_ms":moving.metadata.duration_ms});
        }
        let rendered = if let Some(directory) = self.upload_cache.clone() {
            let renders = self.renders.clone();
            tokio::task::spawn_blocking(move || {
                let _keep_files = picture._directory;
                renders.cosmetic(&directory, &media.objects, &main, variant.as_deref())
            })
            .await
            .ok()
            .and_then(Result::ok)
        } else {
            None
        };
        // A preview failure must not discard an already confirmed asset.
        let (preview, animation) = rendered
            .map(|(path, motion)| (Some(path), motion))
            .unwrap_or_default();
        Ok(ImportedCosmetic {
            asset,
            preview,
            animation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upload::Object;
    use webp::{AnimEncoder, AnimFrame, WebPConfig};

    #[tokio::test]
    async fn confirmed_draft_has_real_session_files_even_when_reused() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("member");
        let source = temp.path().join("frame.awebp");
        let config = WebPConfig::new().unwrap();
        let mut encoder = AnimEncoder::new(200, 100, &config);
        let red = [255, 0, 0, 192].repeat(200 * 100);
        let blue = [0, 0, 255, 192].repeat(200 * 100);
        encoder.add_frame(AnimFrame::from_rgba(&red, 200, 100, 0));
        encoder.add_frame(AnimFrame::from_rgba(&blue, 200, 100, 200));
        std::fs::write(&source, encoder.encode().as_ref()).unwrap();
        let picture = prepare_cosmetic(&source).unwrap();
        let animated = picture.preview.unwrap();
        let main = picture.main.path.clone();
        let variant = animated.path.clone();
        let mut objects = Vec::new();
        for (kind, file) in [("primary", picture.main), ("animated", animated)] {
            objects.push(Object {
                kind: kind.into(),
                key: "never-a-local-path".into(),
                metadata: file.prepare(12 * MIB).await.unwrap().metadata,
            });
        }
        let renders = Renders::default();
        let (still, motion) = renders
            .cosmetic(&cache, &objects, &main, Some(&variant))
            .unwrap();
        let sheet = motion.unwrap().path;
        assert!(still.starts_with(cache.join("views")));
        assert_eq!(image::image_dimensions(&still).unwrap(), (160, 80));
        assert!(image::open(&sheet).is_ok());
        std::fs::remove_file(&still).unwrap();
        let (recreated, _) = renders
            .cosmetic(&cache, &objects[..1], &main, None)
            .unwrap();
        assert_eq!(recreated, still);
        drop(picture._directory);
        assert!(image::open(&still).is_ok());
        drop(renders);
        assert!(!still.exists() && !sheet.exists());
    }

    #[test]
    fn local_stills_preserve_aspect_and_transparency() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("frame.png");
        image::RgbaImage::from_pixel(160, 32, image::Rgba([12, 130, 60, 50]))
            .save(&input)
            .unwrap();
        let prepared = prepare_cosmetic(&input).unwrap();
        assert_eq!((prepared.main.width, prepared.main.height), (160, 32));
        assert!(prepared.preview.is_none());
        let output = image::open(&prepared.main.path).unwrap();
        assert_eq!(output.get_pixel(5, 4)[3], 50);
        std::fs::write(&input, b"not a PNG").unwrap();
        assert!(prepare_cosmetic(&input).is_err());
    }

    #[test]
    fn animation_creates_a_matching_still_and_caps_the_frame_rate() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("frame.awebp");
        let config = WebPConfig::new().unwrap();
        let mut enc = AnimEncoder::new(640, 320, &config);
        let a = [42, 165, 78, 255].repeat(640 * 320);
        let b = [240, 170, 45, 255].repeat(640 * 320);
        enc.add_frame(AnimFrame::from_rgba(&a, 640, 320, 0));
        enc.add_frame(AnimFrame::from_rgba(&b, 640, 320, 30));
        std::fs::write(&input, enc.encode().to_vec()).unwrap();
        let picture = prepare_cosmetic(&input).unwrap();
        let animated = picture.preview.unwrap();
        assert_eq!((picture.main.width, picture.main.height), (320, 160));
        assert_eq!((animated.width, animated.height), (320, 160));
        assert!(animated.duration_ms >= 200);
        assert!(
            !WebPDecoder::new(BufReader::new(File::open(picture.main.path).unwrap()))
                .unwrap()
                .has_animation()
        );
        let decoder = WebPDecoder::new(BufReader::new(File::open(animated.path).unwrap())).unwrap();
        let (frames, delays) = cache::animation_frames(decoder).unwrap();
        assert_eq!(frames.len(), 2);
        assert!(delays.into_iter().all(|v| v >= 100));
    }
}
