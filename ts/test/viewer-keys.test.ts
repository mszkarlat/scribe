import { afterEach, describe, expect, it, vi } from 'vitest';
import { parseMarkdown } from '../src/document.js';
import { ESC_HINT, Viewer } from '../src/viewer.js';

// The viewer is driven without `run()`: nothing is painted (paint() is a no-op until it runs),
// and `quit` is spied on to see whether a key would have ended the reader.
const doc = ['# One', '', ...Array.from({ length: 60 }, (_, i) => `Filler paragraph ${i + 1} with a [link](#one).`), '', '## Two', ''].join('\n\n');

function viewer() {
  const v = new Viewer('test.md', parseMarkdown(doc), { mouse: false });
  v.relayout();
  const quit = vi.spyOn(v, 'quit');
  const any = v as unknown as { handle(k: object): void; message: { text: string } | null; mode: string; search: unknown; numberTyped: string; statusBar(): string; openLink(url: string): void };
  const key = (name: string, mods: { ctrl?: boolean; alt?: boolean } = {}) => any.handle({ kind: 'key', name, ...mods });
  const type = (s: string) => { for (const ch of s) key(ch); };
  return { v, quit, any, key, type };
}

afterEach(() => vi.useRealTimers());

describe('Esc never quits', () => {
  it('with nothing to dismiss it stays open and says how to quit', () => {
    vi.useFakeTimers();
    const { quit, any, key } = viewer();
    key('escape');
    expect(quit).not.toHaveBeenCalled();
    expect(any.message?.text).toBe(ESC_HINT);
    expect(ESC_HINT).toBe('press q to quit');
    key('escape');
    expect(quit).not.toHaveBeenCalled();
  });

  it('clears a search first (no hint), and only then shows the hint', () => {
    vi.useFakeTimers();
    const { quit, any, key, type } = viewer();
    key('/'); type('filler'); key('enter');
    expect(any.search).not.toBeNull();
    key('escape');
    expect(any.search).toBeNull();
    expect(any.message?.text).not.toBe(ESC_HINT);
    key('escape');
    expect(any.message?.text).toBe(ESC_HINT);
    expect(quit).not.toHaveBeenCalled();
  });

  it('cancels a partly typed number only, keeping the search', () => {
    vi.useFakeTimers();
    const { quit, any, key, type } = viewer();
    key('/'); type('filler'); key('enter');
    key('4');
    expect(any.numberTyped).toBe('4');
    key('escape');
    expect(any.numberTyped).toBe('');
    expect(any.search).not.toBeNull();
    expect(quit).not.toHaveBeenCalled();
  });

  it('closes the prompt, help, outline and link hints without quitting', () => {
    vi.useFakeTimers();
    const { quit, any, key } = viewer();
    for (const open of ['/', '?', 'o', 'f']) {
      key(open);
      expect(any.mode).not.toBe('normal');
      key('escape');
      expect(any.mode).toBe('normal');
    }
    expect(quit).not.toHaveBeenCalled();
  });
});

describe('q and Ctrl-C quit', () => {
  it('q quits in normal mode', () => {
    const { quit, key } = viewer();
    key('q');
    expect(quit).toHaveBeenCalledTimes(1);
  });

  it('Ctrl-C quits from every mode', () => {
    for (const open of ['', '/', '?', 'o', 'f']) {
      const { quit, key } = viewer();
      if (open) key(open);
      key('c', { ctrl: true });
      expect(quit).toHaveBeenCalledTimes(1);
    }
  });
});

