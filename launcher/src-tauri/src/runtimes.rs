use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tempfile::NamedTempFile;
use zip::ZipArchive;

const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
const MAX_MEMBER: u64 = 192 * 1024 * 1024;
const NR_DLL: &str = "nvngx_dlssnr.dll";
// Only the pinned NR archive and its two known DLLs need higher limits.
const NR_ARCHIVE_SIZE: u64 = 745_405_590;
const NR_MAX_MEMBER: u64 = 276_162_560;

/// ZvkVI: the release whose replacement shaders go with this port's translator, and the only one taken. Those of
/// v0.9.0 and later write and read the light tiles' lists in another form (nine bits of a tile's column, for
/// screens over 4096 pixels wide, VODKA #3916), together with that version's own translation of the other programs
/// of those lists. Beside ours they would light the wrong tiles. Raise it only with the translator.
const SHADER_PACK_TAG: &str = "v0.8.1";
const OG_VODKA_GITHUB_API: &str =
    "https://api.github.com/repos/skuza-oss/vodka/releases/tags/v0.8.1";
const OG_VODKA_PINNED_PAGE: &str = "https://github.com/skuza-oss/vodka/releases/tag/v0.8.1";
const OG_VODKA_TAG_PAGE: &str = "https://github.com/skuza-oss/vodka/releases/tag/";
const OG_VODKA_DOWNLOADS: &str = "https://github.com/skuza-oss/vodka/releases/download";
const OG_VODKA_ZIP_ASSET: &str = "vodka-win64.zip";
const OG_VODKA_SUMS_ASSET: &str = "SHA256SUMS.txt";
pub const SHADER_MANIFEST_NAME: &str = "shader-pack-manifest.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShaderManifest {
    pub tag: String,
    pub archive_sha256: String,
    pub files: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShaderSyncOutcome {
    UpToDate {
        tag: String,
        count: usize,
    },
    Updated {
        previous_tag: Option<String>,
        tag: String,
        count: usize,
        removed: usize,
    },
}

#[derive(Deserialize)]
struct OgRelease {
    tag_name: String,
    #[serde(default)]
    assets: Vec<OgAsset>,
}

#[derive(Deserialize)]
struct OgAsset {
    name: String,
    browser_download_url: String,
}

struct Member {
    name: &'static str,
    in_archive: &'static str,
    sha256: &'static str,
}

impl Member {
    fn size_limit(&self) -> u64 {
        if self.name == NR_DLL {
            NR_MAX_MEMBER
        } else {
            MAX_MEMBER
        }
    }

    const fn new(name: &'static str, in_archive: &'static str, sha256: &'static str) -> Self {
        Self {
            name,
            in_archive,
            sha256,
        }
    }
}

enum Source {
    Archive {
        url: &'static str,
        pin: Option<&'static str>,
    },
    Files {
        base: &'static str,
    },
    /// The replacement shaders of upstream VODKA's release [`SHADER_PACK_TAG`] (`sync_shader_pack`).
    LatestOgVodkaShaders,
    /// `vodka-nr-win64.zip` of this fork's release (`install_nr`).
    RdnaNr,
}

struct Package {
    id: &'static str,
    title: &'static str,
    detail: &'static str,
    folder: &'static str,
    source: Source,
    members: &'static [Member],
}

impl Package {
    fn is_nr(&self) -> bool {
        matches!(self.id, "dlss-nr" | "dlss-nr-compat")
    }

    fn download_limit(&self) -> u64 {
        if self.is_nr() {
            NR_ARCHIVE_SIZE
        } else {
            MAX_DOWNLOAD
        }
    }
}

