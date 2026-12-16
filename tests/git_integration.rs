use gitgrove::{
    git::{parse_changes, parse_graph, Repo},
    model::{split_diff, tree, words, Kind},
    terminal::{clean, fit, graph_fit, read_key, Key},
};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};
static NEXT: AtomicUsize = AtomicUsize::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "gitgrove-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&p).unwrap();
        let f = Self(p);
        f.git(&["init", "-q", "-b", "main"]);
        f.git(&["config", "user.name", "GitGrove Test"]);
        f.git(&["config", "user.email", "gitgrove@example.invalid"]);
        f.git(&["config", "commit.gpgsign", "false"]);
        f
    }
    fn git(&self, args: &[&str]) -> String {
        let o = Command::new("git")
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8(o.stdout).unwrap().trim_end().to_string()
    }
    fn write(&self, p: &str, s: &str) {
        let p = self.0.join(p);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }
    fn commit(&self, msg: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
        self.git(&["rev-parse", "HEAD"])
    }
    fn repo(&self) -> Repo {
        Repo::discover(&self.0).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn root_and_comparison() {
    let f = Fixture::new();
    f.write("src/a.txt", "first\n");
    let root = f.commit("initial");
    f.write("src/a.txt", "second\n");
    let second = f.commit("update");
    f.write("src/b.txt", "new\n");
    let third = f.commit("third");
    let r = f.repo();
    let root_files = r.changes(None, &root).unwrap();
    assert_eq!(root_files[0].status, "A");
    assert!(r
        .patch(None, &root, &root_files[0])
        .unwrap()
        .contains("+first"));
    let files = r.changes(Some(&root), &third).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(r.changes(Some(&second), &third).unwrap().len(), 1);
    let patch = r.patch(Some(&root), &third, &files[0]).unwrap();
    assert!(patch.contains("-first\n+second"));
    let reverse = r
        .patch(
            Some(&third),
            &root,
            &r.changes(Some(&third), &root).unwrap()[0],
        )
        .unwrap();
    assert!(reverse.contains("-second\n+first"));
    assert_eq!(tree(&files)[0].label, "▾ src/");
}
#[test]
fn branch_graph_and_merge() {
    let f = Fixture::new();
    f.write("base", "base\n");
    let root = f.commit("root");
    f.git(&["switch", "-c", "feature"]);
    f.write("feature", "feature\n");
    let feature = f.commit("feature");
    f.git(&["switch", "main"]);
    f.write("main", "main\n");
    let main = f.commit("main change");
    f.git(&["merge", "--no-ff", "-m", "merge feature", "feature"]);
    let r = f.repo();
    let history = r.history(500).unwrap();
    assert_eq!(history.commits.len(), 4);
    assert_eq!(history.commits[0].parents, vec![main, feature.clone()]);
    // Note: rows with commit.is_none() were for ASCII graph formatting, no longer needed
    // with custom layout engine. All rows now correspond to commits.
    assert!(history.rows.iter().all(|r| r.commit.is_some()));
    assert!(history.commits.iter().any(|c| c.id == root));
    assert_eq!(r.branches_at(&feature).unwrap(), vec!["feature"]);
    assert_eq!(
        r.changes(Some(&history.commits[0].parents[0]), &history.commits[0].id)
            .unwrap()[0]
            .path,
        "feature"
    );
}
#[test]
fn stash_switch_restore() {
    let f = Fixture::new();
    f.write("tracked", "old\n");
    f.commit("root");
    f.git(&["branch", "other"]);
    f.write("staged", "staged\n");
    f.git(&["add", "staged"]);
    f.write("tracked", "dirty\n");
    f.write("untracked", "untracked\n");
    let r = f.repo();
    let before = f.git(&["status", "--porcelain"]);
    assert!(r.switch("missing").is_err());
    assert_eq!(before, f.git(&["status", "--porcelain"]));
    assert!(f.git(&["stash", "list"]).is_empty());
    r.switch("other").unwrap();
    assert_eq!(r.head(), "other");
    assert!(f.git(&["status", "--porcelain"]).is_empty());
    assert!(!f.git(&["stash", "list"]).is_empty());
    r.switch("main").unwrap();
    r.action(&["stash", "pop", "--index"]).unwrap();
    assert_eq!(before, f.git(&["status", "--porcelain"]));
    assert_eq!(fs::read_to_string(f.0.join("tracked")).unwrap(), "dirty\n");
}
#[test]
fn rename_and_unusual_path() {
    let f = Fixture::new();
    f.write("src/old name.txt", "unchanged content\n");
    let a = f.commit("before");
    f.git(&["mv", "src/old name.txt", "src/new name.txt"]);
    let b = f.commit("rename");
    let r = f.repo();
    let files = r.changes(Some(&a), &b).unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].status, "R100");
    assert_eq!(files[0].old.as_deref(), Some("src/old name.txt"));
    assert!(r
        .patch(Some(&a), &b, &files[0])
        .unwrap()
        .contains("rename from"));
}
#[test]
fn empty_repo() {
    let f = Fixture::new();
    assert!(f.repo().history(500).unwrap().commits.is_empty());
}
#[test]
fn diff_alignment() {
    let rows = split_diff("@@ -10,3 +20,4 @@\n context\n-old\n+new\n+extra\n end\n");
    assert_eq!(rows[1].old_no, Some(10));
    assert_eq!(rows[2].kind, Kind::Changed);
    assert_eq!((rows[2].old_no, rows[2].new_no), (Some(11), Some(21)));
    assert_eq!((rows[3].old_no, rows[3].new_no), (None, Some(22)));
    assert_eq!((rows[4].old_no, rows[4].new_no), (Some(12), Some(23)));
}
#[test]
fn parsing_and_terminal_safety() {
    assert_eq!(
        words("commit 'hello world'").unwrap(),
        vec!["commit", "hello world"]
    );
    assert!(words("commit '").is_err());
    assert!(parse_changes(b"R100\0old\0").is_err());
    let h = parse_graph(&format!(
        "* \x1f{}\x1f\x1fmain\x1fA\x1f2026-01-01\x1froot\n|\\",
        "a".repeat(40)
    ));
    assert_eq!(h.commits.len(), 1);
    assert_eq!(h.rows.len(), 2);
    assert!(!clean("\x1b[2J").contains('\x1b'));
    assert_eq!(fit("ab界z", 4, 0), "ab界");
    assert!(graph_fit("\x1b[2J*", 5, false).0.contains('●'));
    assert_eq!(
        read_key(&mut &b"\x1b[<16;3;4M"[..]).unwrap(),
        Some(Key::Mouse {
            button: 16,
            x: 2,
            y: 3
        })
    );
    assert_eq!(read_key(&mut &b"\x1b\r"[..]).unwrap(), Some(Key::AltEnter));
}

