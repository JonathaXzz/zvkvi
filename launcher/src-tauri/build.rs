use std::{env, fs, path::PathBuf};

/// The replacement shaders are not in this repository: the launcher downloads
/// VODKA v0.5.5's compiled ones from VODKA's own release and checks each file
/// against scripts/shader-pack.sha256 (`<sha256>  <name>` lines). From that
/// list: the names PC Setup expects in shader-replace/, and the runtime
/// package's members.
fn emit_shipped_shaders() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let list = manifest_dir.join("../../scripts/shader-pack.sha256");
    println!("cargo:rerun-if-changed={}", list.display());
    let text = fs::read_to_string(&list).unwrap_or_else(|e| panic!("{}: {e}", list.display()));
    let mut pack: Vec<(String, String)> = Vec::new();
    for line in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (sha, name) = line
            .split_once(char::is_whitespace)
            .expect("a <sha256>  <name> line");
        let (sha, name) = (sha.trim(), name.trim().trim_start_matches('*'));
        assert!(
            sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "bad SHA-256 for {name}"
        );
        assert!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'),
            "bad shader file name {name:?}"
        );
        pack.push((sha.to_ascii_lowercase(), name.to_ascii_lowercase()));
    }
    pack.sort_by(|a, b| a.1.cmp(&b.1));
    pack.dedup_by(|a, b| a.1 == b.1);
    assert!(!pack.is_empty(), "{} lists no shaders", list.display());

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let mut names = String::from("pub(crate) const SHIPPED_SHADERS: &[&str] = &[\n");
    let mut members = String::from("&[\n");
    for (sha, name) in &pack {
        names.push_str(&format!("    {name:?},\n"));
        members.push_str(&format!(
            "    Member::new({name:?}, {:?}, {sha:?}),\n",
            format!("shader-replace/{name}")
        ));
    }
    names.push_str("];\n");
    members.push_str("]\n");
    fs::write(out_dir.join("shipped_shaders.rs"), names).unwrap();
    fs::write(out_dir.join("shader_pack.rs"), members).unwrap();
}

/// Loads every static import from System32 (`LOAD_LIBRARY_SEARCH_SYSTEM32`),
/// never from the launcher's folder, where game mods may have left their own
/// `winmm.dll` or `dxgi.dll`. Windows applies it before `main`, which limits
/// later loads itself (see src/platform/windows/dll_search.rs).
fn limit_imports_to_system32() {
    let target = |key: &str| env::var(key).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") == "windows" && target("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bin=larp-launcher=/DEPENDENTLOADFLAG:0x800");
    }
}

fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    // Release identity checked by scripts/build-release.ps1 (see apps/larp/build.rs).
    println!("cargo:rerun-if-env-changed=VODKA_BUILD_ID");
    let id = env::var("VODKA_BUILD_ID").ok().filter(|v| !v.is_empty());
    println!(
        "cargo:rustc-env=VODKA_BUILD_ID={}",
        id.as_deref().unwrap_or("dev")
    );
    println!("cargo:rerun-if-env-changed=VODKA_SOURCE_COMMIT");
    let commit = env::var("VODKA_SOURCE_COMMIT").unwrap_or_else(|_| "dev".into());
    println!("cargo:rustc-env=VODKA_SOURCE_COMMIT={commit}");
    emit_shipped_shaders();
    limit_imports_to_system32();
    tauri_build::build();
}
