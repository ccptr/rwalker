//! niri integration: open Walker when an empty workspace gets focus
//! (`niri.launch_on_empty_workspace`), and at start-up on an empty one
//! (`niri.launch_on_startup`). Reads niri's event stream from
//! `$NIRI_SOCKET` (JSON lines), so no niri crate pins a niri version.

use crate::app::Msg;
use crate::config::Niri;
use crate::elephant::Post;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub fn watch(cfg: &Niri, service: bool, post: Post) {
    if !cfg.launch_on_empty_workspace && !cfg.launch_on_startup {
        return;
    }
    if !service {
        eprintln!("rwalker: launch_on_empty_workspace needs rwalker --service");
        return;
    }
    let (on_empty, mut on_startup) = (cfg.launch_on_empty_workspace, cfg.launch_on_startup);
    std::thread::spawn(move || {
        let mut last_error = String::new();
        loop {
            if let Err(e) = stream(on_empty, &mut on_startup, &post) {
                let e = e.to_string();
                if e != last_error {
                    eprintln!("niri event stream: {e}");
                    last_error = e;
                }
            }
            std::thread::sleep(Duration::from_secs(1));
        }
    });
}

fn stream(on_empty: bool, on_startup: &mut bool, post: &Post) -> std::io::Result<()> {
    let path = std::env::var_os("NIRI_SOCKET")
        .ok_or_else(|| std::io::Error::other("NIRI_SOCKET is not set"))?;
    let mut socket = UnixStream::connect(path)?;
    socket.write_all(b"\"EventStream\"\n")?;
    let mut lines = BufReader::new(socket).lines();
    let reply: Value = serde_json::from_str(
        &lines
            .next()
            .ok_or_else(|| std::io::Error::other("no reply"))??,
    )?;
    if reply.get("Ok").is_none() {
        return Err(std::io::Error::other(format!(
            "unexpected response: {reply}"
        )));
    }
    let mut t = Tracker::default();
    for line in lines {
        let event: Value = serde_json::from_str(&line?)?;
        let launch = t.handle(&event, on_empty, *on_startup);
        if t.initial_checked {
            *on_startup = false;
        }
        if launch {
            post.send(Msg::AutoLaunch);
        }
    }
    Ok(())
}

#[derive(Default)]
struct Tracker {
    workspaces: Option<HashSet<u64>>,
    focused: Option<u64>,
    /// window → workspace
    windows: Option<HashMap<u64, u64>>,
    overview_open: Option<bool>,
    pending: bool,
    initial_checked: bool,
}

impl Tracker {
    fn is_empty(&self, ws: u64, focused: bool) -> bool {
        focused
            && self.workspaces.as_ref().is_some_and(|w| w.contains(&ws))
            && self
                .windows
                .as_ref()
                .is_some_and(|w| w.values().all(|&id| id != ws))
    }

    /// Launches now, or once the overview closes.
    fn request(&mut self) -> bool {
        if self.overview_open == Some(false) {
            true
        } else {
            self.pending = true;
            false
        }
    }

    fn handle(&mut self, event: &Value, on_empty: bool, on_startup: bool) -> bool {
        let u = |v: &Value| v.as_u64();
        let launch = if let Some(e) = event.get("WorkspacesChanged") {
            let list = e["workspaces"].as_array().cloned().unwrap_or_default();
            self.focused = list
                .iter()
                .find(|w| w["is_focused"].as_bool() == Some(true))
                .and_then(|w| u(&w["id"]));
            self.workspaces = Some(list.iter().filter_map(|w| u(&w["id"])).collect());
            false
        } else if let Some(e) = event.get("WindowsChanged") {
            let list = e["windows"].as_array().cloned().unwrap_or_default();
            self.windows = Some(
                list.iter()
                    .filter_map(|w| Some((u(&w["id"])?, u(&w["workspace_id"])?)))
                    .collect(),
            );
            false
        } else if let Some(e) = event.get("WindowOpenedOrChanged") {
            let w = &e["window"];
            if let (Some(windows), Some(id)) = (self.windows.as_mut(), u(&w["id"])) {
                match u(&w["workspace_id"]) {
                    Some(ws) => windows.insert(id, ws),
                    None => windows.remove(&id),
                };
            }
            false
        } else if let Some(e) = event.get("WindowClosed") {
            if let (Some(windows), Some(id)) = (self.windows.as_mut(), u(&e["id"])) {
                windows.remove(&id);
            }
            false
        } else if let Some(e) = event.get("WorkspaceActivated") {
            let (id, focused) = (
                u(&e["id"]).unwrap_or(0),
                e["focused"].as_bool().unwrap_or(false),
            );
            if focused {
                self.focused = Some(id);
            }
            on_empty && self.is_empty(id, focused) && self.request()
        } else if let Some(e) = event.get("OverviewOpenedOrClosed") {
            let open = e["is_open"].as_bool().unwrap_or(false);
            self.overview_open = Some(open);
            !open
                && std::mem::take(&mut self.pending)
                && self.focused.is_some_and(|id| self.is_empty(id, true))
        } else {
            false
        };
        launch || self.check_initial(on_startup)
    }

    fn check_initial(&mut self, on_startup: bool) -> bool {
        if self.initial_checked
            || self.workspaces.is_none()
            || self.windows.is_none()
            || self.overview_open.is_none()
        {
            return false;
        }
        self.initial_checked = true;
        on_startup && self.focused.is_some_and(|id| self.is_empty(id, true)) && self.request()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ready() -> Tracker {
        let mut t = Tracker::default();
        t.handle(&json!({"WorkspacesChanged": {"workspaces": [{"id": 1, "is_focused": false}, {"id": 2, "is_focused": true}]}}), true, false);
        t.handle(
            &json!({"WindowsChanged": {"windows": [{"id": 10, "workspace_id": 1}]}}),
            true,
            false,
        );
        t.handle(
            &json!({"OverviewOpenedOrClosed": {"is_open": false}}),
            true,
            false,
        );
        t
    }

    #[test]
    fn launches_on_empty_workspace() {
        let mut t = ready();
        assert!(t.handle(
            &json!({"WorkspaceActivated": {"id": 2, "focused": true}}),
            true,
            false
        ));
        assert!(!t.handle(
            &json!({"WorkspaceActivated": {"id": 1, "focused": true}}),
            true,
            false
        ));
    }

    #[test]
    fn waits_for_overview() {
        let mut t = ready();
        t.handle(
            &json!({"OverviewOpenedOrClosed": {"is_open": true}}),
            true,
            false,
        );
        assert!(!t.handle(
            &json!({"WorkspaceActivated": {"id": 2, "focused": true}}),
            true,
            false
        ));
        assert!(t.handle(
            &json!({"OverviewOpenedOrClosed": {"is_open": false}}),
            true,
            false
        ));
    }

    #[test]
    fn startup_check() {
        let mut t = Tracker::default();
        t.handle(
            &json!({"WorkspacesChanged": {"workspaces": [{"id": 2, "is_focused": true}]}}),
            false,
            true,
        );
        t.handle(&json!({"WindowsChanged": {"windows": []}}), false, true);
        assert!(t.handle(
            &json!({"OverviewOpenedOrClosed": {"is_open": false}}),
            false,
            true
        ));
    }
}
