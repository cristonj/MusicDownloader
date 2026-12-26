//! The programs the app sets up for itself: yt-dlp, FFmpeg, and the JavaScript
//! runtime yt-dlp solves YouTube's playback challenges with. Each is a pinned
//! official build, checked against its SHA-256 before it is ever run.
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime},
};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::{
    activity,
    update::latest_release,
    util::{Cancel, Error, Result, http_get, lock, save_body, write_whole},
};

pub fn home() -> PathBuf {
    std::env::var_os("MUSICDOWNLOADER_HOME").map_or_else(
        // Not ~/.musicdownloader: uninstalling the old helper deletes that.
        || dirs::data_local_dir().unwrap_or_default().join("MusicDownloader"),
        PathBuf::from,
    )
}
pub fn folder(name: &str) -> PathBuf {
    let path = home().join(name);
    let _ = fs::create_dir_all(&path);
    // Sessions are kept in here, out of other users' reach.
    #[cfg(unix)]
    if name.is_empty() {
        let _ = fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    }
    path
}
/// Scratch space for one job, removed when dropped.
pub fn work_folder() -> Result<tempfile::TempDir> {
    Ok(tempfile::Builder::new().prefix("job-").tempdir_in(folder("work"))?)
}
/// Removes everything the app keeps, and nothing it didn't put there.
#[cfg(windows)]
pub fn remove_all() {
    for name in ["cache", "sign-in", "tools", "work"] {
        let _ = fs::remove_dir_all(home().join(name));
    }
    for name in ["accounts.json", "queue.json", "recent.jsonl", "settings.json", "running.json", "lock"] {
        let _ = fs::remove_file(home().join(name));
    }
    let _ = fs::remove_dir(home());
}
/// Removes jobs that are over, or that a crash or a kill cut short.
pub fn clear_work() {
    for item in fs::read_dir(home().join("work")).into_iter().flatten().flatten() {
        if item.file_name().to_string_lossy().starts_with("job-") {
            let _ = fs::remove_dir_all(item.path());
        }
    }
}
/// Files a crash or a kill left behind, and versions replaced last time.
pub fn clean_up() {
    clear_work();
    let current = installed();
    for item in fs::read_dir(home().join("tools")).into_iter().flatten().flatten() {
        let path = item.path();
        let name = item.file_name().to_string_lossy().into_owned();
        let ours = ["yt-dlp-", "ffmpeg-", "node-"].iter().any(|tool| name.starts_with(tool));
        if !ours {
            continue;
        }
        if path.is_dir() && !current.values().any(|tool| Path::new(&tool.file).starts_with(item.file_name())) {
            let _ = fs::remove_dir_all(path);
        } else if path.extension().is_some_and(|kind| kind == "part") {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Clone, Copy)]
enum Unpack {
    /// The program itself, compressed.
    Gzip,
    /// A program that needs the files packed beside it.
    Zip,
    /// Only the program, out of an archive of much else.
    ProgramOnly,
}
struct Tool<'a> {
    name: &'a str,
    label: &'a str,
    version: &'a str,
    url: &'a str,
    sha256: &'a str,
    unpack: Unpack,
    /// Where the program is in its archive.
    program: &'a str,
}
const YTDLP: &str = "yt-dlp";
const FFMPEG: &str = "ffmpeg";
const NODE: &str = "node";
/// yt-dlp's single-file build unpacks itself on every run, which takes over a
/// second. This one is unpacked once.
const YTDLP_PROGRAM: &str = if cfg!(windows) {
    "yt-dlp.exe"
} else if cfg!(target_os = "macos") {
    "yt-dlp_macos"
} else {
    "yt-dlp_linux"
};
const YTDLP_ASSET: &str = if cfg!(windows) {
    "yt-dlp_win.zip"
} else if cfg!(target_os = "macos") {
    "yt-dlp_macos.zip"
} else {
    "yt-dlp_linux.zip"
};
macro_rules! tools {
    ($ytdlp:literal $ytdlp_sum:literal, $ffmpeg:literal $ffmpeg_sum:literal, $node:literal $node_sum:literal) => {
        [
            Tool {
                name: YTDLP,
                label: "yt-dlp",
                version: "2026.12.12",
                url: concat!("https://github.com/yt-dlp/yt-dlp/releases/download/2026.12.12/", $ytdlp),
                sha256: $ytdlp_sum,
                unpack: Unpack::Zip,
                program: YTDLP_PROGRAM,
            },
            Tool {
                name: FFMPEG,
                label: "FFmpeg",
                version: "6.1.1",
                url: concat!("https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/", $ffmpeg),
                sha256: $ffmpeg_sum,
                unpack: Unpack::Gzip,
                program: if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" },
            },
            Tool {
                name: NODE,
                label: "Node.js",
                version: "22.23.4",
                url: concat!("https://nodejs.org/dist/v22.23.4/", $node),
                sha256: $node_sum,
                unpack: Unpack::ProgramOnly,
                program: if cfg!(windows) { "node.exe" } else { "bin/node" },
            },
        ]
    };
}
#[cfg(all(windows, target_arch = "x86_64"))]
const TOOLS: [Tool<'static>; 3] = tools!(
    "yt-dlp_win.zip" "838224680e56894d2873fad6441c29a6f52641d96f7ecfd03dd3c799be53a9d7",
    "ffmpeg-win32-x64.gz" "8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77",
    "node-v22.23.4-win-x64.zip" "cbc74b5e0982c9dbb41525fd8fb5dcd32fbee237863f7829072f4639a1ce5f20"
);
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
const TOOLS: [Tool<'static>; 3] = tools!(
    "yt-dlp_linux.zip" "37490532c844b62736f0625b355ef7af7f9006ffc7a7fcb51a4a0edd07294367",
    "ffmpeg-linux-x64.gz" "bfe8a8fc511530457b528c48d77b5737527b504a3797a9bc4866aeca69c2dffa",
    "node-v22.23.4-linux-x64.tar.gz" "b8492284c76a54baf58d61668dd0e41ee0fc98adabf9503d30f05d08f55b4406"
);
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const TOOLS: [Tool<'static>; 3] = tools!(
    "yt-dlp_macos.zip" "29148ce37b511c90c7df1972b0c42746b20eef22dfc307224a1364ca3b5e1991",
    "ffmpeg-darwin-x64.gz" "929b375c1182d956c51f7ac25e0b2b0411fb01f6f407aa15c9758efeb4242106",
    "node-v22.23.4-darwin-x64.tar.gz" "efcc2b0db6f94bf53eddb038fe2b370277a042bd29e4f19b8f8e23598795b819"
);
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const TOOLS: [Tool<'static>; 3] = tools!(
    "yt-dlp_macos.zip" "29148ce37b511c90c7df1972b0c42746b20eef22dfc307224a1364ca3b5e1991",
    "ffmpeg-darwin-arm64.gz" "8923876afa8db5585022d7860ec7e589af192f441c56793971276d450ed3bbfa",
    "node-v22.23.4-darwin-arm64.tar.gz" "c9e1dbc748b33ed2d14f42445191ecaf14c56259c7a9a26d0042c49ec2b66428"
);

