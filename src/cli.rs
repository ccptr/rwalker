//! The command line. Long options take their value as `--name value` or
//! `--name=value`; the few short ones as `-p value` or `-pvalue`, and short
//! switches can be grouped (`-dh`). `--` ends the options.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    pub help: bool,
    pub version: bool,
    /// Run the resident service.
    pub service: bool,
    /// Close the launcher if it is open (and don't open it otherwise).
    pub close: bool,

    pub provider: Option<String>,
    pub set: Option<String>,
    pub theme: Option<String>,
    pub placeholder: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub min_width: Option<u32>,
    pub max_width: Option<u32>,
    pub min_height: Option<u32>,
    pub max_height: Option<u32>,
    pub no_search: bool,
    pub no_hints: bool,
    pub no_quick_activate: bool,

    pub dmenu: bool,
    pub index: bool,
    /// The line to highlight, counted from 0.
    pub current: Option<usize>,
    pub select_single: bool,
    pub input_only: bool,
    pub password: bool,
    pub keep_open: bool,
    pub last: bool,
}

pub const HELP: &str = "\
Usage: rwalker [OPTIONS]

Opens the launcher, or closes it if it is already open. The request goes to
the running service (rwalker --service) if there is one; otherwise rwalker
runs on its own until the launcher closes.

Options:
      --service              run the resident service
      --close                close the launcher if it is open
  -p, --provider NAME        query only the provider NAME
  -s, --set NAME             query the provider set NAME (from the config)
  -t, --theme NAME           use the theme NAME
      --placeholder TEXT     text shown in the empty search field
      --width PX             width of the launcher
      --height PX            height of the launcher
      --min-width PX         smallest width of the result list
      --max-width PX         largest width of the result list
      --min-height PX        smallest height of the result list
      --max-height PX        largest height of the result list
      --no-search            hide the search field
      --no-hints             hide the keybind hints
      --no-quick-activate    hide the quick-activation labels (F1-F4)
  -h, --help                 show this help
  -V, --version              show the version

Choosing a line from standard input (dmenu):
  -d, --dmenu                list stdin's lines; print the chosen one
      --index                print the chosen line's number (from 0) instead
      --current N            highlight line N (from 0)
      --select-single        choose the only remaining line without asking
      --input-only           show no list; print what was typed
      --password             like --input-only, with the typing hidden
      --keep-open            stay open after the choice, for the next --dmenu
                             call (service only)
      --last                 close after this choice, ending --keep-open

Exit status: 0 on success, 130 when a dmenu choice is cancelled, 1 on errors.
";

enum Kind {
    Switch(fn(&mut Args)),
    Text(fn(&mut Args, String)),
    Pixels(fn(&mut Args, u32)),
    Line(fn(&mut Args, usize)),
}

fn long(name: &str) -> Option<Kind> {
    use Kind::*;
    Some(match name {
        "help" => Switch(|a| a.help = true),
        "version" => Switch(|a| a.version = true),
        "service" => Switch(|a| a.service = true),
        "close" => Switch(|a| a.close = true),
        "provider" => Text(|a, v| a.provider = Some(v)),
        "set" => Text(|a, v| a.set = Some(v)),
        "theme" => Text(|a, v| a.theme = Some(v)),
        "placeholder" => Text(|a, v| a.placeholder = Some(v)),
        "width" => Pixels(|a, v| a.width = Some(v)),
        "height" => Pixels(|a, v| a.height = Some(v)),
        "min-width" => Pixels(|a, v| a.min_width = Some(v)),
        "max-width" => Pixels(|a, v| a.max_width = Some(v)),
        "min-height" => Pixels(|a, v| a.min_height = Some(v)),
        "max-height" => Pixels(|a, v| a.max_height = Some(v)),
        "no-search" => Switch(|a| a.no_search = true),
        "no-hints" => Switch(|a| a.no_hints = true),
        "no-quick-activate" => Switch(|a| a.no_quick_activate = true),
        "dmenu" => Switch(|a| a.dmenu = true),
        "index" => Switch(|a| a.index = true),
        "current" => Line(|a, v| a.current = Some(v)),
        "select-single" => Switch(|a| a.select_single = true),
        "input-only" => Switch(|a| a.input_only = true),
        "password" => Switch(|a| a.password = true),
        "keep-open" => Switch(|a| a.keep_open = true),
        "last" => Switch(|a| a.last = true),
        _ => return None,
    })
}

