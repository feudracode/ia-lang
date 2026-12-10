//! Connected Git package manager & SemVer constraint resolver for IA (`ia add --git`, `ia install`).
//!
//! Clones/fetches real Git repositories into `<project>/.ia/deps/<name>`, resolves SemVer
//! constraints (`^`, `~`, `>=`, `<=`, `>`, `<`, `=`, `*`, compound comma-separated ranges)
//! against Git tags, checks out exact commits/tags/branches, and records deterministic
//! commit SHAs & checksums in `ia.lock`.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
        // Strip SemVer build metadata (`+...`) before splitting prerelease (`-...`)
        let no_build = s.split('+').next().unwrap_or(s);
        let (core, pre) = match no_build.split_once('-') {
            Some((c, p)) => (c, Some(p.to_string())),
            None => (no_build, None),
        };
        let parts: Vec<&str> = core.split('.').collect();
        if parts.is_empty() || parts.len() > 3 {
            return None;
        }
        let major = parts[0].parse::<u64>().ok()?;
        let minor = if parts.len() >= 2 {
            parts[1].parse::<u64>().ok()?
        } else {
            0
        };
        let patch = if parts.len() == 3 {
            parts[2].parse::<u64>().ok()?
        } else {
            0
        };
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => a.cmp(b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for SemVer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(ref pre) = self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

/// Evaluate a SemVer constraint string (`^1.2.3`, `~1.2.0`, `>=1.0.0, <2.0.0`, `=1.2.3`, `*`, `1.2.3`).
pub fn semver_matches(version: &SemVer, req: &str) -> bool {
    let trimmed = req.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return true;
    }
    for clause in trimmed.split(',') {
        let c = clause.trim();
        if c.is_empty() || c == "*" {
            continue;
        }
        if !semver_matches_single(version, c) {
            return false;
        }
    }
    true
}

fn semver_matches_single(v: &SemVer, clause: &str) -> bool {
    if let Some(rest) = clause.strip_prefix(">=") {
        return SemVer::parse(rest).is_some_and(|t| v >= &t);
    }
    if let Some(rest) = clause.strip_prefix("<=") {
        return SemVer::parse(rest).is_some_and(|t| v <= &t);
    }
    if let Some(rest) = clause.strip_prefix('>') {
        return SemVer::parse(rest).is_some_and(|t| v > &t);
    }
    if let Some(rest) = clause.strip_prefix('<') {
        return SemVer::parse(rest).is_some_and(|t| v < &t);
    }
    if let Some(rest) = clause.strip_prefix('=') {
        return SemVer::parse(rest).is_some_and(|t| v == &t);
    }
    if let Some(rest) = clause.strip_prefix('^') {
        let Some(t) = SemVer::parse(rest) else {
            return false;
        };
        if v < &t {
            return false;
        }
        return if t.major > 0 {
            v.major == t.major
        } else if t.minor > 0 {
            v.major == 0 && v.minor == t.minor
        } else {
            v.major == 0 && v.minor == 0 && v.patch == t.patch
        };
    }
    if let Some(rest) = clause.strip_prefix('~') {
        let Some(t) = SemVer::parse(rest) else {
            return false;
        };
        return v >= &t && v.major == t.major && v.minor == t.minor;
    }
    SemVer::parse(clause).is_some_and(|t| v == &t)
}

/// Returns true if `s` looks like a SemVer constraint (rather than a branch name or commit SHA).
pub fn is_semver_constraint(s: &str) -> bool {
    let t = s.trim();
    if t == "*"
        || t.starts_with('^')
        || t.starts_with('~')
        || t.starts_with(">=")
        || t.starts_with("<=")
        || t.starts_with('>')
        || t.starts_with('<')
        || t.starts_with('=')
    {
        return true;
    }
    t.contains('.') && SemVer::parse(t).is_some()
}

