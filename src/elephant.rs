//! The connection to the data provider service, relephant or the Go
//! elephant it rewrites (same protocol): a main socket for queries,
//! activations and provider state, one subscribed to `menus` events and, if
//! the service has the provider, one subscribed to `bluetooth` events. Each
//! is read by its own thread; what arrives is passed to the UI thread as
//! [`Msg`]s.

use crate::proto::{self, Item};
use std::io::{BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub enum Msg {
    /// No socket exists yet: the service isn't running (sent once).
    Waiting,
    Connected,
    /// Code 0: a query result.
    Item(Item),
    /// Code 1: an item changed (or `%DELETE%`).
    Update(Item),
    /// Code 2: an activation finished.
    Activated,
    /// Code 3: a provider's actions.
    ProviderState {
        actions: Vec<String>,
    },
    /// Code 254: no results.
    Clear,
    /// Code 255: the query is complete.
    QueryDone,
    /// A `menus:<name>` event: open that menu.
    Menu(String),
    Bluetooth(String),
}

/// A data provider service rwalker can talk to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Service {
    /// The binary, and the name of its socket dir and socket.
    pub name: &'static str,
}

pub const RELEPHANT: Service = Service { name: "relephant" };
pub const ELEPHANT: Service = Service { name: "elephant" };
/// In order of preference: relephant, else the Go elephant.
pub const SERVICES: [Service; 2] = [RELEPHANT, ELEPHANT];

impl Service {
    /// `$XDG_RUNTIME_DIR/<name>/<name>.sock`.
    pub fn socket_path(self) -> PathBuf {
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        self.socket_in(&dir)
    }

    fn socket_in(self, runtime_dir: &std::path::Path) -> PathBuf {
        runtime_dir
            .join(self.name)
            .join(format!("{}.sock", self.name))
    }

    /// Whether the binary is in `PATH`.
    pub fn installed(self) -> bool {
        let Some(path) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path).any(|dir| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(dir.join(self.name))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    }

    fn running(self) -> bool {
        self.socket_path().exists()
    }
}

/// The installed services, in order of preference.
pub fn installed() -> Vec<Service> {
    SERVICES.into_iter().filter(|s| s.installed()).collect()
}

/// Of `candidates`: the first that is running (its socket exists), else the
/// first one. So a running Go elephant is used even with relephant
/// installed, and relephant is waited for if neither runs.
fn choose(candidates: &[Service], running: impl Fn(Service) -> bool) -> Option<Service> {
    candidates
        .iter()
        .copied()
        .find(|&s| running(s))
        .or(candidates.first().copied())
}

/// The service to use now: see [`choose`].
pub fn detect() -> Option<Service> {
    choose(&installed(), Service::running)
}

/// Sends messages to the UI thread and wakes it.
#[derive(Clone)]
pub struct Post {
    pub tx: Sender<crate::app::Msg>,
    pub waker: vkui::Waker,
}

impl Post {
    pub fn send(&self, msg: crate::app::Msg) {
        if self.tx.send(msg).is_ok() {
            self.waker.wake();
        }
    }
    fn elephant(&self, msg: Msg) {
        self.send(crate::app::Msg::Elephant(msg));
    }
}

#[derive(Clone)]
pub struct Elephant {
    conn: Arc<Mutex<Option<UnixStream>>>,
    connecting: Arc<AtomicBool>,
    /// Bumped on every connection, so listeners of an old one stop.
    generation: Arc<Mutex<u64>>,
    /// Subscribe to bluetooth events too (elephant has the provider).
    bluetooth: Arc<AtomicBool>,
    post: Post,
    debug: bool,
}

impl Elephant {
    pub fn new(post: Post, debug: bool) -> Elephant {
        Elephant {
            conn: Arc::new(Mutex::new(None)),
            connecting: Arc::new(AtomicBool::new(false)),
            generation: Arc::new(Mutex::new(0)),
            bluetooth: Arc::new(AtomicBool::new(false)),
            post,
            debug,
        }
    }

    pub fn set_bluetooth(&self, on: bool) {
        self.bluetooth.store(on, Ordering::SeqCst);
    }

