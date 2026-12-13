// Stand-in for `@tauri-apps/api/core` in the viewer harness: records every command the stream client sends
const w = window as any;
w.__invokes = w.__invokes || [];
/**
 * Fake Tauri invoke
 * @param cmd: string command
 * @param args: unknown arguments
 * @return Promise<unknown> Fake result
 */
export async function invoke(cmd: string, args?: unknown): Promise<unknown> {
    w.__invokes.push({ cmd, args, at: performance.now() });
    return null;
}
