//! Optional signed-in sessions for YouTube Music and SoundCloud subscribers.
//! Sessions never leave this computer, and only ever go to their own service.
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::{
    browser, tools,
    util::{Cancel, Error, Kind, Result, lock, write_whole},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    YouTube,
    SoundCloud,
}
impl Service {
    pub const ALL: [Self; 2] = [Self::YouTube, Self::SoundCloud];
    pub fn name(self) -> &'static str {
        match self {
            Self::YouTube => "YouTube Music",
            Self::SoundCloud => "SoundCloud",
        }
    }
    pub fn plan(self) -> &'static str {
        match self {
            Self::YouTube => {
                "Music Premium has higher-bitrate audio on some tracks. YouTube's terms allow downloads only in its own apps, so using this may put the account at risk."
            }
            Self::SoundCloud => {
                "Lets you save the original file where an artist offers it, which SoundCloud allows. Go+ adds higher-quality audio, which its terms only let you stream."
            }
        }
    }
    pub fn sign_in_url(self) -> &'static str {
        match self {
            Self::YouTube => {
                "https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F"
            }
            Self::SoundCloud => "https://soundcloud.com/signin",
        }
    }
    /// Its name in files.
    fn key(self) -> &'static str {
        match self {
            Self::YouTube => "youtube",
            Self::SoundCloud => "soundcloud",
        }
    }
    fn domain(self) -> &'static str {
        match self {
            Self::YouTube => "youtube.com",
            Self::SoundCloud => "soundcloud.com",
        }
    }
    /// Cookies the service sets only for a signed-in listener.
    fn signed_in(self, cookies: &[browser::Cookie]) -> bool {
        let names: &[&str] = match self {
            Self::YouTube => &["LOGIN_INFO", "__Secure-3PAPISID", "SAPISID"],
            Self::SoundCloud => &["oauth_token"],
        };
        cookies.iter().any(|cookie| names.contains(&cookie.name.as_str()) && !cookie.value.is_empty())
    }
    fn for_url(url: &str) -> Option<Self> {
        if url.starts_with("ytsearch") {
            return Some(Self::YouTube);
        }
        if url.starts_with("scsearch") {
            return Some(Self::SoundCloud);
        }
        match crate::model::provider_for(&url::Url::parse(url).ok()?) {
            crate::model::Provider::YouTube => Some(Self::YouTube),
            crate::model::Provider::SoundCloud => Some(Self::SoundCloud),
            _ => None,
        }
    }
}
/// Where a session comes from: this app's own sign-in window, or a browser
/// whose cookie store yt-dlp can still read (Firefox, chiefly).
pub const APP_WINDOW: &str = "app";
pub const BROWSERS: [(&str, &str); 4] =
    [("firefox", "Firefox"), ("brave", "Brave"), ("chromium", "Chromium"), ("safari", "Safari")];

pub type Accounts = HashMap<Service, String>;
fn file() -> PathBuf {
    tools::home().join("accounts.json")
}
struct Jar {
    text: String,
    read: Instant,
}
#[derive(Default)]
struct State {
    accounts: Accounts,
    jars: HashMap<Service, Jar>,
    revision: u64,
}
/// Held while a sign-in window's profile is read or removed.
static READING: Mutex<()> = Mutex::new(());
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
    let saved: HashMap<String, String> =
        fs::read(file()).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let accounts = Service::ALL
        .into_iter()
        .filter_map(|service| {
            let source = saved.get(service.key())?;
            (source == APP_WINDOW || BROWSERS.iter().any(|(id, _)| id == source)).then(|| (service, source.clone()))
        })
        .collect();
    Mutex::new(State { accounts, ..State::default() })
});
pub fn current() -> Accounts {
    lock(&STATE).accounts.clone()
}
/// Changes with every sign-in or sign-out, so cached lookups never outlive one.
pub fn revision() -> u64 {
    lock(&STATE).revision
}
fn set(service: Service, source: Option<&str>, jar: Option<Jar>) -> Result<()> {
    let mut state = lock(&STATE);
    let mut accounts = state.accounts.clone();
    match source {
        Some(source) => accounts.insert(service, source.into()),
        None => accounts.remove(&service),
    };
    // What is shown should never differ from what the next start will read.
    write_whole(&file(), &serde_json::to_vec(&accounts).unwrap_or_default())?;
    state.accounts = accounts;
    match jar {
        Some(jar) => state.jars.insert(service, jar),
        None => state.jars.remove(&service),
    };
    state.revision += 1;
    Ok(())
}

