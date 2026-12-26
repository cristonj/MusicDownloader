//! Errors, cancellation, HTTP, and child processes shared by every module.
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Condvar, LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use ureq::http::Response;

use crate::activity;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Cancelled,
    /// Worth another attempt: a busy source, a dead link, a dropped transfer.
    Retry,
    /// The source only serves this upload protected.
    Drm,
    /// Needs a signed-in session, or the chosen session could not be read.
    Account,
    Other,
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
}
impl Error {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into() }
    }
    pub fn other(message: impl Into<String>) -> Self {
        Self::new(Kind::Other, message)
    }
    pub fn retry(message: impl Into<String>) -> Self {
        Self::new(Kind::Retry, message)
    }
    pub fn cancelled() -> Self {
        Self::new(Kind::Cancelled, "Cancelled.")
    }
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::other(match error.kind() {
            std::io::ErrorKind::StorageFull => "The disk is full.".into(),
            std::io::ErrorKind::PermissionDenied => {
                "This folder can't be written to. Choose another one in Settings.".into()
            }
            _ => format!("A file could not be read or written: {error}"),
        })
    }
}
pub type Result<T> = std::result::Result<T, Error>;

/// Cancels every operation holding a clone of it.
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);
impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() { Err(Error::cancelled()) } else { Ok(()) }
    }
    pub fn sleep(&self, time: Duration) -> Result<()> {
        let until = Instant::now() + time;
        while Instant::now() < until {
            self.check()?;
            thread::sleep((until - Instant::now()).min(Duration::from_millis(50)));
        }
        self.check()
    }
}

/// A panicking worker must not take the rest of the app down with its lock.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Caps how many of one expensive thing run at once.
pub struct Slots {
    free: Mutex<usize>,
    wake: Condvar,
}
pub struct Slot<'a>(&'a Slots);
impl Slots {
    pub const fn new(count: usize) -> Self {
        Self { free: Mutex::new(count), wake: Condvar::new() }
    }
    pub fn take(&self, cancel: &Cancel) -> Result<Slot<'_>> {
        let mut free = lock(&self.free);
        while *free == 0 {
            cancel.check()?;
            free = self
                .wake
                .wait_timeout(free, Duration::from_millis(100))
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .0;
        }
        cancel.check()?;
        *free -= 1;
        Ok(Slot(self))
    }
}
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        *lock(&self.0.free) += 1;
        self.0.wake.notify_one();
    }
}

/// Replaces a file in one step, so a crash leaves either the old or the new.
pub fn write_whole(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(path.parent().unwrap_or(path))?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Runs `work` over every item on a few threads, keeping the items' order.
pub fn parallel<T: Sync, R: Send>(items: &[T], threads: usize, work: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let about = activity::about();
    let results: Mutex<Vec<Option<R>>> = Mutex::new((0..items.len()).map(|_| None).collect());
    thread::scope(|scope| {
        for _ in 0..threads.min(items.len()) {
            scope.spawn(|| {
                activity::during(about.clone(), || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else { break };
                        let result = work(index, item);
                        lock(&results)[index] = Some(result);
                    }
                });
            });
        }
    });
    let results = results.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
    results.into_iter().flatten().collect()
}

