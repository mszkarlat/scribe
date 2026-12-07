// Key and mouse decoding from the raw bytes the terminal sends.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WheelDir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    /// Motion with a button held (`?1002h`).
    Drag,
    Release,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    /// A key: a character (`q`, `G`, `/`) or a name (`up`, `pgdn`, `escape`, `enter`, `tab`).
    /// `shift` is reported only for named keys sent with a modifier (`ESC[1;2A` is Shift-up); a
    /// character carries it in its case.
    Key {
        name: String,
        ctrl: bool,
        alt: bool,
        shift: bool,
    },
    /// x and y are 1-based cells.
    Wheel {
        dir: WheelDir,
        x: u16,
        y: u16,
        mods: Mods,
    },
    Mouse {
        action: MouseAction,
        button: u8,
        x: u16,
        y: u16,
        mods: Mods,
    },
    /// Something the terminal sent that is not a key: a complete APC, OSC, DCS, PM or SOS string,
    /// or a CSI sequence that names no key (cursor and cell-size reports, device attributes).
    /// Never typed; the capability probe reads its replies from these.
    Reply(String),
    /// Text pasted with bracketed paste on: typed into a prompt, never run as commands.
    Paste(String),
}

impl Key {
    pub fn named(name: &str) -> Key {
        Key::Key {
            name: name.to_string(),
            ctrl: false,
            alt: false,
            shift: false,
        }
    }
}

fn csi_key(body: &str) -> Option<&'static str> {
    let name = match body {
        "A" => "up",
        "B" => "down",
        "C" => "right",
        "D" => "left",
        "H" | "1~" | "7~" => "home",
        "F" | "4~" | "8~" => "end",
        "5~" => "pgup",
        "6~" => "pgdn",
        "3~" => "delete",
        _ => return None,
    };
    Some(name)
}

/// The key a CSI body names, and whether Shift was held: `1;2A` is Shift-up, `5;2~` Shift-page
/// up. Ctrl and Alt are ignored: `1;5A` (Ctrl-up) is up.
fn csi_key_name(body: &str) -> Option<(&'static str, bool)> {
    if let Some(name) = csi_key(body) {
        return Some((name, false));
    }
    if let Some(rest) = body.strip_prefix("1;") {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits > 0
            && let Some(name) = csi_key(&rest[digits..])
        {
            return Some((name, shift_held(&rest[..digits])));
        }
    }
    if let Some(semi) = body.find(';')
        && body.ends_with('~')
    {
        let modifier = &body[semi + 1..body.len() - 1];
        if modifier.chars().all(|c| c.is_ascii_digit()) {
            let name = csi_key(&format!("{}~", &body[..semi]))?;
            return Some((name, shift_held(modifier)));
        }
    }
    None
}

/// A CSI modifier parameter is 1 plus a bit mask, Shift its lowest bit.
fn shift_held(modifier: &str) -> bool {
    let value: u32 = modifier.parse().unwrap_or(1);
    value.saturating_sub(1) & 1 == 1
}

/// How long a lone ESC waits for the rest of a sequence before it counts as the Escape key (ms).
pub const ESC_WAIT_MS: u64 = 50;
/// How long any other unfinished sequence is held, counted from its first byte (ms). Past that it
/// is dropped whole: never typed.
pub const SEQ_WAIT_MS: u64 = 500;
/// A terminal string longer than this is not a reply we wait for: it is dropped.
const MAX_HELD: usize = 4096;
/// A paste longer than this is cut there; the rest is discarded, never read as keys.
const MAX_PASTE: usize = 65536;
const PASTE_START: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";
/// A paste still arriving is given this long after its last chunk; then what has arrived is the paste.
const PASTE_WAIT_MS: u64 = 2000;

/// The rest of a control sequence that was dropped (too long, or its wait ran out), skipped up
/// to its terminator so it is never typed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Skip {
    /// A terminal string (APC, OSC, DCS, PM, SOS): up to BEL or ST; any other ESC ends it too.
    String,
    /// A CSI or SS3 sequence: up to its final byte, or an ESC.
    Csi,
}

