//! The launcher: Walker's behaviour (queries, providers and prefixes,
//! activation and after-actions, the actions menu, dmenu, emergency mode)
//! and its default theme's layout, drawn with qui.

use crate::cli::Args;
use crate::config::{Action, After, Config, Layer};
use crate::elephant::{self, Elephant, Post};
use crate::icons::{self, Decoded, Loader, Source};
use crate::ipc::{self, Reply};
use crate::keys::{self, Bind, Binds};
use crate::preview::{self, Content};
use crate::proto::{ActivateRequest, Item, QueryRequest};
use crate::theme::Theme;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::Instant;
use qui::window::{self, Blur, Cx, Keyboard, Spec};
use qui::{Align, Color, Edit, EditStyle, KeyEvent, Rect, Ui, id};

pub enum Msg {
    Elephant(elephant::Msg),
    Image {
        key: u64,
        image: Option<Decoded>,
    },
    Preview {
        generation: u64,
        content: Content,
    },
    Request(ipc::Request),
    DmenuLines {
        session: u64,
        lines: Vec<String>,
    },
    PlaceholderText(String),
    /// niri focused an empty workspace.
    AutoLaunch,
    /// `relephant listproviders` (or elephant's) finished.
    Providers(Vec<String>),
    /// Show a newer query's results received so far (see `pending`).
    FlushPending(i32),
}

// Layout of the default theme, in logical pixels.
const SHADOW: f32 = 40.0;
const PAD: f32 = 20.0;
const GAP: f32 = 10.0;
const BOX_W: f32 = 600.0;
const BOX_H: f32 = 570.0;
const LIST_W_WITH_PREVIEW: f32 = 500.0;
const PREVIEW_W: f32 = 400.0;
const INPUT_H: f32 = 42.0;
const TEXT: f32 = 15.0;
const SUB: f32 = 12.0;
const HINT: f32 = 12.0;
const ICON: f32 = 32.0;
const ROW_PAD: f32 = 10.0;
const HINTS_H: f32 = 52.0;

const INPUT: u64 = 1;
const LIST: u64 = 2;
const PREVIEW: u64 = 3;

/// Where a dmenu selection goes.
enum Output {
    Client(Reply),
    Stdout,
}

struct Dmenu {
    out: Option<Output>,
    session: u64,
    index: bool,
    /// The line to highlight.
    current: Option<usize>,
    /// Lines read so far (empty ones too), numbering the next batch.
    lines: usize,
    select_single: bool,
    input_only: bool,
    password: bool,
}

struct ActionsMenu {
    item: Item,
    query: String,
    prefix: Option<String>,
}

/// Per-invocation parameters, reset when Walker closes.
#[derive(Default)]
struct Params {
    width: Option<u32>,
    height: Option<u32>,
    min_width: Option<u32>,
    max_width: Option<u32>,
    min_height: Option<u32>,
    max_height: Option<u32>,
    no_search: bool,
    no_hints: bool,
    placeholder: String,
    hide_qa: bool,
    param_close: bool,
}

#[derive(PartialEq)]
enum ImageState {
    Loading,
    Ready,
    Failed,
}

struct Row {
    item: Item,
    /// Fuzzy score in dmenu / the actions menu.
    fuzzy: u32,
}

pub struct Walker {
    cfg: Config,
    theme: Theme,
    theme_name: String,
    binds: Binds,
    providers: HashSet<String>,
    /// The provider list is known (it can take a while to list).
    providers_ready: bool,
    /// Connect to the service once the provider list is known.
    connect_pending: bool,
    has_elephant: bool,
    elephant: Elephant,
    service: bool,
    post: Post,
    rx: Receiver<Msg>,
    loader: Loader,
    images: HashMap<u64, ImageState>,
    decoded: Vec<(u64, Decoded)>,
    /// The surface's scale (for loading icons while hidden).
    scale: f32,

    visible: bool,
    shown_spec: Option<Spec>,
    params: Params,
    input: String,
    caret_to_end: bool,
    rows: Vec<Row>,
    /// Indices into `rows` of what is listed (filtered in dmenu).
    shown: Vec<usize>,
    selected: usize,
    scroll_to_selected: bool,
    query_done: bool,
    /// Results of a newer query, held until it is done (or for a moment)
    /// so the list is replaced at once rather than refilled item by item.
    pending: Vec<Item>,
    query: String,
    provider: String,
    prefix_provider: String,
    current_prefix: String,
    current_set: String,
    global_actions: Option<Vec<String>>,
    global_provider: String,
    async_after: Option<After>,
    actions_menu: Option<ActionsMenu>,
    dmenu: Option<Dmenu>,
    dmenu_keep_open: bool,
    dmenu_exit_after: bool,
    dmenu_session: u64,
    emergency: bool,
    waiting: bool,
    error: String,
    stay_open_explicit_provider: bool,
    auto_launched: bool,
    input_placeholder: String,
    list_placeholder: String,
    status: Option<String>,
    last_query: HashMap<String, String>,
    columns: usize,
    mouse_active: bool,
    last_mouse: (f32, f32),
    last_click: Option<(usize, Instant)>,
    preview: Option<(String, Content, u64)>,
    preview_generation: u64,
    /// dmenu --select-single: activate the only item on the next build.
    pending_select_single: bool,
    /// The invocation of a standalone run, handled on start.
    initial: Option<Args>,
}

