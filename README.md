# walker (rewrite)

A from-scratch rewrite of [Walker](https://github.com/abenz1267/walker), the
launcher for the [elephant](https://github.com/abenz1267/elephant) data
provider. It keeps Walker's command line, config file, socket and behaviour,
but replaces GTK4 with [vkui](../rlocalsend/crates/gui): Vulkan rendering
through `ash`, and vkui's own Wayland client for the layer-shell surface.

```sh
cargo build --release          # target/release/walker
cargo test
```

Runtime needs: a Wayland compositor with `wlr-layer-shell` (Hyprland, niri,
sway, KDE; elsewhere it opens a normal window), a Vulkan driver, libwayland,
libxkbcommon and fontconfig. elephant must be in `PATH` (either the Go one or
the Rust rewrite).

## Use

Same as Walker:

```sh
walker --gapplication-service      # the resident service (start it with the session)
walker                             # show / hide it
walker -m files                    # one provider
printf 'a\nb\n' | walker -d        # dmenu: prints the choice; exit 130 if cancelled
walker --help                      # all flags
```

`walker` hands its arguments (and, for dmenu, its stdin) to the service over
`$XDG_RUNTIME_DIR/walker/walker.sock` and prints the result. A connection that
sends nothing opens the launcher, as with GTK Walker's socket. Without a
service, `walker` runs on its own and exits when closed.

`elephant menu <name>` opens a menu in the running service, as before.

## What's the same

* **Config:** `~/.config/walker/config.toml`, merged over the same defaults
  (`resources/config.toml`, Walker's own) with Walker's rules: prefixes merge
  by provider, actions by name, `unset = true` removes one. `WALKER_<SETTING>`
  overrides a top-level setting.
* **Keybinds:** GDK key names (`"ctrl shift d"`, `"Page_Down"`), the per-provider
  action tables, `fallback`, provider-level actions from elephant, after-actions
  (`Close`, `KeepOpen`, `AsyncReload`, …), quick activation (F1–F4), the actions
  menu, exact search and argument delimiters.
* **Providers:** the elephant protocol is unchanged, and items render as in
  Walker: file names with `~`-shortened folders, clipboard times ("5 minutes
  ago", ✦ for pinned), symbol and unicode glyphs, the symbols grid, provider
  prefixes in the provider list, calc's large result.
* **dmenu:** `--index`, `--current`, `--selectsingle`, `--keepopen`, `--exit`,
  `--password`, `--inputonly`, fuzzy filtering as in Walker.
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
* **Not supported:** dragging files out of the list, X11.
* **Fonts:** vkui reads TrueType outlines and colour bitmap emoji (Noto Color
  Emoji). CFF-based fonts are skipped, so CJK text from Noto Sans CJK shows as
  boxes unless a TrueType CJK font is installed.
* **`release_gpu_when_hidden`** (default `true`, a new setting): hiding frees
  the Vulkan device, so the hidden service holds no GPU memory. Showing then
  takes about 27 ms instead of 4 ms.
* **`elephant listproviders`** runs in the background, so a slow elephant
  doesn't delay the window. Lines may have a tab-separated suffix (the Rust
  elephant prints `name<TAB>source`).

## Measurements

Intel HD 620, Mesa, release build, the service with the default config:

| | |
|---|---|
| Hidden, before first show | 7 MB RSS, no GPU memory |
| Shown | 21.7 MB RSS, 36 MB GPU memory (28.8 MB is the driver's baseline) |
| Hidden after showing | 13 MB RSS, no GPU memory (21.7 MB and 28.8 MB GPU with `release_gpu_when_hidden = false`) |
| Show to first frame | 27 ms (4 ms keeping the device) |
| Binary | 3.1 MB |

## Layout

```
src/main.rs      command line: service, client or standalone
src/app.rs       the launcher: Walker's logic and the drawing
src/elephant.rs  elephant connections (main, menus, bluetooth)
src/proto.rs     elephant's protobuf messages, encoded by hand
src/config.rs    config loading and merging
src/keys.rs      keybinds and hints
src/icons.rs     icon themes (GTK's icon-theme.cache), MIME icons, decoding
src/preview.rs   previews
src/theme.rs     colours from style.css
src/ipc.rs       the service socket
src/niri.rs      niri's event stream (auto-launch)
src/cli.rs       Walker's flags
```

## License

GPL-3.0, like Walker, whose default config this embeds.
