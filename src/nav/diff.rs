// Line diff between the last rendered source and the new one, for change markers and jump mode.
//
// Lines are interned to integers, the common prefix and suffix are trimmed, and the middle goes
// through Myers' O(ND) algorithm, which yields the shortest edit script and so separate hunks for
// separate edits. Myers' cost grows with the number of differences, so it runs under a work
// budget; past it (a rewrite of most of a large file) the trimmed middle is one hunk: still
// correct, only coarse.
use std::collections::HashMap;

/// One changed region. Starts are 1-based line numbers; a count of 0 is a pure insertion or deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hunk {
    /// First old line replaced or deleted; for a pure insertion, the old line the new lines go before.
    pub old_start: usize,
    pub old_count: usize,
    /// First new line added or modified; for a pure deletion, the new line just after the removed
    /// lines (may be one past the end).
    pub new_start: usize,
    pub new_count: usize,
}

/// Work (diagonal steps plus snake steps) Myers may spend before falling back.
const WORK_BUDGET: usize = 4_000_000;
/// Largest edit distance followed; bounds the trace memory to about D² integers.
const MAX_D: usize = 1500;

/// Lines as the parser sees them: CR LF and lone CR are newlines; a final newline ends the last line.
pub fn split_lines(source: &str) -> Vec<String> {
    let s = source.replace("\r\n", "\n").replace('\r', "\n");
    if s.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<String> = s.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

pub fn diff_lines(old: &str, new: &str) -> Vec<Hunk> {
    diff_arrays(&split_lines(old), &split_lines(new), WORK_BUDGET)
}

pub fn diff_arrays(a: &[String], b: &[String], budget: usize) -> Vec<Hunk> {
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }
    let n = a.len() - pre - suf;
    let m = b.len() - pre - suf;
    if n == 0 && m == 0 {
        return Vec::new();
    }
    let whole = vec![Hunk {
        old_start: pre + 1,
        old_count: n,
        new_start: pre + 1,
        new_count: m,
    }];
    if n == 0 || m == 0 {
        return whole;
    }
    // Intern the middle lines so comparisons are integer compares.
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let mut x: Vec<u32> = Vec::with_capacity(n);
    let mut y: Vec<u32> = Vec::with_capacity(m);
    for (side, lines) in [(&mut x, &a[pre..pre + n]), (&mut y, &b[pre..pre + m])] {
        for line in lines {
            let next = ids.len() as u32;
            side.push(*ids.entry(line.as_str()).or_insert(next));
        }
    }
    match myers(&x, &y, budget) {
        Some((deleted, inserted)) => to_hunks(&deleted, &inserted, pre),
        None => whole,
    }
}

