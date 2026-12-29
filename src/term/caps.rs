// The terminal capability probe: Kitty graphics, the cell size in px, the foreground and
// background colours. The viewer writes `GRAPHICS_QUERY` and `QUERY`, hands every reply the key decoder separates out
// to `reply`, and reads `result`. The decoder never types a reply, so the probe holds no input of
// its own: a key pressed during the probe reaches the viewer as usual.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caps {
    pub graphics: bool,
    pub cell_w: usize,
    pub cell_h: usize,
    /// `#rrggbb`, as the terminal reported it.
    pub fg: Option<String>,
    pub bg: Option<String>,
}

impl Default for Caps {
    fn default() -> Caps {
        Caps {
            graphics: false,
            cell_w: 8,
            cell_h: 16,
            fg: None,
            bg: None,
        }
    }
}

/// The graphics query (no `q` key: q=1 or q=2 would suppress the OK reply we wait for). Terminals
/// that do not know APC strings print it as text (PuTTY did up to 0.78 at least, and mRemoteNG
/// embeds PuTTY), so it goes out before `QUERY`, only where that text can be wiped at once: after
/// a frame it would scroll the screen, and every later frame would land a row off.
pub const GRAPHICS_QUERY: &str = "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\";
/// The cell size, the colours, and DA1 last: every terminal answers it, so its reply means "all in".
pub const QUERY: &str = "\x1b[16t\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[c";
/// How long the probe waits for DA1 before going on without it (ms).
pub const TIMEOUT_MS: u64 = 400;
/// Late replies without a DA1 after them are taken this long after the last one (ms).
pub const LATE_SETTLE_MS: u64 = 120;

/// An X colour spec (`rgb:cdcd/d6d6/f4f4`, `#rrggbb`) as `#rrggbb`.
fn x_color(spec: &str) -> Option<String> {
    if let Some(rest) = spec.find("rgb:").map(|i| &spec[i + 4..]) {
        let parts: Vec<&str> = rest.split('/').take(3).collect();
        if parts.len() != 3 {
            return None;
        }
        let mut out = String::from("#");
        for p in parts {
            let hex: String = p.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
            let first = hex.chars().next()?;
            // One digit means the high nibble repeated (`f` → `ff`); more are cut to two.
            let byte: String = format!("{hex}{first}").chars().take(2).collect();
            out.push_str(&byte.to_lowercase());
        }
        return Some(out);
    }
    let i = spec.find('#')?;
    let hex: String = spec[i + 1..].chars().take(6).collect();
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit()))
        .then(|| format!("#{}", hex.to_lowercase()))
}

/// A cell size in px as reported, within what a real display has; the default for anything else.
fn clamp_px(n: Option<usize>, fallback: usize, max: usize) -> usize {
    n.filter(|&v| (2..=max).contains(&v)).unwrap_or(fallback)
}

/// What a reply meant for the probe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyKind {
    /// It answered one of the queries.
    Answer,
    /// DA1: every earlier answer is in.
    Done,
    /// Not ours.
    Other,
}

#[derive(Default)]
pub struct Probe {
    pub result: Caps,
}

impl Probe {
    /// Take one complete terminal reply.
    pub fn reply(&mut self, seq: &str) -> ReplyKind {
        if let Some(body) = seq.strip_prefix("\x1b_Gi=31;") {
            let text = body.trim_end_matches("\x1b\\").trim_end_matches('\x07');
            self.result.graphics = text.starts_with("OK");
            return ReplyKind::Answer;
        }
        if let Some(body) = seq
            .strip_prefix("\x1b[6;")
            .and_then(|b| b.strip_suffix('t'))
        {
            let mut parts = body.split(';').map(|p| p.parse::<usize>().ok());
            let (h, w) = (parts.next().flatten(), parts.next().flatten());
            self.result.cell_h = clamp_px(h, 16, 256);
            self.result.cell_w = clamp_px(w, 8, 128);
            return ReplyKind::Answer;
        }
        for (code, is_fg) in [("10", true), ("11", false)] {
            if let Some(body) = seq.strip_prefix(&format!("\x1b]{code};")) {
                let spec = body.trim_end_matches("\x1b\\").trim_end_matches('\x07');
                let color = x_color(spec);
                if is_fg {
                    self.result.fg = color;
                } else {
                    self.result.bg = color;
                }
                return ReplyKind::Answer;
            }
        }
        let da1 = seq
            .strip_prefix("\x1b[?")
            .and_then(|b| b.strip_suffix('c'))
            .is_some_and(|b| b.chars().all(|c| c.is_ascii_digit() || c == ';'));
        if da1 {
            ReplyKind::Done
        } else {
            ReplyKind::Other
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_fill_the_result() {
        let mut p = Probe::default();
        assert_eq!(p.reply("\x1b_Gi=31;OK\x1b\\"), ReplyKind::Answer);
        p.reply("\x1b[6;21;10t");
        p.reply("\x1b]10;rgb:cdcd/d6d6/f4f4\x1b\\");
        p.reply("\x1b]11;rgb:1e/1e/2e\x07");
        assert_eq!(p.reply("\x1b[?62;c"), ReplyKind::Done);
        assert_eq!(
            p.result,
            Caps {
                graphics: true,
                cell_w: 10,
                cell_h: 21,
                fg: Some("#cdd6f4".into()),
                bg: Some("#1e1e2e".into())
            }
        );
        assert_eq!(p.reply("\x1b[1;2R"), ReplyKind::Other);
        p.reply("\x1b[6;0;99999t");
        assert_eq!((p.result.cell_w, p.result.cell_h), (8, 16));
    }
}
