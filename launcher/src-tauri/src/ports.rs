//! ZvkVI: the other GTA VI ports on this PC (the "Outros Ports" page).
//!
//! A port is found by its launcher's file name in the game folder, the
//! folders beside it, the Downloads folder and the folders in it:
//! Pinga (`Pinga.exe`), the VODKA family (`vodka-launcher.exe`: VODKA,
//! VODKA-RDNA and forks) and Victory Bogdy (`VIctory-Bogdy-Launcher.exe`).
//! Its shader cache comes from its own settings: `launcher-config.json`
//! beside it (Pinga), the one under `%APPDATA%` or `%LOCALAPPDATA%` whose
//! `paths.larpExe` is in its folder (the VODKA family), or the fixed folder
//! of Victory Bogdy. ZvkVI itself and its own cache are never listed.
//!
//! Emptying a cache moves what it holds to the Recycle Bin; the port makes
//! a new one the next time it prepares shaders.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Launcher file names, the family they belong to, lower case.
const LAUNCHERS: &[(&str, Family)] = &[
    ("pinga.exe", Family::Pinga),
    ("vodka-launcher.exe", Family::Vodka),
    ("victory-bogdy-launcher.exe", Family::Bogdy),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    Pinga,
    Vodka,
    Bogdy,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Port {
    /// Stable for this launcher path (what the page sends back).
    pub id: String,
    pub name: String,
    pub launcher: String,
    pub folder: String,
    /// The launcher's own icon (`data:image/x-icon;base64,…`).
    pub icon: Option<String>,
    pub cache_dir: Option<String>,
    pub cache_bytes: u64,
    /// Other ports that use the same cache folder.
    pub shared_with: Vec<String>,
}

fn norm(path: &Path) -> String {
    let text = path.to_string_lossy().replace('/', "\\");
    text.trim_end_matches('\\').to_ascii_lowercase()
}

/// FNV-1a of the launcher's path: a short id that stays the same.
fn id_of(launcher: &Path) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in norm(launcher).bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// The family of a launcher file name. A browser's copy suffix such as
/// ` (1)` is ignored, so it is found too (and then left out as a copy).
fn family(file_name: &str) -> Option<(Family, bool)> {
    let lower = file_name.to_ascii_lowercase();
    let (stem, copy) = match lower.strip_suffix(".exe") {
        Some(stem) => match stem.rfind(" (") {
            Some(at) if stem.ends_with(')') && stem[at + 2..stem.len() - 1].chars().all(|c| c.is_ascii_digit()) => {
                (stem[..at].to_owned(), true)
            }
            _ => (stem.to_owned(), false),
        },
        None => return None,
    };
    let name = format!("{stem}.exe");
    LAUNCHERS.iter().find(|(file, _)| *file == name).map(|&(_, family)| (family, copy))
}

/// The folders searched for launchers (each one level deep).
fn roots(game_dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if !game_dir.as_os_str().is_empty() {
        roots.push(game_dir.to_owned());
        if let Some(parent) = game_dir.parent() {
            roots.push(parent.to_owned());
        }
    }
    if let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) {
        roots.push(home.join("Downloads"));
        roots.push(home.join("Desktop"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        roots.push(local.join("Programs"));
    }
    roots
}

/// Every launcher in `roots` and the folders right inside them, without
/// browser copies of a launcher that is there under its own name.
fn find_launchers(roots: &[PathBuf], skip: &Path) -> Vec<(PathBuf, Family)> {
    let mut found: BTreeMap<String, (PathBuf, Family, bool)> = BTreeMap::new();
    let mut look = |dir: &Path| {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some((family, copy)) = path.file_name().and_then(|n| n.to_str()).and_then(family) else { continue };
            if norm(dir) == norm(skip) {
                continue;
            }
            // One launcher per folder and family: the original over its copies.
            let key = format!("{}|{family:?}", norm(dir));
            match found.get(&key) {
                Some((_, _, false)) => {}
                Some((_, _, true)) if copy => {}
                _ => {
                    found.insert(key, (path, family, copy));
                }
            }
        }
    };
    for root in roots {
        look(root);
        if let Ok(entries) = std::fs::read_dir(root) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    look(&entry.path());
                }
            }
        }
    }
    found.into_values().map(|(path, family, _)| (path, family)).collect()
}