pub type Body = Response<ureq::Body>;
static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .build()
        .into()
});
fn unreachable(error: ureq::Error) -> Error {
    Error::retry(match error {
        ureq::Error::Timeout(_) => "The service took too long to answer. Try again.",
        _ => "The service could not be reached. Check your connection.",
    })
}
/// Redirects are followed; the final address is on the response.
pub fn http_get(url: &str, headers: &[(&str, &str)], timeout: Option<Duration>) -> Result<Body> {
    let mut request = AGENT.get(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.config().timeout_global(timeout).build().call().map_err(unreachable)
}
pub fn http_post(url: &str, body: &serde_json::Value) -> Result<Body> {
    let request = AGENT.post(url).header("Content-Type", "application/json");
    request.config().timeout_global(Some(Duration::from_secs(12))).build().send(body.to_string()).map_err(unreachable)
}
pub fn read_text(response: Body) -> Result<String> {
    response
        .into_body()
        .into_with_config()
        .limit(32 * 1024 * 1024)
        .lossy_utf8(true)
        .read_to_string()
        .map_err(|_| Error::retry("The service's answer was interrupted. Try again."))
}
pub fn read_json<T: serde::de::DeserializeOwned>(response: Body) -> Option<T> {
    serde_json::from_str(&read_text(response).ok()?).ok()
}
/// Under this many bytes a second, a new connection is worth trying.
const CRAWL: u64 = 48 * 1024;
const PATIENCE: Duration = Duration::from_secs(10);
/// Streams a response to a file, reporting (received, total). A connection that
/// drops or slows to a crawl is replaced by one that carries on from there.
pub fn save_body(
    response: Body,
    url: &str,
    path: &Path,
    cancel: &Cancel,
    mut progress: impl FnMut(u64, Option<u64>),
) -> Result<u64> {
    let length = |response: &Body| response.headers().get("content-length")?.to_str().ok()?.parse::<u64>().ok();
    // A compressed answer's length says nothing about what comes out of it.
    let packed = response.headers().contains_key("content-encoding");
    let total = length(&response).filter(|_| !packed);
    let mut reader = response.into_body().into_reader();
    let mut file = std::fs::File::create(path)?;
    let mut buffer = vec![0; 128 * 1024];
    let (mut received, mut again) = (0, 3);
    let (mut since, mut then) = (Instant::now(), 0);
    loop {
        cancel.check()?;
        let read = reader.read(&mut buffer);
        let whole = total.is_none_or(|total| received >= total);
        let crawling = since.elapsed() > PATIENCE && {
            let slow = received - then < CRAWL * since.elapsed().as_secs();
            (since, then) = (Instant::now(), received);
            slow
        };
        let lost = !matches!(read, Ok(1..));
        match read {
            Ok(0) if whole => break,
            Ok(count) if count > 0 => {
                file.write_all(&buffer[..count])?;
                received += count as u64;
                progress(received, total);
                if total.is_some_and(|total| received >= total) {
                    break;
                }
                // Without a length there is no telling where to carry on from.
                if !crawling || again == 0 || total.is_none() {
                    continue;
                }
            }
            _ if again == 0 || total.is_none() => return Err(Error::retry("The transfer was interrupted. Try again.")),
            _ => {}
        }
        again -= 1;
        // Only a server that agrees to continue can: anything else would start over.
        let range = format!("bytes={received}-");
        let rest = http_get(url, &[("Range", &range), ("Accept-Encoding", "identity")], None);
        if let Ok(rest) = rest
            && rest.status().as_u16() == 206
            && total.is_some_and(|total| length(&rest) == total.checked_sub(received))
        {
            reader = rest.into_body().into_reader();
            (since, then) = (Instant::now(), received);
        } else if lost {
            return Err(Error::retry("The transfer was interrupted. Try again."));
        }
    }
    file.flush()?;
    Ok(received)
}

/// A command with no console window, in a group that can be stopped as one.
pub fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    command
}
/// yt-dlp unpacks itself and runs as a child of its own launcher, so stopping
/// only the process we started would leave the real one downloading.
pub fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    let _ = command(Path::new("taskkill"))
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(unix)]
    let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", child.id())]).stderr(Stdio::null()).status();
    let _ = child.kill();
    let _ = child.wait();
}
pub struct Output {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: String,
}
static RUNNING: AtomicUsize = AtomicUsize::new(0);
/// Work that must stop or tidy up before the app closes, chiefly child processes.
pub fn running() -> usize {
    RUNNING.load(Ordering::Relaxed)
}
pub struct Running;
impl Running {
    pub fn new() -> Self {
        RUNNING.fetch_add(1, Ordering::Relaxed);
        Self
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::Relaxed);
    }
}
const MAX_LOG: usize = 512 * 1024;
/// Runs to completion, handing each finished stdout line to `line`. A line it
/// returns true for is consumed; the rest are kept as output.
pub fn run(
    mut command: Command,
    cancel: &Cancel,
    timeout: Option<Duration>,
    line: impl Fn(&str) -> bool + Sync,
) -> Result<Output> {
    cancel.check()?;
    let _running = Running::new();
    let mut child = command.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let out = child.stdout.take().expect("piped");
    let err = child.stderr.take().expect("piped");
    thread::scope(|scope| {
        let line = &line;
        let read_out = scope.spawn(move || {
            let mut kept = Vec::new();
            let mut reader = BufReader::new(out);
            loop {
                let mut bytes = Vec::new();
                match reader.read_until(b'\n', &mut bytes) {
                    Ok(0) | Err(_) => break kept,
                    Ok(_) => {
                        // A whole playlist arrives as one very long line.
                        if bytes.len() > 4096 || !line(String::from_utf8_lossy(&bytes).trim()) {
                            kept.extend(bytes);
                        }
                    }
                }
            }
        });
        let read_err = scope.spawn(move || {
            let mut log = Vec::new();
            let mut reader = BufReader::new(err);
            let mut chunk = [0; 8192];
            while let Ok(count) = reader.read(&mut chunk) {
                if count == 0 {
                    break;
                }
                log.extend(&chunk[..count]);
                // The end of a log holds its verdict; the start describes the
                // input. Drop only the middle of a runaway one.
                if log.len() > MAX_LOG * 2 {
                    let tail = log.split_off(log.len() - MAX_LOG / 2);
                    log.truncate(MAX_LOG / 2);
                    log.extend(tail);
                }
            }
            String::from_utf8_lossy(&log).into_owned()
        });
        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break Ok(status);
            }
            if cancel.is_cancelled() {
                kill_tree(&mut child);
                break Err(Error::cancelled());
            }
            if timeout.is_some_and(|limit| started.elapsed() > limit) {
                kill_tree(&mut child);
                break Err(Error::retry("This source took too long. Try again."));
            }
            thread::sleep(Duration::from_millis(20));
        };
        let stdout = read_out.join().unwrap_or_default();
        let stderr = read_err.join().unwrap_or_default();
        Ok(Output { status: status?, stdout, stderr })
    })
}

