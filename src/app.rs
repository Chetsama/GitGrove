use crate::kitty::{Graphics, Mode};
use crate::{
    git::{FileChange, History, Repo, Result},
    model::{self, DiffRow, Kind, TreeRow},
    terminal::{self as t, Key},
};
use std::io::{self, Read, Write};

#[derive(PartialEq, Eq, Clone, Copy)]
enum Focus {
    Graph,
    Files,
    Diff,
}
const COMMANDS: &[(&str, &str)] = &[
    ("status", "working tree status"),
    ("branches", "list local and remote branches"),
    (
        "switch <branch>",
        "switch local branch, auto-stashing changes",
    ),
    ("branch <name>", "create branch at HEAD"),
    ("fetch", "fetch all remotes"),
    ("pull", "pull fast-forward only"),
    ("push", "push current branch"),
    ("stage <path>", "stage a path"),
    ("stage-all", "stage all changes"),
    ("unstage <path>", "unstage a path"),
    ("commit <message>", "commit staged changes"),
    ("stash", "stash including untracked"),
    ("stash list", "list stashes"),
    ("stash pop", "restore latest stash, including index"),
    ("output", "show last checkout output"),
    ("refresh", "reload history"),
    ("more", "load 500 more commits"),
    ("help", "keyboard shortcuts"),
    ("quit", "exit"),
];

