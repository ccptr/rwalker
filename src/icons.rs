//! Icons and pictures: XDG icon-theme lookup, file-type icons, and
//! decoding (PNG, SVG, JPEG) on a loader thread.
//!
//! Themes are looked up through GTK's `icon-theme.cache` where a theme has
//! one (memory-mapped; a hash lookup per icon), else by checking each
//! directory of the theme for the file.

use crate::app::Msg;
use crate::elephant::Post;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum Source {
    /// An icon-theme name, or an absolute path.
    Icon(String),
    /// A picture file, scaled to fit.
    Picture(PathBuf),
    /// The icon for a file's type.
    FileType(PathBuf),
}

/// A decoded image: straight-alpha RGBA.
pub struct Decoded {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

pub fn key(source: &Source, px: u32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut h);
    px.hash(&mut h);
    // Never the high bit: vkui uses it for colour glyphs.
    h.finish() & !(1 << 63)
}

pub struct Loader {
    tx: Sender<(u64, Source, u32)>,
}

impl Loader {
    pub fn start(post: Post) -> Loader {
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("rwalker-icons".into())
            .spawn(move || run(rx, post))
            .expect("spawn icon thread");
        Loader { tx }
    }

    /// Loads `source` to fit `px`×`px`; the result arrives as
    /// [`Msg::Image`] with `key(source, px)`.
    pub fn load(&self, source: Source, px: u32) -> u64 {
        let k = key(&source, px);
        let _ = self.tx.send((k, source, px));
        k
    }
}

fn run(rx: Receiver<(u64, Source, u32)>, post: Post) {
    let mut themes = Themes::new();
    let mut mimes: Option<Mimes> = None;
    while let Ok((key, source, px)) = rx.recv() {
        let path = match &source {
            Source::Icon(name) if Path::new(name).is_absolute() => Some(PathBuf::from(name)),
            Source::Icon(name) => themes.find(name, px),
            Source::Picture(p) => Some(p.clone()),
            Source::FileType(p) => {
                let names = mimes.get_or_insert_with(Mimes::load).icon_names(p);
                names.iter().find_map(|n| themes.find(n, px))
            }
        };
        let image = path.and_then(|p| decode_file(&p, px));
        post.send(Msg::Image { key, image });
    }
}

/// Decodes an image file, scaled down (never up, except SVG) to fit
/// `px`×`px`.
pub fn decode_file(path: &Path, px: u32) -> Option<Decoded> {
    let data = std::fs::read(path).ok()?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let decoded =
        if ext == "svg" || ext == "svgz" || data.starts_with(b"<?xml") || data.starts_with(b"<svg")
        {
            decode_svg(&data, px)?
        } else if data.starts_with(b"\x89PNG") {
            let (w, h, rgba) = vkui::image::decode_png(&data)?;
            Decoded { w, h, rgba }
        } else if data.starts_with(&[0xff, 0xd8]) {
            decode_jpeg(&data)?
        } else {
            return None;
        };
    Some(fit(decoded, px))
}

fn fit(d: Decoded, px: u32) -> Decoded {
    if d.w <= px && d.h <= px {
        return d;
    }
    let f = px as f32 / d.w.max(d.h) as f32;
    let (w, h) = (
        ((d.w as f32 * f).round() as u32).max(1),
        ((d.h as f32 * f).round() as u32).max(1),
    );
    Decoded {
        w,
        h,
        rgba: vkui::image::resize(&d.rgba, d.w, d.h, w, h),
    }
}

fn decode_svg(data: &[u8], px: u32) -> Option<Decoded> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(data, &usvg::Options::default()).ok()?;
    let size = tree.size();
    let f = px as f32 / size.width().max(size.height());
    let (w, h) = (
        ((size.width() * f).round() as u32).max(1),
        ((size.height() * f).round() as u32).max(1),
    );
    let mut pixmap = tiny_skia::Pixmap::new(w, h)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(f, f),
        &mut pixmap.as_mut(),
    );
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for p in pixmap.pixels() {
        let c = p.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(Decoded { w, h, rgba })
}

fn decode_jpeg(data: &[u8]) -> Option<Decoded> {
    use zune_jpeg::JpegDecoder;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(data, options);
    let rgba = decoder.decode().ok()?;
    let (w, h) = decoder.dimensions()?;
    Some(Decoded {
        w: w as u32,
        h: h as u32,
        rgba,
    })
}

// ---- icon themes ------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Fixed,
    Scalable,
    Threshold,
}

struct Dir {
    name: String,
    size: u32,
    scale: u32,
    kind: Kind,
    min: u32,
    max: u32,
    threshold: u32,
}