fn short(c: char) -> Option<&'static str> {
    Some(match c {
        'p' => "provider",
        's' => "set",
        't' => "theme",
        'd' => "dmenu",
        'h' => "help",
        'V' => "version",
        _ => return None,
    })
}

pub fn parse<I: IntoIterator<Item = String>>(argv: I) -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = argv.into_iter();
    while let Some(arg) = it.next() {
        if arg == "--" {
            if let Some(extra) = it.next() {
                return Err(format!("unexpected argument '{extra}'"));
            }
            break;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            let (name, inline) = match rest.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (rest, None),
            };
            let kind = long(name).ok_or_else(|| format!("unknown option '--{name}'"))?;
            apply(&mut args, kind, &format!("--{name}"), inline, &mut it)?;
        } else if let Some(group) = arg.strip_prefix('-').filter(|s| !s.is_empty()) {
            for (i, c) in group.char_indices() {
                let name = short(c).ok_or_else(|| format!("unknown option '-{c}'"))?;
                let kind = long(name).expect("short options name long ones");
                if let Kind::Switch(set) = kind {
                    set(&mut args);
                    continue;
                }
                // An option with a value takes the rest of the group.
                let rest = &group[i + c.len_utf8()..];
                let inline = (!rest.is_empty()).then(|| rest.to_string());
                apply(&mut args, kind, &format!("-{c}"), inline, &mut it)?;
                break;
            }
        } else {
            return Err(format!("unexpected argument '{arg}'"));
        }
    }
    if args.password {
        args.input_only = true;
    }
    if args.input_only {
        args.dmenu = true;
    }
    let dmenu_only = [
        (args.index, "--index"),
        (args.current.is_some(), "--current"),
        (args.select_single, "--select-single"),
        (args.keep_open, "--keep-open"),
        (args.last, "--last"),
    ];
    if !args.dmenu
        && let Some((_, name)) = dmenu_only.iter().find(|(set, _)| *set)
    {
        return Err(format!("{name} needs --dmenu"));
    }
    if args.service && args.close {
        return Err("--service and --close can't be combined".into());
    }
    Ok(args)
}

fn apply(
    args: &mut Args,
    kind: Kind,
    name: &str,
    inline: Option<String>,
    rest: &mut impl Iterator<Item = String>,
) -> Result<(), String> {
    let mut value = || {
        inline
            .clone()
            .or_else(|| rest.next())
            .ok_or_else(|| format!("{name} needs a value"))
    };
    match kind {
        Kind::Switch(set) => {
            if inline.is_some() {
                return Err(format!("{name} takes no value"));
            }
            set(args);
        }
        Kind::Text(set) => set(args, value()?),
        Kind::Pixels(set) => {
            let v = value()?;
            let n = v
                .trim()
                .parse()
                .map_err(|_| format!("{name}: '{v}' is not a size in pixels"))?;
            set(args, n);
        }
        Kind::Line(set) => {
            let v = value()?;
            let n = v
                .trim()
                .parse()
                .map_err(|_| format!("{name}: '{v}' is not a line number"))?;
            set(args, n);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse(s.split_whitespace().map(String::from))
    }

    #[test]
    fn forms() {
        let a = p("-p files --theme=dark --width 300 --max-height=500").unwrap();
        assert_eq!(a.provider.as_deref(), Some("files"));
        assert_eq!(a.theme.as_deref(), Some("dark"));
        assert_eq!((a.width, a.max_height), (Some(300), Some(500)));
        let a = p("-dpfiles --current 2 --index").unwrap();
        assert!(a.dmenu && a.index);
        assert_eq!(a.provider.as_deref(), Some("files"));
        assert_eq!(a.current, Some(2));
        assert!(p("--service").unwrap().service);
        assert_eq!(p("").unwrap(), Args::default());
    }

    #[test]
    fn implied_and_rejected() {
        let a = p("--password").unwrap();
        assert!(a.dmenu && a.input_only && a.password);
        assert!(p("--input-only").unwrap().dmenu);
        for bad in [
            "--nope",
            "-x",
            "-p",
            "--width wide",
            "--width -3",
            "--dmenu=yes",
            "--index",
            "--keep-open",
            "--service --close",
            "stray",
            "-- stray",
        ] {
            assert!(p(bad).is_err(), "{bad}");
        }
    }
}
