use std::path::{Path, PathBuf};
use std::process::Command;

pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Debug)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub refs: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}
#[derive(Clone, Debug)]
pub struct GraphRow {
    pub graph: String,
    pub commit: Option<usize>,
}
#[derive(Default, Debug)]
pub struct History {
    pub commits: Vec<Commit>,
    pub rows: Vec<GraphRow>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub status: String,
    pub path: String,
    pub old: Option<String>,
}
#[derive(Clone, Debug)]
pub struct SwitchOutcome {
    pub output: String,
    pub stashed: bool,
    pub changed: bool,
}
#[derive(Clone, Debug)]
pub struct Repo {
    pub root: PathBuf,
}

impl Repo {
    pub fn discover(path: &Path) -> Result<Self> {
        let out = Command::new("git")
            .current_dir(path)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err("Not inside a Git working tree".into());
        }
        let root = String::from_utf8(out.stdout).map_err(|_| "Repository path is not UTF-8")?;
        Ok(Self {
            root: PathBuf::from(root.trim_end_matches('\n')),
        })
    }
    fn output(&self, args: &[&str]) -> Result<std::process::Output> {
        let mut command = Command::new("git");
        command
            .current_dir(&self.root)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GIT_LITERAL_PATHSPECS")
            .env("GIT_EDITOR", "true")
            .env("GIT_PAGER", "cat")
            .args(["--no-pager", "-c", "core.quotepath=false"]);
        // Only use literal pathspecs for commands that accept file paths.
        // Stash uses internal magic pathspecs to clean untracked files.
        if matches!(
            args.first().copied(),
            Some("diff" | "diff-tree" | "add" | "restore")
        ) {
            command.arg("--literal-pathspecs");
        }
        command.args(args).output().map_err(|e| e.to_string())
    }
    fn checked(&self, args: &[&str]) -> Result<std::process::Output> {
        let out = self.output(args)?;
        if out.status.success() {
            Ok(out)
        } else {
            let message = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(if message.is_empty() {
                format!("git {} failed ({})", args.join(" "), out.status)
            } else {
                message
            })
        }
    }
    pub fn run(&self, args: &[&str]) -> Result<String> {
        let out = self.checked(args)?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
    pub fn action(&self, args: &[&str]) -> Result<String> {
        let out = self.checked(args)?;
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
    pub fn history(&self, limit: usize) -> Result<History> {
        if self
            .output(&["rev-parse", "--verify", "HEAD"])?
            .status
            .success()
            || !self
                .run(&["for-each-ref", "--count=1", "--format=%(refname)"])?
                .trim()
                .is_empty()
        {
            let max = format!("--max-count={limit}");
            let format = "--format=%x1f%H%x1f%P%x1f%D%x1f%an%x1f%as%x1f%s";
            // Stashes are accessible via :stash list, not part of branch history.
            // A stash with untracked files has three parents and adds synthetic lanes.
            // Note: --graph and --color=always removed; we use custom layout engine now.
            let text = self.run(&[
                "log",
                "--exclude=refs/stash",
                "--all",
                "--topo-order",
                "--decorate=short",
                "--no-show-signature",
                &max,
                format,
            ])?;
            Ok(parse_history(&text))
        } else {
            Ok(History::default())
        }
    }

    /// Get commits without --graph for custom layout engine
    pub fn commits(&self, limit: usize) -> Result<Vec<Commit>> {
        if self
            .output(&["rev-parse", "--verify", "HEAD"])?
            .status
            .success()
            || !self
                .run(&["for-each-ref", "--count=1", "--format=%(refname)"])?
                .trim()
                .is_empty()
        {
            let max = format!("--max-count={limit}");
            let format = "--format=%x1f%H%x1f%P%x1f%D%x1f%an%x1f%as%x1f%s";
            let text = self.run(&[
                "log",
                "--exclude=refs/stash",
                "--all",
                "--topo-order",
                "--decorate=short",
                "--no-show-signature",
                &max,
                format,
            ])?;
            let mut commits = Vec::new();
            for line in text.lines() {
                let fields: Vec<&str> = line.splitn(7, '\x1f').collect();
                if fields.len() == 7
                    && fields[1].len() >= 40
                    && fields[1].bytes().all(|b| b.is_ascii_hexdigit())
                {
                    commits.push(Commit {
                        id: fields[1].into(),
                        parents: fields[2].split_whitespace().map(str::to_string).collect(),
                        refs: fields[3].into(),
                        author: fields[4].into(),
                        date: fields[5].into(),
                        subject: fields[6].into(),
                    });
                }
            }
            Ok(commits)
        } else {
            Ok(Vec::new())
        }
    }

    pub fn head(&self) -> String {
        self.run(&["symbolic-ref", "--quiet", "--short", "HEAD"])
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "(detached HEAD)".into())
    }
    pub fn body(&self, id: &str) -> Result<String> {
        self.run(&["show", "-s", "--no-show-signature", "--format=%b", id])
    }
    pub fn branches_at(&self, id: &str) -> Result<Vec<String>> {
        Ok(self
            .run(&[
                "for-each-ref",
                "--points-at",
                id,
                "--format=%(refname:short)",
                "refs/heads",
            ])?
            .lines()
            .map(str::to_string)
            .collect())
    }
    pub fn branches(&self) -> Result<String> {
        self.run(&["branch", "-a", "--no-color"])
    }
    fn diff_args<'a>(base: Option<&'a str>, target: &'a str) -> Vec<&'a str> {
        if let Some(base) = base {
            vec![
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                base,
                target,
            ]
        } else {
            vec![
                "diff-tree",
                "--root",
                "--no-commit-id",
                "-r",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                target,
            ]
        }
    }
    pub fn changes(&self, base: Option<&str>, target: &str) -> Result<Vec<FileChange>> {
        let mut args = Self::diff_args(base, target);
        args.extend(["--name-status", "-z", "-M", "--"]);
        let out = self.checked(&args)?;
        parse_changes(&out.stdout)
    }
    pub fn patch(&self, base: Option<&str>, target: &str, file: &FileChange) -> Result<String> {
        let mut args = Self::diff_args(base, target);
        args.extend(["--patch", "-M", "--"]);
        if let Some(old) = &file.old {
            args.push(old);
        }
        args.push(&file.path);
        self.run(&args)
    }
    pub fn switch(&self, branch: &str) -> Result<SwitchOutcome> {
        if branch == self.head() {
            return Ok(SwitchOutcome {
                output: format!("Already on {branch}"),
                stashed: false,
                changed: false,
            });
        }
        if branch.starts_with('-') || branch.is_empty() {
            return Err("Invalid branch name".into());
        }
        self.run(&["show-ref", "--verify", &format!("refs/heads/{branch}")])?;
        // Never create a stash or switch while an operation is in progress.
        for marker in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
            "BISECT_START",
        ] {
            let path = self.run(&["rev-parse", "--git-path", marker])?;
            if self.root.join(path.trim_end_matches('\n')).exists() {
                return Err(format!("Finish the current Git operation first ({marker})"));
            }
        }
        let dirty = !self
            .run(&["status", "--porcelain=v1", "--untracked-files=normal"])?
            .is_empty();
        let mut message = String::new();
        if dirty {
            message = self.action(&[
                "stash",
                "push",
                "--include-untracked",
                "-m",
                &format!(
                    "gitgrove: before switching from {} to {branch}",
                    self.head()
                ),
            ])?;
            if !self
                .run(&["status", "--porcelain=v1", "--untracked-files=normal"])?
                .is_empty()
            {
                return Err(format!(
                    "Working tree is still dirty after stash; switch cancelled.\n{message}"
                ));
            }
        }
        match self.action(&[
            "switch",
            "--no-guess",
            "--no-overwrite-ignore",
            "--",
            branch,
        ]) {
            Ok(out) => Ok(SwitchOutcome {
                output: format!(
                    "{message}{out}{}",
                    if dirty {
                        "\nChanges saved in stash; use :stash pop to restore."
                    } else {
                        ""
                    }
                ),
                stashed: dirty,
                changed: true,
            }),
            Err(err) => Err(format!(
                "{err}{}",
                if dirty {
                    "\nChanges remain safely in the stash."
                } else {
                    ""
                }
            )),
        }
    }
}