const PACKAGES: &[Package] = &[
    Package {
        id: "nr",
        title: "VODKA-RDNA neural rendering",
        detail: "AMD neural rendering library (vodka_nr.dll in the nr folder) from VODKA-RDNA's release, with the model extractor. The model comes from your own nvngx_dlssnr.dll.",
        folder: "nr",
        source: Source::RdnaNr,
        members: &[],
    },
    Package {
        id: "shaders",
        title: "VODKA replacement shaders (v0.8.1)",
        detail: "The replacement shaders that go with this version's translator: OG VODKA v0.8.1's. Downloaded only when a file is missing or changed.",
        folder: "shader-replace",
        source: Source::LatestOgVodkaShaders,
        members: include!(concat!(env!("OUT_DIR"), "/shader_pack.rs")),
    },
    Package {
        id: "agility",
        title: "Direct3D 12 Agility SDK 1.620.2",
        detail: "Microsoft’s Direct3D 12 runtime.",
        folder: "D3D12",
        source: Source::Archive {
            url: "https://api.nuget.org/v3-flatcontainer/microsoft.direct3d.d3d12/1.620.2/microsoft.direct3d.d3d12.1.620.2.nupkg",
            pin: None,
        },
        members: &[
            Member::new(
                "D3D12Core.dll",
                "build/native/bin/x64/D3D12Core.dll",
                "70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0",
            ),
            Member::new(
                "LICENSE.txt",
                "LICENSE.txt",
                "c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af",
            ),
        ],
    },
    Package {
        id: "sdl",
        title: "SDL3 3.4.20",
        detail: "Window and controller support.",
        folder: "",
        source: Source::Archive {
            url: "https://github.com/libsdl-org/SDL/releases/download/release-3.4.20/SDL3-3.4.20-win32-x64.zip",
            pin: None,
        },
        members: &[
            Member::new(
                "SDL3.dll",
                "SDL3.dll",
                "66844F10251CC1C10619ED5D8E4E3224F564900EE6D69BA87D63DE782ADDAE40",
            ),
            Member::new(
                "sdl3-license.txt",
                "LICENSE.txt",
                "1c040b8271b37e5076359f8fd54240e371114112924d2df81ef87c7d6a1dfdfd",
            ),
        ],
    },
    Package {
        id: "dlss",
        title: "NVIDIA DLSS 310.9.16",
        detail: "DLSS upscaling for GeForce RTX.",
        folder: "dlss",
        source: Source::Files {
            base: "https://github.com/NVIDIA/DLSS/raw/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel",
        },
        members: &[Member::new(
            "nvngx_dlss.dll",
            "",
            "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
        )],
    },
    Package {
        id: "dlss-rr",
        title: "NVIDIA DLSS Ray Reconstruction 310.9.16",
        detail: "Reduces noise in reflections and lighting on RTX cards.",
        folder: "dlss",
        source: Source::Files {
            base: "https://github.com/NVIDIA/DLSS/raw/9981c6350dc58c0ce21f024fd65e31e851c31689/lib/Windows_x86_64/rel",
        },
        members: &[Member::new(
            "nvngx_dlssd.dll",
            "",
            "b49435ae346f227feafe7bbe937d88277ea0ee7323975ec06488f377fdb46cee",
        )],
    },
    Package {
        id: "dlss-latewarp",
        title: "NVIDIA Reflex 2 Frame Warp 310.7",
        detail: "Reduces camera input latency on RTX cards (optional).",
        folder: "dlss",
        source: Source::Files {
            base: "https://github.com/skuza-oss/vodka-runtimes/releases/download/latewarp-310.7",
        },
        members: &[Member::new(
            "nvngx_latewarp.dll",
            "",
            "4cd075c1602458f731480db39c8c84965fb15c36e77c5ecc3304a6c199a893d2",
        )],
    },
    Package {
        id: "dlss-int8",
        title: "DLSS INT8 Accelerator 0.4.3-bugfix2",
        detail: "Speeds up DLSS on RTX 20 and 30 series cards.",
        folder: "dlss-int8",
        source: Source::Archive {
            url: "https://github.com/sdli1995/dlssg_for_sm86/releases/download/0.4.3-bugfix2/dlssg-release-0.4.3-bugfix2-x64.zip",
            pin: Some("032735c063d372d52961ca4583d449fa2f800be74d5d6373da3ee9b574bc0860"),
        },
        members: &[
            // Use a private name so Windows only loads the DLL when VODKA requests it.
            Member::new(
                "dlssg_sm86.dll",
                "version.dll",
                "898190fe1521027cd6b3a2a881a2558a993be7dbf9c94ec90c6128e36f634a56",
            ),
            Member::new(
                "dlssg_sm86/backend/sm86_backend.dll",
                "dlssg_sm86/backend/sm86_backend.dll",
                "2e73ff16db16cf75bd9aecfdbe918520c112db4595572602bab0be311e472fdb",
            ),
            Member::new(
                "dlssg_sm86/kernels/fg_kernels.dll",
                "dlssg_sm86/kernels/fg_kernels.dll",
                "1b98a185873edefbfac0fbc2874b1da85289b84c963d340f87c7cc5e7eaff7b3",
            ),
            Member::new(
                "dlssg_sm86/runtime/nvngx_dlssg.dll",
                "dlssg_sm86/runtime/nvngx_dlssg.dll",
                "cadee1aa6db3907babdc3285da2aebc4553d92b89c38ba3eae8abd8bba1bea72",
            ),
            Member::new(
                "dlssg_sm86/sr/nvngx_dlss.dll",
                "dlssg_sm86/sr/nvngx_dlss.dll",
                "858ccff96360c3098db9264cd6f13d04a027e09b6ce7ad5bbc297570e824b4f2",
            ),
            Member::new(
                "dlssg_sm86/sr/sr_kernels.dll",
                "dlssg_sm86/sr/sr_kernels.dll",
                "da77fb2ee39137145545511b68a179c85942b32615ddc615dcc4807a9c48801c",
            ),
            Member::new(
                "dlssg_sm86/rr/nvngx_dlssd.dll",
                "dlssg_sm86/rr/nvngx_dlssd.dll",
                "8be37e0da7a04852a84e45315f7d231ca59a3c3c71f6b4ea9680e883966b3cbf",
            ),
            Member::new(
                "dlssg_sm86/rr/rr_kernels.dll",
                "dlssg_sm86/rr/rr_kernels.dll",
                "66450c1e516c8341323adb95eb4b872b8165ee6bec0edc0c7919368c94d4cc7a",
            ),
            Member::new(
                "THIRD_PARTY_NOTICES.txt",
                "THIRD_PARTY_NOTICES.txt",
                "4963071aad4988b4b2323a35eb36ae0fbb23faba3d50be03cf0d85313f5206b9",
            ),
        ],
    },
    Package {
        id: "fsr",
        title: "AMD FidelityFX 2.4.0",
        detail: "FSR upscaling and 2× frame generation.",
        folder: "fsr",
        source: Source::Files {
            base: "https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/raw/7539ae8b6568ad29ed78a753404351daf3b5cca7/Kits/FidelityFX/signedbin",
        },
        members: &[
            Member::new(
                "amd_fidelityfx_loader_dx12.dll",
                "",
                "e2191d3c0828be45eb8affd4e3ec0378f2293adc345b772a7170edcf3b021ecb",
            ),
            Member::new(
                "amd_fidelityfx_upscaler_dx12.dll",
                "",
                "aad4fccccb29084a655f9a4f9f613bd22c8c03fb4a0f8840148cc6543b4ccace",
            ),
            Member::new(
                "amd_fidelityfx_framegeneration_dx12.dll",
                "",
                "e6843252f58b0341a0d80f6a20bc0d840643ee95bc48c22cac08745344577bb6",
            ),
        ],
    },
    Package {
        id: "xess",
        title: "Intel XeSS 3.0.2",
        detail: "XeSS upscaling and frame generation (2×–4×; 3×/4× on NVIDIA and AMD by an in-memory unlock of this version).",
        folder: "xess",
        source: Source::Archive {
            url: "https://github.com/intel/xess/releases/download/v3.0.2/XeSS_SDK_3.0.2.zip",
            pin: Some("88b8a373f30e33f3558a77a93e634f11b8132fc3047ea1a8edeead32b8471990"),
        },
        members: &[
            Member::new(
                "libxess.dll",
                "bin/libxess.dll",
                "251659dd84a3e84de67c886a4186e01f3eca49b00641906fe38bb6b807e5d5b7",
            ),
            Member::new(
                "libxess_fg.dll",
                "bin/libxess_fg.dll",
                "ec5e0c65e075570c6ede72618bb666d0be0c2e10b2ea9762c0fe8cb8e375ab27",
            ),
            Member::new(
                "libxell.dll",
                "bin/libxell.dll",
                "d2030dcd694fda8f2ec7e044b13e6db8f0b56d4ba9113a5efad334e3f3ded8c7",
            ),
            Member::new(
                "LICENSE.txt",
                "LICENSE.txt",
                "784be42c39a4a4d03cf85d88e15e59d75828fca773ce45b8dbfffbd7eaf208df",
            ),
        ],
    },
    Package {
        id: "streamline",
        title: "NVIDIA Streamline 2.14.16",
        detail: "DLSS frame generation and NVIDIA Reflex.",
        folder: "streamline",
        source: Source::Archive {
            url: "https://github.com/NVIDIA-RTX/Streamline/releases/download/v2.14.16/streamline-sdk-v2.14.16.zip",
            pin: Some("32041e51db0cab709a271b72a352281b690c2abbd669a827809401a5dd23956b"),
        },
        // Member pins come from the archive verified against the release pin above.
        members: &[
            Member::new(
                "sl.interposer.dll",
                "bin/x64/sl.interposer.dll",
                "b1d7395aebd7b9722841d64dcf7433680020b6a8e421f851c16d5ba0c2182edf",
            ),
            Member::new(
                "sl.common.dll",
                "bin/x64/sl.common.dll",
                "38eea3b4209afc455636ea372b5933d65fcc13becec6c84d101dcfc4d8648f75",
            ),
            Member::new(
                "sl.dlss_g.dll",
                "bin/x64/sl.dlss_g.dll",
                "3ed9538df724993bea8a050195a6a78b9c8c8a566d5b05ade477aab3c390e90f",
            ),
            Member::new(
                "sl.reflex.dll",
                "bin/x64/sl.reflex.dll",
                "443577e869352436ff7ec8f4d9c90418d3e95368436ce219261e0f4f07a38122",
            ),
            Member::new(
                "sl.pcl.dll",
                "bin/x64/sl.pcl.dll",
                "5698c38e722318681f215c9fe68e45b9bedd51378acc699d8eee26e961e57770",
            ),
            Member::new(
                "nvngx_dlssg.dll",
                "bin/x64/nvngx_dlssg.dll",
                "8d59d49b36410dd6b62fef2503a5871d347415bd85d943fa0848563a95dd50c7",
            ),
        ],
    },
    Package {
        id: "mfg",
        title: "Universal MFG-Unlocker 1.7.3",
        detail: "Enables DLSS frame generation on RTX 20, 30 and 40 series cards.",
        folder: "mfg",
        source: Source::Archive {
            url: "https://github.com/dashdogy/MFG-Unlocker/releases/download/v1.7.3/MFGUnlocker-v1.7.3.zip",
            pin: Some("004a22747fd00aa0ea906b5d9a6f2f7ef35578631b7f3849da73cba811cd1222"),
        },
        members: &[Member::new(
            "MFGUnlocker.dll",
            "MFGUnlocker.dll",
            "ae31d1d40ad47c017e7a61c94b40ee828475ebc544bf4a84711c70b7fa46db7c",
        )],
    },
];

#[derive(Clone, Copy, PartialEq, Serialize)]
enum State {
    Verified,
    Installed,
    Missing,
}

impl State {
    fn needs_explicit_install(self) -> bool {
        self != State::Verified
    }

    fn needs_bulk_install(self) -> bool {
        self == State::Missing
    }
}

#[derive(Serialize)]
pub struct Status {
    id: &'static str,
    title: String,
    detail: &'static str,
    folder: &'static str,
    status: State,
    missing: Vec<String>,
    mismatched: Vec<String>,
}

impl Status {
    fn needs_file(&self, member: &Member, automatic: bool) -> bool {
        self.missing.iter().any(|name| name == member.name)
            || (!automatic && self.mismatched.iter().any(|name| name == member.name))
    }

    pub(crate) fn verification(&self) -> String {
        let state = match self.status {
            State::Verified => "verified",
            State::Missing => "missing",
            State::Installed => "unverified",
        };
        let mut summary = format!("{}: {state}", self.id);
        if !self.missing.is_empty() {
            summary.push_str(&format!(" (missing: {})", self.missing.join(", ")));
        }
        if !self.mismatched.is_empty() {
            summary.push_str(&format!(
                " (hash mismatch or unreadable: {})",
                self.mismatched.join(", ")
            ));
        }
        summary
    }
}

#[derive(Clone, Serialize)]
struct Progress<'a> {
    id: &'static str,
    message: &'a str,
    bytes: u64,
    total: Option<u64>,
}

fn progress(app: &AppHandle, package: &Package, message: &str, bytes: u64, total: Option<u64>) {
    let _ = app.emit(
        "runtime-progress",
        Progress {
            id: package.id,
            message,
            bytes,
            total,
        },
    );
}

fn hash(source: impl Read, limit: u64) -> Result<String> {
    let mut hash = Sha256::new();
    let bytes = std::io::copy(&mut source.take(limit + 1), &mut hash)?;
    ensure!(bytes <= limit, "File exceeds the download limit");
    Ok(format!("{:x}", hash.finalize()))
}

fn verify(actual: &str, expected: &str, file: &str) -> Result<()> {
    ensure!(
        actual.eq_ignore_ascii_case(expected),
        "SHA-256 mismatch for {file}. Expected {expected}, received {actual}"
    );
    Ok(())
}