pub struct App {
    repo: Repo,
    history: History,
    limit: usize,
    head: String,
    selected: usize,
    graph_top: usize,
    anchor: Option<String>,
    body: String,
    files: Vec<FileChange>,
    tree: Vec<TreeRow>,
    file_cursor: usize,
    tree_top: usize,
    focus: Focus,
    diff: Option<Vec<DiffRow>>,
    diff_top: usize,
    diff_x: usize,
    status: String,
    palette: Option<String>,
    palette_index: usize,
    modal: Option<Vec<String>>,
    modal_top: usize,
    last_output: String,
    detail_scroll: usize,
    quit: bool,
    collapsed: std::collections::BTreeSet<String>,
    graph_layout: crate::graph::GraphLayout,
    diff_path: String,
    last_click: Option<(usize, std::time::Instant)>,
}
impl App {
    pub fn new(repo: Repo) -> Result<Self> {
        let history = repo.history(500)?;
        let head = repo.head();
        let graph_layout = crate::graph::build_graph_layout(&history.commits);
        let mut a = Self {
            repo,
            history,
            limit: 500,
            head,
            selected: 0,
            graph_top: 0,
            anchor: None,
            body: String::new(),
            files: vec![],
            tree: vec![],
            file_cursor: 0,
            tree_top: 0,
            focus: Focus::Graph,
            diff: None,
            diff_top: 0,
            diff_x: 0,
            status: "Ready".into(),
            palette: None,
            palette_index: 0,
            modal: None,
            modal_top: 0,
            last_output: String::new(),
            detail_scroll: 0,
            quit: false,
            last_click: None,
            collapsed: Default::default(),
            graph_layout,
            diff_path: String::new(),
        };
        a.load_selection();
        Ok(a)
    }
    fn current_id(&self) -> Option<String> {
        self.history
            .commits
            .get(self.selected)
            .map(|c| c.id.clone())
    }
    fn comparison(&self) -> Option<(Option<String>, String)> {
        let c = self.history.commits.get(self.selected)?;
        let base = self.anchor.clone().or_else(|| c.parents.first().cloned());
        Some((base, c.id.clone()))
    }
    fn load_selection(&mut self) {
        self.diff = None;
        self.diff_path.clear();
        if self.focus == Focus::Diff {
            self.focus = Focus::Files;
        }
        self.diff_top = 0;
        self.diff_x = 0;
        self.file_cursor = 0;
        self.tree_top = 0;
        self.detail_scroll = 0;
        self.files.clear();
        self.tree.clear();
        self.body.clear();
        self.collapsed.clear();
        if let Some((base, id)) = self.comparison() {
            match self.repo.body(&id) {
                Ok(body) => self.body = body,
                Err(e) => self.status = e,
            }
            match self.repo.changes(base.as_deref(), &id) {
                Ok(files) => {
                    self.tree = model::tree(&files);
                    self.files = files;
                    self.file_cursor = self.tree.iter().position(|r| r.file.is_some()).unwrap_or(0);
                }
                Err(e) => self.status = e,
            }
        }
    }
    fn reload(&mut self) {
        self.last_click = None;
        let old = self.current_id();
        match self.repo.history(self.limit) {
            Ok(h) => {
                self.history = h;
                self.graph_layout = crate::graph::build_graph_layout(&self.history.commits);
                self.head = self.repo.head();
                self.selected = old
                    .and_then(|id| self.history.commits.iter().position(|c| c.id == id))
                    .unwrap_or(0);
                self.load_selection();
            }
            Err(e) => self.status = e,
        }
    }
    fn select(&mut self, i: usize) {
        if i < self.history.commits.len() && i != self.selected {
            self.selected = i;
            self.load_selection();
        }
    }
    fn move_commit(&mut self, delta: isize) {
        self.select(move_index(self.selected, delta, self.history.commits.len()));
    }
    fn move_file(&mut self, delta: isize) {
        self.file_cursor = move_index(self.file_cursor, delta, self.tree.len());
    }
    fn activate_tree(&mut self) {
        if let Some(row) = self.tree.get(self.file_cursor) {
            if row.file.is_some() {
                self.open_diff();
                return;
            }
            let path = row.path.clone();
            if !self.collapsed.remove(&path) {
                self.collapsed.insert(path.clone());
            }
            self.tree = model::tree_filtered(&self.files, &self.collapsed);
            self.file_cursor = self.tree.iter().position(|r| r.path == path).unwrap_or(0);
        }
    }
    fn toggle_anchor(&mut self) {
        if let Some(id) = self.current_id() {
            if self.anchor.as_ref() == Some(&id) {
                self.anchor = None;
                self.status = "Comparison cleared".into();
            } else {
                self.anchor = Some(id);
                self.status = "Base pinned. Select another commit to compare; c clears.".into();
            }
            self.load_selection();
        }
    }
    fn open_diff(&mut self) {
        let Some(i) = self.tree.get(self.file_cursor).and_then(|r| r.file) else {
            return;
        };
        if let Some((base, id)) = self.comparison() {
            match self.repo.patch(base.as_deref(), &id, &self.files[i]) {
                Ok(p) => {
                    self.diff_path = self.files[i].path.clone();
                    self.diff = Some(model::split_diff(&p));
                    self.diff_top = 0;
                    self.diff_x = 0;
                    self.focus = Focus::Diff;
                }
                Err(e) => self.show(e),
            }
        }
    }
    fn show(&mut self, s: String) {
        self.modal = Some(if s.trim().is_empty() {
            vec!["Done".into()]
        } else {
            s.lines().map(str::to_string).collect()
        });
        self.modal_top = 0;
    }
    fn switch(&mut self, branch: &str) {
        let result = self.repo.switch(branch);
        self.reload();
        match result {
            Ok(outcome) => {
                self.last_output = outcome.output;
                self.status = if outcome.stashed {
                    format!("Stashed · switched to {branch}")
                } else if outcome.changed {
                    format!("Switched to {branch}")
                } else {
                    format!("Already on {branch}")
                };
            }
            Err(error) => {
                self.last_output = error;
                self.status = "Switch failed · :output for details".into();
            }
        }
    }
    fn switch_selected(&mut self) {
        if let Some(id) = self.current_id() {
            match self.repo.branches_at(&id) {
                Ok(b) if b.len() == 1 => self.switch(&b[0]),
                Ok(b) if !b.is_empty() => {
                    self.last_output=format!("Multiple local branches point to this commit. Use :switch <branch> to choose:\n{}",b.join("\n"));
                    self.status = "Multiple branches · :switch or :output".into();
                }
                Ok(_) => {
                    self.last_output="No local branch points to this commit. Checkout by branch name with :switch <branch>.".into();
                    self.status = "No local branch · use :switch".into();
                }
                Err(e) => {
                    self.last_output = e;
                    self.status = "Branch lookup failed · :output".into();
                }
            }
        }
    }
    fn candidates(&self) -> Vec<(&'static str, &'static str)> {
        let query = self.palette.as_deref().unwrap_or("").trim();
        COMMANDS
            .iter()
            .copied()
            .filter(|(name, _)| name.starts_with(query))
            .collect()
    }
    fn complete(&mut self) {
        if let Some((name, _)) = self.candidates().get(self.palette_index).copied() {
            let text = name.split(" <").next().unwrap_or(name);
            self.palette = Some(if name.contains(" <") {
                format!("{text} ")
            } else {
                text.into()
            });
            self.palette_index = 0;
        }
    }
    fn command(&mut self, input: &str) {
        let args = match model::words(input) {
            Ok(a) => a,
            Err(e) => {
                self.show(e);
                return;
            }
        };
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let result = match a.as_slice() {
            [] => return,
            ["quit"] => {
                self.quit = true;
                return;
            }
            ["help"] => {
                self.show(help());
                return;
            }
            ["output"] => {
                self.show(if self.last_output.is_empty() {
                    "No checkout output yet".into()
                } else {
                    self.last_output.clone()
                });
                return;
            }
            ["refresh"] => {
                self.reload();
                self.status = "History refreshed".into();
                return;
            }
            ["more"] => {
                self.limit += 500;
                self.reload();
                return;
            }
            ["switch", b] => {
                self.switch(b);
                return;
            }
            ["status"] => self.repo.action(&["status", "--short", "--branch"]),
            ["branches"] => self.repo.branches(),
            ["branch", b] if !b.starts_with('-') => self.repo.action(&["branch", "--", b]),
            ["fetch"] => self.repo.action(&["fetch", "--all"]),
            ["pull"] => self.repo.action(&["pull", "--ff-only"]),
            ["push"] => self.repo.action(&["push"]),
            ["stage", p] => self.repo.action(&["add", "--", p]),
            ["stage-all"] => self.repo.action(&["add", "-A"]),
            ["unstage", p] => self.repo.action(&["restore", "--staged", "--", p]),
            ["commit", msg @ ..] if !msg.is_empty() => {
                self.repo.action(&["commit", "-m", &msg.join(" ")])
            }
            ["stash"] => self.repo.action(&["stash", "push", "--include-untracked"]),
            ["stash", "list"] => self.repo.action(&["stash", "list"]),
            ["stash", "pop"] => self.repo.action(&["stash", "pop", "--index"]),
            _ => Err("Unknown command or missing argument. Use :help.".into()),
        };
        self.reload();
        self.show(result.unwrap_or_else(|e| format!("Git command failed:\n{e}")));
    }
    fn details(&self, w: usize) -> Vec<(String, &'static str)> {
        let Some(c) = self.history.commits.get(self.selected) else {
            return vec![("No commits yet".into(), t::DIM)];
        };
        let mut d = vec![
            (c.subject.clone(), t::BOLD),
            (format!("SHA    {}", short(&c.id)), t::CYAN),
            (format!("Author {}", c.author), t::WHITE),
            (format!("Date   {}", c.date), t::WHITE),
        ];
        if !c.refs.is_empty() {
            d.push((c.refs.clone(), t::GREEN));
        }
        if let Some(a) = &self.anchor {
            d.push((format!("BASE {}  →  {}", short(a), short(&c.id)), t::YELLOW));
        } else {
            d.push((
                format!(
                    "Parent: {}",
                    c.parents.first().map(|s| short(s)).unwrap_or("(root)")
                ),
                t::DIM,
            ));
        }
        if !self.body.trim().is_empty() {
            d.push((String::new(), t::DIM));
            d.extend(self.body.trim_end().lines().map(|l| (l.into(), t::WHITE)));
        }
        d.into_iter()
            .flat_map(|(line, color)| {
                t::wrap(&line, w.saturating_sub(2))
                    .into_iter()
                    .map(move |line| (line, color))
            })
            .collect()
    }
    fn layout(&self, w: usize, h: usize) -> Layout {
        let left = if self.diff.is_some() {
            w * 67 / 100
        } else {
            w * 61 / 100
        };
        let left = left.max(1).min(w.saturating_sub(1));
        let right = w.saturating_sub(left + 1);
        let details = self
            .details(right)
            .len()
            .min((h.saturating_sub(8) / 2).max(2));
        Layout {
            left,
            right,
            tree_start: 4 + details,
            tree_height: h.saturating_sub(6 + details),
            graph_height: h.saturating_sub(5),
        }
    }
    fn key(&mut self, k: Key, w: usize, h: usize) {
        if k == Key::CtrlC {
            self.quit = true;
            return;
        }
        // SGR mouse release is parsed as Unknown; it must not break a double-click.
        if !matches!(&k, Key::Mouse { button: 0, .. } | Key::Unknown) {
            self.last_click = None;
        }
        if let Some(ref m) = self.modal {
            match k {
                Key::Escape | Key::Enter | Key::Char('q') => self.modal = None,
                Key::Up => self.modal_top = self.modal_top.saturating_sub(1),
                Key::Down => self.modal_top = move_index(self.modal_top, 1, m.len()),
                Key::PageDown => self.modal_top = move_index(self.modal_top, 10, m.len()),
                Key::PageUp => self.modal_top = self.modal_top.saturating_sub(10),
                _ => {}
            }
            return;
        }
        if self.palette.is_some() {
            match k {
                Key::Escape => self.palette = None,
                Key::Backspace => {
                    self.palette.as_mut().unwrap().pop();
                    self.palette_index = 0;
                }
                Key::Char(c) => {
                    self.palette.as_mut().unwrap().push(c);
                    self.palette_index = 0;
                }
                Key::Up => self.palette_index = self.palette_index.saturating_sub(1),
                Key::Down => {
                    self.palette_index = move_index(self.palette_index, 1, self.candidates().len())
                }
                Key::Right | Key::Tab => self.complete(),
                Key::Enter => {
                    let s = self.palette.take().unwrap();
                    if s.trim().is_empty() {
                        return;
                    }
                    self.command(&s);
                }
                _ => {}
            }
            return;
        }
        if w < 65 || h < 12 {
            if k == Key::Char('q') {
                self.quit = true;
            }
            return;
        }
        let layout = self.layout(w, h);
        match k {
            Key::Char('q') => self.quit = true,
            Key::Char('?') => self.show(help()),
            Key::Char(':') => {
                self.palette = Some(String::new());
                self.palette_index = 0;
            }
            Key::Char('r') => self.reload(),
            Key::Char(' ') if self.focus == Focus::Graph => self.toggle_anchor(),
            Key::Char('c') => {
                self.anchor = None;
                self.load_selection();
                self.focus = Focus::Graph;
            }
            Key::AltEnter | Key::Char('b') if self.focus == Focus::Graph => self.switch_selected(),
            Key::Escape => {
                self.diff = None;
                self.focus = Focus::Graph;
            }
            Key::Right => {
                self.focus = Focus::Files;
            }
            Key::Left => {
                if self.focus == Focus::Files && self.diff.is_some() {
                    self.focus = Focus::Diff;
                } else {
                    self.diff = None;
                    self.focus = Focus::Graph;
                }
            }
            Key::Enter if self.focus == Focus::Files => self.activate_tree(),
            Key::Enter if self.focus == Focus::Graph => self.focus = Focus::Files,
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                let page = (if self.focus == Focus::Files {
                    layout.tree_height
                } else {
                    layout.graph_height
                })
                .max(1) as isize;
                let d = match k {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -page,
                    Key::PageDown => page,
                    Key::Home => -100000000,
                    Key::End => 100000000,
                    _ => 0,
                };
                self.vertical(d);
            }
            Key::Char('h') if self.focus == Focus::Diff => {
                self.diff_x = self.diff_x.saturating_sub(8)
            }
            Key::Char('l') if self.focus == Focus::Diff => self.diff_x += 8,
            Key::Char('[') => self.detail_scroll = self.detail_scroll.saturating_sub(1),
            Key::Char(']') => {
                self.detail_scroll =
                    move_index(self.detail_scroll, 1, self.details(layout.right).len())
            }
            Key::Mouse { button, x, y } => {
                if button & 64 != 0 {
                    self.focus = if x > layout.left {
                        Focus::Files
                    } else if self.diff.is_some() {
                        Focus::Diff
                    } else {
                        Focus::Graph
                    };
                    self.vertical(if button & 1 == 0 { -3 } else { 3 });
                } else if button & 3 == 0 {
                    if !(x < layout.left
                        && y >= 3
                        && y < h.saturating_sub(2)
                        && self.diff.is_none())
                    {
                        self.last_click = None;
                    }
                    if x < layout.left && y >= 3 && y < h.saturating_sub(2) && self.diff.is_none() {
                        if let Some(i) = self
                            .history
                            .rows
                            .get(self.graph_top + y - 3)
                            .and_then(|r| r.commit)
                        {
                            self.focus = Focus::Graph;
                            if button & 16 != 0 {
                                if self.anchor.is_none() {
                                    self.anchor = self.current_id();
                                }
                                self.select(i);
                                self.load_selection();
                                self.status = "Comparing pinned base to selected commit".into();
                            } else {
                                self.select(i);
                                let now = std::time::Instant::now();
                                if self
                                    .last_click
                                    .map(|(j, at)| {
                                        j == i && now.duration_since(at).as_millis() < 350
                                    })
                                    .unwrap_or(false)
                                {
                                    self.last_click = None;
                                    self.switch_selected();
                                } else {
                                    self.last_click = Some((i, now));
                                }
                            }
                        } else {
                            self.last_click = None;
                        }
                    } else if x > layout.left && y >= layout.tree_start && y < h.saturating_sub(2) {
                        let i = self.tree_top + y - layout.tree_start;
                        if self.tree.get(i).is_some() {
                            self.file_cursor = i;
                            self.focus = Focus::Files;
                            self.activate_tree();
                        }
                    } else if self.diff.is_some() && x < layout.left {
                        self.focus = Focus::Diff;
                    }
                }
            }
            _ => {}
        }
    }
    fn vertical(&mut self, d: isize) {
        match self.focus {
            Focus::Graph => self.move_commit(d),
            Focus::Files => self.move_file(d),
            Focus::Diff => {
                self.diff_top = move_index(
                    self.diff_top,
                    d,
                    self.diff.as_ref().map(Vec::len).unwrap_or(0),
                )
            }
        }
    }
    fn draw(&mut self, w: usize, h: usize, graphics: Option<&Graphics>) -> String {
        let mut screen = graphics.map(Graphics::delete).unwrap_or_default();
        if w < 65 || h < 12 {
            screen.push_str(&format!(
                "\x1b[H\x1b[2J{}Resize terminal to at least 65 × 12. q quits.{}",
                t::YELLOW,
                t::RESET
            ));
            return screen;
        }
        let l = self.layout(w, h);
        screen.push_str("\x1b[H\x1b[2J");
        let graph_w = self
            .graph_layout
            .total_lanes
            .min((l.left / 3).max(4))
            .max(3);
        let row = self.selected;
        follow(&mut self.graph_top, row, l.graph_height);
        follow(&mut self.tree_top, self.file_cursor, l.tree_height);
        let graph_rows = l
            .graph_height
            .min(self.history.commits.len().saturating_sub(self.graph_top));
        let image = if self.diff.is_none() && self.palette.is_none() && self.modal.is_none() {
            graphics.and_then(|g| {
                g.image(
                    &self.history,
                    &self.graph_layout,
                    self.graph_top,
                    graph_rows,
                    graph_w,
                    self.selected,
                )
            })
        } else {
            None
        };
        let top = format!(
            " GITGROVE  /  {}  ·  ⎇ {}  ·  {} commits",
            self.repo
                .root
                .file_name()
                .unwrap_or_default()
                .to_string_lossy(),
            self.head,
            self.history.commits.len()
        );
        line(&mut screen, 0, &styled(&top, w, t::BOLD, false));
        let left_title = if self.diff.is_some() {
            format!(" DIFF · {} ", self.diff_path)
        } else if image.is_some() {
            " HISTORY · Kitty graph ".into()
        } else {
            " HISTORY · commit graph ".into()
        };
        let right_title = format!(" COMMIT DETAILS · {} files ", self.files.len());
        let lc = if self.focus != Focus::Files {
            t::CYAN
        } else {
            t::BORDER
        };
        let rc = if self.focus == Focus::Files {
            t::CYAN
        } else {
            t::BORDER
        };
        line(
            &mut screen,
            1,
            &combine_col(
                border_title(&left_title, l.left, lc),
                border_title(&right_title, l.right, rc),
                t::BORDER,
                "┬",
            ),
        );
        let (sha_w, author_w, date_w) = metadata_widths(l.left.saturating_sub(graph_w + 2));
        let text_w = l
            .left
            .saturating_sub(graph_w + 2 + sha_w + author_w + date_w);
        let details = self.details(l.right);
        let detail_count = l.tree_start - 4;
        self.detail_scroll = self
            .detail_scroll
            .min(details.len().saturating_sub(detail_count));
        let header = if self.diff.is_some() {
            let half = l.left.saturating_sub(1) / 2;
            combine(
                styled(" BEFORE", half, t::RED, false),
                styled(" AFTER", l.left - 1 - half, t::GREEN, false),
            )
        } else {
            format!(
                "{}{}{}{}{}",
                styled(" GRAPH", graph_w + 2, t::DIM, false),
                styled("MESSAGE / REFS", text_w, t::DIM, false),
                styled("SHA", sha_w, t::DIM, false),
                styled("AUTHOR", author_w, t::DIM, false),
                styled("DATE", date_w, t::DIM, false)
            )
        };
        let mut count = [0usize; 4];
        for file in &self.files {
            count[match file.status.chars().next() {
                Some('A') => 0,
                Some('D') => 1,
                Some('M') => 2,
                _ => 3,
            }] += 1;
        }
        let summary = format!(
            " {} added · {} deleted · {} modified · {} other",
            count[0], count[1], count[2], count[3]
        );
        line(
            &mut screen,
            2,
            &combine_col(header, styled(&summary, l.right, t::DIM, false), rc, "│"),
        );
        for y in 3..h - 2 {
            let left = if let Some(diff) = &self.diff {
                if let Some(r) = diff.get(self.diff_top + y - 3) {
                    draw_diff(r, l.left, self.diff_x)
                } else {
                    styled("", l.left, t::WHITE, false)
                }
            } else if self.graph_top + y - 3 < self.history.commits.len() {
                let idx = self.graph_top + y - 3;
                let selected = idx == self.selected;
                let node = if let Some(c) = self.history.commits.get(idx) {
                    if c.refs
                        .split(", ")
                        .any(|r| r == "HEAD" || r.starts_with("HEAD -> "))
                    {
                        '◉'
                    } else if c.parents.len() > 1 {
                        '◆'
                    } else {
                        '●'
                    }
                } else {
                    '●'
                };
                let lane = self.graph_layout.positions.get(idx).copied().unwrap_or(0);
                let (prefix, pw) = if image.is_some() {
                    (styled("", graph_w, t::WHITE, false), graph_w)
                } else {
                    crate::graph::render_graph_text(
                        &self.graph_layout,
                        idx,
                        graph_w,
                        selected,
                        lane,
                        node,
                    )
                };
                let pin = self
                    .history
                    .commits
                    .get(idx)
                    .map(|c| self.anchor.as_ref() == Some(&c.id))
                    .unwrap_or(false);
                let prefix = format!(
                    "{}{}{}",
                    if selected && image.is_none() {
                        t::SELECT
                    } else {
                        ""
                    },
                    prefix,
                    styled(
                        &format!(
                            "{}{} ",
                            " ".repeat(graph_w.saturating_sub(pw)),
                            if pin { "◇" } else { " " }
                        ),
                        graph_w.saturating_sub(pw) + 2,
                        t::YELLOW,
                        selected
                    )
                );
                if let Some(c) = self.history.commits.get(idx) {
                    format!(
                        "{}{}{}{}{}",
                        prefix,
                        commit_text(c, text_w, selected, lane),
                        styled(short(&c.id), sha_w, t::DIM, selected),
                        styled(&c.author, author_w, t::DIM, selected),
                        styled(&c.date, date_w, t::DIM, selected)
                    )
                } else {
                    styled("", l.left, t::WHITE, false)
                }
            } else {
                styled("", l.left, t::WHITE, false)
            };
            let right = if y < 3 + detail_count {
                if let Some((s, color)) = details.get(self.detail_scroll + y - 3) {
                    styled(&format!(" {s}"), l.right, color, false)
                } else {
                    styled("", l.right, t::WHITE, false)
                }
            } else if y == 3 + detail_count {
                border_title(" CHANGED FILES ", l.right, rc)
            } else if let Some(r) = self.tree.get(self.tree_top + y - l.tree_start) {
                let sel = self.file_cursor == self.tree_top + y - l.tree_start;
                let color = match r.file.and_then(|i| self.files[i].status.chars().next()) {
                    None => t::CYAN,
                    Some('A') => t::GREEN,
                    Some('D') => t::RED,
                    Some('M') => t::YELLOW,
                    _ => t::PURPLE,
                };
                let label = if let Some(i) = r.file {
                    let f = &self.files[i];
                    let name = f.path.rsplit('/').next().unwrap_or(&f.path);
                    format!(
                        "{}{}  {name}",
                        "  ".repeat(r.depth),
                        f.status.chars().next().unwrap_or('?')
                    )
                } else {
                    format!("{}{}", "  ".repeat(r.depth), r.label)
                };
                styled(&format!(" {}", label), l.right, color, sel)
            } else {
                styled("", l.right, t::WHITE, false)
            };
            line(
                &mut screen,
                y,
                &combine_col(
                    left,
                    right,
                    if self.focus == Focus::Files { rc } else { lc },
                    "│",
                ),
            );
        }
        line(
            &mut screen,
            h - 2,
            &combine_col(
                styled(&"─".repeat(l.left), l.left, lc, false),
                styled(&"─".repeat(l.right), l.right, rc, false),
                t::BORDER,
                "┴",
            ),
        );
        let footer = if self.diff.is_some() {
            " ↑↓ Scroll   h/l Horizontal   → Files   Esc History   : Commands "
        } else {
            " ↑↓ Navigate   ←→ Focus   Space Compare   Alt+Enter Switch   : Commands   ? Help "
        };
        let status_width = (w / 3).min(t::columns(&self.status) + 3);
        let keys_width = w.saturating_sub(status_width);
        line(
            &mut screen,
            h - 1,
            &format!(
                "{}{}",
                styled(footer, keys_width, t::DIM, false),
                styled(&format!(" {}", self.status), status_width, t::CYAN, false)
            ),
        );
        if let Some(p) = &self.palette {
            let candidates = self.candidates();
            let count = candidates.len().min(h - 4).min(10);
            let start = h - 2 - count;
            let offset = self.palette_index.saturating_sub(count.saturating_sub(1));
            for i in 0..count {
                if let Some((name, desc)) = candidates.get(offset + i) {
                    line(
                        &mut screen,
                        start + i,
                        &styled(
                            &format!("  {name:<24} {desc}"),
                            w,
                            t::WHITE,
                            offset + i == self.palette_index,
                        ),
                    );
                }
            }
            line(
                &mut screen,
                h - 2,
                &styled(
                    " Enter runs typed command · Tab/→ completes suggestion · Esc closes",
                    w,
                    t::DIM,
                    false,
                ),
            );
            line(
                &mut screen,
                h - 1,
                &styled(&format!(" :{p}▏"), w, t::CYAN, true),
            );
        }
        if let Some(m) = &self.modal {
            overlay(
                &mut screen,
                w,
                h,
                " GIT OUTPUT · Esc closes · ↑↓ scroll",
                m.iter().skip(self.modal_top).map(|s| (s.as_str(), false)),
            );
        }
        if let Some(image) = image {
            screen.push_str(&image);
        }
        screen
    }
    pub fn run(&mut self) -> Result<()> {
        self.run_with_mode(Mode::Auto)
    }
    pub fn run_with_mode(&mut self, mode: Mode) -> Result<()> {
        let _terminal = t::Terminal::enter()?;
        let mut stdin = io::stdin().lock();
        let mut stdout = io::stdout().lock();
        let mut queued = Vec::new();
        show_splash(&mut stdin, &mut stdout)?;
        let mut graphics = Graphics::detect(mode, &mut stdin, &mut stdout, &mut queued);
        let mut pending = io::Cursor::new(queued);
        if mode == Mode::Kitty && graphics.is_none() {
            self.status = "Kitty graphics unavailable; using Unicode".into();
        }
        let mut size = t::Terminal::size();
        let mut redraw = true;
        let mut last_check = std::time::Instant::now();
        while !self.quit {
            if redraw {
                let frame = format!(
                    "\x1b[?2026h{}\x1b[?2026l",
                    self.draw(size.0, size.1, graphics.as_ref())
                );
                stdout
                    .write_all(frame.as_bytes())
                    .and_then(|_| stdout.flush())
                    .map_err(|e| e.to_string())?;
                redraw = false;
            }
            let key =
                t::read_key(&mut (&mut pending).chain(&mut stdin)).map_err(|e| e.to_string())?;
            let mut reprobe = false;
            if let Some(k) = key {
                reprobe = k == Key::Char('r') && self.palette.is_none() && self.modal.is_none();
                self.key(k, size.0, size.1);
                redraw = true;
            }
            if last_check.elapsed().as_millis() > 350 {
                let next = t::Terminal::size();
                if next != size {
                    size = next;
                    redraw = true;
                    reprobe |= graphics.is_some();
                }
                last_check = std::time::Instant::now();
            }
            if reprobe && mode != Mode::Unicode && !self.quit {
                // Drop the old placement before querying a changed font/theme.
                drop(graphics.take());
                let mut queued = pending.get_ref()[pending.position() as usize..].to_vec();
                graphics = Graphics::detect(mode, &mut stdin, &mut stdout, &mut queued);
                pending = io::Cursor::new(queued);
                redraw = true;
                if mode == Mode::Kitty && graphics.is_none() {
                    self.status = "Kitty graphics unavailable; using Unicode".into();
                }
            }
        }
        Ok(())
    }
}
const SPLASH: &str = include_str!("../ascii.md");