/// Parse history output without ASCII graph (we use custom layout engine).
pub fn parse_history(text: &str) -> History {
    let mut h = History::default();
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(7, '\x1f').collect();
        if fields.len() == 7
            && fields[1].len() >= 40
            && fields[1].bytes().all(|b| b.is_ascii_hexdigit())
        {
            let i = h.commits.len();
            h.commits.push(Commit {
                id: fields[1].into(),
                parents: fields[2].split_whitespace().map(str::to_string).collect(),
                refs: fields[3].into(),
                author: fields[4].into(),
                date: fields[5].into(),
                subject: fields[6].into(),
            });
            // No rows needed - we use custom layout engine for rendering.
            h.rows.push(GraphRow {
                graph: String::new(),
                commit: Some(i),
            });
        }
    }
    h
}

pub fn parse_graph(text: &str) -> History {
    let mut h = History::default();
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(7, '\x1f').collect();
        if fields.len() == 7
            && fields[1].len() >= 40
            && fields[1].bytes().all(|b| b.is_ascii_hexdigit())
        {
            let i = h.commits.len();
            h.commits.push(Commit {
                id: fields[1].into(),
                parents: fields[2].split_whitespace().map(str::to_string).collect(),
                refs: fields[3].into(),
                author: fields[4].into(),
                date: fields[5].into(),
                subject: fields[6].into(),
            });
            h.rows.push(GraphRow {
                graph: fields[0].into(),
                commit: Some(i),
            });
        } else {
            h.rows.push(GraphRow {
                graph: line.into(),
                commit: None,
            });
        }
    }
    h
}

pub fn parse_changes(bytes: &[u8]) -> Result<Vec<FileChange>> {
    let mut parts = bytes.split(|b| *b == 0).filter(|p| !p.is_empty());
    let decode = |p: &[u8]| {
        String::from_utf8(p.to_vec())
            .map_err(|_| "Non-UTF-8 Git paths are not supported in this version".to_string())
    };
    let mut files = Vec::new();
    while let Some(status) = parts.next() {
        let status = decode(status)?;
        let first = decode(parts.next().ok_or("Missing changed path")?)?;
        let (old, path) = if status.starts_with('R') || status.starts_with('C') {
            (
                Some(first),
                decode(parts.next().ok_or("Missing rename destination")?)?,
            )
        } else {
            (None, first)
        };
        files.push(FileChange { status, path, old });
    }
    Ok(files)
}