/// `paths.larpExe` and `paths.cacheDir` of a launcher configuration.
fn config_paths(file: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    let text = std::fs::read_to_string(file).ok()?;
    let value: serde_json::Value = serde_json::from_str(&text).ok()?;
    let paths = value.get("paths")?;
    let exe = PathBuf::from(paths.get("larpExe")?.as_str()?);
    let cache = paths.get("cacheDir").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).map(PathBuf::from);
    Some((exe, cache))
}

/// The VODKA-family configurations: the core's folder, the cache folder and
/// the app folder's name (`app.skuza.vodka`, `app.vglalala.vodka-rdna`, …).
fn app_configs() -> Vec<(String, PathBuf, String)> {
    let mut list = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA"] {
        let Some(root) = std::env::var_os(var).map(PathBuf::from) else { continue };
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let dir = entry.path();
            let Some((exe, cache)) = config_paths(&dir.join("launcher-config.json")) else { continue };
            let Some(core) = exe.parent() else { continue };
            let cache = cache.unwrap_or_else(|| dir.join("cache"));
            let app = entry.file_name().to_string_lossy().into_owned();
            list.push((norm(core), cache, app));
        }
    }
    list
}

fn folder_name(folder: &Path) -> String {
    folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A version such as `1.4.7` out of a folder name like `pinga-1.4.7`.
fn version_in(name: &str) -> Option<String> {
    let start = name.find(|c: char| c.is_ascii_digit())?;
    let version: String = name[start..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let version = version.trim_end_matches('.').to_owned();
    version.contains('.').then_some(version)
}

fn name_of(family: Family, folder: &Path, app: Option<&str>, file_version: Option<String>) -> String {
    let folder_text = folder_name(folder);
    match family {
        Family::Pinga => match version_in(&folder_text).or(file_version) {
            Some(version) => format!("Pinga {version}"),
            None => "Pinga".to_owned(),
        },
        Family::Vodka => {
            let rdna = app.is_some_and(|a| a.contains("rdna")) || folder_text.to_ascii_lowercase().contains("rdna");
            let base = if rdna { "VODKA-RDNA" } else { "VODKA" };
            match file_version {
                Some(version) => format!("{base} {version}"),
                None => base.to_owned(),
            }
        }
        Family::Bogdy => "Victory Bogdy".to_owned(),
    }
}

/// Bytes of the files under `dir`.
fn size_of(dir: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(t) if t.is_dir() => stack.push(entry.path()),
                Ok(t) if t.is_file() => total += entry.metadata().map(|m| m.len()).unwrap_or(0),
                _ => {}
            }
        }
    }
    total
}

/// Every other port, sorted by name. `own_cache` and `own_folder` are ZvkVI's.
pub(crate) fn discover(game_dir: &Path, own_folder: &Path, own_cache: &Path, sizes: bool) -> Vec<Port> {
    let apps = app_configs();
    let mut ports: Vec<Port> = find_launchers(&roots(game_dir), own_folder)
        .into_iter()
        .map(|(launcher, family)| {
            let folder = launcher.parent().map(Path::to_owned).unwrap_or_default();
            let mut app = None;
            let cache = match family {
                Family::Pinga => config_paths(&folder.join("launcher-config.json"))
                    .and_then(|(_, cache)| cache)
                    .or_else(|| Some(folder.join("cache"))),
                Family::Vodka => apps.iter().find(|(core, _, _)| *core == norm(&folder)).map(|(_, cache, name)| {
                    app = Some(name.clone());
                    cache.clone()
                }),
                Family::Bogdy => std::env::var_os("LOCALAPPDATA")
                    .map(|local| PathBuf::from(local).join("VIctoryBogdy").join("bogdy-cache")),
            };
            let cache = cache.filter(|c| c.is_dir() && norm(c) != norm(own_cache));
            let name = name_of(family, &folder, app.as_deref(), file_version(&launcher));
            Port {
                id: id_of(&launcher),
                name,
                launcher: launcher.to_string_lossy().into_owned(),
                folder: folder.to_string_lossy().into_owned(),
                icon: icon_data_url(&launcher),
                cache_bytes: match (&cache, sizes) {
                    (Some(c), true) => size_of(c),
                    _ => 0,
                },
                cache_dir: cache.map(|c| c.to_string_lossy().into_owned()),
                shared_with: Vec::new(),
            }
        })
        .collect();
    let names: Vec<(String, Option<String>)> =
        ports.iter().map(|p| (p.name.clone(), p.cache_dir.as_deref().map(|c| norm(Path::new(c))))).collect();
    for port in &mut ports {
        let Some(mine) = port.cache_dir.as_deref().map(|c| norm(Path::new(c))) else { continue };
        port.shared_with = names
            .iter()
            .filter(|(name, cache)| *name != port.name && cache.as_deref() == Some(mine.as_str()))
            .map(|(name, _)| name.clone())
            .collect();
    }
    ports.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
    ports
}

