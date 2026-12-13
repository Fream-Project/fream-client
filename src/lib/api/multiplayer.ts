import { invoke } from '@tauri-apps/api/core';
import { ACTIVE_SERVER_KEY, DEFAULT_SERVER } from '#lib/tauri/scope.ts';

/**
 * Lobby as the server sends it
 */
export interface VirtualNetwork {
    id: string;
    name: string;
    hostId: string;
    baseIp: string;
    subnetMask: string;
    createdAt: string;
}

/**
 * Member of a lobby
 */
export interface NetworkMember {
    memberId: string;
    userId: string;
    virtualIpAddress: string;
    virtualMacAddress: string;
    joinedAt: string;
    /**
     * The member's lobby rights, call.voice, call.screenshare, remoteplay.host, remoteplay.join
     */
    permissions?: string[];
}

/**
 * Connection state of a peer
 */
export interface PeerInfo {
    userId: string;
    virtualIp: string;
    virtualMac: string;
    endpoint: string | null;
    connected: boolean;
    relayed: boolean;
    /**
     * The peer is in the lobby's virtual LAN right now, signaling presence or traffic
     */
    online: boolean;
    inVoice: boolean;
    isMuted: boolean;
    isDeafened: boolean;
    isSpeaking: boolean;
    isStreaming: boolean;
}

/**
 * Result of a peer ping
 */
export interface PingResultEvent {
    targetUserId: string;
    running: boolean;
    samplesSent: number;
    samplesReceived: number;
    lastMs: number | null;
    avgMs: number | null;
    minMs: number | null;
    maxMs: number | null;
}

/**
 * Voice chat settings
 */
export interface VoiceConfig {
    inVoice: boolean;
    muted: boolean;
    deafened: boolean;
    noiseSuppression: boolean;
    volumeGate: number;
    inputVolume: number;
    inputDevice: string | null;
    outputDevice: string | null;
}

/**
 * Audio device for a picker
 */
export interface AudioDeviceOption {
    id: string;
    label: string;
}

/**
 * Input and output devices
 */
export interface AudioDevices {
    inputs: AudioDeviceOption[];
    outputs: AudioDeviceOption[];
}

export type PeerInputMode = 'off' | 'controller' | 'keyboard';

/**
 * Screen or window that can be shared
 */
export interface ShareableSource {
    id: string;
    title: string;
    kind: string;
    pid: number | null;
}

/**
 * Sender id of the streamer's OWN frames on the local viewer WebSocket, preview while screen sharing, the Remote Play
 * host's "watch the stream here" window. Must match `LOCAL_PREVIEW_ID` in Rust
 */
export const LOCAL_PREVIEW_ID = 'local-preview';

/**
 * State of the own stream and the watched one
 */
export interface StreamConfig {
    active: boolean;
    sourceId: string | null;
    sourceTitle: string | null;
    audioSourceId?: string | null;
    bitrateKbps: number;
    audioVolume: number;
    peerInputModes: Record<string, PeerInputMode>;
    peerMouseEnabled: Record<string, boolean>;
    watchingPeerId: string | null;
    watchingVolume: number;
    /**
     * Port of the local viewer WebSocket
     */
    wsPort?: number;
    /**
     * Screen sharing: codec chosen by the streamer, what really runs
     */
    codec?: 'jpeg' | 'h264';
    /**
     * Screen sharing, MJPEG: fixed JPEG quality, null = derived from the bitrate
     */
    jpegQuality?: number | null;
    /**
     * Screen sharing: player, 0-based, 0 = the streamer, viewers 1+ assigned to a viewer controller `"<peer>:<pad>"`.
     */
    padPlayers?: Record<string, number>;
    /**
     * Screen sharing, H.264: constant quality, QP, 0 = bitrate mode
     */
    h264Qp?: number;
    /**
     * Screen sharing, MJPEG: full colour resolution, 4:4:4
     */
    chroma444?: boolean;
    /**
     * Screen sharing: frame rate limit, 0 = unlimited
     */
    maxFps?: number;
    /**
     * Screen sharing: resolution cap, `full` or `<w>x<h>`.
     */
    maxRes?: string;
}

/**
 * Screen sharing: a viewer controller and the player it controls
 */
export interface StreamControllerInfo {
    peerId: string;
    padId: number;
    /**
     * 0-based player number
     */
    player: number;
    /**
     * Assigned by the streamer, false = automatic
     */
    manual: boolean;
}

