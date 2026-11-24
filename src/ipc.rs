//! `walker` talking to the running service, over
//! `$XDG_RUNTIME_DIR/walker/walker.sock` (the socket GTK Walker opened
//! too: a connection that sends nothing just opens Walker).
//!
//! Request: `u32` argument count, then each argument as `u32` length and
//! bytes. For dmenu, stdin follows as chunks (`u32` length and bytes), a
//! zero-length chunk ending it. Reply: `u8` exit code, `u32` length, the
//! text to print. All integers big-endian.

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("walker").join("walker.sock")
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_be_bytes(b))
}

fn read_chunk(r: &mut impl Read, max: u32) -> io::Result<Vec<u8>> {
    let len = read_u32(r)?;
    if len > max {
        return Err(io::Error::other("chunk too large"));
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    Ok(buf)
}

/// Where the service sends a request's result.
pub struct Reply(Option<UnixStream>);

impl Reply {
    pub fn none() -> Reply {
        Reply(None)
    }

    /// Answers the client: exit code and text to print (consumes it).
    pub fn send(&mut self, code: u8, text: &str) {
        if let Some(mut s) = self.0.take() {
            let mut out = vec![code];
            out.extend_from_slice(&(text.len() as u32).to_be_bytes());
            out.extend_from_slice(text.as_bytes());
            let _ = s.write_all(&out);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        // A request dropped without an answer ends the client cleanly.
        self.send(0, "");
    }
}

/// A request from a `walker` invocation.
pub struct Request {
    /// The arguments; `None` for a bare connection (open with defaults).
    pub args: Option<Vec<String>>,
    pub reply: Reply,
    /// The connection, for reading dmenu input.
    pub stdin: Option<UnixStream>,
}

/// Binds the service socket, replacing a stale one. Fails if a service
/// answers on it.
pub fn listen() -> io::Result<UnixListener> {
    let path = socket_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if UnixStream::connect(&path).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "walker is already running",
        ));
    }
    let _ = std::fs::remove_file(&path);
    UnixListener::bind(&path)
}

/// Accepts requests forever, handing each to `handle`.
pub fn serve(listener: UnixListener, handle: impl Fn(Request) + Send + 'static) {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let request = match read_u32(&mut stream) {
                // Connected and closed: open Walker, as GTK Walker did.
                Err(_) => Request {
                    args: None,
                    reply: Reply(None),
                    stdin: None,
                },
                Ok(n) if n <= 256 => {
                    let mut args = Vec::with_capacity(n as usize);
                    let mut ok = true;
                    for _ in 0..n {
                        match read_chunk(&mut stream, 1 << 16) {
                            Ok(a) => args.push(String::from_utf8_lossy(&a).into_owned()),
                            Err(_) => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if !ok {
                        continue;
                    }
                    let stdin = stream.try_clone().ok();
                    Request {
                        args: Some(args),
                        reply: Reply(Some(stream)),
                        stdin,
                    }
                }
                Ok(_) => continue,
            };
            handle(request);
        }
    });
}

/// Reads dmenu input chunks from a client into lines, calling `lines` per
/// batch, until the end of input.
pub fn read_dmenu_input(mut stream: UnixStream, mut lines: impl FnMut(Vec<String>)) {
    let mut pending = Vec::new();
    loop {
        let chunk = match read_chunk(&mut stream, 16 << 20) {
            Ok(c) if !c.is_empty() => c,
            _ => break,
        };
        pending.extend_from_slice(&chunk);
        if let Some(cut) = pending.iter().rposition(|&b| b == b'\n') {
            let rest = pending.split_off(cut + 1);
            let text = String::from_utf8_lossy(&pending).into_owned();
            pending = rest;
            lines(text.lines().map(str::to_string).collect());
        }
    }
    if !pending.is_empty() {
        lines(vec![String::from_utf8_lossy(&pending).into_owned()]);
    }
}

/// Splits a stream of stdin bytes into line batches (standalone dmenu).
pub fn read_lines(input: impl Read, mut lines: impl FnMut(Vec<String>)) {
    use std::io::BufRead;
    let mut batch = Vec::new();
    for line in io::BufReader::new(input).lines() {
        let Ok(line) = line else { break };
        batch.push(line);
        if batch.len() >= 500 {
            lines(std::mem::take(&mut batch));
        }
    }
    lines(batch);
}

/// Sends the invocation to the service and returns its exit code, after
/// printing its output. With `stdin`, standard input is forwarded.
pub fn client(mut stream: UnixStream, args: &[String], stdin: bool) -> io::Result<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(args.len() as u32).to_be_bytes());
    for a in args {
        out.extend_from_slice(&(a.len() as u32).to_be_bytes());
        out.extend_from_slice(a.as_bytes());
    }
    stream.write_all(&out)?;
    if stdin {
        // Forwarded in a thread: the reply may come before stdin ends
        // (an item chosen while input is still arriving).
        let mut w = stream.try_clone()?;
        std::thread::spawn(move || {
            let mut input = io::stdin().lock();
            let mut buf = vec![0u8; 64 << 10];
            loop {
                let n = match input.read(&mut buf) {
                    Ok(0) | Err(_) => 0,
                    Ok(n) => n,
                };
                let mut chunk = (n as u32).to_be_bytes().to_vec();
                chunk.extend_from_slice(&buf[..n]);
                if w.write_all(&chunk).is_err() || n == 0 {
                    break;
                }
            }
        });
    }
    let mut code = [0u8; 1];
    stream.read_exact(&mut code)?;
    let text = read_chunk(&mut stream, 64 << 20)?;
    if !text.is_empty() {
        let mut o = io::stdout().lock();
        o.write_all(&text)?;
        if !text.ends_with(b"\n") {
            o.write_all(b"\n")?;
        }
    }
    Ok(code[0])
}