/// Whether emptying `cache` is safe: an existing folder, a few levels
/// deep, not a user or system folder, not holding a port or the game.
fn safe_cache(cache: &Path, guarded: &[&Path]) -> bool {
    if !cache.is_dir() || cache.components().count() < 4 {
        return false;
    }
    let c = norm(cache);
    let mut roots: Vec<String> = ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA", "WINDIR", "PROGRAMFILES"]
        .iter()
        .filter_map(|v| std::env::var_os(v))
        .map(|v| norm(Path::new(&v)))
        .collect();
    roots.extend(guarded.iter().map(|p| norm(p)));
    !roots.iter().any(|r| !r.is_empty() && (c == *r || r.starts_with(&format!("{c}\\"))))
}

/// Moves what `cache` holds to the Recycle Bin. Returns the bytes it held.
pub(crate) fn empty_cache(cache: &Path, guarded: &[&Path]) -> anyhow::Result<u64> {
    anyhow::ensure!(safe_cache(cache, guarded), "Esta pasta não parece um cache de shaders: {}", cache.display());
    let bytes = size_of(cache);
    let items: Vec<PathBuf> = std::fs::read_dir(cache)?.flatten().map(|e| e.path()).collect();
    if items.is_empty() {
        return Ok(0);
    }
    recycle(&items)?;
    Ok(bytes)
}

#[cfg(windows)]
fn recycle(items: &[PathBuf]) -> anyhow::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    let mut from: Vec<u16> = Vec::new();
    for item in items {
        from.extend(item.as_os_str().encode_wide());
        from.push(0);
    }
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: windows::core::PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    // SAFETY: a double-terminated list of paths that outlives the call.
    let code = unsafe { SHFileOperationW(&mut op) };
    anyhow::ensure!(code == 0 && !op.fAnyOperationsAborted.as_bool(),
        "O Windows não conseguiu mover o cache para a Lixeira (código {code}). Feche o jogo e o launcher desse port e tente de novo.");
    Ok(())
}

#[cfg(not(windows))]
fn recycle(items: &[PathBuf]) -> anyhow::Result<()> {
    for item in items {
        if item.is_dir() {
            std::fs::remove_dir_all(item)?;
        } else {
            std::fs::remove_file(item)?;
        }
    }
    Ok(())
}

