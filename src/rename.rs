//! Mass rename: glob matching with captures, name templates, conflict
//! checking and a two-phase (swap-safe) apply with rollback.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use regex::Regex;

use crate::entry::natural_cmp;
use crate::ops;

/// A shell-style glob (`*`, `?`, `[abc]`, `[a-z]`, `[!x]`) matched against a
/// whole name. Every `*` and `?` is a capture usable as `{1}`, `{2}`, … .
#[derive(Debug)]
pub struct Glob {
    regex: Regex,
}

impl Glob {
    pub fn new(pattern: &str) -> Result<Self, String> {
        let mut re = String::from("(?s)^");
        let mut chars = pattern.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '*' => re.push_str("(.*)"),
                '?' => re.push_str("(.)"),
                '[' => {
                    re.push('[');
                    if let Some(&neg) = chars.peek()
                        && (neg == '!' || neg == '^')
                    {
                        chars.next();
                        re.push('^');
                    }
                    let mut first = true;
                    loop {
                        match chars.next() {
                            None => return Err("unclosed [ in match pattern".into()),
                            // A `]` right after `[` is a literal, as in shells.
                            Some(']') if !first => break,
                            Some('-') if !first && chars.peek() != Some(&']') => re.push('-'),
                            Some(c) => re.push_str(&regex::escape(&c.to_string())),
                        }
                        first = false;
                    }
                    re.push(']');
                }
                c => re.push_str(&regex::escape(&c.to_string())),
            }
        }
        re.push('$');
        Regex::new(&re)
            .map(|regex| Self { regex })
            .map_err(|e| format!("bad match pattern: {e}"))
    }

    /// Number of captures (`*` and `?`) in the pattern.
    pub fn capture_count(&self) -> usize {
        self.regex.captures_len() - 1
    }

    pub fn is_match(&self, name: &str) -> bool {
        self.regex.is_match(name)
    }

    /// The captured texts if `name` matches.
    pub fn captures(&self, name: &str) -> Option<Vec<String>> {
        let caps = self.regex.captures(name)?;
        Some(
            caps.iter()
                .skip(1)
                .map(|m| m.map_or(String::new(), |m| m.as_str().to_string()))
                .collect(),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Lit(String),
    Name,
    Ext,
    File,
    /// `None` = no padding, `Some(0)` = automatic width, `Some(w)` = width `w`.
    Counter(Option<usize>),
    /// 1-based glob capture.
    Capture(usize),
}

/// A new-name template such as `photo_{n:3}.{ext}`.
#[derive(Debug)]
pub struct Template {
    tokens: Vec<Token>,
}

impl Template {
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut tokens = Vec::new();
        let mut lit = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '{' if chars.peek() == Some(&'{') => {
                    chars.next();
                    lit.push('{');
                }
                '}' if chars.peek() == Some(&'}') => {
                    chars.next();
                    lit.push('}');
                }
                '}' => return Err("unmatched } in template (use }} for a literal })".into()),
                '{' => {
                    let mut tag = String::new();
                    loop {
                        match chars.next() {
                            None => return Err("unclosed { in template".into()),
                            Some('}') => break,
                            Some(c) => tag.push(c),
                        }
                    }
                    if !lit.is_empty() {
                        tokens.push(Token::Lit(std::mem::take(&mut lit)));
                    }
                    tokens.push(parse_tag(&tag)?);
                }
                c => lit.push(c),
            }
        }
        if !lit.is_empty() {
            tokens.push(Token::Lit(lit));
        }
        Ok(Self { tokens })
    }

    /// Highest capture number used, 0 if none.
    fn max_capture(&self) -> usize {
        self.tokens
            .iter()
            .filter_map(|t| match t {
                Token::Capture(i) => Some(*i),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    fn render(&self, file: &str, captures: &[String], counter: u64, auto_width: usize) -> String {
        let (name, ext) = split_ext(file);
        let mut out = String::new();
        for t in &self.tokens {
            match t {
                Token::Lit(s) => out.push_str(s),
                Token::Name => out.push_str(name),
                Token::Ext => out.push_str(ext),
                Token::File => out.push_str(file),
                Token::Counter(None) => out.push_str(&counter.to_string()),
                Token::Counter(Some(0)) => out.push_str(&format!("{counter:0auto_width$}")),
                Token::Counter(Some(w)) => out.push_str(&format!("{counter:0w$}")),
                Token::Capture(i) => out.push_str(captures.get(i - 1).map_or("", String::as_str)),
            }
        }
        out
    }
}

fn parse_tag(tag: &str) -> Result<Token, String> {
    match tag {
        "name" => return Ok(Token::Name),
        "ext" => return Ok(Token::Ext),
        "file" => return Ok(Token::File),
        "n" => return Ok(Token::Counter(None)),
        _ => {}
    }
    if let Some(width) = tag.strip_prefix("n:") {
        return match width.parse::<usize>() {
            Ok(w) if w <= 20 => Ok(Token::Counter(Some(w))),
            _ => Err(format!("bad counter width in {{{tag}}}: use 0-20")),
        };
    }
    match tag.parse::<usize>() {
        Ok(i) if i >= 1 => Ok(Token::Capture(i)),
        _ => Err(format!(
            "unknown token {{{tag}}}; use {{name}} {{ext}} {{file}} {{n}} {{n:3}} {{1}}"
        )),
    }
}

/// Split `photo.tar.gz` into (`photo.tar`, `gz`). A leading dot (`.bashrc`)
/// is not an extension.
fn split_ext(file: &str) -> (&str, &str) {
    match file.rfind('.') {
        Some(i) if i > 0 => (&file[..i], &file[i + 1..]),
        _ => (file, ""),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Ok,
    Unchanged,
    Problem(String),
}

#[derive(Debug, Clone)]
pub struct RenameItem {
    pub from: String,
    pub to: String,
    pub status: Status,
}

#[derive(Debug, Default)]
pub struct RenamePlan {
    pub items: Vec<RenameItem>,
    pub problems: usize,
}

impl RenamePlan {
    /// Number of entries that would actually be renamed.
    pub fn changes(&self) -> usize {
        self.items.iter().filter(|i| i.status == Status::Ok).count()
    }
}

/// Work out the new names for those of `sources` (names in `dir`) that match
/// `glob`, numbering them in natural order from `start`.
pub fn plan(
    dir: &Path,
    sources: &[String],
    glob: &Glob,
    template: &Template,
    start: u64,
) -> Result<RenamePlan, String> {
    if template.max_capture() > glob.capture_count() {
        return Err(format!(
            "{{{}}} used, but the match pattern has only {} capture(s) (* or ?)",
            template.max_capture(),
            glob.capture_count()
        ));
    }

    let mut matched: Vec<(&String, Vec<String>)> = sources
        .iter()
        .filter_map(|name| glob.captures(name).map(|c| (name, c)))
        .collect();
    matched.sort_by(|a, b| natural_cmp(a.0, b.0));

    let last = start.saturating_add(matched.len().saturating_sub(1) as u64);
    let auto_width = last.to_string().len();
    let mut items: Vec<RenameItem> = matched
        .iter()
        .enumerate()
        .map(|(i, (name, caps))| {
            let to = template.render(name, caps, start.saturating_add(i as u64), auto_width);
            let status = if to == **name {
                Status::Unchanged
            } else if let Some(problem) = invalid_name(&to) {
                Status::Problem(problem.into())
            } else {
                Status::Ok
            };
            RenameItem {
                from: (*name).clone(),
                to,
                status,
            }
        })
        .collect();

    // Clashes: two items with the same final name (unchanged ones included),
    // or a target that exists and is not itself being renamed.
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for item in &items {
        *counts.entry(item.to.as_str()).or_default() += 1;
    }
    let renamed: HashSet<&str> = items.iter().map(|i| i.from.as_str()).collect();
    let problems: Vec<Option<String>> = items
        .iter()
        .map(|item| {
            if item.status != Status::Ok {
                None
            } else if counts[item.to.as_str()] > 1 {
                Some("duplicate name".to_string())
            } else if !renamed.contains(item.to.as_str())
                && fs::symlink_metadata(dir.join(&item.to)).is_ok()
            {
                Some("already exists".to_string())
            } else {
                None
            }
        })
        .collect();
    for (item, problem) in items.iter_mut().zip(problems) {
        if let Some(p) = problem {
            item.status = Status::Problem(p);
        }
    }

    let problems = items
        .iter()
        .filter(|i| matches!(i.status, Status::Problem(_)))
        .count();
    Ok(RenamePlan { items, problems })
}

fn invalid_name(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("empty name")
    } else if name == "." || name == ".." {
        Some("invalid name")
    } else if name.contains('/') || name.contains('\0') {
        Some("contains /")
    } else {
        None
    }
}

/// Apply a problem-free plan in `dir`. Every source is first moved to a
/// temporary name, then to its final name, so swaps and cycles work. On
/// failure, completed steps are undone as far as possible.
pub fn apply(dir: &Path, plan: &RenamePlan) -> Result<usize, String> {
    if plan.problems > 0 {
        return Err("the rename plan has problems".into());
    }
    let items: Vec<&RenameItem> = plan
        .items
        .iter()
        .filter(|i| i.status == Status::Ok)
        .collect();
    let pid = std::process::id();
    let tmp: Vec<_> = (0..items.len())
        .map(|i| dir.join(format!(".mfm-rename-{pid}-{i}")))
        .collect();

    // Phase 1: sources → temporary names.
    for (i, item) in items.iter().enumerate() {
        if let Err(e) = ops::rename(&dir.join(&item.from), &tmp[i]) {
            let undo = rollback(dir, &items[..i], &tmp, 0);
            return Err(format!("{}: {e}{undo}", item.from));
        }
    }
    // Phase 2: temporary names → final names.
    for (i, item) in items.iter().enumerate() {
        if let Err(e) = ops::rename(&tmp[i], &dir.join(&item.to)) {
            let undo = rollback(dir, &items, &tmp, i);
            return Err(format!("{} → {}: {e}{undo}", item.from, item.to));
        }
    }
    Ok(items.len())
}

/// Undo: items `..done` have reached their final name and go back to their
/// temporary one first; then every item goes from temporary to original.
/// Returns a note for the error message if undoing failed too.
fn rollback(dir: &Path, items: &[&RenameItem], tmp: &[std::path::PathBuf], done: usize) -> String {
    let mut failed = Vec::new();
    for i in (0..done).rev() {
        if ops::rename(&dir.join(&items[i].to), &tmp[i]).is_err() {
            failed.push(items[i].to.clone());
        }
    }
    for (i, item) in items.iter().enumerate() {
        if tmp[i].exists() && ops::rename(&tmp[i], &dir.join(&item.from)).is_err() {
            failed.push(tmp[i].display().to_string());
        }
    }
    if failed.is_empty() {
        " (nothing was renamed)".into()
    } else {
        format!(" (could not undo: {})", failed.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn plan_in(dir: &Path, sources: &[&str], glob: &str, template: &str) -> RenamePlan {
        let glob = Glob::new(glob).unwrap();
        let template = Template::parse(template).unwrap();
        plan(dir, &names(sources), &glob, &template, 1).unwrap()
    }

    fn targets(plan: &RenamePlan) -> Vec<(&str, &str)> {
        plan.items
            .iter()
            .map(|i| (i.from.as_str(), i.to.as_str()))
            .collect()
    }

    fn create(dir: &Path, files: &[&str]) {
        for f in files {
            fs::write(dir.join(f), f).unwrap();
        }
    }

    #[test]
    fn glob_captures() {
        let g = Glob::new("image*.jpg").unwrap();
        assert_eq!(g.capture_count(), 1);
        assert_eq!(g.captures("image12.jpg").unwrap(), ["12"]);
        assert_eq!(g.captures("image.jpg").unwrap(), [""]);
        assert!(g.captures("image12.jpeg").is_none());
        assert!(g.captures("myimage1.jpg").is_none());

        let g = Glob::new("?_*").unwrap();
        assert_eq!(g.captures("a_b_c").unwrap(), ["a", "b_c"]);

        let g = Glob::new("img[0-9].png").unwrap();
        assert!(g.captures("img5.png").is_some());
        assert!(g.captures("imgx.png").is_none());
        let g = Glob::new("[!a]*").unwrap();
        assert!(g.captures("abc").is_none() && g.captures("bc").is_some());
        let g = Glob::new("[]x]").unwrap();
        assert!(g.captures("]").is_some() && g.captures("x").is_some());

        // Regex metacharacters are literal.
        let g = Glob::new("a+b(1).txt").unwrap();
        assert!(g.captures("a+b(1).txt").is_some());
        assert!(g.captures("aab1.txt").is_none());
        assert!(Glob::new("[abc").is_err());
    }

    #[test]
    fn template_errors() {
        assert!(Template::parse("{nope}").is_err());
        assert!(Template::parse("{name").is_err());
        assert!(Template::parse("x}").is_err());
        assert!(Template::parse("{0}").is_err());
        assert!(Template::parse("{n:x}").is_err());
        assert!(Template::parse("{{literal}}_{n:3}").is_ok());

        let tmp = tempfile::tempdir().unwrap();
        let g = Glob::new("*").unwrap();
        let t = Template::parse("{2}").unwrap();
        assert!(plan(tmp.path(), &names(&["a"]), &g, &t, 1).is_err());
    }

    #[test]
    fn counters_and_names() {
        let tmp = tempfile::tempdir().unwrap();
        let src = ["image10.jpg", "image2.jpg", "image1.jpg"];
        let p = plan_in(tmp.path(), &src, "image*.jpg", "photo_{n:3}.{ext}");
        assert_eq!(
            targets(&p),
            [
                ("image1.jpg", "photo_001.jpg"),
                ("image2.jpg", "photo_002.jpg"),
                ("image10.jpg", "photo_003.jpg")
            ]
        );
        let p = plan_in(tmp.path(), &src, "image*.jpg", "p{n}_{1}");
        assert_eq!(p.items[2].to, "p3_10");
        let p = plan_in(tmp.path(), &src, "*", "{{{name}}}");
        assert_eq!(p.items[0].to, "{image1}");
    }

    #[test]
    fn auto_width_counter() {
        let tmp = tempfile::tempdir().unwrap();
        let nine: Vec<String> = (1..=9).map(|i| format!("f{i}")).collect();
        let ten: Vec<String> = (1..=10).map(|i| format!("f{i}")).collect();
        let (g, t) = (Glob::new("*").unwrap(), Template::parse("x{n:0}").unwrap());
        let p = plan(tmp.path(), &nine, &g, &t, 1).unwrap();
        assert_eq!(p.items[0].to, "x1");
        let p = plan(tmp.path(), &ten, &g, &t, 1).unwrap();
        assert_eq!(p.items[0].to, "x01");
        assert_eq!(p.items[9].to, "x10");
        let p = plan(tmp.path(), &nine, &g, &t, 95).unwrap();
        assert_eq!(
            (p.items[0].to.as_str(), p.items[8].to.as_str()),
            ("x095", "x103")
        );
    }

    #[test]
    fn name_and_ext_splitting() {
        assert_eq!(split_ext("photo.tar.gz"), ("photo.tar", "gz"));
        assert_eq!(split_ext("README"), ("README", ""));
        assert_eq!(split_ext(".bashrc"), (".bashrc", ""));
        assert_eq!(split_ext("trailing."), ("trailing", ""));
    }

    #[test]
    fn problems_are_detected() {
        let tmp = tempfile::tempdir().unwrap();
        create(tmp.path(), &["a.txt", "b.txt", "other"]);
        // Same name for both.
        let p = plan_in(tmp.path(), &["a.txt", "b.txt"], "*", "same");
        assert_eq!(p.problems, 2);
        // Clash with an existing file that is not being renamed.
        let p = plan_in(tmp.path(), &["a.txt"], "*", "other");
        assert_eq!(p.items[0].status, Status::Problem("already exists".into()));
        // Clash with a source that keeps its name.
        let p = plan_in(tmp.path(), &["a.txt", "b.txt"], "*.txt", "b.txt");
        assert!(p.problems > 0);
        // Invalid names.
        let p = plan_in(tmp.path(), &["a.txt"], "*", "x/y");
        assert_eq!(p.problems, 1);
        let p = plan_in(tmp.path(), &["a.txt"], "a*", "{1}");
        assert_eq!(p.items[0].to, ".txt");
        assert_eq!(p.problems, 0);
        let p = plan_in(tmp.path(), &["a.txt"], "a.txt", "");
        assert_eq!(p.items[0].status, Status::Problem("empty name".into()));
        // Unchanged entries are not problems.
        let p = plan_in(tmp.path(), &["a.txt", "b.txt"], "*", "{file}");
        assert_eq!((p.problems, p.changes()), (0, 0));
    }

    #[test]
    fn swap_and_cycle() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        create(d, &["1", "2", "3"]);
        // 1→2, 2→3, 3→4 is a chain onto names that are being freed.
        let p = plan_in(d, &["1", "2", "3"], "*", "{n}");
        assert_eq!(p.changes(), 0);
        let g = Glob::new("*").unwrap();
        let t = Template::parse("{n}").unwrap();
        let p = plan(d, &names(&["1", "2", "3"]), &g, &t, 2).unwrap();
        assert_eq!(p.problems, 0);
        assert_eq!(apply(d, &p).unwrap(), 3);
        for (name, content) in [("2", "1"), ("3", "2"), ("4", "3")] {
            assert_eq!(fs::read_to_string(d.join(name)).unwrap(), content);
        }
        assert!(!d.join("1").exists());

        // A true swap via captures: a_b → b_a.
        create(d, &["x_y", "y_x"]);
        let p = plan_in(d, &["x_y", "y_x"], "*_*", "{2}_{1}");
        assert_eq!(p.problems, 0);
        apply(d, &p).unwrap();
        assert_eq!(fs::read_to_string(d.join("x_y")).unwrap(), "y_x");
        assert_eq!(fs::read_to_string(d.join("y_x")).unwrap(), "x_y");
        // No temporary files are left behind.
        assert!(fs::read_dir(d).unwrap().all(|e| {
            !e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".mfm-")
        }));
    }

    #[test]
    fn failure_rolls_back() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        create(d, &["a", "b"]);
        let p = plan_in(d, &["a", "b"], "*", "new_{file}");
        assert_eq!(p.problems, 0);
        // A target appears after planning.
        fs::write(d.join("new_b"), "intruder").unwrap();
        let err = apply(d, &p).unwrap_err();
        assert!(err.contains("nothing was renamed"), "{err}");
        assert_eq!(fs::read_to_string(d.join("a")).unwrap(), "a");
        assert_eq!(fs::read_to_string(d.join("b")).unwrap(), "b");
        assert!(!d.join("new_a").exists());
        assert_eq!(fs::read_to_string(d.join("new_b")).unwrap(), "intruder");
        assert_eq!(fs::read_dir(d).unwrap().count(), 3);
    }
}