fn ends_with_chars(s: &[char], tail: &[char]) -> bool {
    s.len() >= tail.len() && &s[s.len() - tail.len()..] == tail
}

/// Length of the longest start of the paste end marker that `s` ends with (0 when none).
fn partial_end(s: &[char]) -> usize {
    let end: Vec<char> = PASTE_END.chars().collect();
    (1..end.len())
        .rev()
        .find(|&n| ends_with_chars(s, &end[..n]))
        .unwrap_or(0)
}

fn find_chars(s: &[char], pattern: &str, from: usize) -> Option<usize> {
    let p: Vec<char> = pattern.chars().collect();
    if s.len() < p.len() {
        return None;
    }
    (from..=s.len() - p.len()).find(|&i| s[i..i + p.len()] == p[..])
}

fn text(s: &[char]) -> String {
    s.iter().collect()
}

/// Stateful decoder. An escape sequence split across chunks is held until the rest arrives.
/// `expire(now)` resolves what is held once its wait is over: a buffer that is exactly a lone ESC
/// becomes Escape after `ESC_WAIT_MS`; anything else is dropped whole after `SEQ_WAIT_MS`.
/// Terminal replies come out as `Reply` items, never as keys, whole or split. Times are ms.
#[derive(Default)]
pub struct KeyDecoder {
    buf: Vec<char>,
    /// Bytes of a character split across reads.
    utf8_carry: Vec<u8>,
    /// When the sequence now held began.
    since: u64,
    /// Inside a paste longer than MAX_PASTE (or one that stalled): the rest is dropped up to its
    /// end marker, or a Ctrl-C should the terminal never send one.
    discarding: bool,
    /// The rest of a dropped control sequence, still to skip.
    skip: Option<Skip>,
    /// When the last chunk arrived: a paste in progress, and discard mode, are timed from here.
    last_feed: u64,
}

