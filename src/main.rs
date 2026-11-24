//! rwalker: a launcher for the relephant (or elephant) data provider, on vkui.
//!
//! `rwalker --service` runs the resident service; `rwalker` then asks it to
//! open or close the launcher (or to run a dmenu choice) over its socket.
//! Without a service, `rwalker` runs on its own and exits when closed.

/// `println!` stamped with the monotonic clock in ms (as vkui's
/// VKUI_STATS lines are), for `debug = true`.
macro_rules! debug {
    ($($t:tt)*) => {
        println!("[{:.1}] {}", $crate::mono_ms(), format_args!($($t)*))
    };
}

mod app;
mod cli;
mod config;
mod elephant;
mod icons;
mod ipc;
mod keys;
mod niri;
mod preview;
mod proto;
mod theme;
mod time;

use std::os::unix::net::UnixStream;
use std::sync::mpsc::channel;

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match cli::parse(raw.clone()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("rwalker: {e}\nTry 'rwalker --help'.");
            std::process::exit(1);
        }
    };
    if args.help {
        print!("{}", cli::HELP);
        return;
    }
    if args.version {
        println!("rwalker {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.service {
        run(true, None);
    }
    if let Ok(stream) = UnixStream::connect(ipc::socket_path()) {
        let stdin = args.dmenu && !args.input_only;
        match ipc::client(stream, &raw, stdin) {
            Ok(code) => std::process::exit(code as i32),
            Err(e) => {
                eprintln!("rwalker: the service didn't answer: {e}");
                std::process::exit(1);
            }
        }
    }
    if args.close {
        // Nothing is open without a service.
        return;
    }
    run(false, Some(args));
}

fn run(service: bool, args: Option<cli::Args>) -> ! {
    let (tx, rx) = channel();
    let result = vkui::run(move |waker| {
        let post = elephant::Post { tx, waker };
        if service {
            match ipc::listen() {
                Ok(listener) => {
                    let p = post.clone();
                    ipc::serve(listener, move |req| p.send(app::Msg::Request(req)));
                }
                Err(e) => {
                    eprintln!("rwalker: {e}");
                    std::process::exit(1);
                }
            }
        }
        let dmenu = args.as_ref().is_some_and(|a| a.dmenu);
        let theme = args.as_ref().and_then(|a| a.theme.clone());
        let mut walker = app::Walker::new(post.clone(), rx, service, dmenu, theme);
        if service {
            walker.connect_early();
            niri::watch(&walker_niri_config(), service, post.clone());
        }
        if let Some(args) = args {
            walker.set_initial(args);
        }
        walker
    });
    match result {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("rwalker: {e}");
            std::process::exit(1);
        }
    }
}

fn walker_niri_config() -> config::Niri {
    config::Config::load().0.niri
}

pub fn mono_ms() -> f64 {
    let mut ts = TimeSpec::default();
    // CLOCK_MONOTONIC.
    unsafe { clock_gettime(1, &mut ts) };
    ts.sec as f64 * 1000.0 + ts.nsec as f64 / 1e6
}

#[repr(C)]
#[derive(Default)]
struct TimeSpec {
    sec: i64,
    nsec: i64,
}

unsafe extern "C" {
    fn clock_gettime(clock: i32, ts: *mut TimeSpec) -> i32;
}