impl Dir {
    fn matches(&self, size: u32) -> bool {
        if self.scale != 1 {
            return false;
        }
        match self.kind {
            Kind::Fixed => self.size == size,
            Kind::Scalable => self.min <= size && size <= self.max,
            Kind::Threshold => {
                self.size.saturating_sub(self.threshold) <= size
                    && size <= self.size + self.threshold
            }
        }
    }

    fn distance(&self, size: u32) -> u32 {
        let s = size as i64;
        let d = match self.kind {
            Kind::Fixed => (self.size as i64 * self.scale as i64 - s).abs(),
            Kind::Scalable if s < self.min as i64 => self.min as i64 - s,
            Kind::Scalable if s > self.max as i64 => s - self.max as i64,
            Kind::Threshold if s < (self.size as i64 - self.threshold as i64) => {
                self.min as i64 - s
            }
            Kind::Threshold if s > (self.size as i64 + self.threshold as i64) => {
                s - self.max as i64
            }
            _ => 0,
        };
        // Prefer larger icons scaled down over smaller ones scaled up.
        let bias = if (self.size * self.scale) < size {
            1
        } else {
            0
        };
        (d.unsigned_abs() as u32) * 2 + bias
    }
}

/// GTK's `icon-theme.cache`.
struct Cache {
    data: memmap2::Mmap,
    dirs: Vec<String>,
}

fn be16(d: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*d.get(o)?, *d.get(o + 1)?]))
}
fn be32(d: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(d.get(o..o + 4)?.try_into().ok()?))
}
fn cstr(d: &[u8], o: usize) -> Option<&str> {
    let end = o + d.get(o..)?.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&d[o..end]).ok()
}

impl Cache {
    fn open(root: &Path) -> Option<Cache> {
        let path = root.join("icon-theme.cache");
        let file = std::fs::File::open(&path).ok()?;
        // The cache is stale if the theme directory changed after it.
        let cache_time = file.metadata().ok()?.modified().ok()?;
        if std::fs::metadata(root).ok()?.modified().ok()? > cache_time {
            return None;
        }
        let data = unsafe { memmap2::Mmap::map(&file) }.ok()?;
        if be16(&data, 0)? != 1 {
            return None;
        }
        let list = be32(&data, 8)? as usize;
        let n = be32(&data, list)? as usize;
        let mut dirs = Vec::with_capacity(n);
        for i in 0..n.min(4096) {
            dirs.push(cstr(&data, be32(&data, list + 4 + i * 4)? as usize)?.to_string());
        }
        Some(Cache { data, dirs })
    }

    /// (directory name, has png, has svg, has xpm) for each image of `icon`.
    fn lookup(&self, icon: &str) -> Vec<(&str, u16)> {
        self.lookup_inner(icon).unwrap_or_default()
    }

    fn lookup_inner(&self, icon: &str) -> Option<Vec<(&str, u16)>> {
        let d = &self.data[..];
        let hash_off = be32(d, 4)? as usize;
        let buckets = be32(d, hash_off)?;
        if buckets == 0 {
            return None;
        }
        // GTK hashes signed chars.
        let bytes = icon.as_bytes();
        let mut h: u32 = *bytes.first()? as i8 as i32 as u32;
        for &b in &bytes[1..] {
            h = (h << 5).wrapping_sub(h).wrapping_add(b as i8 as i32 as u32);
        }
        let mut off = be32(d, hash_off + 4 + (h % buckets) as usize * 4)? as usize;
        let mut guard = 0;
        while off != 0xffff_ffff && guard < 10_000 {
            guard += 1;
            let name = cstr(d, be32(d, off + 4)? as usize)?;
            if name == icon {
                let list = be32(d, off + 8)? as usize;
                let n = be32(d, list)? as usize;
                let mut out = Vec::new();
                for i in 0..n.min(1024) {
                    let img = list + 4 + i * 8;
                    let dir = be16(d, img)? as usize;
                    let flags = be16(d, img + 2)?;
                    out.push((self.dirs.get(dir)?.as_str(), flags));
                }
                return Some(out);
            }
            off = be32(d, off)? as usize;
        }
        None
    }
}

struct Theme {
    dirs: Vec<Dir>,
    inherits: Vec<String>,
    roots: Vec<(PathBuf, Option<Cache>)>,
}

fn icon_bases() -> Vec<PathBuf> {
    let home = crate::config::home();
    let mut v = vec![home.join(".icons")];
    let data_home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".local/share"));
    v.push(data_home.join("icons"));
    let dirs =
        std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    v.extend(
        dirs.split(':')
            .filter(|d| !d.is_empty())
            .map(|d| PathBuf::from(d).join("icons")),
    );
    v.push("/usr/share/pixmaps".into());
    v
}

