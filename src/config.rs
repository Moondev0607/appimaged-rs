//! The user's settings, read from `$XDG_CONFIG_HOME/appimaged-rs/config.toml`.

use serde::Deserialize;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::{env, fs};

/// Written on first run. Its values must match `Config::default`.
const TEMPLATE: &str = r#"# appimaged-rs configuration. Restart appimaged-rs after editing.

# Folders to scan and watch for AppImages (subfolders are not included).
# `~` is your home folder, and relative paths start there too.
# Folders that do not exist at startup are skipped.
watch = [
    "~/Applications",
    "~/Downloads",
    "~/.local/bin",
]
"#;

#[derive(Debug, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    watch: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            watch: ["~/Applications", "~/Downloads", "~/.local/bin"]
                .map(String::from)
                .to_vec(),
        }
    }
}

impl Config {
    /// Reads the config file, first creating it if there is none.
    pub fn load(home: &Path) -> Result<Self, String> {
        // The XDG specification says to ignore relative paths.
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".config"));
        let file = base.join("appimaged-rs/config.toml");
        match fs::read_to_string(&file) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", file.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // Best effort: the defaults work without the file.
                if let Err(e) = write_template(&file) {
                    eprintln!("cannot create {}: {e}", file.display());
                }
                Ok(Config::default())
            }
            Err(e) => Err(format!("{}: {e}", file.display())),
        }
    }

    /// The folders to watch, as full paths without duplicates. They may not exist.
    pub fn watch_dirs(&self, home: &Path) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for entry in self.watch.iter().filter(|e| !e.is_empty()) {
            let dir = match entry.strip_prefix("~/") {
                Some(rest) => home.join(rest.trim_start_matches('/')),
                None if entry == "~" => home.to_path_buf(),
                // `join` keeps absolute paths as they are.
                None => home.join(entry),
            };
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        dirs
    }
}

fn write_template(file: &Path) -> io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    // Never overwrite a file that is already there.
    fs::File::create_new(file)?.write_all(TEMPLATE.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_defaults() {
        assert_eq!(toml::from_str::<Config>(TEMPLATE), Ok(Config::default()));
    }

    #[test]
    fn expands_and_deduplicates_folders() {
        let config: Config = toml::from_str(r#"watch = ["~/a", "a/", "/opt/b", "~", ""]"#).unwrap();
        let dirs = config.watch_dirs(Path::new("/home/u"));
        assert_eq!(dirs, ["/home/u/a", "/opt/b", "/home/u"].map(PathBuf::from));
    }

    #[test]
    fn missing_key_uses_default() {
        assert_eq!(toml::from_str::<Config>(""), Ok(Config::default()));
    }

    #[test]
    fn rejects_unknown_keys() {
        assert!(toml::from_str::<Config>("wacth = []").is_err());
    }
}
