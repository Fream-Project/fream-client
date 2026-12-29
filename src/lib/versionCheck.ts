/**
 * Overall version of client and backend: the first two parts, "0.7" of "0.7.1". The last part counts local fixes and
 * may differ, a different overall version means client and backend may not work together
 */

/**
 * How the client stands to the backend
 */
export type VersionMismatch = 'outdated' | 'newer';

/**
 * Overall version of a version text
 * @param version: string e.g. "0.7.1" or "0.8.0-rc.1"
 * @return string | null e.g. "0.7", null when unreadable
 */
export function overallVersion(version: string | null | undefined): string | null {
    const m = /^\s*v?(\d+)\.(\d+)(?:\.\d+)?(?:[-+].*)?\s*$/.exec(version ?? '');
    return m ? `${Number(m[1])}.${Number(m[2])}` : null;
}

/**
 * Compares the overall versions of client and backend
 * @param client: string version of the client
 * @param backend: string version of the backend
 * @return VersionMismatch | null null when equal or one of them is unreadable
 */
export function compareOverall(client: string | null | undefined, backend: string | null | undefined): VersionMismatch | null {
    const c = overallVersion(client);
    const b = overallVersion(backend);
    if (!c || !b || c === b) return null;
    const [cMajor, cMinor] = c.split('.').map(Number);
    const [bMajor, bMinor] = b.split('.').map(Number);
    return cMajor < bMajor || (cMajor === bMajor && cMinor < bMinor) ? 'outdated' : 'newer';
}

/**
 * Version of a backend from GET /api/info
 * @param server: string server URL without trailing slash
 * @return Promise<string | null> version, null when the server does not answer or sends none
 */
export async function fetchBackendVersion(server: string): Promise<string | null> {
    try {
        const res = await fetch(`${server}/api/info`, { signal: AbortSignal.timeout(5000) });
        if (!res.ok) return null;
        const info = await res.json();
        return typeof info?.version === 'string' ? info.version : null;
    } catch {
        return null;
    }
}