#[test]
fn literal_paths_and_manual_stash() {
    let f = Fixture::new();
    f.write("root", "root\n");
    let base = f.commit("root");
    let r = f.repo();
    f.write("[ab].txt", "literal\n");
    f.write("a.txt", "other\n");
    r.action(&["add", "--", "[ab].txt"]).unwrap();
    assert_eq!(f.git(&["diff", "--cached", "--name-only"]), "[ab].txt");
    r.action(&["restore", "--staged", "--", "[ab].txt"])
        .unwrap();
    assert!(f.git(&["diff", "--cached", "--name-only"]).is_empty());
    let before = f.git(&["status", "--porcelain"]);
    r.action(&["stash", "push", "--include-untracked"]).unwrap();
    assert!(f.git(&["status", "--porcelain"]).is_empty());
    assert!(!f.0.join("[ab].txt").exists());
    assert!(!f.0.join("a.txt").exists());
    r.action(&["stash", "pop", "--index"]).unwrap();
    assert_eq!(f.git(&["status", "--porcelain"]), before);
    let target = f.commit("add files");
    let files = r.changes(Some(&base), &target).unwrap();
    let file = files.iter().find(|f| f.path == "[ab].txt").unwrap();
    let patch = r.patch(Some(&base), &target, file).unwrap();
    assert!(patch.contains("+literal"));
    assert!(!patch.contains("+other"));
}

