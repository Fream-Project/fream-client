<script lang="ts">
    import { can } from '#lib/stores/permissionStore.ts';
    import { releaseMedia } from '#lib/videoLoop.ts';
    import '#lib/styles/chat.css';
    import { onMount, onDestroy, afterUpdate, tick } from 'svelte';
    import { t } from 'svelte-i18n';
    import { get } from 'svelte/store';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import {
        fetchUserChats,
        fetchChatMessages,
        sendMessage,
        createChat,
        leaveChat,
        sortChatsByActivity,
        type Chat,
        type RawMessage,
        type DataMessage,
        type SystemMessage
    } from '#lib/api/messaging.ts';
    import {
        fetchCurrentUserId,
        fetchFriendState,
        handleFriendRequest,
        type FriendState
    } from '#lib/api.ts';
    import { getAuthorizedMediaUrl, fetchMediaInfo } from '#lib/media.ts';
    import GifPicker from '#lib/components/GifPicker.svelte';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import FriendPickerModal from '#lib/components/FriendPickerModal.svelte';
    import UserSearchModal from '#lib/components/UserSearchModal.svelte';
    import ConfirmDialog from '#lib/components/ConfirmDialog.svelte';
    import { userCard } from '#lib/userCard.ts';
    import { userSummaries, resolveUser, resolveUsers } from '#lib/users.ts';
    import {
        parseLobbyInviteText,
        parseGameInviteText,
        joinNetwork,
        fetchNetworkMembers,
        getMultiplayerStatus,
        connectToVirtualLan,
        type GameInvitePayload
    } from '#lib/api/multiplayer.ts';
    import { acceptGameInvite } from '#lib/gameInvites.ts';
    import { LaunchCancelled } from '#lib/saveConflicts.ts';
    import { openMultiplayerWindow } from '#lib/utils/layout.ts';

    let chats: Chat[] = [];
    let friendState: FriendState = { friendIds: [], incomingIds: [], outgoingIds: [] };
    let activeChatId: string | null = null;
    let confirmingLeave = false;
    let messages: RawMessage[] = [];
    let messageText = '';
    let selectedFile: File | null = null;
    let currentUserId = '';

    let unreadChatIds = new Set<string>();
    let usernameCache: Record<string, string> = {};

    let showGifPicker = false;
    let showEmojiPicker = false;
    let showCreateChatModal = false;
    let creatingChat = false;
    let showUserSearch = false;
    let chatFilter = '';
    let requestBusyIds: string[] = [];

    let unlistenChatMessage: UnlistenFn | null = null;
    let unlistenOpenChat: UnlistenFn | null = null;
    let unlistenSystem: UnlistenFn | null = null;
    let fileInput: HTMLInputElement;
    let textInput: HTMLInputElement;
    let messagesContainer: HTMLDivElement;

    let userWasAtBottom = true;
    let toastMessage: string | null = null;
    let toastTimeout: ReturnType<typeof setTimeout>;

    const emojiList = [
        '😀', '😃', '😄', '😁', '😆', '😅', '😂', '🤣', '🥲', '🥹', '😊', '😇', '🙂', '🙃', '😉', '😌', '😍', '🥰', '😘', '😗', '😙', '😚', '😋', '😛', '😝', '😜', '🤪', '🤨', '🧐', '🤓', '😎', '🥸', '🤩', '🥳', '😏', '😒', '😞', '😔', '😟', '😕', '🙁', '☹️', '😣', '😖', '😫', '😩', '🥺', '😢', '😭', '😮‍💨', '😤', '😠', '😡', '🤬', '🤯', '😳', '🥵', '🥶', '😱', '😨', '😰', '😥', '😓', '🫣', '🤗', '🫡', '🤔', '🫣', '🤭', '🫢', '🫡', '🤫', '🫠', '🤥', '😶', '😶‍🌫️', '😐', '😑', '😬', '🫨', '🙄', '😯', '😦', '😧', '😮', '😲', '🥱', '😴', '🤤', '😪', '😵', '😵‍💫', '🤐', '🥴', '🤢', '🤮', '🤧', '😷', '🤒', '🤕', '🤑', '🤠', '😈', '👿', '👹', '👺', '🤡', '💩', '👻', '💀', '☠️', '👽', '👾', '🤖', '🎃'
    ];

    /**
     * Shows a short message
     * @param msg: string text
     */
    function showToast(msg: string) {
        toastMessage = msg;
        clearTimeout(toastTimeout);
        toastTimeout = setTimeout(() => {
            toastMessage = null;
        }, 3000);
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
     * Loads the chat list, newest message first. `preferredChatId` is opened if it exists
     * @param preferredChatId: string | null
     */
    async function loadChats(preferredChatId: string | null = null) {
        try {
            chats = sortChatsByActivity(await fetchUserChats());

            const allUserIds = new Set<string>();
            chats.forEach(c => c.chattersIds.forEach(id => allUserIds.add(id)));
            for (const id of allUserIds) {
                void resolveUsername(id);
            }

            if (preferredChatId && chats.some(c => c.id === preferredChatId)) {
                await selectChat(preferredChatId);
            } else if (chats.length > 0 && !activeChatId) {
                await selectChat(chats[0].id);
            }
        } catch (e) {
            console.error('Error loading chats:', e);
        }
    }

    /**
     * Loads friends and requests
     */
    async function loadFriendState() {
        try {
            friendState = await fetchFriendState();
            void resolveUsers([...friendState.friendIds, ...friendState.incomingIds, ...friendState.outgoingIds]);
        } catch (e) {
            console.error('Error loading friends:', e);
        }
    }

    /**
     * Moves a chat to its place after a new message, newest first
     * @param chatId: string
     * @param timestamp: string | undefined
     */
    function bumpChat(chatId: string, timestamp: string | undefined) {
        if (!timestamp) return;
        chats = sortChatsByActivity(
            chats.map(c => (c.id === chatId && (c.lastMessageAt ?? '') < timestamp ? { ...c, lastMessageAt: timestamp } : c))
        );
    }

    /**
     * Accepts or declines a request
     * @param userId: string user
     * @param status: 'accept' | 'decline' answer
     */
    async function respondToRequest(userId: string, status: 'accept' | 'decline') {
        requestBusyIds = [...requestBusyIds, userId];
        try {
            await handleFriendRequest(userId, status);
            await loadFriendState();
        } catch (e: any) {
            showToast(e?.message || get(t)('error.generic'));
        } finally {
            requestBusyIds = requestBusyIds.filter(id => id !== userId);
        }
    }

    /**
     * Opens the 1:1 chat with a friend, creating it on first use
     * @param friendId: string
     */
    async function openDirectChat(friendId: string) {
        const existing = chats.find(
            c => c.chattersIds.length === 2 && c.chattersIds.includes(friendId) && c.chattersIds.includes(currentUserId)
        );
        if (existing) {
            await selectChat(existing.id);
            return;
        }
        try {
            const chatId = await createChat([friendId]);
            await loadChats(chatId);
        } catch (e: any) {
            showToast(e?.message || get(t)('error.generic'));
        }
    }

    /**
     * The other person of a 1:1 chat, for its picture, null for groups
     * @param chat: Chat
     * @return string | null
     */
    function directPartner(chat: Chat): string | null {
        const others = chat.chattersIds.filter(id => id !== currentUserId);
        return others.length === 1 ? others[0] : null;
    }

    /**
     * Name of a user, cached
     * @param userId: string user id
     * @return Promise<string> Name
     */
    async function resolveUsername(userId: string): Promise<string> {
        if (!userId) return get(t)('chat.unknown_user');
        if (userId === currentUserId) return get(t)('chat.you');
        if (usernameCache[userId]) return usernameCache[userId];

        const { name } = await resolveUser(userId);
        usernameCache[userId] = name;
        usernameCache = { ...usernameCache };
        return name;
    }

    /**
     * Opens a chat
     * @param chatId: string chat id
     */
    async function selectChat(chatId: string) {
        activeChatId = chatId;
        showEmojiPicker = false;
        showGifPicker = false;

        if (unreadChatIds.has(chatId)) {
            unreadChatIds.delete(chatId);
            unreadChatIds = new Set(unreadChatIds);
        }

        try {
            messages = await fetchChatMessages(chatId);
            // Names fill in as they arrive, the messages show at once
            void resolveChatUsernames(messages);
            await tick();
            scrollToBottom(true);
        } catch (e) {
            console.error('Error fetching messages for chat:', e);
        }
    }

    /**
     * Loads the names of the senders
     * @param msgs: RawMessage[] messages
     */
    async function resolveChatUsernames(msgs: RawMessage[]) {
        const uniqueSenderIds = new Set<string>();
        for (const m of msgs) {
            if (m.message && m.message.senderId) {
                uniqueSenderIds.add(m.message.senderId);
            }
        }
        await Promise.all([...uniqueSenderIds].map(resolveUsername));
    }

    /**
     * Text or media part
     * @param raw: RawMessage message
     * @return DataMessage | null Data message, null if system
     */
    function getDataMessage(raw: RawMessage): DataMessage | null {
        if (raw.message && ('content' in raw.message || 'mediaId' in raw.message)) {
            return raw.message as DataMessage;
        }
        return null;
    }

    /**
     * System part
     * @param raw: RawMessage message
     * @return SystemMessage | null System message, null if none
     */
    function getSystemMessage(raw: RawMessage): SystemMessage | null {
        if (raw.message && 'systemMessageType' in raw.message) {
            return raw.message as SystemMessage;
        }
        return null;
    }

    /**
     * Remembers if the user is at the bottom
     */
    function handleScroll() {
        if (!messagesContainer) return;
        const threshold = 80;
        const position = messagesContainer.scrollHeight - messagesContainer.scrollTop - messagesContainer.clientHeight;
        userWasAtBottom = position <= threshold;
    }

    /**
     * Scrolls to the newest message
     * @param force: boolean even when scrolled up
     */
    function scrollToBottom(force = false) {
        if (!messagesContainer) return;
        if (force || userWasAtBottom) {
            messagesContainer.scrollTop = messagesContainer.scrollHeight;
        }
    }

    afterUpdate(() => {
        scrollToBottom();
    });

    /**
     * Adds an emoji to the input
     * @param emoji: string emoji
     */
    function addEmoji(emoji: string) {
        messageText += emoji;
        showEmojiPicker = false;
        textInput?.focus();
    }

    /**
     * Takes the chosen file
     * @param event: Event input event
     */
    function handleFileSelect(event: Event) {
        const input = event.target as HTMLInputElement;
        if (input.files && input.files.length > 0) {
            selectedFile = input.files[0];
        }
    }

    /**
     * Removes the chosen file
     */
    function removeSelectedFile() {
        selectedFile = null;
        if (fileInput) fileInput.value = '';
    }

    /**
     * Sends text and file
     */
    async function handleSendMessage() {
        if ((!messageText.trim() && !selectedFile) || !activeChatId) return;

        const textToSend = messageText.trim();
        const fileToSend = selectedFile;

        messageText = '';
        removeSelectedFile();

        try {
            const sentMsg = await sendMessage(activeChatId, textToSend || null, fileToSend);
            messages = [...messages, sentMsg];
            bumpChat(activeChatId, sentMsg.message?.timestamp);
            await tick();
            scrollToBottom(true);
        } catch (e: any) {
            console.error('Failed to send message:', e);
            showToast(e.message || 'Error sending message.');
        }
    }

    /**
     * Sends a GIF
     * @param event: CustomEvent<string> GIF URL event
     */
    async function handleGifSelect(event: CustomEvent<string>) {
        showGifPicker = false;
        if (!activeChatId) return;

        const gifUrl = event.detail;
        try {
            const response = await fetch(gifUrl);
            const blob = await response.blob();
            const gifFile = new File([blob], 'animation.gif', { type: 'image/gif' });

            const sentMsg = await sendMessage(activeChatId, null, gifFile);
            messages = [...messages, sentMsg];
            bumpChat(activeChatId, sentMsg.message?.timestamp);
            await tick();
            scrollToBottom(true);
        } catch (e: any) {
            console.error('Failed to send GIF:', e);
            showToast(e.message || 'Error sending GIF.');
        }
    }

    /**
     * Creates a chat
     * @param targetIds: string[] members
     */
    async function handleCreateChatSubmit(targetIds: string[]) {
        if (targetIds.length === 0) return;
        if (targetIds.length > 1 && !get(can)('chat.group.create')) {
            showToast(get(t)('common.no_permission'));
            return;
        }
        creatingChat = true;
        try {
            const newChatId = await createChat(targetIds);
            showCreateChatModal = false;
            await loadChats(newChatId);
        } catch (e: any) {
            console.error('Error creating chat:', e);
            showToast(e?.message || get(t)('error.generic'));
        } finally {
            creatingChat = false;
        }
    }

    /**
     * Asks whether the open chat should be left, see `handleLeaveChat`
     */
    function askLeaveChat() {
        if (activeChatId) confirmingLeave = true;
    }

    /**
     * Leaves the chat, after the question of `askLeaveChat` was confirmed
     */
    async function handleLeaveChat() {
        confirmingLeave = false;
        if (!activeChatId) return;

        try {
            await leaveChat(activeChatId);
            chats = chats.filter(c => c.id !== activeChatId);
            activeChatId = chats.length > 0 ? chats[0].id : null;
            if (activeChatId) selectChat(activeChatId);
        } catch (e) {
            console.error('Failed to leave chat:', e);
        }
    }

    /**
     * Title of a chat, its name or the names of the partners
     * @param chat: Chat
     */
    $: getChatTitle = (chat: Chat): string => {
        if (!chat || !chat.chattersIds) return $t('chat.default_chat_title');
        const names = chat.chattersIds
            .filter(id => id !== currentUserId)
            .map(id => usernameCache[id] || $userSummaries[id]?.name)
            .filter(Boolean);

        if (names.length === 0) return $t('chat.my_chat');
        return names.join(', ');
    };

    /**
     * Sends on Enter
     * @param e: KeyboardEvent event
     */
    function handleKeyDown(e: KeyboardEvent) {
        if (e.key === 'Enter') {
            handleSendMessage();
        }
    }

    /**
     * Video id of a YouTube link
     * @param text: string text
     * @return string | null Id, null if none
     */
    function extractYouTubeId(text: string): string | null {
        if (!text) return null;
        const regex = /(?:https?:\/\/)?(?:www\.)?(?:youtube\.com\/(?:watch\?v=|embed\/|v\/|shorts\/)|youtu\.be\/)([a-zA-Z0-9_-]{11})/;
        const match = text.match(regex);
        return match ? match[1] : null;
    }

    /**
     * Message as safe HTML with links
     * @param text: string text
     * @return string HTML
     */
    function formatMessageText(text: string): string {
        if (!text) return '';
        const escaped = text
            .replace(/&/g, '&amp;')
            .replace(/</g, '&lt;')
            .replace(/>/g, '&gt;')
            .replace(/"/g, '&quot;')
            .replace(/'/g, '&#039;');

        const urlRegex = /(https?:\/\/[^\s<]+)/g;
        return escaped.replace(urlRegex, (url) => {
            return `<a href="${url}" target="_blank" rel="noopener noreferrer" class="chat-link">${url}</a>`;
        });
    }

    /**
     * Saves an attachment under the name it was uploaded with, the server stores it under its id
     * @param mediaId: string media id
     */
    async function downloadAttachment(mediaId: string) {
        if (!mediaId) return;
        try {
            const url = getAuthorizedMediaUrl(mediaId);
            const [response, info] = await Promise.all([fetch(url), fetchMediaInfo(mediaId).catch(() => null)]);
            if (!response.ok) throw new Error(`HTTP Error: ${response.status}`);

            const blob = await response.blob();
            const blobUrl = URL.createObjectURL(blob);
            const a = document.createElement('a');
            a.href = blobUrl;
            a.download = info?.originalFilename || mediaId;
            document.body.appendChild(a);
            a.click();
            document.body.removeChild(a);
            URL.revokeObjectURL(blobUrl);

            showToast(get(t)('chat.save_success'));
        } catch (e) {
            console.error('Download attachment error:', e);
        }
    }

    /**
     * Joins a game invite
     * @param invite: GameInvitePayload invite
     */
    async function handleAcceptGameInvite(invite: GameInvitePayload) {
        try {
            showToast(get(t)('game_invite.joining'));
            const outcome = await acceptGameInvite(currentUserId, invite);
            showToast(get(t)(`game_invite.${outcome}`));
        } catch (e: any) {
            if (e instanceof LaunchCancelled) {
                showToast(get(t)('saves.launch_cancelled'));
                return;
            }
            console.error('Failed to accept game invite:', e);
            showToast(typeof e === 'string' ? e : (e?.message || get(t)('error.generic')));
        }
    }

    /**
     * Joins a lobby invite
     * @param networkId: string lobby id
     */
    async function handleAcceptLobbyInvite(networkId: string) {
        try {
            try {
                await joinNetwork(networkId);
            } catch {
                // Ignore 409 conflict if user is already a member of the lobby
            }

            localStorage.setItem('fream_selected_network_id', networkId);

            const status = await getMultiplayerStatus();
            if (status.activeNetworkId !== networkId) {
                const members = await fetchNetworkMembers(networkId);
                const myMember = members.find(m => m.userId === currentUserId);
                if (myMember) {
                    await connectToVirtualLan(
                        networkId,
                        currentUserId,
                        myMember.virtualIpAddress,
                        myMember.virtualMacAddress,
                        members
                    );
                }
            }

            await openMultiplayerWindow();
        } catch (e: any) {
            console.error('Failed to accept lobby invite:', e);
            showToast(typeof e === 'string' ? e : (e?.message || get(t)('error.generic')));
        }
    }

    onMount(async () => {
        await resolveCurrentUser();
        // A notification opens the window with `?chat=<id>`, or sends `fream://open-chat` when it is open
        const requestedChat = new URLSearchParams(window.location.search).get('chat');
        await Promise.all([loadChats(requestedChat), loadFriendState()]);

        unlistenOpenChat = await listen<string>('fream://open-chat', async (event) => {
            const chatId = event.payload;
            if (!chatId) return;
            if (chats.some(c => c.id === chatId)) {
                await selectChat(chatId);
            } else {
                await loadChats(chatId);
            }
        });

        // Friend requests / acceptances arrive as system events
        unlistenSystem = await listen('fream://system-event', () => {
            void loadFriendState();
        });

        unlistenChatMessage = await listen('fream://chat-message', async (event: any) => {
            let rawMsg: RawMessage = event.payload;
            if (typeof rawMsg === 'string') {
                try { rawMsg = JSON.parse(rawMsg); } catch {}
            }

            if (rawMsg.chatIds) {
                if (rawMsg.chatIds.some(id => !chats.some(c => c.id === id))) {
                    // Someone started a new chat with us
                    await loadChats();
                }
                for (const cId of rawMsg.chatIds) {
                    bumpChat(cId, rawMsg.message?.timestamp);
                }
                for (const cId of rawMsg.chatIds) {
                    if (cId !== activeChatId) {
                        unreadChatIds.add(cId);
                        unreadChatIds = new Set(unreadChatIds);
                    }
                }
            }

            if (rawMsg.chatIds && activeChatId && rawMsg.chatIds.includes(activeChatId)) {
                messages = [...messages, rawMsg];

                if (rawMsg.message && rawMsg.message.senderId) {
                    await resolveUsername(rawMsg.message.senderId);
                }

                const sysMsg = getSystemMessage(rawMsg);
                if (sysMsg && sysMsg.systemMessageType === 'USER_LEFT') {
                    const activeChat = chats.find(c => c.id === activeChatId);
                    if (activeChat) {
                        activeChat.chattersIds = activeChat.chattersIds.filter(id => id !== sysMsg.senderId);
                        chats = [...chats];
                    }
                }
            }
        });
    });

    onDestroy(() => {
        if (unlistenChatMessage) unlistenChatMessage();
        if (unlistenOpenChat) unlistenOpenChat();
        if (unlistenSystem) unlistenSystem();
    });

    /**
     * Chats whose title matches the filter, the name arguments only make the statement re-run once names load
     * @param list: Chat[]
     * @param filter: string
     * @param title: (chat: Chat) => string
     * @return Chat[]
     */
    function filterChats(list: Chat[], filter: string, title: (chat: Chat) => string): Chat[] {
        const q = filter.trim().toLowerCase();
        return q ? list.filter(c => title(c).toLowerCase().includes(q)) : list;
    }
    $: visibleChats = filterChats(chats, chatFilter, getChatTitle);
    $: sortedFriendIds = [...friendState.friendIds].sort((a, b) =>
        ($userSummaries[a]?.name ?? '').localeCompare($userSummaries[b]?.name ?? '')
    );
</script>

<div class="native-chat-container">
    {#if toastMessage}
        <div class="chat-toast">
            {toastMessage}
        </div>
    {/if}

    <div class="chat-body">
        <aside class="chat-sidebar">
            <div class="chat-sidebar-header">
                <div class="chat-filter">
                    <svg class="chat-filter-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true">
                        <circle cx="11" cy="11" r="7"/>
                        <path d="M20 20l-3.5-3.5" stroke-linecap="round"/>
                    </svg>
                    <input type="text" placeholder={$t('chat.filter_chats')} bind:value={chatFilter} />
                </div>
                <button class="btn-icon-add" title={$t('chat.add_friend')} aria-label={$t('chat.add_friend')} on:click={() => showUserSearch = true}
                        disabled={!$can('users.search')}>
                    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                        <circle cx="9" cy="8" r="4"/>
                        <path d="M2 21c0-3.9 3.1-7 7-7s7 3.1 7 7"/>
                        <path d="M19 8v6M16 11h6"/>
                    </svg>
                </button>
                <button class="btn-icon-add" title={$t('chat.create_chat')} aria-label={$t('chat.create_chat')} on:click={() => showCreateChatModal = true}>
                    <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                        <path d="M21 12a8 8 0 0 1-11.6 7.1L4 20l1-4.6A8 8 0 1 1 21 12z"/>
                        <path d="M12 9v6M9 12h6"/>
                    </svg>
                </button>
            </div>

            <div class="friends-scroll-list">
                {#if friendState.incomingIds.length > 0}
                    <div class="section-label">{$t('chat.friend_requests')} <span class="section-count">{friendState.incomingIds.length}</span></div>
                    {#each friendState.incomingIds as requesterId (requesterId)}
                        <div class="friend-item request-item">
                            <div class="avatar-container"><UserAvatar userId={requesterId} size={32} /></div>
                            <div class="friend-info">
                                <span class="friend-name" use:userCard={requesterId}>{$userSummaries[requesterId]?.name ?? ''}</span>
                                <span class="friend-subtext">{$t('chat.wants_to_be_friends')}</span>
                            </div>
                            <button
                                    class="btn-request accept"
                                    title={$t('profile.accept')}
                                    aria-label={$t('profile.accept')}
                                    disabled={requestBusyIds.includes(requesterId)}
                                    on:click={() => respondToRequest(requesterId, 'accept')}
                            >
                                <svg viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M3 8.5l3 3 7-7" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>
                            </button>
                            <button
                                    class="btn-request decline"
                                    title={$t('profile.decline')}
                                    aria-label={$t('profile.decline')}
                                    disabled={requestBusyIds.includes(requesterId)}
                                    on:click={() => respondToRequest(requesterId, 'decline')}
                            >
                                <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true"><path d="M3 3l10 10M13 3L3 13" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>
                            </button>
                        </div>
                    {/each}
                {/if}

                {#if friendState.outgoingIds.length > 0}
                    <div class="section-label">{$t('chat.sent_requests')}</div>
                    {#each friendState.outgoingIds as targetId (targetId)}
                        <div class="friend-item request-item">
                            <div class="avatar-container"><UserAvatar userId={targetId} size={32} /></div>
                            <div class="friend-info">
                                <span class="friend-name" use:userCard={targetId}>{$userSummaries[targetId]?.name ?? ''}</span>
                                <span class="friend-subtext">{$t('chat.request_pending')}</span>
                            </div>
                        </div>
                    {/each}
                {/if}

                <div class="section-label">{$t('chat.your_chats')}</div>
                {#each visibleChats as chat (chat.id)}
                    {@const isUnread = unreadChatIds.has(chat.id)}
                    {@const partner = directPartner(chat)}
                    <button
                            class="friend-item"
                            class:active={activeChatId === chat.id}
                            class:has-unread={isUnread}
                            on:click={() => selectChat(chat.id)}
                    >
                        <div class="avatar-container">
                            {#if partner}
                                <UserAvatar userId={partner} size={32} />
                            {:else}
                                <div class="group-avatar">
                                    {getChatTitle(chat).charAt(0).toUpperCase()}
                                </div>
                            {/if}
                            {#if isUnread}
                                <span class="unread-dot"></span>
                            {/if}
                        </div>
                        <div class="friend-info">
                            <span class="friend-name" class:unread-text={isUnread} use:userCard={partner}>{getChatTitle(chat)}</span>
                            {#if chat.chattersIds.length > 2}
                                <span class="friend-subtext">{chat.chattersIds.length} {$t('chat.members')}</span>
                            {/if}
                        </div>
                    </button>
                {:else}
                    <div class="sidebar-empty">{chatFilter.trim() ? $t('chat.no_chat_match') : $t('chat.no_chats')}</div>
                {/each}

                <div class="section-label">{$t('chat.friends_list')} <span class="section-count">{friendState.friendIds.length}</span></div>
                {#each sortedFriendIds as friendId (friendId)}
                    <button class="friend-item" on:click={() => openDirectChat(friendId)} title={$t('chat.open_direct_chat')}>
                        <div class="avatar-container"><UserAvatar userId={friendId} size={32} /></div>
                        <div class="friend-info">
                            <span class="friend-name" use:userCard={friendId}>{$userSummaries[friendId]?.name ?? ''}</span>
                        </div>
                    </button>
                {:else}
                    <div class="sidebar-empty">{$t('chat.no_friends_yet')}</div>
                {/each}
            </div>
        </aside>

        <main class="chat-main">
            {#if activeChatId}
                {@const activeChat = chats.find(c => c.id === activeChatId)}
                <div class="active-chat-header">
                    <div>
                        <h3>{activeChat ? getChatTitle(activeChat) : $t('chat.default_chat_title')}</h3>
                    </div>
                    <button class="btn-leave-chat" on:click={askLeaveChat}>
                        {$t('chat.leave_chat')}
                    </button>
                </div>

                <div class="messages-container" bind:this={messagesContainer} on:scroll={handleScroll}>
                    {#each messages as msg}
                        {@const dataMsg = getDataMessage(msg)}
                        {@const sysMsg = getSystemMessage(msg)}

                        {#if sysMsg}
                            <div class="system-message-row">
                                <span class="system-message-text">
                                    {usernameCache[sysMsg.senderId] || $t('chat.default_user_name')}
                                    {sysMsg.systemMessageType === 'USER_LEFT' ? $t('chat.user_left_notice') : ''}
                                </span>
                            </div>
                        {:else if dataMsg}
                            {@const isMe = dataMsg.senderId === currentUserId}
                            {@const mime = dataMsg.mimeType || ''}
                            {@const isImage = mime.startsWith('image/')}
                            {@const isVideo = mime.startsWith('video/')}
                            {@const isAudio = mime.startsWith('audio/')}
                            {@const mediaUrl = dataMsg.mediaId ? getAuthorizedMediaUrl(dataMsg.mediaId) : ''}
                            {@const senderName = usernameCache[dataMsg.senderId] || $t('chat.default_user_name')}

                            <div class="message-bubble-row" class:me={isMe}>
                                {#if !isMe}
                                    <div class="message-avatar"><UserAvatar userId={dataMsg.senderId} size={30} /></div>
                                {/if}
                                <div class="message-wrapper">
                                    {#if !isMe}
                                        <div class="message-sender-name"><span use:userCard={dataMsg.senderId}>{senderName}</span></div>
                                    {/if}

                                    <div class="message-bubble">
                                        {#if dataMsg.content}
                                            {@const gameInvite = parseGameInviteText(dataMsg.content)}
                                            {@const lobbyInvite = parseLobbyInviteText(dataMsg.content)}
                                            {#if gameInvite}
                                                <div class="lobby-invite-card">
                                                    <div class="lobby-invite-title">
                                                        {$t('multiplayer.game_invite_title')}
                                                    </div>
                                                    <div class="lobby-invite-name">{gameInvite.gameTitle}</div>
                                                    {#if gameInvite.lobbyName}
                                                        <div style="font-size: 11px; opacity: 0.7;">{gameInvite.lobbyName}</div>
                                                    {/if}
                                                    <button
                                                            type="button"
                                                            class="btn-join-lobby-invite"
                                                            on:click={() => handleAcceptGameInvite(gameInvite)}
                                                    >
                                                        {$t('multiplayer.join_game_btn')}
                                                    </button>
                                                </div>
                                            {:else if lobbyInvite}
                                                <div class="lobby-invite-card">
                                                    <div class="lobby-invite-title">
                                                        {$t('multiplayer.chat_invite_title')}
                                                    </div>
                                                    <div class="lobby-invite-name">{lobbyInvite.lobbyName}</div>
                                                    <button
                                                            type="button"
                                                            class="btn-join-lobby-invite"
                                                            on:click={() => handleAcceptLobbyInvite(lobbyInvite.networkId)}
                                                    >
                                                        {$t('multiplayer.join_btn')}
                                                    </button>
                                                </div>
                                            {:else}
                                                {@const ytId = extractYouTubeId(dataMsg.content)}
                                                <p class="message-text">{@html formatMessageText(dataMsg.content)}</p>

                                                {#if ytId}
                                                    <div class="youtube-embed-container">
                                                        <iframe
                                                                src="https://www.youtube-nocookie.com/embed/{ytId}"
                                                                title="YouTube video player"
                                                                frameborder="0"
                                                                allow="accelerometer; autoplay; clipboard-write; encrypted-media; gyroscope; picture-in-picture"
                                                                allowfullscreen
                                                        ></iframe>
                                                    </div>
                                                {/if}
                                            {/if}
                                        {/if}

                                        {#if dataMsg.mediaId}
                                            {#if isImage}
                                                <div class="attachment-box">
                                                    <img src={mediaUrl} alt={$t('chat.attachment')} class="message-media" />
                                                    <button class="btn-save-attachment" title={$t('chat.save_image')} on:click={() => downloadAttachment(dataMsg.mediaId!)}>
                                                        <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                                            <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
                                                            <polyline points="7 10 12 15 17 10"/>
                                                            <line x1="12" y1="15" x2="12" y2="3"/>
                                                        </svg>
                                                    </button>
                                                </div>

                                            {:else if isVideo}
                                                <div class="attachment-box">
                                                    <!-- svelte-ignore a11y-media-has-caption -->
                                                    <video use:releaseMedia src={mediaUrl} controls class="message-media" preload="metadata"></video>
                                                    <button class="btn-save-attachment" title={$t('chat.save_image')} on:click={() => downloadAttachment(dataMsg.mediaId!)}>
                                                        <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                                            <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
                                                            <polyline points="7 10 12 15 17 10"/>
                                                            <line x1="12" y1="15" x2="12" y2="3"/>
                                                        </svg>
                                                    </button>
                                                </div>

                                            {:else if isAudio}
                                                <div class="attachment-box">
                                                    <audio src={mediaUrl} controls class="message-audio"></audio>
                                                    <button class="btn-save-attachment" title={$t('chat.save_image')} on:click={() => downloadAttachment(dataMsg.mediaId!)}>
                                                        <svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                                            <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
                                                            <polyline points="7 10 12 15 17 10"/>
                                                            <line x1="12" y1="15" x2="12" y2="3"/>
                                                        </svg>
                                                    </button>
                                                </div>
                                            {:else}
                                                <div class="attachment-box">
                                                    <button class="btn-download-generic" on:click={() => downloadAttachment(dataMsg.mediaId!)}>
                                                        {$t('chat.download_attachment')}
                                                    </button>
                                                </div>
                                            {/if}
                                        {/if}

                                        <span class="message-time">
                                            {dataMsg.timestamp ? new Date(dataMsg.timestamp).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : ''}
                                        </span>
                                    </div>
                                </div>
                            </div>
                        {/if}
                    {/each}
                </div>

                <div class="chat-input-wrapper">
                    {#if selectedFile}
                        <div class="file-preview-bar">
                            <span class="file-preview-name">
                                <svg xmlns="http://www.w3.org/2000/svg" width="14" height="14" viewBox="0 0 24 24"
                                     fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"
                                     stroke-linejoin="round" style="vertical-align: -2px; margin-right: 5px;
                                     display: inline-block;">
                                    <path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/>
                                    <polyline points="14 2 14 8 20 8"/>
                                </svg> {selectedFile.name}
                            </span>
                            <button class="btn-remove-file" type="button" on:click={removeSelectedFile} title={$t('common.remove')} aria-label={$t('common.remove')}>
                                <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
                            </button>
                        </div>
                    {/if}

                    <div class="chat-input-area">
                        <input
                                type="file"
                                bind:this={fileInput}
                                style="display: none"
                                on:change={handleFileSelect}
                        />

                        {#if $can('chat.attachments')}
                            <button
                                    class="btn-attachment"
                                    title={$t('chat.attachment')}
                                    on:click={() => fileInput?.click()}
                            >
                                {$t('chat.attachment_btn')}
                            </button>
                        {/if}

                        <button
                                class="btn-emoji"
                                title={$t('chat.select_emoji')}
                                on:click={() => { showEmojiPicker = !showEmojiPicker; showGifPicker = false; }}
                        >
                            :)
                        </button>

                        {#if $can('chat.gifs')}
                            <button
                                    class="btn-gif"
                                    title={$t('chat.send_gif')}
                                    on:click={() => { showGifPicker = !showGifPicker; showEmojiPicker = false; }}
                            >
                                GIF
                            </button>
                        {/if}

                        <input
                                type="text"
                                bind:this={textInput}
                                placeholder={$t('chat.type_message')}
                                bind:value={messageText}
                                on:keydown={handleKeyDown}
                        />

                        <button class="btn-send" on:click={handleSendMessage}>
                            {$t('chat.send')}
                        </button>

                        {#if showEmojiPicker}
                            <div class="emoji-picker-popover">
                                <div class="emoji-picker-header">
                                    <span>{$t('chat.emojis')}</span>
                                    <button class="btn-close-popover" on:click={() => showEmojiPicker = false} title={$t('common.close')} aria-label={$t('common.close')}>
                                        <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
                                    </button>
                                </div>
                                <div class="emoji-grid">
                                    {#each emojiList as emoji}
                                        <button class="emoji-item" on:click={() => addEmoji(emoji)}>
                                            {emoji}
                                        </button>
                                    {/each}
                                </div>
                            </div>
                        {/if}

                        {#if showGifPicker}
                            <div class="gif-picker-popover">
                                <GifPicker
                                        on:select={handleGifSelect}
                                        on:close={() => showGifPicker = false}
                                />
                            </div>
                        {/if}
                    </div>
                </div>
            {:else}
                <div class="no-chat-selected">
                    <p>{$t('chat.no_active_chat')}</p>
                </div>
            {/if}
        </main>
    </div>
</div>

{#if showCreateChatModal}
    <FriendPickerModal
            friendIds={friendState.friendIds}
            title={$t('chat.create_chat')}
            subtitle={$t('chat.select_friends_subtitle')}
            confirmLabel={$t('chat.create')}
            busy={creatingChat}
            onConfirm={handleCreateChatSubmit}
            onCancel={() => showCreateChatModal = false}
    />
{/if}

{#if showUserSearch}
    <UserSearchModal
            selfId={currentUserId}
            friendIds={friendState.friendIds}
            incomingIds={friendState.incomingIds}
            outgoingIds={friendState.outgoingIds}
            onClose={() => showUserSearch = false}
            onChanged={loadFriendState}
    />
{/if}

{#if confirmingLeave}
    <ConfirmDialog
            title={$t('chat.leave_chat')}
            message={$t('chat.leave_confirm_message')}
            confirmLabel={$t('chat.leave_chat')}
            danger={true}
            onConfirm={handleLeaveChat}
            onCancel={() => (confirmingLeave = false)}
    />
{/if}
