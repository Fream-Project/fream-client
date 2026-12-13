import { writable } from 'svelte/store';
import { ACTIVE_SERVER_KEY, DEFAULT_SERVER } from '#lib/tauri/scope.ts';
import { getDeviceIdentity, setDeviceName, type DeviceIdentity } from '#lib/tauri/library.ts';

/**
 * Online device of the user
 */
export interface OnlineDeviceInfo {
    deviceId: string;
    deviceName: string;
    platform: string;
    screenWidth: number;
    screenHeight: number;
    installedGameIds: string[];
    runningGameId: string | null;
    activeDownloads: Record<string, number>;
    remotePlayActive: boolean;
    activeStreamSessionId: string | null;
    lastSeen: string;
}

/**
 * SAVE_CONFLICT: Remote Play host -> viewer, the game's saves are in conflict, `payload`: `SaveConflictPayload`.
 * SAVE_CONFLICT_ANSWER: viewer -> host, the decisions, `payload`: `SaveConflictAnswerPayload`.
 */
export type RemoteCommandType =
    | 'DOWNLOAD_GAME'
    | 'START_REMOTE_PLAY'
    | 'STOP_REMOTE_PLAY'
    | 'SAVE_CONFLICT'
    | 'SAVE_CONFLICT_ANSWER';

/**
 * Command for another device
 */
export interface RemoteDeviceCommand {
    commandId?: string;
    sourceDeviceId: string;
    targetDeviceId: string;
    type: RemoteCommandType;
    gameId: string;
    sessionId?: string | null;
    clientWidth?: number;
    clientHeight?: number;
    launchMode?: 'launch' | 'attach';
    bitrateKbps?: number | null;
    /**
     * Remote Play: video codec chosen by the viewer, 'jpeg' default, 'h264' optional
     */
    codec?: 'jpeg' | 'h264' | null;
    /**
     * Remote Play: max, frame rate chosen by the viewer, 0 = unlimited, the game renders at it
     */
    maxFps?: number | null;
    /**
     * Command specific data as JSON text, SAVE_CONFLICT, SAVE_CONFLICT_ANSWER
     */
    payload?: string | null;
}

/**
 * A device the user has used Fream on, backend `/api/devices/known`.
 */
export interface KnownDevice {
    deviceId: string;
    name: string;
    firstSeen: string | null;
    lastSeen: string | null;
    online: boolean;
}

export const localDeviceId = writable<string>('');
export const localDeviceName = writable<string>('');
/**
 * The name was set by the user, else it is the host name
 */
export const localDeviceNameCustom = writable<boolean>(false);
export const onlineAccountDevices = writable<OnlineDeviceInfo[]>([]);
export const otherAccountDevices = writable<OnlineDeviceInfo[]>([]);

let localInstalledGameIds: string[] = [];
let localRunningGameId: string | null = null;
let localActiveDownloads: Record<string, number> = {};
let localRemotePlayActive = false;
let localActiveStreamSessionId: string | null = null;

let heartbeatTimer: ReturnType<typeof setInterval> | null = null;
type CommandHandler = (cmd: RemoteDeviceCommand) => void;
const commandHandlers = new Set<CommandHandler>();

/**
 * Random UUID
 * @return string UUID
 */
export function generateUuidV4(): string {
    if (typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function') {
        return crypto.randomUUID();
    }
    return 'xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx'.replace(/[xy]/g, (c) => {
        const r = (Math.random() * 16) | 0;
        const v = c === 'x' ? r : (r & 0x3) | 0x8;
        return v.toString(16);
    });
}

/**
 * Helper Method: Server URL of the user
 * @return string URL
 */
function getServerUrl(): string {
    return (localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER).replace(/\/$/, '');
}

/**
 * Helper Method: JWT header of the user
 * @return Record<string, string> Header map
 */
function getAuthHeaders(): Record<string, string> {
    const token = localStorage.getItem('authToken') || '';
    const devId = getLocalDeviceId();
    const devName = getLocalDeviceName();
    return {
        'Content-Type': 'application/json',
        'Authorization': `Bearer ${token}`,
        'X-Fream-Device-Id': devId,
        'X-Fream-Device-Name': devName
    };
}

let identity: DeviceIdentity | null = null;
let identityLoading: Promise<DeviceIdentity> | null = null;

/**
 * Helper Method: Takes id and name of this device
 * @param next: DeviceIdentity identity
 */
function applyIdentity(next: DeviceIdentity) {
    identity = next;
    localDeviceId.set(next.id);
    localDeviceName.set(next.name);
    localDeviceNameCustom.set(next.customName);
}

/**
 * Loads this machine's device ID and name from the client, kept in its config folder, the same for every user and
 * server, everything that sends the device ID waits for it once at start
 * @return Promise<DeviceIdentity>
 */
export function ensureLocalDevice(): Promise<DeviceIdentity> {
    if (identity) return Promise.resolve(identity);
    if (!identityLoading) {
        identityLoading = getDeviceIdentity()
            .then((loaded) => {
                applyIdentity(loaded);
                return loaded;
            })
            .finally(() => {
                identityLoading = null;
            });
    }
    return identityLoading;
}

/**
 * This machine's device ID, '' until `ensureLocalDevice` resolved, which the app does at start
 * @return string
 */
export function getLocalDeviceId(): string {
    return identity?.id ?? '';
}

/**
 * Name of this device
 * @return string Name
 */
export function getLocalDeviceName(): string {
    return identity?.name ?? '';
}

/**
 * Sets this machine's name, empty = host name and tells the server
 * @param name: string | null
 */