/// The icon theme the desktop uses (GTK settings, then gsettings).
fn theme_name() -> String {
    if let Ok(t) = std::env::var("RWALKER_ICON_THEME") {
        return t;
    }
    let ini = |p: PathBuf| -> Option<String> {
        let s = std::fs::read_to_string(p).ok()?;
        s.lines().find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == "gtk-icon-theme-name").then(|| v.trim().trim_matches('"').to_string())
        })
    };
    let cfg = crate::config::config_dir();
    let xdg = cfg.parent().map(Path::to_path_buf).unwrap_or_default();
    if let Some(t) = ini(xdg.join("gtk-4.0/settings.ini")) {
        return t;
    }
    if let Ok(out) = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "icon-theme"])
        .stderr(std::process::Stdio::null())
        .output()
    {
        let t = String::from_utf8_lossy(&out.stdout)
            .trim()
            .trim_matches('\'')
            .to_string();
        if !t.is_empty() {
            return t;
        }
    }
    ini(xdg.join("gtk-3.0/settings.ini")).unwrap_or_else(|| "Adwaita".into())
}

struct Themes {
    bases: Vec<PathBuf>,
    loaded: HashMap<String, Option<Theme>>,
    chain: Vec<String>,
    found: HashMap<(String, u32), Option<PathBuf>>,
}

impl Themes {
    fn new() -> Themes {
        let mut t = Themes {
            bases: icon_bases(),
            loaded: HashMap::new(),
            chain: Vec::new(),
            found: HashMap::new(),
        };
        let mut chain = Vec::new();
        t.collect_chain(&theme_name(), &mut chain);
        if !chain.iter().any(|c| c == "hicolor") {
            chain.push("hicolor".into());
        }
        t.chain = chain;
        t
    }

    fn collect_chain(&mut self, name: &str, chain: &mut Vec<String>) {
        if chain.iter().any(|c| c == name) || chain.len() > 16 {
            return;
        }
        let inherits = match self.theme(name) {
            Some(t) => t.inherits.clone(),
            None => return,
        };
        chain.push(name.to_string());
        for parent in inherits {
            self.collect_chain(&parent, chain);
        }
    }

    fn theme(&mut self, name: &str) -> Option<&Theme> {
        if !self.loaded.contains_key(name) {
            let t = self.load(name);
            self.loaded.insert(name.to_string(), t);
        }
        self.loaded.get(name)?.as_ref()
    }

