//! Project-relative selection and a read-only view of Git's index.
use crate::extract::{denylist_reason, resolve_repo_file, safe_root};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

type Entries = BTreeMap<String, (String, String)>;

pub struct Scope {
    pub(crate) root: PathBuf,
    pub(crate) index: Option<Entries>,
    paths: Option<BTreeSet<String>>,
    changed: BTreeSet<String>,
    escalated: bool,
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let result = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .map_err(|_| "cannot invoke Git")?;
    if !result.status.success() {
        return Err("cannot read Git scope or baseline".into());
    }
    Ok(result.stdout)
}

fn records(root: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    let raw = String::from_utf8(git(root, args)?).map_err(|_| "non-UTF-8 Git path")?;
    Ok(raw.split_terminator('\0').map(String::from).collect())
}

fn entries(root: &Path, args: &[&str], index: bool) -> Result<Entries, String> {
    let mut entries = Entries::new();
    for item in records(root, args)? {
        let (meta, path) = item.split_once('\t').ok_or("invalid Git entry")?;
        let fields: Vec<_> = meta.split_whitespace().collect();
        if fields.len() != 3 || (index && fields[2] != "0") || path.contains('\\') {
            return Err("unsupported or unmerged Git entry".into());
        }
        entries.insert(
            path.into(),
            (fields[0].into(), fields[if index { 1 } else { 2 }].into()),
        );
    }
    Ok(entries)
}

impl Scope {
    pub fn full(root: &Path) -> Result<Self, String> {
        Ok(Self {
            root: safe_root(root)?,
            index: None,
            paths: None,
            changed: BTreeSet::new(),
            escalated: false,
        })
    }