#[derive(Clone, Serialize, Deserialize)]
struct Installed {
    version: String,
    file: String,
    size: u64,
}
type AllInstalled = BTreeMap<String, Installed>;
static INSTALLED: LazyLock<Mutex<AllInstalled>> = LazyLock::new(|| {
    let bytes = fs::read(home().join("tools/installed.json")).unwrap_or_default();
    Mutex::new(serde_json::from_slice(&bytes).unwrap_or_default())
});
fn installed() -> AllInstalled {
    lock(&INSTALLED).clone()
}
fn record(name: &str, tool: Installed) -> Result<()> {
    let mut all = lock(&INSTALLED);
    all.insert(name.into(), tool);
    write_whole(&folder("tools").join("installed.json"), &serde_json::to_vec_pretty(&*all).unwrap_or_default())
}
fn present(name: &str, at_least: &str) -> bool {
    installed().get(name).is_some_and(|tool| {
        // Release dates compare as text; the other two are pinned exactly.
        let fits = if name == YTDLP { tool.version.as_str() >= at_least } else { tool.version == at_least };
        fits && fs::metadata(home().join("tools").join(&tool.file)).is_ok_and(|x| x.len() == tool.size)
    })
}
pub fn ready() -> bool {
    TOOLS.iter().all(|tool| present(tool.name, tool.version))
}
fn path(name: &str) -> PathBuf {
    let file = installed().remove(name).map(|tool| tool.file).unwrap_or_else(|| name.into());
    home().join("tools").join(file)
}
pub fn ytdlp() -> PathBuf {
    path(YTDLP)
}
pub fn ffmpeg() -> PathBuf {
    path(FFMPEG)
}
pub fn node() -> PathBuf {
    path(NODE)
}
pub fn ytdlp_version() -> Option<String> {
    installed().remove(YTDLP).map(|tool| tool.version)
}