fn show_splash(_stdin: &mut impl Read, stdout: &mut impl Write) -> Result<()> {
    let (cols, rows) = t::Terminal::size();
    let art: Vec<&str> = SPLASH.lines().collect();
    let art_w = art.iter().map(|l| l.len()).max().unwrap_or(0);
    let art_h = art.len();
    let version = env!("CARGO_PKG_VERSION");

    // Only show splash if terminal is big enough
    if cols < 40 || rows < 10 {
        return Ok(());
    }

    let mut frame = String::new();
    frame.push_str("\x1b[?2026h\x1b[2J"); // begin sync, clear screen

    // Center the art vertically
    let top = rows.saturating_sub(art_h + 2) / 2;

    for (i, line) in art.iter().enumerate() {
        let y = top + i;
        if y >= rows - 2 {
            break;
        }
        let x = cols.saturating_sub(art_w) / 2;
        frame.push_str(&format!("\x1b[{};{}H", y + 1, x + 1));
        frame.push_str(&format!("{}", t::DIM));
        frame.push_str(&format!("{}", t::fit(line, cols.saturating_sub(x), 0)));
        frame.push_str(&format!("{}", t::RESET));
    }

    // Version line below the art
    let version_y = top + art_h;
    if version_y < rows {
        let x = cols.saturating_sub(art_w) / 2;
        frame.push_str(&format!("\x1b[{};{}H", version_y + 1, x + 1));
        frame.push_str(&format!("{}gitgrove v{}{}", t::BOLD, version, t::RESET));
    }

    frame.push_str("\x1b[?2026l"); // end sync
    stdout
        .write_all(frame.as_bytes())
        .map_err(|e| e.to_string())?;
    stdout.flush().map_err(|e| e.to_string())?;

    // Show for 2 seconds, then clear and proceed.
    std::thread::sleep(std::time::Duration::from_millis(2000));
    stdout
        .write_all(b"\x1b[2J\x1b[H")
        .map_err(|e| e.to_string())?;
    stdout.flush().map_err(|e| e.to_string())?;
    Ok(())
}

