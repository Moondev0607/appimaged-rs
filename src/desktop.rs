//! Creating and removing `.desktop` menu entries.

use crate::appimage;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use std::{fs, process};

/// Prefix of the files we own. We never touch anything else.
const PREFIX: &str = "appimaged-rs_";
const PATH_KEY: &str = "X-AppImage-Path=";
const STAMP_KEY: &str = "X-AppImage-Stamp=";

pub struct Dirs {
    applications: PathBuf,
    icons: PathBuf,
}

impl Dirs {
    pub fn new(data: &Path) -> Self {
        Dirs {
            applications: data.join("applications"),
            icons: data.join("appimaged-rs/icons"),
        }
    }

    pub fn create(&self) -> io::Result<()> {
        fs::create_dir_all(&self.applications)?;
        fs::create_dir_all(&self.icons)
    }

    /// Rebuilds the MIME cache behind "Open with". Best effort.
    pub fn refresh_database(&self) {
        let _ = process::Command::new("update-desktop-database")
            .arg(&self.applications)
            .status();
    }

    /// Writes the menu entry for an AppImage. Returns its name, or `None` if already up to date.
    pub fn integrate(&self, path: &Path) -> io::Result<Option<String>> {
        let text = path
            .to_str()
            .filter(|s| !s.contains(['\n', '\r']))
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "unsupported file name"))?;
        let meta = fs::metadata(path)?;
        let mtime = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let stamp = format!("{mtime}:{}", meta.len());

        let id = format!("{:016x}", fnv1a(text.as_bytes()));
        let entry = self.applications.join(format!("{PREFIX}{id}.desktop"));
        let stamp_line = format!("{STAMP_KEY}{stamp}");
        if fs::read_to_string(&entry).is_ok_and(|s| s.lines().any(|l| l == stamp_line)) {
            return Ok(None);
        }

        // Fails for anything that is not an ELF file, such as a half-started download.
        let offset = appimage::payload_offset(path)?;

        let mode = meta.permissions().mode();
        if mode & 0o100 == 0 {
            fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o100))?;
        }

        let source =
            appimage::read_file(path, offset, "*.desktop").and_then(|b| String::from_utf8(b).ok());
        let fallback_name = path.file_stem().and_then(|s| s.to_str()).unwrap_or(text);
        let source = source.unwrap_or_else(|| {
            format!("[Desktop Entry]\nType=Application\nName={fallback_name}\nExec=app\n")
        });

        // `.DirIcon` is sometimes a broken symlink, so also try the icon the entry names.
        let named = source
            .lines()
            .find_map(|l| l.strip_prefix("Icon="))
            .filter(|n| !n.is_empty() && !n.contains(['/', '*', '?', '[']));
        let candidates = [".DirIcon".to_string()].into_iter().chain(
            named
                .into_iter()
                .flat_map(|n| [format!("{n}.png"), format!("{n}.svg")]),
        );
        let icon = candidates
            .filter_map(|c| appimage::read_file(path, offset, &c))
            .find_map(|bytes| {
                let file = self.icons.join(format!("{id}.{}", icon_extension(&bytes)?));
                fs::write(&file, bytes).ok()?;
                file.to_str().map(String::from)
            })
            .unwrap_or_else(|| "application-x-executable".into());

        let contents = rewrite(&source, text, &icon, &stamp);
        // Write then rename, so launchers never see a half-written file.
        let temp = entry.with_extension(format!("tmp{}", process::id()));
        fs::write(&temp, contents)?;
        fs::rename(&temp, &entry)?;

        let name = source
            .lines()
            .find_map(|l| l.strip_prefix("Name="))
            .unwrap_or(fallback_name);
        Ok(Some(name.to_string()))
    }

    /// Removes our entries whose AppImage no longer exists.
    pub fn remove_stale(&self) -> usize {
        let Ok(entries) = fs::read_dir(&self.applications) else {
            return 0;
        };
        let mut removed = 0;
        for file in entries.flatten().map(|e| e.path()) {
            let Some(name) = file.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(id) = name
                .strip_prefix(PREFIX)
                .and_then(|n| n.strip_suffix(".desktop"))
            else {
                continue;
            };
            let Ok(contents) = fs::read_to_string(&file) else {
                continue;
            };
            let Some(target) = contents.lines().find_map(|l| l.strip_prefix(PATH_KEY)) else {
                continue;
            };
            if !Path::new(target).exists() && fs::remove_file(&file).is_ok() {
                for ext in ["png", "svg"] {
                    let _ = fs::remove_file(self.icons.join(format!("{id}.{ext}")));
                }
                removed += 1;
            }
        }
        removed
    }
}