impl Walker {
    pub fn new(
        post: Post,
        rx: Receiver<Msg>,
        service: bool,
        dmenu_only: bool,
        theme_arg: Option<String>,
    ) -> Walker {
        let (cfg, cfg_error) = Config::load();
        let has_elephant = (!dmenu_only || service) && !elephant::installed().is_empty();
        // Listing the service's providers can take seconds: done on a thread,
        // the binds are built again when the list arrives.
        let listed = match &cfg.installed_providers {
            Some(list) => Some(list.clone()),
            None if has_elephant => {
                let p = post.clone();
                std::thread::spawn(move || p.send(Msg::Providers(elephant::list_providers())));
                None
            }
            None => Some(Vec::new()),
        };
        let providers_ready = listed.is_some();
        let providers = with_builtin(listed.unwrap_or_default());
        let (binds, bind_errors) = Binds::new(&cfg, &providers);
        for e in &bind_errors {
            eprintln!("{e}");
        }
        let theme_name = theme_arg
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| cfg.theme.clone());
        let theme =
            Theme::load(&theme_name, cfg.additional_theme_location.as_deref()).unwrap_or_default();
        let mut error = cfg_error.unwrap_or_default();
        if error.is_empty() && !bind_errors.is_empty() {
            error = bind_errors.join("\n");
        }
        let elephant = Elephant::new(post.clone(), cfg.debug);
        elephant.set_bluetooth(providers.iter().any(|p| p == "bluetooth"));
        let loader = Loader::start(post.clone());
        let columns = 1;
        Walker {
            theme,
            theme_name,
            binds,
            providers: providers.into_iter().collect(),
            providers_ready,
            connect_pending: false,
            has_elephant,
            elephant,
            service,
            post,
            rx,
            loader,
            images: HashMap::new(),
            decoded: Vec::new(),
            scale: 1.0,
            visible: false,
            shown_spec: None,
            params: Params::default(),
            input: String::new(),
            caret_to_end: false,
            rows: Vec::new(),
            shown: Vec::new(),
            selected: 0,
            scroll_to_selected: false,
            query_done: false,
            pending: Vec::new(),
            query: String::new(),
            provider: String::new(),
            prefix_provider: String::new(),
            current_prefix: String::new(),
            current_set: String::new(),
            global_actions: None,
            global_provider: String::new(),
            async_after: None,
            actions_menu: None,
            dmenu: None,
            dmenu_keep_open: false,
            dmenu_exit_after: false,
            dmenu_session: 0,
            emergency: false,
            waiting: false,
            error,
            stay_open_explicit_provider: false,
            auto_launched: false,
            input_placeholder: String::new(),
            list_placeholder: String::new(),
            status: None,
            last_query: HashMap::new(),
            columns,
            mouse_active: false,
            last_mouse: (-1.0, -1.0),
            last_click: None,
            preview: None,
            preview_generation: 0,
            pending_select_single: false,
            initial: None,
            cfg,
        }
    }

    pub fn set_initial(&mut self, args: Args) {
        self.initial = Some(args);
    }

    /// The service connects to relephant/elephant at once, so the first open has
    /// results without waiting.
    pub fn connect_early(&mut self) {
        if self.has_elephant {
            self.connect();
        }
    }

    fn connect(&mut self) {
        if self.providers_ready {
            self.elephant.connect();
        } else {
            self.connect_pending = true;
        }
    }

    fn set_providers(&mut self, list: Vec<String>) {
        let list = with_builtin(list);
        let (binds, errors) = Binds::new(&self.cfg, &list);
        for e in &errors {
            eprintln!("{e}");
        }
        if self.error.is_empty() && !errors.is_empty() {
            self.error = errors.join("\n");
        }
        self.binds = binds;
        self.elephant
            .set_bluetooth(list.iter().any(|p| p == "bluetooth"));
        self.providers = list.into_iter().collect();
        self.providers_ready = true;
        if std::mem::take(&mut self.connect_pending) {
            self.elephant.connect();
        }
    }

    fn connected(&self) -> bool {
        self.elephant.is_connected()
    }

    fn is_dmenu(&self) -> bool {
        self.dmenu.is_some()
    }

    fn filtering(&self) -> bool {
        self.is_dmenu() || self.emergency || self.actions_menu.is_some()
    }

    /// The provider that decides keybinds and placeholders.
    fn active_provider(&self) -> &str {
        if self.provider.is_empty() {
            &self.prefix_provider
        } else {
            &self.provider
        }
    }

    fn selected_item(&self) -> Option<&Item> {
        self.shown.get(self.selected).map(|&i| &self.rows[i].item)
    }

    // ---- invocation ---------------------------------------------------------------

    /// An `rwalker` invocation (or the start in standalone mode).
    pub fn command_line(
        &mut self,
        args: Args,
        mut reply: Reply,
        stdin: Option<std::os::unix::net::UnixStream>,
        cx: &mut Cx,
    ) {
        self.auto_launched = false;
        match &args.provider {
            Some(p) => {
                self.stay_open_explicit_provider = self.provider != *p;
                self.set_provider(p.clone());
            }
            None => {
                self.stay_open_explicit_provider = !self.provider.is_empty();
                self.set_provider(String::new());
            }
        }
        self.params.param_close = args.close;
        self.params.hide_qa = args.no_quick_activate;
        let mut message = String::new();
        if let Some(t) = &args.theme {
            if Theme::exists(t, self.cfg.additional_theme_location.as_deref()) {
                self.set_theme(t);
            } else {
                message.push_str("theme not found. using default theme.");
                self.set_theme("default");
            }
        }
        if let Some(set) = &args.set {
            self.current_set = set.clone();
        }
        self.params.height = args.height;
        self.params.width = args.width;
        self.params.min_width = args.min_width;
        self.params.min_height = args.min_height;
        self.params.max_width = args.max_width;
        self.params.max_height = args.max_height;
        self.params.no_search = args.no_search;
        self.params.no_hints = args.no_hints;
        if let Some(p) = &args.placeholder {
            self.params.placeholder = p.clone();
        }

        if !args.dmenu {
            self.dmenu_keep_open = false;
            self.dmenu = None;
        } else {
            if self.emergency {
                self.error.clear();
                self.emergency = false;
            }
            if args.keep_open && self.service {
                self.dmenu_keep_open = true;
            }
            self.dmenu_exit_after = args.last;
            // A dmenu call still waiting is cancelled by the new one.
            if let Some(mut old) = self.dmenu.take() {
                cancel(&mut old);
            }
            self.dmenu_session += 1;
            let session = self.dmenu_session;
            let out = if self.service {
                Output::Client(std::mem::replace(&mut reply, Reply::none()))
            } else {
                Output::Stdout
            };
            self.dmenu = Some(Dmenu {
                out: Some(out),
                session,
                index: args.index,
                current: args.current,
                lines: 0,
                select_single: args.select_single,
                input_only: args.input_only,
                password: args.password,
            });
            self.set_input_text("");
            self.preview = None;
            self.rows.clear();
            self.refilter();
            if !args.input_only {
                let post = self.post.clone();
                let push = move |lines| post.send(Msg::DmenuLines { session, lines });
                match stdin {
                    Some(stream) => {
                        std::thread::spawn(move || ipc::read_dmenu_input(stream, push));
                    }
                    None if !self.service => {
                        std::thread::spawn(move || ipc::read_lines(std::io::stdin(), push));
                    }
                    None => {}
                }
            }
        }
        reply.send(0, &message);
        self.activate(cx);
    }

    /// Opens with defaults (niri's auto-launch).
    fn open_default(&mut self, cx: &mut Cx) {
        self.params = Params::default();
        self.dmenu = None;
        self.dmenu_keep_open = false;
        self.set_provider(String::new());
        self.stay_open_explicit_provider = false;
        self.activate(cx);
    }

    fn activate(&mut self, cx: &mut Cx) {
        self.apply_flags();
        if self.is_dmenu() && self.visible {
            return;
        }
        if (!self.stay_open_explicit_provider
            && self.cfg.close_when_open
            && self.visible
            && !self.dmenu_keep_open)
            || self.params.param_close
        {
            if self.visible {
                self.quit(false, cx);
            }
            return;
        }
        if self.dmenu_keep_open && self.visible {
            return;
        }
        if self.is_dmenu() {
            self.handle_grid_setting();
        }
        if !self.params.no_search {
            let text = if self.cfg.resume_last_query && !self.is_dmenu() {
                self.last_query
                    .get(&self.provider)
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            if !text.is_empty() {
                self.rows.clear();
                self.pending.clear();
                self.refilter();
            }
            self.set_input_text(&text);
        }
        self.visible = true;
        self.show(cx);
        if !self.is_dmenu() && !self.connected() && self.has_elephant {
            self.connect();
        } else if !self.has_elephant && !self.is_dmenu() {
            println!("Please install relephant (or elephant).");
            std::process::exit(1);
        }
        if !self.provider.is_empty() {
            self.rows.clear();
            self.refilter();
        }
    }

    fn apply_flags(&mut self) {
        let key = if self.provider.is_empty() {
            "default".to_string()
        } else {
            self.provider.clone()
        };
        if let Some(ph) = self
            .cfg
            .placeholders
            .as_ref()
            .and_then(|p| p.get(&key).or_else(|| p.get("default")))
            .cloned()
        {
            self.set_input_placeholder(ph.input);
            self.list_placeholder = ph.list;
        }
        if !self.params.placeholder.is_empty() {
            self.input_placeholder = self.params.placeholder.clone();
        }
    }

    fn set_input_placeholder(&mut self, text: String) {
        if let Some(cmd) = text.strip_prefix("cmd:") {
            let cmd = cmd.to_string();
            let post = self.post.clone();
            std::thread::spawn(move || {
                let out = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(&cmd)
                    .output();
                let text = match out {
                    Ok(o) => String::from_utf8_lossy(&o.stdout).trim().to_string(),
                    Err(e) => {
                        eprintln!("Command failed: {e}");
                        "Error".into()
                    }
                };
                post.send(Msg::PlaceholderText(text));
            });
        } else {
            self.input_placeholder = text;
        }
    }

    fn set_theme(&mut self, name: &str) {
        self.theme_name = name.to_string();
        self.theme =
            Theme::load(name, self.cfg.additional_theme_location.as_deref()).unwrap_or_default();
    }

    /// Closes Walker: the service hides and resets, otherwise the process
    /// exits (130 when cancelled).
    fn quit(&mut self, cancelled: bool, cx: &mut Cx) {
        if self.connected() {
            for (p, a) in [
                ("clipboard", "show_combined"),
                ("todo", "search"),
                ("bookmarks", "search"),
            ] {
                if self.providers.contains(p) {
                    self.set_state(p, a);
                }
            }
        }
        if let Some(d) = &mut self.dmenu {
            cancel(d);
        }
        if !self.service {
            use std::io::Write;
            let _ = std::io::stdout().flush();
            std::process::exit(if cancelled { 130 } else { 0 });
        }
        let was_dmenu = self.is_dmenu();
        let provider = std::mem::take(&mut self.provider);
        if !was_dmenu {
            self.last_query.insert(provider, self.input.clone());
        }
        self.visible = false;
        cx.hide = true;
        cx.release_gpu = self.cfg.release_gpu_when_hidden;
        self.shown_spec = None;
        self.preview = None;
        self.prefix_provider.clear();
        self.current_prefix.clear();
        self.stay_open_explicit_provider = false;
        self.params = Params::default();
        self.actions_menu = None;
        self.dmenu = None;
        self.auto_launched = false;
        self.query.clear();
        self.current_set.clear();
        self.global_actions = None;
        self.status = None;
        if self.dmenu_exit_after {
            self.dmenu_exit_after = false;
            self.dmenu_keep_open = false;
        }
        self.rows.clear();
        self.pending.clear();
        self.refilter();
        self.columns = 1;
        let theme = self.cfg.theme.clone();
        self.set_theme(&theme);
        self.prefetch();
    }

    /// Hidden: fetches what a plain open shows, so its first frame has the
    /// results (the open queries again and swaps in any changes).
    fn prefetch(&mut self) {
        if self.service && self.connected() && !self.emergency && self.opens_with_empty_query() {
            self.query.clear();
            self.send_query("");
        }
    }

    fn opens_with_empty_query(&self) -> bool {
        !self.cfg.resume_last_query || self.last_query.get("").is_none_or(String::is_empty)
    }

    // ---- providers and queries ----------------------------------------------------------

    fn set_provider(&mut self, p: String) {
        self.provider = p;
        self.handle_grid_setting();
    }

    fn set_prefix_provider(&mut self, p: String) {
        let changed = self.prefix_provider != p;
        self.prefix_provider = p;
        if !self.prefix_provider.is_empty() {
            if self.connected() {
                self.elephant.provider_state(&self.prefix_provider);
            }
        } else {
            self.global_actions = None;
        }
        if changed {
            self.handle_grid_setting();
        }
    }

    fn handle_grid_setting(&mut self) {
        if self.emergency {
            return;
        }
        if self.is_dmenu() {
            self.columns = 1;
            return;
        }
        let p = self.active_provider().to_string();
        if p.is_empty() {
            // Leaving a grid: its items don't belong in the list.
            if self.columns != 1 {
                self.rows.clear();
                self.pending.clear();
                self.refilter();
            }
            self.columns = 1;
            return;
        }
        if let Some(c) = self.cfg.columns.as_ref().and_then(|c| c.get(&p)).copied() {
            self.rows.clear();
            self.refilter();
            self.columns = c.max(1) as usize;
        }
    }

    /// Sets the search text as if typed (with the caret at the end).
    fn set_input_text(&mut self, text: &str) {
        self.input = text.to_string();
        self.caret_to_end = true;
        self.on_input_changed();
    }

    /// Walker's "changed" handler: typing an argument after the delimiter
    /// doesn't query again.
    fn on_input_changed(&mut self) {
        self.mouse_active = false;
        let delimiter = self
            .selected_item()
            .and_then(|i| {
                self.cfg
                    .providers
                    .argument_delimiter
                    .get(&i.provider)
                    .cloned()
            })
            .unwrap_or_else(|| self.cfg.global_argument_delimiter.clone());
        if delimiter.is_empty() || !self.input.contains(&delimiter) {
            let text = self.input.clone();
            self.input_changed(&text);
        }
    }

    fn input_changed(&mut self, text: &str) {
        self.current_prefix.clear();
        if self.filtering() {
            self.query = text.to_string();
            self.sort_fuzzy();
        } else if self.connected() {
            if !self.provider.is_empty() {
                self.elephant.provider_state(&self.provider);
            }
            self.query = text.to_string();
            self.send_query(text);
        }
    }

    fn send_query(&mut self, text: &str) {
        let mut query = text.to_string();
        let mut provider = self.provider.clone();
        let mut exact = false;
        let prefix = if self.provider.is_empty() {
            self.cfg
                .providers
                .prefixes
                .iter()
                .find(|p| {
                    !p.prefix.is_empty()
                        && text.starts_with(&p.prefix)
                        && self.providers.contains(&p.provider)
                })
                .cloned()
        } else {
            None
        };
        match prefix {
            Some(p) => {
                provider = p.provider.clone();
                query = text.strip_prefix(&p.prefix).unwrap_or(text).to_string();
                self.current_prefix = p.prefix.clone();
                self.set_prefix_provider(p.provider);
            }
            None => self.set_prefix_provider(String::new()),
        }
        let delimiter = &self.cfg.global_argument_delimiter;
        if !delimiter.is_empty()
            && let Some((before, _)) = query.split_once(delimiter.as_str())
        {
            query = before.to_string();
        }
        if !self.cfg.exact_search_prefix.is_empty()
            && let Some(stripped) = query.strip_prefix(&self.cfg.exact_search_prefix)
        {
            exact = true;
            query = stripped.to_string();
        }
        let mut req = QueryRequest {
            query,
            exactsearch: exact,
            ..QueryRequest::default()
        };
        if !provider.is_empty() {
            req.providers.push(provider);
        }
        if req.providers.is_empty() {
            let (default, empty) = match self.cfg.providers.sets.get(&self.current_set) {
                Some(set) if !self.current_set.is_empty() => (&set.default, &set.empty),
                _ => {
                    if !self.current_set.is_empty() {
                        self.error = format!("can't find specified set: {}", self.current_set);
                    }
                    (&self.cfg.providers.default, &self.cfg.providers.empty)
                }
            };
            req.providers = if text.is_empty() {
                empty.clone()
            } else {
                default.clone()
            };
        }
        req.maxresults = match req.providers.as_slice() {
            [one] => *self
                .cfg
                .providers
                .max_results_provider
                .get(one)
                .unwrap_or(&self.cfg.providers.max_results),
            _ => self.cfg.providers.max_results,
        };
        if self.cfg.debug {
            debug!(
                "query: {:?} {:?} exact={} max={}",
                req.providers, req.query, req.exactsearch, req.maxresults
            );
        }
        self.query_done = false;
        self.elephant.query(&req);
    }

    /// Sorts (and, with a query, filters) the rows by fuzzy score: dmenu,
    /// the actions menu and emergency mode filter locally.
    fn sort_fuzzy(&mut self) {
        use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
        use nucleo_matcher::{Config as MatchConfig, Matcher, Utf32Str};
        let query = self.query.clone();
        if query.is_empty() {
            for r in &mut self.rows {
                r.fuzzy = 0;
            }
            self.rows.sort_by(|a, b| b.item.score.cmp(&a.item.score));
        } else {
            let mut matcher = Matcher::new(MatchConfig::DEFAULT.match_paths());
            let pattern = Pattern::parse(&query, CaseMatching::Ignore, Normalization::Smart);
            let mut buf = Vec::new();
            for r in &mut self.rows {
                r.fuzzy = pattern
                    .score(Utf32Str::new(&r.item.text, &mut buf), &mut matcher)
                    .unwrap_or(0);
            }
            self.rows.sort_by(|a, b| match (a.fuzzy, b.fuzzy) {
                (0, 0) => a.item.text.cmp(&b.item.text),
                (x, y) => y.cmp(&x),
            });
        }
        self.refilter();
        self.selected = 0;
        self.scroll_to_selected = true;
        self.handle_changed_items();
    }

    fn refilter(&mut self) {
        let min = 18 * self.query.len() as u32;
        let filter = self.filtering() && !self.query.is_empty();
        self.shown = (0..self.rows.len())
            .filter(|&i| !filter || self.rows[i].fuzzy >= min)
            .collect();
        if self.selected >= self.shown.len() {
            self.selected = self.shown.len().saturating_sub(1);
        }
    }

    fn handle_changed_items(&mut self) {
        if self.is_dmenu()
            && self.dmenu.as_ref().is_some_and(|d| d.select_single)
            && self.shown.len() == 1
        {
            self.pending_select_single = true;
        }
    }

    fn set_state(&self, provider: &str, action: &str) {
        let req = ActivateRequest {
            provider: provider.into(),
            action: action.into(),
            ..ActivateRequest::default()
        };
        self.elephant.activate(&req);
    }

    // ---- messages -------------------------------------------------------------------

    pub fn handle(&mut self, msg: Msg, cx: &mut Cx) {
        match msg {
            Msg::Elephant(m) => self.elephant_msg(m, cx),
            Msg::Image { key, image } => match image {
                Some(d) => self.decoded.push((key, d)),
                None => {
                    self.images.insert(key, ImageState::Failed);
                }
            },
            Msg::Preview {
                generation,
                content,
            } => {
                if let Some((_, c, g)) = &mut self.preview
                    && *g == generation
                {
                    *c = content;
                }
            }
            Msg::Request(req) => match crate::cli::parse(req.args) {
                Ok(args) if self.cfg.debug => {
                    debug!("request: {args:?}");
                    self.command_line(args, req.reply, req.stdin, cx)
                }
                Ok(args) => self.command_line(args, req.reply, req.stdin, cx),
                Err(e) => {
                    let mut reply = req.reply;
                    reply.send(1, &e);
                }
            },
            Msg::DmenuLines { session, lines } => {
                let Some(d) = &mut self.dmenu else { return };
                if d.session != session {
                    return;
                }
                let start = d.lines;
                d.lines += lines.len();
                for (i, line) in lines.into_iter().enumerate() {
                    let text = line.trim();
                    if text.is_empty() {
                        continue;
                    }
                    let n = start + i;
                    let item = Item {
                        identifier: n.to_string(),
                        text: text.to_string(),
                        provider: "dmenu".into(),
                        // Keeps the input's order.
                        score: 1_000_000i32.saturating_sub(n as i32),
                        actions: vec!["select".into()],
                        ..Item::default()
                    };
                    self.rows.push(Row { item, fuzzy: 0 });
                }
                if self.query.is_empty() {
                    self.refilter();
                    self.handle_changed_items();
                } else {
                    self.sort_fuzzy();
                }
            }
            Msg::PlaceholderText(t) => self.input_placeholder = t,
            Msg::FlushPending(qid) => {
                if self.pending.first().is_some_and(|p| p.qid == qid) {
                    self.flush_pending();
                }
            }
            Msg::Providers(list) => self.set_providers(list),
            Msg::AutoLaunch => {
                if !self.visible {
                    self.auto_launched = true;
                    self.open_default(cx);
                    self.auto_launched = true;
                }
            }
        }
    }

    /// Hidden: starts loading the icons of the rows the next open shows
    /// first, so they are in its first frame.
    fn preload_icons(&mut self) {
        if self.visible || self.columns != 1 {
            return;
        }
        let wanted: Vec<(Source, f32)> = self
            .shown
            .iter()
            .take(12)
            .map(|&i| &self.rows[i].item)
            .filter(|item| self.glyph(item).is_none() && self.has_icon(item))
            .map(|item| (icon_source(item), self.icon_size(item)))
            .collect();
        for (source, size) in wanted {
            let px = (size * self.scale).round().max(1.0) as u32;
            let key = icons::key(&source, px);
            if let std::collections::hash_map::Entry::Vacant(e) = self.images.entry(key) {
                e.insert(ImageState::Loading);
                self.loader.load(source, px);
            }
        }
    }

    /// Replaces the rows with the newer query's results.
    fn flush_pending(&mut self) {
        if self.pending.is_empty() || self.is_dmenu() || self.emergency || self.actions_menu.is_some() {
            self.pending.clear();
            return;
        }
        self.rows = std::mem::take(&mut self.pending)
            .into_iter()
            .map(|item| Row { item, fuzzy: 0 })
            .collect();
        self.selected = 0;
        self.scroll_to_selected = true;
        self.refilter();
    }

    fn elephant_msg(&mut self, m: elephant::Msg, cx: &mut Cx) {
        use elephant::Msg as E;
        if self.cfg.debug {
            match &m {
                E::Item(i) => debug!("item: qid={} {} {:?}", i.qid, i.provider, i.text),
                E::Update(i) => debug!("update: {} {:?}", i.identifier, i.text),
                E::QueryDone => debug!("query done"),
                E::Clear => debug!("clear"),
                E::Activated => debug!("activated"),
                E::ProviderState { actions } => debug!("provider state: {actions:?}"),
                _ => {}
            }
        }
        match m {
            E::Waiting => self.handle_emergency(),
            E::Connected => {
                self.waiting = false;
                if !self.emergency && self.error == "Emergency Mode" {
                    self.error.clear();
                }
                self.emergency = false;
                if self.visible && !self.is_dmenu() {
                    self.on_input_changed();
                } else if !self.visible {
                    self.prefetch();
                }
            }
            E::Item(item) => {
                self.status = None;
                let newer = self.rows.last().is_some_and(|last| item.qid > last.item.qid);
                if !newer && self.pending.is_empty() {
                    self.rows.push(Row { item, fuzzy: 0 });
                    self.refilter();
                    return;
                }
                if self.pending.first().is_some_and(|p| p.qid != item.qid) {
                    if self.pending[0].qid > item.qid {
                        return; // From a query already superseded.
                    }
                    self.pending.clear();
                }
                if self.pending.is_empty() {
                    // A slow provider shouldn't hold back the fast ones.
                    let (post, qid) = (self.post.clone(), item.qid);
                    std::thread::spawn(move || {
                        std::thread::sleep(std::time::Duration::from_millis(60));
                        post.send(Msg::FlushPending(qid));
                    });
                }
                self.pending.push(item);
            }
            E::Update(item) => {
                if let Some(i) = self
                    .rows
                    .iter()
                    .position(|r| r.item.identifier == item.identifier)
                {
                    if item.text == "%DELETE%" {
                        self.rows.remove(i);
                    } else {
                        self.rows[i].item = Item {
                            qid: self.rows[i].item.qid,
                            ..item
                        };
                    }
                    self.refilter();
                }
            }
            E::Clear => {
                self.rows.clear();
                self.pending.clear();
                self.refilter();
                self.preview = None;
            }
            E::QueryDone => {
                self.flush_pending();
                self.preload_icons();
                self.query_done = true;
                self.status = None;
                self.handle_changed_items();
            }
            E::Activated => match self.async_after.take() {
                Some(After::AsyncReload) => {
                    if let Some(menu) = self.actions_menu.take() {
                        if let Some(p) = menu.prefix {
                            self.current_prefix = p;
                        }
                        let text = format!("{}{}", self.current_prefix, menu.query);
                        self.set_input_text(text.trim());
                    } else {
                        let text = self.input.clone();
                        self.set_input_text(&text);
                    }
                }
                Some(After::AsyncClearReload) => {
                    self.reset_actions_menu();
                    let text = self.current_prefix.clone();
                    self.set_input_text(&text);
                }
                _ => {}
            },
            E::ProviderState { actions } => {
                self.global_provider = self.active_provider().to_string();
                self.global_actions = (!actions.is_empty()).then_some(actions);
            }
            E::Menu(value) => {
                self.global_actions = None;
                // Not the prefetched results under the menu's name.
                self.rows.clear();
                self.pending.clear();
                self.refilter();
                self.set_provider(value);
                self.set_input_text("");
                if !self.visible {
                    self.apply_flags();
                    self.visible = true;
                }
                self.show(cx);
            }
            E::Bluetooth(value) => {
                let text = match value.as_str() {
                    "bluetooth:poweron" => "Power on...",
                    "bluetooth:poweroff" => "Power off...",
                    "bluetooth:remove" => "Removing...",
                    "bluetooth:connect" => "Connecting...",
                    "bluetooth:disconnect" => "Disconnecting...",
                    "bluetooth:trust" => "Trusting...",
                    "bluetooth:untrust" => "Un-Trusting...",
                    "bluetooth:pair" => "Pairing...",
                    "bluetooth:find" => "Scanning...",
                    _ => return,
                };
                self.status = Some(text.into());
            }
        }
    }

    /// relephant/elephant isn't running: emergency entries if configured, else
    /// a hint.
    fn handle_emergency(&mut self) {
        match self.cfg.emergencies.clone() {
            Some(list) if !self.emergency => {
                self.emergency = true;
                self.rows = list
                    .iter()
                    .map(|e| Row {
                        item: Item {
                            text: e.text.clone(),
                            provider: "emergency".into(),
                            actions: vec!["select".into()],
                            ..Item::default()
                        },
                        fuzzy: 0,
                    })
                    .collect();
                self.preview = None;
                self.error = "Emergency Mode".into();
                self.set_input_text("");
                self.refilter();
            }
            _ => self.waiting = !self.emergency,
        }
    }

    // ---- keys -----------------------------------------------------------------------

    /// Walker's key handler (GTK's capture phase): true if handled.
    fn on_key(&mut self, key: &KeyEvent, cx: &mut Cx) -> bool {
        let bind = Bind::of(key);
        if self.cfg.debug {
            debug!("bind: {:?} {:#x}", key.mods, bind.sym);
        }
        let grid = self.columns > 1;
        if !self.connected() && !self.is_dmenu() {
            if self
                .binds
                .get(bind, grid)
                .is_some_and(|a| a.action == keys::CLOSE)
            {
                self.run_escape_command(key);
                self.quit(true, cx);
                return true;
            }
            if !self.emergency {
                return true;
            }
        }
        let mut after: Option<After> = None;
        if bind.is_return() {
            if let Some(item) = self.selected_item().cloned() {
                if self.emergency {
                    after = self.run_emergency(&item);
                }
                if self.actions_menu.is_some() {
                    after = self.run_actions_menu(&item);
                }
            } else if self.is_dmenu() {
                after = Some(self.dmenu_print_input());
            }
        }
        let query = self.input.clone();
        if after.is_none() {
            after = self.handle_provider(&query, bind);
        }
        if after.is_none()
            && let Some(action) = self.binds.get(bind, grid).cloned()
        {
            match action.action.as_str() {
                keys::CLOSE => {
                    self.run_escape_command(key);
                    self.quit(true, cx);
                }
                keys::NEXT if !grid => self.select_next(),
                keys::PREVIOUS if !grid => self.select_previous(),
                keys::SELECT_LEFT if grid => self.select_previous(),
                keys::SELECT_RIGHT if grid => self.select_next(),
                keys::SELECT_UP if grid => self.select_up(),
                keys::SELECT_DOWN if grid => self.select_down(),
                keys::TOGGLE_EXACT => self.toggle_exact(),
                keys::RESUME_LAST_QUERY => {
                    if let Some(q) = self.last_query.get(&self.provider).cloned()
                        && !q.is_empty()
                    {
                        self.set_input_text(&q);
                    }
                }
                keys::PAGE_DOWN => self.select_page(true),
                keys::PAGE_UP => self.select_page(false),
                keys::SHOW_ACTIONS => self.show_actions_menu(),
                a if a.starts_with(keys::QUICK_ACTIVATE) => {
                    if let Some(i) = a.rsplit(':').next().and_then(|i| i.parse::<usize>().ok()) {
                        self.quick_activate(i, cx);
                    }
                }
                _ => {}
            }
            return true;
        }
        if let Some(a) = after {
            self.handle_after(a, &query, cx);
            return true;
        }
        false
    }

    fn run_escape_command(&self, key: &KeyEvent) {
        if key.keysym != 0xff1b || !self.auto_launched {
            return;
        }
        let cmd = self.cfg.niri.cmd_on_esc.trim();
        if !cmd.is_empty() {
            spawn_sh(cmd);
        }
    }

    fn run_emergency(&self, item: &Item) -> Option<After> {
        let e = self
            .cfg
            .emergencies
            .as_ref()?
            .iter()
            .find(|e| e.text == item.text)?;
        spawn_sh(&e.command);
        Some(After::Close)
    }

    fn dmenu_print_input(&mut self) -> After {
        let mut text = self.input.clone();
        if text.is_empty() {
            text = "CNCLD".into();
        }
        if let Some(d) = &mut self.dmenu {
            emit(d, &text);
        }
        After::Close
    }

    fn run_actions_menu(&mut self, selected: &Item) -> Option<After> {
        let menu = self.actions_menu.as_ref()?;
        let provider = menu.item.provider.clone();
        let action = self
            .cfg
            .actions(&provider)
            .into_iter()
            .find(|a| a.action == selected.identifier)
            .or_else(|| self.binds.fallback(&selected.identifier))?;
        let (item, query) = (menu.item.clone(), menu.query.clone());
        self.send_activate(Some(&item), &provider, &query, &action);
        Some(action.after)
    }

    /// Provider-level and item binds.
    fn handle_provider(&mut self, query: &str, bind: Bind) -> Option<After> {
        let mut provider = self.active_provider().to_string();
        let mut action: Option<Action> = None;
        let mut after = None;
        if !provider.is_empty()
            && let Some(global) = &self.global_actions
            && let Some(a) = self.binds.provider_bind(&provider, bind, global)
        {
            after = Some(a.after);
            if let Some(set) = a.action.strip_prefix("set:") {
                self.current_set = set.to_string();
                self.set_provider(String::new());
            }
            if let Some(p) = a.action.strip_prefix("provider:") {
                self.set_provider(p.to_string());
            }
            action = Some(a);
        }
        let mut item = None;
        if action.is_none()
            && let Some(sel) = self.selected_item().cloned()
        {
            provider = sel.provider.clone();
            if let Some(a) = self.binds.item_bind(&sel.provider, bind, &sel.actions) {
                after = Some(a.after);
                action = Some(a);
            }
            if self.dmenu_keep_open && !self.dmenu_exit_after {
                after = Some(After::Nothing);
            }
            item = Some(sel);
        }
        let a = action?;
        if a.action.starts_with("set:") || a.action.starts_with("provider:") {
            return after;
        }
        if provider == "windows" && self.cfg.force_keyboard_focus {
            println!("windows might potentially not be focused if force_keyboard_focus is true");
        }
        self.send_activate(item.as_ref(), &provider, query, &a);
        after
    }

    /// Activates an item (or a provider-level action without one).
    fn send_activate(&mut self, item: Option<&Item>, provider: &str, query: &str, action: &Action) {
        let mut query = query;
        if !self.cfg.exact_search_prefix.is_empty()
            && let Some(s) = query.strip_prefix(&self.cfg.exact_search_prefix)
        {
            query = s;
        }
        let mut req = ActivateRequest {
            action: action.name().to_string(),
            provider: provider.to_string(),
            single: !self.provider.is_empty() || !self.prefix_provider.is_empty(),
            ..ActivateRequest::default()
        };
        if let Some(item) = item {
            match provider {
                "dmenu" => {
                    let out = match &self.dmenu {
                        Some(d) if d.index => item.identifier.clone(),
                        _ => item.text.clone(),
                    };
                    if let Some(d) = &mut self.dmenu {
                        emit(d, &out);
                    }
                    return;
                }
                "providerlist" => {
                    self.set_provider(item.identifier.clone());
                    self.current_prefix.clear();
                    return;
                }
                _ => {
                    let delimiter = self
                        .cfg
                        .providers
                        .argument_delimiter
                        .get(&item.provider)
                        .cloned()
                        .unwrap_or_else(|| self.cfg.global_argument_delimiter.clone());
                    match (!delimiter.is_empty())
                        .then(|| query.split_once(delimiter.as_str()))
                        .flatten()
                    {
                        Some((q, args)) => {
                            req.query = q.to_string();
                            req.arguments = args.to_string();
                        }
                        None => req.query = query.to_string(),
                    }
                    req.provider = item.provider.clone();
                    req.identifier = item.identifier.clone();
                }
            }
        } else if provider.starts_with("menus:") {
            req.identifier = provider.to_string();
        }
        if let Some(prefix) = self
            .cfg
            .providers
            .prefixes
            .iter()
            .find(|p| p.provider == provider && query.starts_with(&p.prefix))
            && let Some(after) = req.query.strip_prefix(&prefix.prefix)
        {
            req.query = after.to_string();
        }
        if self.connected() {
            self.elephant.activate(&req);
        }
    }

    fn reset_actions_menu(&mut self) {
        if let Some(menu) = self.actions_menu.take()
            && let Some(p) = menu.prefix
        {
            self.current_prefix = p;
        }
    }

    fn handle_after(&mut self, after: After, query: &str, cx: &mut Cx) {
        match after {
            After::Close => self.quit(false, cx),
            After::SimpleDelete => {
                if let Some(&i) = self.shown.get(self.selected) {
                    self.rows.remove(i);
                    self.refilter();
                    self.handle_changed_items();
                }
            }
            After::KeepOpen => {
                self.reset_actions_menu();
                self.select_next();
            }
            After::ClearReload => {
                self.reset_actions_menu();
                if self.input.is_empty() {
                    self.on_input_changed();
                } else {
                    let p = self.current_prefix.clone();
                    self.set_input_text(&p);
                }
            }
            After::AsyncReload | After::AsyncClearReload => self.async_after = Some(after),
            After::Reload => {
                self.reset_actions_menu();
                self.input_changed(query);
            }
            After::Nothing => {}
        }
    }

    /// The item's default action, as a click or quick activation does.
    fn activate_default(&mut self, cx: &mut Cx) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        let hints = keys::hints(
            &self.cfg,
            &self.hint_provider(&item.provider),
            &item.actions,
        );
        let action = if item.actions.len() == 1 {
            hints.iter().find(|a| a.action == item.actions[0])
        } else {
            hints.iter().find(|a| a.is_default())
        }
        .or(hints.last())
        .cloned();
        let Some(action) = action else { return };
        let query = self.input.clone();
        if self.actions_menu.is_some() {
            if let Some(after) = self.run_actions_menu(&item) {
                self.handle_after(after, &query, cx);
            }
            return;
        }
        if self.emergency {
            if let Some(after) = self.run_emergency(&item) {
                self.handle_after(after, &query, cx);
            }
            return;
        }
        self.send_activate(Some(&item), &item.provider.clone(), &query, &action);
        let after = if self.dmenu_keep_open && !self.dmenu_exit_after {
            After::Nothing
        } else {
            action.after
        };
        self.handle_after(after, &query, cx);
    }

    fn quick_activate(&mut self, i: usize, cx: &mut Cx) {
        if i < self.shown.len() {
            self.selected = i;
            self.activate_default(cx);
        }
    }

    /// The provider whose configured actions apply to an item's provider.
    fn hint_provider(&self, provider: &str) -> String {
        if !self.providers.contains(provider) && provider.starts_with("menus:") {
            "menus".into()
        } else {
            provider.into()
        }
    }

    fn show_actions_menu(&mut self) {
        let Some(item) = self.selected_item().cloned() else {
            return;
        };
        let prefix = (!self.current_prefix.is_empty()).then(|| self.current_prefix.clone());
        let mut actions = item.actions.clone();
        if let Some(g) = &self.global_actions {
            actions.extend(g.iter().cloned());
        }
        let hints = keys::hints(&self.cfg, &self.hint_provider(&item.provider), &actions);
        self.actions_menu = Some(ActionsMenu {
            item,
            query: self.query.clone(),
            prefix,
        });
        self.preview = None;
        self.rows = hints
            .iter()
            .enumerate()
            .map(|(i, h)| Row {
                item: Item {
                    text: h.label().to_string(),
                    subtext: if self.cfg.keybind_symbols {
                        keys::format_symbols(&h.bind)
                    } else {
                        h.bind.clone()
                    },
                    provider: "actionmenu".into(),
                    score: 1_000_000 - i as i32,
                    actions: vec!["select".into()],
                    identifier: h.action.clone(),
                    ..Item::default()
                },
                fuzzy: 0,
            })
            .collect();
        self.set_input_text("");
    }

    fn toggle_exact(&mut self) {
        let prefix = self.current_prefix.clone();
        let text = self
            .input
            .strip_prefix(&prefix)
            .unwrap_or(&self.input)
            .to_string();
        let exact = &self.cfg.exact_search_prefix;
        let toggled = match text.strip_prefix(exact.as_str()) {
            Some(t) => t.to_string(),
            None => format!("{exact}{text}"),
        };
        self.set_input_text(&format!("{prefix}{toggled}"));
    }

    // ---- selection ------------------------------------------------------------------

    fn keyboard_moved(&mut self) {
        self.mouse_active = false;
        self.scroll_to_selected = true;
    }

    fn select_next(&mut self) {
        self.keyboard_moved();
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        if self.selected + 1 < n {
            self.selected += 1;
        } else if self.cfg.selection_wrap {
            self.selected = 0;
        }
    }

    fn select_previous(&mut self) {
        self.keyboard_moved();
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        if self.selected > 0 {
            self.selected -= 1;
        } else if self.cfg.selection_wrap {
            self.selected = n - 1;
        }
    }

    fn select_up(&mut self) {
        self.keyboard_moved();
        if self.selected >= self.columns {
            self.selected -= self.columns;
        }
    }

    fn select_down(&mut self) {
        self.keyboard_moved();
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        self.selected = (self.selected + self.columns).min(n - 1);
    }

    fn select_page(&mut self, down: bool) {
        self.keyboard_moved();
        let n = self.shown.len();
        if n == 0 {
            return;
        }
        let jump = self.cfg.page_jump_items as usize;
        let cur = self.selected;
        self.selected = if down {
            if cur + jump < n {
                cur + jump
            } else if self.cfg.selection_wrap && cur == n - 1 {
                0
            } else {
                n - 1
            }
        } else if cur >= jump {
            cur - jump
        } else if self.cfg.selection_wrap && cur == 0 {
            n - 1
        } else {
            0
        };
    }

    // ---- surface --------------------------------------------------------------------

    fn preview_visible(&self) -> bool {
        self.preview.is_some()
            && !self.emergency
            && self.actions_menu.is_none()
            && !self.input_only()
    }

    fn input_only(&self) -> bool {
        self.dmenu.as_ref().is_some_and(|d| d.input_only)
    }

    /// The box's size in logical pixels.
    fn box_size(&self) -> (f32, f32) {
        let mut w = self.params.width.map_or(BOX_W, |v| v.max(1) as f32);
        let mut h = self.params.height.map_or(BOX_H, |v| v.max(1) as f32);
        if self.params.min_width.is_some() || self.params.max_width.is_some() {
            let list = (BOX_W - 2.0 * PAD)
                .max(self.params.min_width.unwrap_or(0) as f32)
                .min(self.params.max_width.map_or(f32::MAX, |v| v as f32));
            w = list + 2.0 * PAD;
        }
        if self.preview_visible() && self.params.width.is_none() {
            w = w.max(2.0 * PAD + LIST_W_WITH_PREVIEW + GAP + PREVIEW_W);
        }
        if self.input_only() {
            h = 2.0 * PAD + INPUT_H;
        } else if self.params.min_height.is_some() || self.params.max_height.is_some() {
            let content = self
                .content_height()
                .max(self.params.min_height.unwrap_or(0) as f32);
            let content = content.min(self.params.max_height.map_or(f32::MAX, |v| v as f32));
            h = 2.0 * PAD + self.search_height() + content + self.hints_height();
        }
        (w.round(), h.round())
    }

    fn search_height(&self) -> f32 {
        if self.params.no_search {
            0.0
        } else {
            INPUT_H + GAP
        }
    }

    fn hints_height(&self) -> f32 {
        if self.hints_hidden() { 0.0 } else { HINTS_H }
    }

    fn content_height(&self) -> f32 {
        (0..self.shown.len())
            .map(|i| self.row_height(i))
            .sum::<f32>()
    }

    fn spec(&self) -> Spec {
        let (w, h) = self.box_size();
        let s = &self.cfg.shell;
        let mut spec = Spec {
            layer_shell: !self.cfg.as_window,
            layer: match s.layer {
                Layer::Top => window::Layer::Top,
                Layer::Overlay => window::Layer::Overlay,
            },
            anchor: [s.anchor_top, s.anchor_right, s.anchor_bottom, s.anchor_left],
            margin: [0; 4],
            exclusive_zone: s.exclusive_zone,
            keyboard: if self.cfg.force_keyboard_focus {
                Keyboard::Exclusive
            } else {
                Keyboard::OnDemand
            },
            namespace: "rwalker".into(),
            width: (w + 2.0 * SHADOW) as u32,
            height: (h + 2.0 * SHADOW) as u32,
            transparent: true,
            blur: None,
            title: "rwalker".into(),
            app_id: "rwalker".into(),
            resizable: false,
            min_size: (0, 0),
            // Hidden, keep the surface (and the device), so showing is
            // immediate.
            keep_when_hidden: !self.cfg.release_gpu_when_hidden,
        };
        if self.cfg.ext_background_effect_blur {
            spec.blur = Some(Blur {
                x: SHADOW,
                y: SHADOW,
                w,
                h,
                radius: self.cfg.blur_corner_radius as f32,
            });
        }
        spec
    }

    fn show(&mut self, cx: &mut Cx) {
        if !self.visible {
            return;
        }
        let spec = self.spec();
        if self.shown_spec.as_ref() != Some(&spec) || !cx.visible() {
            self.shown_spec = Some(spec.clone());
            cx.show = Some(spec);
        }
    }

    // ---- images -----------------------------------------------------------------------

    /// The image id for `source` at `size` logical pixels, loading it on
    /// first use.
    fn image(&mut self, ui: &Ui, source: Source, size: f32) -> Option<u64> {
        let px = (size * ui.scale).round().max(1.0) as u32;
        let key = icons::key(&source, px);
        match self.images.get(&key) {
            Some(ImageState::Ready) if ui.images.contains(key) => Some(key),
            Some(ImageState::Loading | ImageState::Failed) => None,
            _ => {
                self.images.insert(key, ImageState::Loading);
                self.loader.load(source, px);
                None
            }
        }
    }

    fn update_preview(&mut self) {
        let item = self.selected_item().cloned();
        let wanted = item.filter(|i| {
            !self.cfg.providers.ignore_preview.contains(&i.provider)
                && (!i.preview.is_empty() || !i.preview_type.is_empty())
                && self.actions_menu.is_none()
        });
        let Some(item) = wanted else {
            self.preview = None;
            return;
        };
        let key = format!(
            "{}\0{}\0{}\0{}",
            item.provider, item.identifier, item.preview_type, item.preview
        );
        if self.preview.as_ref().is_some_and(|(k, _, _)| *k == key) {
            return;
        }
        self.preview_generation += 1;
        let g = self.preview_generation;
        self.preview = preview::start(&item, g, &self.post).map(|c| (key, c, g));
    }

    // ---- drawing ------------------------------------------------------------------------

    fn hints_hidden(&self) -> bool {
        self.params.no_hints
            || self.cfg.hide_action_hints
            || self.actions_menu.is_some()
            || (self.is_dmenu() && self.cfg.hide_action_hints_dmenu)
            || self.input_only()
    }

    /// The keybind hints: (provider-level, item).
    fn hints(&self) -> (Vec<Action>, Vec<Action>) {
        if self.hints_hidden() {
            return (Vec::new(), Vec::new());
        }
        let filter = |mut hints: Vec<Action>, len: usize| -> Vec<Action> {
            if !self.prefix_provider.is_empty() {
                hints.retain(|a| a.action != "menus:parent");
            }
            let mut out: Vec<Action> = if self.cfg.actions_as_menu {
                hints.into_iter().filter(|h| h.bind == "Return").collect()
            } else {
                hints
                    .into_iter()
                    .filter(|h| !(self.cfg.hide_return_action && h.bind == "Return"))
                    .collect()
            };
            if self.cfg.actions_as_menu
                && (len > 1 || self.global_actions.as_ref().is_some_and(|g| !g.is_empty()))
                && let Some(a) = self.binds.show_actions()
            {
                out.push(a);
            }
            out
        };
        let item = match self.selected_item() {
            Some(i) if !i.actions.is_empty() => {
                let h = keys::hints(&self.cfg, &self.hint_provider(&i.provider), &i.actions);
                let len = h.len();
                filter(h, len)
            }
            _ => Vec::new(),
        };
        let global = match &self.global_actions {
            Some(g) if !self.cfg.actions_as_menu && !self.global_provider.is_empty() => {
                let h = keys::hints(&self.cfg, &self.hint_provider(&self.global_provider), g);
                let len = h.len();
                filter(h, len)
            }
            _ => Vec::new(),
        };
        (global, item)
    }

    fn row_height(&self, i: usize) -> f32 {
        if self.columns > 1 {
            return 96.0;
        }
        let item = &self.rows[self.shown[i]].item;
        let text = self.text_size(item);
        let lines = text * 1.4
            + if self.has_subtext(item) {
                SUB * 1.4
            } else {
                0.0
            };
        let icon = if self.has_icon(item) {
            self.icon_size(item)
        } else {
            0.0
        };
        lines.max(icon).max(22.0) + 2.0 * ROW_PAD
    }

    fn text_size(&self, item: &Item) -> f32 {
        match item.provider.as_str() {
            "calc" => 24.0,
            "todo" if item.has_state("urgent") => 24.0,
            _ => TEXT,
        }
    }

    fn icon_size(&self, item: &Item) -> f32 {
        match item.provider.as_str() {
            "calc" => 48.0,
            _ => ICON,
        }
    }

    fn has_subtext(&self, item: &Item) -> bool {
        match item.provider.as_str() {
            "dmenu" | "symbols" | "unicode" => false,
            "files" | "clipboard" => true,
            "providerlist" => false,
            _ => !item.subtext.is_empty(),
        }
    }

    fn has_icon(&self, item: &Item) -> bool {
        match item.provider.as_str() {
            "dmenu" | "clipboard" | "actionmenu" | "emergency" => false,
            "todo" => item.has_state("creating") && !item.icon.is_empty(),
            "files" => true,
            _ => !item.icon.is_empty(),
        }
    }

    /// (main text, subtext) as Walker's providers render them.
    fn texts(&self, item: &Item) -> (String, String) {
        match item.provider.as_str() {
            "files" => {
                let p = Path::new(&item.text);
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| item.text.clone());
                let parent = p
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let home = crate::config::home().to_string_lossy().into_owned();
                let parent = match parent.strip_prefix(&home) {
                    Some(rest) if !home.is_empty() && home != "/" => format!("~{rest}"),
                    _ => parent,
                };
                (name, parent)
            }
            "clipboard" => {
                let text = if item.preview_type == "file" {
                    "Image".to_string()
                } else {
                    item.text
                        .trim()
                        .chars()
                        .take(100)
                        .map(|c| if c == '\n' { ' ' } else { c })
                        .collect()
                };
                let mut sub = crate::time::clipboard_time(
                    &item.subtext,
                    &self.cfg.providers.clipboard.time_format,
                );
                if item.has_state("pinned") {
                    sub.push_str(" ✦");
                }
                (text, sub)
            }
            "providerlist" => {
                let sub = self
                    .cfg
                    .providers
                    .prefixes
                    .iter()
                    .find(|p| p.provider == item.identifier)
                    .map(|p| format!("( {} )", p.prefix))
                    .unwrap_or_default();
                (item.text.clone(), sub)
            }
            _ => (item.text.clone(), item.subtext.clone()),
        }
    }

    /// The glyph shown in place of an icon, if any.
    fn glyph(&self, item: &Item) -> Option<String> {
        match item.provider.as_str() {
            "symbols" => (!item.icon.is_empty()).then(|| item.icon.clone()),
            "unicode" => u32::from_str_radix(&item.icon, 16)
                .ok()
                .and_then(char::from_u32)
                .map(String::from),
            _ if !item.icon.is_empty()
                && !item.icon.is_ascii()
                && !Path::new(&item.icon).is_absolute() =>
            {
                Some(item.icon.clone())
            }
            _ => None,
        }
    }

    fn draw(&mut self, ui: &mut Ui, cx: &mut Cx) {
        // New images go into the atlas before anything is drawn.
        for (key, d) in self.decoded.drain(..) {
            ui.images.insert(key, d.w, d.h, d.rgba);
            self.images.insert(key, ImageState::Ready);
        }
        let t = self.theme;
        let (bw, bh) = self.box_size();
        let bx = ((ui.width - bw) / 2.0).round();
        let by = ((ui.height - bh) / 2.0).round();
        let card = Rect::new(bx, by, bw, bh);

        // Clicks outside the box (on the shadow margin) close, as on the
        // area around it.
        if ui.pressed()
            && !card.contains(ui.mouse())
            && self.cfg.click_to_close
            && !self.cfg.disable_mouse
        {
            self.quit(true, cx);
            return;
        }

        ui.shadow(card, Color(0x000000, 77), 20.0, 19.0, 0.0, 19.0);
        ui.shadow(card, Color(0x000000, 56), 20.0, 6.0, 0.0, 15.0);
        ui.rect(card, t.window(), 20.0);
        ui.outline(card, t.border(), 20.0, 1.0);
        let mut inner = card.inset(PAD, PAD);

        if !self.error.is_empty() {
            let lines = self.error.lines().count().max(1) as f32;
            let h = lines * 20.0 + 20.0;
            let r = Rect::new(inner.x, inner.y, inner.w, h);
            ui.rect(r, t.error_bg.color(), 0.0);
            ui.paragraph(
                r.x + 10.0,
                r.y + 10.0,
                r.w - 20.0,
                &self.error.clone(),
                14.0,
                t.error_fg.color(),
            );
            inner.y += h + GAP;
            inner.h -= h + GAP;
        }

        if !self.params.no_search {
            let r = Rect::new(inner.x, inner.y, inner.w, INPUT_H);
            self.draw_input(ui, r);
            inner.y += INPUT_H + GAP;
            inner.h -= INPUT_H + GAP;
        }
        if self.input_only() {
            return;
        }
        let hints = self.hints();
        let show_hints = !self.hints_hidden() && !(hints.0.is_empty() && hints.1.is_empty());
        if !self.hints_hidden() {
            inner.h -= HINTS_H;
        }
        let content = inner;
        let preview_on = self.preview_visible();
        let list_r = if preview_on {
            Rect::new(
                content.x,
                content.y,
                (content.w - PREVIEW_W - GAP).max(100.0),
                content.h,
            )
        } else {
            content
        };
        if preview_on {
            let pr = Rect::new(
                list_r.right() + GAP,
                content.y,
                content.right() - list_r.right() - GAP,
                content.h,
            );
            self.draw_preview(ui, pr);
        }
        self.draw_list(ui, list_r, cx);
        if show_hints {
            let r = Rect::new(inner.x, inner.bottom(), inner.w, HINTS_H);
            self.draw_hints(ui, r, hints, cx);
        }
    }

    fn draw_input(&mut self, ui: &mut Ui, r: Rect) {
        let t = self.theme;
        let style = EditStyle {
            multiline: false,
            password: self.dmenu.as_ref().is_some_and(|d| d.password),
            escape_unfocuses: false,
            bg: Some(t.input_bg()),
            border: None,
            focus_border: None,
            radius: 10.0,
            pad: 10.0,
            size: TEXT,
            text: t.text(),
            placeholder: t.muted(0.5),
            caret: t.text(),
        };
        if self.caret_to_end {
            ui.set_caret(id("input", INPUT), self.input.len());
            self.caret_to_end = false;
        }
        ui.focus = Some(id("input", INPUT));
        let placeholder = self.input_placeholder.clone();
        if self.cfg.disable_mouse {
            ui.blocked = true;
        }
        let edit =
            ui.text_edit_styled(id("input", INPUT), r, &mut self.input, &placeholder, &style);
        ui.blocked = false;
        if edit == Edit::Changed {
            self.on_input_changed();
        }
    }

    fn draw_list(&mut self, ui: &mut Ui, r: Rect, cx: &mut Cx) {
        let t = self.theme;
        if let Some(status) = &self.status {
            ui.text_in(r, status, TEXT, t.text(), Align::Center);
            return;
        }
        if self.waiting && !self.emergency {
            ui.text_in(
                r,
                "Waiting for relephant/elephant...",
                TEXT,
                t.text(),
                Align::Center,
            );
            return;
        }
        if self.shown.is_empty() {
            if self.query_done || self.filtering() {
                let ph = if self.list_placeholder.is_empty() {
                    "No Results".to_string()
                } else {
                    self.list_placeholder.clone()
                };
                ui.text_in(r, &ph, TEXT, t.text(), Align::Center);
            }
            return;
        }
        let list_id = id("list", LIST);
        let n = self.shown.len();
        let cols = self.columns.max(1);
        // Row offsets (rows can differ in height).
        let mut tops = Vec::with_capacity(n.div_ceil(cols) + 1);
        let mut y = 0.0;
        for row in 0..n.div_ceil(cols) {
            tops.push(y);
            y += self.row_height(row * cols);
        }
        let total = y;
        if self.scroll_to_selected {
            self.scroll_to_selected = false;
            let row = self.selected / cols;
            let (top, bottom) = (tops[row], tops[row] + self.row_height(row * cols));
            let off = ui.scroll_offset(list_id);
            if top < off {
                ui.set_scroll_offset(list_id, top);
            } else if bottom > off + r.h {
                ui.set_scroll_offset(list_id, bottom - r.h);
            }
        }
        // Mouse: active again once the pointer moves.
        let mouse = ui.mouse();
        if mouse != self.last_mouse {
            if self.last_mouse.0 >= 0.0 {
                self.mouse_active = true;
            }
            self.last_mouse = mouse;
        }
        let y0 = ui.begin_scroll(list_id, r);
        let off = r.y - y0;
        let cell_w = r.w / cols as f32;
        let mut clicked = None;
        for row in 0..tops.len() {
            let top = tops[row];
            let h = self.row_height(row * cols);
            if top + h < off || top > off + r.h {
                continue;
            }
            for col in 0..cols {
                let i = row * cols + col;
                if i >= n {
                    break;
                }
                let cell = Rect::new(r.x + col as f32 * cell_w, y0 + top, cell_w, h);
                let res = ui.interact(id("row", i as u64), cell);
                if res.clicked && self.mouse_active && !self.cfg.disable_mouse {
                    clicked = Some(i);
                }
                self.draw_row(ui, cell, i);
            }
        }
        ui.end_scroll(list_id, r, total);
        if let Some(i) = clicked {
            let double = self
                .last_click
                .is_some_and(|(j, at)| j == i && at.elapsed().as_millis() < 400);
            self.selected = i;
            self.last_click = Some((i, Instant::now()));
            if self.cfg.single_click_activation || double {
                self.activate_default(cx);
                cx.again = true;
            }
        }
    }

    fn draw_row(&mut self, ui: &mut Ui, cell: Rect, i: usize) {
        let t = self.theme;
        let item = self.rows[self.shown[i]].item.clone();
        let selected = i == self.selected;
        if selected {
            ui.rect(cell, t.selected(), 10.0);
        }
        let mut alpha = 1.0;
        if (item.provider == "todo" && item.has_state("done"))
            || (item.provider == "bluetooth" && item.has_state("disconnected"))
        {
            alpha = if item.provider == "todo" { 0.25 } else { 0.5 };
        }
        let current = self
            .dmenu
            .as_ref()
            .and_then(|d| d.current)
            .is_some_and(|c| item.identifier == c.to_string());
        let fg = if current {
            t.accent.shade(1.6).color()
        } else {
            t.fg.alpha(alpha).color()
        };
        let muted = t.fg.alpha(0.5 * alpha).color();
        let (text, sub) = self.texts(&item);

        if self.columns > 1 {
            // Grid: the glyph or icon above, the text below.
            let inner = cell.inset(ROW_PAD, ROW_PAD);
            let top = Rect::new(inner.x, inner.y, inner.w, 44.0);
            if let Some(g) = self.glyph(&item) {
                ui.text_in(top, &g, 28.0, fg, Align::Center);
            } else if self.has_icon(&item) {
                let src = icon_source(&item);
                if let Some(k) = self.image(ui, src, ICON) {
                    ui.image_fit(
                        Rect::new(top.x + (top.w - ICON) / 2.0, top.y + 6.0, ICON, ICON),
                        k,
                        255,
                        0.0,
                    );
                }
            }
            ui.text_in(
                Rect::new(inner.x, inner.y + 48.0, inner.w, 20.0),
                &text,
                SUB,
                fg,
                Align::Center,
            );
            return;
        }

        let inner = cell.inset(ROW_PAD, ROW_PAD);
        let mut x = inner.x;
        // Quick activation label on the right.
        let mut right = inner.right();
        if !self.params.hide_qa
            && !self.cfg.hide_quick_activation
            && let Some(label) = self
                .cfg
                .keybinds
                .quick_activate
                .as_ref()
                .and_then(|q| q.get(i))
        {
            let w = ui.measure(label, TEXT) + 20.0;
            let qr = Rect::new(right - w, inner.y + (inner.h - 36.0) / 2.0, w, 36.0);
            ui.rect(qr, t.selected(), 5.0);
            ui.text_in(qr, label, TEXT, fg, Align::Center);
            right -= w + GAP;
        }
        if let Some(g) = self.glyph(&item) {
            let size = if matches!(item.provider.as_str(), "symbols" | "unicode") {
                24.0
            } else {
                28.0
            };
            let w = size * 1.4;
            ui.text_in(
                Rect::new(x, inner.y, w, inner.h),
                &g,
                size,
                fg,
                Align::Center,
            );
            x += w + GAP;
        } else if self.has_icon(&item) {
            let size = self.icon_size(&item);
            let src = icon_source(&item);
            if let Some(k) = self.image(ui, src, size) {
                let ir = Rect::new(x, inner.y + (inner.h - size) / 2.0, size, size);
                ui.image_fit(ir, k, (255.0 * alpha) as u8, 0.0);
            }
            x += size + GAP;
        }
        let text_r = Rect::new(x, inner.y, (right - x).max(0.0), inner.h);
        let ts = self.text_size(&item);
        if item.provider == "providerlist" {
            let w = ui.measure(&text, ts);
            ui.text_in(
                Rect::new(text_r.x, text_r.y, text_r.w, text_r.h),
                &text,
                ts,
                fg,
                Align::Left,
            );
            if !sub.is_empty() {
                let sr = Rect::new(
                    text_r.x + w + 8.0,
                    text_r.y,
                    (text_r.w - w - 8.0).max(0.0),
                    text_r.h,
                );
                ui.text_in(sr, &sub, ts, t.fg.alpha(0.75).color(), Align::Left);
            }
            return;
        }
        let has_sub = self.has_subtext(&item) && !sub.is_empty();
        if has_sub {
            let th = ts * 1.4;
            let sh = SUB * 1.4;
            let top = text_r.y + (text_r.h - th - sh) / 2.0;
            ui.text_in(
                Rect::new(text_r.x, top, text_r.w, th),
                &text,
                ts,
                fg,
                Align::Left,
            );
            ui.text_in(
                Rect::new(text_r.x, top + th, text_r.w, sh),
                &sub,
                SUB,
                muted,
                Align::Left,
            );
        } else if !text.is_empty() {
            ui.text_in(text_r, &text, ts, fg, Align::Left);
        }
    }

    fn draw_preview(&mut self, ui: &mut Ui, r: Rect) {
        let t = self.theme;
        ui.outline(r, t.accent.alpha(0.25).color(), 10.0, 1.0);
        let Some((_, content, _)) = self.preview.clone() else {
            return;
        };
        let inner = r.inset(10.0, 10.0);
        match content {
            Content::Text(text) => {
                let pid = id("preview", PREVIEW);
                let y = ui.begin_scroll(pid, inner);
                let h = ui.paragraph(inner.x, y, inner.w - 6.0, &text, 13.0, t.text());
                ui.end_scroll(pid, inner, h);
            }
            Content::Picture(path) => {
                let px = inner.w.max(inner.h).min(512.0);
                if let Some(k) = self.image(ui, Source::Picture(path), px) {
                    ui.image_fit(inner, k, 255, 6.0);
                }
            }
            Content::Info(rows) => {
                let mut y = inner.y;
                for (k, v) in rows {
                    ui.text_in(
                        Rect::new(inner.x, y, inner.w, 18.0),
                        &k,
                        12.0,
                        t.muted(0.5),
                        Align::Left,
                    );
                    y += 18.0;
                    y += ui.paragraph(inner.x, y, inner.w, &v, 13.0, t.text()) + 8.0;
                }
            }
            Content::Loading => {}
        }
    }

    fn draw_hints(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        (global, item): (Vec<Action>, Vec<Action>),
        cx: &mut Cx,
    ) {
        let t = self.theme;
        ui.rect(Rect::new(r.x, r.y + GAP, r.w, 1.0), t.separator(), 0.0);
        let row = Rect::new(r.x, r.y + GAP + 10.0, r.w, r.h - GAP - 10.0);
        let mut clicked: Option<Action> = None;
        // Item hints right-aligned, provider-level ones from the left.
        let mut x = row.x;
        for (n, a) in global.iter().enumerate() {
            let w = self.draw_hint(ui, x, row, a, id("ghint", n as u64), &mut clicked);
            x += w + GAP;
        }
        let widths: Vec<f32> = item.iter().map(|a| self.hint_width(ui, a)).collect();
        let total: f32 = widths.iter().sum::<f32>() + GAP * item.len().saturating_sub(1) as f32;
        let mut x = row.right() - total;
        for (n, a) in item.iter().enumerate() {
            self.draw_hint(ui, x, row, a, id("ihint", n as u64), &mut clicked);
            x += widths[n] + GAP;
        }
        let _ = t;
        if let Some(a) = clicked
            && let Some(sel) = self.selected_item().cloned()
        {
            let query = self.input.clone();
            self.send_activate(Some(&sel), &sel.provider.clone(), &query, &a);
            self.handle_after(a.after, &query, cx);
            cx.again = true;
        }
    }

    fn hint_texts(&self, a: &Action) -> (String, String) {
        let bind = if self.cfg.keybind_symbols {
            keys::format_symbols(&a.bind)
        } else {
            a.bind.clone()
        };
        (a.label().to_string(), bind.to_lowercase())
    }

    fn hint_width(&self, ui: &mut Ui, a: &Action) -> f32 {
        let (label, bind) = self.hint_texts(a);
        (ui.measure(&label, HINT) + 10.0).max(ui.measure(&bind, HINT))
    }

    fn draw_hint(
        &mut self,
        ui: &mut Ui,
        x: f32,
        row: Rect,
        a: &Action,
        hid: u64,
        clicked: &mut Option<Action>,
    ) -> f32 {
        let t = self.theme;
        let (label, bind) = self.hint_texts(a);
        let w = self.hint_width(ui, a);
        let area = Rect::new(x, row.y, w, row.h);
        let res = ui.interact(hid, area);
        if res.clicked && !self.cfg.disable_mouse {
            *clicked = Some(a.clone());
        }
        let opacity = if res.hovered { 0.75 } else { 0.5 };
        let lw = ui.measure(&label, HINT) + 10.0;
        let lr = Rect::new(x + (w - lw) / 2.0, row.y, lw, 20.0);
        ui.outline(lr, t.fg.alpha(opacity).color(), 4.0, 1.0);
        ui.text_in(lr, &label, HINT, t.fg.alpha(opacity).color(), Align::Center);
        ui.text_in(
            Rect::new(x, row.y + 22.0, w, 16.0),
            &bind,
            HINT,
            t.fg.alpha(0.35 * opacity * 2.0).color(),
            Align::Center,
        );
        w
    }
}

