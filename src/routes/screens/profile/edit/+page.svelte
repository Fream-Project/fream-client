<script lang="ts">
    import { can } from '#lib/stores/permissionStore.ts';
    import '#lib/styles/profile.css';
    import { onMount } from 'svelte';
    import { goto, beforeNavigate } from '$app/navigation';
    import { t } from 'svelte-i18n';
    import { fetchMyProfile, editProfile } from '#lib/api.ts';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import UserCardView from '#lib/components/UserCardView.svelte';
    import ProfileMediaView from '#lib/components/ProfileMediaView.svelte';
    import PluginArea from '#lib/components/plugins/PluginArea.svelte';
    import type { ProfileMediaAreaContext } from '#lib/plugins/uiPlugins.ts';
    import {
        fetchProfileMediaLimits,
        uploadProfileMedia,
        deleteProfileMedia,
        invalidateUser,
        invalidateUserCard,
        resolveUser,
        profileMediaSource,
        ProfileMediaUploadError,
        type ProfileMediaLimits,
        type ProfileMediaRef,
        type ProfileMediaSlot
    } from '#lib/users.ts';

    /**
     * Edit the own profile: picture, frame, backgrounds, with live preview and the text data
     */

    let profile = $state<any>(null);
    let limits = $state<ProfileMediaLimits | null>(null);

    let busySlot = $state<ProfileMediaSlot | null>(null);
    let slotErrors = $state<Partial<Record<ProfileMediaSlot, string>>>({});

    let editDesc = $state('');
    let editUsername = $state('');
    let editPassword = $state('');
    let textError = $state('');
    let textSaved = $state(false);
    let isSaving = $state(false);

    /**
     * Profile media slot with its limits
     */
    interface SlotInfo {
        slot: ProfileMediaSlot;
        titleKey: string;
        hintKey: string;
        accept: string;
    }

    const IMAGE_ACCEPT = 'image/png,image/gif,image/jpeg';
    const BACKGROUND_ACCEPT = 'image/png,image/jpeg,video/webm,video/mp4';

    /**
     * Right to change each slot, the server checks it too
     */
    const SLOT_PERMISSION: Record<ProfileMediaSlot, string> = {
        'picture': 'profile.media.picture',
        'frame': 'profile.media.frame',
        'background': 'profile.media.background',
        'card-background': 'profile.media.card'
    };

    const SLOTS: SlotInfo[] = [
        { slot: 'picture', titleKey: 'profile_edit.picture', hintKey: 'profile_edit.picture_hint', accept: IMAGE_ACCEPT },
        { slot: 'frame', titleKey: 'profile_edit.frame', hintKey: 'profile_edit.frame_hint', accept: IMAGE_ACCEPT },
        { slot: 'background', titleKey: 'profile_edit.background', hintKey: 'profile_edit.background_hint', accept: BACKGROUND_ACCEPT },
        { slot: 'card-background', titleKey: 'profile_edit.card_background', hintKey: 'profile_edit.card_background_hint', accept: BACKGROUND_ACCEPT }
    ];

    const FORMAT_LABELS: Record<string, string> = {
        'image/png': 'PNG',
        'image/gif': 'GIF',
        'image/jpeg': 'JPG',
        'video/webm': 'WEBM',
        'video/mp4': 'MP4'
    };

    onMount(async () => {
        // Profile and limits in parallel, the limits only add the format hints when they arrive
        fetchProfileMediaLimits()
            .then((l) => (limits = l))
            .catch((e) => console.error('Could not load profile media limits:', e));
        await loadProfile();
        if (profile) {
            editDesc = profile.description || '';
            editUsername = profile.username || '';
        }
    });

    /**
     * Loads the own profile
     */
    async function loadProfile() {
        try {
            profile = await fetchMyProfile();
        } catch (e) {
            console.error('Failed to load profile:', e);
        }
    }

    /**
     * Current media of a slot
     * @param slot: ProfileMediaSlot slot
     * @return ProfileMediaRef | null Media, null if none
     */
    function currentRef(slot: ProfileMediaSlot): ProfileMediaRef | null {
        if (!profile) return null;
        switch (slot) {
            case 'picture':
                return profile.profilePictureId ? { id: profile.profilePictureId, mimeType: 'image/*' } : null;
            case 'frame':
                return profile.profileFrame ?? null;
            case 'background':
                return profile.profileBackground ?? null;
            case 'card-background':
                return profile.cardBackground ?? null;
        }
    }

    /**
     * Allowed formats of a slot
     * @param slot: ProfileMediaSlot slot
     * @return string Text
     */
    function formatList(slot: ProfileMediaSlot): string {
        const mimes = limits?.formats?.[slot] ?? [];
        return mimes.map((m) => FORMAT_LABELS[m] ?? m).join(', ');
    }

    /**
     * After a change: reload the profile and every cached view of the own user, avatars, card
     */
    async function refreshOwnUser() {
        await loadProfile();
        if (profile?.uuid) {
            invalidateUser(profile.uuid);
            invalidateUserCard(profile.uuid);
            void resolveUser(profile.uuid);
        }
    }

    /**
     * Text of an upload error
     * @param e: unknown error
     * @return string Text
     */
    function uploadErrorText(e: unknown): string {
        if (e instanceof ProfileMediaUploadError) {
            if (e.code === 'FILE_TOO_LARGE') {
                return $t('profile_edit.error_too_large', { values: { mb: e.maxSizeMb ?? limits?.maxSizeMb ?? '?' } });
            }
            if (e.code === 'UNSUPPORTED_FORMAT') return $t('profile_edit.error_format');
            if (e.code === 'EMPTY_FILE') return $t('profile_edit.error_empty');
        }
        return $t('profile_edit.error_upload');
    }

    /**
     * Uploads the chosen file
     * @param slot: ProfileMediaSlot slot
     * @param event: Event input event
     */
    async function onFileChosen(slot: ProfileMediaSlot, event: Event) {
        const input = event.currentTarget as HTMLInputElement;
        const file = input.files?.[0];
        input.value = '';
        if (!file) return;
        await uploadFile(slot, file);
    }

    /**
     * Uploads a file into a slot: from the file picker or from a plugin, area `profile.edit.media`.
     * @param slot: ProfileMediaSlot
     * @param file: File
     * @return Promise<{ ok: boolean; error?: string }>
     */
    async function uploadFile(slot: ProfileMediaSlot, file: File): Promise<{ ok: boolean; error?: string }> {
        if (busySlot !== null) return { ok: false, error: $t('profile_edit.uploading') };
        slotErrors = { ...slotErrors, [slot]: undefined };
        if (limits && limits.maxSizeMb >= 0 && file.size > limits.maxSizeMb * 1024 * 1024) {
            const error = $t('profile_edit.error_too_large', { values: { mb: limits.maxSizeMb } });
            slotErrors = { ...slotErrors, [slot]: error };
            return { ok: false, error };
        }
        busySlot = slot;
        try {
            await uploadProfileMedia(slot, file);
            await refreshOwnUser();
            return { ok: true };
        } catch (e) {
            console.error(`Upload of ${slot} failed:`, e);
            const error = uploadErrorText(e);
            slotErrors = { ...slotErrors, [slot]: error };
            return { ok: false, error };
        } finally {
            busySlot = null;
        }
    }

    /**
     * What ui plugins get next to each upload button, area `profile.edit.media`. Created once per slot: a new
     * object on every render would mount the plugin content again and again
     */
    const pluginContexts = Object.fromEntries(SLOTS.map((info) => {
        const ctx: ProfileMediaAreaContext = {
            slot: info.slot,
            formats: () => limits?.formats?.[info.slot] ?? info.accept.split(','),
            maxSizeMb: () => limits?.maxSizeMb ?? -1,
            busy: () => busySlot !== null,
            use: (file: File) => uploadFile(info.slot, file)
        };
        return [info.slot, ctx as unknown as Record<string, unknown>];
    })) as Record<ProfileMediaSlot, Record<string, unknown>>;

    /**
     * Removes the media of a slot
     * @param slot: ProfileMediaSlot slot
     */
    async function removeSlot(slot: ProfileMediaSlot) {
        busySlot = slot;
        slotErrors = { ...slotErrors, [slot]: undefined };
        try {
            await deleteProfileMedia(slot);
            await refreshOwnUser();
        } catch (e) {
            console.error(`Removing ${slot} failed:`, e);
            slotErrors = { ...slotErrors, [slot]: $t('error.generic') };
        } finally {
            busySlot = null;
        }
    }

    /**
     * Saving or uploading: a blocking overlay covers the whole window and navigation is cancelled until it is
     * done, so the page is not left, and torn down in the middle of a request
     */
    const isBusy = $derived(isSaving || busySlot !== null);

    beforeNavigate(({ cancel, to }) => {
        // Allowed: the logout redirect after changing username / password
        if (isBusy && to?.url.pathname !== '/screens/authentication') cancel();
    });

    const needsRelogin = $derived(
        !!profile && ((editUsername.trim() && editUsername.trim() !== profile.username) || editPassword.trim().length > 0)
    );

    /**
     * Saves name and bio
     */
    async function saveText() {
        if (!profile) return;
        isSaving = true;
        textError = '';
        textSaved = false;
        try {
            if (editDesc !== (profile.description || '')) {
                await editProfile('description', editDesc);
            }
            let relogin = false;
            if (editUsername.trim() && editUsername.trim() !== profile.username) {
                await editProfile('username', editUsername.trim());
                relogin = true;
            }
            if (editPassword.trim()) {
                await editProfile('password', editPassword.trim());
                relogin = true;
            }
            if (relogin) {
                localStorage.removeItem('authToken');
                localStorage.removeItem('authExpiry');
                goto('/screens/authentication');
                return;
            }
            await refreshOwnUser();
            textSaved = true;
        } catch (e: any) {
            textError = String(e?.message ?? '').includes('PERMISSION_DENIED') ? $t('common.no_permission') : (e?.message || $t('error.connection_error'));
        } finally {
            isSaving = false;
        }
    }
