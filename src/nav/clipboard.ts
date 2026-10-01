// Copy to the clipboard: OSC 52 to the terminal, plus the platform tool, because multiplexers
// often drop OSC 52. SCRIBE_CLIPBOARD=osc52 skips the tool (the smoke test uses it).
import { spawn } from 'node:child_process';

/** OSC 52 set-clipboard sequence. */
export function osc52(text: string): string {
  return `\x1b]52;c;${Buffer.from(text, 'utf8').toString('base64')}\x07`;
}

/** The platform clipboard command, or null. */
export function clipboardTool(env: NodeJS.ProcessEnv = process.env, platform = process.platform): [string, string[]] | null {
  if (env['SCRIBE_CLIPBOARD'] === 'osc52') return null;
  if (platform === 'darwin') return ['pbcopy', []];
  if (platform === 'linux') {
    if (env['WAYLAND_DISPLAY']) return ['wl-copy', []];
    if (env['DISPLAY']) return ['xclip', ['-selection', 'clipboard']];
  }
  return null;
}

/** Pipe `text` into the platform tool. Missing tools and failures are ignored. */
export function copyWithTool(text: string): void {
  const tool = clipboardTool();
  if (!tool) return;
  try {
    const child = spawn(tool[0], tool[1], { stdio: ['pipe', 'ignore', 'ignore'] });
    child.on('error', () => {});
    child.stdin.on('error', () => {});
    child.stdin.end(text);
    child.unref();
  } catch { /* not installed */ }
}
