<script lang="ts">
    import { can } from '#lib/stores/permissionStore.ts';
    import { translateBackendError } from '#lib/backendError.ts';
    import '#lib/styles/multiplayer.css';
    import { onMount, onDestroy } from 'svelte';
    import { t } from 'svelte-i18n';
    import { get } from 'svelte/store';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import { getCurrentWindow } from '@tauri-apps/api/window';
    import { WebviewWindow } from '@tauri-apps/api/webviewWindow';
    import {
        fetchUserNetworks,
        createNetwork,
        joinNetwork,
        leaveNetwork,
        fetchNetworkMembers,
        getMultiplayerStatus,
        connectToVirtualLan,
        disconnectFromVirtualLan,
        syncMultiplayerPeers,
        getAudioDevices,
        getShareableSources,
        updateVoiceSettings,
        setPeerVoiceSettings,
        setVoiceTestActive,
        pingMultiplayerPeer,
        startScreenStream,
        stopScreenStream,
        setWatchingStream,
        updateStreamSettings,
        setScreenStreamCodec,
        setScreenSharePicture,
        getStreamControllers,
        buildLobbyInviteText,
        netmaskPrefix,
        lobbyCapacity,
        type VirtualNetwork,
        type NetworkMember,
        type MultiplayerStatus,
        type AudioDevices,
        type PingResultEvent,
        type PeerInputMode,
        type ShareableSource,
        type StreamControllerInfo
    } from '#lib/api/multiplayer.ts';
    import { fetchUserChats, createChat, sendMessage } from '#lib/api/messaging.ts';
    import { fetchFriends, fetchUsername, fetchCurrentUserId, type Friend } from '#lib/api.ts';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
    import FriendPickerModal from '#lib/components/FriendPickerModal.svelte';
    import { userCard } from '#lib/userCard.ts';

    import StreamViewer from '#lib/components/stream/StreamViewer.svelte';
    import SelfStreamView from '#lib/components/stream/SelfStreamView.svelte';
    import LocalStreamPreview from '#lib/components/stream/LocalStreamPreview.svelte';

    // STANDARD MULTIPLAYER STATE

    let networks: VirtualNetwork[] = [];
    let friends: Friend[] = [];
    let activeNetworkId: string | null = null;
    let confirmingLeave = false;
    let members: NetworkMember[] = [];
    let audioDevices: AudioDevices = { inputs: [], outputs: [] };
    let appAudioSources: ShareableSource[] = [];

    let mpStatus: MultiplayerStatus = {
        tapExists: false,
        activeNetworkId: null,
        virtualIp: null,
        virtualMac: null,
        localUdpPort: null,
        ownCandidates: [],
        peers: [],
        voice: {
            inVoice: false,
            muted: false,
            deafened: false,
            noiseSuppression: true,
            volumeGate: 0.04,
            inputVolume: 1.0,
            inputDevice: null,
            outputDevice: null
        },
        stream: {
            active: false,
            sourceId: null,
            sourceTitle: null,
            audioSourceId: null,
            bitrateKbps: 4500,
            audioVolume: 1.0,
            peerInputModes: {},
            peerMouseEnabled: {},
            watchingPeerId: null,
            watchingVolume: 1.0
        }
    };

    let peerVolumes: Record<string, number> = {};
    let peerLocalMutes: Record<string, boolean> = {};
    let peerPingResults: Record<string, PingResultEvent> = {};
    let liveMicLevel = 0;

    let currentUserId = '';
    let usernameCache: Record<string, string> = {};

    // Modals & Popovers
    let showCreateLobbyModal = false;
    let showJoinByIdModal = false;
    let showInviteModal = false;
    let showVoiceSettingsModal = false;

    let startingStream = false;
    let activePopover: 'inputs' | 'bitrate' | null = null;

    // Dedicated Stream Viewer Window state, `?watchPeer=<userId>`
    let isStreamViewerWindow = false;
    let watchingPeerId: string | null = null;
    let watchingPeerName = '';
    let isFullscreen = false;
    let streamWsPort = 0;

    let newLobbyName = '';
    let joinNetworkIdInput = '';

    let toastMessage: string | null = null;
    let toastTimeout: ReturnType<typeof setTimeout>;
    let pollInterval: ReturnType<typeof setInterval>;
    let unlistenPeerUpdate: UnlistenFn | null = null;
    let unlistenMembersChanged: UnlistenFn | null = null;
    let unlistenMicLevel: UnlistenFn | null = null;
    let unlistenPingUpdate: UnlistenFn | null = null;
    let unlistenCodecFallback: UnlistenFn | null = null;
    let unlistenWindowClose: UnlistenFn | null = null;

    /**
     * Shows a short message
     * @param msg: string text
     */
    function showToast(msg: string) {
        toastMessage = msg;
        clearTimeout(toastTimeout);
        toastTimeout = setTimeout(() => {
            toastMessage = null;
        }, 3500);
    }

    /**
     * Opens the voice settings, loads the devices
     */
    async function openVoiceSettingsModal() {
        try {
            audioDevices = await getAudioDevices();
        } catch {}
        showVoiceSettingsModal = true;
        void setVoiceTestActive(true);
    }

    /**
     * Closes the voice settings
     */
    function closeVoiceSettingsModal() {
        showVoiceSettingsModal = false;
        void setVoiceTestActive(false);
        if (!mpStatus.voice.inVoice) {
            liveMicLevel = 0;
        }
    }

    // Screen sharing: the streamer decides codec, picture quality and the player of each viewer pad
    // viewers only change their own bindings, same picture options as a Remote Play viewer
    const SHARE_CODEC_KEY = 'fream_screen_share_codec_v1';
    const SHARE_PICTURE_KEY = 'fream_screen_share_picture_v1';
    const JPEG_QUALITY_CHOICES = [92, 85, 75, 60];
    const H264_QP_CHOICES = [16, 20, 23, 26, 30];
    const FPS_CHOICES = [30, 60, 90, 120, 0];
    const RESOLUTION_CHOICES = ['full', '1920x1080', '1600x900', '1280x720'];
    /**
     * Selectable players, 0-based for viewer controllers: Player 1 is the streamer's own controller
     */
    const PLAYER_CHOICES = [1, 2, 3, 4, 5, 6, 7];

    /**
     * Picture settings of screen sharing
     */
    interface SharePicture {
        jpegQuality: number | null;
        chroma444: boolean;
        maxFps: number;
        maxRes: string;
        /**
         * H.264: constant quality, QP, 0 = bitrate mode, slider
         */
        h264Qp: number;
    }

    let shareCodec: 'jpeg' | 'h264' = loadShareCodec();
    let sharePicture: SharePicture = loadSharePicture();
    let shareCodecSwitching = false;
    let streamControllers: StreamControllerInfo[] = [];
    let controllersTimer: ReturnType<typeof setInterval> | null = null;

    /**
     * Saved sharing codec
     * @return 'jpeg' | 'h264' Codec
     */
    function loadShareCodec(): 'jpeg' | 'h264' {
        try {
            return localStorage.getItem(SHARE_CODEC_KEY) === 'h264' ? 'h264' : 'jpeg';
        } catch {
            return 'jpeg';
        }
    }

    /**
     * Saved picture settings
     * @return SharePicture Settings
     */
    function loadSharePicture(): SharePicture {
        const fallback: SharePicture = { jpegQuality: null, chroma444: false, maxFps: 60, maxRes: '1280x720', h264Qp: 0 };
        try {
            const p = JSON.parse(localStorage.getItem(SHARE_PICTURE_KEY) || '{}');
            return {
                jpegQuality: JPEG_QUALITY_CHOICES.includes(p?.jpegQuality) ? p.jpegQuality : null,
                chroma444: p?.chroma444 === true,
                maxFps: FPS_CHOICES.includes(p?.maxFps) ? p.maxFps : fallback.maxFps,
                maxRes: RESOLUTION_CHOICES.includes(p?.maxRes) ? p.maxRes : fallback.maxRes,
                h264Qp: H264_QP_CHOICES.includes(p?.h264Qp) ? p.h264Qp : 0
            };
        } catch {
            return fallback;
        }
    }

    /**
     * Saves the picture settings and hands them to the stream, live while sharing, else for the next start
     * @param change: Partial<SharePicture>
     */
    async function applySharePicture(change: Partial<SharePicture>) {
        sharePicture = { ...sharePicture, ...change };
        try { localStorage.setItem(SHARE_PICTURE_KEY, JSON.stringify(sharePicture)); } catch {}
        try {
            const cfg = await setScreenSharePicture(
                sharePicture.jpegQuality,
                sharePicture.chroma444,
                sharePicture.maxFps,
                sharePicture.maxRes
            );
            if (mpStatus.stream?.active) mpStatus.stream = cfg;
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Restarts sharing with the chosen codec
     */
    async function applyShareCodec() {
        try { localStorage.setItem(SHARE_CODEC_KEY, shareCodec); } catch {}
        shareCodecSwitching = true;
        try {
            const cfg = await setScreenStreamCodec(shareCodec, sharePicture.h264Qp);
            if (mpStatus.stream?.active) mpStatus.stream = cfg;
        } catch (e: any) {
            showToast(translateBackendError(e));
        } finally {
            shareCodecSwitching = false;
        }
    }

    /**
     * Changes the sharing codec
     * @param value: string codec
     */
    function changeShareCodec(value: string) {
        shareCodec = value === 'h264' ? 'h264' : 'jpeg';
        void applyShareCodec();
    }

    /**
     * H.264 quality from the menu: `br`, bitrate mode, slider or `qp:<n>`, constant quality
     * @param value: string
     */
    function changeH264Quality(value: string) {
        const qp = value.startsWith('qp:') ? Number(value.slice(3)) : 0;
        sharePicture = { ...sharePicture, h264Qp: H264_QP_CHOICES.includes(qp) ? qp : 0 };
        try { localStorage.setItem(SHARE_PICTURE_KEY, JSON.stringify(sharePicture)); } catch {}
        void applyShareCodec();
    }

    /**
     * Changes the JPEG quality
     * @param value: string quality
     */
    function changeJpegQuality(value: string) {
        void applySharePicture({ jpegQuality: value === 'auto' ? null : Number(value) });
    }

    /**
     * Reloads the pads of the viewers
     */
    async function refreshStreamControllers() {
        try {
            streamControllers = await getStreamControllers();
        } catch {
            streamControllers = [];
        }
    }

    /**
     * Sets the player slot of a pad
     * @param c: StreamControllerInfo pad
     * @param player: number slot
     */
    function setPadPlayer(c: StreamControllerInfo, player: number) {
        if (!mpStatus.stream) return;
        mpStatus.stream.padPlayers = { ...(mpStatus.stream.padPlayers ?? {}), [`${c.peerId}:${c.padId}`]: player };
        void handleStreamSettingChange().then(refreshStreamControllers);
    }

    // The controller list follows the viewers while the input settings are open
    $: if (activePopover === 'inputs' && !controllersTimer) {
        void refreshStreamControllers();
        controllersTimer = setInterval(refreshStreamControllers, 1000);
    } else if (activePopover !== 'inputs' && controllersTimer) {
        clearInterval(controllersTimer);
        controllersTimer = null;
    }

    /**
     * Opens or closes a stream popover
     * @param target: 'inputs' | 'bitrate' inputs or bitrate
     */
    async function togglePopover(target: 'inputs' | 'bitrate') {
        if (activePopover === target) {
            activePopover = null;
            return;
        }
        if (target === 'bitrate') {
            try {
                appAudioSources = await getShareableSources();
            } catch {
                appAudioSources = [];
            }
        }
        activePopover = target;
    }

    /**
     * Own right, from the server, shows a hint when missing
     * @param permission: string
     * @return boolean
     */
    function allowed(permission: string): boolean {
        if (get(can)(permission)) return true;
        showToast(get(t)('common.no_permission'));
        return false;
    }

    /**
     * A lobby member's right, the server sends them with the member list
     * @param userId: string
     * @param permission: string
     * @return boolean
     */
    function memberMay(userId: string, permission: string): boolean {
        const member = members.find((m) => m.userId === userId);
        return !member?.permissions || member.permissions.includes(permission);
    }

    /**
     * Starts screen sharing
     */
    async function handleStartStream() {
        if (startingStream || !allowed('call.screenshare')) return;
        startingStream = true;
        try {
            const streamCfg = await startScreenStream(
                'portal',
                get(t)('multiplayer.system_selection'),
                mpStatus.stream?.bitrateKbps ?? 4500,
                mpStatus.stream?.audioVolume ?? 1.0,
                shareCodec,
                shareCodec === 'h264' ? sharePicture.h264Qp : 0
            );
            mpStatus.stream = streamCfg;
            activePopover = null;
        } catch (e: any) {
            const msg = String(e);
            if (!msg.toLowerCase().includes('cancelled')) {
                showToast(translateBackendError(e));
            }
        } finally {
            startingStream = false;
        }
    }

    /**
     * Stops screen sharing
     */
    async function handleStopStream() {
        try {
            mpStatus.stream = await stopScreenStream();
            activePopover = null;
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Sends changed stream settings
     */
    async function handleStreamSettingChange() {
        if (!mpStatus.stream) return;
        try {
            mpStatus.stream = await updateStreamSettings(
                mpStatus.stream.bitrateKbps,
                mpStatus.stream.audioVolume,
                mpStatus.stream.peerInputModes,
                mpStatus.stream.peerMouseEnabled,
                mpStatus.stream.audioSourceId,
                mpStatus.stream.padPlayers ?? {}
            );
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Sets what a viewer may control
     * @param peerId: string viewer
     * @param mode: PeerInputMode input mode
     */
    async function setPeerInputMode(peerId: string, mode: PeerInputMode) {
        if (!mpStatus.stream) return;
        // Giving a player control = Remote Play: the host needs remoteplay.host, the player remoteplay.join
        if (mode !== 'off') {
            if (!allowed('remoteplay.host')) return;
            if (!memberMay(peerId, 'remoteplay.join')) {
                showToast(get(t)('multiplayer.peer_no_remote_play'));
                return;
            }
        }
        mpStatus.stream.peerInputModes = {
            ...mpStatus.stream.peerInputModes,
            [peerId]: mode
        };
        await handleStreamSettingChange();
    }

    /**
     * Allows or blocks the mouse of a viewer
     * @param peerId: string viewer
     */
    function togglePeerMouseEnabled(peerId: string) {
        if (!mpStatus.stream) return;
        const isEnabled = Boolean(mpStatus.stream.peerMouseEnabled?.[peerId]);
        mpStatus.stream.peerMouseEnabled = {
            ...mpStatus.stream.peerMouseEnabled,
            [peerId]: !isEnabled
        };
        handleStreamSettingChange().catch(() => {});
    }

    /**
     * Hides the window chrome in fullscreen
     * @param full: boolean fullscreen
     */
    function applyFullscreenChrome(full: boolean) {
        isFullscreen = full;
        document.body.classList.toggle('fream-stream-fullscreen', full);
    }

    /**
     * Toggles fullscreen of the viewer
     */
    async function toggleStreamFullscreen() {
        try {
            const win = getCurrentWindow();
            const current = await win.isFullscreen();
            await win.setFullscreen(!current);
            applyFullscreenChrome(!current);
        } catch {
            try {
                if (!document.fullscreenElement) {
                    await document.documentElement.requestFullscreen();
                    applyFullscreenChrome(true);
                } else {
                    await document.exitFullscreen();
                    applyFullscreenChrome(false);
                }
            } catch (err) {
                console.error('Fullscreen failed:', err);
            }
        }
    }

    /**
     * Closes the viewer window
     */
    async function closeStreamViewerWindow() {
        await setWatchingStream(null).catch(() => {});
        try {
            await getCurrentWindow().close();
        } catch {
            try {
                await getCurrentWindow().destroy();
            } catch {
                window.close();
            }
        }
    }

    /**
     * Loads the own user id
     */
    async function resolveCurrentUser() {
        try {
            currentUserId = await fetchCurrentUserId();
        } catch {
            currentUserId = localStorage.getItem('userId') || '';
        }
    }

    /**
     * Name of a user, loads it once
     * @param userId: string user id
     * @return string Name or the id
     */
    function getOrResolveUsername(userId: string): string {
        if (!userId) return get(t)('common.unknown');
        if (userId === currentUserId) return get(t)('chat.you');

        if (usernameCache[userId]) return usernameCache[userId];

        usernameCache[userId] = userId.substring(0, 8);

        fetchUsername(userId).then(name => {
            if (name && name !== userId.substring(0, 8)) {
                usernameCache = { ...usernameCache, [userId]: name };
            }
        }).catch(() => {});

        return usernameCache[userId];
    }

    /**
     * Loads lobbies and friends
     */
    async function loadNetworksAndFriends() {
        try {
            const [fetchedNetworks, fetchedFriends, status, devices] = await Promise.all([
                fetchUserNetworks(),
                fetchFriends().catch(() => []),
                getMultiplayerStatus().catch(() => mpStatus),
                getAudioDevices().catch(() => ({ inputs: [], outputs: [] }))
            ]);

            networks = fetchedNetworks;
            friends = fetchedFriends;
            mpStatus = status;
            audioDevices = devices;

            for (const f of friends) {
                if (f.id && (f.username || f.name)) {
                    usernameCache[f.id] = f.username || f.name || '';
                }
            }

            const wantedNetId = localStorage.getItem('fream_selected_network_id');
            if (wantedNetId && networks.some(n => n.id === wantedNetId)) {
                localStorage.removeItem('fream_selected_network_id');
                await selectNetwork(wantedNetId);
            } else if (mpStatus.activeNetworkId && networks.some(n => n.id === mpStatus.activeNetworkId)) {
                await selectNetwork(mpStatus.activeNetworkId);
            } else if (networks.length > 0 && !activeNetworkId) {
                await selectNetwork(networks[0].id);
            } else if (activeNetworkId) {
                await refreshActiveNetworkMembers();
            }
        } catch (e) {
            console.error('Error loading multiplayer networks:', e);
        }
    }

    /**
     * Selects a lobby
     * @param networkId: string lobby id
     */
    async function selectNetwork(networkId: string) {
        activeNetworkId = networkId;
        await refreshActiveNetworkMembers();
    }

    /**
     * Reloads the members of the lobby
     */
    async function refreshActiveNetworkMembers() {
        if (!activeNetworkId) return;
        try {
            members = await fetchNetworkMembers(activeNetworkId);
            for (const m of members) {
                void getOrResolveUsername(m.userId);
                if (peerVolumes[m.userId] === undefined) {
                    peerVolumes[m.userId] = 100;
                }
            }

            mpStatus = await getMultiplayerStatus();
            if (mpStatus.activeNetworkId === activeNetworkId) {
                await syncMultiplayerPeers(members, currentUserId);
                mpStatus = await getMultiplayerStatus();
            }
        } catch (e) {
            console.error('Failed to fetch members for network:', e);
        }
    }

    /**
     * Opens the invite dialog
     */
    function openInviteModal() {
        showInviteModal = true;
    }

    /**
     * Creates a lobby
     */
    async function handleCreateLobbySubmit() {
        if (!newLobbyName.trim() || !allowed('multiplayer.create')) return;
        try {
            const created = await createNetwork(newLobbyName.trim());
            showCreateLobbyModal = false;
            newLobbyName = '';
            await loadNetworksAndFriends();
            await selectNetwork(created.id);
            showToast(get(t)('multiplayer.toast_lobby_created'));
        } catch (e: any) {
            showToast(e.message || get(t)('error.generic'));
        }
    }

    /**
     * Joins a lobby by id
     */
    async function handleJoinByIdSubmit() {
        if (!joinNetworkIdInput.trim() || !allowed('multiplayer.join')) return;
        try {
            const netId = joinNetworkIdInput.trim();
            await joinNetwork(netId);
            showJoinByIdModal = false;
            joinNetworkIdInput = '';
            await loadNetworksAndFriends();
            await selectNetwork(netId);
            showToast(get(t)('multiplayer.toast_joined'));
        } catch (e: any) {
            showToast(e.message || get(t)('error.generic'));
        }
    }

    let sendingInvites = false;

    /**
     * Sends lobby invites
     * @param targetIds: string[] friends
     */
    async function handleInviteFriendsSubmit(targetIds: string[]) {
        if (!activeNetworkId || targetIds.length === 0) return;
        sendingInvites = true;
        const activeNet = networks.find(n => n.id === activeNetworkId);
        const lobbyName = activeNet ? activeNet.name : 'Virtual LAN';
        const invitePayload = buildLobbyInviteText(activeNetworkId, lobbyName);

        try {
            const existingChats = await fetchUserChats();

            for (const friendId of targetIds) {
                let directChat = existingChats.find(
                    c => c.chattersIds.length === 2 && c.chattersIds.includes(friendId) && c.chattersIds.includes(currentUserId)
                );

                let chatId = directChat ? directChat.id : await createChat([friendId]);
                await sendMessage(chatId, invitePayload, null);
            }

            showInviteModal = false;
            showToast(get(t)('multiplayer.toast_invite_sent'));
        } catch (e: any) {
            console.error('Failed to send chat invite:', e);
            showToast(e.message || get(t)('error.generic'));
        } finally {
            sendingInvites = false;
        }
    }

    /**
     * Connect or disconnect running, further clicks ignored
     * a second click during the admin password prompt started a second session
     */
    let lanToggleBusy = false;

    /**
     * Connects or disconnects the selected lobby
     */
    async function handleToggleLanConnection() {
        if (!activeNetworkId || lanToggleBusy) return;
        lanToggleBusy = true;
        try {
            await toggleLanConnection(activeNetworkId);
        } finally {
            lanToggleBusy = false;
        }
    }

    /**
     * Connects or disconnects a lobby
     * @param activeNetworkId: string lobby id
     */
    async function toggleLanConnection(activeNetworkId: string) {
        if (mpStatus.activeNetworkId === activeNetworkId) {
            try {
                await disconnectFromVirtualLan();
                mpStatus = await getMultiplayerStatus();
                if (!showVoiceSettingsModal) liveMicLevel = 0;
                showToast(get(t)('multiplayer.toast_disconnected'));
            } catch (e: any) {
                showToast(e.message || get(t)('error.generic'));
            }
            return;
        }

        const myMember = members.find(m => m.userId === currentUserId);
        if (!myMember) {
            showToast(get(t)('multiplayer.not_a_member'));
            return;
        }

        try {
            mpStatus = await connectToVirtualLan(
                activeNetworkId,
                currentUserId,
                myMember.virtualIpAddress,
                myMember.virtualMacAddress,
                members
            );
            showToast(`${get(t)('multiplayer.toast_connected')} (${myMember.virtualIpAddress})`);
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Pings a peer
     * @param targetUserId: string peer
     */
    async function handlePingPeer(targetUserId: string) {
        if (mpStatus.activeNetworkId !== activeNetworkId) return;
        peerPingResults = {
            ...peerPingResults,
            [targetUserId]: {
                targetUserId,
                running: true,
                samplesSent: 0,
                samplesReceived: 0,
                lastMs: null,
                avgMs: null,
                minMs: null,
                maxMs: null
            }
        };
        try {
            await pingMultiplayerPeer(targetUserId);
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Joins or leaves voice
     */
    async function handleToggleVoiceChannel() {
        if (mpStatus.activeNetworkId !== activeNetworkId) return;
        if (!mpStatus.voice.inVoice && !allowed('call.voice')) return;
        try {
            const updated = await updateVoiceSettings({
                ...mpStatus.voice,
                inVoice: !mpStatus.voice.inVoice
            });
            mpStatus.voice = updated;
            if (!updated.inVoice && !showVoiceSettingsModal) liveMicLevel = 0;
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Mutes the microphone
     */
    async function handleToggleMute() {
        try {
            const nextMuted = !mpStatus.voice.muted;
            const nextDeafened = nextMuted ? mpStatus.voice.deafened : false;
            mpStatus.voice = await updateVoiceSettings({
                ...mpStatus.voice,
                muted: nextMuted,
                deafened: nextDeafened
            });
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Mutes all output
     */
    async function handleToggleDeafen() {
        try {
            const nextDeaf = !mpStatus.voice.deafened;
            mpStatus.voice = await updateVoiceSettings({
                ...mpStatus.voice,
                deafened: nextDeaf,
                muted: nextDeaf ? true : false
            });
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Saves voice settings
     */
    async function handleVoiceSettingChange() {
        try {
            mpStatus.voice = await updateVoiceSettings(mpStatus.voice);
        } catch (e: any) {
            showToast(translateBackendError(e));
        }
    }

    /**
     * Sends the volume of a peer
     * @param peerUserId: string peer
     */
    async function handlePeerAudioChange(peerUserId: string) {
        const vol = (peerVolumes[peerUserId] ?? 100) / 100.0;
        const muted = Boolean(peerLocalMutes[peerUserId]);
        await setPeerVoiceSettings(peerUserId, vol, muted);
    }

    /**
     * Mutes a peer locally
     * @param peerUserId: string peer
     */
    async function togglePeerLocalMute(peerUserId: string) {
        peerLocalMutes[peerUserId] = !peerLocalMutes[peerUserId];
        peerLocalMutes = { ...peerLocalMutes };
        await handlePeerAudioChange(peerUserId);
    }

    /**
     * Asks whether the open lobby should be left, see `handleLeaveLobby`
     */
    function askLeaveLobby() {
        if (activeNetworkId) confirmingLeave = true;
    }

    /**
     * Leaves the lobby, after the question of `askLeaveLobby` was confirmed
     */
    async function handleLeaveLobby() {
        confirmingLeave = false;
        if (!activeNetworkId) return;

        try {
            if (mpStatus.activeNetworkId === activeNetworkId) {
                await disconnectFromVirtualLan();
            }
            await leaveNetwork(activeNetworkId);
            networks = networks.filter(n => n.id !== activeNetworkId);
            activeNetworkId = networks.length > 0 ? networks[0].id : null;
            if (activeNetworkId) {
                await selectNetwork(activeNetworkId);
            } else {
                members = [];
            }
            mpStatus = await getMultiplayerStatus();
        } catch (e: any) {
            showToast(e.message || get(t)('error.generic'));
        }
    }

    /**
     * Copies a lobby id
     * @param id: string lobby id
     */
    function copyNetworkId(id: string) {
        navigator.clipboard.writeText(id);
        showToast(get(t)('multiplayer.toast_id_copied'));
    }

    /**
     * Connection state of a member
     * @param userId: string member
     * @return object State
     */
    function getPeerConnectionStatus(userId: string): 'self' | 'connected' | 'relayed' | 'punching' | 'offline' | 'inactive' {
        if (userId === currentUserId) return 'self';
        if (mpStatus.activeNetworkId !== activeNetworkId) return 'inactive';
        const peer = mpStatus.peers.find(p => p.userId === userId);
        if (!peer) return 'inactive';
        if (peer.connected) return 'connected';
        if (peer.relayed) return 'relayed';
        // Not in the lobby's virtual LAN right now, server presence: nothing to wait for
        if (!peer.online) return 'offline';
        return 'punching';
    }

    /**
     * Opens the stream of a peer
     * @param peerId: string peer
     */
    async function openStreamViewerWindow(peerId: string) {
        const peerName = getOrResolveUsername(peerId);
        await setWatchingStream(peerId, 1.0).catch(() => {});

        try {
            const existing = await WebviewWindow.getByLabel('stream-viewer-window');
            if (existing) {
                await existing.setFocus();
                return;
            }
        } catch {}

        const url = `/screens/multiplayer?watchPeer=${encodeURIComponent(peerId)}&peerName=${encodeURIComponent(peerName)}`;
        const win = new WebviewWindow('stream-viewer-window', {
            url,
            title: `${get(t)('multiplayer.stream_window_title')} - ${peerName}`,
            width: 1080,
            height: 680,
            minWidth: 640,
            minHeight: 420,
            resizable: true,
            focus: true,
            decorations: false
        });

        win.once('tauri://error', (e) => {
            console.error('Error opening stream window:', e);
        });
    }

    onMount(async () => {
        // The streamer's saved picture settings, so the next share starts with them
        void setScreenSharePicture(
            sharePicture.jpegQuality,
            sharePicture.chroma444,
            sharePicture.maxFps,
            sharePicture.maxRes
        ).catch(() => {});
        void setScreenStreamCodec(shareCodec, sharePicture.h264Qp).catch(() => {});
        const params = new URLSearchParams(window.location.search);
        const watchPeerParam = params.get('watchPeer');

        if (watchPeerParam) {
            isStreamViewerWindow = true;
            try {
                const win = getCurrentWindow();
                void win.onResized(async () => {
                    const full = await win.isFullscreen().catch(() => isFullscreen);
                    if (full !== isFullscreen) applyFullscreenChrome(full);
                });
            } catch {}
            watchingPeerId = watchPeerParam;
            watchingPeerName = params.get('peerName') || watchPeerParam.substring(0, 8);
            const urlPort = Number(params.get('wsPort') || '0');
            if (urlPort > 0) {
                streamWsPort = urlPort;
            }

            try {
                const streamCfg: any = await setWatchingStream(watchPeerParam, 1.0);
                if (streamCfg?.wsPort) {
                    streamWsPort = Number(streamCfg.wsPort);
                } else {
                    const st: any = await getMultiplayerStatus();
                    if (st?.stream?.wsPort) {
                        streamWsPort = Number(st.stream.wsPort);
                    }
                }
            } catch {}

            const handleUnload = () => {
                void setWatchingStream(null);
            };
            window.addEventListener('pagehide', handleUnload);
            unlistenWindowClose = () => window.removeEventListener('pagehide', handleUnload);

            return;
        }

        await resolveCurrentUser();
        await loadNetworksAndFriends();

        if (params.get('autoInvite') === '1') {
            openInviteModal();
        }

        unlistenPeerUpdate = await listen('fream://multiplayer-peer-updated', async () => {
            mpStatus = await getMultiplayerStatus();
        });

        // The backend pushed a member list change, join / leave / invite: show it at once
        unlistenMembersChanged = await listen('fream://multiplayer-members-changed', () => {
            void refreshActiveNetworkMembers();
        });

        unlistenMicLevel = await listen('fream://voice-mic-level', (event: any) => {
            liveMicLevel = Number(event.payload) || 0;
        });

        // A viewer could not show H.264 and the share switched to MJPEG, see `switch_share_codec`.
        unlistenCodecFallback = await listen('fream://share-codec-fallback', async () => {
            showToast($t('multiplayer.share_codec_fallback'));
            mpStatus = await getMultiplayerStatus();
        });

        unlistenPingUpdate = await listen('fream://multiplayer-ping-update', (event: any) => {
            const data: PingResultEvent = event.payload;
            if (data && data.targetUserId) {
                peerPingResults = {
                    ...peerPingResults,
                    [data.targetUserId]: data
                };
            }
        });

        pollInterval = setInterval(async () => {
            const wantedNetId = localStorage.getItem('fream_selected_network_id');
            if (wantedNetId) {
                localStorage.removeItem('fream_selected_network_id');
                await loadNetworksAndFriends();
                await selectNetwork(wantedNetId);
            } else {
                mpStatus = await getMultiplayerStatus();
                void refreshActiveNetworkMembers();
            }
        }, 2000);
    });

    onDestroy(() => {
        if (controllersTimer) clearInterval(controllersTimer);
        clearInterval(pollInterval);
        if (isStreamViewerWindow) {
            void setWatchingStream(null);
        } else {
            void setVoiceTestActive(false);
        }
        if (unlistenPeerUpdate) unlistenPeerUpdate();
        if (unlistenMembersChanged) unlistenMembersChanged();
        if (unlistenMicLevel) unlistenMicLevel();
        if (unlistenPingUpdate) unlistenPingUpdate();
        if (unlistenCodecFallback) unlistenCodecFallback();
        if (unlistenWindowClose) unlistenWindowClose();
    });
</script>

{#if isStreamViewerWindow && watchingPeerId && new URLSearchParams(window.location.search).get('selfView') === '1'}
    <!-- Remote Play host watching its own stream -->
    <SelfStreamView
            peerId={watchingPeerId}
            title={watchingPeerName}
            wsPort={streamWsPort}
            isFullscreen={isFullscreen}
            onToggleFullscreen={toggleStreamFullscreen}
            onClose={closeStreamViewerWindow}
    />
{:else if isStreamViewerWindow && watchingPeerId}
    <StreamViewer
            watchingPeerId={watchingPeerId}
            watchingPeerName={watchingPeerName}
            wsPort={streamWsPort}
            isFullscreen={isFullscreen}
            autoEnableInputs={true}
            remotePlay={new URLSearchParams(window.location.search).get('remotePlay') === '1'}
            onToggleFullscreen={toggleStreamFullscreen}
            onClose={closeStreamViewerWindow}
    />
{:else}
    <!-- Regular Multiplayer & Voice Window -->
    <div class="mp-container">
        {#if toastMessage}
            <div class="mp-toast">{toastMessage}</div>
        {/if}

        <div class="mp-body">
            <aside class="mp-sidebar">
                <div class="mp-sidebar-header" style="display: flex; justify-content: space-between; align-items: center;">
                    <div style="display: flex; gap: 8px;">
                        <button class="mp-btn-icon" title={$t('multiplayer.join_by_id')} disabled={!$can('multiplayer.join')} on:click={() => showJoinByIdModal = true}>
                            #
                        </button>
                        <button class="mp-btn-icon" title={$t('multiplayer.create_lobby')} disabled={!$can('multiplayer.create')} on:click={() => showCreateLobbyModal = true}>
                            +
                        </button>
                    </div>
                    <button class="mp-btn-voice-toggle" on:click={openVoiceSettingsModal}>
                        {$t('multiplayer.voice_settings')}
                    </button>
                </div>

                <div class="mp-sidebar-list">
                    <div class="mp-section-label">{$t('multiplayer.your_lobbies')}</div>
                    {#each networks as net}
                        {@const isConnected = mpStatus.activeNetworkId === net.id}
                        <button
                                class="mp-lobby-item"
                                class:active={activeNetworkId === net.id}
                                on:click={() => selectNetwork(net.id)}
                        >
                            <div class="mp-avatar-wrap">
                                <div class="mp-lobby-avatar">
                                    {net.name.charAt(0).toUpperCase()}
                                </div>
                                {#if isConnected}
                                    <span class="mp-connected-dot"></span>
                                {/if}
                            </div>
                            <div class="mp-lobby-info">
                                <span class="mp-lobby-name">{net.name}</span>
                                <span class="mp-lobby-sub">
                                    {net.baseIp}/{netmaskPrefix(net.subnetMask)} {isConnected ? ` - ${$t('multiplayer.connected')}` : ''}
                                </span>
                            </div>
                        </button>
                    {/each}
                </div>
            </aside>

            <main class="mp-main">
                {#if activeNetworkId}
                    {@const activeNet = networks.find(n => n.id === activeNetworkId)}
                    {@const isConnectedHere = mpStatus.activeNetworkId === activeNetworkId}

                    <div class="mp-header">
                        <div class="mp-title-row">
                            <h3>{activeNet ? activeNet.name : 'Virtual LAN'}</h3>
                            <button
                                    type="button"
                                    class="mp-btn-copy-id"
                                    on:click={() => copyNetworkId(activeNetworkId!)}
                            >
                                {$t('multiplayer.copy_id')}
                            </button>
                        </div>

                        <div class="mp-header-actions">
                            <button
                                    class="mp-btn-primary"
                                    style="background-color: {isConnectedHere ? '#ef4444' : '#10b981'};"
                                    disabled={lanToggleBusy}
                                    aria-busy={lanToggleBusy}
                                    on:click={handleToggleLanConnection}
                            >
                                {#if lanToggleBusy}
                                    {isConnectedHere ? $t('multiplayer.disconnecting_lan') : $t('multiplayer.connecting_lan')}
                                {:else}
                                    {isConnectedHere ? $t('multiplayer.disconnect_lan') : $t('multiplayer.connect_lan')}
                                {/if}
                            </button>
                            <button class="mp-btn-primary" on:click={() => openInviteModal()}>
                                {$t('multiplayer.invite_friend')}
                            </button>
                            <button class="mp-btn-danger" on:click={askLeaveLobby}>
                                {$t('multiplayer.leave_lobby')}
                            </button>
                        </div>
                    </div>

                    <div class="mp-lan-section">
                        <div class="mp-section-label" style="padding-left: 0; margin-bottom: 6px;">
                            {$t('multiplayer.network_peers')} ({members.length}{activeNet ? ` / ${lobbyCapacity(activeNet.subnetMask)}` : ''}){#if activeNet} - {$t('multiplayer.subnet')} {activeNet.baseIp}/{netmaskPrefix(activeNet.subnetMask)}{/if}
                        </div>
                        <table class="mp-peers-table">
                            <thead>
                            <tr>
                                <th>{$t('multiplayer.col_status')}</th>
                                <th>{$t('multiplayer.col_player')}</th>
                                <th>{$t('multiplayer.col_vip')}</th>
                                <th>{$t('multiplayer.col_mac')}</th>
                                <th class="mp-ping-cell">{$t('multiplayer.col_ping')}</th>
                            </tr>
                            </thead>
                            <tbody>
                            {#each members as member}
                                {@const status = getPeerConnectionStatus(member.userId)}
                                {@const pingInfo = peerPingResults[member.userId]}
                                {@const peerObj = mpStatus.peers.find(p => p.userId === member.userId)}
                                <tr>
                                    <td>
                                        {#if status === 'self'}
                                            <span
                                                    style="color: #38bdf8; font-weight: 600; cursor: help;"
                                                    title={isConnectedHere && mpStatus.ownCandidates?.length
                                                        ? $t('multiplayer.own_addresses_title', { values: { addresses: mpStatus.ownCandidates.join('\n') } })
                                                        : undefined}
                                            >{$t('multiplayer.status_local')}</span>
                                        {:else if status === 'connected'}
                                            <span
                                                    style="color: #10b981; font-weight: 600; cursor: help;"
                                                    title={peerObj?.endpoint ? $t('multiplayer.p2p_address_title', { values: { address: peerObj.endpoint } }) : undefined}
                                            >{$t('multiplayer.status_p2p')}</span>
                                        {:else if status === 'relayed'}
                                            <span style="color: #a855f7; font-weight: 600;">{$t('multiplayer.status_relay')}</span>
                                        {:else if status === 'punching'}
                                            <span style="color: #f59e0b;">{$t('multiplayer.status_punching')}</span>
                                        {:else if status === 'offline'}
                                            <span style="opacity: 0.6;">{$t('multiplayer.status_offline')}</span>
                                        {:else}
                                            <span style="opacity: 0.45;">{$t('multiplayer.status_standby')}</span>
                                        {/if}
                                    </td>
                                    <td style="font-weight: 600;">
                                        <span class="mp-member-avatar"><UserAvatar userId={member.userId} size={22} /></span>
                                        <span use:userCard={member.userId}>{getOrResolveUsername(member.userId)}</span>
                                        {member.userId === activeNet?.hostId ? ` (${$t('multiplayer.host_badge')})` : ''}
                                        {#if peerObj?.isStreaming}
                                            <button
                                                    type="button"
                                                    class="mp-btn-copy-id"
                                                    style="margin-left: 8px; background: rgba(239, 68, 68, 0.2); border-color: #ef4444; color: #fca5a5;"
                                                    on:click={() => openStreamViewerWindow(member.userId)}
                                            >
                                                {$t('multiplayer.watch_stream')}
                                            </button>
                                        {/if}
                                    </td>
                                    <td style="font-family: monospace;">{member.virtualIpAddress}</td>
                                    <td style="font-family: monospace; opacity: 0.8;">{member.virtualMacAddress}</td>
                                    <td>
                                        {#if member.userId === currentUserId}
                                            <span style="opacity: 0.4;">-</span>
                                        {:else}
                                            {#if pingInfo?.running}
                                                <span class="mp-ping-running" title={$t('multiplayer.pinging_label')}>
                                                    <span class="mp-ping-value">
                                                        {pingInfo.avgMs !== null ? `${pingInfo.avgMs.toFixed(1)} ms` : '- ms'}
                                                    </span>
                                                    <span class="mp-ping-progress">
                                                        <span style="width: {Math.min(100, (pingInfo.samplesSent / 10) * 100)}%"></span>
                                                    </span>
                                                </span>
                                            {:else if pingInfo}
                                                <button
                                                        type="button"
                                                        class="mp-ping-result"
                                                        class:timeout={pingInfo.samplesReceived === 0 || pingInfo.avgMs === null}
                                                        title={$t('multiplayer.ping_again')}
                                                        disabled={!isConnectedHere || (status !== 'connected' && status !== 'relayed')}
                                                        on:click={() => handlePingPeer(member.userId)}
                                                >
                                                    {#if pingInfo.avgMs !== null && pingInfo.minMs !== null && pingInfo.maxMs !== null}
                                                        {pingInfo.avgMs.toFixed(1)} ms
                                                        <span class="mp-ping-range">
                                                            (min {pingInfo.minMs.toFixed(1)} / max {pingInfo.maxMs.toFixed(1)} ms)
                                                        </span>
                                                    {:else}
                                                        {$t('multiplayer.ping_timeout')}
                                                    {/if}
                                                </button>
                                            {:else}
                                                <button
                                                        type="button"
                                                        class="mp-btn-voice-toggle"
                                                        style="padding: 3px 8px; font-size: 11px;"
                                                        disabled={!isConnectedHere || (status !== 'connected' && status !== 'relayed')}
                                                        on:click={() => handlePingPeer(member.userId)}
                                                >
                                                    {$t('multiplayer.ping_btn')}
                                                </button>
                                            {/if}
                                        {/if}
                                    </td>
                                </tr>
                            {/each}
                            </tbody>
                        </table>
                    </div>

                    <div class="mp-voice-full">
                        <div class="mp-voice-lobby-col">
                            <div class="mp-voice-toolbar">
                                <span class="mp-section-label" style="padding: 0;">
                                    {$t('multiplayer.voice_channel')}
                                </span>

                                <div class="mp-voice-controls">
                                    <button
                                            type="button"
                                            class="mp-btn-voice-toggle"
                                            on:click={openVoiceSettingsModal}
                                    >
                                        {$t('multiplayer.voice_settings')}
                                    </button>

                                    {#if mpStatus.stream?.active}
                                        <button
                                                type="button"
                                                class="mp-btn-voice-toggle active-alert"
                                                on:click={handleStopStream}
                                        >
                                            {$t('multiplayer.stop_share_screen')}
                                        </button>
                                    {:else}
                                        <button
                                                type="button"
                                                class="mp-btn-voice-toggle"
                                                disabled={!isConnectedHere || startingStream}
                                                on:click={handleStartStream}
                                        >
                                            {startingStream ? $t('multiplayer.selection_open') : $t('multiplayer.share_screen')}
                                        </button>
                                    {/if}

                                    <button
                                            type="button"
                                            class="mp-btn-voice-toggle"
                                            class:active-alert={mpStatus.voice.muted}
                                            on:click={handleToggleMute}
                                            title={$t('multiplayer.mute_mic')}
                                    >
                                        {mpStatus.voice.muted ? $t('multiplayer.muted_label') : $t('multiplayer.mic_label')}
                                    </button>

                                    <button
                                            type="button"
                                            class="mp-btn-voice-toggle"
                                            class:active-alert={mpStatus.voice.deafened}
                                            on:click={handleToggleDeafen}
                                            title={$t('multiplayer.deafen')}
                                    >
                                        {mpStatus.voice.deafened ? $t('multiplayer.deaf_label') : $t('multiplayer.audio_label')}
                                    </button>

                                    <button
                                            type="button"
                                            class="mp-btn-primary"
                                            style="background-color: {mpStatus.voice.inVoice ? '#ef4444' : '#3b82f6'};"
                                            disabled={!isConnectedHere}
                                            on:click={handleToggleVoiceChannel}
                                    >
                                        {mpStatus.voice.inVoice ? $t('multiplayer.leave_voice') : $t('multiplayer.join_voice')}
                                    </button>
                                </div>
                            </div>

                            <div class="mp-voice-tree">
                                {#if !isConnectedHere}
                                    <div class="mp-empty">{$t('multiplayer.connect_lan_for_voice')}</div>
                                {:else}
                                    {#if mpStatus.voice.inVoice}
                                        {@const amSpeaking = !mpStatus.voice.muted && !mpStatus.voice.deafened && liveMicLevel >= mpStatus.voice.volumeGate}
                                        <div class="mp-voice-user-card" class:speaking={amSpeaking}>
                                            <div class="mp-voice-user-left">
                                                <span class="mp-voice-indicator" class:speaking={amSpeaking}></span>
                                                <span class="mp-voice-username">{$t('chat.you')}</span>
                                            </div>
                                            <div class="mp-voice-badges">
                                                {#if mpStatus.stream?.active}
                                                    <span class="mp-status-tag" style="background: rgba(59,130,246,0.2); border-color: #3b82f6; color: #93c5fd;">{$t('multiplayer.live_badge')}</span>
                                                {/if}
                                                {#if mpStatus.voice.deafened}
                                                    <span class="mp-status-tag">{$t('multiplayer.deaf_label')}</span>
                                                {:else if mpStatus.voice.muted}
                                                    <span class="mp-status-tag">{$t('multiplayer.muted_label')}</span>
                                                {/if}
                                            </div>
                                        </div>
                                    {/if}

                                    {#each mpStatus.peers.filter(p => p.inVoice) as peer (peer.userId)}
                                        <div class="mp-voice-user-card" class:speaking={peer.isSpeaking && !peerLocalMutes[peer.userId]}>
                                            <div class="mp-voice-user-left">
                                                <span class="mp-voice-indicator" class:speaking={peer.isSpeaking && !peerLocalMutes[peer.userId]}></span>
                                                <span class="mp-voice-username">
                                                    {getOrResolveUsername(peer.userId)}
                                                </span>
                                                <div class="mp-voice-badges">
                                                    {#if peer.isStreaming}
                                                        <span class="mp-status-tag" style="background: rgba(59,130,246,0.2); border-color: #3b82f6; color: #93c5fd;">{$t('multiplayer.live_badge')}</span>
                                                    {/if}
                                                    {#if peer.isDeafened}
                                                        <span class="mp-status-tag">{$t('multiplayer.deaf_label')}</span>
                                                    {:else if peer.isMuted}
                                                        <span class="mp-status-tag">{$t('multiplayer.muted_label')}</span>
                                                    {/if}
                                                </div>
                                            </div>

                                            <div class="mp-peer-audio-controls">
                                                <button
                                                        type="button"
                                                        class="mp-btn-voice-toggle"
                                                        class:active-alert={peerLocalMutes[peer.userId]}
                                                        on:click={() => togglePeerLocalMute(peer.userId)}
                                                >
                                                    {peerLocalMutes[peer.userId] ? $t('multiplayer.muted_label') : $t('multiplayer.mute_short')}
                                                </button>
                                                <input
                                                        type="range"
                                                        min="0"
                                                        max="200"
                                                        class="mp-peer-vol-slider"
                                                        bind:value={peerVolumes[peer.userId]}
                                                        on:input={() => handlePeerAudioChange(peer.userId)}
                                                        title={`${peerVolumes[peer.userId] ?? 100}%`}
                                                />
                                            </div>
                                        </div>
                                    {/each}

                                    {#if !mpStatus.voice.inVoice && mpStatus.peers.filter(p => p.inVoice).length === 0}
                                        <div class="mp-empty">{$t('multiplayer.voice_empty')}</div>
                                    {/if}
                                {/if}
                            </div>
                        </div>
                    </div>
                {:else}
                    <div class="mp-empty">
                        <p>{$t('multiplayer.no_lobby_selected')}</p>
                    </div>
                {/if}
            </main>
        </div>

        {#if mpStatus.stream?.active}
            <div class="mp-pip-preview-dock">
                {#if activePopover === 'inputs'}
                    <div class="mp-pip-popover">
                        <div class="mp-pip-popover-title">{$t('multiplayer.pip_inputs_title')}</div>
                        {#if mpStatus.peers.length === 0}
                            <div style="font-size: 12px; opacity: 0.6;">{$t('multiplayer.no_peers_connected')}</div>
                        {:else}
                            {#each mpStatus.peers as peer (peer.userId)}
                                {@const currentMode = mpStatus.stream.peerInputModes?.[peer.userId] ?? 'off'}
                                {@const mouseEnabled = Boolean(mpStatus.stream.peerMouseEnabled?.[peer.userId])}
                                <div class="mp-pip-peer-row">
                                    <span class="mp-pip-peer-name">{getOrResolveUsername(peer.userId)}</span>
                                    <div class="mp-pip-mode-group">
                                        <button
                                                type="button"
                                                class:active={currentMode === 'off'}
                                                on:click={() => setPeerInputMode(peer.userId, 'off')}
                                        >{$t('multiplayer.input_mode_off')}</button>
                                        <button
                                                type="button"
                                                class:active={currentMode === 'controller'}
                                                on:click={() => setPeerInputMode(peer.userId, 'controller')}
                                        >{$t('multiplayer.input_mode_controller')}</button>
                                        <button
                                                type="button"
                                                class:active={currentMode === 'keyboard'}
                                                on:click={() => setPeerInputMode(peer.userId, 'keyboard')}
                                        >{$t('multiplayer.input_mode_keyboard')}</button>
                                        {#if currentMode === 'keyboard'}
                                            <button
                                                    type="button"
                                                    class:active={mouseEnabled}
                                                    on:click={() => togglePeerMouseEnabled(peer.userId)}
                                            >{$t('multiplayer.input_mode_mouse')}</button>
                                        {/if}
                                    </div>
                                </div>
                                {#if currentMode === 'controller'}
                                    {#each streamControllers.filter((c) => c.peerId === peer.userId) as c (c.padId)}
                                        <div class="mp-pip-pad-row">
                                            <span>{$t('multiplayer.pad_label', { values: { n: c.padId + 1 } })}</span>
                                            <select
                                                    class="form-input mp-pip-pad-select"
                                                    value={String(c.player)}
                                                    on:change={(e) => setPadPlayer(c, Number(e.currentTarget.value))}
                                            >
                                                {#each PLAYER_CHOICES as p}
                                                    <option value={String(p)}>{$t('stream_input.player', { values: { n: p + 1 } })}</option>
                                                {/each}
                                            </select>
                                        </div>
                                    {:else}
                                        <div class="mp-pip-pad-empty">{$t('multiplayer.pad_none_yet')}</div>
                                    {/each}
                                {/if}
                            {/each}
                            <div class="mp-pip-pad-hint">{$t('multiplayer.pad_players_hint')}</div>
                        {/if}
                    </div>
                {/if}

                {#if activePopover === 'bitrate'}
                    <div class="mp-pip-popover">
                        <div class="mp-pip-popover-title">{$t('multiplayer.pip_bitrate_title')}</div>
                        <div class="mp-setting-group">
                            <label for="mp-stream-codec">{$t('stream_codec.label')}</label>
                            <select
                                    id="mp-stream-codec"
                                    class="form-input"
                                    value={mpStatus.stream.codec ?? shareCodec}
                                    disabled={shareCodecSwitching}
                                    on:change={(e) => changeShareCodec(e.currentTarget.value)}
                            >
                                <option value="jpeg">{$t('stream_codec.jpeg')}</option>
                                <option value="h264">{$t('stream_codec.h264')}</option>
                            </select>
                            {#if shareCodecSwitching}
                                <div class="mp-pip-pad-hint">{$t('stream_codec.switching')}</div>
                            {:else if shareCodec === 'h264' && mpStatus.stream.codec === 'jpeg'}
                                <div class="mp-pip-pad-hint">{$t('multiplayer.share_h264_unavailable')}</div>
                            {/if}
                        </div>
                        {#if (mpStatus.stream.codec ?? 'jpeg') === 'h264'}
                            <div class="mp-setting-group" style="margin-top: 8px;">
                                <label for="mp-stream-h264-q">{$t('stream_viewer.h264_quality')}</label>
                                <select
                                        id="mp-stream-h264-q"
                                        class="form-input"
                                        value={sharePicture.h264Qp > 0 ? `qp:${sharePicture.h264Qp}` : 'br'}
                                        disabled={shareCodecSwitching}
                                        on:change={(e) => changeH264Quality(e.currentTarget.value)}
                                >
                                    <option value="br">{$t('multiplayer.share_h264_bitrate_mode')}</option>
                                    <optgroup label={$t('stream_viewer.h264_group_qp')}>
                                        {#each H264_QP_CHOICES as qp}
                                            <option value={`qp:${qp}`}>{$t(`stream_viewer.h264_qp_${qp}`)}</option>
                                        {/each}
                                    </optgroup>
                                </select>
                                <div class="mp-pip-pad-hint">{sharePicture.h264Qp > 0 ? $t('stream_viewer.h264_qp_hint') : $t('stream_viewer.h264_bitrate_hint')}</div>
                            </div>
                        {:else}
                            <div class="mp-setting-group" style="margin-top: 8px;">
                                <label for="mp-stream-jpeg-q">{$t('stream_viewer.compression')}</label>
                                <select
                                        id="mp-stream-jpeg-q"
                                        class="form-input"
                                        value={sharePicture.jpegQuality == null ? 'auto' : String(sharePicture.jpegQuality)}
                                        on:change={(e) => changeJpegQuality(e.currentTarget.value)}
                                >
                                    <option value="auto">{$t('multiplayer.jpeg_quality_auto')}</option>
                                    {#each JPEG_QUALITY_CHOICES as q}
                                        <option value={String(q)}>{$t(`stream_viewer.compression_${q}`)}</option>
                                    {/each}
                                </select>
                            </div>
                            <label class="mp-pip-check" style="margin-top: 8px;">
                                <input
                                        type="checkbox"
                                        checked={sharePicture.chroma444}
                                        on:change={(e) => applySharePicture({ chroma444: e.currentTarget.checked })}
                                />
                                <span>{$t('stream_viewer.chroma_444')}</span>
                            </label>
                        {/if}
                        {#if (mpStatus.stream.codec ?? 'jpeg') === 'h264' ? sharePicture.h264Qp === 0 : sharePicture.jpegQuality == null}
                            <div class="mp-setting-group" style="margin-top: 8px;">
                                <label for="mp-stream-bitrate">{$t('multiplayer.stream_bitrate')} ({mpStatus.stream.bitrateKbps} kbps)</label>
                                <input
                                        id="mp-stream-bitrate"
                                        type="range"
                                        min="500"
                                        max={(mpStatus.stream.codec ?? 'jpeg') === 'h264' ? 30000 : 15000}
                                        step="250"
                                        bind:value={mpStatus.stream.bitrateKbps}
                                        on:change={handleStreamSettingChange}
                                />
                            </div>
                        {/if}
                        <div class="mp-setting-group" style="margin-top: 8px;">
                            <label for="mp-stream-res">{$t('stream_viewer.resolution')}</label>
                            <select
                                    id="mp-stream-res"
                                    class="form-input"
                                    value={sharePicture.maxRes}
                                    on:change={(e) => applySharePicture({ maxRes: e.currentTarget.value })}
                            >
                                {#each RESOLUTION_CHOICES as r}
                                    {@const wh = r.split('x')}
                                    <option value={r}>{r === 'full' ? $t('multiplayer.share_resolution_full') : $t('stream_viewer.resolution_cap', { values: { w: wh[0], h: wh[1] } })}</option>
                                {/each}
                            </select>
                        </div>
                        <div class="mp-setting-group" style="margin-top: 8px;">
                            <label for="mp-stream-fps">{$t('stream_viewer.max_fps')}</label>
                            <select
                                    id="mp-stream-fps"
                                    class="form-input"
                                    value={String(sharePicture.maxFps)}
                                    on:change={(e) => applySharePicture({ maxFps: Number(e.currentTarget.value) })}
                            >
                                {#each FPS_CHOICES as f}
                                    <option value={String(f)}>{f === 0 ? $t('stream_viewer.max_fps_unlimited') : $t('multiplayer.fps_option', { values: { n: f } })}</option>
                                {/each}
                            </select>
                        </div>
                        <div class="mp-setting-group" style="margin-top: 8px;">
                            <label for="mp-stream-app-audio">{$t('multiplayer.audio_app_label')}</label>
                            <select
                                    id="mp-stream-app-audio"
                                    class="form-input"
                                    bind:value={mpStatus.stream.audioSourceId}
                                    on:change={handleStreamSettingChange}
                            >
                                <option value={null}>{$t('multiplayer.audio_app_auto')}</option>
                                {#each appAudioSources as src (src.id)}
                                    <option value={src.id}>{src.title}</option>
                                {/each}
                            </select>
                        </div>
                        <div class="mp-setting-group" style="margin-top: 8px;">
                            <label for="mp-stream-vol">{$t('multiplayer.stream_audio_volume')} ({Math.round((mpStatus.stream.audioVolume ?? 1) * 100)}%)</label>
                            <input
                                    id="mp-stream-vol"
                                    type="range"
                                    min="0"
                                    max="2"
                                    step="0.05"
                                    bind:value={mpStatus.stream.audioVolume}
                                    on:input={handleStreamSettingChange}
                            />
                        </div>
                    </div>
                {/if}

                <div class="mp-pip-card">
                    <div class="mp-pip-video-wrap">
                        <LocalStreamPreview
                                wsPort={mpStatus.stream.wsPort ?? 0}
                                alt={$t('multiplayer.stream_preview_alt')}
                                placeholder={$t('multiplayer.initializing_preview')}
                        />
                        <span class="mp-pip-live-badge">{$t('multiplayer.live_badge')}</span>
                    </div>
                    <div class="mp-pip-controls">
                        <button
                                type="button"
                                class="mp-btn-voice-toggle"
                                class:active-tab={activePopover === 'inputs'}
                                on:click={() => togglePopover('inputs')}
                        >
                            {$t('multiplayer.pip_btn_inputs')}
                        </button>
                        <button
                                type="button"
                                class="mp-btn-voice-toggle"
                                class:active-tab={activePopover === 'bitrate'}
                                on:click={() => togglePopover('bitrate')}
                        >
                            {$t('multiplayer.pip_btn_bitrate')}
                        </button>
                        <button
                                type="button"
                                class="mp-btn-danger"
                                style="padding: 4px 10px;"
                                on:click={handleStopStream}
                        >
                            {$t('multiplayer.pip_btn_stop')}
                        </button>
                    </div>
                </div>
            </div>
        {/if}
    </div>
{/if}

<!-- Modal: Voice Settings -->
{#if showVoiceSettingsModal}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <!-- svelte-ignore a11y_click_events_have_key_events -->
    <div class="mp-modal-backdrop" on:click={closeVoiceSettingsModal}>
        <div class="mp-modal-box mp-voice-settings-modal" on:click|stopPropagation>
            <div style="display: flex; justify-content: space-between; align-items: center; margin-bottom: 14px;">
                <h3 style="margin: 0;">{$t('multiplayer.voice_settings')}</h3>
                <button class="mp-btn-voice-toggle" on:click={closeVoiceSettingsModal}>{$t('multiplayer.close')}</button>
            </div>

            <div class="mp-voice-settings-col" style="padding: 0;">
                <div class="mp-setting-group">
                    <label for="mp-mic-select">{$t('multiplayer.mic_input')}</label>
                    <select
                            id="mp-mic-select"
                            class="form-input"
                            bind:value={mpStatus.voice.inputDevice}
                            on:change={handleVoiceSettingChange}
                    >
                        <option value={null}>{$t('multiplayer.default_device')}</option>
                        {#each audioDevices.inputs as dev (dev.id)}
                            <option value={dev.id}>{dev.label}</option>
                        {/each}
                    </select>
                </div>

                <div class="mp-setting-group">
                    <label for="mp-spk-select">{$t('multiplayer.speaker_output')}</label>
                    <select
                            id="mp-spk-select"
                            class="form-input"
                            bind:value={mpStatus.voice.outputDevice}
                            on:change={handleVoiceSettingChange}
                    >
                        <option value={null}>{$t('multiplayer.default_device')}</option>
                        {#each audioDevices.outputs as dev (dev.id)}
                            <option value={dev.id}>{dev.label}</option>
                        {/each}
                    </select>
                </div>

                <div class="mp-setting-group">
                    <label for="mp-mic-vol-slider">
                        {$t('multiplayer.mic_volume')} ({Math.round((mpStatus.voice.inputVolume ?? 1) * 100)}%)
                    </label>
                    <input
                            id="mp-mic-vol-slider"
                            type="range"
                            min="0"
                            max="2"
                            step="0.02"
                            bind:value={mpStatus.voice.inputVolume}
                            on:input={handleVoiceSettingChange}
                    />
                </div>

                <label class="mp-toggle-row">
                    <span>{$t('multiplayer.noise_suppression')}</span>
                    <input
                            type="checkbox"
                            bind:checked={mpStatus.voice.noiseSuppression}
                            on:change={handleVoiceSettingChange}
                    />
                </label>

                <div class="mp-setting-group">
                    <label for="mp-gate-slider">
                        {$t('multiplayer.volume_gate')} ({Math.round(mpStatus.voice.volumeGate * 100)}%)
                    </label>
                    <input
                            id="mp-gate-slider"
                            type="range"
                            min="0"
                            max="0.5"
                            step="0.01"
                            bind:value={mpStatus.voice.volumeGate}
                            on:input={handleVoiceSettingChange}
                    />
                    <div class="mp-gate-meter-bar">
                        <div
                                class="mp-gate-meter-fill"
                                style="width: {Math.min(100, liveMicLevel * 200)}%;"
                        ></div>
                        <div
                                class="mp-gate-threshold-marker"
                                style="left: {Math.min(100, mpStatus.voice.volumeGate * 200)}%;"
                        ></div>
                    </div>
                </div>
            </div>

            <div class="mp-modal-actions" style="margin-top: 18px;">
                <button class="mp-btn-primary" on:click={closeVoiceSettingsModal}>
                    {$t('common.save')}
                </button>
            </div>
        </div>
    </div>
{/if}

<!-- Modal: Create New Virtual LAN Lobby -->
{#if showCreateLobbyModal}
    <div class="mp-modal-backdrop">
        <div class="mp-modal-box">
            <h3>{$t('multiplayer.create_lobby')}</h3>
            <input
                    type="text"
                    class="mp-input"
                    placeholder={$t('multiplayer.lobby_name_placeholder')}
                    bind:value={newLobbyName}
                    style="width: 100%; margin: 12px 0;"
                    on:keydown={(e) => e.key === 'Enter' && handleCreateLobbySubmit()}
            />
            <div class="mp-modal-actions">
                <button class="mp-btn-voice-toggle" on:click={() => showCreateLobbyModal = false}>
                    {$t('common.cancel')}
                </button>
                <button class="mp-btn-primary" on:click={handleCreateLobbySubmit}>
                    {$t('chat.create')}
                </button>
            </div>
        </div>
    </div>
{/if}

<!-- Modal: Join Existing Lobby by UUID -->
{#if showJoinByIdModal}
    <div class="mp-modal-backdrop">
        <div class="mp-modal-box">
            <h3>{$t('multiplayer.join_by_id')}</h3>
            <input
                    type="text"
                    class="mp-input"
                    placeholder={$t('multiplayer.paste_id_placeholder')}
                    bind:value={joinNetworkIdInput}
                    style="width: 100%; margin: 12px 0;"
            />
            <div class="mp-modal-actions">
                <button class="mp-btn-voice-toggle" on:click={() => showJoinByIdModal = false}>
                    {$t('common.cancel')}
                </button>
                <button class="mp-btn-primary" on:click={handleJoinByIdSubmit}>
                    {$t('multiplayer.join_btn')}
                </button>
            </div>
        </div>
    </div>
{/if}

<!-- Modal: Invite Friends via Chat Message -->
{#if showInviteModal}
    <FriendPickerModal
            friendIds={friends.map(f => f.id)}
            excludeIds={members.map(m => m.userId)}
            title={$t('multiplayer.invite_friend')}
            subtitle={$t('multiplayer.invite_subtitle')}
            confirmLabel={$t('multiplayer.send_invite_btn')}
            busy={sendingInvites}
            onConfirm={handleInviteFriendsSubmit}
            onCancel={() => showInviteModal = false}
    />
{/if}

{#if confirmingLeave}
    <ConfirmDialog
            title={$t('multiplayer.leave_lobby')}
            message={$t('multiplayer.leave_confirm')}
            confirmLabel={$t('multiplayer.leave_lobby')}
            danger={true}
            onConfirm={handleLeaveLobby}
            onCancel={() => (confirmingLeave = false)}
    />
{/if}
