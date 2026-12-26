//! One running copy per settings folder, since two would overwrite each
//! other's files. A second one hands over what it was asked to open and closes.
use std::{
    fs::File,
    hash::{BuildHasher, Hasher, RandomState},
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    tools,
    util::{Cancel, Result, write_whole},
};

/// Holds the folder until dropped, or until this program ends in any way.
pub struct Instance {
    _lock: Option<File>,
    /// Where later copies can reach this one, and proof that they read it here.
    door: Option<(TcpListener, String)>,
    closing: Cancel,
}
#[derive(Serialize, Deserialize)]
struct Address {
    port: u16,
    secret: String,
}
#[derive(Serialize, Deserialize)]
struct Request {
    secret: String,
    inputs: Vec<String>,
}
fn address_file() -> PathBuf {
    tools::home().join("running.json")
}
/// None while another copy has the folder.
pub fn hold() -> Option<Instance> {
    // A folder that can't be written to fails later, where it can be explained.
    let file = File::options().create(true).truncate(false).write(true).open(tools::folder("").join("lock"));
    let Ok(lock) = file else { return Some(Instance { _lock: None, door: None, closing: Cancel::default() }) };
    lock.try_lock().ok()?;
    let door = TcpListener::bind(("127.0.0.1", 0)).ok().and_then(|listener| {
        // Each hasher starts from the system's own randomness.
        let word = || RandomState::new().build_hasher().finish();
        let secret = format!("{:x}{:x}", word(), word());
        let address = Address { port: listener.local_addr().ok()?.port(), secret: secret.clone() };
        write_whole(&address_file(), &serde_json::to_vec(&address).ok()?).ok()?;
        Some((listener, secret))
    });
    Some(Instance { _lock: Some(lock), door, closing: Cancel::default() })
}
/// This copy's hold, or None once a running one has taken over the inputs.
pub fn start(inputs: &[String]) -> Option<Instance> {
    // Long enough for a copy that is just closing to finish.
    for _ in 0..25 {
        if let Some(instance) = hold() {
            return Some(instance);
        }
        if hand_over(inputs).is_some() {
            return None;
        }
        let _ = Cancel::default().sleep(Duration::from_millis(200));
    }
    rfd::MessageDialog::new()
        .set_title("MusicDownloader")
        .set_description("MusicDownloader is already open but isn't answering. Close it, then try again.")
        .show();
    None
}
fn hand_over(inputs: &[String]) -> Option<()> {
    let address: Address = serde_json::from_slice(&std::fs::read(address_file()).ok()?).ok()?;
    let inputs = inputs.iter().map(|input| match std::path::absolute(input) {
        // The other copy may have started in another folder.
        Ok(path) if Path::new(input).exists() => path.to_string_lossy().into_owned(),
        _ => input.clone(),
    });
    let request = Request { secret: address.secret, inputs: inputs.collect() };
    let mut stream = TcpStream::connect(("127.0.0.1", address.port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    stream.write_all(&serde_json::to_vec(&request).ok()?).ok()?;
    stream.shutdown(std::net::Shutdown::Write).ok()?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).ok()?;
    (answer == "ok").then_some(())
}
impl Instance {
    pub fn close(&self) {
        self.closing.cancel();
    }
    /// Passes on what later copies were asked to open.
    pub fn listen(&mut self, open: impl Fn(Vec<String>) + Send + 'static) {
        let Some((listener, secret)) = self.door.take() else { return };
        let closing = self.closing.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                // A copy that is turned away waits for this one to finish closing.
                if !closing.is_cancelled() {
                    let _ = answer(stream, &secret, &open);
                }
            }
        });
    }
}
fn answer(mut stream: TcpStream, secret: &str, open: &impl Fn(Vec<String>)) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut body = Vec::new();
    (&stream).take(1 << 20).read_to_end(&mut body)?;
    if let Ok(request) = serde_json::from_slice::<Request>(&body)
        && request.secret == secret
    {
        open(request.inputs);
        stream.write_all(b"ok")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_copy_that_knows_the_secret_is_heard() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (sender, heard) = std::sync::mpsc::channel();
        Instance { _lock: None, door: Some((listener, "right".into())), closing: Cancel::default() }.listen(
            move |inputs| {
                sender.send(inputs).unwrap();
            },
        );
        let ask = |secret: &str| {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let request = Request { secret: secret.into(), inputs: vec![secret.into()] };
            stream.write_all(&serde_json::to_vec(&request).unwrap()).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).unwrap();
            answer
        };
        assert_eq!((ask("wrong"), ask("right")), (String::new(), "ok".into()));
        assert_eq!(heard.try_iter().collect::<Vec<_>>(), [["right"]]);
    }
}
