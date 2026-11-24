//! The look. The layout is Walker's default theme, drawn directly; a theme
//! (`~/.config/rwalker/themes/<name>/style.css`, or under
//! `additional_theme_location`) supplies its colours through the
//! `@define-color` names the default theme uses:
//! `window_bg_color`, `accent_bg_color`, `theme_fg_color`,
//! `error_bg_color`, `error_fg_color`. Values can be `#rgb`, `#rrggbb`,
//! `#rrggbbaa`, `rgb()`, `rgba()`, `@name`, and GTK's `lighter()`,
//! `darker()`, `shade()`, `alpha()` and `mix()`.

use std::collections::HashMap;
use std::path::PathBuf;
use vkui::Color;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgba(pub f32, pub f32, pub f32, pub f32);

impl Rgba {
    pub fn color(self) -> Color {
        let c = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        Color(
            (c(self.0) << 16) | (c(self.1) << 8) | c(self.2),
            c(self.3) as u8,
        )
    }

    /// GTK's `shade()`: scales lightness and saturation in HLS.
    pub fn shade(self, k: f32) -> Rgba {
        let (h, l, s) = rgb_to_hls(self.0, self.1, self.2);
        let (r, g, b) = hls_to_rgb(h, (l * k).clamp(0.0, 1.0), (s * k).clamp(0.0, 1.0));
        Rgba(r, g, b, self.3)
    }

    pub fn alpha(self, a: f32) -> Rgba {
        Rgba(self.0, self.1, self.2, (self.3 * a).clamp(0.0, 1.0))
    }

    pub fn mix(self, o: Rgba, k: f32) -> Rgba {
        let m = |a: f32, b: f32| a + (b - a) * k;
        Rgba(
            m(self.0, o.0),
            m(self.1, o.1),
            m(self.2, o.2),
            m(self.3, o.3),
        )
    }
}

fn rgb_to_hls(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max == min {
        return (0.0, l, 0.0);
    }
    let d = max - min;
    let s = if l <= 0.5 {
        d / (max + min)
    } else {
        d / (2.0 - max - min)
    };
    let mut h = if r == max {
        (g - b) / d
    } else if g == max {
        2.0 + (b - r) / d
    } else {
        4.0 + (r - g) / d
    } * 60.0;
    if h < 0.0 {
        h += 360.0;
    }
    (h, l, s)
}

fn hls_to_rgb(h: f32, l: f32, s: f32) -> (f32, f32, f32) {
    if s == 0.0 {
        return (l, l, l);
    }
    let m2 = if l <= 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let m1 = 2.0 * l - m2;
    let channel = |mut hue: f32| {
        hue = hue.rem_euclid(360.0);
        if hue < 60.0 {
            m1 + (m2 - m1) * hue / 60.0
        } else if hue < 180.0 {
            m2
        } else if hue < 240.0 {
            m1 + (m2 - m1) * (240.0 - hue) / 60.0
        } else {
            m1
        }
    };
    (channel(h + 120.0), channel(h), channel(h - 120.0))
}

/// Resolved colours.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub bg: Rgba,
    pub accent: Rgba,
    pub fg: Rgba,
    pub error_bg: Rgba,
    pub error_fg: Rgba,
}

impl Default for Theme {
    fn default() -> Theme {
        Theme::from_css(DEFAULT_CSS).unwrap()
    }
}

pub const DEFAULT_CSS: &str = "@define-color window_bg_color #1f1f28;
@define-color accent_bg_color #54546d;
@define-color theme_fg_color #f2ecbc;
@define-color error_bg_color #C34043;
@define-color error_fg_color #DCD7BA;
";

impl Theme {
    /// Colours from a style sheet's `@define-color`s; missing ones keep
    /// the default theme's.
    pub fn from_css(css: &str) -> Option<Theme> {
        let mut vars: HashMap<String, Rgba> = HashMap::new();
        if !std::ptr::eq(css, DEFAULT_CSS) {
            collect(DEFAULT_CSS, &mut vars);
        }
        collect(css, &mut vars);
        Some(Theme {
            bg: *vars.get("window_bg_color")?,
            accent: *vars.get("accent_bg_color")?,
            fg: *vars.get("theme_fg_color")?,
            error_bg: *vars.get("error_bg_color")?,
            error_fg: *vars.get("error_fg_color")?,
        })
    }

    /// Loads a theme by name; `None` if it doesn't exist.
    pub fn load(name: &str, extra: Option<&str>) -> Option<Theme> {
        if name == "default" && theme_file(name, extra).is_none() {
            return Some(Theme::default());
        }
        let css = std::fs::read_to_string(theme_file(name, extra)?).ok()?;
        Some(Theme::from_css(&css).unwrap_or_default())
    }

    pub fn exists(name: &str, extra: Option<&str>) -> bool {
        name == "default" || theme_file(name, extra).is_some()
    }

    // Derived colours, as the default style sheet uses them.
    pub fn window(&self) -> Color {
        self.bg.color()
    }
    pub fn border(&self) -> Color {
        self.accent.shade(0.7).color()
    }
    pub fn input_bg(&self) -> Color {
        self.bg.shade(1.3).color()
    }
    pub fn text(&self) -> Color {
        self.fg.color()
    }
    pub fn muted(&self, opacity: f32) -> Color {
        self.fg.alpha(opacity).color()
    }
    pub fn selected(&self) -> Color {
        self.accent.alpha(0.25).color()
    }
    pub fn separator(&self) -> Color {
        self.bg.shade(1.3).color()
    }
}

