<script>
  import { clientState, setAppVersions } from '../../stores/clientStore.js';
  import { showDownloads } from '../../stores/modStore.js';
  import { toast } from 'svelte-sonner';
  import { onMount, tick } from 'svelte';
  import DownloadProgress from '../mods/components/DownloadProgress.svelte';
  import { initDownloadManager } from '../../utils/mods/modDownloadManager.js';
  import { relateAppVersions } from '../../utils/version/appVersionRelation.js';
  import OfflineProfile from './OfflineProfile.svelte';
  export let authStatus;
  export let packState = null;
  $: legacyContentAllowed = packState?.status === 'unmanaged';
  $: managedReady = packState?.status === 'ready' && packState?.verified === true;
  export let authenticateWithMicrosoft;
  export let selectOfflineProfile = () => {};
  export let checkAuthentication;
  export let username;
  export let authData;
  export let serverInfo;
  export let requiredMods = [];
  export let clientSyncStatus;
  export let clientSyncInfo;
  export let downloadStatus;
  export let modSyncStatus;
  export let filteredAcknowledgments = [];
  export let downloadClient;
  export let onDownloadModsClick;
  export let onAcknowledgeAllDependencies;
  // Asset sync props
  export let assetsWork;
  export let isDownloadingAssets;
  export let downloadMissingShaders;
  export let downloadMissingResourcePacks;
  export let removeRemovableShaders;
  export let removeRemovableResourcePacks;
  export let updateOutdatedShaders;
  export let updateOutdatedResourcePacks;
  // Memory/RAM settings - handled internally with localStorage persistence
  let maxMemory = 2; // Default 2GB
  let memoryLoaded = false; // Flag to prevent saving before loading
  export let isLaunching;
  export let launchStatus;
  export let launchMinecraft;
  export let stopMinecraft;
  export let launchProgress;
  export let downloadProgress;
  export let downloadSpeed;
  export let currentDownloadFile;
  export let fileProgress;
  export let clientDownloadProgress;
  export let handleRefreshFromDashboard;  export let lastCheck;
  export let isChecking;
  
  // State for specific version downloads
  let specificVersionDownload = {
    isDownloading: false,
    isInstalling: false,
    isComplete: false,
    progress: 0,
    downloadedBytes: 0,
    totalBytes: 0,
    downloadedMB: 0,
    totalMB: 0,
    version: null,
    filePath: null,
    error: null
  };
  let stagedVersionHydrationPending =
    typeof window !== 'undefined' && !!window.electron?.invoke;
  
  // Whether the main process lets this PC switch to the host's older version.
  // It refuses, with a reason, when this PC has modpack data.
  let hostVersionSwitch = { allowed: false, warning: null, reason: null };
  let hostVersionSwitchRequest = 0;

  // Debug terminal toggle setting
  let showDebugTerminal = false;
  
  // Load debug terminal setting from localStorage
  if (typeof window !== 'undefined') {
    const saved = localStorage.getItem('minecraft-debug-terminal');
    showDebugTerminal = saved === 'true';
  }
  
  // Reactive statement to save debug terminal setting when changed
  $: if (typeof window !== 'undefined') {
    localStorage.setItem('minecraft-debug-terminal', showDebugTerminal.toString());
  }

  $: canLaunchMinecraft =
    (legacyContentAllowed ? clientSyncStatus === 'ready' && downloadStatus === 'ready' : managedReady) &&
    !stagedVersionHydrationPending &&
    $clientState.appVersionCompatible;

  // Play still needs exactly equal versions; the relation only decides what the
  // friend is told and offered while they differ.
  $: appVersionRelation = relateAppVersions($clientState.clientAppVersion, $clientState.serverAppVersion);
  $: appVersionBlocked = !$clientState.appVersionCompatible && $clientState.appVersionMismatch;
  $: hostVersionSwitchTarget = appVersionBlocked && appVersionRelation === 'client-newer'
    ? $clientState.serverAppVersion
    : null;
  $: requestHostVersionSwitch(hostVersionSwitchTarget);

  $: isCheckingMods =
    downloadStatus === 'checking' || downloadStatus === 'checking-updates';

  $: isDownloadingMods = downloadStatus === 'downloading';

  $: showServerOfflineNotice =
    canLaunchMinecraft && $clientState.minecraftServerStatus !== 'running';
  
  // Memory persistence - save when maxMemory changes (but only after initial load)
  $: if (typeof window !== 'undefined' && window.localStorage && maxMemory && memoryLoaded) {
    localStorage.setItem('minecraft-client-max-memory', maxMemory.toString());
  }

  const PLAY_TAB_PREVIEW_LIMIT = 6;

  function getPreviewItems(items, limit = PLAY_TAB_PREVIEW_LIMIT) {
    return Array.isArray(items) ? items.slice(0, limit) : [];
  }

  function getHiddenItemCount(items, limit = PLAY_TAB_PREVIEW_LIMIT) {
    return Math.max(0, (Array.isArray(items) ? items.length : 0) - limit);
  }

  // Format file sizes for display
  function formatFileSize(bytes) {
    if (bytes === 0) return '0 B';
    if (!bytes || bytes < 0 || Number.isNaN(bytes)) return 'Unknown size';
    
    const units = ['B', 'KB', 'MB', 'GB'];
    const i = Math.min(units.length - 1, Math.floor(Math.log(bytes) / Math.log(1024)));
    const size = (bytes / Math.pow(1024, i)).toFixed(1);
    
    return `${size} ${units[i]}`;
  }
  
  // Modified launch function that passes debug terminal setting and memory allocation
  function launchMinecraftWithDebug() {
    launchMinecraft(showDebugTerminal, maxMemory);
  }

  // Asks the main process, without a GitHub lookup, whether this PC may switch
  // to the host's older version. Only its answer can offer the switch.
  async function requestHostVersionSwitch(hostVersion) {
    const request = ++hostVersionSwitchRequest;
    hostVersionSwitch = { allowed: false, warning: null, reason: null };
    if (!hostVersion || typeof window === 'undefined' || !window.electron?.invoke) {
      return;
    }

    try {
      const result = await window.electron.invoke('check-for-specific-version', hostVersion, { lookupRelease: false });
      if (request !== hostVersionSwitchRequest) {
        return;
      }
      if (result?.success && result.needsUpdate && result.isDowngrade) {
        hostVersionSwitch = { allowed: true, warning: result.warning || null, reason: null };
      } else if (result?.code === 'DOWNGRADE_REFUSED') {
        hostVersionSwitch = { allowed: false, warning: null, reason: result.error || null };
      }
    } catch {
      // Without an answer the switch is not offered; Refresh still works.
    }
  }

  // Re-reads the host's version. A changed host version is asked about by the
  // reactive request above; an unchanged one is asked again, since this PC's
  // modpack data may have changed.
  async function refreshHostVersion() {
    const previousTarget = hostVersionSwitchTarget;
    await handleRefreshFromDashboard?.();
    await tick();
    if (hostVersionSwitchTarget === previousTarget) {
      requestHostVersionSwitch(hostVersionSwitchTarget);
    }
  }

  // Download specific server version
  async function downloadServerVersion(serverVersion) {
    try {
      // Reset download state
      specificVersionDownload = {
        isDownloading: false,
        isInstalling: false,
        isComplete: false,
        progress: 0,
        downloadedBytes: 0,
        totalBytes: 0,
        downloadedMB: 0,
        totalMB: 0,
        version: serverVersion,
        filePath: null,
        error: null
      };
      
      // Check if this specific version is available
      const result = await window.electron.invoke('check-for-specific-version', serverVersion);
      
      if (result.success && result.needsUpdate) {
        // Pre-load expected download size from release metadata so the UI can show totals immediately
        const releaseAssets = result.releaseInfo?.assets || [];
        const windowsAsset = releaseAssets.find((asset) => {
          const name = (asset.name || '').toLowerCase();
          return name.includes('.exe') && (name.includes('setup') || name.includes('installer'));
        });
        if (windowsAsset?.size) {
          specificVersionDownload.totalBytes = windowsAsset.size;
          specificVersionDownload.totalMB = windowsAsset.size / 1024 / 1024;
          specificVersionDownload.downloadedBytes = 0;
        }

        // Start download tracking
        specificVersionDownload.isDownloading = true;
        specificVersionDownload = { ...specificVersionDownload };
        
        // Show initial progress notification
        if (typeof window !== 'undefined' && typeof toast !== 'undefined') {
          toast.info('Downloading Server Version', {
            description: `Downloading version ${serverVersion} to match server requirements`,
            duration: 8000
          });
        }
        
        // Trigger download; installation only starts after the user confirms it.
        const downloadResult = await window.electron.invoke('download-specific-version', serverVersion);
        
        if (!downloadResult.success) {
          specificVersionDownload.isDownloading = false;
          specificVersionDownload.error = downloadResult.error || 'Download failed';
          specificVersionDownload = { ...specificVersionDownload };
          throw new Error(downloadResult.error || 'Download failed');
        } else if (downloadResult.installStarted) {
          specificVersionDownload.isDownloading = false;
          specificVersionDownload.isInstalling = true;
          specificVersionDownload.isComplete = false;
          specificVersionDownload.filePath = downloadResult.filePath;
          specificVersionDownload.progress = 100;
          specificVersionDownload = { ...specificVersionDownload };

          if (typeof window !== 'undefined' && typeof toast !== 'undefined') {
            toast.info('Installing Update', {
              description: 'The installer will show progress and reopen the app when it finishes.',
              duration: 8000
            });
          }
        } else if (downloadResult.needsManualInstall) {
          // Show success message for manual download
          specificVersionDownload.isDownloading = false;
          specificVersionDownload = { ...specificVersionDownload };
          
          if (typeof window !== 'undefined' && typeof toast !== 'undefined') {
            toast.success('Download Started', {
              description: downloadResult.message || `Version ${serverVersion} download started in your browser. Please install manually.`,
              duration: 10000
            });
          }
        }
      } else if (result.success && !result.needsUpdate) {
        // Version already matches or development mode
        if (typeof window !== 'undefined' && typeof toast !== 'undefined') {
          const message = result.developmentMode ? 
            'Development mode - version checking disabled' :
            `You already have version ${serverVersion}`;
          
          toast.success('Version Already Current', {
            description: message,
            duration: 5000
          });
        }
      } else {
        throw new Error(result.error || 'Unable to download server version');
      }
    } catch (error) {
      specificVersionDownload.isDownloading = false;
      specificVersionDownload.error = error.message;
      specificVersionDownload = { ...specificVersionDownload };
      
      if (typeof window !== 'undefined' && typeof toast !== 'undefined') {
        const errorMessage = error.message.includes('not found in GitHub releases') ?
          `Version ${serverVersion} is not available. Please check with the server administrator.` :
          `Unable to download server version ${serverVersion}: ${error.message}`;
          
        toast.error('Download Failed', {
          description: errorMessage,
          duration: 8000
        });
      }
    }
  }

  // Install specific version
  async function installSpecificVersion() {
    try {
      if (!specificVersionDownload.filePath) {
        throw new Error('No installation file available');
      }
      
      // Double-check if file still exists before attempting install
      const fileCheck = await window.electron.invoke('check-file-exists', specificVersionDownload.filePath);
      if (!fileCheck.exists) {
        // Try to re-download if file is missing
        toast.error('Installation File Missing', {
          description: 'The installation file appears to have been removed. Please try downloading again.',
          duration: 8000
        });
        
        // Reset download state to allow re-download
        specificVersionDownload.isComplete = false;
        specificVersionDownload.filePath = null;
        specificVersionDownload = { ...specificVersionDownload };
        return;
      }
      
      const result = await window.electron.invoke('install-specific-version', specificVersionDownload.filePath);
      
      if (result.success) {
        toast.info('Installing Update', {
          description: 'The installer will show progress and reopen the app when it finishes.',
          duration: 10000
        });
      } else {
        throw new Error(result.error || 'Installation failed');
      }
    } catch (error) {
      toast.error('Installation Failed', {
        description: error.message,
        duration: 8000
      });
    }
  }

  async function hydrateStagedSpecificVersionDownload() {
    try {
      if (typeof window === 'undefined' || !window.electron?.invoke) {
        return;
      }

      const staged = await window.electron.invoke('get-staged-specific-version-update');
      if (!staged?.success || !staged.staged || !staged.filePath) {
        return;
      }

      const size = staged.size || 0;
      specificVersionDownload = {
        isDownloading: false,
        isInstalling: false,
        isComplete: true,
        progress: 100,
        downloadedBytes: size,
        totalBytes: size,
        downloadedMB: size ? size / 1024 / 1024 : 0,
        totalMB: size ? size / 1024 / 1024 : 0,
        version: staged.serverVersion || staged.version,
        filePath: staged.filePath,
        error: null
      };

      if (staged.clientVersion && staged.serverVersion) {
        setAppVersions(staged.clientVersion, staged.serverVersion);
      }

      if (typeof toast !== 'undefined') {
        toast.success('Update Ready to Install', {
          description: `Version ${staged.serverVersion || staged.version} is staged for install testing.`,
          duration: 8000
        });
      }
    } catch {
      // Staging is only a development test helper. Ignore missing channels in normal app usage.
    } finally {
      stagedVersionHydrationPending = false;
    }
  }

  // Set up event listeners for specific version download events
  onMount(() => {
    // Load maxMemory from localStorage
    if (typeof window !== 'undefined' && window.localStorage) {
      const savedMaxMemory = localStorage.getItem('minecraft-client-max-memory');
      if (savedMaxMemory) {
        const parsed = parseFloat(savedMaxMemory);
        if (!isNaN(parsed) && parsed > 0 && parsed <= 64) {
          maxMemory = parsed;
        }
      }
    }
    
    // Enable saving after loading is complete
    memoryLoaded = true;
    
    let progressHandler;
    let completeHandler;
    let errorHandler;
    if (typeof window !== 'undefined' && window.electron) {
      hydrateStagedSpecificVersionDownload();

      progressHandler = (progress) => {
        specificVersionDownload.progress = progress.progress || 0;
        specificVersionDownload.downloadedBytes = progress.downloadedSize || specificVersionDownload.downloadedBytes || 0;
        specificVersionDownload.totalBytes = progress.totalSize || specificVersionDownload.totalBytes || 0;
        specificVersionDownload.downloadedMB = parseFloat(progress.downloadedMB || (specificVersionDownload.downloadedBytes / 1024 / 1024) || 0);
        const parsedTotalMB = parseFloat(progress.totalMB);
        if (!Number.isNaN(parsedTotalMB) && parsedTotalMB > 0) {
          specificVersionDownload.totalMB = parsedTotalMB;
        } else if (specificVersionDownload.totalBytes > 0) {
          specificVersionDownload.totalMB = specificVersionDownload.totalBytes / 1024 / 1024;
        } else {
          specificVersionDownload.totalMB = 0;
        }
        specificVersionDownload = { ...specificVersionDownload };
      };
      window.electron.on('specific-version-download-progress', progressHandler);
      
      completeHandler = (info) => {
        specificVersionDownload.isDownloading = false;
        specificVersionDownload.isInstalling = info.installStarted === true;
        specificVersionDownload.isComplete = info.installStarted !== true;
        specificVersionDownload.filePath = info.filePath;
        specificVersionDownload.downloadedBytes = specificVersionDownload.totalBytes || specificVersionDownload.downloadedBytes;
        specificVersionDownload.downloadedMB = specificVersionDownload.totalMB || specificVersionDownload.downloadedMB;
        specificVersionDownload.progress = 100;
        specificVersionDownload = { ...specificVersionDownload };
        
        if (info.installStarted) {
          toast.info('Installing Update', {
            description: 'The installer will show progress and reopen the app when it finishes.',
            duration: 8000
          });
        } else {
          toast.success('Download Complete!', {
            description: `Version ${info.version} is ready to install.`,
            duration: 10000
          });
        }
      };
      window.electron.on('specific-version-download-complete', completeHandler);
      
      errorHandler = (error) => {
        specificVersionDownload.isDownloading = false;
        specificVersionDownload.error = error.error || 'Download failed';
        specificVersionDownload = { ...specificVersionDownload };
        
        toast.error('Download Failed', {
          description: error.error || 'An error occurred during download',
          duration: 8000
        });
      };
      window.electron.on('specific-version-download-error', errorHandler);
    }
    downloadManagerCleanup = initDownloadManager();
    return () => {
      if (typeof window !== 'undefined' && window.electron && typeof window.electron.removeListener === 'function') {
        if (progressHandler) window.electron.removeListener('specific-version-download-progress', progressHandler);
        if (completeHandler) window.electron.removeListener('specific-version-download-complete', completeHandler);
        if (errorHandler) window.electron.removeListener('specific-version-download-error', errorHandler);
      } else if (typeof window !== 'undefined' && window.electron && typeof window.electron.removeAllListeners === 'function') {
        // Fallback cleanup for environments exposing only removeAllListeners
        window.electron.removeAllListeners('specific-version-download-progress');
        window.electron.removeAllListeners('specific-version-download-complete');
        window.electron.removeAllListeners('specific-version-download-error');
      }
      if (downloadManagerCleanup) downloadManagerCleanup();
    };
  });

  let downloadManagerCleanup = null;
