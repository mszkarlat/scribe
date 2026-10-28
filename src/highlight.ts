// Syntax highlighting through shiki, mapped onto the terminal's 16-colour palette.
//
// The trick: a TextMate theme whose "colours" are sentinels of the form #01FFCC, where FF is a
// flag byte (bit 0 = dim) and CC is a palette index (0xFF = default colour). shiki does the
// scope matching; we decode the sentinel into a Style. Languages are loaded on demand.
import { createHighlighterCore, type HighlighterCore, type ThemeRegistrationRaw } from 'shiki/core';
import { createOnigurumaEngine } from 'shiki/engine/oniguruma';
import { bundledLanguages, bundledLanguagesInfo } from 'shiki/langs';
import { seg, type Segment, type Style, PLAIN } from './style/text.js';
import { codeColors } from './style/theme.js';

const THEME_NAME = 'scribe-terminal';

function sentinel(style: Style): string {
  const flags = style.dim ? 1 : 0;
  const idx = style.fg ?? 0xff;
  return `#01${flags.toString(16).padStart(2, '0')}${idx.toString(16).padStart(2, '0')}`;
}

function decode(color: string | undefined, fontStyle: number | undefined): Style {
  const s: Style = {};
  if (color && color.length === 7 && color.slice(0, 3).toLowerCase() === '#01') {
    const flags = parseInt(color.slice(3, 5), 16);
    const idx = parseInt(color.slice(5, 7), 16);
    if (flags & 1) s.dim = true;
    if (idx !== 0xff) s.fg = idx;
  }
  if (fontStyle) {
    if (fontStyle & 1) s.italic = true;
    if (fontStyle & 2) s.bold = true;
    if (fontStyle & 4) s.underline = true;
    if (fontStyle & 8) s.strike = true;
  }
  return s;
}

function rule(scope: string | string[], style: Style, fontStyle?: string) {
  return { scope, settings: { foreground: sentinel(style), ...(fontStyle ? { fontStyle } : {}) } };
}

// shiki reads the rules from `settings` when present and ignores `tokenColors`, so both carry them.
const TOKEN_RULES = [
    rule(['comment', 'punctuation.definition.comment'], codeColors.comment),
    rule(['keyword', 'storage', 'storage.type', 'storage.modifier', 'variable.language', 'keyword.control'], codeColors.keyword),
    rule(['keyword.operator', 'keyword.operator.assignment', 'keyword.operator.arithmetic', 'keyword.operator.comparison', 'keyword.operator.logical'], codeColors.variable),
    rule(['string', 'punctuation.definition.string', 'markup.inline.raw', 'markup.raw'], codeColors.string),
    rule(['string.regexp'], codeColors.constant),
    rule(['constant.numeric'], codeColors.number),
    rule(['constant.language', 'constant.character', 'constant.character.escape', 'constant.other', 'support.constant'], codeColors.constant),
    rule(['entity.name.function', 'support.function', 'meta.function-call entity.name', 'entity.name.function.member'], codeColors.function),
    rule(['entity.name.type', 'entity.name.class', 'entity.name.namespace', 'entity.other.inherited-class', 'support.type', 'support.class', 'entity.name.type.class'], codeColors.type),
    rule(['entity.name.tag', 'punctuation.definition.tag'], codeColors.tag),
    rule(['entity.other.attribute-name'], codeColors.attribute),
    rule(['invalid', 'invalid.illegal'], codeColors.invalid),
    rule(['markup.heading', 'entity.name.section'], codeColors.markupHeading, 'bold'),
    rule(['markup.bold'], codeColors.markupBold, 'bold'),
    rule(['markup.italic'], codeColors.markupItalic, 'italic'),
    rule(['markup.underline.link', 'string.other.link'], codeColors.function, 'underline'),
    rule(['markup.inserted'], codeColors.string),
    rule(['markup.deleted'], codeColors.invalid),
    rule(['variable.parameter', 'variable.other', 'variable'], codeColors.variable),
    rule(['support.type.property-name', 'meta.object-literal.key', 'entity.name.tag.yaml'], codeColors.function),
];

const sentinelTheme: ThemeRegistrationRaw = {
  name: THEME_NAME,
  type: 'dark',
  fg: sentinel(PLAIN),
  bg: '#000000',
  settings: TOKEN_RULES,
  tokenColors: TOKEN_RULES,
  colors: { 'editor.foreground': sentinel(PLAIN), 'editor.background': '#000000' },
};

/** shiki's language id for a lowercase name or alias (`yml`, `py`, `make`), or null if shiki has no such language. */
export function languageId(name: string): string | null {
  for (const info of bundledLanguagesInfo) {
    if (info.id === name || info.aliases?.includes(name)) return info.id;
  }
  return null;
}