// Phase 6: change markers, jump-to-change mode (`z`) and stepping (`{` / `}`), driven without a terminal.
describe('change markers and jump to change', () => {
  const para = (i: number) => `Paragraph ${i} of the change test.`;
  const base = Array.from({ length: 80 }, (_, i) => para(i)).join('\n\n') + '\n';
  const edit = (src: string, i: number, to: string) => src.replace(para(i), to);
  function cv(source = base) {
    const v = new Viewer('test.md', parseMarkdown(source), { mouse: false, source });
    v.relayout();
    const any = v as unknown as {
      handle(k: object): void; message: { text: string | ((w: number) => string) } | null; mode: string;
      top: number; marks: { rows: Map<number, string>; targets: { first: number; last: number }[] } | null;
      jump: boolean; follow: string; changes: unknown; lines: { text: string }[]; dragging: boolean;
    };
    const key = (name: string) => any.handle({ kind: 'key', name });
    const msg = (w = 60) => { const t = any.message?.text; return typeof t === 'function' ? t(w) : t ?? ''; };
    const rowOf = (s: string) => any.lines.findIndex(l => l.text.includes(s));
    return { v, any, key, msg, rowOf };
  }

  it('first load shows no markers; } says why', () => {
    const { any, key, msg } = cv();
    expect(any.marks).toBeNull();
    key('}');
    expect(msg()).toBe('no changes since the file was opened');
  });

  it('stay put: an edit below the screen is marked, reported as below, and the view does not move', () => {
    vi.useFakeTimers();
    const { v, any, msg, rowOf } = cv();
    const next = edit(base, 50, 'Paragraph fifty, edited.');
    v.update(parseMarkdown(next), next);
    expect(any.top).toBe(0);
    expect([...any.marks!.rows.keys()]).toEqual([rowOf('fifty, edited')]);
    expect(msg()).toMatch(/^updated \d\d:\d\d:\d\d, 1 line changed below$/);
  });

  it('stay put: an edit above the screen keeps the same text at the top and says above', () => {
    vi.useFakeTimers();
    const { v, any, msg, rowOf } = cv();
    any.top = rowOf(para(40));
    const next = 'Inserted at the top.\n\nAnd another one.\n\n' + base;
    v.update(parseMarkdown(next), next);
    expect(any.lines[any.top]!.text).toContain(para(40));
    expect(msg()).toContain('4 lines changed above'); // two paragraphs and their blank lines
  });

  it('jump mode scrolls to the change a third of the way down, and not when it is visible', () => {
    vi.useFakeTimers();
    const { v, any, key, rowOf } = cv();
    key('z');
    expect(any.jump).toBe(true);
    const next = edit(base, 60, 'Paragraph sixty, edited.');
    v.update(parseMarkdown(next), next);
    const row = rowOf('sixty, edited');
    expect(any.top).toBe(row - Math.floor(23 / 3));
    const top = any.top;
    const again = edit(next, 61, 'Paragraph sixty-one, edited.');
    v.update(parseMarkdown(again), again);
    expect(any.top).toBe(top); // already on screen: no move
  });

  it('J and K scroll half a page, as d and u do', () => {
    const { any, key } = cv();
    key('J');
    expect(any.top).toBe(Math.floor(23 / 2));
    key('J');
    key('K');
    expect(any.top).toBe(Math.floor(23 / 2));
    expect(any.jump).toBe(false);
  });

  it('a change flashes the changed rows, then leaves only the margin marker', () => {
    vi.useFakeTimers();
    const { v, any, rowOf } = cv();
    const next = edit(base, 60, 'Paragraph sixty, edited.');
    v.update(parseMarkdown(next), next);
    const flash = '\x1b[30;42m'; // theme.changeFlash: black on green
    const row = (i: number) => (v as unknown as { row(l: object, i: number): string }).row(any.lines[i]!, i);
    const changed = rowOf('sixty, edited');
    expect(row(changed)).toContain(flash);
    expect(row(changed + 2)).not.toContain(flash);
    vi.advanceTimersByTime(1500);
    expect(row(changed)).not.toContain(flash);
    expect(row(changed)).toContain('▎');
  });

  it('jump mode does not yank the view while an overlay or a drag is active', () => {
    vi.useFakeTimers();
    const { v, any, key } = cv();
    key('z');
    key('?');
    const next = edit(base, 60, 'Paragraph sixty, edited.');
    v.update(parseMarkdown(next), next);
    expect(any.top).toBe(0);
    expect(any.marks!.targets).toHaveLength(1); // markers still update
    key('x'); // closes help
    any.dragging = true;
    const again = edit(next, 70, 'Paragraph seventy, edited.');
    v.update(parseMarkdown(again), again);
    expect(any.top).toBe(0);
  });

  it('F and z are mutually exclusive', () => {
    vi.useFakeTimers();
    const { any, key, msg } = cv();
    key('z');
    key('F');
    expect(any.jump).toBe(false);
    expect(any.follow).toBe('on');
    expect(msg()).toBe('follow on, jump to change off');
    key('z');
    expect(any.follow).toBe('off');
    expect(any.jump).toBe(true);
    key('k'); key('F'); key('k'); // follow paused
    expect(any.follow).toBe('paused');
    key('z');
    expect(any.follow).toBe('off');
  });

  it('{ and } step between changes with wrap-around', () => {
    vi.useFakeTimers();
    const { v, any, key, msg, rowOf } = cv();
    const next = edit(edit(base, 30, 'Paragraph thirty, edited.'), 70, 'Paragraph seventy, edited.');
    v.update(parseMarkdown(next), next);
    expect(any.marks!.targets).toHaveLength(2);
    key('}');
    expect(msg()).toBe('change 1/2');
    expect(any.top).toBe(rowOf('thirty, edited') - 7);
    key('}');
    expect(msg()).toBe('change 2/2');
    key('}');
    expect(msg()).toBe('change 1/2, wrapped to the top');
    key('{');
    expect(msg()).toBe('change 2/2, wrapped to the bottom');
    expect(any.lines.slice(any.top, any.top + 23).some(l => l.text.includes('seventy, edited'))).toBe(true);
  });

  it('Esc order: number, then selection or search, then markers, then the hint', () => {
    vi.useFakeTimers();
    const { v, any, key, msg } = cv();
    const next = edit(base, 1, 'Paragraph one, edited.');
    v.update(parseMarkdown(next), next);
    key('/'); for (const ch of 'paragraph') key(ch); key('enter');
    key('1');
    key('escape'); // the number
    expect((any as unknown as { search: unknown }).search).not.toBeNull();
    expect(any.marks).not.toBeNull();
    key('escape'); // the search
    expect((any as unknown as { search: unknown }).search).toBeNull();
    expect(any.marks).not.toBeNull();
    key('escape'); // the markers
    expect(any.marks).toBeNull();
    expect(msg()).not.toBe(ESC_HINT);
    key('escape');
    expect(msg()).toBe(ESC_HINT);
    key('}');
    expect(msg()).toContain('cleared');
  });

  it('identical content keeps the markers and says no changes', () => {
    vi.useFakeTimers();
    const { v, any, msg } = cv();
    const next = edit(base, 5, 'Paragraph five, edited.');
    v.update(parseMarkdown(next), next);
    const before = [...any.marks!.rows];
    v.update(parseMarkdown(next), next);
    expect([...any.marks!.rows]).toEqual(before);
    expect(msg()).toMatch(/, no changes$/);
  });

  it('successive writes: markers show the difference from the last rendered content', () => {
    vi.useFakeTimers();
    const { v, any, rowOf } = cv();
    const one = edit(base, 5, 'Paragraph five, edited.');
    v.update(parseMarkdown(one), one);
    const two = edit(one, 9, 'Paragraph nine, edited.');
    v.update(parseMarkdown(two), two);
    expect([...any.marks!.rows.keys()]).toEqual([rowOf('nine, edited')]);
  });

  it('markers follow a re-layout (resize, w): recomputed from source lines', () => {
    vi.useFakeTimers();
    const { v, any, key, rowOf } = cv();
    const next = edit(base, 20, 'Paragraph twenty, edited.');
    v.update(parseMarkdown(next), next);
    key('w');
    expect([...any.marks!.rows.keys()]).toEqual([rowOf('twenty, edited')]);
  });

  it('r diffs against what is shown and marks the change', async () => {
    vi.useFakeTimers();
    const next = edit(base, 3, 'Paragraph three, reloaded.');
    const v = new Viewer('test.md', parseMarkdown(base), { mouse: false, source: base, reload: async () => ({ tree: parseMarkdown(next), source: next }) });
    v.relayout();
    const any = v as unknown as { handle(k: object): void; marks: { targets: unknown[] } | null; message: { text: string | ((w: number) => string) } | null };
    any.handle({ kind: 'key', name: 'r' });
    await vi.waitFor(() => expect(any.marks?.targets).toHaveLength(1));
    const t = any.message!.text;
    expect(typeof t === 'function' ? t(60) : t).toBe('reloaded, 1 line changed');
  });
});