impl KeyDecoder {
    /// Decode raw bytes; a character split across reads waits for its other bytes.
    pub fn feed_bytes(&mut self, bytes: &[u8], now: u64) -> Vec<Key> {
        let mut all = std::mem::take(&mut self.utf8_carry);
        all.extend_from_slice(bytes);
        let mut decoded = String::new();
        let mut rest: &[u8] = &all;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    decoded.push_str(s);
                    break;
                }
                Err(e) => {
                    let (valid, after) = rest.split_at(e.valid_up_to());
                    decoded.push_str(std::str::from_utf8(valid).unwrap_or_default());
                    match e.error_len() {
                        // Cut off at the end: keep it for the next read.
                        None => {
                            self.utf8_carry = after.to_vec();
                            break;
                        }
                        Some(len) => {
                            decoded.push('\u{fffd}');
                            rest = &after[len..];
                        }
                    }
                }
            }
        }
        self.feed(&decoded, now)
    }

    pub fn feed(&mut self, chunk: &str, now: u64) -> Vec<Key> {
        let had = !self.buf.is_empty();
        self.last_feed = now;
        self.buf.extend(chunk.chars());
        let s = std::mem::take(&mut self.buf);
        let mut keys = Vec::new();
        let mut i = 0;
        if self.discarding {
            match self.skip_paste(&s, 0) {
                Some(next) => i = next,
                None => {
                    self.since = now;
                    return keys;
                }
            }
        }
        if let Some(kind) = self.skip {
            match skip_end(&s, 0, kind) {
                SkipEnd::At(next) => {
                    self.skip = None;
                    i = next;
                }
                // An ESC at the very end may start the terminator: hold it.
                SkipEnd::Held(at) => {
                    self.buf = s[at..].to_vec();
                    self.since = now;
                    return keys;
                }
                SkipEnd::NotYet => return keys,
            }
        }
        while i < s.len() {
            let ch = s[i];
            if ch != '\x1b' {
                keys.push(plain_key(ch));
                i += 1;
                continue;
            }
            let Some(&next) = s.get(i + 1) else {
                // A lone ESC: wait for more (or expire).
                break;
            };
            if next == '\x1b' {
                keys.push(Key::named("escape"));
                i += 1;
                continue;
            }
            if matches!(next, '_' | ']' | 'P' | '^' | 'X') {
                // A terminal string: up to BEL or ST (ESC \). ESC followed by anything else cancels
                // the string (it is dropped) and starts a new sequence there.
                let mut j = i + 2;
                let mut end: Option<usize> = None;
                let mut cancelled = false;
                while j < s.len() {
                    let c = s[j];
                    if c == '\x07' {
                        end = Some(j + 1);
                        break;
                    }
                    if c == '\x1b' {
                        // ESC at the end: maybe the start of ST.
                        if j + 1 >= s.len() {
                            break;
                        }
                        if s[j + 1] == '\\' {
                            end = Some(j + 2);
                            break;
                        }
                        cancelled = true;
                        break;
                    }
                    j += 1;
                }
                if cancelled {
                    i = j;
                    continue;
                }
                let Some(end) = end else {
                    if s.len() - i > MAX_HELD {
                        // Runaway: drop it, and skip the rest of it as it arrives.
                        self.skip = Some(Skip::String);
                        i = s.len();
                    }
                    break;
                };
                keys.push(Key::Reply(text(&s[i..end])));
                i = end;
                continue;
            }
            if next == '[' || next == 'O' {
                let mut j = i + 2;
                while j < s.len() && !('\u{40}'..='\u{7e}').contains(&s[j]) {
                    j += 1;
                }
                if j >= s.len() {
                    // Incomplete: wait, unless it is runaway (then the rest of it is skipped).
                    if s.len() - i > MAX_HELD {
                        self.skip = Some(Skip::Csi);
                        i = s.len();
                    }
                    break;
                }
                let body = text(&s[i + 2..=j]);
                let whole = text(&s[i..=j]);
                if body == "200~" {
                    // A paste: everything up to the end marker, held until it has all arrived.
                    match find_chars(&s, PASTE_END, j + 1) {
                        None => {
                            if s.len() - (j + 1) - partial_end(&s) <= MAX_PASTE {
                                break;
                            }
                            // Too long: deliver what fits and drop the rest, never as keys.
                            keys.push(Key::Paste(text(&s[j + 1..j + 1 + MAX_PASTE])));
                            self.skip_paste(&s, j + 1 + MAX_PASTE);
                            self.since = now;
                            return keys;
                        }
                        Some(end) => {
                            let last = end.min(j + 1 + MAX_PASTE);
                            keys.push(Key::Paste(text(&s[j + 1..last])));
                            i = end + PASTE_END.chars().count();
                            continue;
                        }
                    }
                }
                i = j + 1;
                if let Some(key) = decode_sgr_mouse(&body) {
                    if let Some(k) = key {
                        keys.push(k);
                    }
                    continue;
                }
                match csi_key_name(&body) {
                    Some((name, shift)) => keys.push(Key::Key {
                        name: name.to_string(),
                        ctrl: false,
                        alt: false,
                        shift,
                    }),
                    None => keys.push(Key::Reply(whole)),
                }
                continue;
            }
            // ESC + another character: an Alt-modified key, never mistaken for Escape.
            if let Key::Key { name, ctrl, .. } = plain_key(next) {
                keys.push(Key::Key {
                    name,
                    ctrl,
                    alt: true,
                    shift: false,
                });
            }
            i += 2;
        }
        self.buf = s[i..].to_vec();
        // The wait is measured from the first byte of the sequence now held: a continuing sequence
        // keeps its start time, a new one (or one after decoded input) starts the clock again.
        if !self.buf.is_empty() && (!had || i > 0) {
            self.since = now;
        }
        keys
    }

    /// Skip the rest of an oversized paste. The index after its end marker, or None when the
    /// marker has not arrived: then only a possible start of it is held, and the rest is dropped.
    fn skip_paste(&mut self, s: &[char], from: usize) -> Option<usize> {
        let end = find_chars(s, PASTE_END, from);
        // Ctrl-C ends it too, in case the terminal never sends the end marker.
        let cancel = s[from.min(s.len())..]
            .iter()
            .position(|&c| c == '\x03')
            .map(|p| from + p);
        match (end, cancel) {
            (Some(end), cancel) if cancel.is_none_or(|c| end < c) => {
                self.discarding = false;
                return Some(end + PASTE_END.chars().count());
            }
            (_, Some(cancel)) => {
                self.discarding = false;
                return Some(cancel + 1);
            }
            _ => {}
        }
        self.discarding = true;
        self.buf = s[s.len() - partial_end(s)..].to_vec();
        None
    }

    fn holds_paste(&self) -> bool {
        let start: Vec<char> = PASTE_START.chars().collect();
        self.buf.starts_with(&start)
    }

    /// Milliseconds from `now` until `expire` would act on what is held; None when nothing is.
    pub fn next_expiry(&self, now: u64) -> Option<u64> {
        // Discard and skip modes end only on their terminator: a partial one held meanwhile is
        // never resolved as a key on a timer.
        if self.discarding || self.skip.is_some() {
            return None;
        }
        if self.buf.is_empty() {
            return None;
        }
        if self.holds_paste() {
            return Some((self.last_feed + PASTE_WAIT_MS).saturating_sub(now));
        }
        let wait = if self.buf == ['\x1b'] {
            ESC_WAIT_MS
        } else {
            SEQ_WAIT_MS
        };
        Some((self.since + wait).saturating_sub(now))
    }

    /// Resolve what is held if its wait is over: a lone ESC becomes Escape; a paste that stalled
    /// is delivered as it stands (the rest of it is still discarded); anything else is dropped.
    pub fn expire(&mut self, now: u64) -> Vec<Key> {
        match self.next_expiry(now) {
            Some(0) => {}
            _ => return Vec::new(),
        }
        if self.holds_paste() {
            let start = PASTE_START.chars().count();
            let end = self.buf.len().min(start + MAX_PASTE);
            let pasted = text(&self.buf[start..end]);
            self.buf.clear();
            self.discarding = true;
            self.last_feed = now;
            return vec![Key::Paste(pasted)];
        }
        // A sequence whose wait ran out: its rest, arriving later, is skipped, never typed.
        self.skip = match self.buf.get(1) {
            Some('_' | ']' | 'P' | '^' | 'X') => Some(Skip::String),
            Some('[' | 'O') => Some(Skip::Csi),
            _ => None,
        };
        let skip = self.skip;
        let keys = self.flush();
        self.skip = skip;
        keys
    }

    /// Resolve what is held now: a lone ESC becomes Escape; anything else is dropped.
    pub fn flush(&mut self) -> Vec<Key> {
        let was = std::mem::take(&mut self.buf);
        let discarding = std::mem::take(&mut self.discarding);
        self.skip = None;
        if was == ['\x1b'] && !discarding {
            vec![Key::named("escape")]
        } else {
            Vec::new()
        }
    }
}

