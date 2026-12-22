use super::*;
/// Summary of files inside `shader-replace/` compared against VODKA's own shipped list.
#[derive(Debug, Default)]
pub struct ShaderPackAudit {
    pub vodka_files: usize,
    /// Shader files and pack markers that are not VODKA's.
    pub foreign_files: Vec<PathBuf>,
    pub foreign_dxil: usize,
    /// Another fork's pack marker (`.shader-pack-version`) is in the folder.
    pub has_foreign_marker: bool,
    pub is_source_tree: bool,
    /// Expected files (shader-pack-manifest.json's, else scripts/shader-pack.sha256's) not in the folder.
    pub missing_files: Vec<String>,
    /// How many files that expected list has.
    pub expected_files: usize,
    /// The expected list came from the synced pack's manifest, not the built-in list.
    pub expected_from_manifest: bool,
}

/// Resolves the active `shader-replace` directory the same way `process.rs` does.
pub fn resolve_shader_replace_dir(config: &Config, root: &Path) -> Option<PathBuf> {
    if !config.paths.shader_replace.as_os_str().is_empty() {
        return config
            .paths
            .shader_replace
            .is_dir()
            .then(|| config.paths.shader_replace.clone());
    }
    crate::platform::shader_dir(root)
}

/// Common filename grammar. Only the updater accepts future sidecar types.
pub(crate) fn shader_extension(name: &str) -> Option<&str> {
    let mut parts = name.split('.');
    let hash = parts.next()?;
    if hash.len() != 16
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        || !matches!(parts.next()?, "compute" | "pixel" | "vertex" | "mesh")
    {
        return None;
    }
    let ext = parts.next()?;
    parts.next().is_none().then_some(ext)
}

/// Match the shader filenames packaged by scripts/build-release.ps1.
pub(crate) fn release_shader_name(name: &str) -> bool {
    matches!(
        shader_extension(name),
        Some("dxil" | "views" | "interface" | "cbvs" | "srvs" | "tsrvs" | "tuavs")
    )
}

/// Audits `dir` for foreign shader-pack files (other forks' packs mixed into
/// VODKA's `shader-replace/`) and for files of VODKA's pack that are missing.
pub fn audit_shader_replace(dir: &Path) -> ShaderPackAudit {
    let mut audit = ShaderPackAudit::default();
    let Ok(entries) = fs::read_dir(dir) else {
        return audit;
    };
    let files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    // Dev checkouts pointing directly at `shaders/replace` contain `.hlsl` sources.
    if files.iter().any(|p| {
        p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("hlsl"))
    }) {
        audit.is_source_tree = true;
        audit.vodka_files = files.len();
        return audit;
    }
    // When the launcher synced shaders from VODKA's release
    // (`shader-pack-manifest.json` beside `shader-replace/`), that manifest's
    // files are the official set, so a newer pack is never called foreign.
    let manifest_known: Option<std::collections::HashSet<String>> = dir
        .parent()
        .and_then(crate::runtimes::read_shader_manifest)
        .map(|m| {
            m.files
                .keys()
                .map(|name| name.to_ascii_lowercase())
                .collect()
        });
    let mut present = std::collections::HashSet::new();
    for path in files {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        present.insert(lower.clone());
        let known = match &manifest_known {
            Some(set) => set.contains(&lower),
            None => SHIPPED_SHADERS.binary_search(&lower.as_str()).is_ok(),
        };
        if known {
            audit.vodka_files += 1;
        } else if lower == ".shader-pack-version" || release_shader_name(&lower) {
            if lower == ".shader-pack-version" {
                audit.has_foreign_marker = true;
            }
            if lower.ends_with(".dxil") {
                audit.foreign_dxil += 1;
            }
            audit.foreign_files.push(path);
        }
    }
    audit.foreign_files.sort();
    // An incomplete pack (an interrupted copy or extract, files removed by an
    // antivirus) loads what is there and leaves the rest of the RT passes
    // without their replacements: broken reflections and mirrors (#158, #170).
    audit.missing_files = match &manifest_known {
        Some(set) => set
            .iter()
            .filter(|n| !present.contains(*n))
            .cloned()
            .collect(),
        None => SHIPPED_SHADERS
            .iter()
            .filter(|n| !present.contains(**n))
            .map(|n| (*n).to_owned())
            .collect(),
    };
    audit.missing_files.sort();
    audit.expected_files = manifest_known
        .as_ref()
        .map_or(SHIPPED_SHADERS.len(), |set| set.len());
    audit.expected_from_manifest = manifest_known.is_some();
    audit
}

