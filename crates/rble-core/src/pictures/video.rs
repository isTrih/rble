//! Locally compressed AVC/AAC MP4 and WebP poster. Only a bounded metadata
//! section enters memory. A failed transcode never falls back to the original.
use super::{Encoded, MIB, Media, Purpose, decode, encode, fit};
use crate::{Error, Result, Session};
use serde::Deserialize;
#[cfg(windows)]
#[path = "windows.rs"]
mod native;
use std::{
    fs::{self, File},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoInfo {
    pub poster: PathBuf,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u32,
}

fn invalid() -> Error {
    Error::Api(400, "invalid_video".into())
}
impl VideoInfo {
    fn validate(&self) -> Result<()> {
        if !(1..=3_600_000).contains(&self.duration_ms)
            || !(1..=8192).contains(&self.width)
            || !(1..=8192).contains(&self.height)
            || self.width * self.height > 40_000_000
        {
            return Err(invalid());
        }
        Ok(())
    }
}

pub(super) fn frontload(path: &Path, work: &Path) -> Result<PathBuf> {
    let mut input = File::open(path)?;
    let config = mp4san::Config::builder()
        .max_metadata_size(16 * MIB)
        .build();
    let plan = mp4san::sanitize_with_config(&mut input, config).map_err(|_| invalid())?;
    let Some(metadata) = plan.metadata else {
        return Ok(path.to_path_buf());
    };
    let path = work.join("faststart.mp4");
    let mut out = File::create(&path)?;
    out.write_all(&metadata)?;
    input.seek(SeekFrom::Start(plan.data.offset))?;
    if io::copy(&mut input.take(plan.data.len), &mut out)? != plan.data.len {
        return Err(invalid());
    }
    Ok(path)
}
fn package(work: &Path, path: PathBuf, info: VideoInfo) -> Result<(Encoded, Encoded)> {
    info.validate()?;
    let path = frontload(&path, work)?;
    if !(1..=256 * MIB).contains(&fs::metadata(&path)?.len()) {
        return Err(invalid());
    }
    let source = File::open(info.poster)?;
    if !(1..=8 * MIB).contains(&source.metadata()?.len()) {
        return Err(invalid());
    }
    let poster = decode(BufReader::new(source), None)?;
    let resized = fit(poster, 640.min(info.width.max(info.height)));
    if resized.width() > info.width || resized.height() > info.height {
        return Err(invalid());
    }
    let poster = encode(&resized, work.join("cover.webp"), 2 * MIB)?;
    let main = Encoded {
        path,
        mime: "video/mp4".into(),
        width: info.width,
        height: info.height,
        duration_ms: info.duration_ms,
    };
    Ok((main, poster))
}

impl Session {
    /// Mobile callers supply a normalized MP4 and a poster from the system
    /// exporter. Desktop can use the locally installed ffmpeg/ffprobe tools.
    pub async fn upload_clip(
        &self,
        path: PathBuf,
        channel: String,
        info: Option<VideoInfo>,
    ) -> Result<Media> {
        let input = tokio::fs::metadata(&path).await?;
        if !input.is_file() || !(1..=256 * MIB).contains(&input.len()) {
            return Err(invalid());
        }
        let dir = super::workspace(&path)?;
        let (path, info) = match info {
            Some(info) => (path, info),
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            None => desktop::prepare(dir.path(), path).await?,
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            None => return Err(invalid()),
        };
        let (main, poster, _dir) = tokio::task::spawn_blocking(move || {
            let (main, poster) = package(dir.path(), path, info)?;
            Ok::<_, Error>((main, poster, dir))
        })
        .await
        .map_err(|_| invalid())??;
        self.upload_prepared(Purpose::Video, Some(channel), main, Some(poster))
            .await
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod desktop {
    use super::*;
    use std::{process::Stdio, time::Duration};
    use tokio::{process::Command, time::timeout};

    fn executable(name: &str) -> Result<PathBuf> {
        let mut paths = Vec::new();
        if let Some(parent) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_owned))
        {
            paths.push(parent);
        }
        #[cfg(unix)]
        paths.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
        paths.extend(
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                .filter(|p| p.is_absolute()),
        );
        let exe = format!("{name}{}", std::env::consts::EXE_SUFFIX);
        paths
            .into_iter()
            .map(|dir| dir.join(&exe))
            .find(|p| p.is_file())
            .ok_or_else(|| Error::Api(400, "video_tools".into()))
    }
    fn tool(name: &str) -> Result<Command> {
        let bin = executable(name)?;
        #[cfg(unix)]
        let mut cmd = if name == "ffmpeg" && Path::new("/usr/bin/nice").is_file() {
            let mut cmd = Command::new("/usr/bin/nice");
            cmd.args(["-n", "10"]).arg(bin);
            cmd
        } else {
            Command::new(bin)
        };
        #[cfg(windows)]
        let mut cmd = Command::new(bin);
        cmd.kill_on_drop(true)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::null())
            .env_remove("FFREPORT")
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-format_whitelist",
                "mov,matroska,webm",
            ]);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000 | 0x00004000); // no console, below normal
        Ok(cmd)
    }
    async fn probe(source: &Path, work: &Path) -> Result<VideoInfo> {
        let output = timeout(
            Duration::from_secs(15),
            tool("ffprobe")?
                .args([
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=width,height:stream_side_data=rotation:format=duration",
                    "-of",
                    "json",
                    "-i",
                ])
                .arg(source)
                .stdout(Stdio::piped())
                .output(),
        )
        .await??;
        if !output.status.success() || output.stdout.len() > 16 * 1024 {
            return Err(invalid());
        }
        let meta: serde_json::Value =
            serde_json::from_slice(&output.stdout).map_err(|_| invalid())?;
        let stream = &meta["streams"][0];
        let side = |name: &str| {
            stream[name]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(invalid)
        };
        let (mut width, mut height) = (side("width")?, side("height")?);
        let rotation = stream["side_data_list"][0]["rotation"]
            .as_i64()
            .unwrap_or(0);
        if rotation.rem_euclid(180) == 90 {
            std::mem::swap(&mut width, &mut height);
        }
        let seconds = meta["format"]["duration"]
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .ok_or_else(invalid)?;
        let info = VideoInfo {
            width,
            height,
            duration_ms: (seconds * 1000.0).round() as u32,
            poster: work.join("still.png"),
        };
        info.validate()?;
        Ok(info)
    }

    #[cfg(target_os = "macos")]
    async fn apple(work: &Path, source: &Path, helper: &Path) -> Result<(PathBuf, VideoInfo)> {
        use tokio::io::AsyncWriteExt;
        let folder = work.join("apple");
        tokio::fs::create_dir(&folder).await?;
        let mut task = Command::new("/usr/bin/nice")
            .args(["-n", "10"])
            .arg(helper)
            .current_dir(&folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = task.stdin.take().ok_or_else(invalid)?;
        stdin
            .write_all(source.as_os_str().as_encoded_bytes())
            .await?;
        drop(stdin);
        let output = timeout(Duration::from_secs(3600), task.wait_with_output()).await??;
        if !output.status.success() || output.stdout.len() > 64 {
            return Err(invalid());
        }
        let mut fields = std::str::from_utf8(&output.stdout)
            .map_err(|_| invalid())?
            .split_ascii_whitespace();
        let mut field = || {
            fields
                .next()
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or_else(invalid)
        };
        let info = VideoInfo {
            poster: folder.join("cover.png"),
            width: field()?,
            height: field()?,
            duration_ms: field()?,
        };
        info.validate()?;
        Ok((folder.join("clip.mp4"), info))
    }
    pub(super) async fn prepare(work: &Path, path: PathBuf) -> Result<(PathBuf, VideoInfo)> {
        #[cfg(windows)]
        if path.is_absolute()
            && let Ok(Some(video)) =
                timeout(Duration::from_secs(3600), native::prepare(work, &path)).await
        {
            return Ok(video);
        }
        let source = tokio::fs::canonicalize(path).await?;
        #[cfg(target_os = "macos")]
        if let Some(parent) = std::env::current_exe()?.parent() {
            let helper = parent.join("RbleMedia");
            if helper.is_file() {
                if let Ok(clip) = apple(work, &source, &helper).await {
                    return Ok(clip);
                }
                // FFmpeg remains useful for containers unsupported by AVFoundation.
                if executable("ffmpeg").is_err() {
                    return Err(invalid());
                }
            }
        }
        let input = probe(&source, work).await?;
        let dest = work.join("clip.mp4");
        let (w, h) = if input.width >= input.height {
            (1280, 720)
        } else {
            (720, 1280)
        };
        let scale = format!(
            "scale=w='min({w},iw)':h='min({h},ih)':force_original_aspect_ratio=decrease:force_divisible_by=2"
        );
        let seconds = u64::from(input.duration_ms).div_ceil(1000);
        // Leave space for audio and MP4 overhead, even for long clips.
        let max_kbps = (240 * MIB * 8 / seconds / 1000 - 96).min(2400);
        let mut command = tool("ffmpeg")?;
        command
            .args(["-nostdin", "-filter_threads", "1", "-threads", "2", "-i"])
            .arg(&source)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-vf",
                &scale,
                "-fpsmax",
                "30",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "25",
                "-maxrate",
                &format!("{max_kbps}k"),
                "-bufsize",
                &format!("{}k", max_kbps * 2),
                "-threads",
                "2",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-b:a",
                "96k",
                "-map_metadata",
                "-1",
                "-map_chapters",
                "-1",
                "-movflags",
                "+faststart",
                "-fs",
                "268435457",
            ])
            .arg(&dest)
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-vf",
                "scale=w='min(640,iw)':h='min(640,ih)':force_original_aspect_ratio=decrease",
                "-threads",
                "1",
                "-map_metadata",
                "-1",
            ])
            .arg(&input.poster);
        let deadline = Duration::from_secs((seconds * 3 + 30).clamp(90, 3600));
        if !timeout(deadline, command.status()).await??.success() {
            return Err(invalid());
        }
        let info = probe(&dest, work).await?;
        if info.duration_ms.abs_diff(input.duration_ms) > 1000 || info.width > w || info.height > h
        {
            return Err(invalid());
        }
        Ok((dest, info))
    }

    #[tokio::test]
    #[ignore = "requires an installed FFmpeg toolchain"]
    async fn compresses_portrait_movie_with_sound_and_removes_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("portrait.mp4");
        let status = Command::new(executable("ffmpeg").unwrap())
            .args([
                "-v",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=1080x1920:duration=1:rate=60",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=660:duration=1",
                "-metadata",
                "title=private-title",
                "-threads",
                "2",
                "-preset",
                "ultrafast",
                "-c:v",
                "libx264",
                "-crf",
                "11",
                "-c:a",
                "aac",
            ])
            .arg(&source)
            .status()
            .await
            .unwrap();
        assert!(status.success());
        let original = fs::metadata(&source).unwrap().len();
        let (clip, info) = prepare(dir.path(), source.clone()).await.unwrap();
        let (video, poster) = package(dir.path(), clip, info).unwrap();
        assert_eq!((video.width, video.height), (720, 1280));
        assert_eq!((poster.width, poster.height), (360, 640));
        assert_eq!(fs::metadata(&source).unwrap().len(), original);
        let encoded = fs::metadata(&video.path).unwrap().len();
        assert!(encoded < original / 2);
        println!("Portrait MP4: {original} -> {encoded} bytes");
        let data = tool("ffprobe")
            .unwrap()
            .args([
                "-show_entries",
                "stream=codec_name,nb_frames:format_tags=title",
                "-of",
                "json",
                "-i",
            ])
            .arg(&video.path)
            .stdout(Stdio::piped())
            .output()
            .await
            .unwrap();
        assert!(data.status.success());
        let value: serde_json::Value = serde_json::from_slice(&data.stdout).unwrap();
        assert_eq!(value["streams"][0]["codec_name"], "h264");
        assert_eq!(value["streams"][1]["codec_name"], "aac");
        let frames = value["streams"][0]["nb_frames"]
            .as_str()
            .unwrap()
            .parse::<u32>()
            .unwrap();
        assert!((28..=32).contains(&frames));
        assert!(value["format"]["tags"]["title"].is_null());
    }

    #[tokio::test]
    #[ignore = "requires an installed FFmpeg toolchain"]
    async fn real_faststart_and_poster() {
        for ext in ["mp4", "webm"] {
            let dir = tempfile::tempdir().unwrap();
            let source = dir.path().join(format!("local test.{ext}"));
            let status = Command::new(executable("ffmpeg").unwrap())
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=800x450:duration=1:rate=10",
                    "-threads",
                    "2",
                ])
                .arg(&source)
                .status()
                .await
                .unwrap();
            assert!(status.success());
            if ext == "mp4" {
                let front = frontload(&source, dir.path()).unwrap();
                assert_ne!(front, source);
                assert!(
                    mp4san::sanitize(File::open(front).unwrap())
                        .unwrap()
                        .metadata
                        .is_none()
                );
            }
            let (clip, info) = prepare(dir.path(), source).await.unwrap();
            let (video, poster) = package(dir.path(), clip, info).unwrap();
            assert_eq!(video.mime, "video/mp4");
            assert!(
                mp4san::sanitize(File::open(&video.path).unwrap())
                    .unwrap()
                    .metadata
                    .is_none()
            );
            assert_eq!((video.width, video.height), (800, 450));
            assert!((990..=1100).contains(&video.duration_ms));
            assert_eq!((poster.width, poster.height), (640, 360));
            assert_eq!(&poster.mime, "image/webp");
        }
    }
}