    fn load(&self, name: &str) -> Option<Theme> {
        let roots: Vec<PathBuf> = self
            .bases
            .iter()
            .map(|b| b.join(name))
            .filter(|p| p.is_dir())
            .collect();
        let index = roots
            .iter()
            .find_map(|r| std::fs::read_to_string(r.join("index.theme")).ok())?;
        let sections = parse_ini(&index);
        let main = sections.get("Icon Theme")?;
        let mut dir_names: Vec<String> = Vec::new();
        for key in ["Directories", "ScaledDirectories"] {
            if let Some(v) = main.get(key) {
                dir_names.extend(
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                );
            }
        }
        let dirs = dir_names
            .into_iter()
            .filter_map(|name| {
                let s = sections.get(name.as_str())?;
                let num = |k: &str| s.get(k).and_then(|v| v.trim().parse::<u32>().ok());
                let size = num("Size")?;
                let kind = match s.get("Type").map(|t| t.trim()) {
                    Some("Fixed") => Kind::Fixed,
                    Some("Scalable") => Kind::Scalable,
                    _ => Kind::Threshold,
                };
                Some(Dir {
                    size,
                    scale: num("Scale").unwrap_or(1),
                    kind,
                    min: num("MinSize").unwrap_or(size),
                    max: num("MaxSize").unwrap_or(size),
                    threshold: num("Threshold").unwrap_or(2),
                    name,
                })
            })
            .collect();
        let inherits = main
            .get("Inherits")
            .map(|v| {
                v.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let roots = roots.into_iter().map(|r| {
            let cache = Cache::open(&r);
            (r, cache)
        });
        Some(Theme {
            dirs,
            inherits,
            roots: roots.collect(),
        })
    }

    fn find(&mut self, icon: &str, px: u32) -> Option<PathBuf> {
        let k = (icon.to_string(), px);
        if let Some(hit) = self.found.get(&k) {
            return hit.clone();
        }
        let chain = self.chain.clone();
        let found = chain
            .iter()
            .find_map(|t| self.find_in(t, icon, px))
            .or_else(|| {
                ["png", "svg", "xpm"]
                    .iter()
                    .map(|e| PathBuf::from(format!("/usr/share/pixmaps/{icon}.{e}")))
                    .find(|p| p.is_file())
            });
        self.found.insert(k, found.clone());
        found
    }

    fn find_in(&mut self, theme: &str, icon: &str, px: u32) -> Option<PathBuf> {
        let t = self.theme(theme)?;
        // (distance, path): exact matches have distance 0.
        let mut best: Option<(u32, PathBuf)> = None;
        let mut consider = |dir: &Dir, path: PathBuf| {
            let d = if dir.matches(px) {
                0
            } else {
                dir.distance(px) + 1
            };
            if best.as_ref().is_none_or(|(b, _)| d < *b) {
                best = Some((d, path));
            }
        };
        for (root, cache) in &t.roots {
            match cache {
                Some(cache) => {
                    for (dir_name, flags) in cache.lookup(icon) {
                        let Some(dir) = t.dirs.iter().find(|d| d.name == dir_name) else {
                            continue;
                        };
                        // 4: png, 2: svg, 1: xpm.
                        let ext = if flags & 4 != 0 {
                            "png"
                        } else if flags & 2 != 0 {
                            "svg"
                        } else if flags & 1 != 0 {
                            "xpm"
                        } else {
                            continue;
                        };
                        consider(dir, root.join(dir_name).join(format!("{icon}.{ext}")));
                    }
                }
                None => {
                    for dir in &t.dirs {
                        for ext in ["png", "svg"] {
                            let p = root.join(&dir.name).join(format!("{icon}.{ext}"));
                            if p.is_file() {
                                consider(dir, p);
                                break;
                            }
                        }
                    }
                }
            }
        }
        best.map(|(_, p)| p)
    }
}

fn parse_ini(s: &str) -> HashMap<String, HashMap<String, String>> {
    let mut out: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut section = String::new();
    for line in s.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.to_string();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            out.entry(section.clone())
                .or_default()
                .insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

// ---- file types -----------------------------------------------------------------------

/// File extension → MIME type, from the shared MIME database's globs.
struct Mimes {
    by_suffix: HashMap<String, String>,
    generic: HashMap<String, String>,
}

impl Mimes {
    fn load() -> Mimes {
        let mut by_suffix = HashMap::new();
        let mut generic = HashMap::new();
        for base in ["/usr/share/mime", "/usr/local/share/mime"] {
            if let Ok(s) = std::fs::read_to_string(format!("{base}/globs2")) {
                // weight:mime:glob, highest weight first.
                for line in s.lines().filter(|l| !l.starts_with('#')) {
                    let mut parts = line.splitn(3, ':');
                    let (_, mime, glob) = (parts.next(), parts.next(), parts.next());
                    let (Some(mime), Some(glob)) = (mime, glob) else {
                        continue;
                    };
                    let glob = glob.split(':').next().unwrap_or(glob);
                    if let Some(ext) = glob.strip_prefix("*.")
                        && !ext.contains(['*', '?', '['])
                    {
                        by_suffix
                            .entry(ext.to_lowercase())
                            .or_insert_with(|| mime.to_string());
                    }
                }
            }
            if let Ok(s) = std::fs::read_to_string(format!("{base}/generic-icons")) {
                for line in s.lines() {
                    if let Some((m, i)) = line.split_once(':') {
                        generic
                            .entry(m.to_string())
                            .or_insert_with(|| i.to_string());
                    }
                }
            }
        }
        Mimes { by_suffix, generic }
    }

    /// Icon names to try for a file, most specific first.
    fn icon_names(&self, path: &Path) -> Vec<String> {
        if path.is_dir() || path.to_string_lossy().ends_with('/') {
            return vec!["folder".into(), "inode-directory".into()];
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        // The longest matching suffix ("tar.gz" before "gz").
        let mime = name
            .char_indices()
            .filter(|&(_, c)| c == '.')
            .find_map(|(i, _)| self.by_suffix.get(&name[i + 1..]));
        let mut names = Vec::new();
        if let Some(mime) = mime {
            names.push(mime.replace('/', "-"));
            if let Some(g) = self.generic.get(mime) {
                names.push(g.clone());
            }
            if let Some((top, _)) = mime.split_once('/') {
                names.push(format!("{top}-x-generic"));
            }
        }
        names.push("text-x-generic".into());
        names.push("unknown".into());
        names
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dir_matching() {
        let fixed = Dir {
            name: "32x32/apps".into(),
            size: 32,
            scale: 1,
            kind: Kind::Fixed,
            min: 32,
            max: 32,
            threshold: 2,
        };
        assert!(fixed.matches(32) && !fixed.matches(48));
        let scalable = Dir {
            name: "scalable/apps".into(),
            size: 128,
            scale: 1,
            kind: Kind::Scalable,
            min: 8,
            max: 512,
            threshold: 2,
        };
        assert!(scalable.matches(40));
        assert!(fixed.distance(48) > 0);
    }

    #[test]
    fn decodes_svg() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="red"/></svg>"#;
        let d = decode_svg(svg, 32).unwrap();
        assert_eq!((d.w, d.h), (32, 16));
        assert_eq!(&d.rgba[..4], &[255, 0, 0, 255]);
    }
}