export type HighlightFn = (code: string, lang: string) => Segment[][] | null;

/** Blocks kept in the token cache; a document rarely has more, and a resize re-highlights all of them. */
const CACHE_BLOCKS = 1024;
/**
 * Highlighting runs on the UI thread and TextMate grammars are super-linear on some input (one
 * 100 KB line of `a a a` took 85 s in java), so big blocks and long lines are shown plain, and
 * shiki stops working on a line after this many milliseconds (its own default; past the limit the
 * rest of the line is plain, so the limit is a backstop: the line cap is what bounds crafted input).
 */
// 128 KB since the WASM engine (2026-10-28): a 108 KB TypeScript file takes about 200 ms.
export const MAX_HIGHLIGHT_CHARS = 128 * 1024;
const MAX_LINE_CHARS = 2000;
const LINE_TIME_MS = 500;

export class Highlighter {
  private core: HighlighterCore | null = null;
  private loading = new Map<string, Promise<void>>();
  // Tokens do not depend on the width, yet every re-layout (resize, `w`, a diagram arriving, a
  // file change) renders every block again: a 5,000-line document spent twice as long highlighting
  // as laying out. Keyed by language and code, oldest entry dropped first.
  private readonly cache = new Map<string, Segment[][]>();

  /** Import shiki and register the sentinel theme. Cheap (~40 ms with the WASM engine), no languages yet. */
  async init(): Promise<void> {
    if (this.core) return;
    this.core = await createHighlighterCore({
      themes: [sentinelTheme],
      langs: [],
      // Oniguruma, the regex engine TextMate grammars are written for, compiled to WASM: 3 to 4
      // times faster than the JavaScript engine on the TypeScript grammar (45 KB: 970 ms to 245 ms).
      engine: createOnigurumaEngine(import('shiki/wasm')),
    });
  }

  /** Canonical shiki language id for a fence info string, or null if unknown/plain. */
  resolve(lang: string | null | undefined): string | null {
    if (!lang) return null;
    const name = lang.trim().split(/[\s{,]/)[0]!.toLowerCase();
    if (!name || name === 'text' || name === 'txt' || name === 'plain' || name === 'plaintext') return null;
    return languageId(name);
  }

  isLoaded(id: string): boolean {
    return !!this.core && this.core.getLoadedLanguages().includes(id);
  }

  /** Load the given language ids. Resolves true if anything new was loaded. */
  async ensure(ids: Iterable<string>): Promise<boolean> {
    await this.init();
    const core = this.core!;
    let loadedAny = false;
    const waits: Promise<void>[] = [];
    for (const id of new Set(ids)) {
      if (this.isLoaded(id)) continue;
      let p = this.loading.get(id);
      if (!p) {
        const importer = (bundledLanguages as Record<string, () => Promise<unknown>>)[id];
        if (!importer) continue;
        // A grammar's first use compiles its regexes (about 50 ms, more under load), which would
        // otherwise land inside a paint and could trip shiki's per-line time limit on a real line.
        p = core.loadLanguage(importer as never).then(() => { loadedAny = true; this.warm(id); }).catch(() => undefined)
          .finally(() => this.loading.delete(id));
        this.loading.set(id, p);
      }
      waits.push(p);
    }
    await Promise.all(waits);
    return loadedAny;
  }

  private warm(id: string): void {
    try { this.core?.codeToTokensBase('x', { lang: id, theme: THEME_NAME }); } catch { /* the real call reports */ }
  }

  /** Highlight `code` in language `lang` (a fence info string). Null if not highlightable yet, or too big to try. */
  highlight: HighlightFn = (code, lang) => {
    const id = this.resolve(lang);
    if (!id || !this.core || !this.isLoaded(id) || code.length > MAX_HIGHLIGHT_CHARS) return null;
    const key = `${id}\0${code}`;
    const hit = this.cache.get(key);
    if (hit) { this.cache.delete(key); this.cache.set(key, hit); return hit; } // most recently used last
    try {
      const lines = this.core.codeToTokensBase(code, { lang: id, theme: THEME_NAME, tokenizeMaxLineLength: MAX_LINE_CHARS, tokenizeTimeLimit: LINE_TIME_MS });
      const segs = lines.map(toks => toks.map(t => seg(t.content, decode(t.color, t.fontStyle))));
      if (this.cache.size >= CACHE_BLOCKS) this.cache.delete(this.cache.keys().next().value!);
      this.cache.set(key, segs);
      return segs;
    } catch {
      return null;
    }
  };
}