fn status(root: &Path, package: &Package) -> Status {
    let dir = root.join(package.folder);
    let mut missing = Vec::new();
    let mut mismatched = Vec::new();
    let mut title = package.title.to_owned();
    // The synced pack is checked against its own manifest, so a newer
    // upstream release is never called damaged.
    if matches!(package.source, Source::LatestOgVodkaShaders)
        && let Some(manifest) = read_shader_manifest(root)
    {
        title = format!("VODKA replacement shaders ({})", manifest.tag);
        for (name, expected) in &manifest.files {
            let file = dir.join(name);
            if !file.is_file() {
                missing.push(name.clone());
            } else if !File::open(file)
                .ok()
                .and_then(|file| hash(file, MAX_MEMBER).ok())
                .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
            {
                mismatched.push(name.clone());
            }
        }
    } else if matches!(package.source, Source::RdnaNr) {
        let library = dir.join(crate::nr::LIBRARY);
        if !library.is_file() {
            missing.push(crate::nr::LIBRARY.to_owned());
        } else if crate::nr::library_abi(&library) != Some(crate::nr::ABI) {
            // Made for another core: "update the NR package".
            mismatched.push(crate::nr::LIBRARY.to_owned());
        }
        if !dir.join(crate::nr::EXTRACTOR).is_file() {
            missing.push(crate::nr::EXTRACTOR.to_owned());
        }
    } else {
        for member in package.members {
            let file = dir.join(member.name);
            if !file.is_file() {
                missing.push(member.name.to_owned());
            } else if !File::open(file)
                .ok()
                .and_then(|file| hash(file, member.size_limit()).ok())
                .is_some_and(|actual| actual.eq_ignore_ascii_case(member.sha256))
            {
                mismatched.push(member.name.to_owned());
            }
        }
    }
    let status = if !missing.is_empty() {
        State::Missing
    } else if !mismatched.is_empty() {
        State::Installed
    } else {
        State::Verified
    };
    Status {
        id: package.id,
        title,
        detail: package.detail,
        folder: package.folder,
        status,
        missing,
        mismatched,
    }
}

pub fn list(root: Option<&Path>) -> Vec<Status> {
    PACKAGES
        .iter()
        .filter(|p| crate::platform::runtime_allowed(p.id))
        .map(|package| {
            if let Some(root) = root {
                status(root, package)
            } else {
                Status {
                    id: package.id,
                    title: package.title.to_owned(),
                    detail: package.detail,
                    folder: package.folder,
                    status: State::Missing,
                    missing: if matches!(package.source, Source::RdnaNr) {
                        vec![
                            crate::nr::LIBRARY.to_owned(),
                            crate::nr::EXTRACTOR.to_owned(),
                        ]
                    } else {
                        package
                            .members
                            .iter()
                            .map(|file| file.name.to_owned())
                            .collect()
                    },
                    mismatched: Vec::new(),
                }
            }
        })
        .collect()
}

// reqwest's outer display often contains only the URL. Classify the causes
// without sending network details or URL parameters to the UI (#819).
fn transfer_problem(error: &(dyn std::error::Error + 'static)) -> String {
    let mut cause = Some(error);
    let mut connection = false;
    while let Some(err) = cause {
        if let Some(request) = err.downcast_ref::<reqwest::Error>() {
            if let Some(code) = request.status() {
                return format!("HTTP error {}.", code.as_u16());
            }
            if request.is_timeout() {
                return "Connection timed out.".into();
            }
            connection |= request.is_connect();
        } else {
            let text = err.to_string().to_ascii_lowercase();
            if text.contains("certificate") || text.contains("unknownissuer") {
                return "Certificate verification failed.".into();
            }
            if text.contains("dns") || text.contains("failed to lookup address") {
                return "DNS lookup failed.".into();
            }
            if err
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
            {
                return "Connection timed out.".into();
            }
        }
        cause = err.source();
    }
    if connection {
        "Connection failed."
    } else {
        "Network request failed."
    }
    .into()
}

#[derive(Debug)]
pub(crate) struct InstallCancelled;

impl std::fmt::Display for InstallCancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Runtime installation canceled")
    }
}

impl std::error::Error for InstallCancelled {}

// One lease spans the webview's per-package IPC calls, including verification
// between downloads. A new batch invalidates any outstanding older lease.
#[derive(Clone)]
pub(crate) struct InstallBatch {
    pub(crate) automatic: bool,
    deadline: Instant,
    cancel: tokio_util::sync::CancellationToken,
}

impl InstallBatch {
    pub(crate) fn new(automatic: bool) -> Self {
        Self {
            automatic,
            deadline: Instant::now() + Duration::from_secs(if automatic { 300 } else { 900 }),
            cancel: Default::default(),
        }
    }

    pub(crate) fn cancel(&self) {
        self.cancel.cancel();
    }

    pub(crate) fn remaining(&self) -> Result<Duration> {
        ensure!(!self.cancel.is_cancelled(), InstallCancelled);
        let left = self.deadline.saturating_duration_since(Instant::now());
        ensure!(!left.is_zero(), "Connection timed out.");
        Ok(left)
    }
}

fn download(
    report: impl Fn(&str, u64, Option<u64>),
    client: &Client,
    package: &Package,
    dir: &Path,
    url: &str,
    name: &str,
    batch: &InstallBatch,
) -> Result<NamedTempFile> {
    let problem = |error: &reqwest::Error| {
        anyhow::anyhow!(
            "Could not download {}. {}",
            package.title,
            transfer_problem(error)
        )
    };
    // Cancel even a stalled connection/read. Dropping the future also drops its
    // temporary file. Disk work runs on the existing blocking installer thread.
    let transfer = async {
        let request = client.get(url).timeout(batch.remaining()?);
        let mut response = request
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| problem(&error))?;
        let total = response.content_length();
        let limit = package.download_limit();
        ensure!(
            total.is_none_or(|bytes| bytes <= limit),
            "{name} exceeds the download size limit"
        );
        let mut file = NamedTempFile::new_in(dir)?;
        let mut bytes = 0;
        let mut last = Instant::now();
        report(name, 0, total);
        while let Some(chunk) = response.chunk().await.map_err(|error| problem(&error))? {
            batch.remaining()?;
            bytes += chunk.len() as u64;
            ensure!(bytes <= limit, "{name} exceeds the download size limit");
            file.write_all(&chunk)?;
            if last.elapsed() >= Duration::from_millis(100) {
                report(name, bytes, total);
                last = Instant::now();
            }
        }
        report(name, bytes, total);
        file.seek(SeekFrom::Start(0))?;
        Ok(file)
    };
    tauri::async_runtime::block_on(batch.cancel.run_until_cancelled(transfer))
        .context(InstallCancelled)?
}

fn stage(mut source: impl Read, parent: &Path, member: &Member) -> Result<NamedTempFile> {
    // Stage on the runtime filesystem so persisting into a subdirectory is atomic.
    let mut output = NamedTempFile::new_in(parent)?;
    let limit = member.size_limit();
    let bytes = std::io::copy(&mut source.by_ref().take(limit + 1), &mut output)?;
    ensure!(
        bytes <= limit,
        "{} exceeds the file size limit",
        member.name
    );
    output.seek(SeekFrom::Start(0))?;
    verify(&hash(&mut output, limit)?, member.sha256, member.name)?;
    output.as_file().sync_all()?;
    Ok(output)
}

type Staged<'a> = Vec<(&'a Member, NamedTempFile)>;

fn extract<'a>(
    mut archive: impl Read + Seek,
    parent: &Path,
    package: &'a Package,
    missing: Option<&[String]>,
) -> Result<Staged<'a>> {
    if let Source::Archive { pin: Some(pin), .. } = package.source {
        verify(
            &hash(&mut archive, package.download_limit())?,
            pin,
            "the runtime archive",
        )?;
        archive.seek(SeekFrom::Start(0))?;
    }
    let mut archive = ZipArchive::new(archive).context("Opening the runtime archive")?;
    package
        .members
        .iter()
        .filter(|member| missing.is_none_or(|names| names.iter().any(|name| name == member.name)))
        .map(|member| {
            let entry = archive
                .by_name(member.in_archive)
                .with_context(|| format!("Finding {} in the runtime archive", member.in_archive))?;
            Ok((member, stage(entry, parent, member)?))
        })
        .collect()
}

struct InstalledFile {
    destination: PathBuf,
    backup: Option<tempfile::TempPath>,
}

impl InstalledFile {
    fn rollback(self) -> Result<()> {
        let path = self.destination;
        if let Some(mut backup) = self.backup {
            // If a newly installed DLL is already locked, leave the original
            // recoverable and report its location rather than dropping it.
            backup.disable_cleanup(true);
            fs::rename(&backup, &path)
                .with_context(|| format!("Restoring {} from {}", path.display(), backup.display()))
        } else {
            fs::remove_file(&path).with_context(|| format!("Removing {}", path.display()))
        }
    }
}

fn install_member(
    destination: &Path,
    file: NamedTempFile,
    automatic: bool,
    journal: &mut Vec<InstalledFile>,
) -> Result<()> {
    let parent = destination.parent().context("Missing runtime directory")?;
    fs::create_dir_all(parent)?;
    // Even a manual repair can race with a file arriving during the download.
    let backup = match file.persist_noclobber(destination) {
        Ok(_) => None,
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            if automatic {
                return Ok(());
            }
            let metadata = fs::symlink_metadata(destination)?;
            ensure!(metadata.is_file(), "Expected a regular file");
            #[cfg(windows)]
            ensure!(
                !metadata.permissions().readonly(),
                "Runtime file is read-only"
            );
            // Keep the old DLL in place until replacement. A hard link would
            // share the DLL's Windows delete lock and could strand the backup.
            let backup = NamedTempFile::new_in(parent)?.into_temp_path();
            fs::copy(destination, &backup)?;
            e.file.persist(destination)?;
            Some(backup)
        }
        Err(e) => return Err(e.error.into()),
    };
    journal.push(InstalledFile {
        destination: destination.to_owned(),
        backup,
    });
    Ok(())
}

