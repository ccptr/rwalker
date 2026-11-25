# rwalker

A launcher for the relephant data provider (the Rust rewrite of
[elephant](https://github.com/abenz1267/elephant)), or the Go elephant itself,
written from scratch after [Walker](https://github.com/abenz1267/walker).
It reads Walker's config file and follows its behaviour, but has its own command
line, and draws with [qui](https://github.com/ccptr/qui): Vulkan through `ash`,
and qui's own Wayland client for the layer-shell surface (or X11).

```sh
cargo build --release          # target/release/rwalker
cargo test
```

Cargo fetches qui from its git repository, at the commit pinned in
`Cargo.toml`. Arch Linux: `cd packaging/arch && makepkg -si` packages the
committed HEAD.

Runtime needs: a Wayland compositor with `wlr-layer-shell` (Hyprland, niri,
sway, KDE; elsewhere it opens a normal window), a Vulkan driver, libwayland,
libxkbcommon and fontconfig. Without Wayland it runs on X11 (libxcb and
libxkbcommon-x11), as a borderless window above the others. `relephant` or
the Go `elephant` must be in `PATH`. rwalker uses relephant (`relephant listproviders`,
`$XDG_RUNTIME_DIR/relephant/relephant.sock`) and falls back to elephant
(`elephant listproviders`, `$XDG_RUNTIME_DIR/elephant/elephant.sock`) when
relephant isn't installed. With both installed, the one whose socket exists
is used (relephant if both run); if neither runs yet, rwalker waits for
whichever socket appears first.

## Use

```sh
rwalker --service                  # the resident service (start it with the session)
rwalker                            # open the launcher, or close it if open
rwalker --close                    # close it if open
rwalker -p files                   # query one provider
rwalker -s myset                   # query a provider set from the config
printf 'a\nb\n' | rwalker -d       # dmenu: prints the chosen line; exit 130 if cancelled
printf 'a\nb\n' | rwalker -d --index --current 1
rwalker --password                 # prints what was typed, hidden while typing
rwalker --help                     # everything
```

`rwalker` hands its arguments (and, for dmenu, its stdin) to the service over
`$XDG_RUNTIME_DIR/rwalker.sock` and prints the result. Without a service,
`rwalker` runs on its own and exits when closed. Options follow the usual
conventions: `--name value` or `--name=value`, `-p value` or `-pvalue`, grouped
short switches. dmenu-only options without `--dmenu` are an error, and line
numbers (`--index`, `--current`) count from 0, empty lines included.

`relephant menu <name>` (or `elephant menu <name>`) opens a menu in the
running service, as with Walker (the provider service asks through its own
subscription, not the command line).

## Opening instantly

The service keeps everything needed to show the launcher while it's hidden:
the Vulkan device, the swapchain and the surfaces, which are *parked* rather
than destroyed (the layer surface's role is dropped, so the compositor shows
nothing). It prepares them at startup, at the output's scale (the compositor
tells it before anything is shown), and after each close it fetches the results
a plain open will show and loads their icons at that scale. Opening gives the
surface back its layer role; when the compositor's configure arrives, the
complete first frame is drawn and the window mapped with it. Fresh results are
queried too and swapped in as a whole if they differ.

`release_gpu_when_hidden = true` (default `false`) frees the device and
surfaces while hidden instead: no GPU memory then, but each open takes about
28 ms.

## What's the same

* **Config:** Walker's format, read from `~/.config/rwalker/config.toml`
  (copy `~/.config/walker/config.toml` there to keep yours; themes go in
  `~/.config/rwalker/themes/`). It is merged over the same defaults
  (`resources/config.toml`, Walker's own) with Walker's rules: prefixes merge
  by provider, actions by name, `unset = true` removes one.
  `RWALKER_<SETTING>` overrides a top-level setting (`RWALKER_THEME=dark`), and
  `RWALKER_ICON_THEME` picks the icon theme.
* **Keybinds:** GDK key names (`"ctrl shift d"`, `"Page_Down"`), the per-provider
  action tables, `fallback`, provider-level actions from elephant, after-actions
  (`Close`, `KeepOpen`, `AsyncReload`, …), quick activation (F1–F4), the actions
  menu, exact search and argument delimiters.
* **Providers:** the elephant protocol is unchanged, and items render as in
  Walker: file names with `~`-shortened folders, clipboard times ("5 minutes
  ago", ✦ for pinned), symbol and unicode glyphs, the symbols grid, provider
  prefixes in the provider list, calc's large result.
* **dmenu:** the same features (index output, a current line, choosing a sole
  match, password and input-only modes, staying open across calls), fuzzy
  filtering as in Walker.
* **Window:** the layer, anchors, exclusive zone and keyboard mode from
  `[shell]`, `as_window`, `click_to_close`, `close_when_open`,
  `ext_background_effect_blur`, niri's `launch_on_empty_workspace`.

## What's different

* **Themes.** GTK themes (`layout.xml`, `item_*.xml`, CSS) can't be used: the
  layout is Walker's default theme, drawn directly. A theme still sets the
  colours: `themes/<name>/style.css` is read for the `@define-color` values
  the default theme uses (`window_bg_color`, `accent_bg_color`,
  `theme_fg_color`, `error_bg_color`, `error_fg_color`), including
  `lighter()`, `darker()`, `shade()`, `alpha()` and `mix()`.
* **Previews:** text, Pango markup (as plain text), images (PNG, JPEG, SVG),
  text files, folder listings, file details and command output. No PDF or video
  previews.
* **Not supported:** dragging files out of the list.
* **Fonts:** qui reads TrueType outlines and colour bitmap emoji (Noto Color
  Emoji). CFF-based fonts are skipped, so CJK text from Noto Sans CJK shows as
  boxes unless a TrueType CJK font is installed.
* **Command line:** rwalker's own (see `rwalker --help`), not Walker's GLib
  options. The binary, socket, window title, app id and layer namespace are
  `rwalker`.
* **`release_gpu_when_hidden`** (new): see above.
* **`relephant listproviders`** (or `elephant listproviders`) runs in the
  background, so a slow service doesn't delay the window. Lines may have a
  tab-separated suffix (relephant prints `name<TAB>pretty name<TAB>source`).

## Measurements

Intel HD 620, Mesa, release build, the service with the default config, in a
headless sway; times are from the request reaching the service to the first
frame presented (the compositor's configure round trip included):

| | scale 1 | scale 1.5 | scale 2 |
|---|---|---|---|
| Open | 0.5–0.9 ms | 0.7–1.1 ms | 0.8–1.2 ms |
| First open after starting the service (glyphs rasterized, atlas uploaded) | 2.3 ms | 2.8 ms | 3 ms |

`rwalker` started to the window mapped: about 2.5 ms, mostly starting the
process. Memory, shown or hidden: 22 MB RSS and 34–36 MB of GPU memory at scale 1.
With `release_gpu_when_hidden = true`: 12.7 MB RSS and no GPU memory while
hidden, and opening takes 28–30 ms. The binary is 3.2 MB.

## Layout

```
src/main.rs      entry: service, client or standalone
src/app.rs       the launcher: Walker's logic and the drawing
src/elephant.rs  relephant/elephant connections (main, menus, bluetooth)
src/proto.rs     the elephant protocol's protobuf messages, encoded by hand
src/config.rs    config loading and merging
src/keys.rs      keybinds and hints
src/icons.rs     icon themes (GTK's icon-theme.cache), MIME icons, decoding
src/preview.rs   previews
src/theme.rs     colours from style.css
src/ipc.rs       the service socket
src/niri.rs      niri's event stream (auto-launch)
src/cli.rs       the command line
```

## License

GPL-3.0, like Walker, whose default config this embeds.