/// Pick the highest SemVer tag from `tags` matching `constraint`, returning `(raw_tag, parsed_ver)`.
pub fn select_best_semver_tag<'a>(tags: &'a [String], constraint: &str) -> Option<(&'a str, SemVer)> {
    let mut best: Option<(&'a str, SemVer)> = None;
    for tag in tags {
        if let Some(v) = SemVer::parse(tag)
            && semver_matches(&v, constraint)
            && best.as_ref().is_none_or(|(_, bv)| &v > bv)
        {
            best = Some((tag.as_str(), v));
        }
    }
    best
}

#[derive(Debug, Clone)]
pub struct ResolvedGitDep {
    pub name: String,
    pub git_url: String,
    pub checkout_dir: PathBuf,
    pub resolved_ref: String,
    pub commit_sha: String,
}

fn run_git(args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to invoke `git`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("git {} failed: {stderr}", args.join(" ")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Clone or fetch a Git dependency into `<project_root>/.ia/deps/<name>`, resolve any SemVer
/// version constraint against Git tags, check out the resolved commit, and return exact metadata.
pub fn fetch_git_dependency(
    project_root: &Path,
    name: &str,
    git_url: &str,
    rev: Option<&str>,
    version_req: Option<&str>,
) -> Result<ResolvedGitDep, String> {
    let deps_dir = project_root.join(".ia").join("deps");
    fs::create_dir_all(&deps_dir)
        .map_err(|e| format!("failed to create `{}`: {e}", deps_dir.display()))?;
    let target_dir = deps_dir.join(name);

    let reuse_existing = target_dir.join(".git").exists()
        && run_git(&["remote", "get-url", "origin"], Some(&target_dir))
            .is_ok_and(|existing_url| existing_url.trim() == git_url.trim());
    if reuse_existing {
        let _ = run_git(&["fetch", "--all", "--tags", "--quiet"], Some(&target_dir));
    } else {
        if target_dir.exists() {
            let _ = fs::remove_dir_all(&target_dir);
        }
        let target_str = target_dir.to_string_lossy().to_string();
        run_git(&["clone", "--quiet", git_url, &target_str], None)?;
    }

    let resolved_ref = if let Some(vreq) = version_req {
        let tag_out = run_git(&["tag", "-l"], Some(&target_dir))?;
        let tags: Vec<String> = tag_out
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect();
        let Some((best_tag, _)) = select_best_semver_tag(&tags, vreq) else {
            return Err(format!(
                "no Git tag in `{git_url}` matches SemVer constraint `{vreq}` (available tags: {})",
                if tags.is_empty() {
                    "none".to_string()
                } else {
                    tags.join(", ")
                }
            ));
        };
        let chosen = best_tag.to_string();
        run_git(&["checkout", "--quiet", &chosen], Some(&target_dir))?;
        chosen
    } else if let Some(r) = rev {
        if is_semver_constraint(r) {
            let tag_out = run_git(&["tag", "-l"], Some(&target_dir))?;
            let tags: Vec<String> = tag_out
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect();
            if let Some((best_tag, _)) = select_best_semver_tag(&tags, r) {
                let chosen = best_tag.to_string();
                run_git(&["checkout", "--quiet", &chosen], Some(&target_dir))?;
                chosen
            } else {
                run_git(&["checkout", "--quiet", r], Some(&target_dir))?;
                r.to_string()
            }
        } else {
            run_git(&["checkout", "--quiet", r], Some(&target_dir))?;
            r.to_string()
        }
    } else {
        run_git(&["rev-parse", "--abbrev-ref", "HEAD"], Some(&target_dir))
            .unwrap_or_else(|_| "HEAD".to_string())
    };

    let commit_sha = run_git(&["rev-parse", "HEAD"], Some(&target_dir))?;
    Ok(ResolvedGitDep {
        name: name.to_string(),
        git_url: git_url.to_string(),
        checkout_dir: target_dir,
        resolved_ref,
        commit_sha,
    })
}

/// Dependency specification parsed from `ia.toml` `[dependencies]`.
#[derive(Debug, Clone)]
pub enum DepSpec {
    Path(PathBuf),
    Git {
        url: String,
        rev: Option<String>,
        version: Option<String>,
    },
}

/// Parse all `[dependencies]` entries from `ia.toml` with full Git/SemVer metadata.
pub fn parse_dependency_specs(manifest_src: &str) -> Result<BTreeMap<String, DepSpec>, String> {
    let manifest_src = manifest_src.strip_prefix('\u{feff}').unwrap_or(manifest_src);
    let mut specs = BTreeMap::new();
    let mut section = String::new();
    for (idx, raw) in manifest_src.lines().enumerate() {
        let line = crate::strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if section != "dependencies" {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!("ia.toml:{}: expected `key = value`", idx + 1));
        };
        let key = k.trim().to_string();
        let val = v.trim();
        if val.starts_with('{') && val.ends_with('}') {
            let inner = &val[1..val.len() - 1];
            let mut path_val = None;
            let mut git_val = None;
            let mut rev_val = None;
            let mut ver_val = None;
            for pair in split_inline_table_pairs(inner) {
                if let Some((dk, dv)) = pair.split_once('=') {
                    match dk.trim() {
                        "path" => path_val = Some(crate::unquote_toml(dv.trim())?),
                        "git" => git_val = Some(crate::unquote_toml(dv.trim())?),
                        "rev" | "tag" | "branch" => rev_val = Some(crate::unquote_toml(dv.trim())?),
                        "version" => ver_val = Some(crate::unquote_toml(dv.trim())?),
                        _ => {}
                    }
                }
            }
            if let Some(p) = path_val {
                specs.insert(key, DepSpec::Path(PathBuf::from(p)));
            } else if let Some(g) = git_val {
                specs.insert(
                    key,
                    DepSpec::Git {
                        url: g,
                        rev: rev_val,
                        version: ver_val,
                    },
                );
            } else {
                return Err(format!("ia.toml:{}: dependency `{key}` missing `path` or `git`", idx + 1));
            }
        } else {
            specs.insert(key, DepSpec::Path(PathBuf::from(crate::unquote_toml(val)?)));
        }
    }
    Ok(specs)
}

pub(crate) fn split_inline_table_pairs(inner: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut in_str = false;
    let mut quote = '"';
    for (i, ch) in inner.char_indices() {
        if in_str {
            if ch == quote {
                in_str = false;
            }
        } else if ch == '"' || ch == '\'' {
            in_str = true;
            quote = ch;
        } else if ch == ',' {
            out.push(inner[start..i].trim());
            start = i + 1;
        }
    }
    if start < inner.len() {
        out.push(inner[start..].trim());
    }
    out
}

/// Fetch/sync all dependencies declared in `ia.toml` and write deterministic `ia.lock`.
pub fn install_dependencies(project_root: &Path) -> Result<Vec<String>, String> {
    let manifest_path = project_root.join("ia.toml");
    let manifest_src = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("failed to read `{}`: {e}", manifest_path.display()))?;
    let specs = parse_dependency_specs(&manifest_src)?;
    let mut lock_entries: BTreeMap<String, (String, Option<String>, String)> = BTreeMap::new();
    let mut summary = Vec::new();

    for (name, spec) in specs {
        match spec {
            DepSpec::Path(p) => {
                let p_norm = p.to_string_lossy().replace('\\', "/");
                let src = format!("path:{p_norm}");
                let sum = crate::compute_dep_checksum(project_root, &name, &src, Some(&p));
                lock_entries.insert(name.clone(), (src, None, sum));
                summary.push(format!("{name} (path: {p_norm})"));
            }
            DepSpec::Git { url, rev, version } => {
                let resolved = fetch_git_dependency(
                    project_root,
                    &name,
                    &url,
                    rev.as_deref(),
                    version.as_deref(),
                )?;
                let src = format!("git:{}#{}", resolved.git_url, resolved.resolved_ref);
                let sum = crate::compute_dep_checksum(
                    project_root,
                    &name,
                    &format!("{src}@{}", resolved.commit_sha),
                    Some(&resolved.checkout_dir),
                );
                let short_sha = &resolved.commit_sha[..resolved.commit_sha.len().min(10)];
                summary.push(format!(
                    "{name} ({} @ {short_sha})",
                    resolved.resolved_ref
                ));
                lock_entries.insert(name, (src, Some(resolved.commit_sha), sum));
            }
        }
    }

    let lock_path = project_root.join("ia.lock");
    let mut lock_out = String::from("# Auto-generated by `ia install` / `ia add` — do not edit manually\n");
    for (pkg_name, (src, commit, sum)) in lock_entries {
        lock_out.push_str(&format!(
            "\n[[package]]\nname = \"{pkg_name}\"\nsource = \"{src}\"\n"
        ));
        if let Some(sha) = commit {
            lock_out.push_str(&format!("commit = \"{sha}\"\n"));
        }
        lock_out.push_str(&format!("checksum = \"{sum}\"\n"));
    }
    fs::write(&lock_path, lock_out).map_err(|e| e.to_string())?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_parsing_and_constraint_matching() {
        let tags = vec![
            "v0.9.0".to_string(),
            "v1.0.0".to_string(),
            "v1.2.0".to_string(),
            "v1.2.5".to_string(),
            "v1.4.1".to_string(),
            "v2.0.0".to_string(),
        ];
        assert_eq!(
            select_best_semver_tag(&tags, "^1.2.0").map(|(t, _)| t),
            Some("v1.4.1")
        );
        assert_eq!(
            select_best_semver_tag(&tags, "~1.2.0").map(|(t, _)| t),
            Some("v1.2.5")
        );
        assert_eq!(
            select_best_semver_tag(&tags, ">=1.0.0, <1.3.0").map(|(t, _)| t),
            Some("v1.2.5")
        );
        assert_eq!(
            select_best_semver_tag(&tags, "=1.0.0").map(|(t, _)| t),
            Some("v1.0.0")
        );
        assert_eq!(
            select_best_semver_tag(&tags, "*").map(|(t, _)| t),
            Some("v2.0.0")
        );
        assert!(is_semver_constraint("^1.2.0"));
        assert!(is_semver_constraint(">=1.0.0, <2.0.0"));
        assert!(!is_semver_constraint("main"));
        let with_meta = SemVer::parse("1.2.3-alpha.1+build.42").unwrap();
        assert_eq!(with_meta.pre.as_deref(), Some("alpha.1"));
        assert_eq!(with_meta.to_string(), "1.2.3-alpha.1");
    }

    #[test]
    fn git_dependency_add_with_semver_and_install_roundtrip() {
        let base = std::env::temp_dir().join(format!("ia_pkg_git_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let remote_repo = base.join("remote_math");
        let app_dir = base.join("app");
        fs::create_dir_all(remote_repo.join("src")).unwrap();

        // Initialize a real local git repository with two SemVer tags: v1.0.0 and v1.2.3
        run_git(&["init", "--quiet"], Some(&remote_repo)).unwrap();
        run_git(&["config", "user.email", "test@ia-lang.org"], Some(&remote_repo)).unwrap();
        run_git(&["config", "user.name", "IA Test"], Some(&remote_repo)).unwrap();
        fs::write(
            remote_repo.join("ia.toml"),
            "[package]\nname = \"remote_math\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            remote_repo.join("src/lib.ia"),
            "pub fn factor() -> i64 [pure] { 10 }\n",
        )
        .unwrap();
        run_git(&["add", "."], Some(&remote_repo)).unwrap();
        run_git(&["commit", "--quiet", "-m", "v1.0.0"], Some(&remote_repo)).unwrap();
        run_git(&["tag", "v1.0.0"], Some(&remote_repo)).unwrap();

        fs::write(
            remote_repo.join("src/lib.ia"),
            "pub fn factor() -> i64 [pure] { 42 }\n",
        )
        .unwrap();
        run_git(&["add", "."], Some(&remote_repo)).unwrap();
        run_git(&["commit", "--quiet", "-m", "v1.2.3"], Some(&remote_repo)).unwrap();
        run_git(&["tag", "v1.2.3"], Some(&remote_repo)).unwrap();

        fs::write(
            remote_repo.join("src/lib.ia"),
            "pub fn factor() -> i64 [pure] { 99 }\n",
        )
        .unwrap();
        run_git(&["add", "."], Some(&remote_repo)).unwrap();
        run_git(&["commit", "--quiet", "-m", "v2.0.0"], Some(&remote_repo)).unwrap();
        run_git(&["tag", "v2.0.0"], Some(&remote_repo)).unwrap();

        crate::scaffold_new_project_with_template(&app_dir, crate::ProjectTemplate::Cli).unwrap();
        let remote_url = remote_repo.to_string_lossy().replace('\\', "/");
        let lock = crate::add_dependency_with_version(
            &app_dir,
            "remote_math",
            None,
            Some(&remote_url),
            None,
            Some(">=1.0.0, <2.0.0"),
        )
        .unwrap();
        assert!(lock.is_file());
        let lock_text = fs::read_to_string(&lock).unwrap();
        assert!(lock_text.contains("v1.2.3"), "expected v1.2.3 in lock: {lock_text}");
        assert!(lock_text.contains("commit = \""), "expected commit sha in lock: {lock_text}");

        // Delete checkout and verify `install_dependencies` restores exact v1.2.3 tag cleanly
        fs::remove_dir_all(app_dir.join(".ia")).unwrap();
        let installed = install_dependencies(&app_dir).unwrap();
        assert_eq!(installed.len(), 1);
        assert!(installed[0].contains("v1.2.3"), "got: {:?}", installed);

        let checked_out_lib = fs::read_to_string(app_dir.join(".ia/deps/remote_math/src/lib.ia")).unwrap();
        assert!(checked_out_lib.contains("42"));

        // Verify `load_from_path` resolves the git dependency with compound SemVer in ia.toml
        fs::write(
            app_dir.join("src/main.ia"),
            "use remote_math::factor\npub fn main() [io] { println(factor()) }\n",
        )
        .unwrap();
        let loaded = crate::load_from_path(&app_dir).unwrap();
        assert!(loaded.diagnostics.is_empty(), "diags: {:?}", loaded.diagnostics);

        let _ = fs::remove_dir_all(&base);
    }
}