/// `ProductVersion` of an executable, as `1.4.7` (a trailing `.0` left out).
#[cfg(windows)]
fn file_version(exe: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let wide: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let name = windows::core::PCWSTR(wide.as_ptr());
    // SAFETY: a terminated path; buffers of the size Windows asks for.
    unsafe {
        let size = GetFileVersionInfoSizeW(name, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(name, None, size, data.as_mut_ptr().cast()).ok()?;
        let mut info: *mut std::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let root: Vec<u16> = "\\".encode_utf16().chain([0]).collect();
        if !VerQueryValueW(data.as_ptr().cast(), windows::core::PCWSTR(root.as_ptr()), &mut info, &mut len).as_bool()
            || info.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let fixed = &*(info as *const VS_FIXEDFILEINFO);
        let parts = [
            fixed.dwProductVersionMS >> 16,
            fixed.dwProductVersionMS & 0xffff,
            fixed.dwProductVersionLS >> 16,
            fixed.dwProductVersionLS & 0xffff,
        ];
        if parts == [0; 4] {
            return None;
        }
        let shown = if parts[3] == 0 { &parts[..3] } else { &parts[..] };
        Some(shown.iter().map(u32::to_string).collect::<Vec<_>>().join("."))
    }
}

#[cfg(not(windows))]
fn file_version(_exe: &Path) -> Option<String> {
    None
}

fn base64(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

/// The executable's first icon group as an `.ico` file holding its largest
/// image, for an `<img>`. Read as data: nothing of the file runs.
#[cfg(windows)]
fn icon_data_url(exe: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{FreeLibrary, HMODULE};
    use windows::Win32::System::LibraryLoader::{
        EnumResourceNamesW, FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE, LoadLibraryExW,
        LoadResource, LockResource, SizeofResource,
    };
    use windows::Win32::UI::WindowsAndMessaging::{RT_GROUP_ICON, RT_ICON};
    use windows::core::{BOOL, PCWSTR};

    unsafe extern "system" fn first(_: HMODULE, _: PCWSTR, name: PCWSTR, out: isize) -> BOOL {
        // SAFETY: `out` is the `usize` below; `name` is an id (high word 0)
        // or a terminated string Windows keeps until the enumeration ends.
        unsafe {
            let slot = &mut *(out as *mut Option<Vec<u16>>);
            let raw = name.0 as usize;
            *slot = Some(if raw >> 16 == 0 {
                vec![0xFFFF, raw as u16]
            } else {
                let mut text = name.as_wide().to_vec();
                text.push(0);
                text
            });
        }
        BOOL(0)
    }

    fn resource(module: HMODULE, name: PCWSTR, kind: PCWSTR) -> Option<&'static [u8]> {
        // SAFETY: a module loaded as data; the bytes live until FreeLibrary.
        unsafe {
            let found = FindResourceW(Some(module), name, kind);
            if found.is_invalid() {
                return None;
            }
            let size = SizeofResource(Some(module), found) as usize;
            let loaded = LoadResource(Some(module), found).ok()?;
            let ptr = LockResource(loaded) as *const u8;
            (!ptr.is_null() && size > 0).then(|| std::slice::from_raw_parts(ptr, size))
        }
    }

    let wide: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: loaded as a data file and an image resource only (no code runs).
    let module = unsafe {
        LoadLibraryExW(PCWSTR(wide.as_ptr()), None, LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE).ok()?
    };
    let result = (|| {
        let mut group_name: Option<Vec<u16>> = None;
        // SAFETY: the callback writes `group_name`, which outlives the call.
        unsafe {
            let _ = EnumResourceNamesW(Some(module), RT_GROUP_ICON, Some(first), &mut group_name as *mut _ as isize);
        }
        let group_name = group_name?;
        let group_ptr = if group_name.first() == Some(&0xFFFF) {
            PCWSTR(group_name[1] as usize as *const u16)
        } else {
            PCWSTR(group_name.as_ptr())
        };
        let group = resource(module, group_ptr, RT_GROUP_ICON)?;
        let count = u16::from_le_bytes([*group.get(4)?, *group.get(5)?]) as usize;
        // GRPICONDIRENTRY: 14 bytes; the largest image wins (0 is 256 pixels).
        let mut best: Option<(u32, &[u8], u16)> = None;
        for i in 0..count {
            let e = group.get(6 + i * 14..6 + i * 14 + 14)?;
            let width = if e[0] == 0 { 256 } else { u32::from(e[0]) };
            let id = u16::from_le_bytes([e[12], e[13]]);
            if best.is_none_or(|(w, _, _)| width > w) {
                best = Some((width, e, id));
            }
        }
        let (_, entry, id) = best?;
        let image = resource(module, PCWSTR(id as usize as *const u16), RT_ICON)?;
        // ICONDIR + one ICONDIRENTRY (16 bytes) + the image.
        let mut ico = Vec::with_capacity(22 + image.len());
        ico.extend_from_slice(&[0, 0, 1, 0, 1, 0]);
        ico.extend_from_slice(&entry[..8]);
        ico.extend_from_slice(&(image.len() as u32).to_le_bytes());
        ico.extend_from_slice(&22u32.to_le_bytes());
        ico.extend_from_slice(image);
        Some(format!("data:image/x-icon;base64,{}", base64(&ico)))
    })();
    // SAFETY: the module loaded above.
    unsafe {
        let _ = FreeLibrary(module);
    }
    result
}

#[cfg(not(windows))]
fn icon_data_url(_exe: &Path) -> Option<String> {
    None
}

fn own_paths(state: &crate::Launcher) -> (PathBuf, PathBuf, PathBuf) {
    let config = crate::config::Config::load(&state.base).ok();
    let game_dir = config.as_ref().map(|c| c.paths.game_dir.clone()).unwrap_or_default();
    let own_cache = config
        .as_ref()
        .map(|c| c.paths.cache_dir.clone())
        .filter(|c| !c.as_os_str().is_empty())
        .unwrap_or_else(|| state.base.join("cache"));
    let own_folder = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_owned)).unwrap_or_default();
    (game_dir, own_folder, own_cache)
}

