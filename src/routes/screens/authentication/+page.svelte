<script lang="ts">
    import { ACCOUNT_REFUSED_KEY } from '#lib/stores/permissionStore.ts';
    import '#lib/styles/auth.css';
    import { t } from '#lib/i18n-helper.ts';
    import { goto } from '$app/navigation';
    import { onMount, onDestroy, tick } from 'svelte';
    import { slide } from 'svelte/transition';
    import { get } from 'svelte/store';
    import { ACTIVE_SERVER_KEY, DEFAULT_SERVER, normalizeServerUrl } from '#lib/tauri/scope.ts';
    import {
        loginUser,
        registerUser,
        checkUsernameExists,
        refusalCode,
        REFUSAL_CODES,
        fetchPublicSsoProviders,
        getSsoAuthorizationUrl,
        pollSsoClientLogin,
        getSsoBannerUrl,
        openExternalBrowser,
        quickConnectStart,
        quickConnectPoll,
        type SsoProviderPublic
    } from '#lib/api.ts';
    import { ensureLocalDevice } from '#lib/api/devices.ts';

    let serverUrl = DEFAULT_SERVER;
    let username = "";
    let password = "";
    let passwordConfirm = "";
    let retMessage = "";

    /**
     * Which action the form offers: `register` for a new username, `login` for an existing one, `null` while
     * nothing is known yet, decided USERNAME_SETTLE_MS after the last typed character, so the form does not
     * jump back and forth while typing
     */
    const USERNAME_SETTLE_MS = 500;
    let authMode: 'login' | 'register' | 'closed' | null = null;
    let usernameTimer: ReturnType<typeof setTimeout> | null = null;
    /**
     * The username `authMode` was checked for. Until the check for the current username is done, nothing can be
     * submitted, Enter / buttons, so a new name is never logged in or registered with the mode of the old one
     */
    let checkedUsername: string | null = null;
    $: modeChecked = authMode !== null && checkedUsername === username.trim();
    let isSubmitting = false;

    let isServerValid = false;
    let isCheckingServer = false;
    let serverStatusText = "";
    let debounceTimer: ReturnType<typeof setTimeout>;

    // SSO State
    let ssoPollTimer: ReturnType<typeof setInterval> | null = null;
    let ssoProviders: SsoProviderPublic[] = [];
    let isSsoLoading = false;
    let activeSsoProviderId: string | null = null;
    let failedBanners: Record<string, boolean> = {};

    onMount(async () => {
        // Logged out because the account was locked / has no role: say so
        const refused = sessionStorage.getItem(ACCOUNT_REFUSED_KEY);
        if (refused) {
            sessionStorage.removeItem(ACCOUNT_REFUSED_KEY);
            retMessage = $t(`auth.refused.${refused}`);
        }
        const savedServer = localStorage.getItem(ACTIVE_SERVER_KEY);
        if (savedServer) serverUrl = savedServer;

        await checkServerValidity(serverUrl);
    });

    onDestroy(() => {
        if (ssoPollTimer) clearInterval(ssoPollTimer);
        if (usernameTimer) clearTimeout(usernameTimer);
        stopQuickConnect();
    });


    const QC_POLL_MS = 2000;
    const QC_CODE_TTL_MS = 30000;
    let qcServer = '';
    let qcSession: string | null = null;
    let qcCode = '';
    let qcExpiresAt = 0;
    let qcNow = Date.now();
    let qcFailed = false;
    let qcPollTimer: ReturnType<typeof setInterval> | null = null;
    let qcTickTimer: ReturnType<typeof setInterval> | null = null;
    let qcPolling = false;

    $: qcRemainingMs = Math.max(0, qcExpiresAt - qcNow);

    let qcCopied = false;
    let qcCopiedTimer: ReturnType<typeof setTimeout> | null = null;

    /**
     * Copies the quick connect code
     */
    async function copyQuickConnectCode() {
        if (!qcCode) return;
        try {
            await navigator.clipboard.writeText(qcCode);
            qcCopied = true;
            if (qcCopiedTimer) clearTimeout(qcCopiedTimer);
            qcCopiedTimer = setTimeout(() => (qcCopied = false), 1500);
        } catch (e) {
            console.error('Could not copy the quick connect code:', e);
        }
    }

    /**
     * Stops quick connect
     */
    function stopQuickConnect() {
        if (qcPollTimer) clearInterval(qcPollTimer);
        if (qcTickTimer) clearInterval(qcTickTimer);
        qcPollTimer = null;
        qcTickTimer = null;
        qcSession = null;
        qcCode = '';
        qcFailed = false;
    }

    /**
     * Requests a quick connect code
     * @param url: string server
     */
    async function startQuickConnect(url: string) {
        stopQuickConnect();
        qcServer = url;
        try {
            const started = await quickConnectStart(url, (await ensureLocalDevice()).name);
            if (qcServer !== url) return;
            qcSession = started.session;
            showQuickConnectCode(started.code, started.expiresInMs);
        } catch (e) {
            console.error('Quick connect not available:', e);
            qcFailed = true;
            return;
        }
        qcPollTimer = setInterval(pollQuickConnect, QC_POLL_MS);
        qcTickTimer = setInterval(() => (qcNow = Date.now()), 250);
    }

    /**
     * Shows a code until it expires
     * @param code: string code
     * @param expiresInMs: number time left
     */
    function showQuickConnectCode(code: string, expiresInMs: number) {
        // A new code makes "copied" stale
        if (code !== qcCode) qcCopied = false;
        qcCode = code;
        qcNow = Date.now();
        qcExpiresAt = qcNow + expiresInMs;
        qcFailed = false;
    }

    /**
     * Checks if the code was approved
     */
    async function pollQuickConnect() {
        if (!qcSession || qcPolling) return;
        qcPolling = true;
        const url = qcServer;
        try {
            const res = await quickConnectPoll(url, qcSession);
            if (url !== qcServer) return;
            if (res.status === 'pending') {
                showQuickConnectCode(res.code, res.expiresInMs);
            } else if (res.status === 'success') {
                stopQuickConnect();
                retMessage = $t('successful.login');
                goto('/screens/catalog');
            } else {
                // Session ended on the server, restart, idle: start a new one
                void startQuickConnect(url);
            }
        } catch {
            qcFailed = true;
        } finally {
            qcPolling = false;
        }
    }

    /**
     * Clears the error
     */
    function handleUsernameInput() {
        if (usernameTimer) clearTimeout(usernameTimer);
        usernameTimer = setTimeout(() => { void resolveAuthMode(); }, USERNAME_SETTLE_MS);
    }

    /**
     * Loads the login options of the server
     */
    async function resolveAuthMode() {
        usernameTimer = null;
        const name = username.trim();
        if (!name) {
            // Fields are hidden again: do not keep a password nobody sees
            authMode = null;
            checkedUsername = null;
            password = "";
            passwordConfirm = "";
            return;
        }
        let mode: 'login' | 'register' | 'closed';
        try {
            const check = await checkUsernameExists(serverUrl, name);
            // Unknown name while registration is off: no fields, a hint instead
            mode = check.exists ? 'login' : check.registrationEnabled ? 'register' : 'closed';
        } catch {
            mode = 'login';
        }
        // Only apply the answer if the username did not change meanwhile
        if (username.trim() === name) {
            authMode = mode;
            checkedUsername = name;
        }
    }

    let passwordInput: HTMLInputElement | undefined;

    /**
     * Enter: ignored until the current username is checked, login or register, in the username field it then
     * moves to the password field, in the password fields it submits
     * @param e: KeyboardEvent
     */
    async function handleKeydown(e: KeyboardEvent) {
        if (e.key !== 'Enter') return;
        e.preventDefault();
        if (!modeChecked || !authMode || authMode === 'closed') return;
        if (e.currentTarget === usernameInputEl && !password) {
            await tick();
            passwordInput?.focus();
            return;
        }
        void auth(authMode);
    }

    let usernameInputEl: HTMLInputElement | undefined;

    /**
     * Checks the server after typing
     */
    function handleServerUrlInput() {
        stopQuickConnect();
        // The username has to be checked again against the new server
        checkedUsername = null;
        isServerValid = false;
        ssoProviders = [];
        serverStatusText = get(t)('server.checking');
        clearTimeout(debounceTimer);
        debounceTimer = setTimeout(() => {
            checkServerValidity(serverUrl);
        }, 500);
    }

    /**
     * Checks if a server answers
     * @param url: string server
     */
    async function checkServerValidity(url: string) {
        if (!url) {
            isServerValid = false;
            ssoProviders = [];
            serverStatusText = "";
            return;
        }

        const cleanUrl = normalizeServerUrl(url);
        isCheckingServer = true;

        try {
            const controller = new AbortController();
            const timeoutId = setTimeout(() => controller.abort(), 3000);

            const res = await fetch(`${cleanUrl}/api/valid`, {
                method: "GET",
                signal: controller.signal
            });
            clearTimeout(timeoutId);

            if (res.ok && (await res.text()).includes("Valid Fream Backend Server")) {
                isServerValid = true;
                serverStatusText = get(t)('server.valid');
                localStorage.setItem(ACTIVE_SERVER_KEY, cleanUrl);
                if (username.trim()) void resolveAuthMode();
                void startQuickConnect(cleanUrl);
                ssoProviders = await fetchPublicSsoProviders(cleanUrl);
            } else {
                isServerValid = false;
                ssoProviders = [];
                serverStatusText = get(t)('server.invalid');
            }
        } catch (err) {
            isServerValid = false;
            ssoProviders = [];
            serverStatusText = get(t)('server.unreachable');
        } finally {
            isCheckingServer = false;
        }
    }

    /**
     * Logs in or registers
     * @param endpoint: 'login' | 'register' login or register
     */
    async function auth(endpoint: 'login' | 'register') {
        if (isSubmitting || !modeChecked || endpoint !== authMode) return;
        if (!username.trim() || !password) {
            retMessage = $t('auth.fields_required');
            return;
        }
        if (endpoint === 'register' && password !== passwordConfirm) {
            retMessage = $t('auth.password_mismatch');
            return;
        }
        isSubmitting = true;
        try {
            if (endpoint === 'register') {
                await registerUser(serverUrl, username.trim(), password);
                retMessage = $t('successful.registration');
            }
            // After a successful registration the user is logged in right away
            await loginUser(serverUrl, username.trim(), password);
            retMessage = $t('successful.login');
            goto('/screens/catalog');
        } catch (err: any) {
            const code = refusalCode(err.message);
            retMessage = code ? $t(`auth.refused.${code}`) : (err.message || $t('error.connection_error'));
        } finally {
            isSubmitting = false;
        }
    }

    /**
     * Opens the SSO login in the browser/popup and polls the Fream backend for completion
     * @param providerId: string
     */
    async function startSsoLogin(providerId: string) {
        if (ssoPollTimer) clearInterval(ssoPollTimer);
        isSsoLoading = true;
        activeSsoProviderId = providerId;
        retMessage = "";

        try {
            const cleanUrl = normalizeServerUrl(serverUrl);
            const redirectUri = `${cleanUrl}/api/sso/client-callback`;
            const rawState = `${providerId}:${crypto.randomUUID()}`;

            const res = await getSsoAuthorizationUrl(cleanUrl, providerId, redirectUri, rawState);

            // Open external Identity Provider login in the system's default browser
            await openExternalBrowser(res.authorizationUrl);

            // Poll backend every 1.5s until login finishes
            let attempts = 0;
            ssoPollTimer = setInterval(async () => {
                attempts++;
                if (attempts > 120) {
                    clearInterval(ssoPollTimer!);
                    isSsoLoading = false;
                    activeSsoProviderId = null;
                    retMessage = $t('auth.sso_timeout');
                    return;
                }

                try {
                    const pollRes = await pollSsoClientLogin(cleanUrl, res.state);
                    if (pollRes.status === 'success') {
                        clearInterval(ssoPollTimer!);
                        isSsoLoading = false;
                        activeSsoProviderId = null;
                        retMessage = $t('successful.login');
                        goto('/screens/catalog');
                    } else if (pollRes.status === 'error') {
                        clearInterval(ssoPollTimer!);
                        isSsoLoading = false;
                        activeSsoProviderId = null;
                        const code = (pollRes as { code?: string }).code;
                        retMessage = code && REFUSAL_CODES.includes(code) ? $t(`auth.refused.${code}`) : (pollRes.error || $t('auth.sso_failed'));
                    }
                } catch {
                    // Ignore transient network errors while polling
                }
            }, 1500);
        } catch (err: any) {
            retMessage = err.message || $t('error.connection_error');
            isSsoLoading = false;
            activeSsoProviderId = null;
        }
    }