/// Points every `Exec` at the AppImage and replaces the icon, keeping everything else.
fn rewrite(source: &str, path: &str, icon: &str, stamp: &str) -> String {
    let exec = quote_exec(path);
    let mut out = String::new();
    let mut keep = false;
    let mut seen_main = false;
    for line in source.lines() {
        let line = line.trim_end();
        if line.starts_with('[') {
            let main = line == "[Desktop Entry]";
            // Some AppImages ship several `.desktop` files, which arrive concatenated.
            if main && seen_main {
                break;
            }
            seen_main |= main;
            keep = main || line.starts_with("[Desktop Action ");
            if keep {
                out.push_str(line);
                out.push('\n');
            }
            if main {
                out.push_str(&format!(
                    "Icon={icon}\n{PATH_KEY}{path}\n{STAMP_KEY}{stamp}\n"
                ));
            }
            continue;
        }
        if !keep {
            continue;
        }
        let key = line.split('=').next().unwrap_or("").trim();
        match key {
            "Icon" | "TryExec" | "DBusActivatable" | "X-AppImage-Path" | "X-AppImage-Stamp" => {}
            "Exec" => {
                let value = line.split_once('=').map_or("", |(_, v)| v.trim_start());
                let args = arguments(value);
                out.push_str(&format!("Exec={exec}{args}\n"));
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// Everything after the program name in an `Exec` value, including the leading space.
fn arguments(exec: &str) -> &str {
    let end = match exec.strip_prefix('"') {
        Some(rest) => rest.find('"').map(|i| i + 2),
        None => exec.find(' '),
    };
    end.map_or("", |i| &exec[i..])
}

/// Quotes a path for an `Exec` key, following the Desktop Entry specification.
fn quote_exec(path: &str) -> String {
    // `xdg-mime` cannot resolve quoted programs, so only quote when necessary.
    if path
        .chars()
        .all(|c| c.is_alphanumeric() || "/._-+".contains(c))
    {
        return path.to_string();
    }
    let mut quoted = String::from("\"");
    for c in path.chars() {
        match c {
            // Escaped once for the quoting rule and once for the string value rule.
            '"' | '`' | '$' => {
                quoted.push_str("\\\\");
                quoted.push(c);
            }
            '\\' => quoted.push_str("\\\\\\\\"),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

fn icon_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG") {
        Some("png")
    } else if bytes.windows(4).take(1024).any(|w| w == b"<svg") {
        Some("svg")
    } else {
        None
    }
}

/// FNV-1a: a stable hash for file names, with no extra dependency.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_exec_and_icon() {
        let source = "[Desktop Entry]\nName=Demo\nExec=AppRun --no-sandbox %U\nIcon=demo\nTryExec=demo\n\
                      Actions=new;\n[Desktop Action new]\nName=New\nExec=\"App Run\" --new\n";
        let out = rewrite(source, "/a b/Demo.AppImage", "/icons/x.png", "1:2");
        assert!(out.contains("Exec=\"/a b/Demo.AppImage\" --no-sandbox %U\n"));
        assert!(out.contains("Exec=\"/a b/Demo.AppImage\" --new\n"));
        assert!(out.contains("Icon=/icons/x.png\n"));
        assert!(!out.contains("Icon=demo"));
        assert!(!out.contains("TryExec"));
    }

    #[test]
    fn keeps_only_the_first_entry() {
        let source = "[Desktop Entry]\nName=One\n[Desktop Entry]\nName=Two\n";
        let out = rewrite(source, "/a.AppImage", "i", "1:2");
        assert!(out.contains("Name=One"));
        assert!(!out.contains("Name=Two"));
    }

    #[test]
    fn leaves_simple_paths_unquoted() {
        assert_eq!(quote_exec("/a/B-1.0_x.AppImage"), "/a/B-1.0_x.AppImage");
    }

    #[test]
    fn escapes_special_characters() {
        assert_eq!(quote_exec("/x/$a%"), "\"/x/\\\\$a%%\"");
    }
}