/// The provider list plus Walker's own providers.
fn with_builtin(mut list: Vec<String>) -> Vec<String> {
    list.extend(["dmenu", "actionmenu", "emergency"].map(String::from));
    list
}

fn icon_source(item: &Item) -> Source {
    if item.provider == "files" {
        Source::FileType(item.text.clone().into())
    } else {
        Source::Icon(item.icon.clone())
    }
}

fn spawn_sh(cmd: &str) {
    use std::process::{Command, Stdio};
    if let Err(e) = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        eprintln!("failed to run '{cmd}': {e}");
    }
}

/// Sends a dmenu result (once).
fn emit(d: &mut Dmenu, text: &str) {
    match d.out.take() {
        Some(Output::Client(mut reply)) => reply.send(0, text),
        Some(Output::Stdout) => println!("{text}"),
        None => {}
    }
}

/// Ends a dmenu call without a result (exit code 130 for the client).
fn cancel(d: &mut Dmenu) {
    if let Some(Output::Client(mut reply)) = d.out.take() {
        reply.send(130, "");
    }
}

impl window::App for Walker {
    fn start(&mut self, cx: &mut Cx) {
        if let Some(args) = self.initial.take() {
            self.command_line(args, Reply::none(), None, cx);
        } else if self.service && !self.cfg.release_gpu_when_hidden {
            // Ready to show before the first request.
            cx.prepare = Some(self.spec());
        }
    }

