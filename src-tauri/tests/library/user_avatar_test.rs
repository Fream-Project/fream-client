use super::*;

/// Helper Method: Fresh temp folder
///
/// # Arguments
/// * `name` - folder name
///
/// # Returns
/// PathBuf
fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fream-avatar-test-{}-{}", name, uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Formats by signature
#[test]
fn formats_by_signature() {
    assert_eq!(picture_format(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A]), PictureFormat::Image);
    assert_eq!(picture_format(&[0xFF, 0xD8, 0xFF, 0xE0]), PictureFormat::Image);
    assert_eq!(picture_format(b"GIF89a...."), PictureFormat::Image);
    assert_eq!(picture_format(&[0x1A, 0x45, 0xDF, 0xA3, 0, 0]), PictureFormat::Video);
    assert_eq!(picture_format(b"\0\0\0\x20ftypisom"), PictureFormat::Video);
    assert_eq!(picture_format(b"<html>"), PictureFormat::Unknown);
    assert_eq!(picture_format(b""), PictureFormat::Unknown);
}

/// Images are stored unknown removes the old one
#[test]
fn images_are_stored_unknown_removes_the_old_one() {
    let dir = temp("store");
    let target = dir.join("avatar").join("avatar.img");
    let png = [0x89, b'P', b'N', b'G', 1, 2, 3];
    assert!(store_picture(&target, &png));
    assert_eq!(std::fs::read(&target).unwrap(), png);
    assert!(!dir.join("avatar").join("avatar.download").exists());
    // Not a picture: no avatar instead of a broken one
    assert!(!store_picture(&target, b"<html>error</html>"));
    assert!(!target.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Placeholder is in the variables
#[test]
fn placeholder_is_in_the_variables() {
    let ctx = crate::library::execution::ExecutionContext {
        user_avatar: Some(PathBuf::from("/x/avatar.img")),
        ..Default::default()
    };
    assert_eq!(ctx.to_variable_map()["USER_AVATAR"], "/x/avatar.img");
}

/// Video picture becomes a png frame
#[test]
fn video_picture_becomes_a_png_frame() {
    let has_ffmpeg = std::process::Command::new("ffmpeg").arg("-version").output().map(|o| o.status.success()).unwrap_or(false);
    if !has_ffmpeg {
        println!("ffmpeg missing: skipped");
        return;
    }
    let dir = temp("video");
    let webm = dir.join("in.webm");
    let made = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=0x66c0f4:s=64x64:d=1", "-c:v", "libvpx-vp9"])
        .arg(&webm)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !made {
        println!("ffmpeg cannot encode VP9 here: skipped");
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let target = dir.join("avatar").join("avatar.img");
    assert!(store_picture(&target, &std::fs::read(&webm).unwrap()));
    assert_eq!(picture_format(&std::fs::read(&target).unwrap()), PictureFormat::Image);
    assert!(std::fs::read(&target).unwrap().starts_with(&[0x89, b'P', b'N', b'G']));
    assert!(!dir.join("avatar").join("avatar.video").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
