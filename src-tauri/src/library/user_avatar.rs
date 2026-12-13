//! `{USER_AVATAR}`: the player's Fream profile picture as an image file for the game's launch, e.g. for the Steam
//! emulator's `account_avatar.png`, the emulator sends it to the other players, their games show it in the friend
//! list
//!
//! Fetched before every launch into `<user>/metadata/avatar/avatar.img` (PNG, JPEG or the first frame of a GIF, as
//! stored, a WebM/MP4 picture becomes a PNG of its first frame with ffmpeg, if installed), the placeholder always
//! exists, without a picture the file does not exist, so a plan checks it, `[ -s "{USER_AVATAR}" ]`. Server not
//! reachable: the picture of the last launch stays

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::library::config::Scope;
use crate::library::storage;

/// What a profile picture file is, by its first bytes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureFormat {
    /// PNG, also APNG, JPEG, GIF: image loaders read them directly, GIF and APNG: the first frame
    Image,
    /// WebM / MP4, Matroska or ISO media: needs a frame taken out
    Video,
    Unknown,
}

/// Picture format from the first bytes
///
/// # Arguments
/// * `bytes` - file content
///
/// # Returns
/// PictureFormat
pub fn picture_format(bytes: &[u8]) -> PictureFormat {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) || bytes.starts_with(&[0xFF, 0xD8, 0xFF]) || bytes.starts_with(b"GIF8") {
        PictureFormat::Image
    } else if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) || bytes.get(4..8) == Some(b"ftyp") {
        PictureFormat::Video
    } else {
        PictureFormat::Unknown
    }
}

/// Cached avatar of a user
///
/// # Arguments
/// * `scope` - storage scope
///
/// # Returns
/// PathBuf of the file
pub fn avatar_path(scope: &Scope) -> PathBuf {
    storage::metadata_dir(&scope.base_path, &scope.server_url, &scope.user_id).join("avatar").join("avatar.img")
}

/// Stores `bytes`, the profile picture as the avatar file, `false` if it is no usable picture, the old file is
/// removed then
///
/// # Arguments
/// * `target` - &Path
/// * `bytes` - &[u8]
///
/// # Returns
/// bool
pub fn store_picture(target: &Path, bytes: &[u8]) -> bool {
    let Some(dir) = target.parent() else { return false };
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let temp = dir.join("avatar.download");
    let stored = match picture_format(bytes) {
        PictureFormat::Image => std::fs::write(&temp, bytes).is_ok(),
        PictureFormat::Video => {
            let video = dir.join("avatar.video");
            let ok = std::fs::write(&video, bytes).is_ok()
                && std::process::Command::new("ffmpeg")
                    .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
                    .arg(&video)
                    .args(["-frames:v", "1", "-f", "image2", "-c:v", "png"])
                    .arg(&temp)
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
            let _ = std::fs::remove_file(&video);
            ok
        }
        PictureFormat::Unknown => false,
    };
    if stored && std::fs::rename(&temp, target).is_ok() {
        return true;
    }
    let _ = std::fs::remove_file(&temp);
    let _ = std::fs::remove_file(target);
    false
}

/// Helper Method: Loads the profile picture
///
/// # Arguments
/// * `server_url` - server
/// * `user_id` - user
/// * `jwt` - JWT of the user
///
/// # Returns
/// Bytes, None without picture
///
/// # Errors
/// Err when the server fails
async fn fetch_picture(server_url: &str, user_id: &str, jwt: &str) -> Result<Option<Vec<u8>>, String> {
    let base = server_url.trim_end_matches('/');
    let auth = format!("Bearer {}", jwt.trim_matches('"'));
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    let summary: serde_json::Value = client
        .get(format!("{}/api/user/summary?userUUID={}", base, user_id))
        .header("Authorization", &auth)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let Some(media_id) = summary.get("profilePictureId").and_then(|v| v.as_str()).filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    let bytes = client
        .get(format!("{}/api/media/{}", base, media_id.trim()))
        .header("Authorization", &auth)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    Ok(Some(bytes.to_vec()))
}

/// Brings the avatar file up to date for a launch and returns its path, for `{USER_AVATAR}`
///
/// # Arguments
/// * `scope` - &Scope
/// * `jwt` - &str
///
/// # Returns
/// PathBuf
pub async fn prepare(scope: &Scope, jwt: &str) -> PathBuf {
    let target = avatar_path(scope);
    match fetch_picture(&scope.server_url, &scope.user_id, jwt).await {
        Ok(Some(bytes)) => {
            let target_clone = target.clone();
            let stored = tokio::task::spawn_blocking(move || store_picture(&target_clone, &bytes)).await.unwrap_or(false);
            if !stored {
                println!("[UserAvatar] profile picture is no usable image (or ffmpeg missing for a video): none");
            }
        }
        // No profile picture, any more
        Ok(None) => {
            let _ = std::fs::remove_file(&target);
        }
        Err(e) => println!("[UserAvatar] profile picture not fetched ({}), keeping the last one", e),
    }
    target
}

#[cfg(test)]
#[path = "../../tests/library/user_avatar_test.rs"]
mod tests;
