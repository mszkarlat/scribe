// Copy to the clipboard: OSC 52 to the terminal, plus the platform tool, because multiplexers
// often drop OSC 52. SCRIBE_CLIPBOARD=osc52 skips the tool (the smoke test uses it).
import { spawn, type ChildProcess } from 'node:child_process';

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

/** Pipe `text` into the platform tool. Resolves to null, or to why the tool could not take it. */
export function copyWithTool(text: string, tool = clipboardTool()): Promise<string | null> {
  if (!tool) return Promise.resolve(null);
  return new Promise(resolve => {
    let child: ChildProcess;
    try { child = spawn(tool[0], tool[1], { stdio: ['pipe', 'ignore', 'ignore'] }); }
    catch (err) { resolve(`${tool[0]}: ${(err as Error).message}`); return; }
    child.on('error', (err: NodeJS.ErrnoException) => resolve(err.code === 'ENOENT' ? `${tool[0]} not found` : `${tool[0]}: ${err.message}`));
    child.on('exit', (code, signal) => resolve(code === 0 ? null : `${tool[0]} failed (${signal ?? `status ${code}`})`));
    child.stdin!.on('error', () => {});
    child.stdin!.end(text);
    child.unref();
  });
}
