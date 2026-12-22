use crate::{Error, Result};
use rble_protocol::media::{FileMeta, Purpose, Upload};

const MIB: u64 = 1024 * 1024;
pub(super) const BAD: Error = Error::bad("invalid_media");

fn validate_file(file: &FileMeta, cap: u64, side: u32, duration: u32) -> Result<()> {
    if !(1..=cap * MIB).contains(&file.bytes)
        || file.sha256.len() != 64
        || !file
            .sha256
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || file.duration_ms > duration
        || duration > 0 && file.duration_ms == 0
        || file.width > side
        || file.height > side
        || side != 0 && (file.width == 0 || file.height == 0)
        || u64::from(file.width) * u64::from(file.height) > 40_000_000
    {
        return Err(BAD);
    }
    Ok(())
}

fn still(file: &FileMeta, cap: u64, side: u32) -> Result<()> {
    if !matches!(
        file.mime.as_str(),
        "image/webp" | "image/avif" | "image/png" | "image/jpeg"
    ) {
        return Err(BAD);
    }
    validate_file(file, cap, side, 0)
}

pub(super) fn validate(input: &Upload) -> Result<u64> {
    use Purpose::*;
    let file = &input.primary;
    let variant = input.variant.as_ref();
    if input
        .channel
        .as_ref()
        .is_some_and(|id| id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        || input.channel.is_some() && !matches!(input.purpose, Image | Video | File | ChannelIcon)
    {
        return Err(BAD);
    }
    match input.purpose {
        ProfileCover => {
            if variant.is_some() {
                return Err(BAD);
            }
            still(file, 4, 2048)?;
        }
        Avatar | Cosmetic => {
            let avatar = input.purpose == Avatar;
            let side = if avatar { 2048 } else { 4096 };
            still(file, if avatar { 4 } else { 12 }, side)?;
            if let Some(animation) = variant {
                if !matches!(
                    animation.mime.as_str(),
                    "image/webp"
                        | "image/avif"
                        | "video/mp4"
                        | "video/webm"
                        | "video/quicktime"
                        | "application/vnd.rive"
                        | "application/dotlottie+zip"
                ) || (file.width, file.height) != (animation.width, animation.height)
                {
                    return Err(BAD);
                }
                validate_file(animation, if avatar { 12 } else { 32 }, side, 120_000)?;
            }
        }
        Image | Video => {
            if input.purpose == Image {
                still(file, 24, 8192)?;
            } else {
                if !matches!(file.mime.as_str(), "video/mp4" | "video/webm") {
                    return Err(BAD);
                }
                validate_file(file, 256, 8192, 3_600_000)?;
            }
            let preview = variant.ok_or(BAD)?;
            still(preview, 2, 2048)?;
            if preview.width > file.width || preview.height > file.height {
                return Err(BAD);
            }
        }
        Icon | ChannelIcon => {
            if variant.is_some()
                || file.width != file.height
                || (input.purpose == ChannelIcon && input.channel.is_none())
            {
                return Err(BAD);
            }
            still(file, 4, 2048)?;
        }
        File => {
            if input.channel.is_none()
                || variant.is_some()
                || file.mime != "application/octet-stream"
            {
                return Err(BAD);
            }
            validate_file(file, 256, 0, 0)?;
        }
        Theme | Release | Patch => {
            if variant.is_some()
                || !matches!(
                    file.mime.as_str(),
                    "application/octet-stream"
                        | "application/zip"
                        | "application/zstd"
                        | "application/vnd.android.package-archive"
                )
            {
                return Err(BAD);
            }
            validate_file(file, if input.purpose == Theme { 64 } else { 1024 }, 0, 0)?;
        }
    }
    Ok(input.parts().map(|(_, v)| v.bytes).sum())
}
