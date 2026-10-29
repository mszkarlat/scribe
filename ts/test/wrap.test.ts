import { describe, expect, it } from 'vitest';
import { seg, PLAIN } from '../src/style/text.js';
import { segmentsText } from './helpers.js';
import { wrapSegments } from '../src/layout/wrap.js';
import { splitByWidth } from '../src/style/text.js';

const text = (lines: ReturnType<typeof wrapSegments>) => lines.map(segmentsText);

describe('wrapSegments', () => {
  it('wraps at word boundaries and drops leading spaces', () => {
    expect(text(wrapSegments([seg('the quick brown fox jumps', PLAIN)], 10))).toEqual(['the quick', 'brown fox', 'jumps']);
  });
  it('keeps a word that spans styled segments together', () => {
    expect(text(wrapSegments([seg('ab', PLAIN), seg('cd', { bold: true }), seg(' ef', PLAIN)], 4))).toEqual(['abcd', 'ef']);
  });
  it('hard-breaks words wider than the width', () => {
    expect(text(wrapSegments([seg('abcdefghij', PLAIN)], 4))).toEqual(['abcd', 'efgh', 'ij']);
  });
  it('honours explicit newlines', () => {
    expect(text(wrapSegments([seg('a\nb', PLAIN)], 10))).toEqual(['a', 'b']);
  });
  it('is width-aware for wide characters', () => {
    expect(text(wrapSegments([seg('日本語 テキスト', PLAIN)], 8))).toEqual(['日本語', 'テキスト']);
  });
  it('splitByWidth preserves every character', () => {
    expect(text(splitByWidth([seg('  a b  c', PLAIN)], 3))).toEqual(['  a', ' b ', ' c']);
  });
});