export async function setLocalDeviceName(name: string | null): Promise<void> {
    applyIdentity(await setDeviceName(name && name.trim() ? name.trim() : null));
    void sendDeviceHeartbeatNow();
}

/**
 * Changes the state sent with the heartbeat
 * @param partial: object changed fields
 */
export function updateLocalDeviceState(partial: {
    installedGameIds?: string[];
    runningGameId?: string | null;
    activeDownloads?: Record<string, number>;
    remotePlayActive?: boolean;
    activeStreamSessionId?: string | null;
}) {
    if (partial.installedGameIds !== undefined) localInstalledGameIds = partial.installedGameIds;
    if (partial.runningGameId !== undefined) localRunningGameId = partial.runningGameId;
    if (partial.activeDownloads !== undefined) localActiveDownloads = partial.activeDownloads;
    if (partial.remotePlayActive !== undefined) localRemotePlayActive = partial.remotePlayActive;
    if (partial.activeStreamSessionId !== undefined) localActiveStreamSessionId = partial.activeStreamSessionId;
    void sendDeviceHeartbeatNow();
}

/**
 * Registers a command handler
 * @param handler: CommandHandler handler
 * @return,  Function to unregister
 */
export function onRemoteDeviceCommand(handler: CommandHandler): () => void {
    commandHandlers.add(handler);
    return () => commandHandlers.delete(handler);
}

/**
 * Sends the heartbeat at once
 */
export async function sendDeviceHeartbeatNow(): Promise<void> {
    const token = localStorage.getItem('authToken');
    if (!token) return;

    await ensureLocalDevice().catch(() => undefined);
    const myDeviceId = getLocalDeviceId();
    const myDeviceName = getLocalDeviceName();
    if (!myDeviceId) return;
    const screenWidth = typeof window !== 'undefined' ? (window.screen?.width || window.innerWidth || 1280) : 1280;
    const screenHeight = typeof window !== 'undefined' ? (window.screen?.height || window.innerHeight || 720) : 720;

    try {
        const res = await fetch(`${getServerUrl()}/api/devices/heartbeat`, {
            method: 'POST',
            headers: getAuthHeaders(),
            body: JSON.stringify({
                deviceId: myDeviceId,
                deviceName: myDeviceName,
                platform: 'linux',
                screenWidth,
                screenHeight,
                installedGameIds: localInstalledGameIds,
                runningGameId: localRunningGameId,
                activeDownloads: localActiveDownloads,
                remotePlayActive: localRemotePlayActive,
                activeStreamSessionId: localActiveStreamSessionId
            })
        });

        if (!res.ok) return;
        const data = await res.json();
        const allDevices: OnlineDeviceInfo[] = Array.isArray(data?.devices) ? data.devices : [];
        onlineAccountDevices.set(allDevices);
        otherAccountDevices.set(allDevices.filter(d => d.deviceId !== myDeviceId));

        const commands: RemoteDeviceCommand[] = Array.isArray(data?.commands) ? data.commands : [];
        for (const cmd of commands) {
            for (const handler of commandHandlers) {
                try {
                    handler(cmd);
                } catch (e) {
                    console.error('Error handling remote device command:', e);
                }
            }
        }
    } catch {}
}

/**
 * Sends a command to another device
 * @param cmd: Omit command
 */
export async function sendRemoteDeviceCommand(cmd: Omit<RemoteDeviceCommand, 'sourceDeviceId'>): Promise<void> {
    await ensureLocalDevice();
    const sourceDeviceId = getLocalDeviceId();
    const res = await fetch(`${getServerUrl()}/api/devices/command`, {
        method: 'POST',
        headers: getAuthHeaders(),
        body: JSON.stringify({
            ...cmd,
            sourceDeviceId
        })
    });
    if (!res.ok) {
        const err = await res.text();
        throw new Error(err || `Failed to send remote command: ${res.status}`);
    }
}

/**
 * Starts the heartbeat
 */
export function startDevicePresenceLoop() {
    void ensureLocalDevice().catch((e) => console.error('Device identity not available:', e));
    void sendDeviceHeartbeatNow();
    if (!heartbeatTimer) {
        heartbeatTimer = setInterval(() => {
            void sendDeviceHeartbeatNow();
        }, 2500);
    }
}

/**
 * Stops the heartbeat
 */
export function stopDevicePresenceLoop() {
    if (heartbeatTimer) {
        clearInterval(heartbeatTimer);
        heartbeatTimer = null;
    }
}

/**
 * All devices the user has used Fream on, also offline ones, most recently seen first
 * @return Promise<KnownDevice[]>
 */
export async function fetchKnownDevices(): Promise<KnownDevice[]> {
    const res = await fetch(`${getServerUrl()}/api/devices/known`, { headers: getAuthHeaders() });
    if (!res.ok) throw new Error(`Failed to load devices: ${res.status}`);
    return res.json();
}

/**
 * Removes a stored device. `deleteSaves`: also its per-device save archives, e.g. emulator settings
 * @return Promise<number> number of deleted save versions
 */
export async function deleteKnownDevice(deviceId: string, deleteSaves: boolean): Promise<number> {
    const res = await fetch(
        `${getServerUrl()}/api/devices/known/${encodeURIComponent(deviceId)}?deleteSaves=${deleteSaves}`,
        { method: 'DELETE', headers: getAuthHeaders() }
    );
    if (!res.ok) throw new Error(`Failed to remove device: ${res.status}`);
    const data = await res.json();
    return typeof data?.deletedSaves === 'number' ? data.deletedSaves : 0;
}