/**
 * Input of a viewer sent to the host
 */
export interface RemoteInputPayload {
    keys: string[];
    buttons: number;
    lx: number;
    ly: number;
    rx: number;
    ry: number;
    lt: number;
    rt: number;
    mouseDx?: number;
    mouseDy?: number;
    mouseWheel?: number;
    mouseButtons?: number;
}

/**
 * Frame event of a stream
 */
export interface StreamFrameEvent {
    senderId: string;
    dataUrl: string;
}

/**
 * State of the virtual LAN
 */
export interface MultiplayerStatus {
    tapExists: boolean;
    activeNetworkId: string | null;
    virtualIp: string | null;
    virtualMac: string | null;
    localUdpPort: number | null;
    /**
     * Own addresses offered for P2P, `ip:port`: LAN addresses and the public one from STUN
     */
    ownCandidates: string[];
    peers: PeerInfo[];
    voice: VoiceConfig;
    stream: StreamConfig;
}

/**
 * A game invite in a chat message: how to join the inviter's session in a game, see `multiplayer::game_bridge`.
 */
export interface GameInvitePayload {
    networkId: string;
    lobbyName: string;
    gameId: string;
    gameTitle: string;
    /**
     * Opaque join token of the inviter's emulator, Fream only carries it to the invitee's emulator
     */
    joinToken: string;
    hostUserId: string;
}

export const LOBBY_INVITE_PREFIX = '[FREAM_LOBBY_INVITE:';
export const GAME_INVITE_PREFIX = '[FREAM_GAME_INVITE:';

/**
 * Chat text of a lobby invite
 * @param networkId: string lobby id
 * @param lobbyName: string lobby name
 * @return string Invite text
 */
export function buildLobbyInviteText(networkId: string, lobbyName: string): string {
    return `${LOBBY_INVITE_PREFIX}${networkId}:${lobbyName}]`;
}

/**
 * Lobby invite from a chat text
 * @param text: string message text
 * @return object Lobby id and name, null if no invite
 */
export function parseLobbyInviteText(text: string): { networkId: string; lobbyName: string } | null {
    if (!text || !text.startsWith(LOBBY_INVITE_PREFIX) || !text.endsWith(']')) {
        return null;
    }
    const inner = text.slice(LOBBY_INVITE_PREFIX.length, -1);
    const colonIdx = inner.indexOf(':');
    if (colonIdx === -1) return null;
    return {
        networkId: inner.slice(0, colonIdx),
        lobbyName: inner.slice(colonIdx + 1)
    };
}

/**
 * Pings a peer, result comes as event
 * @param targetUserId: string user to ping
 */
export async function pingMultiplayerPeer(targetUserId: string): Promise<void> {
    return invoke<void>('ping_multiplayer_peer', { targetUserId });
}

/**
 * Helper Method: JWT header of the user
 * @return Record<string, string> Header map
 */
function getAuthHeaders(): Record<string, string> {
    const token = localStorage.getItem('authToken') || '';
    return {
        'Content-Type': 'application/json',
        'Authorization': `Bearer ${token}`
    };
}

/**
 * Helper Method: Server URL of the user
 * @return string URL
 */
function getServerUrl(): string {
    return (localStorage.getItem(ACTIVE_SERVER_KEY) || DEFAULT_SERVER).replace(/\/$/, '');
}

/**
 * Lobbies of the user
 * @return Promise<VirtualNetwork[]> Lobbies
 */
