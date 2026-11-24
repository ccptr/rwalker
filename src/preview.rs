//! Item previews (`preview` / `preview_type`): text, Pango markup (shown
//! as plain text), files and command output. Files and commands are read
//! on a thread; the result arrives as [`Msg::Preview`].

use crate::app::Msg;
use crate::elephant::Post;
use crate::proto::Item;
use std::path::{Path, PathBuf};

/// Longest text shown.
const MAX_TEXT: usize = 32 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    /// A picture file (loaded through the icon loader).
    Picture(PathBuf),
    /// A file that can't be shown: its details.
    Info(Vec<(String, String)>),
    Loading,
}

/// What an item previews, if anything: (cache key, immediate content).
pub fn start(item: &Item, generation: u64, post: &Post) -> Option<Content> {
    match item.preview_type.as_str() {
        "text" => Some(Content::Text(item.preview.clone())),
        "pango" => Some(Content::Text(strip_markup(&item.preview))),
        "file" => {
            let path = if item.preview.is_empty() {
                item.text.clone()
            } else {
                item.preview.clone()
            };
            let path = PathBuf::from(path.strip_prefix("file://").unwrap_or(&path));
            if is_picture(&path) {
                return Some(Content::Picture(path));
            }
            let post = post.clone();
            std::thread::spawn(move || {
                post.send(Msg::Preview {
                    generation,
                    content: file(&path),
                });
            });
            Some(Content::Loading)
        }
        "command" => {
            let cmd = item.preview.clone();
            let post = post.clone();
            std::thread::spawn(move || {
                let out = std::process::Command::new("sh")
                    .arg("-c")
                    .arg(&cmd)
                    .stdin(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .output();
                let text = match out {
                    Ok(o) => {
                        let mut t = String::from_utf8_lossy(&o.stdout).into_owned();
                        if t.trim().is_empty() {
                            t = String::from_utf8_lossy(&o.stderr).into_owned();
                        }
                        truncate(strip_ansi(&t))
                    }
                    Err(e) => format!("Command failed: {e}"),
                };
                post.send(Msg::Preview {
                    generation,
                    content: Content::Text(text),
                });
            });
            Some(Content::Loading)
        }
        _ if !item.preview.is_empty() => Some(Content::Text(item.preview.clone())),
        _ => None,
    }
}

fn is_picture(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "svg") && path.is_file()
}

fn file(path: &Path) -> Content {
    let Ok(meta) = std::fs::metadata(path) else {
        return Content::Text(path.display().to_string());
    };
    if meta.is_dir() {
        let mut names: Vec<String> = std::fs::read_dir(path)
            .map(|rd| {
                rd.flatten()
                    .map(|e| {
                        let mut n = e.file_name().to_string_lossy().into_owned();
                        if e.file_type().is_ok_and(|t| t.is_dir()) {
                            n.push('/');
                        }
                        n
                    })
                    .collect()
            })
            .unwrap_or_default();
        names.sort_by_key(|n| (!n.ends_with('/'), n.to_lowercase()));
        names.truncate(500);
        return Content::Text(names.join("\n"));
    }
    // Text if the start has no NUL bytes and is UTF-8.
    if let Ok(mut f) = std::fs::File::open(path) {
        use std::io::Read;
        let mut buf = vec![0u8; MAX_TEXT];
        let n = f.read(&mut buf).unwrap_or(0);
        buf.truncate(n);
        if n == 0 || (!buf.contains(&0) && valid_utf8_prefix(&buf)) {
            return Content::Text(String::from_utf8_lossy(&buf).into_owned());
        }
    }
    let mut info = vec![
        (
            "Name".to_string(),
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ),
        ("Size".to_string(), human_size(meta.len())),
    ];
    if let Ok(m) = meta.modified() {
        let t: chrono::DateTime<chrono::Local> = m.into();
        info.push((
            "Modified".to_string(),
            t.format("%Y-%m-%d %H:%M").to_string(),
        ));
    }
    info.push(("Path".to_string(), path.display().to_string()));
    Content::Info(info)
}

/// UTF-8, allowing a character cut off at the end.
fn valid_utf8_prefix(b: &[u8]) -> bool {
    match std::str::from_utf8(b) {
        Ok(_) => true,
        Err(e) => e.error_len().is_none(),
    }
}

pub fn human_size(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}

fn truncate(mut s: String) -> String {
    if s.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
    s
}

/// Removes terminal escape sequences (colour codes in command output).
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Pango markup as plain text: tags dropped, entities decoded.
pub fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup() {
        assert_eq!(
            strip_markup("<b>bold</b> &amp; <span foreground='red'>x</span> &lt;3"),
            "bold & x <3"
        );
    }

    #[test]
    fn ansi() {
        assert_eq!(strip_ansi("\x1b[1;31mred\x1b[0m ok"), "red ok");
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1_500_000), "1.5 MB");
    }
}