pub fn clip(value: &str, chars: usize) -> String {
    value.chars().take(chars).collect()
}
/// `encodeURIComponent`, for query values and path segments.
pub fn encode(value: &str) -> String {
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
    const KEEP: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
    utf8_percent_encode(value, KEEP).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_dropped_transfer_carries_on_where_it_stopped() {
        use std::io::{BufRead, BufReader};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/song", server.local_addr().unwrap());
        std::thread::spawn(move || {
            for answer in
                ["200 OK\r\nContent-Length: 10\r\n\r\nabcd", "206 Partial Content\r\nContent-Length: 6\r\n\r\nefghij"]
            {
                let (mut stream, _) = server.accept().unwrap();
                let asked: Vec<String> = BufReader::new(&stream)
                    .lines()
                    .map_while(|line| line.ok().filter(|line| !line.is_empty()))
                    .collect();
                let resumes = asked.iter().any(|line| line.eq_ignore_ascii_case("range: bytes=4-"));
                assert_eq!(resumes, answer.starts_with("206"));
                write!(stream, "HTTP/1.1 {answer}").unwrap();
            }
        });
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("song");
        let saved = save_body(http_get(&url, &[], None).unwrap(), &url, &path, &Cancel::default(), |_, _| {}).unwrap();
        assert_eq!((saved, std::fs::read(&path).unwrap().as_slice()), (10, b"abcdefghij".as_slice()));
    }
    #[test]
    fn parallel_keeps_order() {
        let items: Vec<usize> = (0..50).collect();
        assert_eq!(parallel(&items, 7, |_, x| x * 2), (0..50).map(|x| x * 2).collect::<Vec<_>>());
    }
    #[test]
    fn a_cancelled_child_stops_promptly() {
        let mut slow = command(Path::new(if cfg!(windows) { "ping" } else { "sleep" }));
        if cfg!(windows) {
            slow.args(["-n", "30", "127.0.0.1"]);
        } else {
            slow.arg("30");
        }
        let cancel = Cancel::default();
        let other = cancel.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            other.cancel();
        });
        let started = Instant::now();
        let error = run(slow, &cancel, None, |_| false).err().unwrap();
        assert_eq!(error.kind, Kind::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