#[test]
fn themed_graph_and_collapsible_tree() {
    use gitgrove::git::FileChange;
    use gitgrove::model::tree_filtered;
    use gitgrove::terminal::{self as t, graph_cells, render_graph};
    use std::collections::BTreeSet;
    let cells = graph_cells("\x1b[31m|\x1b[m * ");
    assert_eq!(cells[0].color, Some(0));
    assert_eq!(cells[2].color, None);
    let (drawn, width) = render_graph(&cells, 4, true, Some(1), '◆');
    assert_eq!(width, 4);
    assert!(drawn.contains('┃') && drawn.contains('◆'));
    assert!(drawn.contains(t::RED) && drawn.contains(t::GREEN));
    assert!(!drawn.contains("38;5;") && !drawn.contains("48;5;"));
    let (clipped, width) = render_graph(&cells, 2, false, None, '●');
    assert_eq!(width, 2);
    assert!(clipped.contains('›'));
    let files = vec![
        FileChange {
            status: "M".into(),
            path: "src/nested/a.rs".into(),
            old: None,
        },
        FileChange {
            status: "A".into(),
            path: "src/b.rs".into(),
            old: None,
        },
    ];
    let mut closed = BTreeSet::new();
    closed.insert("src/nested/".into());
    let rows = tree_filtered(&files, &closed);
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1].label, "▸ nested/");
    assert_eq!(rows[2].file, Some(1));
    closed.insert("src/".into());
    assert_eq!(tree_filtered(&files, &closed).len(), 1);
    assert_eq!(tree_filtered(&files, &BTreeSet::new()).len(), 4);
}

#[test]
fn checkout_history_ignores_stash_commits() {
    let f = Fixture::new();
    f.write("tracked", "root\n");
    let root = f.commit("root");
    f.git(&["branch", "other"]);
    f.write("tracked", "main\n");
    let main = f.commit("main");
    let r = f.repo();
    f.write("tracked", "dirty\n");
    f.write("untracked", "untracked\n");
    f.write("staged", "staged\n");
    f.git(&["add", "staged"]);
    let before = f.git(&["status", "--porcelain"]);
    let report = r.switch("other").unwrap();
    assert!(report.changed && report.stashed);
    assert!(report.output.contains("Changes saved in stash"));
    assert_eq!(
        f.git(&["rev-list", "--parents", "-n", "1", "refs/stash"])
            .split_whitespace()
            .count(),
        4
    );
    let h = r.history(500).unwrap();
    assert_eq!(h.commits.len(), 2);
    assert!(h
        .commits
        .iter()
        .any(|c| c.id == root && c.refs.contains("HEAD -> other")));
    assert!(h.commits.iter().any(|c| c.id == main));
    assert!(f.git(&["status", "--porcelain"]).is_empty());
    let unchanged = r.switch("other").unwrap();
    assert!(!unchanged.changed && !unchanged.stashed);
    let clean = r.switch("main").unwrap();
    assert!(clean.changed && !clean.stashed);
    assert_eq!(f.git(&["stash", "list"]).lines().count(), 1);
    r.action(&["stash", "pop", "--index"]).unwrap();
    assert_eq!(f.git(&["status", "--porcelain"]), before);
    // Detached HEAD must still be included even when --all excludes stashes.
    f.commit("restored work");
    f.git(&["switch", "--detach", &root]);
    f.write("detached", "detached\n");
    let detached = f.commit("detached");
    assert!(r
        .history(500)
        .unwrap()
        .commits
        .iter()
        .any(|c| c.id == detached));
}
