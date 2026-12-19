//! Native WinRT media codecs are loaded on demand. If a codec or Media
//! Feature Pack is missing the desktop caller can still use local FFmpeg.
use super::{MIB, VideoInfo};
use std::path::{Path, PathBuf};
use windows::{
    Foundation::TimeSpan,
    Media::{
        Editing::{MediaClip, MediaComposition, VideoFramePrecision},
        MediaProperties::{AudioEncodingProperties, MediaEncodingProfile, VideoEncodingQuality},
        Transcoding::MediaTranscoder,
    },
    Storage::{FileProperties::VideoOrientation, StorageFile, Streams::DataReader},
    core::HSTRING,
};
use windows_future::IAsyncActionWithProgress;

// Dropping an async Rust task does not by itself stop a WinRT operation.
struct Encoding(IAsyncActionWithProgress<f64>);
impl Drop for Encoding {
    fn drop(&mut self) {
        let _ = self.0.Cancel();
    }
}

async fn file(path: &Path) -> Option<StorageFile> {
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
        .ok()?
        .await
        .ok()
}

fn metadata(clip: &MediaClip, work: &Path) -> Option<VideoInfo> {
    let props = clip.GetVideoEncodingProperties().ok()?;
    let duration = clip.OriginalDuration().ok()?.Duration;
    let info = VideoInfo {
        width: props.Width().ok()?,
        height: props.Height().ok()?,
        duration_ms: u32::try_from(duration / 10000).ok()?,
        poster: work.join("native-poster"),
    };
    info.validate().ok()?;
    Some(info)
}

// WinRT objects are apartment-bound. Keep the complete operation on one
// worker. Cancellation drops the receiver and stops the active codec there.
pub(super) async fn prepare(work: &Path, path: &Path) -> Option<(PathBuf, VideoInfo)> {
    let path = path.to_owned();
    let (cancel, stopped) = tokio::sync::oneshot::channel::<()>();
    let result = tokio::task::spawn_blocking(move || {
        let dir = tempfile::tempdir().ok()?;
        tokio::runtime::Handle::current().block_on(async move {
            tokio::select! { biased;
                _ = stopped => None,
                output = convert(dir.path(), &path) => output.map(|value|(dir,value))
            }
        })
    })
    .await
    .ok()?;
    drop(cancel);
    let (_dir, (video, mut info)) = result?;
    let dest = work.join("native.mp4");
    let poster = work.join("native-poster");
    tokio::fs::rename(video, &dest).await.ok()?;
    tokio::fs::rename(&info.poster, &poster).await.ok()?;
    info.poster = poster;
    Some((dest, info))
}

async fn convert(work: &Path, path: &Path) -> Option<(PathBuf, VideoInfo)> {
    let source = file(path).await?;
    let clip = MediaClip::CreateFromFileAsync(&source).ok()?.await.ok()?;
    let input = metadata(&clip, work)?;
    let audio = clip.EmbeddedAudioTracks().ok()?.Size().ok()? > 0;
    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p).ok()?;
    let video = profile.Video().ok()?;
    let (w, h) = (input.width, input.height);
    let scale = 1.0_f64
        .min(1280.0 / f64::from(w.max(h)))
        .min(720.0 / f64::from(w.min(h)));
    let even = |n: u32| ((scale * f64::from(n) / 2.0).round() as u32).max(1) * 2;
    let (w, h) = (even(w), even(h));
    video.SetWidth(w).ok()?;
    video.SetHeight(h).ok()?;
    let budget = 240 * MIB * 8000 / u64::from(input.duration_ms) - 96000;
    video
        .SetBitrate(u64::from((w * h * 2).clamp(350_000, 1_900_000)).min(budget) as u32)
        .ok()?;
    let fps = clip.GetVideoEncodingProperties().ok()?.FrameRate().ok()?;
    let (num, den) = (fps.Numerator().ok()?, fps.Denominator().ok()?);
    if num > 0 && den > 0 && num < den.saturating_mul(30) {
        let rate = video.FrameRate().ok()?;
        rate.SetNumerator(num).ok()?;
        rate.SetDenominator(den).ok()?;
    }
    if audio {
        profile.Audio().ok()?.SetBitrate(96_000).ok()?;
    } else {
        profile.SetAudio(None::<&AudioEncodingProperties>).ok()?;
    }
    let output = work.join("native.mp4");
    tokio::fs::File::create_new(&output).await.ok()?;
    let target = file(&output).await?;
    let encoder = MediaTranscoder::new().ok()?;
    encoder.SetAlwaysReencode(true).ok()?;
    encoder.SetHardwareAccelerationEnabled(true).ok()?;
    let plan = encoder
        .PrepareFileTranscodeAsync(&source, &target, &profile)
        .ok()?
        .await
        .ok()?;
    if !plan.CanTranscode().ok()? {
        return None;
    }
    let operation = Encoding(plan.TranscodeAsync().ok()?);
    operation.0.clone().await.ok()?;
    let movie = MediaClip::CreateFromFileAsync(&target).ok()?.await.ok()?;
    let mut info = metadata(&movie, work)?;
    if info.duration_ms.abs_diff(input.duration_ms) > 1000
        || (audio && movie.EmbeddedAudioTracks().ok()?.Size().ok()? == 0)
    {
        return None;
    }
    let properties = target
        .Properties()
        .ok()?
        .GetVideoPropertiesAsync()
        .ok()?
        .await
        .ok()?;
    if matches!(
        properties.Orientation().ok()?,
        VideoOrientation::Rotate90 | VideoOrientation::Rotate270
    ) {
        std::mem::swap(&mut info.width, &mut info.height);
    }
    let composition = MediaComposition::new().ok()?;
    composition.Clips().ok()?.Append(&movie).ok()?;
    let edge = info.width.max(info.height);
    let dim = |v: u32| ((v * edge.min(640) + edge / 2) / edge).max(1) as i32;
    let image = composition
        .GetThumbnailAsync(
            TimeSpan { Duration: 0 },
            dim(info.width),
            dim(info.height),
            VideoFramePrecision::NearestFrame,
        )
        .ok()?
        .await
        .ok()?;
    let len = u32::try_from(image.Size().ok()?).ok()?;
    if !(1..=8 * 1024 * 1024).contains(&len) {
        return None;
    }
    let reader = DataReader::CreateDataReader(&image.GetInputStreamAt(0).ok()?).ok()?;
    if reader.LoadAsync(len).ok()?.await.ok()? != len {
        return None;
    }
    let mut data = vec![0; len as usize];
    reader.ReadBytes(&mut data).ok()?;
    tokio::fs::write(&info.poster, data).await.ok()?;
    Some((output, info))
}