struct Layout {
    left: usize,
    right: usize,
    tree_start: usize,
    tree_height: usize,
    graph_height: usize,
}
fn move_index(current: usize, delta: isize, len: usize) -> usize {
    current
        .saturating_add_signed(delta)
        .min(len.saturating_sub(1))
}
fn follow(top: &mut usize, i: usize, height: usize) {
    if i < *top {
        *top = i;
    } else if height > 0 && i >= *top + height {
        *top = i + 1 - height;
    }
}
fn short(s: &str) -> &str {
    &s[..s.len().min(8)]
}
fn styled(s: &str, w: usize, color: &str, sel: bool) -> String {
    if w == 0 {
        return String::new();
    }
    format!(
        "{}{}{}{}",
        if sel { t::SELECT } else { "" },
        if sel { t::WHITE } else { color },
        t::fit(s, w, 0),
        t::RESET
    )
}
fn combine_col(left: String, right: String, color: &str, separator: &str) -> String {
    format!("{left}{color}{separator}{}{right}", t::RESET)
}
fn border_title(title: &str, w: usize, color: &str) -> String {
    let text = t::fit(title, t::columns(title).min(w), 0);
    let rest = w.saturating_sub(t::columns(&text));
    format!("{color}{}{text}{}{}", t::BOLD, "─".repeat(rest), t::RESET)
}
fn metadata_widths(w: usize) -> (usize, usize, usize) {
    if w >= 70 {
        (10, 13, 11)
    } else if w >= 56 {
        (10, 0, 11)
    } else if w >= 38 {
        (10, 0, 0)
    } else {
        (0, 0, 0)
    }
}
fn commit_text(c: &crate::git::Commit, w: usize, sel: bool, lane: usize) -> String {
    // Fixed message start; keep a separate reference area on wider terminals.
    let refs_w = if w >= 30 { (w / 3).max(10).min(28) } else { 0 };
    let mut out = styled(&c.subject, w.saturating_sub(refs_w), t::WHITE, sel);
    let mut left = refs_w;
    for r in c.refs.split(", ").filter(|r| !r.is_empty()) {
        if left < 5 {
            break;
        }
        let label = t::clean(&format!(" {r} "));
        let n = t::columns(&label);
        let color = if r.starts_with("HEAD") {
            t::CYAN
        } else if r.starts_with("tag: ") {
            t::YELLOW
        } else {
            t::LANES[lane % t::LANES.len()]
        };
        let shown = if n > left {
            format!("{}… ", t::fit(&label, left - 2, 0))
        } else {
            label
        };
        let n = t::columns(&shown);
        out.push_str(&format!("{color}{}{}{}", t::SELECT, shown, t::RESET));
        left = left.saturating_sub(n);
        if left > 0 {
            out.push_str(&styled(" ", 1, t::WHITE, sel));
            left -= 1;
        }
    }
    out.push_str(&styled("", left, t::WHITE, sel));
    out
}