fn guarded_commit(dir: &Path, staged: Staged<'_>, batch: Option<&InstallBatch>) -> Result<()> {
    // Block shutdown only while replacing files and restoring or retiring backups.
    let _transaction = crate::updater::begin_file_transaction()?;
    commit(dir, staged, batch)
}

fn commit(dir: &Path, staged: Staged<'_>, batch: Option<&InstallBatch>) -> Result<()> {
    // Check cancellation/deadline once before committing any file so a batch
    // cannot stop midway through a multi-DLL package (e.g. Streamline) and
    // leave a presence marker on disk without its companion DLLs.
    if let Some(batch) = batch {
        batch.remaining()?;
    }
    let automatic = batch.is_some_and(|batch| batch.automatic);
    let mut journal = Vec::with_capacity(staged.len());
    for (member, file) in staged {
        let destination = dir.join(member.name);
        if let Err(error) = install_member(&destination, file, automatic, &mut journal) {
            let mut error = error.context(format!("Installing {}", destination.display()));
            for installed in journal.into_iter().rev() {
                if let Err(failure) = installed.rollback() {
                    error = error.context(format!("Rollback failed: {failure:#}"));
                }
            }
            return Err(error);
        }
    }
    Ok(())
}

fn lookup(id: &str) -> Result<&'static Package> {
    PACKAGES
        .iter()
        .find(|package| package.id == id && crate::platform::runtime_allowed(id))
        .context("Unknown runtime package")
}

// IPC accepts package IDs only. Resolve the existing directory again here,
// including junctions, instead of trusting a path assembled by the webview.
fn component_dir(root: &Path, id: Option<&str>) -> Result<PathBuf> {
    let Some(id) = id else {
        return Ok(root.to_owned());
    };
    let target = root.join(lookup(id)?.folder);
    if !target.try_exists()? {
        return Ok(root.to_owned());
    }
    ensure!(
        target.is_dir() && target.canonicalize()?.starts_with(root.canonicalize()?),
        "Component folder is outside the installation"
    );
    Ok(target)
}

#[tauri::command]
pub(crate) fn open_runtime_folder(larp_exe: PathBuf, id: Option<String>) -> crate::Reply<()> {
    crate::reply((|| {
        crate::platform::validate_runtime(&larp_exe)?;
        let root = crate::process::runtime_dir(&larp_exe)?;
        ensure!(root.is_absolute(), "Select an absolute installation path");
        crate::platform::open(component_dir(&root, id.as_deref())?.as_os_str())
    })())
}

// Keep the two NR directories distinct even if one is a junction to the
// other. Deny directory renames but allow staging and renaming files inside.
fn prepare_dir(root: &Path, package: &Package) -> Result<(PathBuf, Option<File>)> {
    let dir = root.join(package.folder);
    fs::create_dir_all(&dir)?;
    #[cfg(windows)]
    if package.is_nr() {
        use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_READ, FILE_SHARE_WRITE,
        };
        let guard = File::options()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE).0)
            .custom_flags((FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).0)
            .open(&dir)?;
        let meta = guard.metadata()?;
        ensure!(
            meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
            "Cannot install Neural Rendering into a linked directory"
        );
        // Also reject a link in the opposite direction, from the other
        // package to this otherwise ordinary directory.
        let other = root.join(if package.id == "dlss-nr" {
            "dlss-nr-compat"
        } else {
            "dlss"
        });
        ensure!(
            !other.try_exists()? || !same_file::is_same_file(&dir, other)?,
            "Neural Rendering requires separate runtime directories"
        );
        return Ok((dir, Some(guard)));
    }
    Ok((dir, None))
}

fn install_one(
    app: &AppHandle,
    client: &Client,
    root: &Path,
    package: &Package,
    current: &Status,
    batch: &InstallBatch,
) -> Result<()> {
    if matches!(package.source, Source::LatestOgVodkaShaders) {
        batch.remaining()?;
        sync_shader_pack(root, |message, bytes, total| {
            progress(app, package, message, bytes, total);
        })?;
        return Ok(());
    }
    if matches!(package.source, Source::RdnaNr) {
        batch.remaining()?;
        return install_nr(root, |message, bytes, total| {
            progress(app, package, message, bytes, total);
        });
    }
    let (dir, _guard) = prepare_dir(root, package)?;
    let report = |message: &str, bytes, total| progress(app, package, message, bytes, total);
    let missing = batch.automatic.then_some(current.missing.as_slice());
    let staged = match package.source {
        Source::Archive { url, .. } => {
            let file = download(
                report,
                client,
                package,
                &dir,
                url,
                if package.is_nr() {
                    "Downloading…"
                } else {
                    "Downloading official archive"
                },
                batch,
            )?;
            progress(app, package, "Verifying archive files", 0, None);
            extract(file, &dir, package, missing)?
        }
        Source::Files { base } => {
            let mut staged = Vec::new();
            for member in package
                .members
                .iter()
                .filter(|member| current.needs_file(member, batch.automatic))
            {
                let file = download(
                    report,
                    client,
                    package,
                    &dir,
                    &format!("{base}/{}", member.name),
                    member.name,
                    batch,
                )?;
                staged.push((member, stage(file, &dir, member)?));
            }
            staged
        }
        Source::LatestOgVodkaShaders | Source::RdnaNr => unreachable!("handled above"),
    };
    progress(app, package, "Installing verified files", 0, None);
    guarded_commit(&dir, staged, Some(batch))
}

// vodka-rdna: "install all" takes VODKA's shaders and what an AMD card uses. NVIDIA's DLSS,
// Streamline and MFG-Unlocker, and Intel's XeSS, stay single installs.
fn bulk_packages() -> impl Iterator<Item = &'static Package> {
    PACKAGES.iter().filter(|p| {
        matches!(p.id, "shaders" | "agility" | "sdl" | "fsr")
            && crate::platform::runtime_allowed(p.id)
    })
}

pub fn install(app: &AppHandle, root: &Path, id: Option<&str>, batch: &InstallBatch) -> Result<()> {
    let automatic = batch.automatic;
    batch.remaining()?;
    let client = Client::builder()
        .https_only(true)
        // Play waits for the DLL writer to release the install lock. These limit
        // connecting and each stalled read; `deadline` bounds the whole transfer.
        .connect_timeout(Duration::from_secs(if automatic { 5 } else { 15 }))
        .read_timeout(Duration::from_secs(if automatic { 45 } else { 900 }))
        .user_agent("VODKA Launcher/0.7.8")
        .build()?;
    if let Some(id) = id {
        let package = lookup(id)?;
        let current = status(root, package);
        let needed = if matches!(package.source, Source::LatestOgVodkaShaders) {
            !automatic || current.status != State::Verified || read_shader_manifest(root).is_none()
        } else if automatic {
            current.status.needs_bulk_install()
        } else {
            current.status.needs_explicit_install()
        };
        if needed {
            install_one(app, &client, root, package, &current, batch)?;
        }
        return Ok(());
    }
    let mut errors = Vec::new();
    for package in bulk_packages() {
        let current = status(root, package);
        let needed = if matches!(package.source, Source::LatestOgVodkaShaders) {
            current.status != State::Verified || read_shader_manifest(root).is_none()
        } else {
            current.status.needs_bulk_install()
        };
        if needed && let Err(error) = install_one(app, &client, root, package, &current, batch) {
            if error.is::<InstallCancelled>() {
                return Err(error);
            }
            errors.push(format!("{}: {error:#}", package.title));
        }
    }
    ensure!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

pub fn import(app: &AppHandle, root: &Path, id: &str, files: &[PathBuf]) -> Result<()> {
    let package = lookup(id)?;
    ensure!(!files.is_empty(), "Choose at least one runtime file");
    let (dir, _guard) = prepare_dir(root, package)?;
    let mut staged = Vec::new();
    for file in files {
        let display = file
            .file_name()
            .context("Missing file name")?
            .to_string_lossy();
        progress(app, package, &format!("Verifying {display}"), 0, None);
        let mut source = File::open(file).with_context(|| format!("Opening {}", file.display()))?;
        if matches!(package.source, Source::RdnaNr) {
            let _transaction = crate::updater::begin_file_transaction()?;
            extract_nr(source, root, None)?;
            continue;
        }
        if matches!(package.source, Source::LatestOgVodkaShaders) {
            ensure!(
                display.to_ascii_lowercase().ends_with(".zip"),
                "Choose a VODKA release archive (.zip) containing shader-replace/"
            );
            let previous = read_shader_manifest(root);
            let (archive_sha, extracted) =
                extract_og_shaders(source, &dir, None).with_context(|| {
                    format!(
                        "{display} is not a valid VODKA release archive containing shader-replace/"
                    )
                })?;
            let _transaction = crate::updater::begin_file_transaction()?;
            install_extracted_shaders(
                root,
                &dir,
                format!("imported:{display}"),
                archive_sha,
                extracted,
                previous.as_ref(),
            )?;
            continue;
        }
        let actual = hash(&mut source, package.download_limit())?;
        source.seek(SeekFrom::Start(0))?;
        if let Some(member) = package
            .members
            .iter()
            .find(|member| actual.eq_ignore_ascii_case(member.sha256))
        {
            staged.push((member, stage(source, &dir, member)?));
        } else if matches!(package.source, Source::Archive { .. }) {
            staged.extend(extract(source, &dir, package, None).with_context(|| {
                format!(
                    "{} is not a verified file or archive for {}",
                    display, package.title
                )
            })?);
        } else {
            bail!(
                "SHA-256 mismatch: {display} does not match a file for {}",
                package.title
            );
        }
    }
    guarded_commit(&dir, staged, None)
}

pub fn read_shader_manifest(root: &Path) -> Option<ShaderManifest> {
    let text = fs::read_to_string(root.join(SHADER_MANIFEST_NAME)).ok()?;
    let manifest: ShaderManifest = serde_json::from_str(&text).ok()?;
    (!manifest.tag.trim().is_empty() && !manifest.files.is_empty()).then_some(manifest)
}

fn write_shader_manifest(root: &Path, manifest: &ShaderManifest) -> Result<()> {
    let json = serde_json::to_string_pretty(manifest)?;
    let mut temp = NamedTempFile::new_in(root)?;
    temp.write_all(json.as_bytes())?;
    temp.write_all(b"\n")?;
    temp.as_file().sync_all()?;
    temp.persist(root.join(SHADER_MANIFEST_NAME))
        .context("Saving shader-pack-manifest.json")?;
    Ok(())
}

pub fn has_local_shaders(dir: &Path) -> bool {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .any(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("dxil"))
        })
}

