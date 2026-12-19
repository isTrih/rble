//! Devices produce a self-contained file and a poster. Compatible streams are
//! remuxed without re-encoding. Only a bounded metadata section enters memory.
use super::{Encoded, MIB, Media, Purpose, decode, encode, fit};
use crate::{Error, Result, Session};
use serde::Deserialize;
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
fn package(work: &Path, path: PathBuf, info: VideoInfo, webm: bool) -> Result<(Encoded, Encoded)> {
    info.validate()?;
    let path = if webm { path } else { frontload(&path, work)? };
    if !(1..=256 * MIB).contains(&fs::metadata(&path)?.len()) {
        return Err(invalid());
    }
    let source = File::open(info.poster)?;
    if !(1..=8 * MIB).contains(&source.metadata()?.len()) {
        return Err(invalid());
    }
    let poster = decode(BufReader::new(source), None)?;
    let resized = fit(&poster, 640.min(info.width.max(info.height)));
    if resized.width() > info.width || resized.height() > info.height {
        return Err(invalid());
    }
    let poster = encode(&resized, work.join("cover.webp"), false, 2 * MIB)?;
    let main = Encoded {
        path,
        mime: if webm { "video/webm" } else { "video/mp4" }.into(),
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
        let (path, info, webm) = match info {
            Some(info) => (path, info, false),
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            None => desktop::prepare(dir.path(), path).await?,
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            None => return Err(invalid()),
        };
        let (main, poster, _dir) = tokio::task::spawn_blocking(move || {
            let (main, poster) = package(dir.path(), path, info, webm)?;
            Ok::<_, Error>((main, poster, dir))
        })
        .await
        .map_err(|_| invalid())??;
        self.upload(Purpose::Video, Some(channel), main, Some(poster))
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
        let mut cmd = Command::new(executable(name)?);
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
        cmd.creation_flags(0x08000000);
        Ok(cmd)
    }
    pub(super) async fn prepare(work: &Path, path: PathBuf) -> Result<(PathBuf, VideoInfo, bool)> {
        let source = tokio::fs::canonicalize(path).await?;
        let output = timeout(
            Duration::from_secs(15),
            tool("ffprobe")?
                .args([
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=width,height:stream_side_data=rotation:format=duration,format_name",
                    "-of",
                    "json",
                    "-i",
                ])
                .arg(&source)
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
        let webm = meta["format"]["format_name"]
            .as_str()
            .is_some_and(|s| s.contains("webm"));
        let info = VideoInfo {
            width,
            height,
            duration_ms: (seconds * 1000.0).round() as u32,
            poster: work.join("still.jpg"),
        };
        info.validate()?;
        let dest = work.join(if webm { "clip.webm" } else { "clip.mp4" });
        let mut command = tool("ffmpeg")?;
        command
            .args(["-nostdin", "-threads", "2", "-i"])
            .arg(source)
            .args([
                "-map",
                "0:v:0",
                "-map",
                "0:a:0?",
                "-c",
                "copy",
                "-map_metadata",
                "-1",
                "-map_chapters",
                "-1",
            ]);
        if webm {
            command.args(["-cues_to_front", "1"]);
        } else {
            command.args(["-movflags", "+faststart"]);
        }
        command
            .arg(&dest)
            .args([
                "-map",
                "0:v:0",
                "-frames:v",
                "1",
                "-vf",
                "scale=w='min(640,iw)':h='min(640,ih)':force_original_aspect_ratio=decrease",
                "-q:v",
                "3",
                "-threads",
                "1",
                "-map_metadata",
                "-1",
            ])
            .arg(&info.poster);
        if !timeout(Duration::from_secs(90), command.status())
            .await??
            .success()
        {
            return Err(invalid());
        }
        Ok((dest, info, webm))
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
            let (clip, info, webm) = prepare(dir.path(), source).await.unwrap();
            assert_eq!(webm, ext == "webm");
            let (video, poster) = package(dir.path(), clip, info, webm).unwrap();
            assert_eq!((video.width, video.height), (800, 450));
            assert!((990..=1100).contains(&video.duration_ms));
            assert_eq!((poster.width, poster.height), (640, 360));
            assert_eq!(&poster.mime, "image/webp");
        }
    }
}