fn combine(left: String, right: String) -> String {
    format!("{left}{}│{}{right}", t::DIM, t::RESET)
}
fn line(screen: &mut String, y: usize, s: &str) {
    screen.push_str(&format!("\x1b[{};1H{s}{}", y + 1, t::RESET));
}
fn draw_diff(r: &DiffRow, w: usize, skip: usize) -> String {
    let a = w.saturating_sub(1) / 2;
    let b = w.saturating_sub(a + 1);
    let side = |n: Option<usize>, s: &str, width: usize, color: &str, marker: char| {
        let number = n
            .map(|n| format!("{n:>5}"))
            .unwrap_or_else(|| "     ".into());
        let gutter = format!(
            "{}{}",
            t::fit(&number, 5, 0),
            if n.is_some() { marker } else { ' ' }
        );
        format!(
            "{}{}{}{}",
            styled(&gutter, 7, t::DIM, false),
            color,
            t::fit(s, width.saturating_sub(7), skip),
            t::RESET
        )
    };
    let (old, new, om, nm) = match r.kind {
        Kind::Changed => (t::RED, t::GREEN, '−', '+'),
        Kind::Meta => (t::CYAN, t::CYAN, ' ', ' '),
        Kind::Context => (t::WHITE, t::WHITE, ' ', ' '),
    };
    if w < 17 {
        return styled("", w, t::DIM, false);
    }
    combine(
        side(r.old_no, &r.old, a, old, om),
        side(r.new_no, &r.new, b, new, nm),
    )
}
fn overlay<'a>(
    screen: &mut String,
    w: usize,
    h: usize,
    title: &str,
    rows: impl Iterator<Item = (&'a str, bool)>,
) {
    let width = w.saturating_sub(8);
    line(screen, 2, &styled(title, width, t::CYAN, true));
    for (i, (s, sel)) in rows.take(h.saturating_sub(5)).enumerate() {
        line(screen, 3 + i, &styled(s, width, t::WHITE, sel));
    }
}
fn help() -> String {
    let mut s=String::from("GITGROVE · keyboard & mouse\n\n↑/↓  Navigate commits or files / scroll diff\n←/→  Focus panes\nEnter  Open selected file diff / toggle folder\nSpace  Pin or unpin base commit\nCtrl+click  Compare previously selected commit to clicked commit\nc  Clear comparison\nAlt+Enter / b  Switch local branch at selected commit (auto-stash)\nDouble-click commit row  Switch local branch directly (no popup)\n:output  Show last checkout output\nEsc  Close diff or overlay\nh/l  Scroll diff horizontally\n[/]  Scroll commit details\nr  Refresh   q  Quit   :  Command palette\n\nCOMMANDS\n");
    for (name, desc) in COMMANDS {
        s.push_str(&format!(":{name:<24} {desc}\n"));
    }
    s
}

