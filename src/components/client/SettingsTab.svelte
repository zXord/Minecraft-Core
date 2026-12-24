<script>
  import { createEventDispatcher, onDestroy } from 'svelte';
  import { clientState } from '../../stores/clientStore.js';
  import OfflineProfile from './OfflineProfile.svelte';

  export let instance;
  export let authStatus;
  export let authData;
  export let username;
  export let authenticateWithMicrosoft;
  export let selectOfflineProfile = () => {};
  export let identityLocked = false;
  export let openClientFolder;
  export let deleteFiles;
  export let promptDelete;
  export let serverInfo;
  export let clientSyncStatus;
  export let clientSyncInfo;
  export let clientDownloadProgress = { type: '', task: '', total: 0, current: 0 };
  export let checkClientSynchronization;
  export let redownloadClient;
  export let redownloadClientFull;
  export let packState = null;
  $: legacyContentAllowed = packState?.status === 'unmanaged';

  // Create event dispatcher for communicating state changes to parent
  const dispatch = createEventDispatcher();

  // Enhanced state management
  let isAuthenticating = false;
  let isCheckingClient = false;
  let isRedownloading = false;
  let isRedownloadingFull = false;
  let isDeletingInstance = false;
  let showCopyConfirmation = false;
  let lastAuthDate = authData?.lastLogin || null;
  let clientFolderSize = null; // bytes
  let clientFolderSizeLoading = false;
  let reusableAuthAccounts = [];
  let reusableAuthLoading = false;
  let reusableAuthError = '';
  let selectedReusableAuthInstanceId = '';
  let isImportingExistingAuth = false;
  let reusableAuthLoadKey = '';
  let importRequestSequence = 0;
  let settingsDisposed = false;
  onDestroy(() => { settingsDisposed = true; importRequestSequence += 1; });

  function formatBytes(bytes) {
    if (bytes === 0) return '0 B';
    if (!bytes || isNaN(bytes)) return '—';
    const k = 1024; const sizes = ['B','KB','MB','GB','TB'];
    const i = Math.min(Math.floor(Math.log(bytes)/Math.log(k)), sizes.length-1);
    return `${(bytes/Math.pow(k,i)).toFixed(2)} ${sizes[i]}`;
  }

  async function loadClientFolderSize() {
    if (!instance?.path) return;
    clientFolderSizeLoading = true;
    try {
      const res = await window.electron.invoke('get-folder-size', { path: instance.path });
      if (res?.success) clientFolderSize = res.size;
    } catch (_) {
      // silently ignore
    } finally {
      clientFolderSizeLoading = false;
    }
  }
  
  // Download source preferences (Modrinth is now default)
  let primaryDownloadSource = 'modrinth';
  let fallbackDownloadSource = 'server';

  // Invite link updates (client connection info)
  let inviteLinkInput = '';
  let inviteLinkStatus = 'idle'; // idle, saving
  let inviteLinkError = '';
  let inviteLinkSeed = '';
  
  // Load download preferences on component mount
  import { onMount } from 'svelte';
  
  onMount(async () => {
    try {
      const preferences = await window.electron.invoke('get-download-preferences', { instanceId: instance.path });
      if (preferences) {
        primaryDownloadSource = preferences.primarySource || 'modrinth';
        fallbackDownloadSource = preferences.fallbackSource || 'server';
        if (
          !['server', 'modrinth'].includes(fallbackDownloadSource) ||
          fallbackDownloadSource === primaryDownloadSource
        ) {
          updateFallbackSource(primaryDownloadSource);
        }
      }
      loadClientFolderSize();
      loadReusableAuthAccounts();
    } catch (error) {
      // Failed to load preferences, will use defaults
    }
  });

  $: {
    const nextLoadKey = `${instance?.id || ''}:${instance?.path || ''}`;
    if (nextLoadKey && nextLoadKey !== reusableAuthLoadKey) {
      reusableAuthLoadKey = nextLoadKey;
      importRequestSequence += 1;
      isImportingExistingAuth = false;
      loadReusableAuthAccounts();
    }
  }

  $: if (authData?.lastLogin || authData?.savedAt) {
    lastAuthDate = authData.lastLogin || authData.savedAt;
  }

  // Enhanced functions with loading states
  async function handleAuthenticate() {
    if (identityLocked) return;
    isAuthenticating = true;
    try {
      // Clear existing auth and force fresh login
      if (authStatus === 'authenticated') {
        // Dispatch auth state clear to parent component
        dispatch('auth-state-changed', {
          authStatus: 'needs-auth',
          username: '',
          authData: null
        });
      }
      
      // Call authentication with force flag
      await authenticateWithMicrosoft(true);
      lastAuthDate = new Date().toISOString();
      await loadReusableAuthAccounts();
    } finally {
      isAuthenticating = false;
    }
  }

  function formatSavedAuthDate(value) {
    if (!value) return 'Last updated recently';
    try {
      return `Saved ${new Date(value).toLocaleString()}`;
    } catch {
      return 'Saved recently';
    }
  }

  async function loadReusableAuthAccounts() {
    if (!instance?.path) {
      reusableAuthAccounts = [];
      selectedReusableAuthInstanceId = '';
      reusableAuthError = '';
      return;
    }

    reusableAuthLoading = true;
    reusableAuthError = '';

    try {
      const result = await window.electron.invoke('minecraft-list-reusable-auth', {
        targetClientPath: instance.path,
        targetInstanceId: instance.id
      });

      if (!result?.success) {
        throw new Error(result?.error || 'Failed to load reusable accounts');
      }

      reusableAuthAccounts = Array.isArray(result.accounts) ? result.accounts : [];
      if (!reusableAuthAccounts.some((account) => account.instanceId === selectedReusableAuthInstanceId)) {
        selectedReusableAuthInstanceId = reusableAuthAccounts[0]?.instanceId || '';
      }
    } catch (error) {
      reusableAuthAccounts = [];
      selectedReusableAuthInstanceId = '';
      reusableAuthError = error?.message || 'Failed to load reusable accounts';
    } finally {
      reusableAuthLoading = false;
    }
  }

  async function handleImportExistingAuth() {
    if (identityLocked || !instance?.path || !selectedReusableAuthInstanceId) return;
    const targetPath = instance.path;
    const targetId = instance.id;
    const request = ++importRequestSequence;
    const currentImport = () => !settingsDisposed && request === importRequestSequence
      && instance?.id === targetId && instance?.path === targetPath;

    isImportingExistingAuth = true;
    reusableAuthError = '';

    try {
      const importResult = await window.electron.invoke('minecraft-import-auth-from-instance', {
        targetClientPath: targetPath,
        sourceInstanceId: selectedReusableAuthInstanceId
      });
      if (!currentImport()) return;

      if (!importResult?.success) {
        throw new Error(importResult?.error || 'Failed to import login');
      }

      const authResult = await window.electron.invoke('minecraft-load-auth', {
        clientPath: targetPath
      });
      if (!currentImport()) return;

      if (!authResult?.success) {
        throw new Error(authResult?.error || 'Imported login could not be loaded');
      }

      lastAuthDate = new Date().toISOString();
      dispatch('auth-state-changed', {
        authStatus: 'authenticated',
        username: authResult.username,
        authData: {
          username: authResult.username,
          uuid: authResult.uuid
        }
      });
      dispatch('show-message', {
        type: 'success',
        message: `Imported ${authResult.username} from ${importResult.sourceInstanceName}`
      });
      await loadReusableAuthAccounts();
    } catch (error) {
      if (!currentImport()) return;
      reusableAuthError = error?.message || 'Failed to import login';
      dispatch('show-message', {
        type: 'error',
        message: reusableAuthError
      });
    } finally {
      if (currentImport()) isImportingExistingAuth = false;
    }
  }



  async function handleCheckClient() {
    isCheckingClient = true;
    try {
      await checkClientSynchronization();
    } finally {
      isCheckingClient = false;
    }
  }

  async function handleRedownload() {
    isRedownloading = true;
    try {
      await redownloadClient();
    } finally {
      isRedownloading = false;
    }
  }

  async function handleRedownloadFull() {
    isRedownloadingFull = true;
    try {
      await redownloadClientFull();
    } finally {
      isRedownloadingFull = false;
    }
  }

  async function handleDeleteInstance() {
    isDeletingInstance = true;
    try {
      await promptDelete();
    } finally {
      isDeletingInstance = false;
    }
  }

  // Copy path functionality
  async function copyPath() {
    if (instance.path) {
      try {
        await navigator.clipboard.writeText(instance.path);
        showCopyConfirmation = true;
        setTimeout(() => {
          showCopyConfirmation = false;
        }, 2000);
          } catch (err) {
      // TODO: Add proper logging - Failed to copy path
    }
    }
  }
  
  // Download source preference handlers
  function getFallbackSourceName(source) {
    switch (source) {
      case 'server': return 'Server';
      case 'modrinth': return 'Modrinth';
      case 'none': return 'None';
      default: return 'Unknown';
    }
  }
  
  function updateFallbackSource(primary) {
    // Set fallback to the next best option
    if (primary === 'server') {
      fallbackDownloadSource = 'modrinth';
    } else if (primary === 'modrinth') {
      fallbackDownloadSource = 'server';
    }
  }
  
  async function handleDownloadSourceChange() {
    try {
      // Update fallback source based on primary choice
      updateFallbackSource(primaryDownloadSource);
      
      // Save preferences to backend
      await window.electron.invoke('set-download-preferences', {
        instanceId: instance.path,
        primarySource: primaryDownloadSource,
        fallbackSource: fallbackDownloadSource
      });
      
      // Preferences updated successfully
    } catch (error) {
      // Failed to save preferences, user will see no visual feedback but can try again
    }
  }

  function isValidIpv4(host) {
    const ipv4Regex = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
    return ipv4Regex.test(host);
  }

  function isValidIpv6(host) {
    if (!host || !host.includes(':')) return false;
    return /^[0-9a-fA-F:]+$/.test(host);
  }

  function formatInviteHost(host) {
    if (isValidIpv6(host) && !host.startsWith('[')) {
      return `[${host}]`;
    }
    return host;
  }

  function validateInviteHost(host) {
    if (!host) return false;
    const hostRegex = /^(([a-zA-Z0-9]|[a-zA-Z0-9][a-zA-Z0-9\-]*[a-zA-Z0-9])\.)*([A-Za-z0-9]|[A-Za-z0-9][A-Za-z0-9\-]*[A-Za-z0-9])$/;
    return hostRegex.test(host) || isValidIpv4(host) || isValidIpv6(host);
  }

  function validateInvitePort(port) {
    const portNum = parseInt(port, 10);
    return !isNaN(portNum) && portNum >= 1 && portNum <= 65535;
  }

  function parseInviteLink(value) {
    const trimmed = (value || '').trim();
    if (!trimmed) return { ok: false, error: 'Invite link is required.' };

    let parsed;
    try {
      if (/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\//.test(trimmed)) {
        parsed = new URL(trimmed);
      } else {
        parsed = new URL(`https://${trimmed}`);
      }
    } catch {
      return { ok: false, error: 'Invalid invite link format.' };
    }

    let protocol = (parsed.protocol || '').replace(':', '').toLowerCase();
    if (protocol === 'mccore' || protocol === 'minecraft-core' || protocol === 'mc') {
      protocol = 'https';
    }
    if (protocol !== 'http' && protocol !== 'https') {
      protocol = 'https';
    }

    const host = parsed.hostname || '';
    const port = parsed.port || '8080';
    const fragmentParams = new URLSearchParams((parsed.hash || '').replace(/^#/, ''));
    const secret = fragmentParams.get('secret') || fragmentParams.get('s') || parsed.searchParams.get('secret') || parsed.searchParams.get('s') || '';
    const fingerprint = fragmentParams.get('fp') || fragmentParams.get('fingerprint') || parsed.searchParams.get('fp') || parsed.searchParams.get('fingerprint') || '';

    if (!host || !validateInviteHost(host)) {
      return { ok: false, error: 'Invite link host is invalid.' };
    }
    if (!validateInvitePort(port)) {
      return { ok: false, error: 'Invite link port is invalid.' };
    }
    if (!secret) {
      return { ok: false, error: 'Invite link is missing the secret.' };
    }

    return { ok: true, host, port, protocol, secret, fingerprint };
  }

  function buildInviteLinkFromInstance() {
    const host = instance?.serverIp ? String(instance.serverIp).trim() : '';
    const port = instance?.serverPort ? String(instance.serverPort).trim() : '8080';
    const protocol = instance?.serverProtocol && String(instance.serverProtocol).trim().toLowerCase() === 'http' ? 'http' : 'https';
    const secret = instance?.inviteSecret ? String(instance.inviteSecret).trim() : '';
    const fingerprint = instance?.managementCertFingerprint ? String(instance.managementCertFingerprint).trim() : '';
    if (!host || !secret) return '';
    const fpParam = fingerprint ? `&fp=${encodeURIComponent(fingerprint)}` : '';
    const formattedHost = formatInviteHost(host);
    return `${protocol}://${formattedHost}:${port}/#secret=${encodeURIComponent(secret)}${fpParam}`;
  }

  $: {
    const currentInvite = buildInviteLinkFromInstance();
    if (currentInvite && (inviteLinkInput === '' || inviteLinkInput === inviteLinkSeed)) {
      inviteLinkSeed = currentInvite;
      inviteLinkInput = currentInvite;
    }
  }

  async function handleInviteLinkSave() {
    inviteLinkError = '';
    inviteLinkStatus = 'saving';

    const parsed = parseInviteLink(inviteLinkInput);
    if (!parsed.ok) {
      inviteLinkError = parsed.error;
      inviteLinkStatus = 'idle';
      return;
    }

    try {
      const res = await window.electron.invoke('save-client-config', {
        path: instance?.path,
        serverIp: parsed.host,
        serverPort: parsed.port,
        serverProtocol: parsed.protocol,
        inviteSecret: parsed.secret,
        managementCertFingerprint: parsed.fingerprint || '',
        clientId: instance?.clientId || instance?.id,
        clientName: instance?.clientName || instance?.name,
        sessionToken: instance?.sessionToken
      });

      if (!res || !res.success) {
        inviteLinkError = res?.error || 'Failed to update invite link.';
      } else {
        const updatedLink = `${parsed.protocol}://${formatInviteHost(parsed.host)}:${parsed.port}/#secret=${encodeURIComponent(parsed.secret)}`;
        inviteLinkSeed = updatedLink;
        inviteLinkInput = updatedLink;
        dispatch('invite-link-updated', {
          id: instance?.id,
          path: instance?.path,
          serverIp: parsed.host,
          serverPort: parsed.port,
          serverProtocol: parsed.protocol,
          inviteSecret: parsed.secret,
          managementCertFingerprint: parsed.fingerprint || ''
        });
        dispatch('show-message', { type: 'success', message: 'Invite link updated.' });
      }
    } catch (error) {
      inviteLinkError = error?.message || 'Failed to update invite link.';
    } finally {
      inviteLinkStatus = 'idle';
    }
  }

  // Derive client loader info for quick display (fallback to profile name parsing)
  function formatLoaderName(loaderType) {
    if (!loaderType) return 'Loader';
    return String(loaderType).charAt(0).toUpperCase() + String(loaderType).slice(1);
  }

  function extractLoaderVersionFromProfile(profileName, loaderType = null) {
    if (!profileName || typeof profileName !== 'string') return null;
    const normalizedProfile = String(profileName);
    const normalizedLoader = loaderType ? String(loaderType).toLowerCase() : '';

    if (normalizedLoader === 'forge' && normalizedProfile.includes('-forge-')) {
      return normalizedProfile.split('-forge-').slice(1).join('-') || null;
    }

    if (normalizedProfile.startsWith('fabric-loader-')) {
      const remainder = normalizedProfile.slice('fabric-loader-'.length);
      const lastDash = remainder.lastIndexOf('-');
      if (lastDash === -1) return remainder || null;
      const loaderVersion = remainder.slice(0, lastDash);
      const suffix = remainder.slice(lastDash + 1);
      return suffix && /^[0-9]/.test(suffix) ? (loaderVersion || null) : (remainder || null);
    }

    const inlineFabricMatch = normalizedProfile.match(/-fabric([0-9][^-\s]*)/i);
    if (inlineFabricMatch) {
      return inlineFabricMatch[1] || null;
    }

    return null;
  }
  $: resolvedServerLoaderType = serverInfo?.loaderType || null;
  $: derivedProfileLoaderVersion = extractLoaderVersionFromProfile(
    clientSyncInfo?.installedLoaderProfile ||
    clientSyncInfo?.installedFabricProfile ||
    clientSyncInfo?.fabricProfileName ||
    clientSyncInfo?.targetVersion,
    clientSyncInfo?.installedLoaderType || clientSyncInfo?.loaderType || resolvedServerLoaderType
  );
  $: clientLoaderType = clientSyncInfo?.installedLoaderType
    || clientSyncInfo?.loaderType
    || resolvedServerLoaderType
    || null;
  $: clientLoaderVersion = clientSyncInfo?.installedLoaderVersion
    || clientSyncInfo?.loaderVersion
    || clientSyncInfo?.installedFabricVersion
    || clientSyncInfo?.fabricVersion
    || derivedProfileLoaderVersion
    || null;

  // Auto-trigger a silent client check to populate loader detection when missing
  let fabricAutoChecked = false;
  let fabricAutoCheckInProgress = false;
  let fabricAutoCheckCooldown = false;

  // Retry the automatic loader detection after a short delay when a sync check is skipped
  function scheduleFabricAutoRetry() {
    if (!legacyContentAllowed) return;
    if (fabricAutoCheckCooldown) return;
    fabricAutoCheckCooldown = true;
    setTimeout(() => {
      fabricAutoCheckCooldown = false;
    }, 1200);
  }

  $: if (
    legacyContentAllowed &&
    !fabricAutoChecked &&
    !fabricAutoCheckInProgress &&
    !fabricAutoCheckCooldown &&
    serverInfo?.loaderType &&
    serverInfo.loaderType !== 'vanilla' &&
    !clientLoaderVersion &&
    typeof checkClientSynchronization === 'function'
  ) {
    fabricAutoCheckInProgress = true;
    Promise.resolve(checkClientSynchronization(true))
      .then((result) => {
        if (result?.skipped) {
          scheduleFabricAutoRetry();
        } else {
          fabricAutoChecked = true;
        }
      })
      .catch(() => {
        scheduleFabricAutoRetry();
      })
      .finally(() => {
        fabricAutoCheckInProgress = false;
      });
  }
  $: serverLoaderVersion =
    serverInfo?.loaderType && serverInfo.loaderType !== 'vanilla'
      ? (serverInfo.loaderVersion || null)
      : null;
  $: comparableServerLoaderVersion =
    serverLoaderVersion && typeof serverLoaderVersion === 'string' && serverLoaderVersion.trim().toLowerCase() === 'latest'
      ? (clientSyncInfo?.loaderVersion || clientSyncInfo?.fabricVersion || clientLoaderVersion || null)
      : serverLoaderVersion;
  $: loaderTypeMismatch =
    serverInfo?.loaderType &&
    serverInfo.loaderType !== 'vanilla' &&
    clientLoaderType &&
    clientLoaderType !== serverInfo.loaderType;
  $: loaderMismatch =
    loaderTypeMismatch ||
    (comparableServerLoaderVersion && clientLoaderVersion && comparableServerLoaderVersion !== clientLoaderVersion);
  $: loaderMissing =
    serverLoaderVersion &&
    (!clientLoaderType || !clientLoaderVersion) &&
    clientSyncStatus !== 'ready';
</script>

      <div class="settings-container">
  <!-- Enhanced Compact Cards Layout -->
  <div class="settings-cards">
    <!-- Combined Status & Client Overview Card -->
    <div class="settings-card overview-card">
      <div class="card-header">
        <h3>📋 Client Overview</h3>
        <div class="status-pills">
          <div class="status-pill {$clientState.connectionStatus}">
            <div class="status-dot"></div>
            <span>Management: {$clientState.connectionStatus === 'connected' ? 'Connected' : 'Disconnected'}</span>
          </div>
          <div class="status-pill {$clientState.minecraftServerStatus}">
            <div class="status-dot"></div>
            <span>Server: {$clientState.minecraftServerStatus === 'running' ? 'Running' : 'Stopped'}</span>
          </div>
        </div>
      </div>
      <div class="card-content">
        <div class="info-grid">

          <div class="info-row enhanced" title="Management server address">
            <div class="info-label">
              <span class="info-icon">🖥️</span>
              <span>Management Server</span>
            </div>
            <span class="info-value">{instance.serverIp || 'localhost'}:{instance.serverPort || '8080'}</span>
          </div>
          <div class="info-row enhanced" title="Local client installation path">
            <div class="info-label">
              <span class="info-icon">📁</span>
              <span>Client Path</span>
            </div>
            <div class="path-container">
              <span class="info-value path-text">{instance.path || 'Not configured'}</span>
              {#if instance.path}
                <div class="path-actions">
                  <button class="icon-btn" on:click={copyPath} title="Copy path" disabled={showCopyConfirmation}>
                    {showCopyConfirmation ? '✅' : '📋'}
                  </button>
                  <button class="icon-btn" on:click={openClientFolder} title="Open client folder">📁</button>
                </div>
              {/if}
            </div>
          </div>
          {#if instance.path}
          <div class="info-row enhanced" title="Total size of the client folder">
            <div class="info-label">
              <span class="info-icon">💾</span>
              <span>Folder Size</span>
            </div>
            <span class="info-value">
              {clientFolderSizeLoading ? 'Calculating...' : (clientFolderSize !== null ? formatBytes(clientFolderSize) : '—')}
              {#if !clientFolderSizeLoading}
                <button class="icon-btn" on:click={loadClientFolderSize} title="Refresh size" style="margin-left:6px;">🔄</button>
              {/if}
            </span>
          </div>
          {/if}
        </div>
      </div>
    </div>

    <!-- Authentication & Client Management Combined (60/40 Split) -->
    <div class="settings-card dual-card">
      <div class="card-content">
        <div class="dual-sections asymmetric">
          <!-- Authentication Section (40%) -->
          <div class="section auth-section">
            <div class="section-header">
              <h4>🔐 Authentication</h4>
              <div class="status-badge {authStatus === 'authenticated' ? 'success' : 'error'}">
                {authStatus === 'authenticated' ? '✅ Logged In' : authStatus === 'offline' ? 'Offline (unauthenticated)' : '❌ Not Authenticated'}
              </div>
          </div>
            <div class="section-content">
            {#if authStatus === 'authenticated'}
                <p class="auth-description">Logged in as <strong>{username}</strong></p>
                {#if lastAuthDate}
                  <p class="auth-date">Last login: {new Date(lastAuthDate).toLocaleDateString()}</p>
                {/if}
                <p class="auth-note">Authentication is managed automatically. Click below only if you need to refresh your login.</p>
                <div class="auth-buttons">
                <button 
                  class="modern-btn secondary sm" 
                  on:click={handleAuthenticate} 
                  disabled={isAuthenticating || identityLocked}
                  title="Get fresh authentication token"
                >
                  {isAuthenticating ? '⏳ Authenticating...' : '🔄 Refresh Login'}
                </button>
                </div>
            {:else}
                <p class="auth-description">{authStatus === 'offline' ? `Offline username: ${username}` : 'Choose a Microsoft account or an offline profile.'}</p>
                <div class="auth-buttons stacked">
                  <button 
                    class="modern-btn primary sm" 
                    on:click={handleAuthenticate} 
                    disabled={isAuthenticating || identityLocked}
                    title="Login with Microsoft"
                  >
                    {isAuthenticating ? '⏳ Authenticating...' : '🔑 Login with Microsoft'}
                  </button>
                </div>
            {/if}

            <OfflineProfile {selectOfflineProfile} disabled={identityLocked || isImportingExistingAuth} />

            <div class="reuse-auth-panel">
              <div class="reuse-auth-header">
                <h5>Use Existing Logged-In Account</h5>
                <button class="modern-btn tertiary sm" on:click={loadReusableAuthAccounts} disabled={reusableAuthLoading}>
                  {reusableAuthLoading ? 'Refreshing...' : 'Refresh'}
                </button>
              </div>

              {#if reusableAuthError}
                <p class="reuse-auth-error">{reusableAuthError}</p>
              {/if}

              {#if reusableAuthLoading && reusableAuthAccounts.length === 0}
                <p class="reuse-auth-note">Checking other client instances for saved logins...</p>
              {:else if reusableAuthAccounts.length > 0}
                <p class="reuse-auth-note">Copy a saved login from another client instance into this instance.</p>
                <div class="reuse-auth-list">
                  {#each reusableAuthAccounts as account (account.instanceId)}
                    <label class="reuse-auth-option">
                      <input
                        type="radio"
                        name="reusable-auth-account"
                        value={account.instanceId}
                        bind:group={selectedReusableAuthInstanceId}
                      />
                      <div class="reuse-auth-copy">
                        <strong>{account.username}</strong>
                        <span>{account.instanceName}</span>
                        <span>{formatSavedAuthDate(account.savedAt)}</span>
                      </div>
                    </label>
                  {/each}
                </div>
                <button
                  class="modern-btn secondary sm"
                  on:click={handleImportExistingAuth}
                  disabled={identityLocked || !selectedReusableAuthInstanceId || isImportingExistingAuth}
                >
                  {isImportingExistingAuth ? 'Importing Login...' : 'Use Selected Login'}
                </button>
              {:else}
                <p class="reuse-auth-note">No reusable logins were found on other client instances yet.</p>
              {/if}
            </div>
            </div>
          </div>
          
          <!-- Client Management Section (60%) -->
          {#if legacyContentAllowed}<div class="section management-section">
            <div class="section-header">
              <h4>🎮 Client Management</h4>
              {#if serverInfo?.minecraftVersion}
                <div class="version-badge">{serverInfo.minecraftVersion}</div>
              {/if}
              {#if serverLoaderVersion}
                <div class="loader-badges">
                  <span class="loader-pill">Server {formatLoaderName(serverInfo?.loaderType)}: {serverLoaderVersion}</span>
                  <span class="loader-pill {loaderMismatch || loaderMissing ? 'warn' : 'ok'}">
                    Client {formatLoaderName(clientLoaderType || serverInfo?.loaderType)}: {clientLoaderVersion || 'not detected'}
                  </span>
                </div>
              {/if}
            </div>
            <div class="section-content">
            {#if serverInfo?.minecraftVersion}
                <div class="client-status-compact">
                  <span class="status-label">Status:</span>
                  <div class="status-indicator {clientSyncStatus}">
                {#if clientSyncStatus === 'ready'}
                  ✅ Ready
                {:else if clientSyncStatus === 'needed'}
                      ⚠️ Needs Download
                {:else if clientSyncStatus === 'downloading'}
                      {@const percentage = Math.round((clientDownloadProgress.current / clientDownloadProgress.total) * 100) || 0}
                      📥 Downloading {percentage}% {clientDownloadProgress.phase ? `• ${clientDownloadProgress.phase}` : ''}
                {:else}
                  ❓ Unknown
                {/if}
                  </div>
                </div>
              
                <div class="action-buttons compact">
                  <button 
                    class="modern-btn secondary sm" 
                    on:click={handleCheckClient}
                    disabled={isCheckingClient}
                    title="Check client files integrity"
                  >
                    {isCheckingClient ? '⏳ Checking...' : '🔍 Check Files'}
                </button>
                  <button 
                    class="modern-btn warning sm" 
                    on:click={handleRedownload}
                    disabled={isRedownloading || isRedownloadingFull}
                    title="Repair client files (smart fix - preserves libraries and assets)"
                  >
                    {isRedownloading ? '⏳ Repairing...' : '🔧 Repair Client'}
                </button>
                  <button 
                    class="modern-btn danger sm" 
                    on:click={handleRedownloadFull}
                    disabled={isRedownloading || isRedownloadingFull}
                    title="Clear everything and re-download (slower but thorough)"
                  >
                    {isRedownloadingFull ? '⏳ Clearing...' : '🗑️ Clear All & Re-download'}
                </button>
              </div>
              
                <p class="help-text">
                  <strong>Repair Client</strong>: Fixes most issues quickly. <strong>Clear All</strong>: For stubborn problems.
              </p>
            {:else}
                <div class="no-connection">
                  <p>❌ No server connection</p>
                </div>
            {/if}
            </div>
          </div>
          {:else}<div class="section management-section"><h4>Matching client pack</h4><p>Content and the exact runtime are checked through Matching client pack. Legacy repair and version cleanup are disabled while this client is managed or its requirement is unavailable.</p></div>{/if}
        </div>
      </div>
          </div>
          
    <!-- Download Preferences Card -->
    <div class="settings-card compact-card">
      <div class="card-header">
        <h3>📥 Download Preferences</h3>
      </div>
      <div class="card-content">
        <div class="compact-setting-row">
          <div class="setting-group compact">
            <label class="setting-label compact" for="primary-download-source">
              <span class="label-text">Primary Source</span>
            </label>
            <select id="primary-download-source" class="modern-select compact" bind:value={primaryDownloadSource} on:change={handleDownloadSourceChange}>
              <option value="modrinth">Modrinth (Recommended)</option>
              <option value="server">Server</option>
            </select>
          </div>
          
          <div class="setting-group compact">
            <label class="setting-label compact" for="fallback-download-source">
              <span class="label-text">Fallback Source</span>
            </label>
            <select id="fallback-download-source" class="modern-select compact" bind:value={fallbackDownloadSource} disabled>
              <option value={fallbackDownloadSource}>{getFallbackSourceName(fallbackDownloadSource)}</option>
            </select>
          </div>
        </div>
        
        <div class="setting-info compact">
          <p class="info-text">
            {#if primaryDownloadSource === 'modrinth'}
              Modrinth is tried first. If it fails, the app will ask before switching to Server.
            {:else if primaryDownloadSource === 'server'}
              Server is tried first. If it fails, the app will ask before switching to Modrinth.
            {:else}
              Downloads will attempt from {getFallbackSourceName(primaryDownloadSource)} first, then ask before using {getFallbackSourceName(fallbackDownloadSource)}.
            {/if}
          </p>
        </div>
      </div>
    </div>

    <!-- Invite Link Card -->
    <div class="settings-card compact-card">
      <div class="card-header">
        <h3>Invite Link</h3>
      </div>
      <div class="card-content">
        <div class="setting-group compact">
          <label class="setting-label compact" for="invite-link-input">
            <span class="label-text">Current Invite Link</span>
          </label>
          <input
            id="invite-link-input"
            class="modern-input"
            type="text"
            bind:value={inviteLinkInput}
            placeholder="https://host:port/#secret=..."
          />
        </div>
        {#if inviteLinkError}
          <div class="setting-info error">
            <p class="info-text">{inviteLinkError}</p>
          </div>
        {/if}
        <div class="action-row">
          <button
            class="modern-btn primary sm"
            on:click={handleInviteLinkSave}
            disabled={inviteLinkStatus === 'saving' || !instance?.path}
          >
            {inviteLinkStatus === 'saving' ? 'Saving...' : 'Update Invite Link'}
          </button>
        </div>
        <div class="setting-info compact">
          <p class="info-text">Paste a new invite link here if the server owner rotates the secret.</p>
        </div>
      </div>
    </div>

    <!-- Enhanced Danger Zone Card -->
    <div class="settings-card danger-card">
      <div class="card-header">
        <h3>⚠️ Danger Zone</h3>
        <div class="warning-badge" title="These actions are permanent">Destructive</div>
      </div>
      <div class="card-content">
        <p class="danger-warning">Actions cannot be undone. Please be careful.</p>
            
        <div class="danger-actions">
            {#if instance.path}
            <div class="delete-option">
              <label class="checkbox-container" title="Include all client files in deletion">
                  <input type="checkbox" bind:checked={deleteFiles} />
                <span class="checkbox-label">Delete all client files</span>
                </label>
              <p class="delete-path">{instance.path}</p>
              </div>
            {/if}
            
            <button 
            class="modern-btn danger sm" 
            on:click={handleDeleteInstance}
            disabled={isDeletingInstance}
            title="Permanently delete this client instance"
          >
            {isDeletingInstance ? '⏳ Deleting...' : '🗑️ Delete Instance'}
            </button>
        </div>
      </div>
          </div>
        </div>
      </div>

<style>
  .settings-container {
    padding: 1rem;
    max-width: 100%;
    margin: 0 auto;
    box-sizing: border-box;
    overflow-x: hidden;
  }

  /* Enhanced Cards Layout */
  .settings-cards {
    display: grid;
    gap: 0.75rem;
    grid-template-columns: 1fr;
  }

  .settings-card {
    background: rgba(31, 41, 55, 0.6);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 6px;
    overflow: hidden;
    transition: all 0.2s ease;
  }

  .settings-card:hover {
    border-color: rgba(75, 85, 99, 0.5);
    background: rgba(31, 41, 55, 0.7);
    transform: translateY(-1px);
  }

  .card-header {
    background: rgba(17, 24, 39, 0.8);
    padding: 0.6rem 1rem;
    border-bottom: 1px solid rgba(75, 85, 99, 0.3);
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.75rem;
    flex-wrap: wrap;
  }

  .card-header h3 {
    margin: 0;
    color: #e2e8f0;
    font-size: 0.9rem;
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }

  .card-content {
    padding: 0.75rem 1rem;
  }

  /* Status Pills (Replacing separate status header) */
  .status-pills {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .status-pill {
    display: flex;
    align-items: center;
    gap: 0.3rem;
    padding: 0.25rem 0.6rem;
    border-radius: 12px;
    font-size: 0.65rem;
    font-weight: 600;
    border: 1px solid transparent;
    transition: all 0.2s ease;
  }

  .status-pill.connected {
    background: rgba(16, 185, 129, 0.15);
    color: #10b981;
    border-color: rgba(16, 185, 129, 0.3);
  }

  .status-pill.running {
    background: rgba(16, 185, 129, 0.15);
    color: #10b981;
    border-color: rgba(16, 185, 129, 0.3);
  }

  .status-pill:not(.connected):not(.running) {
    background: rgba(239, 68, 68, 0.15);
    color: #ef4444;
    border-color: rgba(239, 68, 68, 0.3);
  }

  .status-pill .status-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
  }

  .status-pill.connected .status-dot,
  .status-pill.running .status-dot {
    background: #10b981;
    box-shadow: 0 0 4px rgba(16, 185, 129, 0.6);
  }

  .status-pill:not(.connected):not(.running) .status-dot {
    background: #ef4444;
    box-shadow: 0 0 4px rgba(239, 68, 68, 0.6);
  }

  /* Enhanced Info Grid with Icons and Hover */
  .info-grid {
    display: grid;
    gap: 0.4rem;
    grid-template-columns: 1fr;
  }

  .info-row {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0.4rem 0.6rem;
    background: rgba(17, 24, 39, 0.4);
    border-radius: 4px;
    border: 1px solid rgba(75, 85, 99, 0.2);
    gap: 0.75rem;
    min-height: 32px;
    transition: all 0.2s ease;
  }

  .info-row.enhanced:hover {
    background: rgba(17, 24, 39, 0.6);
    border-color: rgba(75, 85, 99, 0.4);
    transform: translateX(2px);
  }

  .info-label {
    font-size: 0.8rem;
    color: #9ca3af;
    font-weight: 500;
    min-width: fit-content;
    display: flex;
    align-items: center;
    gap: 0.4rem;
  }

  .info-icon {
    font-size: 0.9rem;
    opacity: 0.8;
  }

  .info-value {
    font-size: 0.8rem;
    color: #e2e8f0;
    font-weight: 500;
    text-align: right;
    word-break: break-all;
  }

  .path-container {
    display: flex;
    align-items: center;
    gap: 0.4rem;
    flex: 1;
    justify-content: flex-end;
  }

  .path-text {
    font-family: 'Monaco', 'Menlo', 'Ubuntu Mono', monospace;
    font-size: 0.7rem;
    background: rgba(17, 24, 39, 0.8);
    padding: 0.2rem 0.4rem;
    border-radius: 3px;
    border: 1px solid rgba(75, 85, 99, 0.3);
    transition: all 0.2s ease;
  }

  .path-text:hover {
    border-color: rgba(75, 85, 99, 0.5);
  }

  .path-actions {
    display: flex;
    gap: 0.25rem;
  }

  .icon-btn {
    background: rgba(75, 85, 99, 0.3);
    border: 1px solid rgba(75, 85, 99, 0.5);
    color: #e2e8f0;
    border-radius: 3px;
    padding: 0.2rem 0.4rem;
    font-size: 0.8rem;
    cursor: pointer;
    transition: all 0.2s ease;
    min-width: 24px;
    height: 24px;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .icon-btn:hover:not(:disabled) {
    background: rgba(75, 85, 99, 0.5);
    border-color: rgba(75, 85, 99, 0.7);
    transform: scale(1.05);
  }

  .icon-btn:disabled {
    background: rgba(16, 185, 129, 0.3);
    border-color: rgba(16, 185, 129, 0.5);
    color: #10b981;
    cursor: not-allowed;
  }

  /* Asymmetric Dual Sections (40/60 Split) */
  .dual-sections {
    display: grid;
    gap: 1rem;
    grid-template-columns: 1fr 1fr;
    width: 100%;
    max-width: 100%;
    box-sizing: border-box;
  }

  .dual-sections.asymmetric {
    grid-template-columns: 2fr 3fr;
  }

  /* Responsive dual sections */
  @media (max-width: 800px) {
    .dual-sections,
    .dual-sections.asymmetric {
      grid-template-columns: 1fr;
      gap: 0.75rem;
    }
  }

  .section {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  .section-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
    padding-bottom: 0.4rem;
    border-bottom: 1px solid rgba(75, 85, 99, 0.3);
  }

  .section-header h4 {
    margin: 0;
    color: #e2e8f0;
    font-size: 0.85rem;
    font-weight: 600;
    display: flex;
    align-items: center;
    gap: 0.3rem;
  }

  .section-content {
    display: flex;
    flex-direction: column;
    gap: 0.5rem;
  }

  /* Enhanced Status Badges */
  .status-badge {
    padding: 0.15rem 0.5rem;
    border-radius: 8px;
    font-size: 0.65rem;
    font-weight: 600;
    white-space: nowrap;
    transition: all 0.2s ease;
  }

  .status-badge:hover {
    transform: scale(1.05);
  }

  .status-badge.success {
    background: rgba(16, 185, 129, 0.15);
    color: #10b981;
    border: 1px solid rgba(16, 185, 129, 0.3);
  }

  .status-badge.error {
    background: rgba(239, 68, 68, 0.15);
    color: #ef4444;
    border: 1px solid rgba(239, 68, 68, 0.3);
  }

  .version-badge {
    background: rgba(59, 130, 246, 0.15);
    color: #3b82f6;
    border: 1px solid rgba(59, 130, 246, 0.3);
    padding: 0.15rem 0.5rem;
    border-radius: 8px;
    font-size: 0.65rem;
    font-weight: 600;
    font-family: 'Monaco', 'Menlo', 'Ubuntu Mono', monospace;
    transition: all 0.2s ease;
  }

  .version-badge:hover {
    transform: scale(1.05);
  }

  .loader-badges {
    display: flex;
    gap: 8px;
    flex-wrap: wrap;
  }

  .loader-pill {
    background: rgba(255, 255, 255, 0.06);
    border: 1px solid rgba(255, 255, 255, 0.1);
    color: #e5e7eb;
    padding: 0.2rem 0.45rem;
    border-radius: 999px;
    font-size: 0.65rem;
    font-weight: 600;
    font-family: 'Monaco', 'Menlo', 'Ubuntu Mono', monospace;
  }

  .loader-pill.ok {
    border-color: #22c55e33;
    color: #bbf7d0;
  }

  .loader-pill.warn {
    border-color: #f9731633;
    color: #fecdd3;
  }

  .warning-badge {
    background: rgba(245, 158, 11, 0.15);
    color: #f59e0b;
    border: 1px solid rgba(245, 158, 11, 0.3);
    padding: 0.15rem 0.5rem;
    border-radius: 8px;
    font-size: 0.65rem;
    font-weight: 600;
    transition: all 0.2s ease;
  }

  .warning-badge:hover {
    transform: scale(1.05);
  }

  /* Auth Section Enhancements */
  .auth-description {
    color: #d1d5db;
    margin: 0;
    line-height: 1.4;
    font-size: 0.8rem;
  }

  .auth-date {
    color: #9ca3af;
    margin: 0;
    font-size: 0.7rem;
    font-style: italic;
  }

  .auth-note {
    color: #10b981;
    margin: 0.5rem 0;
    font-size: 0.7rem;
    font-style: italic;
  }

  /* Client Management Enhancements */
  .client-status-compact {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0.4rem 0.6rem;
    background: rgba(17, 24, 39, 0.4);
    border-radius: 4px;
    border: 1px solid rgba(75, 85, 99, 0.2);
    transition: all 0.2s ease;
  }

  .client-status-compact:hover {
    background: rgba(17, 24, 39, 0.6);
    border-color: rgba(75, 85, 99, 0.4);
  }

  .status-indicator {
    padding: 0.15rem 0.5rem;
    border-radius: 8px;
    font-size: 0.7rem;
    font-weight: 600;
    transition: all 0.2s ease;
  }

  .status-indicator:hover {
    transform: scale(1.05);
  }

  .status-indicator.ready {
    background: rgba(16, 185, 129, 0.15);
    color: #10b981;
    border: 1px solid rgba(16, 185, 129, 0.3);
  }

  .status-indicator.needed {
    background: rgba(245, 158, 11, 0.15);
    color: #f59e0b;
    border: 1px solid rgba(245, 158, 11, 0.3);
  }

  .status-indicator.downloading {
    background: rgba(59, 130, 246, 0.15);
    color: #3b82f6;
    border: 1px solid rgba(59, 130, 246, 0.3);
  }

  /* Enhanced Action Buttons */
  .action-buttons {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
  }

  .action-buttons.compact {
    gap: 0.3rem;
  }

  .help-text {
    font-size: 0.7rem;
    color: #9ca3af;
    line-height: 1.4;
    margin-top: 0.5rem;
  }

  /* Auth buttons container */
  .auth-buttons {
    display: flex;
    gap: 0.5rem;
    flex-wrap: wrap;
    margin-top: 0.5rem;
  }

  .auth-buttons.stacked {
    flex-direction: column;
    align-items: flex-start;
  }

  .reuse-auth-panel {
    margin-top: 0.75rem;
    padding: 0.75rem;
    border-radius: 6px;
    border: 1px solid rgba(59, 130, 246, 0.18);
    background: rgba(17, 24, 39, 0.45);
    display: flex;
    flex-direction: column;
    gap: 0.55rem;
  }

  .reuse-auth-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: 0.5rem;
  }

  .reuse-auth-header h5 {
    margin: 0;
    color: #dbeafe;
    font-size: 0.78rem;
    font-weight: 600;
  }

  .reuse-auth-note {
    margin: 0;
    color: #9ca3af;
    font-size: 0.72rem;
    line-height: 1.45;
  }

  .reuse-auth-error {
    margin: 0;
    color: #fca5a5;
    font-size: 0.72rem;
    line-height: 1.45;
  }

  .reuse-auth-list {
    display: flex;
    flex-direction: column;
    gap: 0.45rem;
  }

  .reuse-auth-option {
    display: flex;
    gap: 0.6rem;
    align-items: flex-start;
    padding: 0.55rem 0.6rem;
    border-radius: 5px;
    border: 1px solid rgba(75, 85, 99, 0.35);
    background: rgba(31, 41, 55, 0.55);
    cursor: pointer;
    transition: border-color 0.2s ease, background 0.2s ease;
  }

  .reuse-auth-option:hover {
    border-color: rgba(96, 165, 250, 0.4);
    background: rgba(31, 41, 55, 0.75);
  }

  .reuse-auth-option input {
    margin-top: 0.2rem;
  }

  .reuse-auth-copy {
    display: flex;
    flex-direction: column;
    gap: 0.15rem;
    min-width: 0;
  }

  .reuse-auth-copy strong {
    color: #f3f4f6;
    font-size: 0.76rem;
  }

  .reuse-auth-copy span {
    color: #9ca3af;
    font-size: 0.69rem;
    line-height: 1.35;
  }



  .no-connection {
    text-align: center;
    padding: 1rem;
    color: #9ca3af;
    font-size: 0.8rem;
  }

  /* Enhanced Modern Buttons with Loading States */
  .modern-btn {
    padding: 0.4rem 0.75rem;
    border: 1px solid transparent;
    border-radius: 4px;
    font-size: 0.75rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
    white-space: nowrap;
    display: flex;
    align-items: center;
    gap: 0.3rem;
    text-decoration: none;
    position: relative;
    overflow: hidden;
  }

  .modern-btn:hover:not(:disabled) {
    transform: translateY(-1px);
    box-shadow: 0 2px 8px rgba(0, 0, 0, 0.15);
  }

  .modern-btn:disabled {
    opacity: 0.7;
    cursor: not-allowed;
    transform: none !important;
  }

  .modern-btn.sm {
    padding: 0.3rem 0.6rem;
    font-size: 0.7rem;
  }

  .modern-btn.primary {
    background: rgba(59, 130, 246, 0.15);
    color: #3b82f6;
    border-color: rgba(59, 130, 246, 0.3);
  }

  .modern-btn.primary:hover:not(:disabled) {
    background: rgba(59, 130, 246, 0.25);
    border-color: rgba(59, 130, 246, 0.5);
  }

  .modern-btn.secondary {
    background: rgba(75, 85, 99, 0.15);
    color: #d1d5db;
    border-color: rgba(75, 85, 99, 0.3);
  }

  .modern-btn.secondary:hover:not(:disabled) {
    background: rgba(75, 85, 99, 0.25);
    border-color: rgba(75, 85, 99, 0.5);
  }

  .modern-btn.tertiary {
    background: rgba(30, 41, 59, 0.7);
    color: #bfdbfe;
    border-color: rgba(96, 165, 250, 0.25);
  }

  .modern-btn.tertiary:hover:not(:disabled) {
    background: rgba(30, 41, 59, 0.95);
    border-color: rgba(96, 165, 250, 0.45);
  }

  .modern-btn.warning {
    background: rgba(245, 158, 11, 0.15);
    color: #f59e0b;
    border-color: rgba(245, 158, 11, 0.3);
  }

  .modern-btn.warning:hover:not(:disabled) {
    background: rgba(245, 158, 11, 0.25);
    border-color: rgba(245, 158, 11, 0.5);
  }

  .modern-btn.danger {
    background: rgba(239, 68, 68, 0.15);
    color: #ef4444;
    border-color: rgba(239, 68, 68, 0.3);
  }

  .modern-btn.danger:hover:not(:disabled) {
    background: rgba(239, 68, 68, 0.25);
    border-color: rgba(239, 68, 68, 0.5);
  }

  /* Enhanced Danger Zone */
  .danger-card {
    border-color: rgba(239, 68, 68, 0.3) !important;
  }

  .danger-card .card-header {
    background: rgba(127, 29, 29, 0.3);
    border-bottom-color: rgba(239, 68, 68, 0.3);
  }

  .danger-warning {
    color: #f87171;
    font-weight: 500;
    margin: 0 0 0.75rem 0;
    padding: 0.5rem;
    background: rgba(239, 68, 68, 0.1);
    border-radius: 4px;
    border: 1px solid rgba(239, 68, 68, 0.2);
    font-size: 0.8rem;
  }

  .danger-actions {
    display: flex;
    flex-direction: column;
    gap: 0.75rem;
  }

  .delete-option {
    display: flex;
    flex-direction: column;
    gap: 0.4rem;
  }

  .checkbox-container {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    cursor: pointer;
    transition: all 0.2s ease;
  }

  .checkbox-container:hover {
    transform: translateX(2px);
  }

  .checkbox-container input[type="checkbox"] {
    width: 14px;
    height: 14px;
    accent-color: #ef4444;
    transition: all 0.2s ease;
  }

  .checkbox-container input[type="checkbox"]:hover {
    transform: scale(1.1);
  }

  .checkbox-label {
    color: #e2e8f0;
    font-weight: 500;
    font-size: 0.8rem;
  }

  .delete-path {
    font-family: 'Monaco', 'Menlo', 'Ubuntu Mono', monospace;
    font-size: 0.7rem;
    color: #9ca3af;
    background: rgba(17, 24, 39, 0.8);
    padding: 0.3rem 0.5rem;
    border-radius: 3px;
    border: 1px solid rgba(75, 85, 99, 0.3);
    margin: 0;
    word-break: break-all;
  }

  /* Enhanced Responsive Design */
  @media (max-width: 768px) {
    .settings-container {
      padding: 0.5rem;
    }

    .card-header {
      padding: 0.5rem 0.75rem;
      flex-direction: column;
      align-items: flex-start;
      gap: 0.5rem;
    }

    .status-pills {
      flex-direction: column;
      gap: 0.25rem;
      width: 100%;
    }

    .status-pill {
      justify-content: center;
    }

    .card-content {
      padding: 0.5rem 0.75rem;
    }

    .dual-sections,
    .dual-sections.asymmetric {
      grid-template-columns: 1fr;
      gap: 0.75rem;
    }

    .info-row {
      flex-direction: column;
      align-items: flex-start;
      gap: 0.25rem;
      padding: 0.5rem;
    }

    .info-label {
      align-self: flex-start;
    }

    .info-value {
      text-align: left;
      align-self: flex-start;
    }

    .path-container {
      justify-content: flex-start;
      width: 100%;
    }

    .path-text {
      flex: 1;
      min-width: 0;
    }

    .action-buttons {
      flex-direction: column;
    }

    .modern-btn {
      justify-content: center;
    }

    .client-status-compact {
      flex-direction: column;
      gap: 0.5rem;
      align-items: flex-start;
    }

    .section-header {
      flex-direction: column;
      align-items: flex-start;
      gap: 0.25rem;
    }

    .danger-actions {
      gap: 0.5rem;
    }
  }

  /* Download Preferences Styles */
  .compact-card {
    padding: 0.75rem 1rem;
  }

  .compact-setting-row {
    display: flex;
    gap: 1rem;
    align-items: end;
  }

  .setting-group {
    margin-bottom: 1rem;
  }

  .setting-group.compact {
    margin-bottom: 0.5rem;
    flex: 1;
  }

  .setting-label {
    display: block;
    margin-bottom: 0.5rem;
  }

  .setting-label.compact {
    margin-bottom: 0.25rem;
  }

  .label-text {
    font-weight: 500;
    color: var(--text-primary);
    display: block;
    margin-bottom: 0.25rem;
    font-size: 0.85rem;
  }

  .label-description {
    font-size: 0.8rem;
    color: var(--text-secondary);
    font-style: italic;
  }

  .modern-select {
    width: 100%;
    padding: 0.5rem;
    border: 1px solid var(--border-color);
    border-radius: 4px;
    background: var(--bg-secondary);
    color: var(--text-primary);
    font-size: 0.9rem;
  }

  .modern-input {
    width: 100%;
    padding: 0.5rem;
    border: 1px solid var(--border-color);
    border-radius: 4px;
    background: var(--bg-secondary);
    color: var(--text-primary);
    font-size: 0.9rem;
    box-sizing: border-box;
  }

  .modern-select.compact {
    padding: 0.4rem;
    font-size: 0.85rem;
  }

  .modern-select:disabled {
    opacity: 0.6;
    cursor: not-allowed;
  }

  .setting-info {
    margin-top: 1rem;
    padding: 0.75rem;
    background: rgba(33, 150, 243, 0.1);
    border-left: 3px solid #2196f3;
    border-radius: 4px;
  }

  .setting-info.error {
    background: rgba(239, 68, 68, 0.1);
    border-left-color: #ef4444;
  }

  .setting-info.compact {
    margin-top: 0.5rem;
    padding: 0.5rem;
  }

  .setting-info.compact .info-text {
    font-size: 0.8rem;
    margin: 0;
  }

  .info-text {
    margin: 0;
    font-size: 0.8rem;
    color: var(--text-secondary);
    line-height: 1.4;
  }

  .action-row {
    display: flex;
    justify-content: flex-end;
    margin-top: 0.5rem;
  }
</style>
