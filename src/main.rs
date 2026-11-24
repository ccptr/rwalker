//! Walker, rewritten on vkui: a launcher for the elephant data provider.
//!
//! `walker --gapplication-service` runs the resident service, which shows
//! and hides the launcher when `walker` is invoked (or the socket is
//! touched). Without a service, `walker` runs on its own and exits when
//! closed.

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
            eprintln!("{e}\n\n{}", cli::HELP);
            std::process::exit(1);
        }
    };
    if args.help {
        print!("{}", cli::HELP);
        return;
    }
    if args.version {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if args.service {
        run(true, None);
    }
    if let Ok(stream) = UnixStream::connect(ipc::socket_path()) {
        let stdin = args.dmenu && !args.inputonly;
        match ipc::client(stream, &raw, stdin) {
            Ok(code) => std::process::exit(code as i32),
            Err(e) => eprintln!("walker service: {e}"),
        }
    }
    if args.close {
        return;
    }
    if !args.dmenu {
        println!("make sure 'walker --gapplication-service' is running!");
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
                    eprintln!("walker: {e}");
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
            eprintln!("walker: {e}");
            std::process::exit(1);
        }
    }
}

fn walker_niri_config() -> config::Niri {
    config::Config::load().0.niri
}
