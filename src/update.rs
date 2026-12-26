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
    tools::{fetch_verified, make_executable},
    util::{Cancel, Error, Result, http_get, read_json},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const REPOSITORY: &str = "cristonj/MusicDownloader";
const ASSET: &str = if cfg!(windows) {
    "MusicDownloader-Windows.exe"
} else if cfg!(target_os = "macos") {
    "MusicDownloader-Mac"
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
    let new = PROGRAM.with_extension("new");
    fetch_verified(&url, &sha256, &new, cancel, &|_| {})?;
    make_executable(&new)?;
    replace(&new, &PROGRAM)?;
    Ok(Some(release.tag_name.trim_start_matches('v').into()))
}
/// A running program can't be overwritten on Windows, but it can be renamed.
pub fn replace(new: &Path, target: &Path) -> Result<()> {
    let old = target.with_extension("old");
    let _ = fs::remove_file(&old);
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
    let _ = fs::remove_file(PROGRAM.with_extension("old"));
    let _ = fs::remove_file(PROGRAM.with_extension("new"));
}
pub fn start(program: &Path) -> Result<()> {
    Command::new(program).spawn()?;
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