pub(crate) fn check_shader_replace(config: &Config, root: &Path) -> Check {
    let title = "Shader replacements";
    let Some(dir) = resolve_shader_replace_dir(config, root) else {
        return Check::new(
            "shaders",
            title,
            Status::Bad,
            "VODKA's replacement shaders are not installed. Install them under System → Runtimes (they download from VODKA's own release).",
        );
    };
    let audit = audit_shader_replace(&dir);
    if !audit.foreign_files.is_empty() {
        let n = audit.foreign_files.len();
        let detail = if audit.has_foreign_marker {
            format!(
                "Found {n} foreign file(s) in shader-replace (another fork's shader pack, detected via .shader-pack-version). Foreign shader packs use a different layout and cause missing pipelines / a black 3D world."
            )
        } else if audit.foreign_dxil > 0 {
            format!(
                "Found {n} unrecognized file(s) in shader-replace ({} foreign .dxil). Mixing shader packs from other forks causes missing pipelines and a black 3D world.",
                audit.foreign_dxil
            )
        } else {
            format!(
                "Found {n} unrecognized extra file(s) in shader-replace. Clean them so only VODKA's shipped shaders remain."
            )
        };
        let status = if audit.has_foreign_marker || audit.foreign_dxil > 0 {
            Status::Bad
        } else {
            Status::Warn
        };
        return Check::new("shaders", title, status, detail).fix(
            "Remove foreign shaders",
            false,
            false,
        );
    }
    if audit.vodka_files == 0 && !audit.is_source_tree {
        return Check::new(
            "shaders",
            title,
            Status::Bad,
            "The shader-replace folder has no VODKA shader files. Install VODKA's replacement shaders under System → Runtimes.",
        );
    }
    if !audit.missing_files.is_empty() && !audit.is_source_tree {
        let missing = &audit.missing_files;
        let dxil = missing.iter().filter(|n| n.ends_with(".dxil")).count();
        let shown = missing
            .iter()
            .take(3)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let more = if missing.len() > 3 { ", …" } else { "" };
        // Without the synced pack's manifest the built-in list may name another
        // pack version's files, so only warn then.
        let status = if audit.expected_from_manifest {
            Status::Bad
        } else {
            Status::Warn
        };
        return Check::new(
            "shaders",
            title,
            status,
            format!(
                "Incomplete: {} of {} VODKA shader files are missing in {} ({dxil} .dxil; {shown}{more}). Ray-traced reflections and mirrors break without them. Reinstall VODKA's replacement shaders under System → Runtimes.",
                missing.len(),
                audit.expected_files,
                dir.display(),
            ),
        );
    }
    Check::new(
        "shaders",
        title,
        Status::Ok,
        format!(
            "Clean ({} VODKA shader files, no foreign shader packs).",
            audit.vodka_files
        ),
    )
}