// Review fix (2026-10-16): link targets and anchors are quoted in status messages without being
// sanitised, so a crafted link could send OSC 52 (set clipboard) or any other sequence to the terminal.
describe('status messages from document content', () => {
  const OSC = '\x1b]52;c;aGk=\x07';
  it('strips control characters from a message before it reaches the terminal', () => {
    vi.useFakeTimers();
    const { v, any } = viewer();
    v.notify(`no heading for #${OSC}x`);
    const bar = any.statusBar();
    expect(bar).not.toMatch(/\x1b\]/); // no OSC introducer survives
    expect(bar).not.toContain('\x07');
    expect(bar).toContain('no heading for #');
  });
  it('shows a crafted in-page link target without its escapes', () => {
    vi.useFakeTimers();
    const { any } = viewer();
    any.openLink('#%1b]52;c;aGk=%07nowhere');
    expect(any.message?.text).toContain(OSC); // the target is quoted as written…
    expect(any.statusBar()).not.toMatch(/\x1b\]|\x07/); // …but drawn without the control characters
  });
  it('resolves repeated headings by their numbered anchors', () => {
    vi.useFakeTimers();
    const { any } = viewer();
    any.openLink('#two');
    expect(any.message).toBeNull();
    any.openLink('#two-1');
    expect(any.message?.text).toBe('no heading for #two-1');
  });
});

describe('c copies the whole file', () => {
  it('copies the source as on disk (not the rendered text) and says so; C no longer toggles jump mode', () => {
    vi.useFakeTimers();
    vi.stubEnv('SCRIBE_CLIPBOARD', 'osc52'); // never the real clipboard tool
    const source = '# Title\n\nSome *emphasis* here.\n';
    const v = new Viewer('test.md', parseMarkdown(source), { mouse: false, source });
    v.relayout();
    const any = v as unknown as { handle(k: object): void; message: { text: string } | null; screen: { write(s: string): void }; jump: boolean };
    const written: string[] = [];
    vi.spyOn(any.screen, 'write').mockImplementation(s => { written.push(s); });
    any.handle({ kind: 'key', name: 'c' });
    expect(written.join('')).toContain(Buffer.from(source).toString('base64'));
    expect(any.message?.text).toBe(`copied the whole file, ${source.length} characters`);
    any.handle({ kind: 'key', name: 'C' });
    expect(any.jump).toBe(false);
    vi.unstubAllEnvs();
  });

  it('has nothing to copy for a notice', () => {
    vi.useFakeTimers();
    const v = new Viewer(null, parseMarkdown('*pick a file*'), { mouse: false });
    v.relayout();
    const any = v as unknown as { handle(k: object): void; message: { text: string } | null };
    any.handle({ kind: 'key', name: 'c' });
    expect(any.message?.text).toBe('nothing to copy');
  });
});
