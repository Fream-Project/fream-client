/**
 * Release year of a game, the server sends 0 or nothing when it is unknown
 * @param year: unknown year from the game data
 * @return string | null the year, null when unknown
 */
export function knownYear(year: unknown): string | null {
    const n = Number(year);
    return Number.isInteger(n) && n > 0 ? String(n) : null;
}

/**
 * Release year for display, "-" when unknown
 * @param year: unknown year from the game data
 * @return string year or "-"
 */
export function displayYear(year: unknown): string {
    return knownYear(year) ?? '-';
}