pub(crate) fn clean_shaders(config: &Config, root: &Path) -> Result<String> {
    let dir = resolve_shader_replace_dir(config, root)
        .context("Could not find the shader-replace folder to clean.")?;
    let audit = audit_shader_replace(&dir);
    let mut removed = 0usize;
    for file in &audit.foreign_files {
        fs::remove_file(file)
            .with_context(|| format!("Removing foreign shader file {}", file.display()))?;
        removed += 1;
    }
    if removed == 0 {
        Ok("shader-replace is already clean.".into())
    } else {
        Ok(format!(
            "Removed {removed} foreign file(s) from shader-replace. Run Prepare Shaders once if needed."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shader_replace_audit_flags_and_removes_foreign_packs() {
        assert!(
            !SHIPPED_SHADERS.is_empty(),
            "build.rs should populate SHIPPED_SHADERS"
        );
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("shader-replace");
        fs::create_dir_all(&dir).unwrap();
        let shipped = SHIPPED_SHADERS[0];
        for name in SHIPPED_SHADERS {
            fs::write(dir.join(name), b"vodka").unwrap();
        }
        let unrelated = [
            "ZvkVI-Motor.exe",
            "readme.txt",
            "custom.dxil",
            "a53a7977fe762268.compute.dxil.bak",
        ];
        for other in unrelated {
            fs::write(dir.join(other), b"keep").unwrap();
        }

        let mut cfg = Config::default();
        cfg.paths.shader_replace = dir.clone();
        let clean = check_shader_replace(&cfg, temp.path());
        assert_eq!(clean.status, Status::Ok);
        assert!(clean.fix.is_none());

        fs::write(dir.join(".shader-pack-version"), b"1").unwrap();
        fs::write(dir.join("a53a7977fe762268.compute.dxil"), b"foreign").unwrap();
        let dirty = check_shader_replace(&cfg, temp.path());
        assert_eq!(dirty.status, Status::Bad);
        assert_eq!(dirty.fix, Some("Remove foreign shaders"));
        assert!(dirty.detail.contains("another fork"), "{}", dirty.detail);

        let msg = clean_shaders(&cfg, temp.path()).unwrap();
        assert!(msg.contains("Removed 2"), "{msg}");
        assert!(
            dir.join(shipped).is_file(),
            "VODKA's shipped file must remain"
        );
        assert!(!dir.join(".shader-pack-version").exists());
        assert!(!dir.join("a53a7977fe762268.compute.dxil").exists());
        for other in unrelated {
            assert!(dir.join(other).is_file(), "{other} must remain");
        }
        assert_eq!(check_shader_replace(&cfg, temp.path()).status, Status::Ok);
    }

    #[test]
    fn shader_replace_audit_flags_an_incomplete_pack() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("shader-replace");
        fs::create_dir_all(&dir).unwrap();
        let gone = SHIPPED_SHADERS
            .iter()
            .copied()
            .find(|n| n.ends_with(".dxil"))
            .unwrap();
        for name in SHIPPED_SHADERS.iter().filter(|n| **n != gone) {
            fs::write(dir.join(name), b"vodka").unwrap();
        }
        let mut cfg = Config::default();
        cfg.paths.shader_replace = dir.clone();

        let audit = audit_shader_replace(&dir);
        assert_eq!(audit.missing_files, vec![gone.to_owned()]);
        assert_eq!(audit.expected_files, SHIPPED_SHADERS.len());
        let incomplete = check_shader_replace(&cfg, temp.path());
        // No manifest beside the folder: the built-in list only warns.
        assert_eq!(incomplete.status, Status::Warn);
        assert!(
            incomplete.detail.contains("Incomplete: 1 of"),
            "{}",
            incomplete.detail
        );
        assert!(incomplete.detail.contains(gone), "{}", incomplete.detail);
        assert!(
            incomplete.detail.contains(&dir.display().to_string()),
            "{}",
            incomplete.detail
        );
        assert!(incomplete.fix.is_none());

        fs::write(dir.join(gone.to_ascii_uppercase()), b"vodka").unwrap();
        assert_eq!(check_shader_replace(&cfg, temp.path()).status, Status::Ok);
    }

    #[test]
    fn shader_replace_audit_uses_the_synced_manifest_for_an_incomplete_pack() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("shader-replace");
        fs::create_dir_all(&dir).unwrap();
        let manifest = crate::runtimes::ShaderManifest {
            tag: "v-test".into(),
            archive_sha256: "00".into(),
            files: ["Alpha.dxil", "beta.dxil", "gamma.dxil"]
                .into_iter()
                .map(|n| (n.to_owned(), "00".to_owned()))
                .collect(),
        };
        fs::write(
            temp.path().join(crate::runtimes::SHADER_MANIFEST_NAME),
            serde_json::to_string(&manifest).unwrap(),
        )
        .unwrap();
        // Case differs from the manifest on purpose; gamma.dxil is missing.
        fs::write(dir.join("ALPHA.DXIL"), b"vodka").unwrap();
        fs::write(dir.join("beta.dxil"), b"vodka").unwrap();
        let mut cfg = Config::default();
        cfg.paths.shader_replace = dir.clone();

        let audit = audit_shader_replace(&dir);
        assert!(audit.expected_from_manifest);
        assert!(audit.foreign_files.is_empty(), "{:?}", audit.foreign_files);
        assert_eq!(audit.missing_files, vec!["gamma.dxil".to_owned()]);
        assert_eq!(audit.expected_files, 3);
        let incomplete = check_shader_replace(&cfg, temp.path());
        // The synced pack's own list is authoritative: an incomplete pack is Bad.
        assert_eq!(incomplete.status, Status::Bad);
        assert!(
            incomplete.detail.contains("Incomplete: 1 of 3"),
            "{}",
            incomplete.detail
        );

        fs::write(dir.join("gamma.dxil"), b"vodka").unwrap();
        assert_eq!(check_shader_replace(&cfg, temp.path()).status, Status::Ok);
    }
}
