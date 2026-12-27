use regex::Regex;
use std::path::Path;

/// Built-in ignore patterns, based on GNU Stow's defaults.
static BUILTIN_IGNORE: &[&str] = &[
    r"^RCS$",
    r"^CVS$",
    r"^\.git$",
    r"^\.hg$",
    r"^\.svn$",
    r"\.orig$",
    r"\.rej$",
    r"~$",           // editor backup files
    r"^#.*#$",       // emacs autosave
    r"^\.#",         // emacs lockfiles
    r"^\.DS_Store$", // macOS metadata
];

/// Files about the package itself, from GNU Stow's defaults. They are not
/// stowed from the top directory of a package.
static BUILTIN_IGNORE_AT_TOP: &[&str] = &[r"^README", r"^LICENSE", r"^COPYING$", r"^\.gitignore$"];

pub struct Patterns {
    pub builtin_ignore: Vec<Regex>,
    pub ignore: Vec<Regex>,
    pub ignore_at_top: Vec<Regex>,
    pub defer: Vec<Regex>,
    pub override_: Vec<Regex>,
}

impl Patterns {
    pub fn new(
        ignore: &[String],
        defer: &[String],
        override_: &[String],
    ) -> Result<Self, regex::Error> {
        let builtin_ignore_pats = BUILTIN_IGNORE
            .iter()
            .map(|p| Regex::new(p))
            .collect::<Result<_, _>>()?;
        let ignore_pats = ignore
            .iter()
            .map(|p| Regex::new(p))
            .collect::<Result<_, _>>()?;
        let ignore_at_top_pats = BUILTIN_IGNORE_AT_TOP
            .iter()
            .map(|p| Regex::new(p))
            .collect::<Result<_, _>>()?;
        let defer_pats = defer
            .iter()
            .map(|p| Regex::new(p))
            .collect::<Result<_, _>>()?;
        let override_pats = override_
            .iter()
            .map(|p| Regex::new(p))
            .collect::<Result<_, _>>()?;
        Ok(Self {
            builtin_ignore: builtin_ignore_pats,
            ignore: ignore_pats,
            ignore_at_top: ignore_at_top_pats,
            defer: defer_pats,
            override_: override_pats,
        })
    }

    /// `path` is relative to the target directory, which is also where the file is
    /// in its package. The built-in patterns are only for names.
    pub fn should_ignore(&self, path: &Path) -> bool {
        matches_name(&self.builtin_ignore, path) || matches_path_or_name(&self.ignore, path)
    }

    /// Returns true if `path`, in the top directory of a package, should not be
    /// stowed. Unstowing does not skip these, as earlier versions linked to them.
    pub fn should_ignore_at_top(&self, path: &Path) -> bool {
        matches_name(&self.ignore_at_top, path)
    }

    /// `path` is relative to the target directory.
    pub fn should_defer(&self, path: &Path) -> bool {
        matches_path_or_name(&self.defer, path)
    }

    /// `path` is relative to the target directory.
    pub fn should_override(&self, path: &Path) -> bool {
        matches_path_or_name(&self.override_, path)
    }
}

/// Returns true if any pattern matches the last part of `path`.
fn matches_name(patterns: &[Regex], path: &Path) -> bool {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    patterns.iter().any(|re| re.is_match(name))
}

/// Returns true if any pattern matches `path`, with `/` between its parts on
/// every platform, or its last part alone, so that `^name$` matches in any
/// directory.
fn matches_path_or_name(patterns: &[Regex], path: &Path) -> bool {
    let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
    let name = parts.last().map(|name| name.as_ref()).unwrap_or_default();
    let path = parts.join("/");
    patterns
        .iter()
        .any(|re| re.is_match(&path) || re.is_match(name))
}