</script>

      <div class="client-main">
        <!-- Compact Status Header -->
        <div class="status-header-container">
          <div class="connection-card">
            <div class="compact-status-item">
              <div class="status-dot {$clientState.connectionStatus}"></div>
              <div class="status-info">
                <span class="status-label">Management</span>
              </div>
              <span class="connection-text {$clientState.connectionStatus}">
                {$clientState.connectionStatus === 'connected' ? 'Connected' : 'Disconnected'}
              </span>
            </div>
          </div>

          <div class="server-card">
            <div class="compact-status-item">
              <div class="status-dot {$clientState.minecraftServerStatus}"></div>
              <div class="status-info">
                <span class="status-label">Minecraft Server</span>
              </div>
              <span class="server-status {$clientState.minecraftServerStatus}">
                {$clientState.minecraftServerStatus === 'running' ? 'Running' : 'Stopped'}
              </span>
            </div>
          </div>
        </div>

        <div class="client-status">
          {#if $clientState.connectionStatus !== 'connected'}
            <div class="connection-status-display">
              <h2>Connecting to Server</h2>
              <p>Attempting to connect to the management server...</p>
            </div>
          {:else if authStatus === 'needs-auth'}
            <div class="auth-section">
              <h2>Choose a Player Profile</h2>
              <p>Sign in with Microsoft or choose an offline profile.</p>
              <div class="auth-actions">
                <button class="auth-button" on:click={authenticateWithMicrosoft}>
                  🔑 Login with Microsoft
                </button>
                <button class="auth-button secondary" on:click={() => $clientState.activeTab = 'settings'}>
                  ♻️ Use Existing Login
                </button>
              </div>
              <OfflineProfile {selectOfflineProfile} disabled={isLaunching || launchStatus === 'running' || launchStatus === 'launching'} />
            </div>
          {:else if authStatus === 'authenticating'}
            <div class="auth-section">
              <h2>Authenticating...</h2>
              <p>Please complete the authentication process in your browser.</p>
              <p style="font-size: 0.9rem; color: #9ca3af; margin-top: 1rem;">
                If the browser closed but this message remains, the authentication may have succeeded.
              </p>
              <div style="display: flex; gap: 1rem; justify-content: center; margin-top: 1rem;">
                <button class="auth-button" on:click={checkAuthentication}>
                  🔄 Check Authentication
                </button>
                <button class="auth-button" on:click={() => { authStatus = 'needs-auth'; }}>
                  ❌ Reset
                </button>
              </div>
            </div>
          {:else if authStatus === 'checking' || authStatus === 'unknown'}
            <div class="auth-section">
              <h2>Checking Saved Login...</h2>
              <p>Looking for your saved Microsoft session before we start syncing mods and client files.</p>
            </div>
          {:else if authStatus === 'authenticated' || authStatus === 'offline' || (username && authData) || (username && username.length > 0)}
            <!-- Compact Game Information and Controls -->
            <div class="game-info-compact">
              <!-- Dynamic Status Header with User Info -->
              <div class="ready-header">
                <h2 class="status-header {
                  appVersionBlocked ? 'needs-update' :
                  stagedVersionHydrationPending ? 'waiting' :
                  !legacyContentAllowed ? (managedReady ? 'ready' : 'waiting') :
                  clientSyncStatus !== 'ready' ? 'needs-client' :
                  isCheckingMods || isDownloadingMods ? 'waiting' :
                  downloadStatus !== 'ready' ? 'needs-mods' : 'ready'
                }">
                  {#if appVersionBlocked}
                    {#if appVersionRelation === 'client-newer'}
                      🔄 Host Update Required
                    {:else if appVersionRelation === 'client-older'}
                      🔄 App Update Required
                    {:else}
                      ⚠️ App Version Mismatch
                    {/if}
                  {:else if stagedVersionHydrationPending}
                    ⏳ Checking App Update...
                  {:else if !legacyContentAllowed}
                    {managedReady ? 'Ready to Play' : 'Matching Pack Review Required'}
                  {:else if clientSyncStatus !== 'ready'}
                    📥 Client Download Required
                  {:else if isCheckingMods}
                    ⏳ Checking Mods...
                  {:else if isDownloadingMods}
                    📥 Downloading Mods...
                  {:else if downloadStatus !== 'ready'}
                    🔄 Mods Need Update
                  {:else}
                    🚀 Ready to Play
                  {/if}
                </h2>
                <div class="player-info-inline">
                  <span class="player-label">{authStatus === 'offline' ? 'Offline (unauthenticated):' : 'Logged in as:'}</span>
                  <span class="player-name">{username}</span>
                </div>
              </div>
              
              <!-- Compact Server Info Card -->
              {#if serverInfo}
                <div class="server-info-compact">
                  <div class="server-detail-card">
                    <span class="detail-label">Server</span>
                    <span class="detail-value">{serverInfo.serverInfo?.name || 'A Minecraft Server'}</span>
                  </div>
                  <div class="divider"></div>
                  <div class="server-detail-card">
                    <span class="detail-label">Version</span>
                    <span class="detail-value">
                      {#if serverInfo.loaderType && serverInfo.loaderType !== 'vanilla'}
                        {serverInfo.loaderType}/{serverInfo.minecraftVersion || 'Unknown'}
                        {#if serverInfo.loaderVersion}
                          <span class="loader-version">({serverInfo.loaderVersion})</span>
                        {/if}
                      {:else}
                        {serverInfo.minecraftVersion || 'Unknown'}
                      {/if}
                    </span>
                  </div>
                  <div class="divider"></div>
                  <div class="server-detail-card">
                    <span class="detail-label">Required Mods</span>
                    <span class="detail-value">{requiredMods.length}</span>
                  </div>
                </div>
              {/if}
              
              {#if legacyContentAllowed}
              <!-- Compact Status Indicators -->
              <div class="status-row">
                <!-- Client Status -->
                {#if clientSyncStatus === 'checking'}
                  <div class="status-indicator checking">
                    ⏳ <span>Checking Client Files...</span>
                  </div>
                {:else if clientSyncStatus === 'needed'}
                  <div class="status-indicator needed">
                    ❌ <span>Client Files Need Download</span>
                  </div>
                {:else if clientSyncStatus === 'downloading'}
                  <div class="status-indicator downloading">
                    📥 <span>Downloading Client…</span>
                  </div>
                {:else if clientSyncStatus === 'ready'}
                  <div class="status-indicator ready">
                    ✅ <span>Client Files Ready</span>
                  </div>
                {/if}

                <!-- Mod Status -->
                {#if isCheckingMods}
                  <div class="status-indicator checking">
                    ⏳ <span>Checking Mods...</span>
                  </div>
                {:else if downloadStatus === 'needed'}
                  <div class="status-indicator needed">
                    ❌ <span>Mods Need Update</span>
                  </div>
                {:else if downloadStatus === 'downloading'}
                  <div class="status-indicator downloading">
                    📥 <span>Downloading Mods…</span>
                  </div>
                {:else if downloadStatus === 'ready'}
                  <div class="status-indicator ready">
                    ✅ <span>All Required Mods Ready</span>
                    {#if modSyncStatus && ((modSyncStatus.missingOptionalMods && modSyncStatus.missingOptionalMods.length > 0) || (modSyncStatus.outdatedOptionalMods && modSyncStatus.outdatedOptionalMods.length > 0))}
                      {@const totalOptionalWork = (modSyncStatus.missingOptionalMods?.length || 0) + (modSyncStatus.outdatedOptionalMods?.length || 0)}
                      <button 
                        class="optional-indicator" 
                        on:click={() => $clientState.activeTab = 'mods'}
                        title="{totalOptionalWork} optional mod{totalOptionalWork > 1 ? 's' : ''} {modSyncStatus.missingOptionalMods?.length > 0 ? 'available' : 'need updates'}"
                      >
                        ℹ️ {totalOptionalWork}
                      </button>
                    {/if}
                  </div>
                {:else if downloadStatus === 'error'}
                  <div class="status-indicator error">
                    ❌ <span>Mod Check Failed</span>
                  </div>
                {/if}
              </div>

              <!-- Detailed Status Sections (when needed) -->
              {#if clientSyncStatus === 'needed'}
                <div class="detail-section">
                  <h3>Client Files Need Download</h3>
                  {#if clientSyncInfo}
                    <p>{clientSyncInfo.reason}</p>
                    {#if clientSyncInfo.needsJava}
                      <p><strong>Java {clientSyncInfo.requiredJavaVersion} will be automatically downloaded and installed.</strong></p>
                    {/if}
                  {/if}
                  <p>Minecraft {serverInfo?.minecraftVersion || 'Unknown'} client files are required.</p>
                  <div class="action-button-container">
                    <button class="action-button" on:click={downloadClient}>
                      📥 Download Minecraft Client {clientSyncInfo?.needsJava ? '& Java' : ''}
                    </button>
                  </div>
                </div>
              {:else if clientSyncStatus === 'downloading'}
                <div class="detail-section">
                  <h3>Downloading Minecraft Client</h3>
                  <div class="progress-container">
                    <progress aria-label="Client download in progress; total unknown"></progress>
                    <p>{clientDownloadProgress.type}: {clientDownloadProgress.task}</p>
                    {#if clientDownloadProgress.total > 0}
                      <div class="progress-bar">
                        <div class="progress-fill" style="width: {Math.round((clientDownloadProgress.current / clientDownloadProgress.total) * 100)}%"></div>
                      </div>
                      {#if clientDownloadProgress.type === 'Downloading' && clientDownloadProgress.totalMB}
                        <p class="progress-text">{clientDownloadProgress.current || 0} MB / {clientDownloadProgress.total} MB</p>
                      {/if}
                    {/if}
                  </div>
                </div>
              {/if}

              {#if downloadStatus === 'needed'}
                <div class="detail-section">
                  <!-- Show mod sync details when needed -->
                  {#if modSyncStatus}
                    {@const validClientUpdates = modSyncStatus.clientModUpdates?.filter(update => update && update.fileName && update.name) || []}
                    {@const downloadWork = (modSyncStatus.missingMods?.length || 0) + (modSyncStatus.outdatedMods?.length || 0) + (modSyncStatus.outdatedOptionalMods?.length || 0) + validClientUpdates.length}
                    {@const actualRemovals = [...(modSyncStatus.requiredRemovals || []), ...(modSyncStatus.optionalRemovals || [])]}
                    {@const totalChangesNeeded = downloadWork + actualRemovals.length}
                    {@const acknowledgments = filteredAcknowledgments || []}
                    {@const requiredUpdatePreview = getPreviewItems(modSyncStatus.outdatedMods)}
                    {@const optionalUpdatePreview = getPreviewItems(modSyncStatus.outdatedOptionalMods)}
                    {@const clientUpdatePreview = getPreviewItems(validClientUpdates)}
                    {@const missingModsPreview = getPreviewItems(modSyncStatus.missingMods)}
                    {@const removalPreview = getPreviewItems(actualRemovals)}
                    {@const acknowledgmentPreview = getPreviewItems(acknowledgments)}
                    
                    <h3>Mods Need Update ({totalChangesNeeded})</h3>
                    <p class="play-tab-performance-note">
                      Play shows a lightweight preview so this tab stays responsive. Open the Mods tab for the full list.
                    </p>
                    
                    <!-- Compact mod lists -->
                    {#if modSyncStatus.outdatedMods && modSyncStatus.outdatedMods.length > 0}
                      <div class="compact-mod-section">
                        <h4>📦 Required Updates:</h4>
                        <div class="compact-mod-list">
                          {#each requiredUpdatePreview as update, index (`req-update-${update.fileName || update.name || 'unknown'}-${index}`)}
                            <div class="compact-mod-item">
                              <span class="mod-name">{update.name || update.fileName || 'Unknown Mod'}</span>
                              <span class="version-badge">{update.currentVersion} → {update.newVersion}</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(modSyncStatus.outdatedMods) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(modSyncStatus.outdatedMods)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if modSyncStatus.outdatedOptionalMods && modSyncStatus.outdatedOptionalMods.length > 0}
                      <div class="compact-mod-section">
                        <h4>🔄 Optional Updates:</h4>
                        <div class="compact-mod-list">
                          {#each optionalUpdatePreview as update, index (`opt-update-${update.fileName || update.name || 'unknown'}-${index}`)}
                            <div class="compact-mod-item optional">
                              <span class="mod-name">{update.name || update.fileName || 'Unknown Mod'}</span>
                              <span class="version-badge">{update.currentVersion} → {update.newVersion}</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(modSyncStatus.outdatedOptionalMods) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(modSyncStatus.outdatedOptionalMods)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if validClientUpdates.length > 0}
                      <div class="compact-mod-section">
                        <h4>📱 Client Mod Updates:</h4>
                        <div class="compact-mod-list">
                          {#each clientUpdatePreview as update, index (`client-update-${update.fileName || update.name || 'unknown'}-${index}`)}
                            <div class="compact-mod-item client-mod">
                              <span class="mod-name">{update.name || update.fileName || 'Unknown Mod'}</span>
                              <span class="version-badge">{update.currentVersion} → {update.newVersion}</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(validClientUpdates) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(validClientUpdates)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if modSyncStatus.missingMods && modSyncStatus.missingMods.length > 0}
                      <div class="compact-mod-section">
                        <h4>📥 New Required:</h4>
                        <div class="compact-mod-list">
                          {#each missingModsPreview as modName, index (`missing-mod-${modName}-${index}`)}
                            <div class="compact-mod-item new-download">
                              <span class="mod-name">{modName}</span>
                              <span class="new-badge">NEW</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(modSyncStatus.missingMods) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(modSyncStatus.missingMods)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if actualRemovals.length > 0}
                      <div class="compact-mod-section">
                        <h4>❌ Recommended Remove:</h4>
                        <div class="compact-mod-list">
                          {#each removalPreview as removal, index (`removal-${removal.fileName || removal.name || 'unknown'}-${index}`)}
                            <div class="compact-mod-item removal">
                              <div class="mod-detail-copy">
                                <span class="mod-name">{removal.fileName}</span>
                                <span class="mod-detail-subtext">Safe to remove from this client.</span>
                              </div>
                              <span class="removal-badge">{removal.reason || 'no longer required'}</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(actualRemovals) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(actualRemovals)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}
                    
                    {#if acknowledgments.length > 0}
                      <div class="compact-mod-section">
                        <h4>🔗 Recommended Keep:</h4>
                        <div class="compact-mod-list">
                          {#each acknowledgmentPreview as ack, index (`ack-${ack.fileName || ack.name || 'unknown'}-${index}`)}
                            <div class="compact-mod-item acknowledgment">
                              <div class="mod-detail-copy">
                                <span class="mod-name">{ack.fileName}</span>
                                <span class="mod-detail-subtext">
                                  {#if ack.dependentDisplayNames?.length > 0}
                                    Needed by {ack.dependentDisplayNames.join(', ')}
                                  {:else}
                                    Keep this mod because another client-only mod still needs it.
                                  {/if}
                                </span>
                              </div>
                              <span class="dependency-badge">{ack.reason || 'required as dependency'}</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(acknowledgments) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(acknowledgments)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}
                    
                    <!-- Action buttons -->
                    <div class="mod-actions-compact">
                    {#if downloadWork > 0 && actualRemovals.length > 0}
                        <button class="mod-action-btn primary" on:click={() => onDownloadModsClick({ applyRemovals: true })}>
                          📥 Download & Apply ({totalChangesNeeded})
                        </button>
                    {:else if downloadWork > 0}
                        <button class="mod-action-btn primary" on:click={() => onDownloadModsClick({ applyRemovals: false })}>
                          📥 Download & Update ({downloadWork})
                        </button>
                    {:else if actualRemovals.length > 0}
                        <button class="mod-action-btn primary" on:click={() => onDownloadModsClick({ applyRemovals: true })}>
                          🔄 Apply Changes ({actualRemovals.length})
                        </button>
                    {/if}
                    
                    {#if acknowledgments.length > 0}
                        <button class="mod-action-btn acknowledge" on:click={onAcknowledgeAllDependencies}>
                          ✓ Keep These Mods ({acknowledgments.length})
                        </button>
                    {/if}
                      <button class="mod-action-btn secondary" on:click={() => $clientState.activeTab = 'mods'}>
                        🧩 Open Mods Tab
                      </button>
                    </div>
                  {:else}
                    <h3>Mods Need Update</h3>
                    <div class="mod-actions-compact">
                      <button class="mod-action-btn primary" on:click={onDownloadModsClick}>
                      🔄 Synchronize Mods
                    </button>
                    </div>
                  {/if}
                </div>
              {:else if downloadStatus === 'downloading'}
                <div class="detail-section">
                  <h3>Downloading Mods</h3>
                  <div class="progress-container">
                    <progress aria-label="Mod download in progress; total unknown"></progress>
                    <p class="progress-text">Downloading required mods; waiting for the result.</p>
                    {#if currentDownloadFile}
                      <div class="current-file-section">
                        <p class="current-file">Downloading: {currentDownloadFile}</p>
                        {#if fileProgress > 0}
                          <div class="file-progress-bar">
                            <div class="file-progress-fill" style="width: {fileProgress}%"></div>
                          </div>
                          <p class="file-progress-text">File Progress: {fileProgress}%</p>
                        {/if}
                        {#if downloadSpeed && downloadSpeed !== '0 MB/s'}
                          <p class="download-speed">{downloadSpeed}</p>
                        {/if}
                      </div>
                    {/if}
                  </div>
                </div>
              {/if}

              <!-- Asset synchronization details (Shaders & Resource Packs) -->
              {#if assetsWork}
                {@const missingShaders = assetsWork.shaders?.missingItems?.length || 0}
                {@const missingRps = assetsWork.resourcepacks?.missingItems?.length || 0}
                {@const updateShaders = assetsWork.shaders?.updates?.length || 0}
                {@const updateRps = assetsWork.resourcepacks?.updates?.length || 0}
                {@const removableShaders = assetsWork.shaders?.removable?.length || 0}
                {@const removableRps = assetsWork.resourcepacks?.removable?.length || 0}
                {@const missingShaderPreview = getPreviewItems(assetsWork.shaders?.missingItems)}
                {@const missingRpPreview = getPreviewItems(assetsWork.resourcepacks?.missingItems)}
                {@const updateShaderPreview = getPreviewItems(assetsWork.shaders?.updates)}
                {@const updateRpPreview = getPreviewItems(assetsWork.resourcepacks?.updates)}
                {@const removableShaderPreview = getPreviewItems(assetsWork.shaders?.removable)}
                {@const removableRpPreview = getPreviewItems(assetsWork.resourcepacks?.removable)}
                {#if (missingShaders + missingRps + updateShaders + updateRps + removableShaders + removableRps) > 0}
                  <div class="detail-section">
                    <h3>Assets Need Update ({missingShaders + missingRps + updateShaders + updateRps + removableShaders + removableRps})</h3>
                    <p class="play-tab-performance-note">
                      Large asset lists are trimmed here too. Open the Mods tab if you need the full breakdown.
                    </p>

                    {#if missingShaders > 0}
                      <div class="compact-mod-section">
                        <h4>✨ Missing Shaders:</h4>
                        <div class="compact-mod-list">
                          {#each missingShaderPreview as it, index (`missing-shader-${it.fileName || 'unknown'}-${index}`)}
                            <div class="compact-mod-item new-download">
                              <span class="mod-name">{it.fileName}</span>
                              <span class="new-badge">NEW</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(assetsWork.shaders?.missingItems) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(assetsWork.shaders?.missingItems)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if missingRps > 0}
                      <div class="compact-mod-section">
                        <h4>🎨 Missing Resource Packs:</h4>
                        <div class="compact-mod-list">
                          {#each missingRpPreview as it, index (`missing-resourcepack-${it.fileName || 'unknown'}-${index}`)}
                            <div class="compact-mod-item new-download">
                              <span class="mod-name">{it.fileName}</span>
                              <span class="new-badge">NEW</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(assetsWork.resourcepacks?.missingItems) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(assetsWork.resourcepacks?.missingItems)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if updateShaders > 0}
                      <div class="compact-mod-section">
                        <h4>✨ Shader Updates:</h4>
                        <div class="compact-mod-list">
                          {#each updateShaderPreview as it, index (`shader-update-${it.fileName || 'unknown'}-${index}`)}
                            <div class="compact-mod-item">
                              <span class="mod-name">{it.fileName}</span>
                <span class="version-badge">{it.versionNumber ? `→ ${it.versionNumber}` : 'Update'}</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(assetsWork.shaders?.updates) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(assetsWork.shaders?.updates)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if updateRps > 0}
                      <div class="compact-mod-section">
                        <h4>🎨 Resource Pack Updates:</h4>
                        <div class="compact-mod-list">
                          {#each updateRpPreview as it, index (`resourcepack-update-${it.fileName || 'unknown'}-${index}`)}
                            <div class="compact-mod-item">
                              <span class="mod-name">{it.fileName}</span>
                <span class="version-badge">{it.versionNumber ? `→ ${it.versionNumber}` : 'Update'}</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(assetsWork.resourcepacks?.updates) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(assetsWork.resourcepacks?.updates)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if removableShaders > 0}
                      <div class="compact-mod-section">
                        <h4>❌ Shaders To Remove:</h4>
                        <div class="compact-mod-list">
                          {#each removableShaderPreview as it, index (`shader-removal-${it.fileName || 'unknown'}-${index}`)}
                            <div class="compact-mod-item removal">
                              <span class="mod-name">{it.fileName}</span>
                              <span class="removal-badge">no longer required</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(assetsWork.shaders?.removable) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(assetsWork.shaders?.removable)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    {#if removableRps > 0}
                      <div class="compact-mod-section">
                        <h4>❌ Resource Packs To Remove:</h4>
                        <div class="compact-mod-list">
                          {#each removableRpPreview as it, index (`resourcepack-removal-${it.fileName || 'unknown'}-${index}`)}
                            <div class="compact-mod-item removal">
                              <span class="mod-name">{it.fileName}</span>
                              <span class="removal-badge">no longer required</span>
                            </div>
                          {/each}
                        </div>
                        {#if getHiddenItemCount(assetsWork.resourcepacks?.removable) > 0}
                          <button class="more-items-indicator" on:click={() => $clientState.activeTab = 'mods'}>
                            +{getHiddenItemCount(assetsWork.resourcepacks?.removable)} more in Mods tab
                          </button>
                        {/if}
                      </div>
                    {/if}

                    <div class="mod-actions-compact">
                      {#if missingShaders > 0}
                        <button class="mod-action-btn primary" on:click={downloadMissingShaders} disabled={isDownloadingAssets}>
                          📥 Download Shaders ({missingShaders})
                        </button>
                      {/if}
                      {#if updateShaders > 0}
                        <button class="mod-action-btn primary" on:click={updateOutdatedShaders} disabled={isDownloadingAssets}>
                          🔄 Update Shaders ({updateShaders})
                        </button>
                      {/if}
                      {#if missingRps > 0}
                        <button class="mod-action-btn primary" on:click={downloadMissingResourcePacks} disabled={isDownloadingAssets}>
                          📥 Download Resource Packs ({missingRps})
                        </button>
                      {/if}
                      {#if updateRps > 0}
                        <button class="mod-action-btn primary" on:click={updateOutdatedResourcePacks} disabled={isDownloadingAssets}>
                          🔄 Update Resource Packs ({updateRps})
                        </button>
                      {/if}
                      {#if removableShaders > 0}
                        <button class="mod-action-btn" on:click={removeRemovableShaders} disabled={isDownloadingAssets}>
                          🔄 Remove Shaders ({removableShaders})
                        </button>
                      {/if}
                      {#if removableRps > 0}
                        <button class="mod-action-btn" on:click={removeRemovableResourcePacks} disabled={isDownloadingAssets}>
                          🔄 Remove Resource Packs ({removableRps})
                        </button>
                      {/if}
                    </div>
                  </div>
                {/if}
              {/if}
              
              {/if}
              <!-- Compact Memory Settings -->
              <div class="memory-settings-compact">
                <span class="memory-label">🧠 Max RAM (GB):</span>
                <input 
                  type="number" 
                  class="memory-input"
                  bind:value={maxMemory} 
                  min="0.5" 
                  max="64" 
                  step="0.5"
                  disabled={isLaunching || launchStatus === 'running'}
                  title="Amount of RAM to allocate to Minecraft"
                />
                <span class="memory-info">
                  {#if !legacyContentAllowed}
                    {maxMemory}GB allocated to the matching client pack
                  {:else if requiredMods && requiredMods.length > 50}
                    {maxMemory}GB (Heavy modpack - 6-8GB recommended)
                  {:else if requiredMods && requiredMods.length > 20}
                    {maxMemory}GB (Medium modpack - 4-6GB recommended)
                  {:else if requiredMods && requiredMods.length > 5}
                    {maxMemory}GB (Light modpack - 3-4GB recommended)
                  {:else if requiredMods && requiredMods.length > 0}
                    {maxMemory}GB (Few mods - 2-3GB recommended)
                  {:else}
                    {maxMemory}GB (Vanilla - 2GB sufficient)
                  {/if}
                </span>
              </div>
                
              <!-- Compact Launch Controls -->
              <div class="launch-section">
                <div class="debug-toggle-compact">
                  <label class="debug-checkbox-compact">
                    <input type="checkbox" bind:checked={showDebugTerminal} />
                    🐛 Show Debug Terminal
                  </label>
                </div>
                
                {#if launchStatus === 'ready'}
                  {#if canLaunchMinecraft}
                    <button class="play-button-main" on:click={launchMinecraftWithDebug}>
                      🎮 PLAY MINECRAFT
                    </button>
                    {#if showServerOfflineNotice}
                      <div class="status-message">
                        The Minecraft server is currently stopped. You can still launch the client and connect when it comes online.
                      </div>
                    {/if}
                  {:else}
                    <button class="play-button-main disabled" disabled>
                      {#if appVersionBlocked}
                        {#if appVersionRelation === 'client-newer'}
                          🔄 HOST UPDATE REQUIRED
                        {:else if appVersionRelation === 'client-older'}
                          🔄 UPDATE REQUIRED
                        {:else}
                          ⚠️ VERSION MISMATCH
                        {/if}
                      {:else if stagedVersionHydrationPending}
                        ⏳ CHECKING APP UPDATE...
                      {:else if !legacyContentAllowed}
                        MATCHING PACK REVIEW REQUIRED
                      {:else if clientSyncStatus !== 'ready'}
                        📥 DOWNLOAD CLIENT FIRST
                      {:else if isCheckingMods}
                        ⏳ CHECKING MODS...
                      {:else if isDownloadingMods}
                        📥 DOWNLOADING MODS...
                      {:else if downloadStatus !== 'ready'}
                        📥 DOWNLOAD MODS FIRST
                      {:else}
                        🎮 PLAY MINECRAFT
                      {/if}
                    </button>
                    {#if stagedVersionHydrationPending}
                      <div class="status-message">
                        Checking app update state before launch.
                      </div>
                    {:else if appVersionBlocked}
                      <div class="status-message version-mismatch">
                        {#if appVersionRelation === 'client-newer'}
                          <div class="version-warning">
                            ⚠️ <strong>Host Update Required</strong>
                          </div>
                          <div class="version-details">
                            The host is running Minecraft Core {$clientState.serverAppVersion}; you have {$clientState.clientAppVersion}. You both need the same version to play.
                          </div>
                          <div class="version-action">
                            Ask the host to update Minecraft Core, then press Refresh.
                          </div>
                        {:else if appVersionRelation === 'client-older'}
                          <div class="version-warning">
                            ⚠️ <strong>App Version Mismatch</strong>
                          </div>
                          <div class="version-details">
                            Your app version ({$clientState.clientAppVersion}) doesn't match the server version ({$clientState.serverAppVersion}).
                          </div>
                          <div class="version-action">
                            Please update your app to continue playing.
                          </div>
                        {:else}
                          <div class="version-warning">
                            ⚠️ <strong>App Version Mismatch</strong>
                          </div>
                          <div class="version-details">
                            Your app version ({$clientState.clientAppVersion}) doesn't match the host's version ({$clientState.serverAppVersion}).
                          </div>
                          <div class="version-action">
                            You both need the same version of Minecraft Core to play.
                          </div>
                        {/if}
                        
                        <!-- Show download progress if downloading -->
                        {#if specificVersionDownload.isDownloading}
                          <div class="version-download-progress">
                            <h4>📥 Downloading Version {specificVersionDownload.version}...</h4>
                            <div class="progress-container">
                              <div class="progress-bar">
                                <div class="progress-fill" style="width: {specificVersionDownload.progress}%"></div>
                              </div>
                              <div class="progress-details">
                                <span class="progress-text">{specificVersionDownload.progress}%</span>
                                <span class="download-size">
                                  {#if specificVersionDownload.totalBytes > 0}
                                    {formatFileSize(specificVersionDownload.downloadedBytes)} / {formatFileSize(specificVersionDownload.totalBytes)}
                                  {:else}
                                    {formatFileSize(specificVersionDownload.downloadedBytes)} downloaded
                                  {/if}
                                </span>
                              </div>
                            </div>
                          </div>
                        {:else if specificVersionDownload.isInstalling}
                          <div class="version-download-complete">
                            <div class="completion-message">
                              🔄 <strong>Installing Update</strong>
                            </div>
                            <div class="completion-details">
                              The installer will show progress and reopen the app when version {specificVersionDownload.version} finishes installing.
                            </div>
                          </div>
                        {:else if specificVersionDownload.isComplete}
                          <!-- Show install button when download is complete -->
                          <div class="version-download-complete">
                            <div class="completion-message">
                              ✅ <strong>Download Complete!</strong>
                            </div>
                            <div class="completion-details">
                              Version {specificVersionDownload.version} is ready to install.
                            </div>
                            <div class="version-update-actions">
                              <button class="update-action-btn install" on:click={installSpecificVersion}>
                                🚀 Install Version {specificVersionDownload.version}
                              </button>
                            </div>
                          </div>
                        {:else if appVersionRelation === 'client-older'}
                          {#if specificVersionDownload.error}
                            <!-- Show error message -->
                            <div class="version-download-error">
                              <div class="error-message">
                                ❌ <strong>Download Failed</strong>
                              </div>
                              <div class="error-details">
                                {specificVersionDownload.error}
                              </div>
                              <div class="version-update-actions">
                                {#if $clientState.serverAppVersion && $clientState.serverAppVersion !== $clientState.clientAppVersion}
                                  <button class="update-action-btn server-version" on:click={() => downloadServerVersion($clientState.serverAppVersion)}>
                                    🔄 Retry Download
                                  </button>
                                {/if}
                              </div>
                            </div>
                          {:else}
                            <!-- Show initial download button -->
                            <div class="version-update-actions">
                              {#if $clientState.serverAppVersion && $clientState.serverAppVersion !== $clientState.clientAppVersion}
                                <button class="update-action-btn server-version" on:click={() => downloadServerVersion($clientState.serverAppVersion)}>
                                  📥 Download Server Version ({$clientState.serverAppVersion})
                                </button>
                              {/if}
                            </div>
                          {/if}
                        {:else if appVersionRelation === 'client-newer'}
                          {#if specificVersionDownload.error}
                            <div class="version-download-error">
                              <div class="error-message">
                                ❌ <strong>Download Failed</strong>
                              </div>
                              <div class="error-details">
                                {specificVersionDownload.error}
                              </div>
                            </div>
                          {/if}
                          <div class="version-update-actions">
                            <button class="update-action-btn" on:click={refreshHostVersion} disabled={isChecking}>
                              🔄 Refresh
                            </button>
                          </div>
                          {#if hostVersionSwitch.allowed}
                            <!-- Offered only when the main process found no modpack data on this PC -->
                            <div class="version-switch">
                              {#if hostVersionSwitch.warning}
                                <div class="version-switch-warning">{hostVersionSwitch.warning}</div>
                              {/if}
                              <div class="version-update-actions">
                                <button class="update-action-btn server-version secondary" on:click={() => downloadServerVersion($clientState.serverAppVersion)}>
                                  Use version {$clientState.serverAppVersion} on this PC
                                </button>
                              </div>
                            </div>
                          {:else if hostVersionSwitch.reason}
                            <div class="version-switch version-switch-refused">{hostVersionSwitch.reason}</div>
                          {/if}
                        {/if}
                      </div>
                    {:else if clientSyncStatus !== 'ready'}
                      <div class="status-message">
                        Download the Minecraft client files before playing.
                      </div>
                    {:else if !legacyContentAllowed}
                      <div class="status-message">Refresh and review the matching client pack before launching.</div>
                    {:else if isCheckingMods}
                      <div class="status-message">
                        Checking mods and updates before launch.
                      </div>
                    {:else if isDownloadingMods}
                      <div class="status-message">
                        Downloading the required mods before launch.
                      </div>
                    {:else if downloadStatus !== 'ready'}
                      <div class="status-message">
                        Download the required mods before playing.
                      </div>
                    {/if}
                  {/if}
                {:else if launchStatus === 'launching'}
                  <div class="launching-section">
                    <h3>🚀 Launching Minecraft...</h3>
                    <div class="progress-container">
                      <p>{launchProgress.type}: {launchProgress.task}</p>
                      {#if launchProgress.total > 0}
                        <div class="progress-bar">
                          <div class="progress-fill" style="width: {Math.round((launchProgress.current / launchProgress.total) * 100)}%"></div>
                        </div>
                      {/if}
                    </div>
                    <button class="stop-button" on:click={stopMinecraft}>
                      ⏹️ Cancel Launch
                    </button>
                  </div>
                {:else if launchStatus === 'running'}
                  <div class="running-section">
                    <h3>🎮 Minecraft is Running</h3>
                    <p>Minecraft is currently running. You can close this window.</p>
                    <button class="stop-button" on:click={stopMinecraft}>
                      ⏹️ Stop Minecraft
                    </button>
                  </div>
                {:else if launchStatus === 'error'}
                  <div class="error-section">
                    <h3>❌ Launch Failed</h3>
                    <p>There was an error launching Minecraft. Check the logs for details.</p>
                    <button class="retry-button" on:click={() => launchStatus = 'ready'}>
                      🔄 Try Again
                    </button>
                  </div>
                {/if}
              </div>
            </div>
          {:else}
            <!-- Fallback authentication state -->
            <div class="auth-section">
              <h2>Authentication Required</h2>
              <p>Please authenticate with your Microsoft account to continue.</p>
              <div class="auth-actions">
                <button class="auth-button" on:click={checkAuthentication}>
                  🔄 Check Authentication
                </button>
                <button class="auth-button" on:click={authenticateWithMicrosoft}>
                  🔑 Login with Microsoft
                </button>
                <button class="auth-button secondary" on:click={() => $clientState.activeTab = 'settings'}>
                  ♻️ Use Existing Login
                </button>
              </div>
            </div>
          {/if}
        </div>
        
        <div class="last-check">
          <span class="last-check-time">
            {#if lastCheck}
              Last checked: {lastCheck.toLocaleTimeString()}
            {:else}
              Never checked
            {/if}
          </span>
          {#if isChecking}
            <span class="checking">Checking...</span>
          {:else}
            <button class="refresh-button" on:click={handleRefreshFromDashboard}>
              Refresh
            </button>
          {/if}
        </div>
      </div>

<style>
  .client-main {
    display: flex;
    flex-direction: column;
    width: 100%;
    max-width: 100%;
    margin: 0;
    gap: 0.25rem;
    padding: 1rem; /* Add consistent padding like server components */
    box-sizing: border-box;
  }

  /* Improved Status Header */
  .status-header-container {
    display: flex;
    gap: 0.75rem;
    margin: 0 0 1rem 0; /* Consistent bottom margin */
    justify-content: center;
  }

  .connection-card,
  .server-card {
    background: rgba(31, 41, 55, 0.6);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 6px;
    padding: 0.4rem 0.6rem;
    transition: all 0.2s ease;
    min-width: fit-content;
    max-width: 200px;
  }

  .connection-card:hover,
  .server-card:hover {
    background: rgba(31, 41, 55, 0.8);
    border-color: rgba(75, 85, 99, 0.5);
  }

  .compact-status-item {
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }

  .status-info {
    display: flex;
    flex-direction: column;
    gap: 0.1rem;
    min-width: 0;
  }

  .status-label {
    font-size: 0.65rem;
    color: #9ca3af;
    font-weight: 600;
    text-transform: uppercase;
    letter-spacing: 0.3px;
    white-space: nowrap;
  }

  .status-dot {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    flex-shrink: 0;
    background: #ef4444; /* Default red */
    box-shadow: 0 0 4px rgba(239, 68, 68, 0.6);
  }

  /* Connection status - green when connected */
  .connection-card .status-dot.connected {
    background: #10b981 !important;
    box-shadow: 0 0 4px rgba(16, 185, 129, 0.6) !important;
  }

  /* Server status - green when running */
  .server-card .status-dot.running {
    background: #10b981 !important;
    box-shadow: 0 0 4px rgba(16, 185, 129, 0.6) !important;
  }

  /* Keep red for stopped/disconnected (default) */
  .connection-card .status-dot.disconnected,
  .server-card .status-dot.stopped {
    background: #ef4444;
    box-shadow: 0 0 4px rgba(239, 68, 68, 0.6);
  }

  .server-address {
    background: rgba(17, 24, 39, 0.8);
    color: #60a5fa;
    padding: 0.1rem 0.3rem;
    border-radius: 3px;
    font-size: 0.65rem;
    font-family: 'Monaco', 'Menlo', 'Ubuntu Mono', monospace;
    border: 1px solid rgba(59, 130, 246, 0.2);
    white-space: nowrap;
  }

  .connection-text {
    font-size: 0.7rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .connection-text.connected {
    color: #10b981;
  }

  .connection-text:not(.connected) {
    color: #ef4444;
  }

  .server-status {
    font-size: 0.7rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .server-status.running {
    color: #10b981;
  }

  .server-status:not(.running) {
    color: #ef4444;
  }

  /* Compact Game Info */
  .game-info-compact {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    margin-top: 0;
  }

  .ready-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 0.5rem;
    padding-bottom: 0.25rem;
    border-bottom: 1px solid #334155;
  }

  .ready-header h2 {
    margin: 0;
    font-size: 1.25rem;
  }

  /* Dynamic header colors */
  .status-header.ready {
    color: #10b981;
  }

  .status-header.waiting {
    color: #f59e0b;
  }

  .status-header.needs-client {
    color: #ef4444;
  }

  .status-header.needs-mods {
    color: #3b82f6;
  }

  .status-header.needs-update {
    color: #f59e0b;
  }

  .player-info-inline {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    font-size: 0.9rem;
  }

  .player-label {
    color: #9ca3af;
  }

  .player-name {
    color: #10b981;
    font-weight: 600;
  }

  /* Compact Server Info Card */
  .server-info-compact {
    display: flex;
    align-items: center;
    background: rgba(17, 24, 39, 0.6);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 6px;
    padding: 0.75rem 1rem;
    font-size: 0.9rem;
    border-top: 1px solid #334155;
    gap: 1rem;
    width: 100%;
    box-sizing: border-box;
  }

  .server-detail-card {
    display: flex;
    flex-direction: column;
    flex: 1;
    text-align: center;
    gap: 0.25rem;
  }

  .detail-label {
    color: #9ca3af;
    font-weight: 500;
    font-size: 0.8rem;
    text-transform: uppercase;
    letter-spacing: 0.5px;
  }

  .detail-value {
    color: #e5e7eb;
    font-weight: 600;
    font-size: 0.9rem;
  }

  .loader-version {
    color: #9ca3af;
    font-size: 0.8rem;
  }

  .divider {
    width: 1px;
    height: 30px;
    background: linear-gradient(to bottom, transparent, #6b7280, transparent);
    flex-shrink: 0;
  }

  /* Status Row */
  .status-row {
    display: flex;
    gap: 1rem;
    flex-wrap: wrap;
    justify-content: center;
    padding: 0.5rem;
    background: rgba(17, 24, 39, 0.3);
    border-radius: 6px;
    border-top: 1px solid #334155;
    width: 100%;
    box-sizing: border-box;
  }

  .status-indicator {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    padding: 0.5rem 0.75rem;
    border-radius: 6px;
    font-size: 0.9rem;
    font-weight: 500;
    border: 1px solid transparent;
    transition: all 0.2s;
  }

  .status-indicator.ready {
    background: rgba(16, 185, 129, 0.1);
    border-color: rgba(16, 185, 129, 0.2);
    color: #34d399;
  }

  .status-indicator.needed {
    background: rgba(239, 68, 68, 0.1);
    border-color: rgba(239, 68, 68, 0.2);
    color: #f87171;
  }

  .status-indicator.downloading {
    background: rgba(59, 130, 246, 0.1);
    border-color: rgba(59, 130, 246, 0.2);
    color: #60a5fa;
  }

  .status-indicator.checking {
    background: rgba(245, 158, 11, 0.1);
    border-color: rgba(245, 158, 11, 0.2);
    color: #fbbf24;
  }

  .status-indicator.error {
    background: rgba(239, 68, 68, 0.1);
    border-color: rgba(239, 68, 68, 0.2);
    color: #f87171;
  }

  /* Detail Sections */
  .detail-section {
    background: rgba(31, 41, 55, 0.4);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 6px;
    padding: 0.75rem;
    border-top: 1px solid #334155;
    width: 100%;
    box-sizing: border-box;
    content-visibility: auto;
    contain-intrinsic-size: 320px;
  }

  .detail-section h3 {
    margin: 0 0 0.5rem 0;
    font-size: 1rem;
    color: #e5e7eb;
  }

  .detail-section p {
    margin: 0.25rem 0;
    font-size: 0.9rem;
    color: #9ca3af;
  }

  /* Action Button Container for centering */
  .action-button-container {
    display: flex;
    justify-content: center;
    margin-top: 0.75rem;
  }

  /* Action Button Styling */
  .action-button {
    background: rgba(59, 130, 246, 0.15);
    color: #3b82f6;
    border: 1px solid rgba(59, 130, 246, 0.3);
    border-radius: 6px;
    padding: 0.5rem 1rem;
    font-size: 0.85rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
    white-space: nowrap;
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }

  .action-button:hover {
    background: rgba(59, 130, 246, 0.25);
    border-color: rgba(59, 130, 246, 0.5);
    transform: translateY(-1px);
    color: #2563eb;
  }

  /* Compact Memory Settings */
  .memory-settings-compact {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0.75rem;
    font-size: 0.9rem;
    background: rgba(31, 41, 55, 0.4);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 6px;
    padding: 0.5rem 0.75rem;
    border-top: 1px solid #334155;
    width: 100%;
    box-sizing: border-box;
  }

  .memory-label {
    color: #e5e7eb;
    font-weight: 500;
  }

  .memory-input {
    width: 60px !important;
    height: 28px !important;
    padding: 0.25rem !important;
    background: rgba(17, 24, 39, 0.8) !important;
    border: 1px solid rgba(75, 85, 99, 0.5) !important;
    border-radius: 4px !important;
    color: #e5e7eb !important;
    font-size: 0.85rem !important;
    text-align: center !important;
  }

  .memory-input:focus {
    outline: none !important;
    border-color: #3b82f6 !important;
  }

  .memory-info {
    color: #9ca3af;
    font-size: 0.8rem;
  }

  /* Launch Section */
  .launch-section {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
    padding: 0.5rem;
    background: rgba(17, 24, 39, 0.2);
    border-radius: 6px;
    border-top: 1px solid #334155;
    width: 100%;
    box-sizing: border-box;
  }

  .debug-toggle-compact {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    font-size: 0.9rem;
  }

  .debug-checkbox-compact {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    cursor: pointer;
    color: #9ca3af;
    user-select: none;
  }

  .debug-checkbox-compact input[type="checkbox"] {
    width: 14px;
    height: 14px;
    accent-color: #3b82f6;
    cursor: pointer;
  }

  .debug-checkbox-compact:hover {
    color: #e5e7eb;
  }

  /* Main Play Button */
  .play-button-main {
    width: 100% !important;
    height: 40px !important;
    background: linear-gradient(135deg, #10b981, #059669) !important;
    color: white !important;
    border: none !important;
    border-radius: 6px !important;
    font-size: 1rem !important;
    font-weight: 600 !important;
    cursor: pointer !important;
    transition: all 0.2s !important;
    margin: 0 !important;
    padding: 0 !important;
  }

  .play-button-main:hover:not(:disabled) {
    background: linear-gradient(135deg, #059669, #047857) !important;
    transform: translateY(-1px) !important;
  }

  .play-button-main:disabled {
    background: rgba(75, 85, 99, 0.5) !important;
    color: rgba(156, 163, 175, 0.8) !important;
    cursor: not-allowed !important;
    transform: none !important;
    box-shadow: 0 0 8px rgba(156, 163, 175, 0.3) !important;
    border: 1px solid rgba(156, 163, 175, 0.4) !important;
  }

  /* Modern Compact Action Buttons */
  .mod-actions-compact {
    display: flex;
    gap: 0.75rem;
    margin: 0.75rem 0;
    flex-wrap: wrap;
    justify-content: center;
  }

  .mod-action-btn {
    padding: 0.5rem 1rem;
    border: 1px solid transparent;
    border-radius: 6px;
    font-size: 0.85rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
    white-space: nowrap;
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }

  .mod-action-btn.primary {
    background: rgba(59, 130, 246, 0.15);
    color: #3b82f6;
    border-color: rgba(59, 130, 246, 0.3);
  }

  .mod-action-btn.primary:hover {
    background: rgba(59, 130, 246, 0.25);
    border-color: rgba(59, 130, 246, 0.5);
    transform: translateY(-1px);
    color: #2563eb;
  }

  .mod-action-btn.acknowledge {
    background: rgba(16, 185, 129, 0.15);
    color: #10b981;
    border-color: rgba(16, 185, 129, 0.3);
  }

  .mod-action-btn.acknowledge:hover {
    background: rgba(16, 185, 129, 0.25);
    border-color: rgba(16, 185, 129, 0.5);
    transform: translateY(-1px);
    color: #059669;
  }

  .mod-action-btn.secondary {
    background: rgba(148, 163, 184, 0.12);
    color: #cbd5e1;
    border-color: rgba(148, 163, 184, 0.25);
  }

  .mod-action-btn.secondary:hover {
    background: rgba(148, 163, 184, 0.2);
    border-color: rgba(148, 163, 184, 0.4);
    transform: translateY(-1px);
    color: #e2e8f0;
  }

  /* Compact Mod Lists */
  .compact-mod-section {
    margin: 0.75rem 0;
  }

  .compact-mod-section h4 {
    font-size: 0.9rem;
    color: #e5e7eb;
    margin: 0 0 0.5rem 0;
    font-weight: 600;
  }

  .compact-mod-list {
    display: flex;
    flex-direction: column;
    gap: 0.25rem;
  }

  .play-tab-performance-note {
    margin: 0.35rem 0 0.75rem 0;
    color: #94a3b8;
    font-size: 0.8rem;
    line-height: 1.45;
  }

  .more-items-indicator {
    margin-top: 0.4rem;
    padding: 0.2rem 0;
    border: none;
    background: transparent;
    color: #60a5fa;
    cursor: pointer;
    font-size: 0.8rem;
    font-weight: 500;
    text-align: left;
  }

  .more-items-indicator:hover {
    color: #93c5fd;
    text-decoration: underline;
  }

  .compact-mod-item {
    display: flex;
    justify-content: space-between;
    align-items: center;
    padding: 0.25rem 0.5rem;
    background: rgba(17, 24, 39, 0.4);
    border-radius: 4px;
    border-left: 3px solid #3b82f6;
    font-size: 0.85rem;
  }

  .compact-mod-item.optional {
    border-left-color: #f59e0b;
    background: rgba(245, 158, 11, 0.1);
  }

  .compact-mod-item.client-mod {
    border-left-color: #a855f7;
    background: rgba(168, 85, 247, 0.1);
  }

  .compact-mod-item.new-download {
    border-left-color: #10b981;
    background: rgba(16, 185, 129, 0.1);
  }

  .compact-mod-item.removal {
    border-left-color: #ef4444;
    background: rgba(239, 68, 68, 0.1);
  }

  .compact-mod-item.acknowledgment {
    border-left-color: #10b981;
    background: rgba(16, 185, 129, 0.1);
  }

  .compact-mod-item .mod-name {
    color: #e5e7eb;
    font-weight: 500;
    flex: 1;
    margin-right: 0.5rem;
  }

  .mod-detail-copy {
    display: flex;
    flex: 1;
    min-width: 0;
    flex-direction: column;
    gap: 0.15rem;
    margin-right: 0.5rem;
  }

  .mod-detail-subtext {
    color: #9ca3af;
    font-size: 0.72rem;
    line-height: 1.35;
  }

  .version-badge {
    background: rgba(59, 130, 246, 0.2);
    color: #60a5fa;
    padding: 0.1rem 0.3rem;
    border-radius: 3px;
    font-size: 0.75rem;
    font-weight: 500;
    white-space: nowrap;
  }

  .new-badge {
    background: rgba(16, 185, 129, 0.2);
    color: #34d399;
    padding: 0.1rem 0.3rem;
    border-radius: 3px;
    font-size: 0.75rem;
    font-weight: 600;
    white-space: nowrap;
  }

  .removal-badge {
    background: rgba(239, 68, 68, 0.2);
    color: #f87171;
    padding: 0.1rem 0.3rem;
    border-radius: 3px;
    font-size: 0.75rem;
    font-weight: 500;
    white-space: nowrap;
  }

  .dependency-badge {
    background: rgba(16, 185, 129, 0.2);
    color: #34d399;
    padding: 0.1rem 0.3rem;
    border-radius: 3px;
    font-size: 0.75rem;
    font-weight: 500;
    white-space: nowrap;
  }

  /* Status Message */
  .status-message {
    font-size: 0.8rem;
    color: #ef4444;
    text-align: center;
    margin-top: 0.25rem;
    font-style: italic;
  }

  .status-message.version-mismatch {
    background: rgba(245, 158, 11, 0.1);
    border: 1px solid rgba(245, 158, 11, 0.3);
    border-radius: 6px;
    padding: 0.75rem;
    font-style: normal;
    text-align: left;
    margin-top: 0.5rem;
  }

  .version-warning {
    color: #f59e0b;
    font-size: 0.9rem;
    margin-bottom: 0.5rem;
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }

  .version-details {
    color: #e5e7eb;
    font-size: 0.85rem;
    margin-bottom: 0.5rem;
    line-height: 1.4;
  }

  .version-action {
    color: #fbbf24;
    font-size: 0.85rem;
    font-weight: 500;
  }

  .version-update-actions {
    display: flex;
    gap: 0.75rem;
    margin-top: 0.75rem;
    flex-wrap: wrap;
    justify-content: center;
  }

  .update-action-btn {
    padding: 0.5rem 1rem;
    border: 1px solid transparent;
    border-radius: 6px;
    font-size: 0.85rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s ease;
    white-space: nowrap;
    display: flex;
    align-items: center;
    gap: 0.5rem;
  }

  .update-action-btn {
    background: rgba(59, 130, 246, 0.15);
    color: #3b82f6;
    border-color: rgba(59, 130, 246, 0.3);
  }

  .update-action-btn:hover {
    background: rgba(59, 130, 246, 0.25);
    border-color: rgba(59, 130, 246, 0.5);
    transform: translateY(-1px);
    color: #2563eb;
  }

  .update-action-btn.server-version {
    background: rgba(245, 158, 11, 0.15);
    color: #f59e0b;
    border-color: rgba(245, 158, 11, 0.3);
  }

  .update-action-btn.server-version:hover {
    background: rgba(245, 158, 11, 0.25);
    border-color: rgba(245, 158, 11, 0.5);
    color: #d97706;
  }

  .update-action-btn.install {
    background: rgba(16, 185, 129, 0.15);
    color: #10b981;
    border-color: rgba(16, 185, 129, 0.3);
  }

  .update-action-btn.install:hover {
    background: rgba(16, 185, 129, 0.25);
    border-color: rgba(16, 185, 129, 0.5);
    color: #059669;
  }

  .update-action-btn:disabled {
    opacity: 0.6;
    cursor: default;
    transform: none;
  }

  .update-action-btn.server-version.secondary {
    background: transparent;
  }

  .version-switch {
    margin-top: 0.75rem;
    padding-top: 0.75rem;
    border-top: 1px solid rgba(245, 158, 11, 0.2);
  }

  .version-switch-warning,
  .version-switch-refused {
    color: #d1d5db;
    font-size: 0.8rem;
    line-height: 1.4;
  }

  /* Version Download Progress Styles */
  .version-download-progress {
    margin-top: 1rem;
    padding: 1rem;
    background: rgba(59, 130, 246, 0.1);
    border: 1px solid rgba(59, 130, 246, 0.3);
    border-radius: 6px;
  }

  .version-download-progress h4 {
    margin: 0 0 0.75rem 0;
    color: #60a5fa;
    font-size: 1rem;
  }

  .version-download-complete {
    margin-top: 1rem;
    padding: 1rem;
    background: rgba(16, 185, 129, 0.1);
    border: 1px solid rgba(16, 185, 129, 0.3);
    border-radius: 6px;
  }

  .completion-message {
    color: #34d399;
    font-size: 1rem;
    margin-bottom: 0.5rem;
  }

  .completion-details {
    color: #9ca3af;
    font-size: 0.9rem;
    margin-bottom: 1rem;
  }

  .version-download-error {
    margin-top: 1rem;
    padding: 1rem;
    background: rgba(239, 68, 68, 0.1);
    border: 1px solid rgba(239, 68, 68, 0.3);
    border-radius: 6px;
  }

  .error-message {
    color: #f87171;
    font-size: 1rem;
    margin-bottom: 0.5rem;
  }

  .error-details {
    color: #9ca3af;
    font-size: 0.9rem;
    margin-bottom: 1rem;
  }

  .progress-details {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-top: 0.5rem;
    font-size: 0.85rem;
  }

  .progress-details .progress-text {
    color: #60a5fa;
    font-weight: 600;
  }

  .download-size {
    color: #9ca3af;
  }

  /* Progress Components */
  .progress-container {
    margin-top: 0.5rem;
  }

  .progress-bar {
    width: 100%;
    height: 8px;
    background: rgba(75, 85, 99, 0.3);
    border-radius: 4px;
    overflow: hidden;
    margin: 0.25rem 0;
  }

  .progress-fill {
    height: 100%;
    background: linear-gradient(90deg, #3b82f6, #10b981);
    transition: width 0.3s ease;
  }

  .progress-text {
    font-size: 0.8rem;
    color: #9ca3af;
    margin: 0.25rem 0;
  }

  .current-file {
    font-size: 0.8rem;
    color: #e5e7eb;
    margin: 0.25rem 0;
    font-weight: 500;
  }

  .current-file-section {
    margin-top: 0.5rem;
    padding: 0.5rem;
    background: rgba(17, 24, 39, 0.4);
    border-radius: 4px;
    border: 1px solid rgba(75, 85, 99, 0.2);
  }

  .file-progress-bar {
    width: 100%;
    height: 6px;
    background: rgba(75, 85, 99, 0.3);
    border-radius: 3px;
    overflow: hidden;
    margin: 0.25rem 0;
  }

  .file-progress-fill {
    height: 100%;
    background: linear-gradient(90deg, #f59e0b, #f97316);
    transition: width 0.3s ease;
  }

  .file-progress-text {
    font-size: 0.75rem;
    color: #9ca3af;
    margin: 0.25rem 0;
  }

  .download-speed {
    font-size: 0.75rem;
    color: #3b82f6;
    margin: 0.25rem 0;
    font-weight: 500;
  }

  /* Special Status Sections */
  .launching-section,
  .running-section,
  .error-section {
    background: rgba(31, 41, 55, 0.6);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 6px;
    padding: 0.75rem;
    text-align: center;
  }

  .launching-section h3,
  .running-section h3,
  .error-section h3 {
    margin: 0 0 0.5rem 0;
    font-size: 1rem;
  }

  .launching-section h3 {
    color: #3b82f6;
  }

  .running-section h3 {
    color: #10b981;
  }

  .error-section h3 {
    color: #ef4444;
  }

  /* Control Buttons */
  .stop-button,
  .retry-button {
    background: linear-gradient(135deg, #ef4444, #dc2626) !important;
    color: white !important;
    border: none !important;
    border-radius: 6px !important;
    padding: 0.5rem 1rem !important;
    font-size: 0.9rem !important;
    font-weight: 500 !important;
    cursor: pointer !important;
    transition: all 0.2s !important;
    margin: 0.5rem 0 0 0 !important;
  }

  .stop-button:hover,
  .retry-button:hover {
    background: linear-gradient(135deg, #dc2626, #b91c1c) !important;
  }

  .retry-button {
    background: linear-gradient(135deg, #3b82f6, #2563eb) !important;
  }

  .retry-button:hover {
    background: linear-gradient(135deg, #2563eb, #1d4ed8) !important;
  }

  /* Last Check Section */
  .last-check {
    display: flex;
    justify-content: space-between;
    align-items: center;
    font-size: 0.8rem;
    color: #9ca3af;
    padding: 0.5rem;
    background: rgba(31, 41, 55, 0.4);
    border-radius: 6px;
    margin-top: 0.5rem;
  }

  .refresh-button {
    background: linear-gradient(135deg, rgba(59, 130, 246, 0.2), rgba(99, 102, 241, 0.2)) !important;
    color: #3b82f6 !important;
    border: 1px solid rgba(59, 130, 246, 0.3) !important;
    border-radius: 4px !important;
    padding: 0.25rem 0.5rem !important;
    font-size: 0.9rem !important;
    cursor: pointer !important;
    transition: all 0.2s !important;
  }

  .refresh-button:hover {
    background: linear-gradient(135deg, rgba(59, 130, 246, 0.3), rgba(99, 102, 241, 0.3)) !important;
    transform: translateY(-1px) !important;
  }

  .checking {
    color: #f59e0b;
    font-style: italic;
  }

  /* Auth Section Styling */
  .auth-section {
    background: rgba(31, 41, 55, 0.6);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 8px;
    padding: 2rem;
    text-align: center;
  }

  .auth-section h2 {
    color: #e5e7eb;
    margin-bottom: 1rem;
  }

  .auth-section p {
    color: #9ca3af;
    margin-bottom: 1rem;
  }

  .auth-actions {
    display: flex;
    gap: 1rem;
    justify-content: center;
    flex-wrap: wrap;
    margin-top: 1rem;
  }

  .auth-button {
    background: linear-gradient(135deg, #3b82f6, #2563eb) !important;
    color: white !important;
    border: none !important;
    border-radius: 6px !important;
    padding: 0.75rem 1.5rem !important;
    font-size: 1rem !important;
    font-weight: 500 !important;
    cursor: pointer !important;
    transition: all 0.2s !important;
  }

  .auth-button:hover {
    background: linear-gradient(135deg, #2563eb, #1d4ed8) !important;
  }

  .auth-button.secondary {
    background: linear-gradient(135deg, #1f2937, #111827) !important;
    color: #dbeafe !important;
    border: 1px solid rgba(96, 165, 250, 0.25) !important;
  }

  .auth-button.secondary:hover {
    background: linear-gradient(135deg, #334155, #1f2937) !important;
  }

  .connection-status-display {
    background: rgba(31, 41, 55, 0.6);
    border: 1px solid rgba(75, 85, 99, 0.3);
    border-radius: 8px;
    padding: 2rem;
    text-align: center;
  }

  .connection-status-display h2 {
    color: #f59e0b;
    margin-bottom: 1rem;
  }

  .connection-status-display p {
    color: #9ca3af;
  }

  /* Legacy styling kept for compatibility */
  .mod-item.client-mod {
    border-left: 3px solid #a855f7;
    background: rgba(168, 85, 247, 0.1);
  }
  
  .mod-item.mod-disable {
    border-left: 3px solid #f59e0b;
    background: rgba(245, 158, 11, 0.1);
  }

  .mod-name {
    font-weight: 600;
    color: rgba(255, 255, 255, 0.95);
    margin-right: 0.75rem;
  }

  .version-change {
    display: inline-flex;
    align-items: center;
    gap: 0.5rem;
    font-size: 0.9rem;
  }

  .current-version {
    color: rgba(255, 255, 255, 0.7);
    background: rgba(107, 114, 128, 0.2);
    padding: 0.15rem 0.4rem;
    border-radius: 4px;
    font-size: 0.85rem;
    font-weight: 500;
  }

  .version-arrow {
    color: rgba(255, 255, 255, 0.5);
    font-weight: bold;
  }

  .new-version {
    color: #10b981;
    background: rgba(16, 185, 129, 0.15);
    padding: 0.15rem 0.4rem;
    border-radius: 4px;
    font-size: 0.85rem;
    font-weight: 600;
  }

  .update-check-status {
    color: rgba(255, 255, 255, 0.6);
    font-size: 0.9rem;
    font-style: italic;
    margin-top: 0.5rem;
  }

  /* Optional Indicator */
  .optional-indicator {
    background: rgba(59, 130, 246, 0.15);
    color: #3b82f6;
    border: 1px solid rgba(59, 130, 246, 0.3);
    border-radius: 4px;
    padding: 0.2rem 0.4rem;
    font-size: 0.8rem;
    font-weight: 600;
    cursor: pointer;
    transition: all 0.2s;
    margin-left: 0.5rem;
    display: flex;
    align-items: center;
    gap: 0.25rem;
    white-space: nowrap;
  }

  .optional-indicator:hover {
    background: rgba(59, 130, 246, 0.25);
    border-color: rgba(59, 130, 246, 0.5);
    transform: translateY(-1px);
    color: #2563eb;
  }

  /* Responsive Design */
  @media (max-width: 768px) {
    .status-header-container {
      flex-direction: column;
      gap: 0.5rem;
    }

    .server-info-compact {
      flex-direction: column;
      gap: 0.5rem;
    }

    .status-row {
      flex-direction: column;
      gap: 0.5rem;
    }

    .memory-settings-compact {
      flex-wrap: wrap;
      gap: 0.5rem;
    }

    .mod-actions-compact {
      flex-direction: column;
      gap: 0.5rem;
    }

    .mod-action-btn {
      width: 100%;
      justify-content: center;
    }

    .last-check {
      flex-direction: column;
      gap: 0.5rem;
      align-items: stretch;
    }
  }
</style>

<!-- add after <div class="client-main"> line -->
{#if $showDownloads}
  <DownloadProgress />
{/if}
