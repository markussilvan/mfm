//! The user's configuration file. The first of these that exists is used:
//! `~/.mfm-config.json`, `$XDG_CONFIG_HOME/mfm-config.json`,
//! `~/.config/mfm-config.json`.
//!
//! ```json
//! {
//!   "left_dir": "~/work",
//!   "right_dir": "/tmp",
//!   "confirm_commands": true,
//!   "confirm_shortcuts": false,
//!   "commands": { "nvim": "!nvim %" },
//!   "keys": { "e": "nvim", "F5": "!make" }
//! }
//! ```
//!
//! Every setting is optional. Unknown keys are an error, so typos don't go
//! unnoticed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::keys::Key;

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Where the left panel opens at startup.
    pub left_dir: Option<String>,
    /// Where the right panel opens at startup.
    pub right_dir: Option<String>,
    /// Ask OK/Cancel before `:cp`, `:mv` and `:rm` (default true).
    pub confirm_commands: Option<bool>,
    /// Ask OK/Cancel before the `c`, `m`, `d` and Delete shortcuts (default true).
    pub confirm_shortcuts: Option<bool>,
    /// Custom commands: name → command line (without the leading `:`).
    #[serde(default)]
    pub commands: BTreeMap<String, String>,
    /// Key bindings: key name → command line (without the leading `:`).
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
}

/// Strip whitespace and a leading `:` from a configured command line.
fn command_line(line: &str) -> &str {
    let line = line.trim();
    line.strip_prefix(':').unwrap_or(line).trim()
}

/// Parse the key bindings. Keys mfm already uses (`reserved`) can't be bound,
/// and two names for the same key (`C-x`, `Ctrl-x`) are an error.
pub fn key_bindings(config: &Config, reserved: &[Key]) -> Result<BTreeMap<Key, String>, String> {
    let mut out = BTreeMap::new();
    for (name, line) in &config.keys {
        let key = Key::parse(name)?;
        if reserved.contains(&key) {
            return Err(format!("key {name:?} is already used by mfm"));
        }
        let line = command_line(line);
        if line.is_empty() {
            return Err(format!("key {name:?} has an empty command"));
        }
        if out.insert(key, line.to_string()).is_some() {
            return Err(format!("key {name:?} is bound twice"));
        }
    }
    Ok(out)
}

/// Check the custom commands and return them with any leading `:` removed
/// from their definitions. Names must be letters, digits, `-` and `_`, and may
/// not shadow a built-in command.
pub fn custom_commands(
    config: &Config,
    builtins: &[&str],
) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (name, definition) in &config.commands {
        let valid = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        if !valid {
            return Err(format!(
                "command name {name:?} may only contain letters, digits, - and _"
            ));
        }
        if builtins.contains(&name.as_str()) {
            return Err(format!("command {name:?} is a built-in command"));
        }
        let definition = command_line(definition);
        if definition.is_empty() {
            return Err(format!("command {name:?} has an empty definition"));
        }
        out.insert(name.clone(), definition.to_string());
    }
    Ok(out)
}

/// The candidate config files, in the order they are looked up. `xdg` is
/// `$XDG_CONFIG_HOME`; as the XDG spec says, it is ignored unless absolute.
/// `~/.config` is still tried after it, in case the variable points elsewhere.
pub fn candidates(home: Option<&Path>, xdg: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = home {
        dirs.push(home.join(".mfm-config.json"));
    }
    if let Some(xdg) = xdg.filter(|x| x.is_absolute()) {
        dirs.push(xdg.join("mfm-config.json"));
    }
    if let Some(home) = home {
        let dot_config = home.join(".config").join("mfm-config.json");
        if !dirs.contains(&dot_config) {
            dirs.push(dot_config);
        }
    }
    dirs
}

/// `$XDG_CONFIG_HOME`, if set and not empty.
pub fn xdg_config_home() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
}

