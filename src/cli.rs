//! Walker's command line, parsed like GLib does: `--name value`,
//! `--name=value`, `-x value`, `-xvalue`, and grouped short flags (`-dN`).

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    pub version: bool,
    pub help: bool,
    /// Run as the resident service (`--gapplication-service`, as before).
    pub service: bool,
    pub nosearch: bool,
    pub nohints: bool,
    pub inputonly: bool,
    pub password: bool,
    pub selectsingle: bool,
    pub index: bool,
    pub provider: Option<String>,
    pub set: Option<String>,
    pub placeholder: Option<String>,
    pub height: Option<i64>,
    pub minheight: Option<i64>,
    pub maxheight: Option<i64>,
    pub width: Option<i64>,
    pub minwidth: Option<i64>,
    pub maxwidth: Option<i64>,
    pub current: Option<i64>,
    pub theme: Option<String>,
    pub dmenu: bool,
    pub close: bool,
    pub hideqa: bool,
    pub keepopen: bool,
    pub exit: bool,
}

pub const HELP: &str = "Usage:
  walker [OPTION…]

Options:
  -v, --version              show version
  -n, --nosearch             hide search input
  -N, --nohints              hide keybind hints
  -I, --inputonly            only show input. dmenu only.
  -x, --password             use as password input. sets dmenu automatically.
  -X, --selectsingle         auto-select single entry
  -i, --index                prints the selected index instead of its value. dmenu only.
  -m, --provider=PROVIDER    exclusive provider to query
  -s, --set=SET              provider set to use
  -p, --placeholder=TEXT     input placeholder.
  -h, --height=N             forced height. concerned with overall box.
  --minheight=N              min height. concerned with scrolled content.
  --maxheight=N              max height. concerned with scrolled content.
  -c, --current=N            mark current value. dmenu only.
  -w, --width=N              forced width. concerned with overall box.
  --minwidth=N               min width. concerned with scrolled content.
  --maxwidth=N               max width. concerned with scrolled content.
  -t, --theme=NAME           theme to use
  -d, --dmenu                dmenu
  -q, --close                closes walker when open
  -H, --hideqa               hides quick activation buttons
  -k, --keepopen             keep walker open after selection. only when using service. dmenu only.
  -e, --exit                 exit after this dmenu call. only when using service. dmenu only
  --gapplication-service     run as the resident service
  --help                     show this help
";

enum Kind {
    Flag(fn(&mut Args)),
    Text(fn(&mut Args, String)),
    Int(fn(&mut Args, i64)),
}

fn option(name: &str) -> Option<Kind> {
    use Kind::*;
    Some(match name {
        "version" | "v" => Flag(|a| a.version = true),
        "help" | "?" => Flag(|a| a.help = true),
        "gapplication-service" | "service" => Flag(|a| a.service = true),
        "nosearch" | "n" => Flag(|a| a.nosearch = true),
        "nohints" | "N" => Flag(|a| a.nohints = true),
        "inputonly" | "I" => Flag(|a| a.inputonly = true),
        "password" | "x" => Flag(|a| a.password = true),
        "selectsingle" | "X" => Flag(|a| a.selectsingle = true),
        "index" | "i" => Flag(|a| a.index = true),
        "dmenu" | "d" => Flag(|a| a.dmenu = true),
        "close" | "q" => Flag(|a| a.close = true),
        "hideqa" | "H" => Flag(|a| a.hideqa = true),
        "keepopen" | "k" => Flag(|a| a.keepopen = true),
        "exit" | "e" => Flag(|a| a.exit = true),
        "provider" | "m" => Text(|a, v| a.provider = Some(v)),
        "set" | "s" => Text(|a, v| a.set = Some(v)),
        "placeholder" | "p" => Text(|a, v| a.placeholder = Some(v)),
        "theme" | "t" => Text(|a, v| a.theme = Some(v)),
        "height" | "h" => Int(|a, v| a.height = Some(v)),
        "minheight" => Int(|a, v| a.minheight = Some(v)),
        "maxheight" => Int(|a, v| a.maxheight = Some(v)),
        "width" | "w" => Int(|a, v| a.width = Some(v)),
        "minwidth" => Int(|a, v| a.minwidth = Some(v)),
        "maxwidth" => Int(|a, v| a.maxwidth = Some(v)),
        "current" | "c" => Int(|a, v| a.current = Some(v)),
        _ => return None,
    })
}

pub fn parse<I: IntoIterator<Item = String>>(argv: I) -> Result<Args, String> {
    let mut args = Args::default();
    let mut it = argv.into_iter();
    while let Some(arg) = it.next() {
        // Long option, with the value after '=' or as the next argument.
        let (names, inline): (Vec<String>, Option<String>) =
            if let Some(long) = arg.strip_prefix("--") {
                match long.split_once('=') {
                    Some((n, v)) => (vec![n.to_string()], Some(v.to_string())),
                    None => (vec![long.to_string()], None),
                }
            } else if let Some(short) = arg.strip_prefix('-').filter(|s| !s.is_empty()) {
                // Grouped short flags; an option with a value takes the rest.
                let chars: Vec<char> = short.chars().collect();
                let mut names = Vec::new();
                let mut inline = None;
                for (i, c) in chars.iter().enumerate() {
                    let name = c.to_string();
                    let takes_value = matches!(option(&name), Some(Kind::Text(_) | Kind::Int(_)));
                    names.push(name);
                    if takes_value {
                        let rest: String = chars[i + 1..].iter().collect();
                        if !rest.is_empty() {
                            inline = Some(rest);
                        }
                        break;
                    }
                }
                (names, inline)
            } else {
                return Err(format!("Unknown argument: {arg}"));
            };
        let mut inline = inline;
        for name in names {
            let kind = option(&name).ok_or_else(|| format!("Unknown option {arg}"))?;
            match kind {
                Kind::Flag(set) => set(&mut args),
                Kind::Text(set) => {
                    let v = inline
                        .take()
                        .or_else(|| it.next())
                        .ok_or_else(|| format!("Missing argument for {arg}"))?;
                    set(&mut args, v);
                }
                Kind::Int(set) => {
                    let v = inline
                        .take()
                        .or_else(|| it.next())
                        .ok_or_else(|| format!("Missing argument for {arg}"))?;
                    let n = v
                        .trim()
                        .parse()
                        .map_err(|_| format!("Cannot parse integer value “{v}” for {arg}"))?;
                    set(&mut args, n);
                }
            }
        }
    }
    if args.password {
        args.dmenu = true;
        args.inputonly = true;
    }
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Args {
        parse(s.split_whitespace().map(String::from)).unwrap()
    }

    #[test]
    fn forms() {
        let a = p("-m files --theme=dark -dN --width 300 -h500 -c 2");
        assert_eq!(a.provider.as_deref(), Some("files"));
        assert_eq!(a.theme.as_deref(), Some("dark"));
        assert!(a.dmenu && a.nohints);
        assert_eq!(
            (a.width, a.height, a.current),
            (Some(300), Some(500), Some(2))
        );
        assert!(p("--gapplication-service").service);
        let a = p("-x");
        assert!(a.dmenu && a.inputonly && a.password);
        assert!(parse(["--nope".to_string()]).is_err());
        assert!(parse(["-m".to_string()]).is_err());
    }
}