#[cfg(test)]
mod visual_tests {
    use super::*;
    use crate::git::Commit;

    // Strip only the SGR escapes produced by our rendering primitives.
    fn plain(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                assert_eq!(chars.next(), Some('['));
                for c in chars.by_ref() {
                    if c == 'm' {
                        break;
                    }
                    assert!(c.is_ascii_digit() || c == ';');
                }
            } else {
                out.push(c);
            }
        }
        out
    }
    #[test]
    fn reference_and_metadata_columns_fit() {
        let c = Commit {
            id: "a".repeat(40),
            parents: vec![],
            refs: "HEAD -> feature/a-very-long-branch, tag: v1.0".into(),
            author: "Example".into(),
            date: "2026-01-01".into(),
            subject: "Improve validation".into(),
        };
        for w in 0..100 {
            let rendered = commit_text(&c, w, true, 2);
            let text = plain(&rendered);
            assert_eq!(t::columns(&text), w);
            if w >= 30 {
                assert!(text.starts_with("Improve validation"));
            }
        }
    }
    #[test]
    fn nodes_use_layout_lane_colors() {
        let commits = vec![
            crate::git::Commit {
                id: "0".repeat(40),
                parents: vec!["1".repeat(40)],
                refs: "HEAD -> main".into(),
                author: "A".into(),
                date: "2026-01-01".into(),
                subject: "Merge".into(),
            },
            crate::git::Commit {
                id: "1".repeat(40),
                parents: vec!["2".repeat(40)],
                refs: String::new(),
                author: "A".into(),
                date: "2026-01-01".into(),
                subject: "Main".into(),
            },
            crate::git::Commit {
                id: "2".repeat(40),
                parents: vec![],
                refs: String::new(),
                author: "A".into(),
                date: "2026-01-01".into(),
                subject: "Root".into(),
            },
        ];
        let layout = crate::graph::build_graph_layout(&commits);
        let rendered = commit_text(&commits[0], 40, true, layout.positions[0]);
        let text = plain(&rendered);
        assert_eq!(t::columns(&text), 40);
        assert_eq!(layout.positions[0], 0);
    }
}
