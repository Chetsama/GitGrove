use std::io::{self, Read, Write};
use std::process::Command;

pub const RESET: &str = "\x1b[0m";
// ANSI 0–15 colours are supplied by the active terminal theme (including Kitty).
// Default foreground/background and reverse video avoid forcing a dark theme.
pub const DIM: &str = "\x1b[2m";
pub const CYAN: &str = "\x1b[36m";
pub const GREEN: &str = "\x1b[32m";
pub const RED: &str = "\x1b[31m";
pub const YELLOW: &str = "\x1b[33m";
pub const WHITE: &str = "\x1b[39m";
pub const SELECT: &str = "\x1b[7m";
pub const BORDER: &str = "\x1b[2m";
pub const ACCENT: &str = CYAN;
pub const BOLD: &str = "\x1b[1m";
pub const BLUE: &str = "\x1b[34m";
pub const PURPLE: &str = "\x1b[35m";

pub struct Terminal {
    saved: String,
}
impl Terminal {
    pub fn enter() -> Result<Self, String> {
        let saved = Command::new("stty")
            .arg("-g")
            .stdin(std::process::Stdio::inherit())
            .output()
            .map_err(|e| e.to_string())?;
        if !saved.status.success() {
            return Err("gitgrove needs an interactive terminal".into());
        }
        let saved = String::from_utf8_lossy(&saved.stdout).trim().to_string();
        let status = Command::new("stty")
            .args(["raw", "-echo", "min", "0", "time", "1"])
            .status()
            .map_err(|e| e.to_string())?;
        if !status.success() {
            return Err("Unable to configure terminal".into());
        }
        let terminal = Self { saved };
        print!("\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h");
        io::stdout().flush().map_err(|e| e.to_string())?;
        Ok(terminal)
    }
    pub fn size() -> (usize, usize) {
        let out = Command::new("stty")
            .arg("size")
            .stdin(std::process::Stdio::inherit())
            .output();
        if let Ok(out) = out {
            let s = String::from_utf8_lossy(&out.stdout);
            let mut it = s.split_whitespace();
            if let (Some(h), Some(w)) = (
                it.next().and_then(|s| s.parse::<usize>().ok()),
                it.next().and_then(|s| s.parse::<usize>().ok()),
            ) {
                if w > 0 && h > 0 {
                    return (w, h);
                }
            }
        }
        (100, 30)
    }
}
impl Drop for Terminal {
    fn drop(&mut self) {
        print!("\x1b[?1000l\x1b[?1006l\x1b[?25h\x1b[?1049l{RESET}");
        let _ = io::stdout().flush();
        let _ = Command::new("stty").arg(&self.saved).status();
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    AltEnter,
    Escape,
    Tab,
    Backspace,
    CtrlC,
    Char(char),
    Mouse { button: u16, x: usize, y: usize },
    Unknown,
}
fn byte<R: Read>(r: &mut R) -> io::Result<Option<u8>> {
    let mut b = [0];
    match r.read(&mut b)? {
        0 => Ok(None),
        _ => Ok(Some(b[0])),
    }
}
pub fn read_key<R: Read>(r: &mut R) -> io::Result<Option<Key>> {
    let Some(b) = byte(r)? else { return Ok(None) };
    let k = match b {
        3 => Key::CtrlC,
        9 => Key::Tab,
        13 | 10 => Key::Enter,
        8 | 127 => Key::Backspace,
        27 => match byte(r)? {
            None => Key::Escape,
            Some(13 | 10) => Key::AltEnter,
            Some(b'[') | Some(b'O') => {
                let mut seq = String::new();
                while seq.len() < 64 {
                    let Some(c) = byte(r)? else { break };
                    seq.push(c as char);
                    if (0x40..=0x7e).contains(&c) {
                        break;
                    }
                }
                match seq.as_str() {
                    "A" => Key::Up,
                    "B" => Key::Down,
                    "C" => Key::Right,
                    "D" => Key::Left,
                    "5~" => Key::PageUp,
                    "6~" => Key::PageDown,
                    "H" | "1~" => Key::Home,
                    "F" | "4~" => Key::End,
                    "13;3u" | "27;3;13~" => Key::AltEnter,
                    s if s.starts_with('<') && s.ends_with('M') => {
                        let fields: Vec<_> = s[1..s.len() - 1].split(';').collect();
                        if let [b, x, y] = fields.as_slice() {
                            match (b.parse(), x.parse::<usize>(), y.parse::<usize>()) {
                                (Ok(button), Ok(x), Ok(y)) if x > 0 && y > 0 => Key::Mouse {
                                    button,
                                    x: x - 1,
                                    y: y - 1,
                                },
                                _ => Key::Unknown,
                            }
                        } else {
                            Key::Unknown
                        }
                    }
                    _ => Key::Unknown,
                }
            }
            _ => Key::Unknown,
        },
        32..=126 => Key::Char(b as char),
        0xc2..=0xf4 => {
            let len = if b < 0xe0 {
                2
            } else if b < 0xf0 {
                3
            } else {
                4
            };
            let mut buf = vec![b];
            for _ in 1..len {
                if let Some(c) = byte(r)? {
                    buf.push(c);
                }
            }
            std::str::from_utf8(&buf)
                .ok()
                .and_then(|s| s.chars().next())
                .map(Key::Char)
                .unwrap_or(Key::Unknown)
        }
        _ => Key::Unknown,
    };
    Ok(Some(k))
}

// Terminal-safe display of repository-controlled text. Approximate Unicode width for CJK/emoji.
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\t' {
                ' '
            } else if c.is_control() {
                '�'
            } else {
                c
            }
        })
        .collect()
}
pub fn width(c: char) -> usize {
    let u = c as u32;
    if matches!(u, 0x300..=0x36f | 0xfe00..=0xfe0f | 0x200d) {
        0
    } else if matches!(u, 0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe10..=0xfe6f | 0xff00..=0xff60 | 0x1f300..=0x1faff | 0x20000..=0x3fffd)
    {
        2
    } else {
        1
    }
}
pub fn fit(s: &str, w: usize, skip: usize) -> String {
    let mut out = String::new();
    let mut pos = 0;
    let mut used = 0;
    for c in clean(s).chars() {
        let n = width(c);
        if pos < skip {
            pos += n;
            continue;
        }
        if used + n > w {
            break;
        }
        out.push(c);
        used += n;
        pos += n;
    }
    out.push_str(&" ".repeat(w.saturating_sub(used)));
    out
}
// Parse Git's graph characters and map its standard lane colours to a brighter
// terminal palette. No repository-controlled ANSI sequences reach the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraphCell {
    pub glyph: char,
    pub color: Option<usize>,
}
pub const LANES: [&str; 6] = [RED, GREEN, YELLOW, BLUE, PURPLE, ACCENT];
pub fn graph_cells(s: &str) -> Vec<GraphCell> {
    let mut cells = Vec::new();
    let mut color = None;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            let mut seq = String::new();
            while let Some(x) = chars.next() {
                if ('\x40'..='\x7e').contains(&x) {
                    if x == 'm' {
                        if seq.is_empty() {
                            color = None;
                        }
                        for code in seq.split(';').filter_map(|n| n.parse::<usize>().ok()) {
                            match code {
                                0 | 39 => color = None,
                                31..=36 => color = Some(code - 31),
                                91..=96 => color = Some(code - 91),
                                _ => {}
                            }
                        }
                    }
                    break;
                }
                if seq.len() < 64 {
                    seq.push(x);
                }
            }
            continue;
        }
        if matches!(c, '*' | '|' | '/' | '\\' | '_' | '.' | '-' | ' ' | '~') {
            cells.push(GraphCell { glyph: c, color });
        }
    }
    cells
}
pub fn graph_fit(s: &str, w: usize, selected: bool) -> (String, usize) {
    let cells = graph_cells(s);
    render_graph(&cells, w, selected, None, '●')
}
pub fn render_graph(
    cells: &[GraphCell],
    w: usize,
    selected: bool,
    node_color: Option<usize>,
    node: char,
) -> (String, usize) {
    let mut out = String::new();
    let mut used = 0;
    let visible = if cells.len() > w {
        w.saturating_sub(1)
    } else {
        w
    };
    for cell in cells.iter().take(visible) {
        let glyph = match cell.glyph {
            '*' => node,
            '|' => '┃',
            '/' => '╱',
            '\\' => '╲',
            '_' | '-' => '━',
            '.' => '╮',
            '~' => '┊',
            c => c,
        };
        let lane = if cell.glyph == '*' {
            node_color.or(cell.color).unwrap_or(5)
        } else {
            cell.color.unwrap_or(5)
        };
        out.push_str(if cell.glyph == ' ' {
            WHITE
        } else {
            LANES[lane % LANES.len()]
        });
        if cell.glyph == '*' {
            out.push_str(BOLD);
        }
        out.push(glyph);
        used += 1;
        if cell.glyph == '*' {
            out.push_str("\x1b[22m");
        }
    }
    if cells.len() > w && w > 0 {
        // Mark clipped lanes without changing the graph column width.
        out.push_str(DIM);
        out.push('›');
        used += 1;
    }
    out.push_str(RESET);
    if selected {
        out.push_str(SELECT);
    }
    (out, used)
}
pub fn columns(s: &str) -> usize {
    clean(s).chars().map(width).sum()
}
pub fn wrap(s: &str, w: usize) -> Vec<String> {
    if w == 0 {
        return vec![String::new()];
    }
    let mut result = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for c in clean(s).chars() {
        let n = width(c);
        if n > w {
            continue;
        }
        if used + n > w {
            result.push(std::mem::take(&mut line));
            used = 0;
        }
        line.push(c);
        used += n;
    }
    result.push(line);
    result
}
