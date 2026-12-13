import type { GameData } from '#lib/types.ts';

/**
 * A platform games of a list have, the native platform of the game, set by the admin
 */
export interface PlatformOption {
    id: string;
    name: string;
}

/**
 * The platforms the games of a list have, sorted by name, games without a platform add nothing
 */
export function platformOptions(games: GameData[]): PlatformOption[] {
    const byId = new Map<string, string>();
    for (const g of games) {
        if (g.platformId && g.platformName && !byId.has(g.platformId)) byId.set(g.platformId, g.platformName);
    }
    return [...byId.entries()]
        .map(([id, name]) => ({ id, name }))
        .sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
}

/**
 * Whether the game has one of the chosen platforms, nothing chosen means every game
 */
export function matchesPlatforms(game: GameData, chosen: string[]): boolean {
    return chosen.length === 0 || (!!game.platformId && chosen.includes(game.platformId));
}

const HOST_OS_NAMES: Record<string, string> = { LINUX: 'Linux', WINDOWS: 'Windows', MAC_OS: 'macOS', CUSTOM: 'Custom' };

/**
 * Readable name of the system an executor runs on, hostOs of the server
 */
export function hostOsName(hostOs: string | null | undefined): string {
    if (!hostOs) return '';
    return HOST_OS_NAMES[hostOs.toUpperCase()] ?? hostOs;
}