</script>

<main class="login-wrapper">
    <div class="login-container">
        <div class="login-box">
            <h1 class="login-title">{$t('login')}</h1>

            <div class="content">
                <div class="form-side">
                    <div class="form-group">
                        <label class="server-url-label" for="serverUrl">{$t('server.url')}</label>
                        <input
                                id="serverUrl"
                                class="form-input"
                                type="text"
                                bind:value={serverUrl}
                                on:input={handleServerUrlInput}
                                placeholder="http://localhost:8080"
                        />
                        {#if serverStatusText}
                            <div class="server-status" class:valid={isServerValid} class:checking={isCheckingServer}>
                                <span class="status-dot"></span>
                                {serverStatusText}
                            </div>
                        {/if}
                    </div>

                    {#if isServerValid}
                        <div transition:slide={{ duration: 300 }} class="auth-fields">
                            <div class="form-group">
                                <input
                                        bind:this={usernameInputEl}
                                        class="form-input"
                                        type="text"
                                        bind:value={username}
                                        on:input={handleUsernameInput}
                                        on:keydown={handleKeydown}
                                        placeholder={$t('username')}
                                        disabled={isSsoLoading}
                                />
                            </div>

                            <!-- Password fields appear once the username is known: login = password, register = password +
                                 confirmation. -->
                            {#if authMode === 'closed'}
                                <p class="auth-message" transition:slide={{ duration: 300 }}>{$t('auth.registration_closed')}</p>
                            {/if}

                            {#if authMode === 'login' || authMode === 'register'}
                                <div class="form-group" transition:slide={{ duration: 300 }}>
                                    <input bind:this={passwordInput} class="form-input" type="password" bind:value={password} on:keydown={handleKeydown} placeholder={$t('password')} disabled={isSsoLoading} />
                                </div>
                            {/if}

                            {#if authMode === 'register'}
                                <div class="form-group" transition:slide={{ duration: 300 }}>
                                    <input class="form-input" type="password" bind:value={passwordConfirm} on:keydown={handleKeydown} placeholder={$t('password_confirm')} disabled={isSsoLoading} />
                                </div>
                            {/if}

                            {#if authMode === 'login' || authMode === 'register'}
                                <div class="auth-actions" transition:slide={{ duration: 300 }}>
                                    {#if authMode === 'register'}
                                        <button class="btn-action" disabled={isSsoLoading || isSubmitting || !modeChecked} on:click={() => auth('register')}>{$t('register')}</button>
                                    {:else}
                                        <button class="btn-action" disabled={isSsoLoading || isSubmitting || !modeChecked} on:click={() => auth('login')}>{$t('login')}</button>
                                    {/if}
                                </div>
                            {/if}

                            {#if ssoProviders.length > 0}
                                <div class="sso-section">
                                    <div class="sso-divider">
                                        <span>{$t('auth.sso_divider')}</span>
                                    </div>

                                    <div class="sso-provider-list">
                                        {#each ssoProviders as provider (provider.id)}
                                            {#if provider.bannerMediaId && !failedBanners[provider.id]}
                                                <button
                                                        type="button"
                                                        class="btn-sso-banner"
                                                        disabled={isSsoLoading}
                                                        on:click={() => startSsoLogin(provider.id)}
                                                        title={$t('auth.sso_login_via', { values: { provider: provider.name } })}
                                                >
                                                    <div class="sso-banner-img-wrap">
                                                        <img
                                                                src={getSsoBannerUrl(serverUrl, provider.bannerMediaId)}
                                                                alt={$t('auth.sso_login_via', { values: { provider: provider.name } })}
                                                                on:error={() => failedBanners = { ...failedBanners, [provider.id]: true }}
                                                        />
                                                    </div>
                                                </button>
                                            {:else}
                                                <button
                                                        type="button"
                                                        class="btn-action btn-sso-text"
                                                        disabled={isSsoLoading}
                                                        on:click={() => startSsoLogin(provider.id)}
                                                >
                                                    {activeSsoProviderId === provider.id
                                                        ? $t('auth.sso_redirecting', { values: { provider: provider.name } })
                                                        : $t('auth.sso_login_via', { values: { provider: provider.name } })}
                                                </button>
                                            {/if}
                                        {/each}
                                    </div>
                                </div>
                            {/if}
                        </div>
                    {/if}
                </div>

                <div class="fast-log-in-side">
                    <h3 class="quick-connect-title">{$t('quick-connect')}</h3>
                    {#if !isServerValid}
                        <div class="qc-hint">{$t('quick_connect.need_server')}</div>
                    {:else if qcCode}
                        <button
                                type="button"
                                class="qc-code"
                                class:copied={qcCopied}
                                on:click={copyQuickConnectCode}
                                title={$t('quick_connect.click_to_copy')}
                                aria-label={$t('quick_connect.code_label')}
                        >
                            <span>{qcCode.slice(0, 3)}</span><span>{qcCode.slice(3)}</span>
                        </button>
                        <div class="qc-copy-state">{qcCopied ? $t('quick_connect.copied') : $t('quick_connect.click_to_copy')}</div>
                        <div class="qc-timer" title={$t('quick_connect.new_code_in', { values: { seconds: Math.ceil(qcRemainingMs / 1000) } })}>
                            <div class="qc-timer-bar" style="width: {(qcRemainingMs / QC_CODE_TTL_MS) * 100}%"></div>
                        </div>
                        {#if qcFailed}
                            <div class="qc-hint qc-warning">{$t('quick_connect.connection_problem')}</div>
                        {/if}
                    {:else if qcFailed}
                        <div class="qc-hint qc-warning">{$t('quick_connect.unavailable')}</div>
                    {:else}
                        <div class="qc-hint">{$t('quick_connect.loading')}</div>
                    {/if}
                </div>
            </div>

            {#if retMessage}
                <h4 class="auth-message">{retMessage}</h4>
            {/if}
        </div>
    </div>
</main>