    pub fn new(
        root: &Path,
        paths: &[String],
        changed: bool,
        base: Option<&str>,
        staged: bool,
    ) -> Result<Self, String> {
        let mut scope = Self::full(root)?;
        if paths.is_empty() && !changed && !staged {
            return Ok(scope);
        }
        let root = scope.root.as_path();
        let mut selected = BTreeSet::new();
        for path in paths {
            let normalized = path.replace('\\', "/");
            if normalized.is_empty()
                || normalized.starts_with('/')
                || normalized.contains(':')
                || normalized.split('/').any(|p| p == "..")
            {
                return Err("expected project-relative path".into());
            }
            let path = normalized
                .split('/')
                .filter(|p| !p.is_empty() && *p != ".")
                .collect::<Vec<_>>()
                .join("/");
            if !root
                .join(&path)
                .try_exists()
                .map_err(|_| "cannot inspect path")?
            {
                scope.escalated = true;
            }
            // Keep denied paths lexical so selector diagnostics retain their
            // rule ID and never follow a protected link just to normalize case.
            let actual = if cfg!(windows)
                && denylist_reason(&path).is_none()
                && root.join(&path).exists()
                && !Path::new(&path)
                    .ancestors()
                    .any(|p| crate::extract::is_reparse_or_symlink(&root.join(p)))
            {
                let resolved = resolve_repo_file(root, Path::new(&path))?;
                resolved
                    .strip_prefix(root)
                    .map_err(|_| "path_escape")?
                    .to_string_lossy()
                    .replace('\\', "/")
            } else {
                path
            };
            selected.insert(actual);
        }
        scope.paths = Some(selected.clone());
        let in_git = root.ancestors().any(|dir| dir.join(".git").exists());
        if !in_git && !changed && !staged {
            scope.changed = selected;
            return Ok(scope);
        }
        let prefix = git(root, &["rev-parse", "--show-prefix"])?;
        if !prefix.trim_ascii().is_empty() {
            return Err("Git scopes require the project at the repository root".into());
        }
        let head = git(
            root,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{}^{{commit}}", base.unwrap_or("HEAD")),
            ],
        );
        let revision = match head {
            Ok(bytes) => Some(
                String::from_utf8(bytes)
                    .map_err(|_| "invalid revision")?
                    .trim()
                    .to_string(),
            ),
            Err(_) if base.is_none() && git(root, &["symbolic-ref", "-q", "HEAD"]).is_ok() => None,
            Err(e) => return Err(e),
        };
        if staged {
            let index = entries(root, &["ls-files", "--stage", "-z"], true)?;
            if let Some(rev) = revision {
                let previous = entries(root, &["ls-tree", "-rz", &rev], false)?;
                scope.escalated = previous.keys().any(|p| !index.contains_key(p));
                scope.changed.extend(
                    index
                        .iter()
                        .filter(|(p, v)| previous.get(*p) != Some(*v))
                        .map(|(p, _)| p.clone()),
                );
            } else {
                scope.escalated = true
            }
            scope.index = Some(index);
        } else if let Some(rev) = revision {
            let diff = records(
                root,
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-renames",
                    "--name-status",
                    "-z",
                    &rev,
                    "--",
                ],
            )?;
            let (pairs, tail) = diff.as_chunks::<2>();
            if !tail.is_empty() {
                return Err("invalid Git diff".into());
            }
            for pair in pairs {
                scope.escalated |= pair[0] == "D";
                scope.changed.insert(pair[1].clone());
            }
            scope.changed.extend(records(
                root,
                &["ls-files", "--others", "--exclude-standard", "-z"],
            )?);
        } else {
            scope.escalated = true
        }
        if changed || staged {
            scope.paths = Some(scope.changed.clone())
        }

        Ok(scope)
    }

    pub fn protect(&mut self, config: &crate::rules::Config, rubric: &crate::rules::Rubric) {
        let mut inputs = vec!["truing.yaml".into(), "rubric.yaml".into()];
        inputs.extend(
            config
                .rubric
                .iter()
                .chain(&config.additional_rubrics)
                .chain([&config.golden_cases])
                .map(|p| p.to_string_lossy().replace('\\', "/")),
        );
        inputs.extend(
            rubric
                .rules
                .iter()
                .filter_map(|r| r.choices_from.as_ref().map(|c| c.path.clone())),
        );
        inputs.extend(
            config
                .gate_facts
                .iter()
                .flat_map(|g| g.evidence.iter().cloned()),
        );
        inputs.extend(rubric.bases.iter().cloned());
        let normalized: BTreeSet<_> = inputs
            .iter()
            .map(|p| {
                p.replace('\\', "/")
                    .split('/')
                    .filter(|s| *s != "." && !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("/")
                    .to_ascii_lowercase()
            })
            .collect();
        self.escalated |= self.changed.iter().any(|p| {
            let p = p.to_ascii_lowercase();
            p.starts_with(".config/truing/") || p == ".config/truing" || normalized.contains(&p)
        });
    }

    pub fn label(&self) -> &'static str {
        if self.escalated {
            "escalated-full"
        } else if self.paths.is_some() {
            "incremental"
        } else {
            "full"
        }
    }

    pub(crate) fn includes(&self, path: &str) -> bool {
        self.escalated
            || self.paths.as_ref().is_none_or(|paths| {
                Path::new(path)
                    .ancestors()
                    .any(|p| paths.contains(&p.to_string_lossy().replace('\\', "/")))
            })
    }

    pub(crate) fn intersects(&self, path: &str) -> bool {
        self.includes(path)
            || self
                .paths
                .as_ref()
                .is_some_and(|paths| paths.iter().any(|p| Path::new(p).starts_with(path)))
    }

    pub fn resolve(&self, path: &Path) -> Result<PathBuf, String> {
        if self.index.is_none() {
            return resolve_repo_file(&self.root, path);
        }
        let path = path.strip_prefix(&self.root).unwrap_or(path);
        if path.components().any(|c| {
            !matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) {
            return Err("path_escape".into());
        }
        if let Some(reason) = denylist_reason(&path.to_string_lossy()) {
            return Err(reason.into());
        }
        Ok(self.root.join(path))
    }

    fn blob(&self, path: &Path) -> Result<&str, String> {
        let rel = path
            .strip_prefix(&self.root)
            .map_err(|_| "path_escape")?
            .to_string_lossy()
            .replace('\\', "/");
        let (mode, id) = self
            .index
            .as_ref()
            .and_then(|i| i.get(&rel))
            .ok_or("missing index file")?;
        if !matches!(mode.as_str(), "100644" | "100755") {
            return Err("unsupported index file".into());
        }
        Ok(id)
    }

    pub(crate) fn regular(&self, relative: &Path) -> bool {
        let Ok(file) = self.resolve(relative) else {
            return false;
        };
        if self.index.is_some() {
            return self.blob(&file).is_ok();
        }
        file.is_file()
            && !relative
                .ancestors()
                .any(|p| crate::extract::is_reparse_or_symlink(&self.root.join(p)))
    }

    pub(crate) fn read(&self, resolved: &Path) -> Result<String, String> {
        if self.index.is_some() {
            return String::from_utf8(git(
                &self.root,
                &["cat-file", "blob", self.blob(resolved)?],
            )?)
            .map_err(|_| "invalid index text".into());
        }
        fs::read_to_string(resolved).map_err(|e| e.to_string())
    }
}