/// Load the first config file that exists. Returns the default configuration
/// (and no path) if there is none.
pub fn load(home: Option<&Path>, xdg: Option<&Path>) -> Result<(Config, Option<PathBuf>), String> {
    for path in candidates(home, xdg) {
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let config = parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
                return Ok((config, Some(path)));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Ok((Config::default(), None))
}

pub fn parse(text: &str) -> Result<Config, serde_json::Error> {
    serde_json::from_str(text)
}

/// Expand a configured path: `~` and `~/…` are relative to `home`, other
/// relative paths to `cwd`.
pub fn expand(path: &str, home: Option<&Path>, cwd: &Path) -> PathBuf {
    match (path, home) {
        ("~", Some(home)) => home.to_path_buf(),
        (p, Some(home)) if p.starts_with("~/") => home.join(&p[2..]),
        (p, _) => cwd.join(p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_optional_settings() {
        assert_eq!(parse("{}").unwrap(), Config::default());
        let c = parse(r#"{"left_dir": "~/a", "right_dir": "/b"}"#).unwrap();
        assert_eq!(c.left_dir.as_deref(), Some("~/a"));
        assert_eq!(c.right_dir.as_deref(), Some("/b"));
        let c = parse(r#"{"confirm_commands": false, "confirm_shortcuts": true}"#).unwrap();
        assert_eq!(c.confirm_commands, Some(false));
        assert_eq!(c.confirm_shortcuts, Some(true));
        assert!(parse(r#"{"confirm_commands": "no"}"#).is_err());
        assert!(parse(r#"{"left": "x"}"#).is_err()); // unknown key
        assert!(parse(r#"{"left_dir": 1}"#).is_err());
        assert!(parse("{").is_err());
    }

    #[test]
    fn custom_command_rules() {
        let builtins = ["cp", "q"];
        let check = |json: &str| custom_commands(&parse(json).unwrap(), &builtins);
        assert!(parse("{}").unwrap().commands.is_empty());
        let ok = check(r#"{"commands": {"nvim": "!nvim %", "go-up_2": " :cd .. "}}"#).unwrap();
        assert_eq!(ok["nvim"], "!nvim %");
        assert_eq!(ok["go-up_2"], "cd ..");
        for bad in [
            r#"{"commands": {"cp": "!cp"}}"#,
            r#"{"commands": {"a b": "!ls"}}"#,
            r#"{"commands": {"": "!ls"}}"#,
            r#"{"commands": {"!x": "!ls"}}"#,
            r#"{"commands": {"x": " : "}}"#,
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
        assert!(parse(r#"{"commands": {"x": 1}}"#).is_err());
    }

    #[test]
    fn key_binding_rules() {
        let reserved = [Key::Char('q'), Key::F(1)];
        let check = |json: &str| key_bindings(&parse(json).unwrap(), &reserved);
        let ok = check(r#"{"keys": {"e": "nvim", "F5": ":!make", "Ctrl-s": "size"}}"#).unwrap();
        assert_eq!(ok[&Key::Char('e')], "nvim");
        assert_eq!(ok[&Key::F(5)], "!make");
        assert_eq!(ok[&Key::Ctrl('s')], "size");
        for bad in [
            r#"{"keys": {"q": "!ls"}}"#,
            r#"{"keys": {"f1": "!ls"}}"#,
            r#"{"keys": {"Hyper-x": "!ls"}}"#,
            r#"{"keys": {"e": ""}}"#,
            r#"{"keys": {"C-x": "a", "Ctrl-x": "b"}}"#,
        ] {
            assert!(check(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn expands_paths() {
        let (home, cwd) = (Path::new("/home/u"), Path::new("/work"));
        assert_eq!(expand("~", Some(home), cwd), PathBuf::from("/home/u"));
        assert_eq!(expand("~/x", Some(home), cwd), PathBuf::from("/home/u/x"));
        assert_eq!(expand("/abs", Some(home), cwd), PathBuf::from("/abs"));
        assert_eq!(expand("rel", Some(home), cwd), PathBuf::from("/work/rel"));
        assert_eq!(expand(".", None, cwd), PathBuf::from("/work/."));
    }

    #[test]
    fn loads_first_existing_file() {
        let home = tempfile::tempdir().unwrap();
        assert_eq!(
            load(Some(home.path()), None).unwrap(),
            (Config::default(), None)
        );

        let dot_config = home.path().join(".config");
        std::fs::create_dir(&dot_config).unwrap();
        std::fs::write(dot_config.join("mfm-config.json"), r#"{"left_dir": "/b"}"#).unwrap();
        let (c, path) = load(Some(home.path()), None).unwrap();
        assert_eq!(c.left_dir.as_deref(), Some("/b"));
        assert_eq!(path, Some(dot_config.join("mfm-config.json")));

        // ~/.mfm-config.json takes precedence.
        std::fs::write(
            home.path().join(".mfm-config.json"),
            r#"{"left_dir": "/a"}"#,
        )
        .unwrap();
        let (c, _) = load(Some(home.path()), None).unwrap();
        assert_eq!(c.left_dir.as_deref(), Some("/a"));

        std::fs::write(home.path().join(".mfm-config.json"), "nope").unwrap();
        let err = load(Some(home.path()), None).unwrap_err();
        assert!(err.contains(".mfm-config.json"), "{err}");
    }

    #[test]
    fn xdg_config_home_is_searched() {
        let home = tempfile::tempdir().unwrap();
        let xdg = tempfile::tempdir().unwrap();
        let h = Some(home.path());
        assert_eq!(
            candidates(h, Some(xdg.path())),
            [
                home.path().join(".mfm-config.json"),
                xdg.path().join("mfm-config.json"),
                home.path().join(".config/mfm-config.json"),
            ]
        );
        // Relative values are ignored; ~/.config is not listed twice.
        assert_eq!(candidates(h, Some(Path::new("rel"))).len(), 2);
        let dot_config = home.path().join(".config");
        assert_eq!(candidates(h, Some(&dot_config)).len(), 2);
        assert_eq!(candidates(None, Some(xdg.path())).len(), 1);

        // The XDG file wins over ~/.config, and ~/.mfm-config.json over both.
        std::fs::create_dir(&dot_config).unwrap();
        std::fs::write(dot_config.join("mfm-config.json"), r#"{"left_dir": "/c"}"#).unwrap();
        std::fs::write(xdg.path().join("mfm-config.json"), r#"{"left_dir": "/x"}"#).unwrap();
        let (c, path) = load(h, Some(xdg.path())).unwrap();
        assert_eq!(c.left_dir.as_deref(), Some("/x"));
        assert_eq!(path, Some(xdg.path().join("mfm-config.json")));
        assert_eq!(load(h, None).unwrap().0.left_dir.as_deref(), Some("/c"));
        std::fs::write(
            home.path().join(".mfm-config.json"),
            r#"{"left_dir": "/h"}"#,
        )
        .unwrap();
        assert_eq!(
            load(h, Some(xdg.path())).unwrap().0.left_dir.as_deref(),
            Some("/h")
        );
    }
}