#[tauri::command]
pub(crate) async fn other_ports(state: tauri::State<'_, crate::Launcher>) -> crate::Reply<Vec<Port>> {
    let (game_dir, own_folder, own_cache) = own_paths(&state);
    tauri::async_runtime::spawn_blocking(move || discover(&game_dir, &own_folder, &own_cache, true))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub(crate) async fn empty_port_cache(state: tauri::State<'_, crate::Launcher>, id: String) -> crate::Reply<u64> {
    let (game_dir, own_folder, own_cache) = own_paths(&state);
    let base = state.base.clone();
    tauri::async_runtime::spawn_blocking(move || {
        crate::reply((|| {
            let ports = discover(&game_dir, &own_folder, &own_cache, false);
            let port = ports.iter().find(|p| p.id == id).ok_or_else(|| anyhow::anyhow!("Port não encontrado."))?;
            let cache = PathBuf::from(port.cache_dir.as_deref().ok_or_else(|| anyhow::anyhow!("Esse port não tem cache de shaders."))?);
            let folder = PathBuf::from(&port.folder);
            empty_cache(&cache, &[&game_dir, &own_folder, &own_cache, &base, &folder])
        })())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub(crate) fn open_port_launcher(state: tauri::State<'_, crate::Launcher>, id: String) -> crate::Reply<()> {
    let (game_dir, own_folder, own_cache) = own_paths(&state);
    crate::reply((|| {
        let ports = discover(&game_dir, &own_folder, &own_cache, false);
        let port = ports.iter().find(|p| p.id == id).ok_or_else(|| anyhow::anyhow!("Port não encontrado."))?;
        std::process::Command::new(&port.launcher).current_dir(&port.folder).spawn()?;
        Ok(())
    })())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launcher_names_and_their_browser_copies() {
        assert_eq!(family("Pinga.exe"), Some((Family::Pinga, false)));
        assert_eq!(family("vodka-launcher.exe"), Some((Family::Vodka, false)));
        assert_eq!(family("VIctory-Bogdy-Launcher (1).exe"), Some((Family::Bogdy, true)));
        assert_eq!(family("vodka.exe"), None);
        assert_eq!(family("ZvkVI.exe"), None);
    }

    #[test]
    fn names_carry_the_version() {
        assert_eq!(version_in("pinga-1.4.7").as_deref(), Some("1.4.7"));
        assert_eq!(version_in("vodka-win64"), None);
        assert_eq!(name_of(Family::Pinga, Path::new(r"E:\jogos\GTA6\pinga-1.4.6"), None, None), "Pinga 1.4.6");
        assert_eq!(
            name_of(Family::Vodka, Path::new(r"C:\Downloads\vodka-rdna-win64"), Some("app.vglalala.vodka-rdna"), None),
            "VODKA-RDNA"
        );
        assert_eq!(name_of(Family::Vodka, Path::new(r"C:\Downloads\vodka-win64"), None, Some("0.8.1".into())), "VODKA 0.8.1");
    }

    #[test]
    fn found_in_folders_one_level_deep_without_copies_or_zvkvi() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for (dir, file) in [("pinga-1.4.7", "Pinga.exe"), ("vodka-win64", "vodka-launcher.exe"), ("ZvkVI", "Pinga.exe"), ("", "VIctory-Bogdy-Launcher.exe"), ("", "VIctory-Bogdy-Launcher (1).exe")] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join(file), b"MZ").unwrap();
        }
        let mut found: Vec<String> = find_launchers(&[root.to_owned()], &root.join("ZvkVI"))
            .into_iter()
            .map(|(path, _)| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        found.sort();
        assert_eq!(found, ["Pinga.exe", "VIctory-Bogdy-Launcher.exe", "vodka-launcher.exe"]);
    }

    /// Run by hand on a PC with ports: `cargo test ports::tests::this_pc -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn this_pc() {
        let ports = discover(Path::new(r"E:\jogos\GTA6"), Path::new(r"E:\jogos\GTA6\ZvkVI"), Path::new("none"), true);
        for p in &ports {
            println!("{} | {} | cache={:?} {} MB | shared={:?} | icon={}", p.name, p.launcher, p.cache_dir,
                p.cache_bytes >> 20, p.shared_with, p.icon.as_ref().map_or(0, |i| i.len()));
        }
        assert!(!ports.is_empty());
    }

    #[test]
    fn only_a_cache_folder_is_emptied() {
        let temp = tempfile::tempdir().unwrap();
        let cache = temp.path().join("a").join("b").join("cache");
        std::fs::create_dir_all(cache.join("shaders")).unwrap();
        assert!(safe_cache(&cache, &[]));
        // Not a folder that holds the game or a port.
        assert!(!safe_cache(temp.path(), &[&temp.path().join("a").join("game")]));
        assert!(!safe_cache(&cache, &[&cache.join("shaders")]));
        assert!(!safe_cache(&temp.path().join("missing"), &[]));
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
    }
}