/// Myers' greedy forward algorithm with a saved V array per step for the backtrack. Which old
/// lines are deleted and which new lines inserted; None when the budget runs out.
fn myers(a: &[u32], b: &[u32], budget: usize) -> Option<(Vec<bool>, Vec<bool>)> {
    let (n, m) = (a.len() as isize, b.len() as isize);
    let d_max = (n + m).min(MAX_D as isize);
    let off = d_max + 1;
    let mut v = vec![0isize; (2 * d_max + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut work = 0usize;
    for d in 0..=d_max {
        // V after step d-1, index k + d.
        trace.push(v[(off - d) as usize..=(off + d) as usize].to_vec());
        let mut k = -d;
        while k <= d {
            let down = k == -d || (k != d && v[(off + k - 1) as usize] < v[(off + k + 1) as usize]);
            let mut px = if down {
                v[(off + k + 1) as usize]
            } else {
                v[(off + k - 1) as usize] + 1
            };
            let mut py = px - k;
            while px < n && py < m && a[px as usize] == b[py as usize] {
                px += 1;
                py += 1;
                work += 1;
            }
            v[(off + k) as usize] = px;
            work += 1;
            if px >= n && py >= m {
                return Some(backtrack(&trace, d, n, m));
            }
            k += 2;
        }
        if work > budget {
            return None;
        }
    }
    None
}

fn backtrack(trace: &[Vec<isize>], d_end: isize, n: isize, m: isize) -> (Vec<bool>, Vec<bool>) {
    let mut deleted = vec![false; n as usize];
    let mut inserted = vec![false; m as usize];
    let (mut x, mut y) = (n, m);
    for d in (1..=d_end).rev() {
        let vp = &trace[d as usize];
        let at = |k: isize| vp[(k + d) as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && at(k - 1) < at(k + 1)) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = at(prev_k);
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
        }
        if x == prev_x {
            // Came down: b[prev_y] inserted.
            inserted[prev_y as usize] = true;
        } else {
            // Came right: a[prev_x] deleted.
            deleted[prev_x as usize] = true;
        }
        x = prev_x;
        y = prev_y;
    }
    (deleted, inserted)
}

/// Group the edit marks into hunks: maximal runs between matched line pairs.
fn to_hunks(deleted: &[bool], inserted: &[bool], pre: usize) -> Vec<Hunk> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < deleted.len() || j < inserted.len() {
        if i < deleted.len() && j < inserted.len() && !deleted[i] && !inserted[j] {
            i += 1;
            j += 1;
            continue;
        }
        let mut h = Hunk {
            old_start: pre + i + 1,
            old_count: 0,
            new_start: pre + j + 1,
            new_count: 0,
        };
        loop {
            if i < deleted.len() && deleted[i] {
                i += 1;
                h.old_count += 1;
                continue;
            }
            if j < inserted.len() && inserted[j] {
                j += 1;
                h.new_count += 1;
                continue;
            }
            break;
        }
        // Cannot happen for a valid edit script; never loop.
        if h.old_count == 0 && h.new_count == 0 {
            break;
        }
        out.push(h);
    }
    out
}

/// Where an old line is in the new file: shifted by the hunks above it; a line inside a hunk goes
/// to the hunk's new start (its replacement, or the line after a deletion).
pub fn map_old_line(hunks: &[Hunk], line: usize) -> usize {
    let mut delta: isize = 0;
    for h in hunks {
        if line < h.old_start {
            break;
        }
        if line < h.old_start + h.old_count {
            return h.new_start;
        }
        delta += h.new_count as isize - h.old_count as isize;
    }
    (line as isize + delta).max(1) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(s: &str) -> Vec<String> {
        s.chars().map(|c| c.to_string()).collect()
    }

    #[test]
    fn separate_edits_are_separate_hunks() {
        let hunks = diff_arrays(&lines("abcdefgh"), &lines("aXcdefYh"), WORK_BUDGET);
        assert_eq!(
            hunks,
            [
                Hunk {
                    old_start: 2,
                    old_count: 1,
                    new_start: 2,
                    new_count: 1
                },
                Hunk {
                    old_start: 7,
                    old_count: 1,
                    new_start: 7,
                    new_count: 1
                }
            ]
        );
    }

    #[test]
    fn insertions_and_deletions() {
        assert_eq!(
            diff_lines("a\nb\n", "a\nx\nb\n"),
            [Hunk {
                old_start: 2,
                old_count: 0,
                new_start: 2,
                new_count: 1
            }]
        );
        assert_eq!(
            diff_lines("a\nb\nc\n", "a\nc\n"),
            [Hunk {
                old_start: 2,
                old_count: 1,
                new_start: 2,
                new_count: 0
            }]
        );
        assert!(diff_lines("same\n", "same\n").is_empty());
    }

    #[test]
    fn past_the_budget_the_middle_is_one_hunk() {
        let hunks = diff_arrays(&lines("abcdef"), &lines("aWXYZf"), 1);
        assert_eq!(
            hunks,
            [Hunk {
                old_start: 2,
                old_count: 4,
                new_start: 2,
                new_count: 4
            }]
        );
    }

    #[test]
    fn old_lines_map_across_hunks() {
        let hunks = diff_lines("a\nb\nc\n", "x\ny\na\nc\n");
        assert_eq!(map_old_line(&hunks, 3), 4);
        assert_eq!(map_old_line(&hunks, 2), 4);
    }
}