/// Where skipping the rest of a dropped sequence ends.
enum SkipEnd {
    /// Its terminator ends just before this index.
    At(usize),
    /// An ESC at the end of the input, maybe the start of ST: hold from here.
    Held(usize),
    /// Not in this input: all of it is skipped.
    NotYet,
}

fn skip_end(s: &[char], from: usize, kind: Skip) -> SkipEnd {
    let mut j = from;
    while j < s.len() {
        let c = s[j];
        if c == '\x1b' {
            if kind == Skip::String {
                match s.get(j + 1) {
                    None => return SkipEnd::Held(j),
                    Some('\\') => return SkipEnd::At(j + 2),
                    Some(_) => {}
                }
            }
            // Any other ESC starts something new: decode from there.
            return SkipEnd::At(j);
        }
        match kind {
            Skip::String if c == '\x07' => return SkipEnd::At(j + 1),
            Skip::Csi if ('\u{40}'..='\u{7e}').contains(&c) => return SkipEnd::At(j + 1),
            _ => {}
        }
        j += 1;
    }
    SkipEnd::NotYet
}

/// An SGR mouse report body (`<b;x;yM` or `…m`): `Some(None)` for a report that is not used,
/// `None` when the body is not a mouse report at all.
fn decode_sgr_mouse(body: &str) -> Option<Option<Key>> {
    let rest = body.strip_prefix('<')?;
    let release = rest.ends_with('m');
    if !release && !rest.ends_with('M') {
        return None;
    }
    let numbers: Vec<&str> = rest[..rest.len() - 1].split(';').collect();
    if numbers.len() != 3
        || numbers
            .iter()
            .any(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let b: u32 = numbers[0].parse().ok()?;
    let x: u16 = numbers[1].parse().unwrap_or(u16::MAX);
    let y: u16 = numbers[2].parse().unwrap_or(u16::MAX);
    Some(decode_mouse(b, x, y, release))
}

/// One SGR mouse report. Bits of `b`: 0-1 button (3 = none), 4 shift, 8 alt, 16 ctrl, 32 motion,
/// 64 wheel, 128 extra buttons. `release` marks a release.
pub fn decode_mouse(b: u32, x: u16, y: u16, release: bool) -> Option<Key> {
    let mods = Mods {
        shift: b & 4 != 0,
        alt: b & 8 != 0,
        ctrl: b & 16 != 0,
    };
    let button = (b & 3) as u8;
    // Buttons 8-11: back (8) and forward (9) are keys, acting on the press only.
    if b & 128 != 0 {
        return extra_button(button, b & 32 != 0 || release, mods);
    }
    if b & 64 != 0 {
        if release {
            return None;
        }
        let dir = [
            WheelDir::Up,
            WheelDir::Down,
            WheelDir::Left,
            WheelDir::Right,
        ][usize::from(button)];
        return Some(Key::Wheel { dir, x, y, mods });
    }
    if b & 32 != 0 {
        // Motion with no button (only sent under ?1003h).
        if button == 3 {
            return None;
        }
        return Some(Key::Mouse {
            action: MouseAction::Drag,
            button,
            x,
            y,
            mods,
        });
    }
    if release {
        return Some(Key::Mouse {
            action: MouseAction::Release,
            button,
            x,
            y,
            mods,
        });
    }
    if button == 3 {
        return None;
    }
    Some(Key::Mouse {
        action: MouseAction::Press,
        button,
        x,
        y,
        mods,
    })
}

/// The mouse's back / forward button as the key `back` / `forward`; its release, a drag with it
/// held, and buttons 10-11 are not used.
fn extra_button(button: u8, release_or_drag: bool, mods: Mods) -> Option<Key> {
    if release_or_drag {
        return None;
    }
    let name = match button {
        0 => "back",
        1 => "forward",
        _ => return None,
    };
    Some(Key::Key {
        name: name.to_string(),
        ctrl: mods.ctrl,
        alt: mods.alt,
        shift: mods.shift,
    })
}

fn plain_key(ch: char) -> Key {
    match ch {
        '\r' | '\n' => Key::named("enter"),
        '\x7f' | '\x08' => Key::named("backspace"),
        '\t' => Key::named("tab"),
        c if (c as u32) < 0x20 => {
            let letter = char::from_u32(c as u32 + 0x60).unwrap_or('?');
            Key::Key {
                name: letter.to_string(),
                ctrl: true,
                alt: false,
                shift: false,
            }
        }
        c => Key::Key {
            name: c.to_string(),
            ctrl: false,
            alt: false,
            shift: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(chunk: &str) -> Vec<Key> {
        let mut d = KeyDecoder::default();
        let mut keys = d.feed(chunk, 0);
        keys.extend(d.flush());
        keys
    }

    #[test]
    fn letters_arrows_and_control_keys() {
        assert_eq!(decode("q"), [Key::named("q")]);
        assert_eq!(
            decode("\x1b[A\x1b[6~"),
            [Key::named("up"), Key::named("pgdn")]
        );
        assert_eq!(decode("\x1b[1;5B"), [Key::named("down")]);
        assert_eq!(
            decode("\x03"),
            [Key::Key {
                name: "c".into(),
                ctrl: true,
                alt: false,
                shift: false
            }]
        );
        assert_eq!(
            decode("\x1bq"),
            [Key::Key {
                name: "q".into(),
                ctrl: false,
                alt: true,
                shift: false
            }]
        );
    }

    #[test]
    fn shift_is_read_from_a_named_keys_modifier() {
        let shifted = |name: &str| Key::Key {
            name: name.into(),
            ctrl: false,
            alt: false,
            shift: true,
        };
        assert_eq!(decode("\x1b[1;2A"), [shifted("up")]);
        assert_eq!(decode("\x1b[1;6B"), [shifted("down")], "Ctrl-Shift");
        assert_eq!(decode("\x1b[6;2~"), [shifted("pgdn")]);
        assert_eq!(decode("\x1b[1;3B"), [Key::named("down")], "Alt only");
    }

    #[test]
    fn a_lone_escape_waits_then_expires() {
        let mut d = KeyDecoder::default();
        assert!(d.feed("\x1b", 0).is_empty());
        assert_eq!(d.next_expiry(10), Some(ESC_WAIT_MS - 10));
        assert!(d.expire(10).is_empty());
        assert_eq!(d.expire(ESC_WAIT_MS), [Key::named("escape")]);
    }

    #[test]
    fn replies_are_never_keys_even_split() {
        let mut d = KeyDecoder::default();
        let mut keys = d.feed("\x1b_Gi=31;O", 0);
        keys.extend(d.feed("K\x1b\\q", 5));
        assert_eq!(
            keys,
            [Key::Reply("\x1b_Gi=31;OK\x1b\\".into()), Key::named("q")]
        );
        assert_eq!(decode("\x1b[?62;c"), [Key::Reply("\x1b[?62;c".into())]);
    }

    #[test]
    fn a_held_partial_sequence_is_dropped_not_typed() {
        let mut d = KeyDecoder::default();
        assert!(d.feed("\x1b[1;", 0).is_empty());
        assert!(d.expire(SEQ_WAIT_MS).is_empty());
        // Its rest is skipped up to a final byte (here `R`, a late cursor report's end).
        assert!(d.feed("2R", SEQ_WAIT_MS + 1).is_empty());
        assert_eq!(d.feed("q", SEQ_WAIT_MS + 2), [Key::named("q")]);
    }

    #[test]
    fn pastes_and_wheel_and_split_utf8() {
        assert_eq!(decode("\x1b[200~qe\x1b[201~"), [Key::Paste("qe".into())]);
        assert_eq!(
            decode("\x1b[<65;3;4M"),
            [Key::Wheel {
                dir: WheelDir::Down,
                x: 3,
                y: 4,
                mods: Mods::default()
            }]
        );
        // Back / forward are keys on the press; their release and a drag with one held are not.
        assert_eq!(
            decode("\x1b[<128;3;4M\x1b[<128;3;4m\x1b[<129;3;4M\x1b[<160;3;4M"),
            [Key::named("back"), Key::named("forward")]
        );
        let mut d = KeyDecoder::default();
        let bytes = "é".as_bytes();
        assert!(d.feed_bytes(&bytes[..1], 0).is_empty());
        assert_eq!(d.feed_bytes(&bytes[1..], 0), [Key::named("é")]);
    }
}
