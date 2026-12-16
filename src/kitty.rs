//! Theme-aware pixel graph, using only the standard library and Kitty's
//! documented direct indexed/RGBA transfer protocol. No image/font dependencies.
use crate::{
    git::History,
    graph::{EdgeType, GraphLayout},
};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

type Rgb = [u8; 3];
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Kitty,
    Unicode,
}
impl Mode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Self::Auto),
            "kitty" => Some(Self::Kitty),
            "unicode" => Some(Self::Unicode),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Theme {
    lanes: [Rgb; 6],
    foreground: Rgb,
    cell_w: usize,
    cell_h: usize,
    indexed: bool,
}
#[derive(Clone, Copy)]
struct Paint {
    rgb: Rgb,
    index: u8,
}
impl Theme {
    fn lane(&self, i: usize) -> Paint {
        Paint {
            rgb: self.lanes[i % 6],
            index: (i % 6 + 1) as u8,
        }
    }
    fn foreground(&self) -> Paint {
        Paint {
            rgb: self.foreground,
            index: 249,
        }
    }
}

pub struct Graphics {
    theme: Theme,
    id: u32,
}
impl Graphics {
    /// Ask the terminal itself, not the TERM variable: WSL, SSH and other
    /// Kitty-compatible terminals can forward the protocol. If it cannot
    /// supply both graphics and the theme, stay with ANSI text.
    pub fn detect<R: Read, W: Write>(
        mode: Mode,
        input: &mut R,
        output: &mut W,
        pending: &mut Vec<u8>,
    ) -> Option<Self> {
        if mode == Mode::Unicode || matches!(std::env::var("TERM").as_deref(), Ok("dumb")) {
            return None;
        }
        let id = 0x4000_0000 | (std::process::id() & 0x3fff_ffff);
        let mut query = format!("\x1b_Gi={id},a=q,t=d,f=24,s=1,v=1;AAAA\x1b\\");
        // Indexed images (Kitty 0.50+) recolour live when the theme changes.
        query.push_str(&format!(
            "\x1b_Gi={},a=q,t=d,f=8,s=1,v=1;AQ==\x1b\\",
            id + 1
        ));
        for n in 1..=6 {
            query.push_str(&format!("\x1b]4;{n};?\x1b\\"));
        }
        query.push_str("\x1b]10;?\x1b\\\x1b[16t\x1b[c");
        output.write_all(query.as_bytes()).ok()?;
        output.flush().ok()?;
        let mut bytes = Vec::new();
        let start = Instant::now();
        // stdin is in VMIN=0/VTIME=1 mode. A short idle read ends the
        // probe; the time/length bounds also guard against noisy replies.
        let mut buf = [0u8; 512];
        while start.elapsed() < Duration::from_millis(450) && bytes.len() < 16384 {
            match input.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => bytes.extend_from_slice(&buf[..n]),
            }
            if parse_replies(&bytes, id).0.is_some() && bytes.ends_with(b"c") {
                break;
            }
        }
        let (theme, rest) = parse_replies(&bytes, id);
        pending.extend(rest);
        theme.map(|theme| Self { theme, id })
    }
    pub fn delete(&self) -> String {
        format!("\x1b_Ga=d,d=I,i={},q=2\x1b\\", self.id)
    }
    pub fn image(
        &self,
        history: &History,
        layout: &GraphLayout,
        top: usize,
        rows: usize,
        cols: usize,
        selected: usize,
    ) -> Option<String> {
        let (w, h, pixels) = raster(&self.theme, history, layout, top, rows, cols, selected)?;
        // Direct indexed/RGBA transmission: base64 chunks of at most 4096 bytes.
        // Place at the start of the history viewport; keep the cursor still.
        let encoded = base64(&pixels);
        let format = if self.theme.indexed { 16 } else { 32 };
        let mut out = String::from("\x1b[4;1H");
        let total = (encoded.len() + 4095) / 4096;
        for (i, chunk) in encoded.as_bytes().chunks(4096).enumerate() {
            let more = if i + 1 < total { 1 } else { 0 };
            if i == 0 {
                out.push_str(&format!(
                    "\x1b_Ga=T,t=d,f={format},s={w},v={h},i={},c={cols},r={rows},C=1,q=2,m={more};",
                    self.id
                ));
            } else {
                out.push_str(&format!("\x1b_Gm={more},q=2;"));
            }
            out.push_str(std::str::from_utf8(chunk).ok()?);
            out.push_str("\x1b\\");
        }
        Some(out)
    }
}
impl Drop for Graphics {
    fn drop(&mut self) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(self.delete().as_bytes());
        let _ = out.flush();
    }
}