fn allowed_shader_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or("");
    if host.contains('@') || host.contains(':') {
        return false;
    }
    matches!(
        host.to_ascii_lowercase().as_str(),
        "github.com"
            | "api.github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "codeload.github.com"
    )
}

fn parse_checksum(contents: &str, filename: &str) -> Option<String> {
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next().unwrap_or("").trim_start_matches('*');
        if hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && (name.eq_ignore_ascii_case(filename)
                || Path::new(name)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(filename)))
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn valid_shader_entry_name(entry_name: &str) -> Option<String> {
    let normalized = entry_name.replace('\\', "/");
    let name = normalized.strip_prefix("shader-replace/")?;
    if name.is_empty()
        || name.starts_with('.')
        || name.contains('/')
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return None;
    }
    Some(name.to_owned())
}

fn manifest_files_verified(dir: &Path, manifest: &ShaderManifest) -> bool {
    !manifest.files.is_empty()
        && manifest.files.iter().all(|(name, expected)| {
            let file = dir.join(name);
            file.is_file()
                && File::open(file)
                    .ok()
                    .and_then(|f| hash(f, MAX_MEMBER).ok())
                    .is_some_and(|actual| actual.eq_ignore_ascii_case(expected))
        })
}

fn fetch_og_release(client: &reqwest::blocking::Client) -> Result<(OgRelease, &'static str)> {
    let mut errors = Vec::new();
    for (source, url) in [("GitHub", OG_VODKA_GITHUB_API)] {
        let mut request = client
            .get(url)
            .header("Accept", "application/vnd.github+json");
        if source == "GitHub" {
            request = request.header("X-GitHub-Api-Version", "2022-11-28");
        }
        match request
            .send()
            .and_then(|resp| resp.error_for_status())
            .and_then(|resp| resp.text())
            .map_err(anyhow::Error::from)
            .and_then(|body| serde_json::from_str::<OgRelease>(&body).map_err(anyhow::Error::from))
        {
            Ok(release) if !release.tag_name.trim().is_empty() => return Ok((release, source)),
            Ok(_) => errors.push(format!("{source}: release response had no tag_name")),
            Err(err) => errors.push(format!("{source}: {err}")),
        }
    }
    // The API allows 60 calls an hour without a token (403 "rate limit exceeded" past
    // that). The release page is not counted against it: its redirect names the tag, and
    // the two assets are at fixed download URLs.
    match og_release_from_page(client) {
        Ok(release) => return Ok((release, "GitHub release page")),
        Err(err) => errors.push(format!("GitHub release page: {err}")),
    }
    bail!(
        "Could not reach OG VODKA's release {SHADER_PACK_TAG} (skuza-oss/vodka): {}",
        errors.join("; ")
    )
}

/// The pinned release's tag from its page's address, with the shader zip and its checksums at
/// their download URLs.
fn og_release_from_page(client: &reqwest::blocking::Client) -> Result<OgRelease> {
    let resp = client.get(OG_VODKA_PINNED_PAGE).send()?.error_for_status()?;
    let tag = og_tag_from_url(resp.url().as_str())
        .ok_or_else(|| anyhow!("the release page did not lead to a tag ({})", resp.url()))?;
    let asset = |name: &str| OgAsset {
        name: name.to_owned(),
        browser_download_url: format!("{OG_VODKA_DOWNLOADS}/{tag}/{name}"),
    };
    Ok(OgRelease {
        assets: vec![asset(OG_VODKA_ZIP_ASSET), asset(OG_VODKA_SUMS_ASSET)],
        tag_name: tag,
    })
}

/// `…/releases/tag/<tag>` → `<tag>`, for a tag of the characters release tags use.
fn og_tag_from_url(url: &str) -> Option<String> {
    let tag = url.split('?').next()?.strip_prefix(OG_VODKA_TAG_PAGE)?.trim_end_matches('/');
    (!tag.is_empty()
        && tag.len() <= 64
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')))
    .then(|| tag.to_owned())
}

fn extract_og_shaders(
    mut archive: impl Read + Seek,
    dir: &Path,
    expected_archive_sha: Option<&str>,
) -> Result<(String, Vec<(String, String, NamedTempFile)>)> {
    let actual_archive_sha = hash(&mut archive, MAX_DOWNLOAD)?;
    if let Some(expected) = expected_archive_sha {
        verify(&actual_archive_sha, expected, OG_VODKA_ZIP_ASSET)?;
    }
    archive.seek(SeekFrom::Start(0))?;
    let mut zip = ZipArchive::new(archive).context("Opening OG VODKA release archive")?;
    let mut staged = Vec::new();
    let mut seen = HashSet::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = valid_shader_entry_name(entry.name()) else {
            continue;
        };
        if !seen.insert(name.to_ascii_lowercase()) {
            continue;
        }
        let mut output = NamedTempFile::new_in(dir)?;
        let bytes = std::io::copy(&mut entry.by_ref().take(MAX_MEMBER + 1), &mut output)?;
        ensure!(bytes <= MAX_MEMBER, "{name} exceeds the file size limit");
        output.seek(SeekFrom::Start(0))?;
        let file_sha = hash(&mut output, MAX_MEMBER)?;
        output.as_file().sync_all()?;
        staged.push((name, file_sha, output));
    }
    ensure!(
        staged
            .iter()
            .any(|(name, _, _)| name.to_ascii_lowercase().ends_with(".dxil")),
        "OG VODKA release archive contained no shader-replace/*.dxil files"
    );
    Ok((actual_archive_sha, staged))
}