export async function fetchUserNetworks(): Promise<VirtualNetwork[]> {
    const res = await fetch(`${getServerUrl()}/api/multiplayer/networks`, {
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to fetch multiplayer networks: ${res.status}`);
    return res.json();
}

/**
 * Creates a lobby
 * @param name: string lobby name
 * @return Promise<VirtualNetwork> New lobby
 */
export async function createNetwork(name: string): Promise<VirtualNetwork> {
    const res = await fetch(`${getServerUrl()}/api/multiplayer/network/create`, {
        method: 'POST',
        headers: getAuthHeaders(),
        body: JSON.stringify({ name, invitedUserIds: [] })
    });
    if (!res.ok) {
        const err = await res.text();
        throw new Error(err || `Failed to create network: ${res.status}`);
    }
    return res.json();
}

/**
 * Joins a lobby
 * @param networkId: string lobby id
 * @return Promise<NetworkMember> Own membership
 */
export async function joinNetwork(networkId: string): Promise<NetworkMember> {
    const res = await fetch(`${getServerUrl()}/api/multiplayer/network/join?networkId=${encodeURIComponent(networkId)}`, {
        method: 'POST',
        headers: getAuthHeaders()
    });
    if (!res.ok) {
        const err = await res.text();
        throw new Error(err || `Failed to join network: ${res.status}`);
    }
    return res.json();
}

/**
 * Leaves a lobby
 * @param networkId: string lobby id
 */
export async function leaveNetwork(networkId: string): Promise<void> {
    const res = await fetch(`${getServerUrl()}/api/multiplayer/network/leave?networkId=${encodeURIComponent(networkId)}`, {
        method: 'POST',
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to leave network: ${res.status}`);
}

/**
 * Members of a lobby
 * @param networkId: string lobby id
 * @return Promise<NetworkMember[]> Members
 */
export async function fetchNetworkMembers(networkId: string): Promise<NetworkMember[]> {
    const res = await fetch(`${getServerUrl()}/api/multiplayer/network/members?networkId=${encodeURIComponent(networkId)}`, {
        headers: getAuthHeaders()
    });
    if (!res.ok) throw new Error(`Failed to fetch network members: ${res.status}`);
    return res.json();
}

// Tauri Rust Commands

/**
 * Creates the TAP interface if missing
 * @return Promise<boolean> true when ready
 */
export async function ensureTapInterface(): Promise<boolean> {
    return invoke<boolean>('ensure_multiplayer_tap');
}

/**
 * State of the virtual LAN
 * @return Promise<MultiplayerStatus> Status
 */
export async function getMultiplayerStatus(): Promise<MultiplayerStatus> {
    return invoke<MultiplayerStatus>('get_multiplayer_status');
}

/**
 * The connect in progress of this window: a second request for the same lobby / address joins it
 */
let connectInFlight: { key: string; promise: Promise<MultiplayerStatus> } | null = null;

/**
 * Connects to the virtual LAN of a lobby
 * @param networkId: string lobby id
 * @param userId: string own user
 * @param virtualIp: string own virtual IP
 * @param virtualMac: string own virtual MAC
 * @param members: NetworkMember[] lobby members
 * @return Promise<MultiplayerStatus> Status
 */
export async function connectToVirtualLan(
    networkId: string,
    userId: string,
    virtualIp: string,
    virtualMac: string,
    members: NetworkMember[]
): Promise<MultiplayerStatus> {
    const key = `${networkId}|${userId}|${virtualIp}|${virtualMac}`;
    if (connectInFlight?.key === key) return connectInFlight.promise;
    const promise = startVirtualLan(networkId, userId, virtualIp, virtualMac, members);
    connectInFlight = { key, promise };
    try {
        return await promise;
    } finally {
        if (connectInFlight?.promise === promise) connectInFlight = null;
    }
}

/**
 * Helper Method: Starts the virtual LAN in the backend
 * @param networkId: string lobby id
 * @param userId: string own user
 * @param virtualIp: string own virtual IP
 * @param virtualMac: string own virtual MAC
 * @param members: NetworkMember[] lobby members
 * @return Promise<MultiplayerStatus> Status
 */
async function startVirtualLan(
    networkId: string,
    userId: string,
    virtualIp: string,
    virtualMac: string,
    members: NetworkMember[]
): Promise<MultiplayerStatus> {
    // The lobby's subnet is set by the server, admin setting, so it is always read fresh
    const network = (await fetchUserNetworks()).find((n) => n.id === networkId);
    if (!network) throw new Error(`Lobby ${networkId} not found`);
    return invoke<MultiplayerStatus>('start_multiplayer_session', {
        serverUrl: getServerUrl(),
        jwt: localStorage.getItem('authToken') || '',
        userId,
        networkId,
        virtualIp,
        virtualMac,
        baseIp: network.baseIp,
        subnetMask: network.subnetMask,
        members
    });
}

/**
 * Prefix length of a dotted netmask, `255.255.255.0` -> 24
 * @param mask: string
 * @return number
 */
export function netmaskPrefix(mask: string): number {
    return mask
        .split('.')
        .map((o) => Number(o) >>> 0)
        .reduce((bits, octet) => bits + ((octet & 0xff).toString(2).match(/1/g)?.length ?? 0), 0);
}

/**
 * Members a lobby subnet can hold, the first host address and the broadcast address are not handed out
 * @param mask: string
 * @return number
 */
export function lobbyCapacity(mask: string): number {
    return Math.max(0, 2 ** (32 - netmaskPrefix(mask)) - 3);
}

/**
 * The admin changed the lobby subnet and the server gave every member a new address: if this device is in that
 * lobby's virtual LAN, connect again with the new address
 * @param networkId: string
 * @param userId: string
 * @return Promise<boolean>
 */
export async function reconnectReconfiguredLan(networkId: string, userId: string): Promise<boolean> {
    const status = await getMultiplayerStatus();
    if (status.activeNetworkId !== networkId) return false;
    const members = await fetchNetworkMembers(networkId);
    const me = members.find((m) => m.userId === userId);
    if (!me) return false;
    await connectToVirtualLan(networkId, userId, me.virtualIpAddress, me.virtualMacAddress, members);
    return true;
}

/**
 * Leaves the virtual LAN
 */
export async function disconnectFromVirtualLan(): Promise<void> {
    return invoke<void>('stop_multiplayer_session');
}

/**
 * Updates the peers of the virtual LAN
 * @param members: NetworkMember[] lobby members
 * @param userId: string own user
 */
export async function syncMultiplayerPeers(members: NetworkMember[], userId: string): Promise<void> {
    return invoke<void>('update_multiplayer_peers', { members, userId });
}

/**
 * Audio devices of the system
 * @return Promise<AudioDevices> Devices
 */
export async function getAudioDevices(): Promise<AudioDevices> {
    return invoke<AudioDevices>('get_audio_devices');
}

/**
 * Saves voice chat settings
 * @param config: VoiceConfig settings
 * @return Promise<VoiceConfig> Applied settings
 */
export async function updateVoiceSettings(config: VoiceConfig): Promise<VoiceConfig> {
    return invoke<VoiceConfig>('update_voice_settings', {
        inVoice: config.inVoice,
        muted: config.muted,
        deafened: config.deafened,
        noiseSuppression: config.noiseSuppression,
        volumeGate: config.volumeGate,
        inputVolume: config.inputVolume ?? 1.0,
        inputDevice: config.inputDevice,
        outputDevice: config.outputDevice
    });
}

/**
 * Volume and mute of a peer
 * @param peerUserId: string peer
 * @param volume: number volume
 * @param muted: boolean muted
 */
export async function setPeerVoiceSettings(peerUserId: string, volume: number, muted: boolean): Promise<void> {
    return invoke<void>('set_peer_voice_settings', { peerUserId, volume, muted });
}

/**
 * Turns the microphone test on or off
 * @param active: boolean on
 */
export async function setVoiceTestActive(active: boolean): Promise<void> {
    return invoke<void>('set_voice_test_active', { active });
}

/**
 * Chat text of a game invite
 * @param invite: GameInvitePayload invite
 * @return string Invite text
 */
export function buildGameInviteText(invite: GameInvitePayload): string {
    const bytes = new TextEncoder().encode(JSON.stringify(invite));
    let binary = '';
    bytes.forEach((b) => (binary += String.fromCharCode(b)));
    return `${GAME_INVITE_PREFIX}${btoa(binary)}]`;
}

/**
 * Game invite from a chat text
 * @param text: string message text
 * @return GameInvitePayload | null Invite, null if none
 */
export function parseGameInviteText(text: string): GameInvitePayload | null {
    if (!text || !text.startsWith(GAME_INVITE_PREFIX) || !text.endsWith(']')) return null;
    try {
        const binary = atob(text.slice(GAME_INVITE_PREFIX.length, -1));
        const json = new TextDecoder().decode(Uint8Array.from(binary, (c) => c.charCodeAt(0)));
        const v = JSON.parse(json);
        if (typeof v?.gameId !== 'string' || typeof v?.joinToken !== 'string' || !v.joinToken || typeof v?.hostUserId !== 'string') return null;
        return {
            networkId: String(v.networkId ?? ''),
            lobbyName: String(v.lobbyName ?? ''),
            gameId: v.gameId,
            gameTitle: String(v.gameTitle ?? ''),
            joinToken: v.joinToken,
            hostUserId: v.hostUserId
        };
    } catch {
        return null;
    }
}

/**
 * Fream's numeric id of a user, `{USER_NUMID}`, Rust `fream_uuid_to_numid`, how the game bridge names players
 * An emulator maps it to its own ids
 * @param userId: string
 * @return string
 */
export function freamNumericId(userId: string): string {
    let hash = 0x811c9dc5;
    for (const byte of new TextEncoder().encode(userId.trim().toLowerCase())) {
        hash ^= byte;
        hash = Math.imul(hash, 0x01000193) >>> 0;
    }
    if (hash === 0) hash = 1;
    return (0x0110000100000000n | BigInt(hash >>> 0)).toString();
}

/**
 * A game's emulator as reported over the game bridge
 */
export interface GameBridgeState {
    connected: boolean;
    emulator: string;
    /**
     * Numeric Fream id the emulator runs as
     */
    user: string;
    capabilities: string[];
    /**
     * The session others can join now, "" = none
     */
    joinToken: string;
}

/**
 * A game reported over the game bridge, `fream://game-invite-dialog`, `fream://game-invite-sent`.
 */
export interface GameBridgeEvent {
    gameId: string;
    kind: string;
    joinToken: string;
    /**
     * Numeric Fream id of the other player, `invite_sent`: invitee
     */
    peer: string;
    /**
     * An in-game overlay runs for the game
     */
    overlay: boolean;
}

/**
 * Bridge state of a running game
 * @param gameId: string game id
 * @return Promise<GameBridgeState> Bridge state
 */
export async function gameBridgeState(gameId: string): Promise<GameBridgeState> {
    return invoke<GameBridgeState>('game_bridge_state', { gameId });
}

/**
 * Joins an accepted invite in the game, `from` = inviter's numeric Fream id, for a game still starting once its
 * emulator is ready, true = sent now
 * @param gameId: string
 * @param joinToken: string
 * @param from: string
 * @return Promise<boolean>
 */
export async function gameBridgeJoin(gameId: string, joinToken: string, from: string): Promise<boolean> {
    return invoke<boolean>('game_bridge_join', { gameId, joinToken, from });
}

/**
 * Screens and windows to share
 * @return Promise<ShareableSource[]> Sources
 */
export async function getShareableSources(): Promise<ShareableSource[]> {
    return invoke<ShareableSource[]>('get_shareable_sources');
}

/**
 * Starts sharing a screen or window
 * @param sourceId: string source
 * @param sourceTitle: string shown title
 * @param bitrateKbps: number bitrate
 * @param audioVolume: number audio volume
 * @param codec: 'jpeg' | 'h264' codec
 * @param h264Qp: number H.264 QP, 0 for bitrate mode
 * @return Promise<StreamConfig> Stream config
 */
export async function startScreenStream(
    sourceId: string,
    sourceTitle: string,
    bitrateKbps: number,
    audioVolume: number,
    codec: 'jpeg' | 'h264' = 'jpeg',
    h264Qp = 0
): Promise<StreamConfig> {
    return invoke<StreamConfig>('start_screen_stream', {
        sourceId,
        sourceTitle,
        bitrateKbps,
        audioVolume,
        codec,
        h264Qp
    });
}

/**
 * Screen sharing: codec and, for H.264, constant quality, `h264Qp` > 0 or bitrate mode, 0. The streamer decides
 * @param codec: 'jpeg' | 'h264'
 * @param h264Qp: number
 * @return Promise<StreamConfig>
 */
export async function setScreenStreamCodec(codec: 'jpeg' | 'h264', h264Qp = 0): Promise<StreamConfig> {
    return invoke<StreamConfig>('set_screen_stream_codec', { codec, h264Qp });
}

/**
 * Screen sharing: the streamer's picture settings, also before a share starts
 * @param jpegQuality: number | null
 * @param chroma444: boolean
 * @param maxFps: number
 * @param maxRes: string
 * @return Promise<StreamConfig>
 */
export async function setScreenSharePicture(
    jpegQuality: number | null,
    chroma444: boolean,
    maxFps: number,
    maxRes: string
): Promise<StreamConfig> {
    return invoke<StreamConfig>('set_screen_share_picture', { jpegQuality, chroma444, maxFps, maxRes });
}

/**
 * Viewer in a call: players, 0-based the streamer gave this device's controllers, by local pad slot
 * @param peerId: string
 * @return Promise<Record<number, number>>
 */
export async function getStreamPadPlayers(peerId: string): Promise<Record<number, number>> {
    return invoke<Record<number, number>>('get_stream_pad_players', { peerId });
}

/**
 * Screen sharing: viewer controllers seen this session and their players
 * @return Promise<StreamControllerInfo[]>
 */
export async function getStreamControllers(): Promise<StreamControllerInfo[]> {
    return invoke<StreamControllerInfo[]>('get_stream_controllers');
}

/**
 * Stops sharing
 * @return Promise<StreamConfig> Stream config
 */
export async function stopScreenStream(): Promise<StreamConfig> {
    return invoke<StreamConfig>('stop_screen_stream');
}

/**
 * Watches the stream of a peer
 * @param peerUserId: string | null peer, null to stop
 * @param volume: number volume
 * @return Promise<StreamConfig> Stream config
 */
export async function setWatchingStream(
    peerUserId: string | null,
    volume?: number
): Promise<StreamConfig> {
    return invoke<StreamConfig>('set_watching_stream', {
        peerUserId,
        volume: volume ?? null
    });
}

/**
 * Changes the own stream settings
 * @param bitrateKbps: number bitrate
 * @param audioVolume: number audio volume
 * @param peerInputModes: Record<string, PeerInputMode> input mode per viewer
 * @param peerMouseEnabled: Record<string, boolean> mouse per viewer
 * @param audioSourceId: string | null audio source
 * @param padPlayers: Record<string, number> player slot per viewer
 * @return Promise<StreamConfig> Stream config
 */
export async function updateStreamSettings(
    bitrateKbps: number,
    audioVolume: number,
    peerInputModes: Record<string, PeerInputMode>,
    peerMouseEnabled?: Record<string, boolean>,
    audioSourceId?: string | null,
    padPlayers?: Record<string, number>
): Promise<StreamConfig> {
    return invoke<StreamConfig>('update_stream_settings', {
        bitrateKbps,
        audioVolume,
        audioSourceId: audioSourceId ?? null,
        peerInputModes,
        peerMouseEnabled: peerMouseEnabled ?? null,
        padPlayers: padPlayers ?? null
    });
}

/**
 * Sends input to the host
 * @param targetUserId: string host
 * @param input: RemoteInputPayload input
 */
export async function sendRemoteInput(
    targetUserId: string,
    input: RemoteInputPayload
): Promise<void> {
    return invoke<void>('send_remote_input', { targetUserId, input });
}

/// Requests a live quality change on whichever device is streaming TO us, Remote Play: the receiver decides
/**
 * Asks the host for another bitrate
 * @param targetUserId: string host
 * @param bitrateKbps: number bitrate
 */
export async function sendRemoteBitrateRequest(
    targetUserId: string,
    bitrateKbps: number
): Promise<void> {
    return invoke<void>('send_remote_bitrate_request', { targetUserId, bitrateKbps });
}


/**
 * Remote Play: picture quality on the streaming peer, a fixed JPEG quality, `null` = derived from the bitrate and
 * optional full chroma resolution, 4:4:4 instead of 4:2:0
 */
/**
 * Remote Play viewer -> host: switch the running stream to another codec, restarts the host's pipeline
 * @param targetUserId: string
 * @param codec: 'jpeg' | 'h264'
 * @param h264Qp: number
 */
export async function sendRemoteCodecRequest(targetUserId: string, codec: 'jpeg' | 'h264', h264Qp: number = 0): Promise<void> {
    return invoke<void>('send_remote_codec_request', { targetUserId, codec, h264Qp });
}

/**
 * Asks the host for other quality settings
 * @param targetUserId: string host
 * @param jpegQuality: number | null JPEG quality, null to keep
 * @param chroma444: boolean full color
 * @param maxFps: number frame limit
 * @param maxWidth: number width cap, 0 for full
 * @param maxHeight: number height cap, 0 for full
 */
export async function sendRemoteQualityRequest(
    targetUserId: string,
    jpegQuality: number | null,
    chroma444: boolean,
    maxFps: number,
    maxWidth: number = 0,
    maxHeight: number = 0
): Promise<void> {
    return invoke<void>('send_remote_quality_request', { targetUserId, jpegQuality, chroma444, maxFps, maxWidth, maxHeight });
}