fn jar_from(service: Service, cookies: &[browser::Cookie]) -> Jar {
    let domain = service.domain();
    let mut text = String::from("# Netscape HTTP Cookie File\n");
    for cookie in cookies {
        let host = cookie.domain.trim_start_matches('.');
        if host != domain && !host.ends_with(&format!(".{domain}")) {
            continue;
        }
        // A tab or newline would let one cookie write another line.
        if [&cookie.name, &cookie.value, &cookie.path, &cookie.domain]
            .iter()
            .any(|x| x.contains(|c: char| c.is_control()))
        {
            continue;
        }
        let flag = |value: bool| if value { "TRUE" } else { "FALSE" };
        text += &format!(
            "{}{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            if cookie.http_only { "#HttpOnly_" } else { "" },
            cookie.domain,
            flag(cookie.domain.starts_with('.')),
            cookie.path,
            flag(cookie.secure),
            cookie.expires.max(0.0) as u64,
            cookie.name,
            cookie.value,
        );
    }
    Jar { text, read: Instant::now() }
}
/// Opens the service's own site in a private browser window and waits for the
/// listener to sign in and close it. The password never passes through here.
pub fn sign_in(service: Service, cancel: &Cancel) -> Result<()> {
    let result = finish_sign_in(service, cancel);
    if result.is_err() {
        // Half a sign-in is of no use, and shouldn't stay on the disk.
        browser::forget_sign_in(service.key())?;
    }
    result
}
fn finish_sign_in(service: Service, cancel: &Cancel) -> Result<()> {
    browser::open_sign_in(service.key(), service.sign_in_url(), cancel)?;
    let cookies = browser::saved_cookies(service.key(), cancel)?;
    if !service.signed_in(&cookies) {
        return Err(Error::new(
            Kind::Account,
            format!(
                "You weren't signed in to {} when the window closed. Try again and finish signing in first.",
                service.name()
            ),
        ));
    }
    set(service, Some(APP_WINDOW), Some(jar_from(service, &cookies)))
}
pub fn use_browser(service: Service, name: &str, cancel: &Cancel) -> Result<()> {
    let previous = current().get(&service).cloned();
    set(service, Some(name), None)?;
    // Reading anything proves the session can be opened.
    let probe = match service {
        Service::YouTube => "https://www.youtube.com/feed/history",
        Service::SoundCloud => "scsearch1:music",
    };
    if let Err(error) = crate::extractor::extract(probe, true, cancel) {
        // A session that can't be read would break every later download.
        set(service, previous.as_deref(), None)?;
        return Err(error);
    }
    Ok(())
}
pub fn sign_out(service: Service) -> Result<()> {
    // The session goes even if the note of it can't be changed.
    let _reading = lock(&READING);
    {
        let mut state = lock(&STATE);
        state.jars.remove(&service);
        state.revision += 1;
    }
    let forgotten = browser::forget_sign_in(service.key());
    set(service, None, None).and(forgotten)
}

/// yt-dlp's arguments for the account a link belongs to, if one is connected.
/// yt-dlp writes back to its cookie file, so each run gets its own copy.
pub fn arguments(url: &str, work: &Path, cancel: &Cancel) -> Result<Vec<String>> {
    let Some(service) = Service::for_url(url) else { return Ok(Vec::new()) };
    // Asked only once no sign-out is under way, which could be ending this one.
    let _reading = lock(&READING);
    let Some(source) = current().remove(&service) else { return Ok(Vec::new()) };
    if source != APP_WINDOW {
        return Ok(vec!["--cookies-from-browser".into(), source]);
    }
    let fresh = lock(&STATE)
        .jars
        .get(&service)
        .filter(|jar| jar.read.elapsed() < Duration::from_secs(30 * 60))
        .map(|jar| jar.text.clone());
    let text = match fresh {
        Some(text) => text,
        None => {
            let before = revision();
            let cookies = browser::saved_cookies(service.key(), cancel)?;
            if !service.signed_in(&cookies) {
                return Err(Error::new(
                    Kind::Account,
                    format!("Your {} sign-in has expired. Open Accounts to sign in again.", service.name()),
                ));
            }
            let jar = jar_from(service, &cookies);
            let text = jar.text.clone();
            let mut state = lock(&STATE);
            if state.revision == before {
                state.jars.insert(service, jar);
            }
            text
        }
    };
    let path = work.join("session.txt");
    write_whole(&path, text.as_bytes())?;
    Ok(vec!["--cookies".into(), path.to_string_lossy().into_owned()])
}
pub fn connected(url: &str) -> bool {
    Service::for_url(url).is_some_and(|service| current().contains_key(&service))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_jar_holds_only_its_own_service() {
        let cookie = |name: &str, value: &str, domain: &str| browser::Cookie {
            name: name.into(),
            value: value.into(),
            domain: domain.into(),
            path: "/".into(),
            expires: 1900000000.5,
            http_only: name == "LOGIN_INFO",
            secure: true,
        };
        let cookies = [
            cookie("LOGIN_INFO", "a", ".youtube.com"),
            cookie("other", "b", ".google.com"),
            cookie("fake", "c", ".notyoutube.com"),
            cookie("bad", "x\n.youtube.com\tTRUE", ".youtube.com"),
        ];
        assert_eq!(
            jar_from(Service::YouTube, &cookies).text,
            "# Netscape HTTP Cookie File\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1900000000\tLOGIN_INFO\ta\n"
        );
        assert!(Service::YouTube.signed_in(&cookies));
        assert!(!Service::SoundCloud.signed_in(&cookies));
    }
    #[test]
    fn sessions_go_only_to_their_service() {
        assert_eq!(Service::for_url("https://www.youtube.com/watch?v=x"), Some(Service::YouTube));
        assert_eq!(Service::for_url("scsearch4:x"), Some(Service::SoundCloud));
        assert_eq!(Service::for_url("https://a.bandcamp.com/track/x"), None);
        assert_eq!(Service::for_url("https://youtube.com.evil.io/"), None);
    }
}
