<script lang="ts">
    import { can } from '#lib/stores/permissionStore.ts';
    import { releaseMedia } from '#lib/videoLoop.ts';
    import { t } from 'svelte-i18n';
    import { onMount, onDestroy } from 'svelte';
    import { listen, type UnlistenFn } from '@tauri-apps/api/event';
    import { fetchComments, postComment, postMediaComment, deleteComment, fetchUsername } from '#lib/api.ts';
    import { getAuthorizedMediaUrl } from '#lib/media.ts';
    import type { CommentResponseDto } from '#lib/types.ts';
    import '#lib/styles/comments.css';

    import ImageModal from '#lib/components/ImageModal.svelte';
    import UserAvatar from '#lib/components/UserAvatar.svelte';
    import { userCard } from '#lib/userCard.ts';

    export let targetUUID: string | undefined;

    let comments: CommentResponseDto[] = [];
    let usernames: Record<string, string> = {};
    let newCommentText = "";
    let submittingComment = false;
    let commentError = "";
    let selectedFile: File | null = null;
    let fileInput: HTMLInputElement | null = null;
    let unlistenSystem: UnlistenFn | null = null;

    let activeModalImage: string | null = null;

    $: if (targetUUID) {
        refreshComments(targetUUID);
    }

    onMount(async () => {
        unlistenSystem = await listen('fream://system-event', () => {
            if (targetUUID) {
                refreshComments(targetUUID);
            }
        });
    });

    onDestroy(() => {
        if (unlistenSystem) unlistenSystem();
    });

    /**
     * Loads the comments
     * @param uuid: string target id
     */
    async function refreshComments(uuid: string) {
        try {
            const fetchedComments = await fetchComments(uuid);
            const uniqueWriterUUIDs = [...new Set(fetchedComments.map(c => c.writerUUID))];

            const updatedUsernames = { ...usernames };
            await Promise.all(
                uniqueWriterUUIDs.map(async (writerUuid) => {
                    if (!updatedUsernames[writerUuid]) {
                        updatedUsernames[writerUuid] = await fetchUsername(writerUuid);
                    }
                })
            );

            usernames = updatedUsernames;
            comments = fetchedComments;
        } catch (e) {
            console.error("Error while fetching comments:", e);
        }
    }

    /**
     * Takes the chosen picture
     * @param event: Event input event
     */
    function handleFileSelect(event: Event) {
        const input = event.target as HTMLInputElement;
        if (input.files && input.files[0]) {
            selectedFile = input.files[0];
        }
    }

    /**
     * Removes the picture
     */
    function removeSelectedFile() {
        selectedFile = null;
        if (fileInput) fileInput.value = "";
    }

    /**
     * Writes the comment
     */
    async function handlePostComment() {
        if (submittingComment || !targetUUID) return;
        const text = newCommentText.trim();
        if (!text && !selectedFile) return;

        submittingComment = true;
        commentError = "";

        try {
            if (selectedFile) {
                await postMediaComment(targetUUID, selectedFile, text || undefined);
                removeSelectedFile();
            } else if (text) {
                await postComment(targetUUID, text);
            }
            newCommentText = "";
            await refreshComments(targetUUID);
        } catch (err: any) {
            commentError = err.message || $t('error.post_comment');
        } finally {
            submittingComment = false;
        }
    }

    /**
     * Deletes a comment
     * @param commentUUID: string comment id
     */
    async function handleDeleteComment(commentUUID: string) {
        if (!commentUUID || !targetUUID) return;
        try {
            await deleteComment(commentUUID);
            await refreshComments(targetUUID);
        } catch (err: any) {
            commentError = err.message || $t('error.delete_comment');
        }
    }

    /**
     * Name of a writer
     * @param writerUUID: string user id
     * @return string Name
     */
    function getDisplayName(writerUUID: string): string {
        return usernames[writerUUID] || writerUUID.substring(0, 8);
    }


    /**
     * Text of a comment
     * @param comment: CommentResponseDto comment
     * @return string Text
     */
    function getCommentText(comment: CommentResponseDto): string {
        return comment.message?.content || "";
    }

    /**
     * Picture of a comment
     * @param comment: CommentResponseDto comment
     * @return string | null URL, null without picture
     */
    function getMediaUrl(comment: CommentResponseDto): string | null {
        if (comment.message?.mediaId) {
            return getAuthorizedMediaUrl(comment.message.mediaId);
        }
        return null;
    }

    /**
     * Shows a picture large
     * @param url: string picture
     */
    function openImageModal(url: string) {
        activeModalImage = url;
    }

    /**
     * Closes the picture
     */
    function closeImageModal() {
        activeModalImage = null;
    }
</script>

