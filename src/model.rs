use crate::git::FileChange;

#[derive(Clone, Debug)]
pub struct TreeRow {
    pub label: String,
    pub depth: usize,
    pub file: Option<usize>,
    pub path: String,
}
#[derive(Default)]
struct Dir {
    dirs: std::collections::BTreeMap<String, Dir>,
    files: Vec<(String, usize)>,
}
pub fn tree(files: &[FileChange]) -> Vec<TreeRow> {
    tree_filtered(files, &std::collections::BTreeSet::new())
}
pub fn tree_filtered(
    files: &[FileChange],
    collapsed: &std::collections::BTreeSet<String>,
) -> Vec<TreeRow> {
    let mut root = Dir::default();
    for (i, f) in files.iter().enumerate() {
        let mut parts: Vec<_> = f.path.split('/').collect();
        let name = parts.pop().unwrap_or("");
        let mut dir = &mut root;
        for p in parts {
            dir = dir.dirs.entry(p.to_string()).or_default();
        }
        dir.files.push((name.to_string(), i));
    }
    fn flatten(
        dir: &Dir,
        prefix: &str,
        depth: usize,
        out: &mut Vec<TreeRow>,
        files: &[FileChange],
        collapsed: &std::collections::BTreeSet<String>,
    ) {
        for (name, child) in &dir.dirs {
            let path = format!("{prefix}{name}/");
            let closed = collapsed.contains(&path);
            out.push(TreeRow {
                label: format!("{} {name}/", if closed { "▸" } else { "▾" }),
                depth,
                file: None,
                path: path.clone(),
            });
            if !closed {
                flatten(child, &path, depth + 1, out, files, collapsed);
            }
        }
        let mut entries = dir.files.clone();
        entries.sort();
        for (name, i) in entries {
            out.push(TreeRow {
                label: format!("{} {name}", files[i].status),
                depth,
                file: Some(i),
                path: files[i].path.clone(),
            });
        }
    }
    let mut rows = Vec::new();
    flatten(&root, "", 0, &mut rows, files, collapsed);
    rows
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Context,
    Changed,
    Meta,
}
#[derive(Clone, Debug)]
pub struct DiffRow {
    pub old_no: Option<usize>,
    pub new_no: Option<usize>,
    pub old: String,
    pub new: String,
    pub kind: Kind,
}
fn meta(line: &str) -> DiffRow {
    DiffRow {
        old_no: None,
        new_no: None,
        old: line.into(),
        new: line.into(),
        kind: Kind::Meta,
    }
}
fn hunk_number(s: &str) -> Option<usize> {
    s.get(1..)?.split(',').next()?.parse().ok()
}

pub fn split_diff(patch: &str) -> Vec<DiffRow> {
    let mut rows = Vec::new();
    let mut old_no = 0;
    let mut new_no = 0;
    let mut in_hunk = false;
    let mut removed: Vec<(usize, String)> = Vec::new();
    let mut added: Vec<(usize, String)> = Vec::new();
    fn flush(
        rows: &mut Vec<DiffRow>,
        removed: &mut Vec<(usize, String)>,
        added: &mut Vec<(usize, String)>,
    ) {
        for i in 0..removed.len().max(added.len()) {
            rows.push(DiffRow {
                old_no: removed.get(i).map(|x| x.0),
                new_no: added.get(i).map(|x| x.0),
                old: removed.get(i).map(|x| x.1.clone()).unwrap_or_default(),
                new: added.get(i).map(|x| x.1.clone()).unwrap_or_default(),
                kind: Kind::Changed,
            });
        }
        removed.clear();
        added.clear();
    }
    for line in patch.lines() {
        if line.starts_with("@@ ") {
            flush(&mut rows, &mut removed, &mut added);
            let mut parts = line.split_whitespace().skip(1);
            old_no = parts.next().and_then(hunk_number).unwrap_or(0);
            new_no = parts.next().and_then(hunk_number).unwrap_or(0);
            in_hunk = true;
            rows.push(meta(line));
            continue;
        }
        if line.starts_with("diff --git ") {
            in_hunk = false;
        }
        if in_hunk {
            if let Some(s) = line.strip_prefix('-') {
                removed.push((old_no, s.into()));
                old_no += 1;
                continue;
            }
            if let Some(s) = line.strip_prefix('+') {
                added.push((new_no, s.into()));
                new_no += 1;
                continue;
            }
        }
        flush(&mut rows, &mut removed, &mut added);
        if in_hunk {
            if let Some(s) = line.strip_prefix(' ') {
                rows.push(DiffRow {
                    old_no: Some(old_no),
                    new_no: Some(new_no),
                    old: s.into(),
                    new: s.into(),
                    kind: Kind::Context,
                });
                old_no += 1;
                new_no += 1;
                continue;
            }
        }
        rows.push(meta(line));
    }
    flush(&mut rows, &mut removed, &mut added);
    rows
}

pub fn words(line: &str) -> Result<Vec<String>, String> {
    let mut result = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut escape = false;
    let mut started = false;
    for c in line.chars() {
        if escape {
            word.push(c);
            escape = false;
            started = true;
            continue;
        }
        if c == '\\' && quote != Some('\'') {
            escape = true;
            started = true;
            continue;
        }
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                word.push(c);
            }
            continue;
        }
        if c == '\'' || c == '"' {
            quote = Some(c);
            started = true;
        } else if c.is_whitespace() {
            if started {
                result.push(std::mem::take(&mut word));
                started = false;
            }
        } else {
            word.push(c);
            started = true;
        }
    }
    if quote.is_some() || escape {
        return Err("Unclosed quote or escape".into());
    }
    if started {
        result.push(word);
    }
    Ok(result)
}