fn theme_file(name: &str, extra: Option<&str>) -> Option<PathBuf> {
    let mut dirs = vec![crate::config::config_dir().join("themes")];
    if let Some(e) = extra {
        dirs.push(PathBuf::from(e));
    }
    dirs.into_iter()
        .map(|d| d.join(name).join("style.css"))
        .find(|p| p.is_file())
}

fn collect(css: &str, vars: &mut HashMap<String, Rgba>) {
    let css = strip_comments(css);
    for stmt in css.split(';') {
        let stmt = stmt.trim();
        let Some(rest) = stmt.strip_prefix("@define-color") else {
            // Only the leading statements of a block can be definitions.
            if let Some(at) = stmt.rfind("@define-color") {
                collect(&stmt[at..], vars);
            }
            continue;
        };
        let rest = rest.trim();
        let Some((name, value)) = rest.split_once(char::is_whitespace) else {
            continue;
        };
        if let Some(c) = parse_color(value.trim(), vars) {
            vars.insert(name.to_string(), c);
        }
    }
}

fn strip_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = match rest[start + 2..].find("*/") {
            Some(end) => &rest[start + 2 + end + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    out
}

/// Parses a GTK CSS colour expression.
pub fn parse_color(s: &str, vars: &HashMap<String, Rgba>) -> Option<Rgba> {
    let s = s.trim();
    if let Some(name) = s.strip_prefix('@') {
        return vars.get(name).copied();
    }
    if let Some(hex) = s.strip_prefix('#') {
        let v = |i: usize, n: usize| {
            u8::from_str_radix(&hex[i..i + n], 16)
                .ok()
                .map(|x| x as f32 / 255.0)
        };
        let d = |i: usize| {
            u8::from_str_radix(&hex[i..i + 1], 16)
                .ok()
                .map(|x| (x * 17) as f32 / 255.0)
        };
        return match hex.len() {
            3 => Some(Rgba(d(0)?, d(1)?, d(2)?, 1.0)),
            4 => Some(Rgba(d(0)?, d(1)?, d(2)?, d(3)?)),
            6 => Some(Rgba(v(0, 2)?, v(2, 2)?, v(4, 2)?, 1.0)),
            8 => Some(Rgba(v(0, 2)?, v(2, 2)?, v(4, 2)?, v(6, 2)?)),
            _ => None,
        };
    }
    let open = s.find('(')?;
    let func = s[..open].trim();
    let inner = s[open + 1..].strip_suffix(')')?;
    let args = split_args(inner);
    let num = |a: &str| -> Option<f32> {
        let a = a.trim();
        match a.strip_suffix('%') {
            Some(p) => p.trim().parse::<f32>().ok().map(|v| v / 100.0),
            None => a.parse().ok(),
        }
    };
    match (func, args.as_slice()) {
        ("rgb" | "rgba", [r, g, b, rest @ ..]) => {
            let ch = |a: &str| -> Option<f32> {
                let a = a.trim();
                match a.strip_suffix('%') {
                    Some(p) => p.parse::<f32>().ok().map(|v| v / 100.0),
                    None => a.parse::<f32>().ok().map(|v| v / 255.0),
                }
            };
            let alpha = rest.first().and_then(|a| num(a)).unwrap_or(1.0);
            Some(Rgba(ch(r)?, ch(g)?, ch(b)?, alpha))
        }
        ("lighter", [c]) => Some(parse_color(c, vars)?.shade(1.3)),
        ("darker", [c]) => Some(parse_color(c, vars)?.shade(0.7)),
        ("shade", [c, k]) => Some(parse_color(c, vars)?.shade(num(k)?)),
        ("alpha", [c, a]) => Some(parse_color(c, vars)?.alpha(num(a)?)),
        ("mix", [a, b, k]) => Some(parse_color(a, vars)?.mix(parse_color(b, vars)?, num(k)?)),
        _ => None,
    }
}

/// Splits on commas outside parentheses.
fn split_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_colours() {
        let t = Theme::default();
        assert_eq!(t.window(), Color(0x1f1f28, 255));
        assert_eq!(t.text(), Color(0xf2ecbc, 255));
        assert_eq!(t.selected().1, 64);
    }

    #[test]
    fn expressions() {
        let css =
            "/* c */ @define-color base #102030;\n@define-color window_bg_color shade(@base, 1.0);
            @define-color accent_bg_color alpha(rgb(255, 0, 0), 0.5);
            .x { color: red; }
            @define-color theme_fg_color mix(#000, #fff, 0.5);";
        let t = Theme::from_css(css).unwrap();
        assert_eq!(t.window(), Color(0x102030, 255));
        assert_eq!(t.accent.color(), Color(0xff0000, 128));
        assert_eq!(t.text(), Color(0x808080, 255));
        // Unset ones fall back to the default theme's.
        assert_eq!(t.error_bg.color(), Color(0xc34043, 255));
    }

    #[test]
    fn shade_matches_gtk() {
        // GTK: lighter(#1f1f28) is #282834 (1.3× lightness and saturation).
        let c = Rgba(
            0x1f as f32 / 255.0,
            0x1f as f32 / 255.0,
            0x28 as f32 / 255.0,
            1.0,
        )
        .shade(1.3)
        .color();
        let Color(rgb, _) = c;
        let (r, b) = ((rgb >> 16) as i32, (rgb & 0xff) as i32);
        assert!((r - 0x28).abs() <= 2 && (b - 0x34).abs() <= 2, "{rgb:06x}");
    }
}