    fn build(&mut self, ui: &mut Ui, cx: &mut Cx) {
        self.scale = ui.scale;
        if !self.visible {
            return;
        }
        // Keys in the order they came: bindings first, then typing.
        let keys: Vec<(usize, KeyEvent)> = ui.keys().map(|(i, k)| (i, k.clone())).collect();
        for (i, k) in keys {
            ui.consume_key(i);
            if !self.visible {
                break;
            }
            if self.on_key(&k, cx) {
                continue;
            }
            if self.params.no_search {
                continue;
            }
            if ui.text_edit_key(id("input", INPUT), &mut self.input, &k, false)
                == Some(Edit::Changed)
            {
                self.on_input_changed();
            }
        }
        if !self.visible {
            return;
        }
        if std::mem::take(&mut self.pending_select_single) {
            self.activate_default(cx);
            if !self.visible {
                return;
            }
        }
        self.update_preview();
        self.draw(ui, cx);
        if self.visible {
            self.show(cx);
        }
    }

    fn woken(&mut self, cx: &mut Cx) -> bool {
        // Known while hidden too (a prepared or parked surface).
        self.scale = cx.scale();
        let mut any = false;
        while let Ok(msg) = self.rx.try_recv() {
            self.handle(msg, cx);
            any = true;
        }
        if self.visible {
            self.update_preview();
            self.show(cx);
        }
        any && self.visible
    }

    fn clicked_outside(&mut self, cx: &mut Cx) {
        if self.cfg.click_to_close && !self.cfg.disable_mouse && self.visible {
            self.quit(true, cx);
        }
    }

    fn closed(&mut self, cx: &mut Cx) {
        if self.visible {
            self.quit(true, cx);
        }
    }

    fn theme(&self) -> qui::Theme {
        qui::Theme::DARK
    }
}