fn install_extracted_shaders(
    root: &Path,
    dir: &Path,
    tag: String,
    archive_sha256: String,
    staged: Vec<(String, String, NamedTempFile)>,
    previous_manifest: Option<&ShaderManifest>,
) -> Result<ShaderSyncOutcome> {
    let mut new_files = BTreeMap::new();
    let mut keep_lower = HashSet::new();
    for (name, sha, file) in staged {
        let destination = dir.join(&name);
        file.persist(&destination)
            .with_context(|| format!("Installing {}", destination.display()))?;
        keep_lower.insert(name.to_ascii_lowercase());
        new_files.insert(name, sha);
    }

    // Remove retired official shaders from the previous manifest (or compiled-in
    // legacy list when upgrading from a pre-manifest install).
    let mut previous_names: Vec<String> = match previous_manifest {
        Some(prev) => prev.files.keys().cloned().collect(),
        None => lookup("shaders")
            .map(|pkg| pkg.members.iter().map(|m| m.name.to_owned()).collect())
            .unwrap_or_default(),
    };
    previous_names.sort();
    previous_names.dedup();
    let mut removed = 0usize;
    for old_name in previous_names {
        if !keep_lower.contains(&old_name.to_ascii_lowercase()) {
            let path = dir.join(&old_name);
            if path.is_file() && fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    }

    let count = new_files.len();
    let manifest = ShaderManifest {
        tag: tag.clone(),
        archive_sha256,
        files: new_files,
    };
    write_shader_manifest(root, &manifest)?;
    Ok(ShaderSyncOutcome::Updated {
        previous_tag: previous_manifest.map(|m| m.tag.clone()),
        tag,
        count,
        removed,
    })
}

fn download_stream(
    client: &reqwest::blocking::Client,
    dir: &Path,
    url: &str,
    label: &str,
    on_progress: &mut impl FnMut(&str, u64, Option<u64>),
) -> Result<NamedTempFile> {
    let mut response = client
        .get(url)
        .send()
        .with_context(|| format!("Downloading {label}"))?
        .error_for_status()
        .with_context(|| format!("Downloading {label}"))?;
    let total = response.content_length();
    ensure!(
        total.is_none_or(|bytes| bytes <= MAX_DOWNLOAD),
        "{label} exceeds the download size limit"
    );
    let mut file = NamedTempFile::new_in(dir)?;
    let mut buffer = vec![0u8; 128 * 1024];
    let mut bytes = 0;
    let mut last = Instant::now();
    on_progress(label, 0, total);
    loop {
        let read = response.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        ensure!(
            bytes <= MAX_DOWNLOAD,
            "{label} exceeds the download size limit"
        );
        file.write_all(&buffer[..read])?;
        if last.elapsed() >= Duration::from_millis(100) {
            on_progress(label, bytes, total);
            last = Instant::now();
        }
    }
    on_progress(label, bytes, total);
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}

/// The `nr/` members of `vodka-nr-win64.zip`, verified against `sha256`
/// when it is given, written into `nr` beside the core.
fn extract_nr(mut archive: impl Read + Seek, root: &Path, sha256: Option<&str>) -> Result<usize> {
    if let Some(expected) = sha256 {
        verify(
            &hash(&mut archive, MAX_DOWNLOAD)?,
            expected,
            crate::updater::NR_ASSET_NAME,
        )?;
        archive.seek(SeekFrom::Start(0))?;
    }
    let mut zip = ZipArchive::new(archive).context("Opening the neural rendering archive")?;
    let dir = root.join("nr");
    fs::create_dir_all(&dir)?;
    let mut staged = Vec::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let normalized = entry.name().replace('\\', "/");
        let Some(relative) = normalized.strip_prefix("nr/") else {
            continue;
        };
        let mut clean = PathBuf::new();
        for part in Path::new(relative).components() {
            match part {
                std::path::Component::Normal(part) => clean.push(part),
                _ => bail!("Unexpected path in the neural rendering archive: {normalized}"),
            }
        }
        if clean.as_os_str().is_empty() {
            continue;
        }
        let destination = dir.join(&clean);
        let parent = destination.parent().context("Missing folder")?.to_owned();
        fs::create_dir_all(&parent)?;
        let mut output = NamedTempFile::new_in(&parent)?;
        let bytes = std::io::copy(&mut entry.by_ref().take(MAX_MEMBER + 1), &mut output)?;
        ensure!(
            bytes <= MAX_MEMBER,
            "{normalized} exceeds the file size limit"
        );
        output.as_file().sync_all()?;
        staged.push((output, destination));
    }
    ensure!(
        staged
            .iter()
            .any(|(_, path): &(NamedTempFile, PathBuf)| path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case(crate::nr::LIBRARY))),
        "The archive has no nr/{}",
        crate::nr::LIBRARY
    );
    let count = staged.len();
    for (file, destination) in staged {
        file.persist(&destination).with_context(|| {
            format!(
                "Installing {} (close the game first)",
                destination.display()
            )
        })?;
    }
    Ok(count)
}

/// Downloads `vodka-nr-win64.zip` of this version's release (else of the
/// newest that has one), checks it against the release's SHA256SUMS.txt and
/// puts its `nr/` folder beside the core.
pub fn install_nr(root: &Path, mut on_progress: impl FnMut(&str, u64, Option<u64>)) -> Result<()> {
    on_progress("Checking VODKA-RDNA's release…", 0, None);
    let (tag, url, sums_url) = crate::updater::nr_package()?;
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(900))
        .user_agent(format!(
            "VODKA-Launcher/{}",
            crate::updater::CURRENT_VERSION
        ))
        .build()?;
    let sums = client
        .get(&sums_url)
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.text())
        .context("Fetching SHA256SUMS.txt")?;
    let expected = parse_checksum(&sums, crate::updater::NR_ASSET_NAME).with_context(|| {
        format!(
            "SHA256SUMS.txt of {tag} does not list {}",
            crate::updater::NR_ASSET_NAME
        )
    })?;
    let label = format!("Downloading {} ({tag})", crate::updater::NR_ASSET_NAME);
    let archive = download_stream(&client, root, &url, &label, &mut on_progress)?;
    on_progress("Verifying archive files", 0, None);
    let _transaction = crate::updater::begin_file_transaction()?;
    on_progress("Installing verified files", 0, None);
    extract_nr(archive, root, Some(&expected))?;
    Ok(())
}

/// The pack in `root/shader-replace/` when it is [`SHADER_PACK_TAG`]'s with every file as that release has it.
fn pinned_pack_in_place(root: &Path) -> Option<ShaderSyncOutcome> {
    let manifest = read_shader_manifest(root)?;
    (manifest.tag == SHADER_PACK_TAG && manifest_files_verified(&root.join("shader-replace"), &manifest)).then(|| {
        ShaderSyncOutcome::UpToDate {
            tag: manifest.tag,
            count: manifest.files.len(),
        }
    })
}

/// Makes `root/shader-replace/` the pack of OG VODKA's release [`SHADER_PACK_TAG`]
/// (`skuza-oss/vodka` on GitHub). One already in place, no file missing or modified, asks
/// nothing of the network.
pub fn sync_shader_pack(
    root: &Path,
    mut on_progress: impl FnMut(&str, u64, Option<u64>),
) -> Result<ShaderSyncOutcome> {
    if let Some(in_place) = pinned_pack_in_place(root) {
        return Ok(in_place);
    }
    let client = reqwest::blocking::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(300))
        .user_agent(format!(
            "VODKA-Launcher/{}",
            crate::updater::CURRENT_VERSION
        ))
        .build()?;
    on_progress(
        "Checking the replacement shaders…",
        0,
        None,
    );
    let (release, source) = fetch_og_release(&client)?;
    let tag = release.tag_name.trim().to_owned();
    ensure!(
        tag == SHADER_PACK_TAG,
        "OG VODKA's release {SHADER_PACK_TAG} ({source}) answered as {tag}"
    );
    let zip_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(OG_VODKA_ZIP_ASSET))
        .ok_or_else(|| anyhow!("OG VODKA {tag} ({source}) has no {OG_VODKA_ZIP_ASSET} asset"))?;
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case(OG_VODKA_SUMS_ASSET))
        .ok_or_else(|| anyhow!("OG VODKA {tag} ({source}) has no {OG_VODKA_SUMS_ASSET} asset"))?;
    ensure!(
        allowed_shader_url(&zip_asset.browser_download_url),
        "Refusing untrusted OG VODKA archive URL"
    );
    ensure!(
        allowed_shader_url(&sums_asset.browser_download_url),
        "Refusing untrusted OG VODKA checksums URL"
    );

    let sums_text = client
        .get(&sums_asset.browser_download_url)
        .send()
        .context("Fetching OG VODKA SHA256SUMS.txt")?
        .error_for_status()
        .context("Fetching OG VODKA SHA256SUMS.txt")?
        .text()
        .context("Reading OG VODKA SHA256SUMS.txt")?;
    let expected_sha = parse_checksum(&sums_text, OG_VODKA_ZIP_ASSET).ok_or_else(|| {
        anyhow!("OG VODKA {tag} SHA256SUMS.txt did not list {OG_VODKA_ZIP_ASSET}")
    })?;

    let dir = root.join("shader-replace");
    let previous = read_shader_manifest(root);
    if let Some(ref prev) = previous
        && prev.tag == tag
        && prev.archive_sha256.eq_ignore_ascii_case(&expected_sha)
        && manifest_files_verified(&dir, prev)
    {
        return Ok(ShaderSyncOutcome::UpToDate {
            tag,
            count: prev.files.len(),
        });
    }

    let made = !dir.exists();
    fs::create_dir_all(&dir)?;
    let result = (|| {
        let label = format!("Downloading OG VODKA {tag} shaders");
        let archive = download_stream(
            &client,
            &dir,
            &zip_asset.browser_download_url,
            &label,
            &mut on_progress,
        )?;
        on_progress(&format!("Verifying OG VODKA {tag} shaders…"), 0, None);
        let (archive_sha, staged) = extract_og_shaders(archive, &dir, Some(&expected_sha))?;
        on_progress(&format!("Installing OG VODKA {tag} shaders…"), 0, None);
        install_extracted_shaders(root, &dir, tag, archive_sha, staged, previous.as_ref())
    })();
    if result.is_err() && made {
        let _ = fs::remove_dir(&dir);
    }
    result
}