</script>

{#if isBusy}
    <div class="pe-busy" role="alertdialog" aria-busy="true" aria-live="assertive" aria-label={$t('profile_edit.saving_wait')}>
        <div class="pe-busy-box">
            <div class="spinner"></div>
            <span>{busySlot ? $t('profile_edit.uploading') : $t('common.saving')}</span>
            <small>{$t('profile_edit.saving_wait')}</small>
        </div>
    </div>
{/if}

<div class="profile-container profile-edit-page">
    <div class="top-bar">
        <a href="/screens/profile/me" class="back-link">
            <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" style="vertical-align: -1px; margin-right: 4px;"><path d="M10 3L5 8l5 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>{$t('profile_edit.back')}
        </a>
    </div>

    <h1 class="pe-title">{$t('profile.edit_profile')}</h1>

    {#if profile}
        <div class="pe-layout">
            <div class="pe-settings">
                {#each SLOTS.filter((info) => $can(SLOT_PERMISSION[info.slot])) as info (info.slot)}
                    {@const ref = currentRef(info.slot)}
                    <section class="pe-section">
                        <div class="pe-section-head">
                            <div>
                                <h2>{$t(info.titleKey)}</h2>
                                <p class="pe-hint">{$t(info.hintKey)}</p>
                                {#if limits}
                                    <p class="pe-formats">
                                        {$t('profile_edit.formats', { values: { formats: formatList(info.slot), mb: limits.maxSizeMb >= 0 ? limits.maxSizeMb : $t('profile_edit.unlimited') } })}
                                    </p>
                                {/if}
                            </div>
                            <div class="pe-thumb" class:empty={!ref}>
                                {#if info.slot === 'picture' || info.slot === 'frame'}
                                    <UserAvatar userId={profile.uuid} name={profile.username} size={56} rounded={false} showFrame={info.slot === 'frame'} />
                                {:else if ref}
                                    <ProfileMediaView source={profileMediaSource(ref)} soundControl="none" play={false} />
                                {:else}
                                    <span>{$t('profile_edit.none')}</span>
                                {/if}
                            </div>
                        </div>

                        <div class="pe-actions">
                            <label class="btn-edit pe-upload" class:disabled={busySlot !== null}>
                                <input
                                        type="file"
                                        accept={info.accept}
                                        class="hidden-file-input"
                                        disabled={busySlot !== null}
                                        onchange={(e) => onFileChosen(info.slot, e)}
                                />
                                {busySlot === info.slot ? $t('profile_edit.uploading') : $t('profile_edit.upload')}
                            </label>
                            <PluginArea name="profile.edit.media" context={pluginContexts[info.slot]} />
                            {#if ref}
                                <button class="btn-cancel danger" disabled={busySlot !== null} onclick={() => removeSlot(info.slot)}>
                                    {$t('profile_edit.remove')}
                                </button>
                            {/if}
                        </div>
                        {#if slotErrors[info.slot]}
                            <div class="alert error pe-error">{slotErrors[info.slot]}</div>
                        {/if}
                    </section>
                {/each}

                <section class="pe-section">
                    <h2>{$t('profile_edit.details')}</h2>
                    <label for="pe-desc" class="section-label">{$t('profile.description')}</label>
                    <textarea id="pe-desc" class="form-input desc-edit-area" rows="3" bind:value={editDesc} disabled={!$can('profile.edit')}></textarea>

                    <label for="pe-username" class="section-label pe-field-gap">{$t('profile.change_username')}</label>
                    <input id="pe-username" type="text" class="form-input" bind:value={editUsername} disabled={!$can('profile.edit')} />

                    <label for="pe-password" class="section-label pe-field-gap">{$t('profile.change_password')}</label>
                    <input id="pe-password" type="password" class="form-input" bind:value={editPassword} autocomplete="new-password" />

                    {#if needsRelogin}
                        <p class="modal-warning">{$t('profile.logout_warning')}</p>
                    {/if}
                    {#if textError}
                        <div class="alert error pe-error">{textError}</div>
                    {/if}
                    <div class="pe-actions">
                        <button class="btn-save" disabled={isSaving} onclick={saveText}>
                            {isSaving ? $t('common.saving') : $t('common.save')}
                        </button>
                        {#if textSaved}<span class="pe-saved">{$t('common.saved')}</span>{/if}
                    </div>
                </section>
            </div>

            <aside class="pe-preview">
                <h2>{$t('profile_edit.preview')}</h2>
                <div class="pe-mini-page" class:has-background={!!profile.profileBackground}>
                    <ProfileMediaView source={profileMediaSource(profile.profileBackground)} soundControl="overlay" />
                    <div class="pe-mini-shade"></div>
                    <div class="pe-mini-content">
                        <div class="pe-mini-header">
                            <UserAvatar userId={profile.uuid} name={profile.username} size={46} rounded={false} />
                            <div class="pe-preview-text">
                                <div class="pe-preview-name">{editUsername.trim() || profile.username}</div>
                                <div class="pe-preview-desc">{editDesc}</div>
                            </div>
                        </div>
                        <div class="pe-mini-body">
                            <div class="pe-mini-main">
                                <div class="pe-mini-title"></div>
                                <div class="pe-mini-card"></div>
                                <div class="pe-mini-card"></div>
                            </div>
                            <div class="pe-mini-side">
                                <div class="pe-mini-box"></div>
                                <div class="pe-mini-title"></div>
                                <div class="pe-mini-line"></div>
                                <div class="pe-mini-line"></div>
                            </div>
                        </div>
                    </div>
                </div>

                <h3>{$t('profile_edit.card_preview')}</h3>
                <UserCardView
                        userId={profile.uuid}
                        name={editUsername.trim() || profile.username}
                        online={true}
                        background={profile.cardBackground}
                />
            </aside>
        </div>
    {:else}
        <div class="loading-state"><div class="spinner"></div></div>
    {/if}
</div>

<style>
    /* Covers the whole window (navigation included) while saving / uploading. */
    .pe-busy {
        position: fixed;
        inset: 0;
        z-index: 20000;
        display: flex;
        align-items: center;
        justify-content: center;
        background: rgba(10, 12, 16, 0.6);
        backdrop-filter: blur(2px);
        cursor: wait;
    }

    .pe-busy-box {
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 12px;
        padding: 26px 34px;
        background: #1b1f27;
        border: 1px solid rgba(255, 255, 255, 0.08);
        border-radius: 8px;
        box-shadow: 0 16px 40px rgba(0, 0, 0, 0.6);
        color: #ffffff;
        font-weight: 600;
    }

    .pe-busy-box small {
        color: #8f98a0;
        font-weight: 400;
        font-size: 0.8rem;
    }

    .pe-title {
        margin: 6px 0 24px;
        color: #ffffff;
        font-size: 1.6rem;
        font-weight: 500;
    }

    .pe-layout {
        display: grid;
        grid-template-columns: minmax(0, 1fr) 360px;
        gap: 32px;
        align-items: start;
    }

    @media (max-width: 900px) {
        .pe-layout {
            grid-template-columns: minmax(0, 1fr);
        }
    }

    .pe-settings {
        display: flex;
        flex-direction: column;
        gap: 16px;
    }

    .pe-section {
        background: rgba(23, 26, 33, 0.85);
        border: 1px solid rgba(255, 255, 255, 0.06);
        border-radius: 6px;
        padding: 18px 20px;
    }

    .pe-section h2,
    .pe-preview h2 {
        margin: 0 0 4px;
        color: #66c0f4;
        font-size: 0.95rem;
        font-weight: 600;
        text-transform: uppercase;
        letter-spacing: 0.6px;
    }

    .pe-section-head {
        display: flex;
        justify-content: space-between;
        gap: 16px;
        align-items: flex-start;
    }

    .pe-hint {
        margin: 4px 0 0;
        color: #acb2b8;
        font-size: 0.85rem;
    }

    .pe-formats {
        margin: 4px 0 0;
        color: #6b7785;
        font-size: 0.78rem;
    }

    .pe-thumb {
        position: relative;
        flex-shrink: 0;
        width: 96px;
        height: 64px;
        display: flex;
        align-items: center;
        justify-content: center;
        border-radius: 4px;
        overflow: hidden;
        background: rgba(0, 0, 0, 0.25);
        border: 1px solid rgba(255, 255, 255, 0.06);
        color: #6b7785;
        font-size: 0.75rem;
    }

    .pe-actions {
        display: flex;
        align-items: center;
        gap: 10px;
        margin-top: 14px;
    }

    .pe-upload {
        display: inline-flex;
        align-items: center;
        cursor: pointer;
    }

    .pe-upload.disabled {
        opacity: 0.5;
        pointer-events: none;
    }

    .pe-error {
        margin-top: 10px;
    }

    .pe-field-gap {
        margin-top: 12px;
    }

    .pe-saved {
        color: #10b981;
        font-size: 0.85rem;
    }

    .pe-preview {
        position: sticky;
        top: 0;
        display: flex;
        flex-direction: column;
        gap: 12px;
    }

    .pe-preview h3 {
        margin: 10px 0 0;
        color: #8f98a0;
        font-size: 0.8rem;
        font-weight: 600;
        text-transform: uppercase;
        letter-spacing: 0.5px;
    }

    /* Same layering as the profile page: background, shade, then translucent boxes. */
    .pe-mini-page {
        position: relative;
        aspect-ratio: 16 / 11;
        border-radius: 6px;
        overflow: hidden;
        background: #171a21;
        border: 1px solid rgba(255, 255, 255, 0.08);
    }

    .pe-mini-shade {
        position: absolute;
        inset: 0;
        pointer-events: none;
        background: linear-gradient(to bottom, rgba(23, 26, 33, 0.25) 0%, rgba(23, 26, 33, 0.7) 45%, rgba(23, 26, 33, 0.92) 100%);
    }

    .pe-mini-page:not(.has-background) .pe-mini-shade {
        display: none;
    }

    .pe-mini-content {
        position: relative;
        padding: 12px;
        display: flex;
        flex-direction: column;
        gap: 10px;
        pointer-events: none;
    }

    .pe-mini-header {
        display: flex;
        gap: 12px;
        align-items: center;
        padding: 10px 12px;
        border-radius: 4px;
        border: 1px solid rgba(255, 255, 255, 0.05);
        background: linear-gradient(to right, rgba(27, 40, 56, 0.6), transparent);
    }

    .pe-mini-page.has-background .pe-mini-header,
    .pe-mini-page.has-background .pe-mini-card,
    .pe-mini-page.has-background .pe-mini-box {
        background: rgba(23, 26, 33, 0.72);
    }

    .pe-mini-body {
        display: grid;
        grid-template-columns: 1fr 34%;
        gap: 10px;
    }

    .pe-mini-main,
    .pe-mini-side {
        display: flex;
        flex-direction: column;
        gap: 6px;
    }

    .pe-mini-title {
        height: 6px;
        width: 45%;
        border-radius: 2px;
        background: rgba(102, 192, 244, 0.6);
    }

    .pe-mini-card,
    .pe-mini-box {
        border-radius: 3px;
        background: #171a21;
        border: 1px solid rgba(255, 255, 255, 0.05);
    }

    .pe-mini-card {
        height: 30px;
    }

    .pe-mini-box {
        height: 26px;
    }

    .pe-mini-line {
        height: 10px;
        border-radius: 2px;
        background: rgba(255, 255, 255, 0.08);
    }

    .pe-preview-text {
        min-width: 0;
    }

    .pe-preview-name {
        color: #ffffff;
        font-size: 1rem;
        font-weight: 600;
        text-shadow: 0 1px 3px rgba(0, 0, 0, 0.8);
    }

    .pe-preview-desc {
        margin-top: 4px;
        color: #c6d4df;
        font-size: 0.75rem;
        white-space: pre-wrap;
        overflow: hidden;
        display: -webkit-box;
        -webkit-line-clamp: 2;
        line-clamp: 2;
        -webkit-box-orient: vertical;
        text-shadow: 0 1px 3px rgba(0, 0, 0, 0.8);
    }
</style>
