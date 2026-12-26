//! Opens an installed Edge or Chrome to sign in to a service on its own site,
//! and reads the session that leaves in the app's own browser profile.
use std::{
    fs,
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Child, Stdio},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use crate::{
    tools,
    util::{Cancel, Error, Kind, Result, command, http_get, kill_tree, read_json},
};

fn installed() -> Option<PathBuf> {
    let paths: Vec<PathBuf> = if cfg!(windows) {
        ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"]
            .iter()
            .filter_map(|name| std::env::var_os(name).map(PathBuf::from))
            .flat_map(|root| {
                [
                    root.join(r"Microsoft\Edge\Application\msedge.exe"),
                    root.join(r"Google\Chrome\Application\chrome.exe"),
                ]
            })
            .collect()
    } else if cfg!(target_os = "macos") {
        [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ]
        .map(PathBuf::from)
        .into()
    } else {
        [
            "/usr/bin/google-chrome",
            "/usr/bin/microsoft-edge",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/snap/bin/chromium",
        ]
        .map(PathBuf::from)
        .into()
    };
    paths.into_iter().find(|path| path.exists())
}
pub fn available() -> bool {
    installed().is_some()
}
fn required() -> Result<PathBuf> {
    installed().ok_or_else(|| Error::other("This needs Microsoft Edge or Google Chrome installed."))
}

struct Headless {
    child: Child,
    port: u16,
}
impl Drop for Headless {
    fn drop(&mut self) {
        kill_tree(&mut self.child);
    }
}
impl Headless {
    fn start(profile: &Path, cancel: &Cancel) -> Result<Self> {
        let port_file = profile.join("DevToolsActivePort");
        let _ = fs::remove_file(&port_file);
        let mut start = command(&required()?);
        start
            .arg(format!("--user-data-dir={}", profile.display()))
            .args([
                "--headless=new",
                "--remote-debugging-port=0",
                "--no-first-run",
                "--no-default-browser-check",
                "--disable-extensions",
                "--disable-sync",
                "--window-size=1400,1000",
                "about:blank",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut browser = Self { child: start.spawn()?, port: 0 };
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            cancel.sleep(Duration::from_millis(100))?;
            let port = fs::read_to_string(&port_file).ok().and_then(|text| text.lines().next()?.parse().ok());
            if let Some(port) = port {
                browser.port = port;
                return Ok(browser);
            }
        }
        Err(Error::retry("The browser did not start. Close any open sign-in window, then try again."))
    }
    fn connect(&self, target: &str) -> Result<Commands> {
        let broken = || Error::retry("The browser stopped responding. Try again.");
        let stream = TcpStream::connect(("127.0.0.1", self.port)).map_err(|_| broken())?;
        stream.set_read_timeout(Some(Duration::from_secs(8)))?;
        stream.set_write_timeout(Some(Duration::from_secs(8)))?;
        let (socket, _) = tungstenite::client(target, stream).map_err(|_| broken())?;
        Ok(Commands { socket, next: 0 })
    }
    fn json(&self, path: &str) -> Result<Value> {
        let url = format!("http://127.0.0.1:{}/json/{path}", self.port);
        read_json(http_get(&url, &[], Some(Duration::from_secs(5)))?)
            .ok_or_else(|| Error::retry("The browser stopped responding. Try again."))
    }
    fn browser(&self) -> Result<Commands> {
        self.connect(self.json("version")?["webSocketDebuggerUrl"].as_str().unwrap_or(""))
    }
}
struct Commands {
    socket: WebSocket<TcpStream>,
    next: u64,
}
impl Commands {
    /// The socket's own timeout means a browser that stops answering fails the
    /// request instead of holding up everything queued behind it.
    fn send(&mut self, method: &str, params: Value) -> Result<Value> {
        let broken = || Error::retry("The browser stopped responding. Try again.");
        self.next += 1;
        let message = json!({ "id": self.next, "method": method, "params": params });
        self.socket.send(Message::text(message.to_string())).map_err(|_| broken())?;
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let message = self.socket.read().map_err(|_| broken())?;
            let Message::Text(text) = message else { continue };
            let mut answer: Value = serde_json::from_str(text.as_str()).unwrap_or_default();
            if answer["id"] == self.next {
                return Ok(answer["result"].take());
            }
        }
        Err(broken())
    }
}

/// A sign-in window's profile: separate from the listener's own browsing and
/// from other services, and opened by nothing but this app.
fn sign_in_profile(service: &str) -> PathBuf {
    tools::home().join("sign-in").join(service)
}
pub fn open_sign_in(service: &str, url: &str, cancel: &Cancel) -> Result<()> {
    let profile = sign_in_profile(service);
    fs::create_dir_all(&profile)?;
    // An ordinary window with no remote control attached. Only this app's
    // later, separate read of its own profile uses the debugging interface.
    let mut window = command(&required()?)
        .arg(format!("--user-data-dir={}", profile.display()))
        .args(["--no-first-run", "--no-default-browser-check", "--disable-background-mode", "--new-window", url])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    loop {
        if window.try_wait()?.is_some() {
            // Cookies reach the disk as the last process exits.
            return cancel.sleep(Duration::from_millis(500));
        }
        if cancel.sleep(Duration::from_millis(200)).is_err() {
            kill_tree(&mut window);
            return Err(Error::cancelled());
        }
    }
}
pub fn forget_sign_in(service: &str) -> Result<()> {
    let profile = sign_in_profile(service);
    // The browser can hold its files for a moment after it closes.
    for _ in 0..10 {
        if !profile.exists() || fs::remove_dir_all(&profile).is_ok() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    Err(Error::other(format!(
        "Some sign-in files are still in use. Restart the app, then delete {}.",
        profile.display()
    )))
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub expires: f64,
    pub http_only: bool,
    pub secure: bool,
}
pub fn saved_cookies(service: &str, cancel: &Cancel) -> Result<Vec<Cookie>> {
    cookies_in(&sign_in_profile(service), cancel)
}
fn cookies_in(profile: &Path, cancel: &Cancel) -> Result<Vec<Cookie>> {
    let browser = Headless::start(profile, cancel)?;
    let mut commands = browser.browser()?;
    let mut answer = commands.send("Storage.getCookies", json!({}))?;
    // Closing properly lets the profile save anything it renewed.
    let _ = commands.send("Browser.close", json!({}));
    let _ = cancel.sleep(Duration::from_millis(300));
    serde_json::from_value(answer["cookies"].take())
        .map_err(|_| Error::new(Kind::Account, "The sign-in window's session could not be read."))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Uses an installed browser and its own throwaway profile, never a real one.
    #[test]
    #[ignore = "needs a browser"]
    fn cookies_survive_between_runs_of_a_profile() {
        let profile = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        {
            let browser = Headless::start(profile.path(), &cancel).unwrap();
            let mut commands = browser.browser().unwrap();
            commands
                .send(
                    "Storage.setCookies",
                    json!({ "cookies": [{
                    "name": "oauth_token", "value": "fixture", "domain": ".soundcloud.com", "path": "/",
                    "secure": true, "httpOnly": true, "expires": 1900000000 }] }),
                )
                .unwrap();
            commands.send("Browser.close", json!({})).unwrap();
            cancel.sleep(Duration::from_secs(2)).unwrap();
        }
        let cookies = cookies_in(profile.path(), &cancel).unwrap();
        let found = cookies.iter().find(|cookie| cookie.name == "oauth_token").expect("saved cookie");
        assert_eq!((found.value.as_str(), found.http_only), ("fixture", true));
    }
}