{#if $can('comment.read')}
<section class="info-section comments-section" style="margin-top: 20px;">
    <div class="section-title" style="margin-bottom: 15px; font-size: 1.2rem; font-weight: bold;">
        {$t('comments.title')}
        <span class="count">({comments.length})</span>
    </div>

    {#if $can('comment.write')}
    <div class="comment-form">
        <textarea
                class="form-input"
                bind:value={newCommentText}
                placeholder={$t('comments.placeholder')}
                rows="3"
        ></textarea>

        {#if selectedFile}
            <div class="selected-file-preview" style="display: flex; align-items: center; gap: 8px; font-size: 0.85rem; color: #67c1f5; margin-top: 6px;">
                <span>{selectedFile.name}</span>
                <button type="button" class="btn-delete-comment" on:click={removeSelectedFile} title={$t('common.remove')} aria-label={$t('common.remove')}>
                    <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
                </button>
            </div>
        {/if}

        {#if commentError}
            <div class="alert error" style="margin-top: 8px;">{commentError}</div>
        {/if}

        <div class="profile-comment-form-actions" style="display: flex; justify-content: space-between; align-items: center; margin-top: 6px;">
            <div class="media-upload-action" style:visibility={$can('comment.media') ? 'visible' : 'hidden'}>
                <input
                        type="file"
                        accept="image/*,video/*"
                        bind:this={fileInput}
                        on:change={handleFileSelect}
                        style="display: none;"
                        id="comment-media-input"
                />
                <label for="comment-media-input" class="btn-icon" style="cursor: pointer; width: auto; padding: 6px 12px; font-size: 0.8rem; border-radius: 4px; display: inline-flex; align-items: center;" title="{$t('chat.attachment')}">
                    {$t('chat.attachment_btn')}
                </label>
            </div>

            <button
                    class="btn-action"
                    on:click={handlePostComment}
                    disabled={submittingComment || (!newCommentText.trim() && !selectedFile)}
            >
                {#if submittingComment}
                    {$t('comments.submitting')}
                {:else}
                    {$t('comments.submit')}
                {/if}
            </button>
        </div>
    </div>
    {/if}

    <div class="profile-comments-list">
        {#if comments.length === 0}
            <p class="profile-no-comments">{$t('comments.empty')}</p>
        {:else}
            {#each comments as comment (comment.commentUUID)}
                {@const mediaUrl = getMediaUrl(comment)}
                {@const text = getCommentText(comment)}
                {@const mimeType = comment.message?.mimeType || ''}
                {@const isImage = mimeType.startsWith('image/')}
                {@const isVideo = mimeType.startsWith('video/')}

                <div class="profile-comment-card">
                    <a href="/screens/profile/{comment.writerUUID}" class="profile-comment-avatar has-picture" title={getDisplayName(comment.writerUUID)}>
                        <UserAvatar userId={comment.writerUUID} size={36} rounded={false} name={getDisplayName(comment.writerUUID)} />
                    </a>

                    <div class="profile-comment-content">
                        <div class="profile-comment-header">
                            <a href="/screens/profile/{comment.writerUUID}" class="profile-comment-name" use:userCard={comment.writerUUID}>
                                {getDisplayName(comment.writerUUID)}
                            </a>

                            {#if comment.deleteAble}
                                <button
                                        class="btn-delete-comment"
                                        title={$t('common.delete')}
                                        aria-label={$t('common.delete')}
                                        on:click={() => handleDeleteComment(comment.commentUUID)}
                                >
                                    <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><path d="M2 2l8 8M10 2L2 10" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>
                                </button>
                            {/if}
                        </div>

                        {#if text}
                            <p class="profile-comment-text">{text}</p>
                        {/if}

                        {#if mediaUrl}
                            <div class="comment-media-wrapper" style="margin-top: 8px; max-width: 300px;">
                                {#if isVideo}
                                    <video use:releaseMedia src={mediaUrl} controls style="width: 100%; border-radius: 4px; border: 1px solid #2a3f5a;">
                                        <track kind="captions" />
                                    </video>
                                {:else if isImage}
                                    <button
                                            type="button"
                                            style="background: none; border: none; padding: 0; cursor: pointer; width: 100%; display: block;"
                                            on:click={() => openImageModal(mediaUrl)}
                                            title="{$t('fullscreen')}"
                                    >
                                        <img
                                                src={mediaUrl}
                                                alt="Comment media"
                                                style="width: 100%; border-radius: 4px; border: 1px solid #2a3f5a; transition: opacity 0.2s;"
                                        />
                                    </button>
                                {:else}
                                    <a href={mediaUrl} target="_blank">Attachment</a>
                                {/if}
                            </div>
                        {/if}
                    </div>
                </div>
            {/each}
        {/if}
    </div>
</section>
{/if}

<ImageModal imageUrl={activeModalImage} onClose={closeImageModal} />