/// One setup at a time; whoever arrives second waits, then finds it done.
static SETUP: Mutex<()> = Mutex::new(());
pub fn ensure(cancel: &Cancel, progress: impl Fn(&str, f32)) -> Result<()> {
    if ready() {
        return Ok(());
    }
    let _setup = lock(&SETUP);
    for (index, tool) in TOOLS.iter().enumerate() {
        if present(tool.name, tool.version) {
            continue;
        }
        let part = |value: f32| progress(tool.label, (index as f32 + value) / TOOLS.len() as f32);
        part(0.0);
        activity::say(format!("Downloading {}", tool.label));
        let mut attempt = 0;
        loop {
            match install(tool, cancel, &part) {
                Ok(()) => break,
                Err(error) if error.kind == crate::util::Kind::Retry && attempt < 3 => {
                    attempt += 1;
                    cancel.sleep(Duration::from_secs(attempt * 2))?;
                }
                Err(error) if error.kind == crate::util::Kind::Cancelled => return Err(error),
                Err(error) => {
                    return Err(Error::other(format!(
                        "Could not set up {}. {} Check your connection, then try again.",
                        tool.label, error.message
                    )));
                }
            }
        }
    }
    progress("", 1.0);
    Ok(())
}
fn install(tool: &Tool, cancel: &Cancel, progress: &impl Fn(f32)) -> Result<()> {
    // Versioned, so an update never replaces a program that is running.
    let folder_name = format!("{}-{}", tool.name, tool.version);
    let target = folder("tools").join(&folder_name);
    let archive = target.with_extension("download.part");
    let unpacked = target.with_extension("part");
    let _ = fs::remove_dir_all(&unpacked);
    let _ = fs::remove_dir_all(&target);
    fs::create_dir_all(&unpacked)?;
    fetch_verified(tool.url, tool.sha256, &archive, cancel, progress)?;
    let name = Path::new(tool.program).file_name().unwrap_or_default();
    let program = unpacked.join(name);
    let damaged = |_| Error::other(format!("{} could not be unpacked.", tool.label));
    match tool.unpack {
        Unpack::Gzip => {
            std::io::copy(&mut GzDecoder::new(File::open(&archive)?), &mut File::create(&program)?)?;
        }
        Unpack::Zip => {
            ZipArchive::new(File::open(&archive)?).and_then(|mut zip| zip.extract(&unpacked)).map_err(damaged)?
        }
        #[cfg(windows)]
        Unpack::ProgramOnly => {
            let mut zip = ZipArchive::new(File::open(&archive)?).map_err(damaged)?;
            let inside = zip.file_names().find(|file| file.ends_with(tool.program)).unwrap_or_default().to_string();
            std::io::copy(&mut zip.by_name(&inside).map_err(damaged)?, &mut File::create(&program)?)?;
        }
        #[cfg(not(windows))]
        Unpack::ProgramOnly => {
            for entry in tar::Archive::new(GzDecoder::new(File::open(&archive)?)).entries()? {
                let mut entry = entry?;
                if entry.path()?.ends_with(tool.program) {
                    std::io::copy(&mut entry, &mut File::create(&program)?)?;
                    break;
                }
            }
        }
    }
    let _ = fs::remove_file(&archive);
    make_executable(&program)?;
    // A virus scanner can hold new files open for a moment.
    let mut attempts = 0;
    while let Err(error) = fs::rename(&unpacked, &target) {
        attempts += 1;
        if attempts > 20 {
            return Err(error.into());
        }
        cancel.sleep(Duration::from_millis(250))?;
    }
    let file = format!("{folder_name}/{}", name.to_string_lossy());
    let size = fs::metadata(home().join("tools").join(&file))?.len();
    record(tool.name, Installed { version: tool.version.into(), file, size })
}
pub fn make_executable(_path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(_path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}
/// Downloads to `path`, keeping it only if it is exactly the expected file.
pub fn fetch_verified(url: &str, sha256: &str, path: &Path, cancel: &Cancel, progress: &impl Fn(f32)) -> Result<()> {
    let response = http_get(url, &[("Accept-Encoding", "identity")], None)?;
    if !response.status().is_success() {
        return Err(Error::retry(format!("The download server answered {}.", response.status().as_u16())));
    }
    let saved = save_body(response, url, path, cancel, |received, total| {
        if let Some(total) = total.filter(|total| *total > 0) {
            progress(received as f32 / total as f32);
        }
    });
    let checked = saved.and_then(|_| {
        let mut hash = Sha256::new();
        let mut file = File::open(path)?;
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            let count = file.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
        let actual: String = hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if actual.eq_ignore_ascii_case(sha256) { Ok(()) } else { Err(Error::retry("The downloaded file was damaged.")) }
    });
    if checked.is_err() {
        let _ = fs::remove_file(path);
    }
    checked
}

/// Music services change often and yt-dlp follows them, so it is refreshed
/// between app releases. Returns the new version when there was one.
pub fn update_ytdlp(cancel: &Cancel, force: bool) -> Result<Option<String>> {
    let stamp = home().join("tools/checked");
    let recent = fs::metadata(&stamp)
        .and_then(|meta| meta.modified())
        .is_ok_and(|time| SystemTime::now().duration_since(time).unwrap_or_default() < Duration::from_secs(20 * 3600));
    if recent && !force {
        return Ok(None);
    }
    let release = latest_release("yt-dlp/yt-dlp")?;
    let _setup = lock(&SETUP);
    let _ = fs::write(&stamp, "");
    if ytdlp_version().is_some_and(|version| version >= release.tag_name) {
        return Ok(None);
    }
    let (url, sha256) = release.asset(YTDLP_ASSET)?;
    let newer = Tool { version: &release.tag_name, url: &url, sha256: &sha256, ..TOOLS[0] };
    install(&newer, cancel, &|_| {})?;
    Ok(Some(release.tag_name))
}