#[cfg(test)]
mod tests_contract;

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_MEMBERS: &[Member] = &[
        Member::new("player.dll", "custom", "unmatched"),
        Member::new(
            "missing.dll",
            "stock",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
    ];

    #[test]
    fn transaction_contention_rejects_downloads_and_imports_before_replacement() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let _held = crate::updater::begin_file_transaction().unwrap();
        for batch in [
            Some(InstallBatch::new(true)),
            Some(InstallBatch::new(false)),
            None,
        ] {
            let member = &TEST_MEMBERS[1];
            let file = stage(&b"abc"[..], dir, member).unwrap();
            let error = guarded_commit(dir, vec![(member, file)], batch.as_ref()).unwrap_err();
            assert!(error.to_string().contains("in progress"));
            assert_eq!(fs::read_dir(dir).unwrap().count(), 0);
        }
    }

    #[test]
    fn mixed_package_only_stages_missing_members_automatically() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let package = Package {
            id: "fixture",
            title: "fixture",
            detail: "",
            folder: "",
            source: Source::Archive { url: "", pin: None },
            members: TEST_MEMBERS,
        };
        fs::write(dir.join("player.dll"), b"custom").unwrap();
        let current = status(dir, &package);
        assert!(current.status.needs_bulk_install());
        assert!(!current.needs_file(&TEST_MEMBERS[0], true));
        assert!(current.needs_file(&TEST_MEMBERS[0], false));
        assert!(current.needs_file(&TEST_MEMBERS[1], true));

        // The ZIP intentionally omits the player's DLL. Trying to even open
        // that member would fail, before any files could be committed.
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("stock", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"abc").unwrap();
        let archive = zip.finish().unwrap();
        let staged = extract(archive, dir, &package, Some(&current.missing)).unwrap();
        assert_eq!(staged.len(), 1);
        commit(dir, staged, Some(&InstallBatch::new(true))).unwrap();
        assert_eq!(fs::read(dir.join("player.dll")).unwrap(), b"custom");
        assert_eq!(fs::read(dir.join("missing.dll")).unwrap(), b"abc");
        let refreshed = status(dir, &package);
        assert!(!refreshed.status.needs_bulk_install());
        assert!(refreshed.status.needs_explicit_install());
    }

    #[test]
    fn a_dll_created_during_transfer_is_only_replaced_by_manual_repair() {
        let temp = tempfile::tempdir().unwrap();
        let member = &TEST_MEMBERS[1];
        let target = temp.path().join(member.name);
        let staged = || vec![(member, stage(&b"abc"[..], temp.path(), member).unwrap())];
        let downloaded = staged();
        fs::write(&target, b"player").unwrap();
        commit(temp.path(), downloaded, Some(&InstallBatch::new(true))).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"player");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
        commit(temp.path(), staged(), Some(&InstallBatch::new(false))).unwrap();
        assert_eq!(fs::read(target).unwrap(), b"abc");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn failed_second_member_rolls_back_replacements_and_creations() {
        for (existing, automatic) in [(true, false), (false, false), (false, true), (true, true)] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path();
            let first = &TEST_MEMBERS[1];
            let second = Member::new("blocked/second.dll", "", first.sha256);
            let target = dir.join(first.name);
            if existing {
                fs::write(&target, b"original").unwrap();
            }
            fs::write(dir.join("blocked"), b"fixture").unwrap();
            let staged = [first, &second]
                .into_iter()
                .map(|member| (member, stage(&b"abc"[..], dir, member).unwrap()))
                .collect();
            let error = commit(dir, staged, Some(&InstallBatch::new(automatic))).unwrap_err();
            assert!(error.to_string().contains("second.dll"), "{error:#}");
            if existing {
                assert_eq!(fs::read(&target).unwrap(), b"original");
            } else {
                assert!(!target.exists());
            }
            assert_eq!(fs::read(dir.join("blocked")).unwrap(), b"fixture");
            assert_eq!(
                fs::read_dir(dir).unwrap().count(),
                1 + usize::from(existing)
            );
        }
    }

    #[test]
    #[cfg(windows)]
    fn locked_second_dll_restores_the_original_package() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let first = &TEST_MEMBERS[1];
        let second = Member::new("second.dll", "", first.sha256);
        fs::write(dir.join(first.name), b"first").unwrap();
        fs::write(dir.join(second.name), b"second").unwrap();
        let lock = File::options()
            .read(true)
            .share_mode(0)
            .open(dir.join(second.name))
            .unwrap();
        let staged = [first, &second]
            .into_iter()
            .map(|member| (member, stage(&b"abc"[..], dir, member).unwrap()))
            .collect();
        let error = commit(dir, staged, None).unwrap_err();
        assert!(error.to_string().contains("second.dll"), "{error:#}");
        drop(lock);
        assert_eq!(fs::read(dir.join(first.name)).unwrap(), b"first");
        assert_eq!(fs::read(dir.join(second.name)).unwrap(), b"second");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }

    #[test]
    fn manual_and_automatic_batches_share_one_deadline_across_members() {
        for (automatic, seconds) in [(false, 900), (true, 300)] {
            let start = Instant::now();
            let batch = InstallBatch::new(automatic);
            assert!(batch.deadline >= start + Duration::from_secs(seconds));
            assert!(batch.remaining().unwrap() <= Duration::from_secs(seconds));
            assert_eq!(batch.deadline, batch.clone().deadline);
        }
    }

    #[test]
    fn shared_deadline_and_cancellation_prevent_commit_and_drop_staged_files() {
        let temp = tempfile::tempdir().unwrap();
        let mut batch = InstallBatch::new(true);
        batch.deadline = Instant::now();
        let next = batch.clone();
        assert_eq!(batch.deadline, next.deadline);
        assert!(next.remaining().is_err());
        let canceled = InstallBatch::new(true);
        canceled.clone().cancel();
        for lease in [next, canceled] {
            let file = NamedTempFile::new_in(temp.path()).unwrap();
            assert!(commit(temp.path(), vec![(&TEST_MEMBERS[0], file)], Some(&lease)).is_err());
            assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
        }
    }

    #[test]
    fn cancel_interrupts_a_stalled_response_and_removes_the_download() {
        use std::net::TcpListener;
        let temp = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut buf = [0; 2048];
            let _ = stream.read(&mut buf).unwrap();
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 200\r\n\r\n")
                .unwrap();
            let _ = stream.read(&mut buf);
        });
        let batch = InstallBatch::new(true);
        let client = Client::builder().no_proxy().build().unwrap();
        let result = download(
            |_, _, _| batch.cancel(),
            &client,
            lookup("sdl").unwrap(),
            temp.path(),
            &url,
            "fixture",
            &batch,
        );
        let error = result.unwrap_err();
        assert!(error.is::<InstallCancelled>());
        assert!(error.to_string().contains("canceled"));
        server.join().unwrap();
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[test]
    fn download_errors_show_a_stable_reason_without_network_details() {
        use std::io::{Error, ErrorKind};
        let tls = Error::other(Error::other("invalid peer certificate: UnknownIssuer"));
        assert_eq!(transfer_problem(&tls), "Certificate verification failed.");
        assert_eq!(
            transfer_problem(&Error::other("DNS error for private-host")),
            "DNS lookup failed."
        );
        assert_eq!(
            transfer_problem(&Error::from(ErrorKind::TimedOut)),
            "Connection timed out."
        );
        assert_eq!(
            transfer_problem(&Error::other("transport details")),
            "Network request failed."
        );
    }

    #[test]
    fn sdl_license_matches_get_runtimes_layout() {
        let temp = tempfile::tempdir().unwrap();
        let sdl = lookup("sdl").unwrap();
        let license = sdl
            .members
            .iter()
            .find(|m| m.in_archive == "LICENSE.txt")
            .unwrap();
        assert_eq!(license.name, "sdl3-license.txt");

        fs::write(temp.path().join("SDL3.dll"), b"placeholder").unwrap();
        fs::write(temp.path().join("LICENSE.txt"), b"unrelated").unwrap();
        assert_eq!(status(temp.path(), sdl).missing, ["sdl3-license.txt"]);
        fs::write(temp.path().join("sdl3-license.txt"), b"placeholder").unwrap();
        let installed = status(temp.path(), sdl);
        assert!(installed.missing.is_empty());
        assert!(
            installed
                .mismatched
                .iter()
                .any(|name| name == "sdl3-license.txt")
        );
    }

    #[test]
    fn commit_creates_nested_runtime_directories() {
        let temp = tempfile::tempdir().unwrap();
        let member = Member::new(
            "dlssg_sm86/backend/sample.dll",
            "",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        );
        let staged = stage(&b"abc"[..], temp.path(), &member).unwrap();
        commit(temp.path(), vec![(&member, staged)], None).unwrap();
        assert_eq!(
            fs::read(temp.path().join(member.name)).unwrap().as_slice(),
            b"abc"
        );
    }

    #[test]
    fn invalid_runtime_file_never_replaces_an_installed_file() {
        let temp = tempfile::tempdir().unwrap();
        let old = temp.path().join("sample.dll");
        fs::write(&old, "original").unwrap();
        let member = Member::new(
            "sample.dll",
            "",
            "d00b5b0ab29c3ca101b70c3a5ecb3a01b7ef33766a3383a28a18623083e6123e",
        );
        assert!(stage("modified".as_bytes(), temp.path(), &member).is_err());
        assert_eq!(fs::read_to_string(old).unwrap(), "original");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn valid_shader_entry_name_filters_paths_strictly() {
        assert_eq!(
            valid_shader_entry_name("shader-replace/0123456789abcdef.pixel.dxil").as_deref(),
            Some("0123456789abcdef.pixel.dxil")
        );
        assert_eq!(
            valid_shader_entry_name(r"shader-replace\0123456789abcdef.compute.views").as_deref(),
            Some("0123456789abcdef.compute.views")
        );
        assert!(valid_shader_entry_name("ZvkVI-Motor.exe").is_none());
        assert!(valid_shader_entry_name("shader-replace/").is_none());
        assert!(valid_shader_entry_name("shader-replace/../ZvkVI-Motor.exe").is_none());
        assert!(valid_shader_entry_name("shader-replace/sub/a.dxil").is_none());
        assert!(valid_shader_entry_name("shader-replace/.shader-pack-version").is_none());
    }

    #[test]
    fn allowed_shader_url_accepts_only_trusted_https_hosts() {
        assert!(allowed_shader_url(
            "https://github.com/skuza-oss/vodka/releases/download/v0.7.1/vodka-win64.zip"
        ));
        assert!(allowed_shader_url(
            "https://release-assets.githubusercontent.com/abc/vodka-win64.zip"
        ));
        assert!(!allowed_shader_url(
            "https://mirror.example/skuza/vodka/releases/download/v0.7.1/vodka-win64.zip"
        ));
        assert!(!allowed_shader_url(
            "http://github.com/skuza-oss/vodka/releases/download/v0.7.1/vodka-win64.zip"
        ));
        assert!(!allowed_shader_url(
            "https://github.com@evil.example/vodka-win64.zip"
        ));
        assert!(!allowed_shader_url("https://evil.example/vodka-win64.zip"));
    }

    /// The pack of the pinned release is left alone, without a look at the network; a file changed, one missing,
    /// or another release's pack is not taken for it.
    #[test]
    fn only_the_pinned_packs_own_files_count_as_in_place() {
        for url in [OG_VODKA_GITHUB_API, OG_VODKA_PINNED_PAGE] {
            assert!(url.ends_with(&format!("/{SHADER_PACK_TAG}")), "{url}");
        }
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        assert_eq!(pinned_pack_in_place(root), None);
        let dir = root.join("shader-replace");
        fs::create_dir(&dir).unwrap();
        let name = "0123456789abcdef.compute.dxil";
        fs::write(dir.join(name), b"abc").unwrap();
        let mut manifest = ShaderManifest {
            tag: SHADER_PACK_TAG.into(),
            archive_sha256: "00".into(),
            files: BTreeMap::from([(
                name.to_owned(),
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad".to_owned(),
            )]),
        };
        write_shader_manifest(root, &manifest).unwrap();
        let in_place = ShaderSyncOutcome::UpToDate {
            tag: SHADER_PACK_TAG.into(),
            count: 1,
        };
        assert_eq!(pinned_pack_in_place(root), Some(in_place.clone()));
        assert_eq!(
            sync_shader_pack(root, |message, _, _| panic!("{message}")).unwrap(),
            in_place
        );
        fs::write(dir.join(name), b"abd").unwrap();
        assert_eq!(pinned_pack_in_place(root), None);
        fs::remove_file(dir.join(name)).unwrap();
        assert_eq!(pinned_pack_in_place(root), None);
        fs::write(dir.join(name), b"abc").unwrap();
        manifest.tag = "v0.9.0".into();
        write_shader_manifest(root, &manifest).unwrap();
        assert_eq!(pinned_pack_in_place(root), None);
    }

    #[test]
    fn the_release_pages_address_names_the_tag() {
        assert_eq!(
            og_tag_from_url("https://github.com/skuza-oss/vodka/releases/tag/v0.8.1").as_deref(),
            Some("v0.8.1")
        );
        assert_eq!(og_tag_from_url("https://github.com/skuza-oss/vodka/releases/tag/v0.8.1/?x=1").as_deref(), Some("v0.8.1"));
        assert_eq!(og_tag_from_url("https://github.com/skuza-oss/vodka/releases"), None);
        assert_eq!(og_tag_from_url("https://github.com/skuza-oss/vodka/releases/tag/../x"), None);
        assert_eq!(og_tag_from_url("https://example.com/skuza-oss/vodka/releases/tag/v1"), None);
    }

    #[test]
    fn og_shader_extract_and_install_updates_manifest_and_prunes_retired_files() {
        use std::io::Cursor;
        use zip::write::SimpleFileOptions;

        let make_zip = |entries: &[(&str, &[u8])]| -> Vec<u8> {
            let mut buf = Cursor::new(Vec::new());
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            for (name, data) in entries {
                zw.start_file(*name, opts).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
            buf.into_inner()
        };

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("shader-replace");
        fs::create_dir_all(&dir).unwrap();

        let z1 = make_zip(&[
            ("ZvkVI-Motor.exe", b"ignored"),
            ("shader-replace/aaaa.pixel.dxil", b"v1-a"),
            ("shader-replace/old.pixel.dxil", b"v1-old"),
        ]);
        let sha1 = hash(Cursor::new(&z1), MAX_DOWNLOAD).unwrap();
        let (actual1, staged1) = extract_og_shaders(Cursor::new(&z1), &dir, Some(&sha1)).unwrap();
        let out1 =
            install_extracted_shaders(root.path(), &dir, "v0.7.0".into(), actual1, staged1, None)
                .unwrap();
        assert_eq!(
            out1,
            ShaderSyncOutcome::Updated {
                previous_tag: None,
                tag: "v0.7.0".into(),
                count: 2,
                removed: 0,
            }
        );
        assert!(dir.join("aaaa.pixel.dxil").is_file());
        assert!(dir.join("old.pixel.dxil").is_file());
        assert!(!dir.join("ZvkVI-Motor.exe").exists());
        let st1 = status(root.path(), lookup("shaders").unwrap());
        assert!(st1.status == State::Verified);
        assert!(st1.title.contains("v0.7.0"));

        let prev = read_shader_manifest(root.path()).unwrap();
        let z2 = make_zip(&[
            ("shader-replace/aaaa.pixel.dxil", b"v2-a"),
            ("shader-replace/bbbb.compute.dxil", b"v2-b"),
        ]);
        let sha2 = hash(Cursor::new(&z2), MAX_DOWNLOAD).unwrap();
        let (actual2, staged2) = extract_og_shaders(Cursor::new(&z2), &dir, Some(&sha2)).unwrap();
        let out2 = install_extracted_shaders(
            root.path(),
            &dir,
            "v0.7.1".into(),
            actual2,
            staged2,
            Some(&prev),
        )
        .unwrap();
        assert_eq!(
            out2,
            ShaderSyncOutcome::Updated {
                previous_tag: Some("v0.7.0".into()),
                tag: "v0.7.1".into(),
                count: 2,
                removed: 1,
            }
        );
        assert!(!dir.join("old.pixel.dxil").exists());
        assert_eq!(fs::read(dir.join("aaaa.pixel.dxil")).unwrap(), b"v2-a");
        assert_eq!(fs::read(dir.join("bbbb.compute.dxil")).unwrap(), b"v2-b");
        let st2 = status(root.path(), lookup("shaders").unwrap());
        assert!(st2.status == State::Verified);
        assert!(st2.title.contains("v0.7.1"));
    }

    #[test]
    fn nr_archive_installs_only_its_nr_folder() {
        use std::io::Cursor;
        use zip::write::SimpleFileOptions;
        let make_zip = |entries: &[(&str, &[u8])]| -> Vec<u8> {
            let mut buf = Cursor::new(Vec::new());
            let mut zw = zip::ZipWriter::new(&mut buf);
            for (name, data) in entries {
                zw.start_file(*name, SimpleFileOptions::default()).unwrap();
                zw.write_all(data).unwrap();
            }
            zw.finish().unwrap();
            buf.into_inner()
        };
        let root = tempfile::tempdir().unwrap();
        let good = make_zip(&[
            ("nr/vodka_nr.dll", b"dll"),
            ("nr/dlssnr_extract_model.exe", b"exe"),
            ("nr/licenses/a.txt", b"l"),
            ("ZvkVI-Motor.exe", b"ignored"),
        ]);
        let sha = hash(Cursor::new(&good), MAX_DOWNLOAD).unwrap();
        assert!(extract_nr(Cursor::new(&good), root.path(), Some(&"0".repeat(64))).is_err());
        assert_eq!(
            extract_nr(Cursor::new(&good), root.path(), Some(&sha)).unwrap(),
            3
        );
        assert!(root.path().join("nr/vodka_nr.dll").is_file());
        assert!(root.path().join("nr/licenses/a.txt").is_file());
        assert!(!root.path().join("ZvkVI-Motor.exe").exists());
        let status = status(root.path(), lookup("nr").unwrap());
        // A file that is not the library's PE build reads as another version.
        assert_eq!(status.mismatched, ["vodka_nr.dll"]);
        assert!(status.missing.is_empty());
        let evil = make_zip(&[("nr/../ZvkVI-Motor.exe", b"x"), ("nr/vodka_nr.dll", b"dll")]);
        assert!(extract_nr(Cursor::new(&evil), root.path(), None).is_err());
        let empty = make_zip(&[("nr/readme.txt", b"x")]);
        assert!(extract_nr(Cursor::new(&empty), root.path(), None).is_err());
    }
}