    pub fn is_connected(&self) -> bool {
        self.conn.lock().unwrap().is_some()
    }

    /// Connects in the background (no-op while connecting or connected).
    pub fn connect(&self) {
        if self.is_connected() || self.connecting.swap(true, Ordering::SeqCst) {
            return;
        }
        let this = self.clone();
        std::thread::spawn(move || {
            this.run_connect();
            this.connecting.store(false, Ordering::SeqCst);
        });
    }

    fn run_connect(&self) {
        let mut candidates = installed();
        if candidates.is_empty() {
            candidates = SERVICES.to_vec();
        }
        let names: Vec<_> = candidates.iter().map(|s| s.name).collect();
        println!("connecting to {}...", names.join(" or "));
        let mut told = false;
        // Whichever socket shows up first, relephant's if both exist; picked
        // again on every retry, so a service replaced by the other is found.
        let (main, path) = loop {
            let Some(service) = candidates.iter().copied().find(|s| s.running()) else {
                if !told {
                    println!("waiting for {} to start...", names.join(" or "));
                    self.post.elephant(Msg::Waiting);
                    told = true;
                }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            };
            let path = service.socket_path();
            match UnixStream::connect(&path) {
                Ok(c) => {
                    if self.debug {
                        println!("{} socket found: {}", service.name, path.display());
                    }
                    break (c, path);
                }
                Err(e) => {
                    println!(
                        "Failed to connect to {}: {e}. Retrying in 1 second...",
                        service.name
                    );
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        };
        let connect = |what: &str| loop {
            match UnixStream::connect(&path) {
                Ok(c) => break c,
                Err(e) => {
                    println!("Failed to connect{what}: {e}. Retrying in 1 second...");
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        };
        let menu = connect(" to menu");
        let bluetooth = self
            .bluetooth
            .load(Ordering::SeqCst)
            .then(|| connect(" to bluetooth"));
        let generation = {
            let mut g = self.generation.lock().unwrap();
            *g += 1;
            *g
        };
        let mut menu_w = match menu.try_clone() {
            Ok(m) => m,
            Err(_) => return,
        };
        if menu_w
            .write_all(&proto::frame(
                proto::REQ_SUBSCRIBE,
                &proto::subscribe_request("menus"),
            ))
            .is_err()
        {
            return;
        }
        if let Some(bt) = &bluetooth
            && let Ok(mut w) = bt.try_clone()
        {
            let _ = w.write_all(&proto::frame(
                proto::REQ_SUBSCRIBE,
                &proto::subscribe_request("bluetooth"),
            ));
        }
        let Ok(reader) = main.try_clone() else { return };
        *self.conn.lock().unwrap() = Some(main);

        let this = self.clone();
        std::thread::spawn(move || {
            let e = this.listen_main(reader);
            this.lost(generation, e);
        });
        let this = self.clone();
        std::thread::spawn(move || {
            let e = this.listen_subscription(menu, |v| Msg::Menu(v));
            this.lost(generation, e);
        });
        if let Some(bt) = bluetooth {
            let this = self.clone();
            std::thread::spawn(move || {
                let e = this.listen_subscription(bt, Msg::Bluetooth);
                this.lost(generation, e);
            });
        }
        println!("connected.");
        self.post.elephant(Msg::Connected);
    }

    /// A listener ended: drop the connection and connect again, once per
    /// connection.
    fn lost(&self, generation: u64, error: std::io::Error) {
        {
            let mut g = self.generation.lock().unwrap();
            if *g != generation {
                return;
            }
            *g += 1;
        }
        eprintln!("connection to the provider service lost: {error}");
        if let Some(c) = self.conn.lock().unwrap().take() {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
        self.connect();
    }

    fn listen_main(&self, stream: UnixStream) -> std::io::Error {
        let mut r = BufReader::new(stream);
        loop {
            let mut header = [0u8; 5];
            if let Err(e) = r.read_exact(&mut header) {
                return e;
            }
            let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            // Codes 2, 230, 253, 254 and 255 have no payload.
            let msg = match header[0] {
                255 => Some(Msg::QueryDone),
                254 => Some(Msg::Clear),
                253 | 230 => None,
                2 => Some(Msg::Activated),
                code => {
                    let mut payload = vec![0u8; len];
                    if let Err(e) = r.read_exact(&mut payload) {
                        return e;
                    }
                    match code {
                        3 => proto::decode_provider_state(&payload)
                            .map(|(actions, _)| Msg::ProviderState { actions }),
                        1 => proto::decode_query_response(&payload).map(Msg::Update),
                        _ => proto::decode_query_response(&payload).map(Msg::Item),
                    }
                }
            };
            if let Some(msg) = msg {
                self.post.elephant(msg);
            }
        }
    }

    fn listen_subscription(
        &self,
        stream: UnixStream,
        wrap: impl Fn(String) -> Msg,
    ) -> std::io::Error {
        let mut r = BufReader::new(stream);
        loop {
            let mut header = [0u8; 5];
            if let Err(e) = r.read_exact(&mut header) {
                return e;
            }
            // Only code 0 carries a payload here.
            if header[0] != 0 {
                continue;
            }
            let len = u32::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            let mut payload = vec![0u8; len];
            if let Err(e) = r.read_exact(&mut payload) {
                return e;
            }
            if let Some(value) = proto::decode_subscribe_response(&payload) {
                self.post.elephant(wrap(value));
            }
        }
    }

    /// Sends a request on the main connection. On failure the connection
    /// is dropped and reestablished.
    pub fn send(&self, kind: u8, payload: &[u8]) {
        let frame = proto::frame(kind, payload);
        let failed = {
            let mut guard = self.conn.lock().unwrap();
            match guard.as_mut() {
                Some(c) => c.write_all(&frame).is_err(),
                None => false,
            }
        };
        if failed {
            eprintln!("send to the provider service failed");
            let g = *self.generation.lock().unwrap();
            self.lost(g, std::io::Error::other("write failed"));
        }
    }

    pub fn query(&self, req: &proto::QueryRequest) {
        self.send(proto::REQ_QUERY, &req.encode());
    }

    pub fn activate(&self, req: &proto::ActivateRequest) {
        self.send(proto::REQ_ACTIVATE, &req.encode());
    }

    pub fn provider_state(&self, provider: &str) {
        self.send(
            proto::REQ_PROVIDER_STATE,
            &proto::provider_state_request(provider),
        );
    }
}

/// `<service> listproviders` for the service to use (see [`detect`]): one
/// provider per line (menus as `menus:<name>`). Anything after a tab on a
/// line is ignored.
pub fn list_providers() -> Vec<String> {
    let Some(service) = detect() else {
        eprintln!("Neither relephant nor elephant is installed.");
        return Vec::new();
    };
    match std::process::Command::new(service.name)
        .arg("listproviders")
        .stderr(std::process::Stdio::null())
        .output()
    {
        // One name per line; relephant adds "\t<pretty name>\t<source>".
        Ok(out) => String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split('\t').next())
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        Err(e) => {
            eprintln!(
                "Error running '{}' command: {e}. Make sure it is installed.",
                service.name
            );
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_paths() {
        let dir = std::path::Path::new("/run/user/1000");
        assert_eq!(
            RELEPHANT.socket_in(dir),
            PathBuf::from("/run/user/1000/relephant/relephant.sock")
        );
        assert_eq!(
            ELEPHANT.socket_in(dir),
            PathBuf::from("/run/user/1000/elephant/elephant.sock")
        );
    }

    #[test]
    fn prefers_running_then_relephant() {
        let both = [RELEPHANT, ELEPHANT];
        assert_eq!(choose(&both, |_| false), Some(RELEPHANT));
        assert_eq!(choose(&both, |_| true), Some(RELEPHANT));
        assert_eq!(choose(&both, |s| s == ELEPHANT), Some(ELEPHANT));
        assert_eq!(choose(&[ELEPHANT], |_| false), Some(ELEPHANT));
        assert_eq!(choose(&[], |_| true), None);
    }
}
