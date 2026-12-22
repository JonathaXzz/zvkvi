//! ZvkVI: the home page's banner.
//!
//! A `banner.png` (or `.jpg`, `.jpeg`, `.webp`) beside the launcher's
//! configuration is the player's own; otherwise the title's own splash
//! (`xbs_splash.png` in the game folder). Nothing of the title's is shipped
//! with the launcher: the picture is read from the player's copy and handed
//! to the page as a `data:` address.

use std::path::{Path, PathBuf};

/// Pictures larger than this are not sent.
const MOST: u64 = 24 << 20;

fn mime(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// The picture to show: the player's, else the title's splash.
pub fn banner_path(base: &Path, game_dir: Option<&Path>) -> Option<PathBuf> {
    ["banner.png", "banner.jpg", "banner.jpeg", "banner.webp"]
        .iter()
        .map(|name| base.join(name))
        .chain(game_dir.map(|dir| dir.join("xbs_splash.png")))
        .find(|path| path.is_file() && std::fs::metadata(path).is_ok_and(|m| m.len() <= MOST))
}

/// Standard base64 with padding.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[tauri::command]
pub fn home_banner(state: tauri::State<'_, crate::Launcher>) -> Option<String> {
    let config = crate::config::Config::load(&state.base).ok();
    let game = config.as_ref().map(|c| c.paths.game_dir.as_path()).filter(|d| !d.as_os_str().is_empty());
    let path = banner_path(&state.base, game)?;
    let bytes = std::fs::read(&path).ok()?;
    Some(format!("data:{};base64,{}", mime(&path)?, base64(&bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }

    #[test]
    fn the_players_banner_comes_before_the_titles() {
        let base = tempfile::tempdir().unwrap();
        let game = tempfile::tempdir().unwrap();
        assert_eq!(banner_path(base.path(), Some(game.path())), None);
        std::fs::write(game.path().join("xbs_splash.png"), b"png").unwrap();
        assert_eq!(banner_path(base.path(), Some(game.path())), Some(game.path().join("xbs_splash.png")));
        std::fs::write(base.path().join("banner.jpg"), b"jpg").unwrap();
        assert_eq!(banner_path(base.path(), Some(game.path())), Some(base.path().join("banner.jpg")));
    }
}
