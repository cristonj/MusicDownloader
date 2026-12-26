//! Keeps the app current from its GitHub releases. A new version is checked
//! against the release's SHA-256, put in place, and used from the next start.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::LazyLock,
    time::Duration,
};

use serde::Deserialize;

use crate::{
    tools::fetch_verified,
    util::{Cancel, Error, Result, http_get, read_json},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = "cristonj/MusicDownloader";
const ASSET: &str = if cfg!(windows) {
    "MusicDownloader-Windows.exe"
} else if cfg!(target_os = "macos") {
    "MusicDownloader-Mac.zip"
} else {
    "MusicDownloader-Linux"
};
/// Where this program is, asked before an update moves the running file aside.
pub static PROGRAM: LazyLock<PathBuf> = LazyLock::new(|| std::env::current_exe().unwrap_or_default());

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}
#[derive(Deserialize)]
pub struct Release {
    pub tag_name: String,
    assets: Vec<Asset>,
}
impl Release {
    /// The download address and SHA-256 of one of its files.
    pub fn asset(&self, name: &str) -> Result<(String, String)> {
        let asset = self.assets.iter().find(|asset| asset.name == name);
        asset
            .and_then(|asset| {
                let sha256 = asset.digest.as_deref()?.strip_prefix("sha256:")?;
                Some((asset.browser_download_url.clone(), sha256.into()))
            })
            .ok_or_else(|| Error::other("The release has no verifiable download for this computer."))
    }
}
pub fn latest_release(repository: &str) -> Result<Release> {
    let url = format!("https://api.github.com/repos/{repository}/releases/latest");
    read_json(http_get(&url, &[("Accept", "application/vnd.github+json")], Some(Duration::from_secs(20)))?)
        .ok_or_else(|| Error::retry("Updates could not be checked right now."))
}
fn parse(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.trim_start_matches('v').split('.').map(|part| part.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}
/// Puts a newer version in place and returns its number, or None if current.
pub fn update_app(cancel: &Cancel) -> Result<Option<String>> {
    let release = latest_release(REPOSITORY)?;
    if cfg!(debug_assertions) || parse(&release.tag_name) <= parse(VERSION) {
        return Ok(None);
    }
    let (url, sha256) = release.asset(ASSET)?;
    let installed = installed()?;
    let new = beside(&installed, "download");
    let blocked =
        "The app's folder can't be changed. Move the app somewhere else, such as Applications, and open it there.";
    fs::File::create(&new).map_err(|_| Error::other(blocked))?;
    fetch_verified(&url, &sha256, &new, cancel, &|_| {})?;
    #[cfg(target_os = "macos")]
    let new = unpack(&new, &installed)?;
    #[cfg(not(target_os = "macos"))]
    crate::tools::make_executable(&new)?;
    replace(&new, &installed)?;
    Ok(Some(release.tag_name.trim_start_matches('v').into()))
}
/// What an update replaces: a Mac's whole app, whose signature covers all of
/// it, or elsewhere the program alone.
fn installed() -> Result<PathBuf> {
    if !cfg!(target_os = "macos") {
        return Ok(PROGRAM.clone());
    }
    let app = PROGRAM.ancestors().nth(3).filter(|path| path.extension().is_some_and(|kind| kind == "app"));
    app.map(Path::to_path_buf).ok_or_else(|| Error::other("Only the packaged app can update itself."))
}
#[cfg(target_os = "macos")]
fn unpack(archive: &Path, installed: &Path) -> Result<PathBuf> {
    let folder = beside(installed, "unpacked");
    remove(&folder);
    let done = Command::new("ditto").args(["-x", "-k"]).arg(archive).arg(&folder).status()?.success();
    remove(archive);
    let app = folder.join("MusicDownloader.app");
    if !done || !app.join("Contents/MacOS/MusicDownloader").is_file() {
        remove(&folder);
        return Err(Error::other("The update could not be unpacked."));
    }
    Ok(app)
}
/// "App.exe.replaced" beside "App.exe": a name nothing else would use.
pub fn beside(path: &Path, purpose: &str) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!("{name}.{purpose}"))
}
fn remove(path: &Path) {
    let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
}
pub fn replace(new: &Path, target: &Path) -> Result<()> {
    if cfg!(unix) && !target.is_dir() {
        return Ok(fs::rename(new, target)?);
    }
    // Windows can't overwrite a running program, but it can rename one.
    let old = beside(target, "replaced");
    remove(&old);
    let replacing = target.exists();
    if replacing {
        fs::rename(target, &old)?;
    }
    if let Err(error) = fs::rename(new, target) {
        if replacing {
            let _ = fs::rename(&old, target);
        }
        return Err(error.into());
    }
    Ok(())
}
pub fn clean_up() {
    if let Ok(installed) = installed() {
        ["download", "replaced", "unpacked"].iter().for_each(|purpose| remove(&beside(&installed, purpose)));
    }
}
pub fn start(program: &Path, inputs: &[String]) -> Result<()> {
    Command::new(program).args(inputs).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versions_compare_as_numbers() {
        assert!(parse("v2.10.0") > parse("2.9.9"));
        // Other releases in the repository are never mistaken for updates.
        assert_eq!(parse("helper-v1"), None);
        assert!(parse("helper-v1") < parse(VERSION));
    }
    #[test]
    fn replacing_keeps_the_old_program_until_the_new_one_is_in_place() {
        let folder = tempfile::tempdir().unwrap();
        let (new, target) = (folder.path().join("app.new"), folder.path().join("app.exe"));
        fs::write(&target, "one").unwrap();
        assert!(replace(&new, &target).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "one");
        fs::write(&new, "two").unwrap();
        replace(&new, &target).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "two");
    }
    #[test]
    fn only_verifiable_files_are_offered() {
        let release: Release = serde_json::from_str(
            r#"{"tag_name":"v1.0.0","assets":[{"name":"a","browser_download_url":"u","digest":"sha256:ff"},
                {"name":"b","browser_download_url":"u","digest":null}]}"#,
        )
        .unwrap();
        assert_eq!(release.asset("a").unwrap(), ("u".into(), "ff".into()));
        assert!(release.asset("b").is_err());
    }
}