fn rgb(s: &str) -> Option<Rgb> {
    let mut it = s.strip_prefix("rgb:")?.split('/');
    let part = |p: &str| -> Option<u8> {
        if p.is_empty() || p.len() > 4 {
            return None;
        }
        let n = u32::from_str_radix(p, 16).ok()?;
        let max = (1u32 << (4 * p.len())) - 1;
        Some(((n * 255 + max / 2) / max) as u8)
    };
    let result = [part(it.next()?)?, part(it.next()?)?, part(it.next()?)?];
    if it.next().is_some() {
        None
    } else {
        Some(result)
    }
}

/// Extract only responses to our queries. Preserve ordinary keyboard input
/// (including arrows) received during the probe for the main input loop.
fn parse_replies(bytes: &[u8], id: u32) -> (Option<Theme>, Vec<u8>) {
    let mut lanes = [None; 6];
    let mut fg = None;
    let mut size = None;
    let mut supported = false;
    let mut indexed = false;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        let tail = &bytes[i..];
        if tail.starts_with(b"\x1b]") || tail.starts_with(b"\x1b_G") {
            let osc = tail[1] == b']';
            let offset = if osc { 2 } else { 3 };
            let mut end = offset;
            while end < tail.len()
                && !(tail[end] == 7 && osc)
                && !tail[end..].starts_with(b"\x1b\\")
            {
                end += 1;
            }
            if end == tail.len() {
                break;
            } // incomplete terminal response
            let payload = String::from_utf8_lossy(&tail[offset..end]);
            i += end + if tail[end] == 7 { 1 } else { 2 };
            if osc {
                if let Some(s) = payload.strip_prefix("4;") {
                    if let Some((n, value)) = s.split_once(';') {
                        if let Ok(n) = n.parse::<usize>() {
                            if (1..=6).contains(&n) {
                                lanes[n - 1] = rgb(value);
                            }
                        }
                    }
                } else if let Some(s) = payload.strip_prefix("10;") {
                    fg = rgb(s);
                }
            } else if let Some((keys, message)) = payload.split_once(';') {
                if message == "OK" {
                    let reply_id = keys
                        .split(',')
                        .find_map(|k| k.strip_prefix("i=").and_then(|n| n.parse::<u32>().ok()));
                    supported |= reply_id == Some(id);
                    indexed |= reply_id == Some(id + 1);
                }
            }
        } else if tail.starts_with(b"\x1b[") {
            let Some(end) = tail
                .iter()
                .enumerate()
                .skip(2)
                .find_map(|(j, b)| (0x40..=0x7e).contains(b).then_some(j))
            else {
                break;
            };
            i += end + 1;
            let payload = String::from_utf8_lossy(&tail[2..end]);
            if tail[end] == b't' {
                let fields: Vec<_> = payload.split(';').collect();
                if let ["6", h, w] = fields.as_slice() {
                    if let (Ok(h), Ok(w)) = (h.parse::<usize>(), w.parse::<usize>()) {
                        if (4..=128).contains(&w) && (6..=256).contains(&h) {
                            size = Some((w, h));
                        }
                    }
                }
            } else if !(tail[end] == b'c' && (payload.starts_with('?') || payload.starts_with('>')))
            {
                rest.extend_from_slice(&bytes[start..i]);
            }
        } else {
            rest.push(bytes[i]);
            i += 1;
        }
    }
    let theme = if supported {
        (|| {
            let (cell_w, cell_h) = size?;
            let lanes = if indexed {
                lanes.map(|c| c.unwrap_or([0; 3]))
            } else {
                [
                    lanes[0]?, lanes[1]?, lanes[2]?, lanes[3]?, lanes[4]?, lanes[5]?,
                ]
            };
            Some(Theme {
                lanes,
                foreground: if indexed { fg.unwrap_or([0; 3]) } else { fg? },
                cell_w,
                cell_h,
                indexed,
            })
        })()
    } else {
        None
    };
    (theme, rest)
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for b in bytes.chunks(3) {
        let n = (u32::from(b[0]) << 16)
            | (u32::from(*b.get(1).unwrap_or(&0)) << 8)
            | u32::from(*b.get(2).unwrap_or(&0));
        out.push(ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if b.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if b.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

struct Canvas {
    w: usize,
    h: usize,
    data: Vec<u8>,
    indices: Vec<u8>,
}
impl Canvas {
    fn new(w: usize, h: usize) -> Self {
        Self {
            w,
            h,
            data: vec![0; w * h * 4],
            indices: vec![249; w * h],
        }
    }
    fn blend(&mut self, x: usize, y: usize, color: Paint, coverage: f32) {
        let a = coverage.clamp(0., 1.);
        if a == 0. {
            return;
        }
        let p = (y * self.w + x) * 4;
        let old = self.data[p + 3] as f32 / 255.;
        let result = a + old * (1. - a);
        if a >= old * (1. - a) {
            self.indices[y * self.w + x] = color.index;
        }
        for (i, c) in color.rgb.iter().enumerate() {
            self.data[p + i] =
                ((*c as f32 * a + self.data[p + i] as f32 * old * (1. - a)) / result).round() as u8;
        }
        self.data[p + 3] = (result * 255.).round() as u8;
    }
    fn clear_disc(&mut self, x: f32, y: f32, r: f32) {
        for yy in (y - r - 1.).floor().max(0.) as usize..((y + r + 1.).ceil() as usize).min(self.h)
        {
            for xx in
                (x - r - 1.).floor().max(0.) as usize..((x + r + 1.).ceil() as usize).min(self.w)
            {
                let d = (xx as f32 + 0.5 - x).hypot(yy as f32 + 0.5 - y);
                let p = (yy * self.w + xx) * 4 + 3;
                self.data[p] =
                    (self.data[p] as f32 * (1. - (r + 0.5 - d).clamp(0., 1.))).round() as u8;
            }
        }
    }
    fn disc(&mut self, x: f32, y: f32, r: f32, color: Paint, inner: f32) {
        for yy in (y - r - 1.).floor().max(0.) as usize..((y + r + 1.).ceil() as usize).min(self.h)
        {
            for xx in
                (x - r - 1.).floor().max(0.) as usize..((x + r + 1.).ceil() as usize).min(self.w)
            {
                let d = (xx as f32 + 0.5 - x).hypot(yy as f32 + 0.5 - y);
                let outside = (r + 0.5 - d).clamp(0., 1.);
                let inside = if inner > 0. {
                    (d - inner + 0.5).clamp(0., 1.)
                } else {
                    1.
                };
                self.blend(xx, yy, color, outside * inside);
            }
        }
    }
    fn path(&mut self, points: &[(f32, f32)], radius: f32, color: Paint) {
        let min_x = points.iter().map(|p| p.0).fold(f32::INFINITY, f32::min);
        let max_x = points.iter().map(|p| p.0).fold(f32::NEG_INFINITY, f32::max);
        let min_y = points.iter().map(|p| p.1).fold(f32::INFINITY, f32::min);
        let max_y = points.iter().map(|p| p.1).fold(f32::NEG_INFINITY, f32::max);
        for y in (min_y - radius - 1.).floor().max(0.) as usize
            ..((max_y + radius + 1.).ceil() as usize).min(self.h)
        {
            for x in (min_x - radius - 1.).floor().max(0.) as usize
                ..((max_x + radius + 1.).ceil() as usize).min(self.w)
            {
                let p = (x as f32 + 0.5, y as f32 + 0.5);
                let d = points
                    .windows(2)
                    .map(|s| {
                        let (a, b) = (s[0], s[1]);
                        let dx = b.0 - a.0;
                        let dy = b.1 - a.1;
                        let f = (((p.0 - a.0) * dx + (p.1 - a.1) * dy)
                            / (dx * dx + dy * dy).max(0.0001))
                        .clamp(0., 1.);
                        (p.0 - a.0 - f * dx).hypot(p.1 - a.1 - f * dy)
                    })
                    .fold(f32::INFINITY, f32::min);
                self.blend(x, y, color, (radius + 0.5 - d).clamp(0., 1.));
            }
        }
    }
}

fn raster(
    theme: &Theme,
    history: &History,
    layout: &GraphLayout,
    top: usize,
    rows: usize,
    cols: usize,
    selected: usize,
) -> Option<(usize, usize, Vec<u8>)> {
    let w = cols.checked_mul(theme.cell_w)?;
    let h = rows.checked_mul(theme.cell_h)?;
    if w == 0 || h == 0 || w.checked_mul(h)? > 1_200_000 {
        return None;
    }
    let start = top.min(layout.edges.len());
    let end = top.saturating_add(rows).min(layout.edges.len());
    let view = &layout.edges[start..end];
    if view.iter().flatten().any(|e| e.column >= cols) {
        return None;
    }
    if view.is_empty() {
        return None;
    }
    let mut canvas = Canvas::new(w, h);
    let cw = theme.cell_w as f32;
    let ch = theme.cell_h as f32;
    let stroke = (cw.min(ch) * 0.11).max(0.7);
    let mut nodes = Vec::new();
    for (y, row_edges) in view.iter().enumerate() {
        let global = top + y;
        let y0 = y as f32 * ch;
        let y1 = y0 + ch;
        let mid = y0 + ch / 2.;
        for edge in row_edges {
            let center = (edge.column as f32 + 0.5) * cw;
            let color = theme.lane(edge.lane);
            match edge.kind {
                EdgeType::Vertical => canvas.path(&[(center, y0), (center, y1)], stroke, color),
                EdgeType::Horizontal => canvas.path(
                    &[(center - cw / 2., mid), (center + cw / 2., mid)],
                    stroke,
                    color,
                ),
                EdgeType::Up => canvas.path(&[(center, y0), (center, mid)], stroke, color),
                EdgeType::Down => canvas.path(&[(center, mid), (center, y1)], stroke, color),
                EdgeType::Left => {
                    canvas.path(&[(center - cw / 2., mid), (center, mid)], stroke, color)
                }
                EdgeType::Right => {
                    canvas.path(&[(center, mid), (center + cw / 2., mid)], stroke, color)
                }
                EdgeType::RightTop => canvas.path(
                    &[
                        (center, mid),
                        (center + cw / 2., mid),
                        (center + cw / 2., y1),
                    ],
                    stroke,
                    color,
                ),
                EdgeType::RightBottom => canvas.path(
                    &[
                        (center, mid),
                        (center + cw / 2., mid),
                        (center + cw / 2., y0),
                    ],
                    stroke,
                    color,
                ),
                EdgeType::LeftTop => canvas.path(
                    &[
                        (center, mid),
                        (center - cw / 2., mid),
                        (center - cw / 2., y1),
                    ],
                    stroke,
                    color,
                ),
                EdgeType::LeftBottom => canvas.path(
                    &[
                        (center, mid),
                        (center - cw / 2., mid),
                        (center - cw / 2., y0),
                    ],
                    stroke,
                    color,
                ),
            }
        }
        if let Some(column) = layout.positions.get(global).copied() {
            if column < cols {
                let center = (column as f32 + 0.5) * cw;
                let color = theme.lane(column);
                if let Some(commit) = history.commits.get(global) {
                    let head = commit
                        .refs
                        .split(", ")
                        .any(|r| r == "HEAD" || r.starts_with("HEAD -> "));
                    nodes.push((
                        center,
                        mid,
                        color,
                        commit.parents.len() > 1,
                        head,
                        global == selected,
                    ));
                }
            }
        }
    }
    // Paint nodes last so crossing edges cannot obscure them. Their interiors
    // remain transparent, letting the active terminal background show through.
    let r = (cw.min(ch) * 0.31).max(1.4);
    for (x, y, color, merge, head, sel) in nodes {
        let outer = if sel || head {
            (r + stroke * 1.6).min(cw.min(ch) * 0.49)
        } else {
            r
        };
        canvas.clear_disc(x, y, outer + 0.15);
        if sel || head {
            canvas.disc(
                x,
                y,
                outer,
                if sel { theme.foreground() } else { color },
                (outer - stroke.max(0.8)).max(0.1),
            );
        }
        let core = if sel || head {
            (r - stroke * 0.45).max(0.9)
        } else {
            r
        };
        canvas.disc(
            x,
            y,
            core,
            color,
            if merge {
                (core - stroke.max(0.8)).max(0.1)
            } else {
                0.
            },
        );
    }
    let pixels = if theme.indexed {
        canvas
            .indices
            .iter()
            .zip(canvas.data.chunks_exact(4))
            .flat_map(|(&i, p)| [i, p[3]])
            .collect()
    } else {
        canvas.data
    };
    Some((w, h, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{git::Commit, graph::build_graph_layout};
    fn theme() -> Theme {
        Theme {
            lanes: [
                [210, 20, 30],
                [20, 210, 30],
                [210, 210, 30],
                [20, 30, 210],
                [210, 20, 210],
                [20, 210, 210],
            ],
            foreground: [240, 240, 240],
            cell_w: 12,
            cell_h: 24,
            indexed: false,
        }
    }
    fn fixture() -> (History, crate::graph::GraphLayout) {
        let ids = [
            "0".repeat(40),
            "1".repeat(40),
            "2".repeat(40),
            "3".repeat(40),
        ];
        let commits: Vec<_> = (0..4)
            .map(|i| Commit {
                id: ids[i].clone(),
                parents: if i == 0 {
                    vec![ids[1].clone().into(), ids[2].clone().into()]
                } else if i < 3 {
                    vec![ids[3].clone().into()]
                } else {
                    vec![]
                },
                refs: if i == 0 {
                    "HEAD -> main".into()
                } else {
                    String::new()
                },
                author: String::new(),
                date: String::new(),
                subject: String::new(),
            })
            .collect();
        let layout = build_graph_layout(&commits);
        (
            History {
                commits,
                rows: vec![],
            },
            layout,
        )
    }
    #[test]
    fn palette_and_dimensions() {
        let mut s = "\x1b_Gi=55;OK\x1b\\".to_string();
        for n in 1..=6 {
            s.push_str(&format!("\x1b]4;{n};rgb:ffff/8000/0000\x07"));
        }
        s.push_str("\x1b]10;rgb:12/34/56\x1b\\\x1b[6;24;12t\x1b[?1;2cq\x1b[A");
        let (t, keys) = parse_replies(s.as_bytes(), 55);
        let t = t.unwrap();
        assert_eq!(t.lanes[0], [255, 128, 0]);
        assert_eq!(t.foreground, [18, 52, 86]);
        assert_eq!((t.cell_w, t.cell_h), (12, 24));
        assert_eq!(keys.as_slice(), b"q\x1b[A");
        assert!(parse_replies(s.as_bytes(), 56).0.is_none());
        let indexed = b"\x1b_Gi=55;OK\x1b\\\x1b_Gi=56;OK\x1b\\\x1b[6;24;12t";
        assert!(parse_replies(indexed, 55).0.unwrap().indexed);
    }
    #[test]
    fn base64_padding() {
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
    }
    #[test]
    fn graph_pixels_and_transparency() {
        let (history, layout) = fixture();
        let (w, h, p) = raster(&theme(), &history, &layout, 0, 4, 2, 1).unwrap();
        assert_eq!((w, h, p.len()), (24, 96, 24 * 96 * 4));
        assert!(p.chunks_exact(4).any(|c| c[3] > 0 && c[3] < 255));
        assert!(raster(&theme(), &history, &layout, 0, 4, 1, 1).is_none());
    }
    #[test]
    fn indexed_pixels_follow_terminal_colors() {
        let (h, l) = fixture();
        let mut t = theme();
        t.indexed = true;
        let (w, rows, p) = raster(&t, &h, &l, 0, 4, 2, 1).unwrap();
        assert_eq!(p.len(), w * rows * 2);
        assert!(p.chunks_exact(2).any(|c| c[0] == 249 && c[1] > 0));
        assert!(p
            .chunks_exact(2)
            .any(|c| (1..=6).contains(&c[0]) && c[1] > 0));
        assert!(p.chunks_exact(2).any(|c| c[1] == 0));
        let g = std::mem::ManuallyDrop::new(Graphics { theme: t, id: 55 });
        assert!(g.image(&h, &l, 0, 4, 2, 1).unwrap().contains("f=16,"));
    }
    #[test]
    fn image_chunks_and_cleanup() {
        let (h, l) = fixture();
        let g = std::mem::ManuallyDrop::new(Graphics {
            theme: theme(),
            id: 55,
        });
        let s = g.image(&h, &l, 0, 4, 2, 0).unwrap();
        assert!(s.starts_with("\x1b[4;1H\x1b_Ga=T,t=d,f=32,s=24,v=96,i=55,c=2,r=4,C=1,q=2,m="));
        for chunk in s.split("\x1b_G").skip(1) {
            let (_, b) = chunk.split_once(';').unwrap();
            assert!(b.trim_end_matches("\x1b\\").len() <= 4096);
        }
        assert!(s.contains("\x1b_Gm=0,q=2;"));
        assert!(g.delete().contains("d=I,i=55"));
    }
}
