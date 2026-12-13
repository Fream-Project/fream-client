const KB = 1024;
const MB = KB * 1024;
const GB = MB * 1024;

/**
 * Bytes to readable Rate
 */
export function formatSpeed(bytesPerSecond: number): string {
    const value = Math.max(0, bytesPerSecond || 0);
    if (value >= GB) return (value / GB).toFixed(1) + ' GB/s';
    if (value >= MB) return (value / MB).toFixed(1) + ' MB/s';
    if (value >= KB) return (value / KB).toFixed(1) + ' KB/s';
    return value.toFixed(0) + ' B/s';
}

/**
 * Speed Seconds to readable Time
 */
export function formatDuration(seconds: number): string {
    const total = Math.max(0, Math.floor(seconds || 0));
    const hours = Math.floor(total / 3600);
    const minutes = Math.floor((total % 3600) / 60);
    const rest = total % 60;

    if (hours > 0) return `${hours}h ${minutes}m`;
    if (minutes > 0) return `${minutes}m ${rest}s`;
    return `${rest}s`;
}

/**
 * MB TO GB
 */
export function formatGB(megabytes: number): string {
    return ((megabytes || 0) / 1024).toFixed(1) + ' GB';
}
