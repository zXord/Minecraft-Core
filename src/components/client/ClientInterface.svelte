<script>
  import { onMount } from 'svelte';
  
  import { SvelteSet, SvelteMap } from 'svelte/reactivity';
  import { get } from 'svelte/store';
  import ConfirmationDialog from '../common/ConfirmationDialog.svelte';
  import ClientHeader from './ClientHeader.svelte';
  import ClientModCompatibilityDialog from './ClientModCompatibilityDialog.svelte';
  import PlayTab from './PlayTab.svelte';
  import ClientModpackPanel from './ClientModpackPanel.svelte';
  import { allowsLegacyClient, allowsLocalClientContent } from '../../utils/clientPacks/clientPackApi.js';
  import ModsTab from './ModsTab.svelte';
  import SettingsTab from './SettingsTab.svelte';
  import logger from '../../utils/logger.js';
  import {
    readManagementJson,
    resolveManagementUrl
  } from '../../utils/managementAuth.js';
import {
  errorMessage,
  successMessage,
  serverManagedFiles,
  removeServerManagedFiles
} from '../../stores/modStore.js';
import { acknowledgedDeps, modSyncStatus as modSyncStatusStore } from '../../stores/clientModManager';
  import { createEventDispatcher } from 'svelte';
  import { openFolder } from '../../utils/folderUtils.js';
  
  // App settings handler
  export let onOpenAppSettings = () => {};
  
  // Minecraft version compatibility checker
  function checkMinecraftVersionCompatibility(modVersion, targetVersion) {
    if (!modVersion || !targetVersion) return false;
    
    // Exact match
    if (modVersion === targetVersion) return true;
    
    // Handle range format like ">=1.21.2 <=1.21.3" (from multi-version arrays)
    if (modVersion.includes('>=') && modVersion.includes('<=')) {
      const rangeParts = modVersion.split(' ');
      const minPart = rangeParts.find(p => p.startsWith('>='));
      const maxPart = rangeParts.find(p => p.startsWith('<='));
      
      if (minPart && maxPart) {
        const minVersion = minPart.substring(2).trim();
        const maxVersion = maxPart.substring(2).trim();
        return compareVersions(targetVersion, minVersion) >= 0 && 
               compareVersions(targetVersion, maxVersion) <= 0;
      }
    }
    
    // Handle version ranges like "1.21.x" or "1.21.*"
    if (modVersion.includes('.x') || modVersion.includes('.*')) {
      const baseVersion = modVersion.replace(/\.[x*].*$/, '');
      return targetVersion.startsWith(baseVersion + '.');
    }
    
    // Handle ">=" comparisons like ">=1.21.4-rc.3"
    if (modVersion.startsWith('>=')) {
      const minVersion = modVersion.substring(2).trim();
      return compareVersions(targetVersion, minVersion) >= 0;
    }
    
    // Handle ">" comparisons
    if (modVersion.startsWith('>')) {
      const minVersion = modVersion.substring(1).trim();
      return compareVersions(targetVersion, minVersion) > 0;
    }
    
    // Handle "<=" comparisons
    if (modVersion.startsWith('<=')) {
      const maxVersion = modVersion.substring(2).trim();
      return compareVersions(targetVersion, maxVersion) <= 0;
    }
    
    // Handle "<" comparisons
    if (modVersion.startsWith('<')) {
      const maxVersion = modVersion.substring(1).trim();
      return compareVersions(targetVersion, maxVersion) < 0;
    }
    
    // Handle "~" (approximately equal) like "~1.21.4"
    if (modVersion.startsWith('~')) {
      const baseVersion = modVersion.substring(1).trim();
      const [baseMajor, baseMinor] = baseVersion.split('.');
      const [targetMajor, targetMinor] = targetVersion.split('.');
      return baseMajor === targetMajor && baseMinor === targetMinor;
    }
    
    return false;
  }
  
  // Simple version comparison function
  function compareVersions(version1, version2) {
    // Remove any suffixes like "-rc.3", "-alpha", etc. for comparison
    const clean1 = version1.split('-')[0];
    const clean2 = version2.split('-')[0];
    
    const parts1 = clean1.split('.').map(Number);
    const parts2 = clean2.split('.').map(Number);
    
    const maxLength = Math.max(parts1.length, parts2.length);
    
    for (let i = 0; i < maxLength; i++) {
      const part1 = parts1[i] || 0;
      const part2 = parts2[i] || 0;
      
      if (part1 > part2) return 1;
      if (part1 < part2) return -1;
    }
    
    return 0;
  }

  function getReadableErrorMessage(error, fallback = 'Unknown error') {
    if (typeof error === 'string') {
      const trimmed = error.trim();
      return trimmed || fallback;
    }

    if (error && typeof error.message === 'string') {
      const trimmed = error.message.trim();
      if (trimmed) return trimmed;
    }

    if (error && typeof error.error === 'string') {
      const trimmed = error.error.trim();
      if (trimmed) return trimmed;
    }

    if (error && typeof error.details === 'string') {
      const trimmed = error.details.trim();
      if (trimmed) return trimmed;
    }

    if (error && typeof error === 'object') {
      try {
        const serialized = JSON.stringify(error);
        if (serialized && serialized !== '{}' && serialized !== 'null') {
          return serialized;
        }
      } catch {
        // Fall through to fallback handling
      }
    }

    const coerced = String(error ?? '').trim();
    return coerced && coerced !== '[object Object]' ? coerced : fallback;
  }

  import {
    clientState,
    setConnectionStatus,
    setManagementServerStatus,
    setMinecraftServerStatus,
    setMinecraftVersion,
    setClientModVersionUpdates,
    clearVersionChangeDetected,
    setAppVersions,
    clearAppVersions
  } from '../../stores/clientStore.js';
  
  // Props
  export let instance = {
    serverIp: '',
    serverPort: '8080',  // Management server port, not Minecraft port
    path: '',
    id: '',
    name: '',
    type: 'client',
    sessionToken: ''
  }; // Client instance with serverIp, serverPort, path  // Component references
  let clientModManagerComponent;
  let matchingPackPanel;
  let packState = null;
  let interfaceMounted = false;
  let activeClientKey = '';
  let legacyHydrationKey = '';
  let ownedLaunchScope = null;
  let launchRequestSequence = 0;
  let launcherStatusRequestSequence = 0;
  let launcherListenerRemovers = [];
  $: instanceKey = JSON.stringify([instance?.id, instance?.path, instance?.serverIp, instance?.serverPort,
    instance?.serverProtocol, instance?.clientId, instance?.clientName, instance?.inviteSecret, instance?.managementCertFingerprint]);
  $: if (interfaceMounted && instanceKey !== activeClientKey) activateClientInstance();
  function legacyContentAllowed() {
    return activeClientKey === instanceKey
      && packState?.clientId === instance?.id && allowsLegacyClient(packState);
  }
  // Only the Mods tab (the client's own content) also opens while an offline host leaves
  // the requirement unchecked; syncing from the host and launch keep legacyContentAllowed().
  // Kept as a reactive value because a function called from the template is evaluated only
  // when the tab opens, and a client that opens on the Mods tab must follow the check once
  // it settles. A running check keeps the last answer, so a refresh never remounts the tab.
  let modsTabOpen = false;
  $: if (packState?.status !== 'loading') {
    modsTabOpen = activeClientKey === instanceKey
      && packState?.clientId === instance?.id && allowsLocalClientContent(packState);
  }
  function scopedLegacyContentInvoker() {
    const scope = getAsyncScope();
    return async (channel, ...args) => {
      if (!legacyContentAllowed() || !isCurrentAsyncScope(scope)) throw new Error('Use Matching client pack to review managed content.');
      const result = await window.electron.invoke(channel, ...args);
      if (!legacyContentAllowed() || !isCurrentAsyncScope(scope)) throw new Error('The client instance or requirement changed.');
      return result;
    };
  }
  function listenLauncher(channel, callback) {
    const handler = data => callback(data);
    window.electron.on(channel, handler);
    launcherListenerRemovers.push(() => window.electron.removeListener(channel, handler));
  }
  async function refreshLauncherStatus() {
    const scope = ownedLaunchScope, launchRequest = launchRequestSequence;
    if (scope === null || !isCurrentAsyncScope(scope) || launchStatus !== 'running') return;
    const clientPath = instance.path, request = ++launcherStatusRequestSequence;
    try {
      const status = await window.electron.invoke('minecraft-get-status');
      if (!isCurrentAsyncScope(scope) || ownedLaunchScope !== scope || launchRequest !== launchRequestSequence
        || request !== launcherStatusRequestSequence || launchStatus !== 'running') return;
      const pathKey = value => typeof value === 'string' ? value.replaceAll('\\', '/').replace(/\/+$/, '').toLowerCase() : null;
      if (!pathKey(clientPath) || pathKey(status?.clientPath) !== pathKey(clientPath)) return;
      if (status.isRunning === false && status.isLaunching === false) {
        launchStatus = 'ready'; isLaunching = false; ownedLaunchScope = null;
      }
    } catch { /* An inconclusive status read cannot settle an owned launch. */ }
  }
  function handlePackState(event) {
    if (event.detail?.clientId !== instance?.id) return;
    packState = event.detail;
    if (!legacyContentAllowed()) {
      clearPlayTabSyncSchedule(); clearAutoCompatibilitySchedule(); clearPostDownloadVerificationSchedule();
      pendingDownloadSourceSwitch = null; showCompatibilityDialog = false;
      modSyncStatus = null;
    } else {
      if (legacyHydrationKey !== activeClientKey) {
        legacyHydrationKey = activeClientKey;
        void loadAcknowledgedDependencies(true);
      }
      requestPlayTabSync({silentRefresh:true,delayMs:48});
    }
  }
  function activateClientInstance() {
    activeClientKey = instanceKey;
    invalidateAsyncScope();
    clearPlayTabSyncSchedule(); clearAutoCompatibilitySchedule(); clearPostDownloadVerificationSchedule();
    packState = null; serverInfo = null; requiredMods = []; modSyncStatus = null;
    legacyHydrationKey = ''; authStatus = 'unknown'; username = ''; authData = null;
    ownedLaunchScope=null; launchRequestSequence+=1; launcherStatusRequestSequence+=1;
    launchStatus='ready'; isLaunching=false; launchProgress={type:'',task:'',total:0};
    pendingDownloadSourceSwitch = null; showCompatibilityDialog = false;
    downloadStatus = 'ready'; clientSyncStatus = 'ready'; clientSyncInfo = null;
    assetsWork = {shaders:{missingItems:[],updates:[],removable:[],serverItems:[],localItems:[]},resourcepacks:{missingItems:[],updates:[],removable:[],serverItems:[],localItems:[]}};
    setConnectionStatus('disconnected'); clearAppVersions();
    void connectToServer();
  }
  
  // Create event dispatcher
  const dispatch = createEventDispatcher();
  $: if (packState?.status === 'unmanaged' && $clientState.versionChangeDetected && $clientState.activeTab === 'mods') {
    scheduleAutoCompatibilityCheck(120);
    clearVersionChangeDetected();
  }
  
  // Client state management handled by store
  let downloadStatus = 'ready';               // ready, downloading, completed, failed
  let clientSyncStatus = 'ready';            // ready, checking, needed, downloading, failed (for client files)
  let authStatus = 'unknown';                // unknown, checking, authenticated, offline, needs-auth
  let launchStatus = 'ready';               // ready, launching, running, error
  
  // Progress tracking
  let downloadProgress = 0;
  let downloadSpeed = '0 MB/s';
  let currentDownloadFile = '';  let fileProgress = 0;
  let clientDownloadProgress = { type: '', task: '', total: 0, current: 0 };
  let clientSyncInfo = null;
  let isChecking = false;
  let lastCheck = null;
  let pendingDownloadSourceSwitch = null;

  function getDownloadSourceLabel(source) {
    switch (source) {
      case 'server': return 'Server';
      case 'modrinth': return 'Modrinth';
      default: return 'alternate source';
    }
  }

  // Asset synchronization (shaders/resource packs)
  let isDownloadingAssets = false;
  let assetsWork = {
  shaders: { missingItems: [], updates: [], removable: [], serverItems: [], localItems: [] },
  resourcepacks: { missingItems: [], updates: [], removable: [], serverItems: [], localItems: [] }
  };
  // React to asset changes from Mods tab
  onMount(() => {
    let assetsChangedTimer = null;
    function onAssetsChanged() {
      // Recompute assets status for Play tab; debounce to avoid FS race
      if (assetsChangedTimer) clearTimeout(assetsChangedTimer);
      assetsChangedTimer = setTimeout(() => {
        checkAssetSynchronization();
      }, 150);
    }
    window.addEventListener('assets-changed', onAssetsChanged);
    return () => window.removeEventListener('assets-changed', onAssetsChanged);
  });
  
  // Server information
  let serverInfo = null;
  let requiredMods = [];  let modSyncStatus = null;
  // Sync local modSyncStatus with the shared store
  $: if (modSyncStatus !== null) {
    modSyncStatusStore.set(modSyncStatus);
  }
  
  // Cache for mod versions to prevent excessive API calls
  let modVersionsCache = new SvelteMap();
  let cacheTimestamp = 0;
  const CACHE_DURATION = 5 * 60 * 1000; // 5 minutes
  
  // Authentication information
  let authData = null;
  let username = '';

  function hasClientIdentity() {
    return authStatus === 'authenticated' || authStatus === 'offline';
  }

  function selectOfflineProfile(name) {
    if (isLaunching || launchStatus === 'running' || launchStatus === 'launching') return;
    if (typeof name !== 'string' || !/^[A-Za-z0-9_]{3,16}$/.test(name)) {
      errorMessage.set('Offline usernames need 3–16 letters, numbers or underscores.');
      return;
    }
    // Retire pending Microsoft callbacks without changing saved account data.
    authRequestSequence += 1;
    authStatus = 'offline';
    username = name;
    authData = null;
    errorMessage.set('');
    try { localStorage.setItem('minecraft-offline-username', name); } catch {}
    requestPlayTabSync({ silentRefresh: true, delayMs: 24 });
  }
  
  // Launch progress
  let launchProgress = { type: '', task: '', total: 0 };
  
  // Connection check interval
  let connectionCheckInterval;
  let statusCheckInterval;
  let visibilityListenerAdded = false;
  let visibilityChangeHandler = null;
  let lastQuickStatusCheck = 0;
  let connectionFailureCount = 0;
  let asyncScopeVersion = 0;
  let serverInfoRequestSequence = 0;
  let authRequestSequence = 0;
  let activeFetchControllers = new Set();
  let playTabSyncTimer = null;
  let playTabSyncRunning = false;
  let playTabSyncQueued = false;
  let playTabSyncDeferredUntilAuth = false;
  let pendingPlayTabSync = {
    silentRefresh: true,
    includeCompatibilityScan: false,
    scope: 0
  };
  let autoCompatibilityTimer = null;
  let postDownloadVerificationTimer = null;
  let lastAutoCompatibilityCheckKey = '';
  
  // Active tab tracking
  const tabs = ['play', 'mods', 'settings'];
  
  // Settings
  let deleteFiles = false;
  let showDeleteConfirmation = false;
  // Track download states more precisely
  let isDownloadingClient = false;
  let isDownloadingMods = false;
  let isCheckingSync = false;

  
  // Acknowledged dependencies tracking comes from the shared store
  const ACK_DEPS_RELOAD_INTERVAL = 30000; // Refresh acknowledged deps at most every 30s
  let lastAckDepsLoad = 0;
  
  // Memory/RAM settings - moved to PlayTab.svelte for proper persistence
  
  // Launch progress tracking
  let isLaunching = false;
    // Console spam reduction variables
  let previousServerInfo = null;
  let lastSyncKey = null;
    // Client mod version check throttling
  let lastVersionCheckTime = 0;
  let isVersionCheckRunning = false; // Prevent concurrent version checks
  const VERSION_CHECK_COOLDOWN = 5000; // 5 second cooldown between checks
  // Client mod compatibility dialog state
  let showCompatibilityDialog = false;
  let compatibilityReport = null;
  function handleCompatibilityReportEvent(data) {
    const report = data?.report ?? data;
    if (!report) return;

    compatibilityReport = report;
    const hasIssues =
      report.hasIncompatible ||
      report.hasUpdatable ||
      (Array.isArray(report.incompatible) && report.incompatible.length > 0) ||
      (Array.isArray(report.needsUpdate) && report.needsUpdate.length > 0);

    if (hasIssues) {
      showCompatibilityDialog = true;
    }
  }
  // Download progress tracking
  // Computed property to filter out already acknowledged mods from acknowledgments
  $: filteredAcknowledgments = (() => {
    if (!modSyncStatus?.acknowledgments) return [];

    const filtered = modSyncStatus.acknowledgments.filter(ack =>
      !$acknowledgedDeps.has(ack.fileName.toLowerCase())
    );
    
    return filtered;  })();

  // Function to load acknowledged dependencies from persistent storage
  async function loadAcknowledgedDependencies(force = false) {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path) return;
    const now = Date.now();
    if (!force && now - lastAckDepsLoad < ACK_DEPS_RELOAD_INTERVAL) return;
    
    try {
      const result = await invokeLegacyContent('load-expected-mod-state', {
        clientPath: instance.path
      });
      if (result.success) {
        const persisted = [...(result.requiredMods || []), ...(result.optionalMods || []), ...(result.expectedMods || [])];
        serverManagedFiles.set(new SvelteSet(persisted.map(file => file.toLowerCase())));
      }
      
      if (result.success && result.acknowledgedDeps && Array.isArray(result.acknowledgedDeps)) {
        // Set acknowledged deps from persistent storage
        acknowledgedDeps.update(() => {
          const newSet = new SvelteSet();
          result.acknowledgedDeps.forEach(dep => {
            if (dep && typeof dep === 'string') {
            newSet.add(dep.toLowerCase());
            }
          });
          return newSet;
        });
      } else {
      }
    } catch (error) {
    } finally {
      lastAckDepsLoad = now;
    }
  }

  // Connect to the Management Server (port 8080)
  async function connectToServer({ backgroundRetry = false, forceRegistration = false } = {}) {
    const scope = getAsyncScope();
    logger.info('Connecting to management server', {
      category: 'ui',
      data: {
        component: 'ClientInterface',
        function: 'connectToServer',
        serverIp: instance?.serverIp,
        serverPort: instance?.serverPort,
        hasInstance: !!instance
      }
    });
    
    if (!instance || !instance.serverIp || !instance.serverPort) {
      logger.warn('Cannot connect - missing server configuration', {
        category: 'ui',
        data: {
          component: 'ClientInterface',
          function: 'connectToServer',
          hasInstance: !!instance,
          hasServerIp: !!(instance?.serverIp),
          hasServerPort: !!(instance?.serverPort)
        }
      });
      if (isCurrentAsyncScope(scope)) {
        setConnectionStatus('disconnected');
        clearAppVersions();
      }
      return;
    }

    if (!backgroundRetry || get(clientState).connectionStatus !== 'connected') {
      setConnectionStatus('connecting');
    }
    
    try {
      const managementUrl = resolveManagementUrl(instance, '/api/test');
      
      const response = await fetchWithScope(managementUrl, {
        method: 'GET',
        headers: {
          'Content-Type': 'application/json'
        },
        redirect: 'error'
      }, 5000, scope);
      if (!isCurrentAsyncScope(scope)) return;
        if (!response.ok) {
        throw new Error(`Management server responded with ${response.status}`);
      }

      const testData = await response.json();
      if (!isCurrentAsyncScope(scope)) return;
      if (testData.success) {
        markConnectionHealthy();
        setConnectionStatus('connected');
        
        // The first protected request validates the mounted session and only
        // registers again after an authorization rejection or explicit reconnect.
        await checkAppVersionCompatibility(scope, { forceRegistration });
        if (!isCurrentAsyncScope(scope)) return;
        
        await checkAuthentication(scope);
        if (!isCurrentAsyncScope(scope)) return;
        
        // Check server status and get server info after auth is known so the
        // login UI can settle before any heavy sync work is queued.
        await checkServerStatus(false, scope);
        
      } else {
        throw new Error('Management server returned unsuccessful response');
      }
    } catch (err) {
      if (err?.stale || !isCurrentAsyncScope(scope)) {
        return;
      }

      const shouldDisconnect = shouldSurfaceDisconnectedState(backgroundRetry);
      if (shouldDisconnect) {
        setConnectionStatus('disconnected');
        clearAppVersions();
      }
      setManagementServerStatus('unknown');
      setMinecraftServerStatus('unknown');
    }
  }
  
  // Check app version compatibility between client and server
  async function checkAppVersionCompatibility(scope = getAsyncScope(), { forceRegistration = false } = {}) {
    try {
      if (!isCurrentAsyncScope(scope)) return;
      // Get client app version
      const clientVersionResult = await window.electron.invoke('get-current-version');
      if (!isCurrentAsyncScope(scope)) return;
      const clientVersion = clientVersionResult?.success ? clientVersionResult.version : '1.0.0';

      // Get server app version
      const response = await fetchManagementRead('/api/app/version', 5000, scope, { forceRegistration });
      if (!isCurrentAsyncScope(scope)) return;

      if (response.ok) {
        const versionData = response.data;
        if (!isCurrentAsyncScope(scope)) return;
        if (versionData.success) {
          const serverVersion = versionData.appVersion || versionData.version;
          
          // Update version compatibility status
          setAppVersions(clientVersion, serverVersion);
        } else {
          // Server didn't provide version info, assume compatible
          setAppVersions(clientVersion, clientVersion);
        }
      } else {
        // Server doesn't support version endpoint, assume compatible
        setAppVersions(clientVersion, clientVersion);
      }
    } catch (err) {
      if (err?.stale || !isCurrentAsyncScope(scope)) return;
      clearAppVersions();
    }
  }


  // Check both management server and minecraft server status
  async function checkServerStatus(silentRefresh = false, scope = getAsyncScope()) {
    if (!isCurrentAsyncScope(scope)) return;
    if ($clientState.connectionStatus !== 'connected') {
      setManagementServerStatus('unknown');
      setMinecraftServerStatus('unknown');
      return;
    }
    
    // Only show loading state for manual refreshes, not background checks
    if (!silentRefresh) {
      isChecking = true;
    }
    
    try {
      // Check management server status
      const managementUrl = resolveManagementUrl(instance, '/api/test');
      const managementResponse = await fetchWithScope(managementUrl, {
        method: 'GET',
        redirect: 'error'
      }, 3000, scope);
      if (!isCurrentAsyncScope(scope)) return;
      
      if (managementResponse.ok) {
        markConnectionHealthy();
        setManagementServerStatus('running');
        
        // Get server info to check minecraft server status
        await getServerInfo(silentRefresh, scope);
      } else {
        throw new Error('Management server not responding');
      }
      
      lastCheck = new Date();
    } catch (err) {
      if (err?.stale || !isCurrentAsyncScope(scope)) {
        return;
      }
      setManagementServerStatus('unknown');
      setMinecraftServerStatus('unknown');
      if (shouldSurfaceDisconnectedState(silentRefresh)) {
        setConnectionStatus('disconnected');
      } else {
        setTimeout(() => {
          if (isCurrentAsyncScope(scope) && get(clientState).connectionStatus === 'connected') {
            connectToServer({ backgroundRetry: true });
          }
        }, 800);
      }
    }
    
    if (!silentRefresh) {
      isChecking = false;
    }
  }
    // Get server information including Minecraft version and required mods
  async function getServerInfo(silentRefresh = false, scope = getAsyncScope()) {
    const request = ++serverInfoRequestSequence;
    const current = () => isCurrentAsyncScope(scope) && request === serverInfoRequestSequence;
    try {
      if (!current()) return;
      const response = await fetchManagementRead('/api/server/info', 5000, scope, { isCurrent: current });
      
      if (response.ok) {        const nextServerInfo = response.data;
        if (!current()) return;
        serverInfo = nextServerInfo;
        if (serverInfo.success) {
          markConnectionHealthy();
          setMinecraftServerStatus(serverInfo.minecraftServerStatus || 'unknown');
          await matchingPackPanel?.checkRequirement();
          if (!current() || !legacyContentAllowed()) return;
          requiredMods = serverInfo.requiredMods || [];
          
          // Track Minecraft version changes for client mod compatibility
          setMinecraftVersion(serverInfo.minecraftVersion);
          
          // **FIX**: Also fetch complete mod list from server to get optional mods info
          try {
            const modsResponse = await fetchManagementRead('/api/mods/list', 5000, scope, { isCurrent: current });
              if (!current()) return;
              if (modsResponse.ok) {
              const modsData = modsResponse.data;              if (!current()) return; if (modsData.success) {                // Only set serverInfo.allClientMods if it doesn't already exist with proper data
                // (ClientModManager sets it with required property, we don't want to overwrite that)
                if (!serverInfo.allClientMods || serverInfo.allClientMods.length === 0 || 
                    !serverInfo.allClientMods.some(mod => mod.hasOwnProperty('required'))) {
                  
                  const serverClientMods = modsData.mods.client || [];
                  
                  // Add any previously acknowledged mods that might not be in server's list anymore
                  const acknowledgedModNames = Array.from($acknowledgedDeps);
                  const mergedClientMods = [...serverClientMods];
                  
                  // For each acknowledged mod, ensure it's in the client mods list
                  for (const acknowledgedMod of acknowledgedModNames) {
                    const exists = mergedClientMods.some(mod => 
                      (mod.fileName || mod.name || '').toLowerCase() === acknowledgedMod.toLowerCase()
                    );
                    if (!exists) {
                      // Add the acknowledged mod as a client-downloaded mod
                      mergedClientMods.push({
                        fileName: acknowledgedMod,
                        name: acknowledgedMod.replace('.jar', ''),
                        required: false, // It's no longer required by server
                        clientDownloaded: true // Mark as client downloaded
                      });
                    }
                  }
                   serverInfo.allClientMods = mergedClientMods;
                }
              }
            }
          } catch (modsErr) {
          }

            serverManagedFiles.update((current) => {
              const next = new SvelteSet(current);
              for (const mod of requiredMods || []) {
                if (mod?.fileName) {
                  next.add(mod.fileName.toLowerCase());
                }
              }
              for (const mod of serverInfo?.allClientMods || []) {
                if (mod?.fileName) {
                  next.add(mod.fileName.toLowerCase());
                }
              }
              return next;
            });

            // Track server info changes for UI updates only (no console spam)
            if (!previousServerInfo || 
                previousServerInfo.minecraftVersion !== serverInfo.minecraftVersion || 
                (previousServerInfo.requiredMods?.length || 0) !== requiredMods.length) {
              previousServerInfo = { minecraftVersion: serverInfo.minecraftVersion, requiredMods };
            }

            requestPlayTabSync({
              silentRefresh,
              delayMs: silentRefresh ? 16 : 48,
              scope
            });
        }
      }
    } catch (err) {
      if (err?.stale || !current()) {
        return;
      }
      setMinecraftServerStatus('unknown');
    }
  }
  // Asset synchronization checks (shaders/resource packs)
  async function checkAssetSynchronization() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const scope = getAsyncScope();
    const current = () => isCurrentAsyncScope(scope) && legacyContentAllowed();
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path || !$clientState.connectionStatus || $clientState.connectionStatus !== 'connected') return;
    try {
      // Fetch server items
      const [srvShadersRes, srvRpsRes] = await Promise.all([
        fetchManagementRead('/api/assets/list/shaderpacks', 10000, scope).catch(() => null),
        fetchManagementRead('/api/assets/list/resourcepacks', 10000, scope).catch(() => null)
      ]);
      if (!current()) return;
      const srvShaders = srvShadersRes && srvShadersRes.ok ? srvShadersRes.data : null;
      const srvRps = srvRpsRes && srvRpsRes.ok ? srvRpsRes.data : null;
      if (!current()) return;
      const shaderListLoaded = !!srvShaders?.success;
      const resourcePackListLoaded = !!srvRps?.success;
      const previousShaderItems = assetsWork?.shaders?.serverItems || [];
      const previousResourcePackItems = assetsWork?.resourcepacks?.serverItems || [];
      const serverShaderItems = shaderListLoaded ? (srvShaders.items || []) : previousShaderItems;
      const serverResourcePackItems = resourcePackListLoaded ? (srvRps.items || []) : previousResourcePackItems;

      // Fetch local items
      const [localShaders, localRps] = await Promise.all([
        invokeLegacyContent('list-client-assets', { clientPath: instance.path, type: 'shaderpacks' }).catch(() => ({})),
        invokeLegacyContent('list-client-assets', { clientPath: instance.path, type: 'resourcepacks' }).catch(() => ({}))
      ]);
      if (!current()) return;
  const shaderAssets = localShaders?.success ? (localShaders.items || []) : [];
  const resourcePackAssets = localRps?.success ? (localRps.items || []) : [];

      // Compute missing, updates and removable
  const baseName = (fn) => (fn || '').toLowerCase().split(/[\\\/]/).pop();
  const shaderInstalledSet = new Set(shaderAssets.map(a => baseName(a.fileName)));
  const rpInstalledSet = new Set(resourcePackAssets.map(a => baseName(a.fileName)));
  const serverShaderSet = new Set(serverShaderItems.map(it => baseName(it.fileName)));
  const serverRpSet = new Set(serverResourcePackItems.map(it => baseName(it.fileName)));

  const missingShaders = serverShaderItems.filter(it => !shaderInstalledSet.has(baseName(it.fileName)));
  const missingRps = serverResourcePackItems.filter(it => !rpInstalledSet.has(baseName(it.fileName)));

      // Build quick lookup maps for local items by base filename
      const shaderLocalByBase = new Map(shaderAssets.map(a => [baseName(a.fileName), a]));
      const rpLocalByBase = new Map(resourcePackAssets.map(a => [baseName(a.fileName), a]));

      // Determine updates where the item exists locally but differs by version/checksum
      const shaderUpdates = serverShaderItems.filter((srv) => {
        const key = baseName(srv.fileName);
        const loc = shaderLocalByBase.get(key);
        if (!loc) return false; // handled by missing
        const srvV = srv.versionNumber;
        const locV = loc.versionNumber;
        const srvC = srv.checksum;
        const locC = loc.checksum;
        // Prefer version comparison; fall back to checksum; also update when local unknown but server has version
        return (srvV && locV && srvV !== locV) || (srvC && locC && srvC !== locC) || (srvV && !locV);
      });

      const rpUpdates = serverResourcePackItems.filter((srv) => {
        const key = baseName(srv.fileName);
        const loc = rpLocalByBase.get(key);
        if (!loc) return false;
        const srvV = srv.versionNumber;
        const locV = loc.versionNumber;
        const srvC = srv.checksum;
        const locC = loc.checksum;
        return (srvV && locV && srvV !== locV) || (srvC && locC && srvC !== locC) || (srvV && !locV);
      });

      // Removals: local items with source === 'server' that are no longer on server lists
  const removableShaders = shaderListLoaded
    ? shaderAssets.filter(a => (a.source === 'server') && !serverShaderSet.has(baseName(a.fileName)))
    : [];
  const removableRps = resourcePackListLoaded
    ? resourcePackAssets.filter(a => (a.source === 'server') && !serverRpSet.has(baseName(a.fileName)))
    : [];

      assetsWork = {
        shaders: { missingItems: missingShaders, updates: shaderUpdates, removable: removableShaders, serverItems: serverShaderItems, localItems: shaderAssets },
        resourcepacks: { missingItems: missingRps, updates: rpUpdates, removable: removableRps, serverItems: serverResourcePackItems, localItems: resourcePackAssets }
      };
    } catch (err) {
      // Silent
    }
  }

  async function downloadMissingShaders() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path) return;
    const items = assetsWork.shaders.missingItems || [];
    if (!items.length) return;
    try {
      isDownloadingAssets = true;
      await invokeLegacyContent('minecraft-download-assets', {
        clientPath: instance.path,
        type: 'shaderpacks',
        requiredItems: items,
      });
  await checkAssetSynchronization();
      successMessage.set(`Downloaded ${items.length} shader${items.length > 1 ? 's' : ''}`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      errorMessage.set('Failed to download shaders: ' + (err?.message || 'Unknown error'));
      setTimeout(() => errorMessage.set(''), 5000);
    } finally {
      isDownloadingAssets = false;
    }
  }

  async function updateOutdatedShaders() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path) return;
    const items = assetsWork.shaders.updates || [];
    if (!items.length) return;
    try {
      isDownloadingAssets = true;
      await invokeLegacyContent('minecraft-download-assets', {
        clientPath: instance.path,
        type: 'shaderpacks',
        requiredItems: items,
      });
      await checkAssetSynchronization();
      const n = items.length;
      successMessage.set(`Updated ${n} shader${n > 1 ? 's' : ''}`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      errorMessage.set('Failed to update shaders: ' + (err?.message || 'Unknown error'));
      setTimeout(() => errorMessage.set(''), 5000);
    } finally {
      isDownloadingAssets = false;
    }
  }

  async function downloadMissingResourcePacks() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path) return;
    const items = assetsWork.resourcepacks.missingItems || [];
    if (!items.length) return;
    try {
      isDownloadingAssets = true;
      await invokeLegacyContent('minecraft-download-assets', {
        clientPath: instance.path,
        type: 'resourcepacks',
        requiredItems: items,
      });
  await checkAssetSynchronization();
      successMessage.set(`Downloaded ${items.length} resource pack${items.length > 1 ? 's' : ''}`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      errorMessage.set('Failed to download resource packs: ' + (err?.message || 'Unknown error'));
      setTimeout(() => errorMessage.set(''), 5000);
    } finally {
      isDownloadingAssets = false;
    }
  }

  async function updateOutdatedResourcePacks() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path) return;
    const items = assetsWork.resourcepacks.updates || [];
    if (!items.length) return;
    try {
      isDownloadingAssets = true;
      await invokeLegacyContent('minecraft-download-assets', {
        clientPath: instance.path,
        type: 'resourcepacks',
        requiredItems: items,
      });
      await checkAssetSynchronization();
      const n = items.length;
      successMessage.set(`Updated ${n} resource pack${n > 1 ? 's' : ''}`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      errorMessage.set('Failed to update resource packs: ' + (err?.message || 'Unknown error'));
      setTimeout(() => errorMessage.set(''), 5000);
    } finally {
      isDownloadingAssets = false;
    }
  }
  async function removeRemovableShaders() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path) return;
    const items = assetsWork.shaders.removable || [];
    if (!items.length) return;
    try {
      isDownloadingAssets = true;
      for (const it of items) {
        await invokeLegacyContent('delete-client-asset', { clientPath: instance.path, type: 'shaderpacks', fileName: it.fileName });
      }
  await checkAssetSynchronization();
      successMessage.set(`Removed ${items.length} shader${items.length > 1 ? 's' : ''}`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      errorMessage.set('Failed to remove shaders: ' + (err?.message || 'Unknown error'));
      setTimeout(() => errorMessage.set(''), 5000);
    } finally {
      isDownloadingAssets = false;
    }
  }

  async function removeRemovableResourcePacks() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance?.path) return;
    const items = assetsWork.resourcepacks.removable || [];
    if (!items.length) return;
    try {
      isDownloadingAssets = true;
      for (const it of items) {
        await invokeLegacyContent('delete-client-asset', { clientPath: instance.path, type: 'resourcepacks', fileName: it.fileName });
      }
  await checkAssetSynchronization();
      successMessage.set(`Removed ${items.length} resource pack${items.length > 1 ? 's' : ''}`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      errorMessage.set('Failed to remove resource packs: ' + (err?.message || 'Unknown error'));
      setTimeout(() => errorMessage.set(''), 5000);
    } finally {
      isDownloadingAssets = false;
    }
  }
  // Check client downloaded mods for compatibility with new Minecraft version
  async function checkClientModVersionCompatibility(skipThrottle = false) {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!instance.path || !serverInfo?.minecraftVersion) {
      return;
    }

    // Prevent concurrent execution
    if (isVersionCheckRunning) {
      return;
    }
    
    isVersionCheckRunning = true;
    
    try {      // Throttle version checks to prevent excessive calls (unless skipThrottle is true)
      if (!skipThrottle) {        const now = Date.now();
        if (now - lastVersionCheckTime < VERSION_CHECK_COOLDOWN) {
          isVersionCheckRunning = false;
          return;
        }
        lastVersionCheckTime = now;
      } else {
        // Update timestamp even when skipping throttle to maintain proper timing
        lastVersionCheckTime = Date.now();
      }
      // Clear cache if it's too old
      const now = Date.now();
      if (now - cacheTimestamp > CACHE_DURATION) {
        modVersionsCache.clear();
        cacheTimestamp = now;
      }
      const result = await invokeLegacyContent('get-client-installed-mod-info', instance.path);
        if (!result || result.length === 0) {
        // No client mods installed
        setClientModVersionUpdates(null);
        isVersionCheckRunning = false;
        return;
      }      // Filter out server-managed mods to avoid duplicates
      const managedFiles = get(serverManagedFiles);
      
      // Also check against server's required mods and allClientMods as additional filter
      const serverModFileNames = new SvelteSet();
      if (requiredMods && requiredMods.length > 0) {
        requiredMods.forEach(mod => {
          if (mod.fileName) {
            serverModFileNames.add(mod.fileName.toLowerCase());
          }
        });
      }
      if (serverInfo?.allClientMods && serverInfo.allClientMods.length > 0) {
        serverInfo.allClientMods.forEach(mod => {
          if (mod.fileName) {
            serverModFileNames.add(mod.fileName.toLowerCase());
          }
        });
      }      const clientOnlyMods = result.filter(mod => {
        const fileName = mod.fileName.toLowerCase();
        const isServerManaged = managedFiles.has(fileName) || serverModFileNames.has(fileName);
        return !isServerManaged;
      });
        if (clientOnlyMods.length === 0) {
        // No client-only mods to update
        setClientModVersionUpdates(null);
        isVersionCheckRunning = false;
        return;
      }
      
      const updates = [];
      const disables = [];
      const compatible = [];
      
      for (const mod of clientOnlyMods) {
        if (!mod.projectId) {
          // No project ID, can't check for updates - be conservative and suggest manual check
          compatible.push({
            name: mod.name || mod.fileName,
            fileName: mod.fileName,
            currentVersion: mod.versionNumber || 'Unknown',
            status: 'unknown',
            reason: 'No project ID - manual verification recommended'
          });
          continue;
        }
          try {          // Check for mod versions compatible with the new MC version (with caching)
          let versions;
          if (modVersionsCache.has(mod.projectId)) {
            versions = modVersionsCache.get(mod.projectId);
          } else {
            versions = await invokeLegacyContent('get-mod-versions', {
              modId: mod.projectId,
              source: 'modrinth'
            });
            // Cache the result
            if (versions && versions.length > 0) {
              modVersionsCache.set(mod.projectId, versions);
            }
          }
          
          if (versions && versions.length > 0) {
            const requiredLoader = serverInfo?.loaderType && serverInfo.loaderType !== 'vanilla'
              ? serverInfo.loaderType
              : null;
            // Filter versions compatible with target MC version
            const compatibleVersions = versions.filter(v => 
              v.gameVersions && v.gameVersions.includes(serverInfo.minecraftVersion) &&
              (!requiredLoader || !v.loaders || v.loaders.includes(requiredLoader))
            );
              if (compatibleVersions.length > 0) {
              // Sort by date to get the latest
              compatibleVersions.sort((a, b) => new Date(b.datePublished).getTime() - new Date(a.datePublished).getTime());
              const latestVersion = compatibleVersions[0];              // Check if current mod version is compatible with target MC version
              // First, try to use backend-extracted Minecraft version from the actual mod file
              let currentVersionSupportsTarget = false;
                // Check if the mod has minecraftVersion from backend metadata (most reliable)
              if (mod.minecraftVersion) {
                currentVersionSupportsTarget = checkMinecraftVersionCompatibility(mod.minecraftVersion, serverInfo.minecraftVersion);
              }
                // Fallback to Modrinth API data if backend metadata unavailable
              if (!currentVersionSupportsTarget && !mod.minecraftVersion) {
                const currentVersionInList = versions.find(v => v.versionNumber === mod.versionNumber);
                currentVersionSupportsTarget = currentVersionInList && 
                  currentVersionInList.gameVersions && 
                  currentVersionInList.gameVersions.includes(serverInfo.minecraftVersion);
              }

              // Check for updates in two scenarios:
              // 1. Current version is NOT compatible with target MC version (incompatible -> needs update)
              // 2. Current version IS compatible but there's a newer version specifically for target MC (upgrade available)
              if (!currentVersionSupportsTarget) {                
                // First try to find the same version number that supports the target MC version
                const sameVersionCompatible = compatibleVersions.find(v => v.versionNumber === mod.versionNumber);
                
                if (sameVersionCompatible) {
                  // Same version number exists that supports target MC - suggest "update" to that
                  updates.push({
                    name: mod.name || mod.fileName,
                    fileName: mod.fileName,
                    currentVersion: mod.versionNumber || 'Unknown',
                    newVersion: sameVersionCompatible.versionNumber,
                    projectId: mod.projectId,
                    versionId: sameVersionCompatible.id,
                    status: 'update_available',
                    reason: `Current version not compatible with Minecraft ${serverInfo.minecraftVersion}`
                  });                } else {
                  // No same version found, check if there's a different compatible version
                  if (latestVersion.versionNumber !== mod.versionNumber) {
                    // Always suggest the latest compatible version for incompatible mods
                    // (we don't need to check dates here since the current version is incompatible)
                    updates.push({
                      name: mod.name || mod.fileName,
                      fileName: mod.fileName,
                      currentVersion: mod.versionNumber || 'Unknown',
                      newVersion: latestVersion.versionNumber,
                      projectId: mod.projectId,
                      versionId: latestVersion.id,
                      status: 'update_available',
                      reason: `Current version not compatible with Minecraft ${serverInfo.minecraftVersion}`
                    });
                  } else {
                    disables.push({
                      name: mod.name || mod.fileName,
                      fileName: mod.fileName,
                      currentVersion: mod.versionNumber || 'Unknown',
                      status: 'incompatible',
                      reason: `No compatible version found for Minecraft ${serverInfo.minecraftVersion}`
                    });
                  }                }              } else {
                // Current version IS compatible - check if there's a newer or more specific version for target MC
                
                // Check if there's a version specifically built for the target MC version
                // even if it has the same version number
                const targetMCSpecificVersion = compatibleVersions.find(v => 
                  v.gameVersions && v.gameVersions.length === 1 && v.gameVersions[0] === serverInfo.minecraftVersion
                );
                
                if (targetMCSpecificVersion && targetMCSpecificVersion.versionNumber === mod.versionNumber) {
                  // There's a version with same number but specifically for target MC - check if it's different from current
                  const currentVersionInList = versions.find(v => v.versionNumber === mod.versionNumber);
                  // Also check if the mod's backend minecraft version supports the target (indicating it's already compatible)
                  const modSupportsTargetMC = mod.minecraftVersion && checkMinecraftVersionCompatibility(mod.minecraftVersion, serverInfo.minecraftVersion);
                  const modIsTargetMCSpecific = mod.minecraftVersion === serverInfo.minecraftVersion || 
                    (mod.minecraftVersion && mod.minecraftVersion.includes(serverInfo.minecraftVersion));
                  
                  // Enhanced check: If mod already supports target MC properly OR if the current version is already the target-specific version
                  const isCurrentVersionAlreadyTargetSpecific = currentVersionInList && 
                    (currentVersionInList.id === targetMCSpecificVersion.id || 
                     (currentVersionInList.gameVersions && currentVersionInList.gameVersions.includes(serverInfo.minecraftVersion)));
                    if (modSupportsTargetMC || modIsTargetMCSpecific || isCurrentVersionAlreadyTargetSpecific) {
                    compatible.push({
                      name: mod.name || mod.fileName,
                      fileName: mod.fileName,
                      currentVersion: mod.versionNumber || 'Unknown',
                      status: 'compatible'
                    });
                  } else if (currentVersionInList && targetMCSpecificVersion.id !== currentVersionInList.id) {
                    updates.push({
                      name: mod.name || mod.fileName,
                      fileName: mod.fileName,
                      currentVersion: mod.versionNumber || 'Unknown',
                      newVersion: targetMCSpecificVersion.versionNumber,
                      projectId: mod.projectId,
                      versionId: targetMCSpecificVersion.id,
                      status: 'update_available',                      reason: `Version optimized for Minecraft ${serverInfo.minecraftVersion}`
                    });
                  } else {
                    compatible.push({
                      name: mod.name || mod.fileName,
                      fileName: mod.fileName,
                      currentVersion: mod.versionNumber || 'Unknown',
                      status: 'compatible'
                    });
                  }
                } else if (latestVersion.versionNumber !== mod.versionNumber) {
                  // Different version number - check if there's a genuinely newer version available
                  const currentVersionInList = versions.find(v => v.versionNumber === mod.versionNumber);
                  
                  if (!currentVersionInList) {                    // Current version not found in API - try to find equivalent version with different format
                    // Handle cases like "0.14.6+mc1.21.3" vs "mc1.21.3-0.14.6-fabric"
                    
                    const equivalentVersion = versions.find(v => {
                      // Extract version numbers from both strings for comparison
                      const currentVersionNums = mod.versionNumber.match(/\d+\.\d+\.\d+/g) || [];
                      const currentMcVersion = mod.versionNumber.match(/(?:mc)?1\.21\.\d+/g) || [];
                      
                      const apiVersionNums = v.versionNumber.match(/\d+\.\d+\.\d+/g) || [];
                      const apiMcVersion = v.versionNumber.match(/(?:mc)?1\.21\.\d+/g) || [];
                      
                      // Check if they contain the same version numbers and MC version
                      const sameVersionNum = currentVersionNums.length > 0 && apiVersionNums.length > 0 && 
                        currentVersionNums.some(cv => apiVersionNums.some(av => cv === av));
                      const sameMcVersion = currentMcVersion.length > 0 && apiMcVersion.length > 0 &&
                        currentMcVersion.some(cv => apiMcVersion.some(av => cv.replace(/^mc/, '') === av.replace(/^mc/, '')));
                      
                      return sameVersionNum && sameMcVersion;
                    });
                      if (equivalentVersion) {
                      // Check if this equivalent version is the latest
                      if (equivalentVersion.id === latestVersion.id) {
                        compatible.push({
                          name: mod.name || mod.fileName,
                          fileName: mod.fileName,
                          currentVersion: mod.versionNumber || 'Unknown',
                          status: 'compatible'
                        });
                      } else {
                        // Compare dates
                        const latestVersionDate = new Date(latestVersion.datePublished);
                        const currentVersionDate = new Date(equivalentVersion.datePublished);
                        
                        if (latestVersionDate > currentVersionDate) {
                          updates.push({
                            name: mod.name || mod.fileName,
                            fileName: mod.fileName,
                            currentVersion: mod.versionNumber || 'Unknown',
                            newVersion: latestVersion.versionNumber,
                            projectId: mod.projectId,
                            versionId: latestVersion.id,
                            status: 'update_available',
                            reason: `Newer version available for Minecraft ${serverInfo.minecraftVersion}`
                          });
                        } else {
                          compatible.push({
                            name: mod.name || mod.fileName,
                            fileName: mod.fileName,
                            currentVersion: mod.versionNumber || 'Unknown',
                            status: 'compatible'
                          });
                        }
                      }                    } else {
                      // Current version not found in API - suggest latest compatible version
                      updates.push({
                        name: mod.name || mod.fileName,
                        fileName: mod.fileName,
                        currentVersion: mod.versionNumber || 'Unknown',
                        newVersion: latestVersion.versionNumber,
                        projectId: mod.projectId,
                        versionId: latestVersion.id,
                        status: 'update_available',
                        reason: `Newer version available for Minecraft ${serverInfo.minecraftVersion}`
                      });
                    }                  } else {
                    // Compare dates to determine if it's actually newer
                    const latestVersionDate = new Date(latestVersion.datePublished);
                    const currentVersionDate = new Date(currentVersionInList.datePublished);
                    
                    if (latestVersionDate > currentVersionDate) {
                      updates.push({
                        name: mod.name || mod.fileName,
                        fileName: mod.fileName,
                        currentVersion: mod.versionNumber || 'Unknown',
                        newVersion: latestVersion.versionNumber,
                        projectId: mod.projectId,
                        versionId: latestVersion.id,
                        status: 'update_available',
                        reason: `Newer version available for Minecraft ${serverInfo.minecraftVersion}`
                      });
                    } else {
                      // Current version is newer or same date - mark as compatible
                      compatible.push({
                        name: mod.name || mod.fileName,
                        fileName: mod.fileName,
                        currentVersion: mod.versionNumber || 'Unknown',
                        status: 'compatible'
                      });
                    }
                  }} else {
                  // Same version number and no target-specific version found
                  compatible.push({
                    name: mod.name || mod.fileName,
                    fileName: mod.fileName,
                    currentVersion: mod.versionNumber || 'Unknown',
                    status: 'compatible'
                  });
                }
              }
            } else {
              // No compatible versions found for target MC version
              disables.push({
                name: mod.name || mod.fileName,
                fileName: mod.fileName,
                currentVersion: mod.versionNumber || 'Unknown',
                status: 'incompatible',
                reason: `No compatible version found for Minecraft ${serverInfo.minecraftVersion}`
              });
            }
          } else {
            // No versions found at all from API
            disables.push({
              name: mod.name || mod.fileName,
              fileName: mod.fileName,
              currentVersion: mod.versionNumber || 'Unknown',
              status: 'incompatible',
              reason: 'No version information available from mod repository'
            });
          }
        } catch (error) {
          const message = (error?.message || '').toLowerCase();
          const modrinthMissing = message.includes('mod not found on modrinth') || message.includes('project not found on modrinth');
          const apiUnavailable = message.includes('api request failed') || message.includes('network') || message.includes('fetch failed') || message.includes('timeout') || message.includes('econn') || message.includes('connect') || message.includes('dns');

          if (modrinthMissing || apiUnavailable) {
            // Non-blocking: the mod isn't on Modrinth or the API was unreachable, so skip forcing an update
            compatible.push({
              name: mod.name || mod.fileName,
              fileName: mod.fileName,
              currentVersion: mod.versionNumber || 'Unknown',
              status: 'unverified',
              reason: modrinthMissing
                ? 'Not on Modrinth - skipping automatic update checks'
                : 'Modrinth unavailable - skipping automatic update checks',
              nonBlocking: true
            });
          } else {
            disables.push({
              name: mod.name || mod.fileName,
              fileName: mod.fileName,
              currentVersion: mod.versionNumber || 'Unknown',
              status: 'incompatible',
              reason: 'Could not verify compatibility - disabled for safety. Manual check recommended.',
              nonBlocking: false
            });
          }
        }      }
          const blockingDisables = disables.filter(disable => !disable.nonBlocking);
      const versionUpdates = {
        minecraftVersion: serverInfo.minecraftVersion,
        updates: updates,
        disables: disables,
        compatible: compatible,        hasUpdates: updates.length > 0,
        hasDisables: disables.length > 0,
        hasBlockingDisables: blockingDisables.length > 0,
        hasChanges: updates.length > 0 || blockingDisables.length > 0
      };
        
      setClientModVersionUpdates(versionUpdates);
      
    } catch (error) {
      setClientModVersionUpdates(null);
    } finally {
      isVersionCheckRunning = false;
    }
  }
      // Check if client mods are synchronized with server
  async function checkModSynchronization(silentRefresh = false) {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (isDownloadingMods || isDownloadingClient) {
      return;
    }
    if (!hasClientIdentity()) {
      return;
    }
      if (!instance.path) {
      downloadStatus = 'ready';
      return;
    }
    
    // Always check mod sync status, even if requiredMods is empty
    // (to detect removal/acknowledgment scenarios)
      // If we're already in ready state (e.g., just after successful download), 
    // don't immediately override it unless there's a clear issue
    
    // Only show checking status for manual refreshes, not background checks
    if (!silentRefresh) {
      downloadStatus = 'checking';
    }
    try {
      const managedFiles = get(serverManagedFiles);      const filteredRequired = requiredMods.filter(
        m => !$acknowledgedDeps.has(m.fileName.toLowerCase())
      );
      // Don't filter acknowledged deps from allClientMods - they should remain visible
      // for potential re-acknowledgment when removed from server requirements
        const filteredAll = serverInfo?.allClientMods || [];
          const result = await invokeLegacyContent('minecraft-check-mods', {
        clientPath: instance.path,
        requiredMods: filteredRequired,
        allClientMods: filteredAll,
        serverManagedFiles: Array.from(managedFiles)
      });
      if (result.success) {
        modSyncStatus = result;
        
        // Refresh acknowledged dependencies to ensure UI filtering is up to date
        await loadAcknowledgedDependencies(!silentRefresh);
          // Remove any mods that were deleted on the server
        if (result.successfullyRemovedMods && result.successfullyRemovedMods.length > 0) {
          removeServerManagedFiles(result.successfullyRemovedMods);
        }

        // Check if there are any mod changes that need attention
        const hasRequiredUpdates = ((result.missingMods?.length || 0) + (result.outdatedMods?.length || 0)) > 0;
        const hasOptionalUpdates = (result.outdatedOptionalMods?.length || 0) > 0;
        const hasRemovals = ((result.requiredRemovals?.length || 0) + (result.optionalRemovals?.length || 0)) > 0;

        // Integrate client mod version updates into main mod sync status
        let enhancedResult = { ...result };
        const clientVersionUpdates = $clientState.clientModVersionUpdates;
        const clientUpdateList = clientVersionUpdates?.updates || [];
        const clientBlockingDisables = (clientVersionUpdates?.disables || []).filter(disable => !disable.nonBlocking);
        const hasClientActions = clientUpdateList.length > 0 || clientBlockingDisables.length > 0;
        
        if (clientVersionUpdates && hasClientActions) {
          // Add client mod updates to a separate array instead of mixing with server mods
          if (clientUpdateList.length > 0) {
            // Create a set of mods that need removal (both required and optional)
            const removalSet = new SvelteSet();
            if (result.requiredRemovals) {
              result.requiredRemovals.forEach(removal => removalSet.add(removal.fileName.toLowerCase()));
            }
            if (result.optionalRemovals) {
              result.optionalRemovals.forEach(removal => removalSet.add(removal.fileName.toLowerCase()));
            }
            
            // Filter out any mods that are in the removal list
            const filteredClientUpdates = clientUpdateList
              .filter(update => !removalSet.has(update.fileName.toLowerCase()))
              .map(update => ({
                fileName: update.fileName,
                name: update.name,
                currentVersion: update.currentVersion,
                newVersion: update.newVersion,
                projectId: update.projectId,
                versionId: update.versionId,
                isClientMod: true, // Mark as client mod for special handling
                reason: update.reason
              }));
            
            if (filteredClientUpdates.length > 0) {
              enhancedResult.clientModUpdates = filteredClientUpdates;
            }
          }
          
          // Add client mod disables to a special array
          if (clientBlockingDisables.length > 0) {
            enhancedResult.clientModDisables = clientBlockingDisables;
          }
        }
        
        // Recalculate work needed with client mods included
        const hasClientUpdates = hasClientActions;

        // Use filtered acknowledgments instead of raw acknowledgments
        const hasUnacknowledgedDeps = filteredAcknowledgments.length > 0;
        
        // Check if we have any actual work to do (including client mod updates)
        const hasAnyWork = hasRequiredUpdates || hasOptionalUpdates || hasRemovals || hasUnacknowledgedDeps || hasClientUpdates;
        
        // Update modSyncStatus to include client mod updates and corrected sync state
        modSyncStatus = {
          ...enhancedResult,
          acknowledgments: filteredAcknowledgments, // Use filtered acknowledgments
          synchronized: !hasAnyWork // Override synchronized based on actual work needed
        };

        // Only update status if it's necessary - avoid disrupting ready/checking states unnecessarily
        if (!hasAnyWork) {
          // Only change to ready if we're not already in a good state
          if (downloadStatus !== 'ready' && downloadStatus !== 'checking-updates') {
            downloadStatus = 'ready'; // No mods need attention
          }
        } else {
          // Only change to needed if we're not in checking state
          if (downloadStatus !== 'checking-updates') {
            downloadStatus = 'needed'; // Show as needed if ANY mod actions are required
          }
        }
      } else {
        downloadStatus = 'ready'; // Assume ready if check fails
      }
    } catch (err) {
      // Only set download status if this wasn't a silent refresh
      if (!silentRefresh) {
        downloadStatus = 'ready';
      }
    }
  }
    // Check if Minecraft client files are synchronized
  async function checkClientSynchronization(silentRefresh = false) {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    const syncLogContext = {
      silentRefresh,
      instancePath: instance?.path || null,
      serverVersion: serverInfo?.minecraftVersion || null,
      loaderType: serverInfo?.loaderType || null,
      loaderVersion: serverInfo?.loaderVersion || null,
      isDownloadingMods,
      isDownloadingClient
    };
    let loaderScanAttempted = false;

    if (isDownloadingMods || isDownloadingClient) {
      logger.debug('Skipped client sync check: downloads in progress', {
        category: 'client',
        data: syncLogContext
      });
      return { skipped: true, reason: 'downloads-in-progress' };
    }
    
    if (!instance.path || !serverInfo?.minecraftVersion) {
      logger.debug('Skipped client sync check: missing instance path or server version', {
        category: 'client',
        data: syncLogContext
      });
      clientSyncStatus = 'ready';
      return { skipped: true, reason: 'missing-context' };
    }
    
    // Only log when client sync actually changes, not every check
    const currentSyncKey = `${serverInfo.minecraftVersion}-${instance.path}`;
    if (lastSyncKey !== currentSyncKey) {
      // Remove unnecessary log spam - sync checks are routine
      lastSyncKey = currentSyncKey;
    }
    
    // Only show checking status for manual refreshes, not background checks
    if (!silentRefresh) {
      clientSyncStatus = 'checking';
    }
    
    try {
      const result = await invokeLegacyContent('minecraft-check-client', {
        clientPath: instance.path,
        minecraftVersion: serverInfo.minecraftVersion,
        requiredMods: requiredMods || [],
        serverInfo: serverInfo
      });
      
      
      if (result.success) {
        logger.debug('Client sync loader detection result', {
          category: 'client',
          data: {
            synchronized: result.synchronized,
            reason: result.reason,
            loaderRequested: serverInfo?.loaderType || null,
            serverLoaderVersion: serverInfo?.loaderVersion || null,
            resolvedLoaderVersion: result.loaderVersion || result.fabricVersion || null,
            installedLoaderType: result.installedLoaderType || null,
            installedLoaderVersion: result.installedLoaderVersion || result.installedFabricVersion || null,
            installedLoaderProfile: result.installedLoaderProfile || result.installedFabricProfile || result.fabricProfileName || null,
            targetVersion: result.targetVersion || null,
            detectedLoaderProfiles: result.detectedLoaderProfiles || result.detectedFabricProfiles || [],
            versionsDirPath: result.versionsDirPath || null,
            versionsDirExists: result.versionsDirExists,
            versionsDirEntries: Array.isArray(result.versionsDirEntries) ? result.versionsDirEntries.slice(0, 10) : result.versionsDirEntries
          }
        });

        clientSyncInfo = result;
        const requiredLoaderType = serverInfo?.loaderType && serverInfo.loaderType !== 'vanilla'
          ? serverInfo.loaderType
          : null;
        const serverLoaderVersion = serverInfo?.loaderVersion;
        const resolvedLoaderVersion = result.loaderVersion || result.fabricVersion || null;
        const requiredLoaderVersion =
          !serverLoaderVersion || (typeof serverLoaderVersion === 'string' && serverLoaderVersion.trim().toLowerCase() === 'latest')
            ? resolvedLoaderVersion
            : serverLoaderVersion;
        const installedLoaderType = result.installedLoaderType || requiredLoaderType || null;
        const installedLoaderVersion = result.installedLoaderVersion || result.installedFabricVersion || null;
        loaderScanAttempted = result.loaderScanAttempted === true || result.fabricScanAttempted === true;
        const loaderMismatch =
          loaderScanAttempted &&
          !!requiredLoaderType &&
          (
            (installedLoaderType && installedLoaderType !== requiredLoaderType) ||
            (!!requiredLoaderVersion && !!installedLoaderVersion && installedLoaderVersion !== requiredLoaderVersion)
          );
        const loaderMissing =
          loaderScanAttempted &&
          !!requiredLoaderType &&
          (!installedLoaderType || !installedLoaderVersion);
        const versionsDirPath = result.versionsDirPath ? `versions path: ${result.versionsDirPath}` : '';

        if (result.synchronized && !loaderMismatch && !loaderMissing) {
          clientSyncStatus = 'ready';
        } else {
          // Override reason to surface loader gap if that's the cause
          if (requiredLoaderType && loaderScanAttempted && (loaderMismatch || loaderMissing)) {
            const loaderLabel = requiredLoaderType.charAt(0).toUpperCase() + requiredLoaderType.slice(1);
            const friendlyReason = loaderMissing
              ? `${loaderLabel} loader ${requiredLoaderVersion || '(unspecified)'} required by server is not installed on this client.`
              : `${loaderLabel} loader mismatch: client has ${installedLoaderVersion || 'unknown'}, server requires ${requiredLoaderVersion}.`;
            clientSyncInfo = {
              ...clientSyncInfo,
              reason: friendlyReason
            };
          }
          clientSyncStatus = 'needed';

          if (requiredLoaderType && (!installedLoaderVersion || loaderMismatch)) {
            logger.warn('Client loader version missing or mismatched', {
              category: 'client',
              data: {
                requiredLoaderType,
                requiredLoaderVersion,
                installedLoaderType,
                installedLoaderVersion,
                loaderMismatch,
                loaderMissing,
                detectedLoaderProfiles: result.detectedLoaderProfiles || result.detectedFabricProfiles || [],
                versionsDirPath: versionsDirPath || null,
                reason: clientSyncInfo?.reason || result.reason || null
              }
            });
          }
        }
      } else {
        logger.warn('Client sync check returned unsuccessful response', {
          category: 'client',
          data: syncLogContext
        });
        clientSyncStatus = 'ready'; // Assume ready if check fails
      }
    } catch (err) {
      logger.error('Client sync check failed', {
        category: 'client',
        data: { ...syncLogContext, error: err?.message || String(err) }
      });
      clientSyncStatus = 'ready';
    }
    return { skipped: false, loaderScanAttempted };
  }  // Handle refresh button in dashboard - refresh both server status AND mod information
  async function handleRefreshFromDashboard() {
    const scope = getAsyncScope();
    // Show checking state for user feedback
    isChecking = true;
    
    try {
      // App versions are otherwise only read on connect; re-read them so a host
      // that has updated since is noticed when the friend presses Refresh.
      if ($clientState.appVersionMismatch) {
        await checkAppVersionCompatibility(scope);
      }
  // Immediate direct status probe for accuracy
  await fetchImmediateStatus(scope);
      // Use silent refresh to prevent content flickering, but keep button feedback
      await checkServerStatus(true, scope);
      
      if ($clientState.connectionStatus === 'connected' && clientModManagerComponent?.refreshFromDashboard) {
        await clientModManagerComponent.refreshFromDashboard();
      }
    } finally {
      isChecking = false;
    }
  }

  function getAsyncScope() {
    return asyncScopeVersion;
  }

  function isCurrentAsyncScope(scope) {
    return scope === asyncScopeVersion;
  }

  function invalidateAsyncScope() {
    asyncScopeVersion += 1;
    connectionFailureCount = 0;
    activeFetchControllers.forEach((controller) => {
      try {
        controller.abort();
      } catch {
        // Ignore abort failures during scope cleanup
      }
    });
    activeFetchControllers = new Set();
  }

  async function fetchWithScope(url, options = {}, timeoutMs = 5000, scope = getAsyncScope()) {
    if (!isCurrentAsyncScope(scope)) {
      const staleError = new Error('Stale request scope');
      staleError.stale = true;
      throw staleError;
    }

    const controller = new AbortController();
    activeFetchControllers.add(controller);

    let didTimeout = false;
    const timeoutHandle = timeoutMs > 0
      ? setTimeout(() => {
          didTimeout = true;
          controller.abort();
        }, timeoutMs)
      : null;

    try {
      const response = await fetch(url, {
        ...options,
        signal: controller.signal
      });

      if (!isCurrentAsyncScope(scope)) {
        const staleError = new Error('Stale request scope');
        staleError.stale = true;
        throw staleError;
      }

      return response;
    } catch (error) {
      if (didTimeout) {
        const timeoutError = new Error('Request timed out');
        timeoutError.name = 'TimeoutError';
        throw timeoutError;
      }

      if (!isCurrentAsyncScope(scope) || error?.name === 'AbortError') {
        const staleError = new Error('Stale request scope');
        staleError.stale = true;
        throw staleError;
      }

      throw error;
    } finally {
      if (timeoutHandle) {
        clearTimeout(timeoutHandle);
      }
      activeFetchControllers.delete(controller);
    }
  }

  async function fetchManagementRead(path, timeoutMs, scope = getAsyncScope(), options = {}) {
    const selected = instance, selectedKey = instanceKey;
    const controller = new AbortController();
    activeFetchControllers.add(controller);
    try {
      return await readManagementJson(selected, path, { ...options, timeoutMs, signal: controller.signal,
        isCurrent: () => isCurrentAsyncScope(scope) && instance === selected
          && instanceKey === selectedKey && (!options.isCurrent || options.isCurrent()) });
    } finally { activeFetchControllers.delete(controller); controller.abort(); }
  }

  function markConnectionHealthy() {
    connectionFailureCount = 0;
  }

  function shouldSurfaceDisconnectedState(backgroundRetry = false) {
    connectionFailureCount += 1;
    if (!backgroundRetry) return true;
    return get(clientState).connectionStatus !== 'connected' || connectionFailureCount >= 2;
  }
  
  // Handle refresh request from mods manager (triggered by dashboard refresh)
  function refreshMods() {
    // This will be handled by the ClientModManager component
    // when it receives the 'refresh-mods' event
  }

  function mergePendingPlayTabSync({
    silentRefresh = true,
    includeCompatibilityScan = false,
    scope = getAsyncScope()
  } = {}) {
    pendingPlayTabSync = {
      silentRefresh: pendingPlayTabSync.silentRefresh && silentRefresh,
      includeCompatibilityScan: pendingPlayTabSync.includeCompatibilityScan || includeCompatibilityScan,
      scope
    };
  }

  function clearPlayTabSyncSchedule() {
    if (playTabSyncTimer) {
      clearTimeout(playTabSyncTimer);
      playTabSyncTimer = null;
    }
    playTabSyncRunning = false;
    playTabSyncQueued = false;
    playTabSyncDeferredUntilAuth = false;
    pendingPlayTabSync = {
      silentRefresh: true,
      includeCompatibilityScan: false,
      scope: getAsyncScope()
    };
  }

  function clearPostDownloadVerificationSchedule() {
    if (postDownloadVerificationTimer) {
      clearTimeout(postDownloadVerificationTimer);
      postDownloadVerificationTimer = null;
    }
  }

  function isPlayTabSyncReady() {
    return legacyContentAllowed() && Boolean(instance?.path)
      && get(clientState).connectionStatus === 'connected'
      && hasClientIdentity();
  }

  function requestPlayTabSync({
    silentRefresh = true,
    includeCompatibilityScan = false,
    delayMs = 32,
    scope = getAsyncScope()
  } = {}) {
    if (!legacyContentAllowed() || !isCurrentAsyncScope(scope)) return false;
    if (!isPlayTabSyncReady()) {
      mergePendingPlayTabSync({ silentRefresh, includeCompatibilityScan, scope });
      playTabSyncDeferredUntilAuth = true;
      return false;
    }

    playTabSyncDeferredUntilAuth = false;
    schedulePlayTabSync({ silentRefresh, includeCompatibilityScan, delayMs, scope });
    return true;
  }

  function flushDeferredPlayTabSync({
    delayMs = 320,
    scope = getAsyncScope()
  } = {}) {
    if (!playTabSyncDeferredUntilAuth || !isPlayTabSyncReady()) {
      return;
    }

    playTabSyncDeferredUntilAuth = false;
    schedulePlayTabSync({
      ...pendingPlayTabSync,
      delayMs,
      scope
    });
  }

  function schedulePostDownloadVerification({
    delayMs = 1800,
    scope = getAsyncScope()
  } = {}) {
    if (!legacyContentAllowed() || !isCurrentAsyncScope(scope)) return;
    clearPostDownloadVerificationSchedule();

    postDownloadVerificationTimer = setTimeout(() => {
      postDownloadVerificationTimer = null;
      if (!legacyContentAllowed() || !isCurrentAsyncScope(scope)) return;
      setClientModVersionUpdates(null);

      if (typeof window !== 'undefined' && window.localStorage) {
        localStorage.removeItem('clientModVersionUpdates');
      }

      requestPlayTabSync({
        silentRefresh: true,
        includeCompatibilityScan: true,
        delayMs: 24,
        scope
      });
    }, delayMs);
  }

  async function waitForUiPaint() {
    await new Promise((resolve) => {
      if (typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function') {
        window.requestAnimationFrame(() => setTimeout(resolve, 0));
        return;
      }

      setTimeout(resolve, 0);
    });
  }

  function schedulePlayTabSync({
    silentRefresh = true,
    includeCompatibilityScan = false,
    delayMs = 32,
    scope = getAsyncScope()
  } = {}) {
    if (!legacyContentAllowed() || !isCurrentAsyncScope(scope)) return;
    mergePendingPlayTabSync({ silentRefresh, includeCompatibilityScan, scope });

    if (playTabSyncRunning) {
      playTabSyncQueued = true;
      return;
    }

    if (playTabSyncTimer) {
      return;
    }

    playTabSyncTimer = setTimeout(async () => {
      playTabSyncTimer = null;
      const runOptions = pendingPlayTabSync;
      pendingPlayTabSync = {
        silentRefresh: true,
        includeCompatibilityScan: false,
        scope: runOptions.scope
      };
      playTabSyncRunning = true;

      try {
        await waitForUiPaint();

        if (!legacyContentAllowed() || !isCurrentAsyncScope(runOptions.scope)) {
          return;
        }

        await checkModSynchronization(runOptions.silentRefresh);

        if (!legacyContentAllowed() || !isCurrentAsyncScope(runOptions.scope)) {
          return;
        }

        await checkClientSynchronization(runOptions.silentRefresh);

        if (!legacyContentAllowed() || !isCurrentAsyncScope(runOptions.scope)) {
          return;
        }

        await checkAssetSynchronization();

        if (runOptions.includeCompatibilityScan && isCurrentAsyncScope(runOptions.scope)) {
          await checkClientModVersionCompatibility(true);
        }
      } finally {
        playTabSyncRunning = false;

        if (playTabSyncQueued) {
          playTabSyncQueued = false;
          schedulePlayTabSync({
            ...pendingPlayTabSync,
            delayMs: 50
          });
        }
      }
    }, delayMs);
  }

  function clearAutoCompatibilitySchedule() {
    if (autoCompatibilityTimer) {
      clearTimeout(autoCompatibilityTimer);
      autoCompatibilityTimer = null;
    }
  }

  function scheduleAutoCompatibilityCheck(delayMs = 150) {
    clearAutoCompatibilitySchedule();
    if (!legacyContentAllowed()) return;
    const scope = getAsyncScope();

    autoCompatibilityTimer = setTimeout(async () => {
      autoCompatibilityTimer = null;

      if (!legacyContentAllowed() || !isCurrentAsyncScope(scope) || $clientState.activeTab !== 'mods' || !instance?.path || !serverInfo?.minecraftVersion) {
        return;
      }

      await checkClientModVersionCompatibility(true);
      lastAutoCompatibilityCheckKey = `${instance.path}:${serverInfo.minecraftVersion}`;
    }, delayMs);
  }
  
  // Check authentication status
  async function checkAuthentication(scope = getAsyncScope(), request = ++authRequestSequence) {
    const currentAuth = () => isCurrentAsyncScope(scope) && request === authRequestSequence;
    if (!currentAuth() || authStatus === 'offline') return;
    
    if (!instance.path) {
      authStatus = 'needs-auth';
      return;
    }
    
    // Only set to checking if we're not already authenticated
    // and not currently authenticating
    if (authStatus !== 'authenticated' && authStatus !== 'authenticating') {
      authStatus = 'checking';
    }
    
    try {
      
      // Add timeout to prevent getting stuck in checking state
      const authTimeout = setTimeout(() => {
        if (currentAuth() && authStatus === 'checking') {
          authStatus = 'needs-auth';
        }
      }, 5000);
      
      const result = await window.electron.invoke('minecraft-load-auth', {
        clientPath: instance.path
      });
      clearTimeout(authTimeout);
      if (!currentAuth()) return;
      
      if (result.success) {
        authStatus = 'authenticated';
        username = result.username;
        authData = { username: result.username, uuid: result.uuid };

        if (result.needsRefresh) {
          await refreshAuthToken();
        }

        if (authStatus === 'authenticated' && currentAuth()) {
          flushDeferredPlayTabSync({ delayMs: 320, scope });
        }
        
      } else {
        // Only set to needs-auth if we're not currently authenticating
        if (authStatus !== 'authenticating') {
          authStatus = 'needs-auth';
          username = '';
          authData = null;
        }
      }
    } catch (err) {
      if (err?.stale || !currentAuth()) {
        return;
      }
      // Only set to needs-auth if we're not currently authenticating
      if (authStatus !== 'authenticating') {
        authStatus = 'needs-auth';
        username = '';
        authData = null;
      }
    }
  }
  
  // Authenticate with Microsoft
  async function authenticateWithMicrosoft(forceAuth = false) {
    if (isLaunching || launchStatus === 'running' || launchStatus === 'launching') return;
    const scope = getAsyncScope();
    const clientPath = instance.path;
    const request = ++authRequestSequence;
    const currentAuth = () => isCurrentAsyncScope(scope) && request === authRequestSequence;
    forceAuth = forceAuth === true;
    logger.info('Starting Microsoft authentication', {
      category: 'ui',
      data: {
        component: 'ClientInterface',
        function: 'authenticateWithMicrosoft',
        forceAuth,
        currentAuthStatus: authStatus,
        hasUsername: !!username,
        hasAuthData: !!authData
      }
    });
    
    // Check if already authenticated (but allow forced re-auth when forceAuth is true)
    if (authStatus === 'authenticated' && username && authData && !forceAuth) {
      logger.debug('Already authenticated, skipping authentication', {
        category: 'ui',
        data: {
          component: 'ClientInterface',
          function: 'authenticateWithMicrosoft',
          username
        }
      });
      successMessage.set(`Already authenticated as ${username}`);
      setTimeout(() => successMessage.set(''), 3000);
      return;
    }
    
    authStatus = 'authenticating';
    username = '';
    authData = null;
    
    // Add a timeout to prevent getting stuck
    const authTimeout = setTimeout(async () => {
      
      // Only check if we're still in authenticating state
      if (currentAuth() && authStatus === 'authenticating') {
        await checkAuthentication(scope, request);
        if (!currentAuth()) return;
        
        // If we have username/authData after checking, the auth actually worked
        if (username && authData) {
          authStatus = 'authenticated';
          successMessage.set(`Authentication recovered for ${username}`);
          setTimeout(() => successMessage.set(''), 3000);
        } else {
          authStatus = 'needs-auth';
          // Remove timeout message since authentication might still be in progress
          // errorMessage.set('Authentication timed out. Please try again.');
          // setTimeout(() => errorMessage.set(''), 5000);
        }
      }
    }, 30000); // Increased to 30 second timeout
    
    try {
          const result = await window.electron.invoke('minecraft-auth', {
      clientPath,
      forceAuth: forceAuth
    });
      
      // Clear the timeout since we got a response
      clearTimeout(authTimeout);
      if (!currentAuth()) return;
      
      if (result.success) {
        
        // Update authentication state
        authStatus = 'authenticated';
        username = result.username;
        authData = { username: result.username, uuid: result.uuid };
        
        // Save authentication data
        await window.electron.invoke('minecraft-save-auth', {
          clientPath
        });
        if (!currentAuth()) return;
        
        // Trigger a single server status refresh now that we're authenticated
        // checkServerStatus will handle server info and sync checks
        await checkServerStatus(false, scope);
        if (!currentAuth()) return;
        
        successMessage.set(`Successfully authenticated as ${result.username}`);
        setTimeout(() => successMessage.set(''), 3000);
        
      } else {
        authStatus = 'needs-auth';
        errorMessage.set(`Authentication failed: ${getReadableErrorMessage(result?.error)}`);
        setTimeout(() => errorMessage.set(''), 5000);
      }
  } catch (err) {      // Clear the timeout since we got an error
      clearTimeout(authTimeout);
      if (!currentAuth()) return;
      
      
      // Check if auth actually succeeded despite the error
      await checkAuthentication(scope, request);
      if (!currentAuth()) return;
      if (username && authData && authStatus === 'authenticated') {
        successMessage.set(`Authentication completed for ${username}`);
        setTimeout(() => successMessage.set(''), 3000);
      } else {
        authStatus = 'needs-auth';
        errorMessage.set(`Authentication error: ${getReadableErrorMessage(err)}`);
        setTimeout(() => errorMessage.set(''), 5000);
      }
    }
  }

  // Refresh authentication token if possible
  async function refreshAuthToken() {
    const scope = getAsyncScope();
    const request = authRequestSequence;
    const currentAuth = () => isCurrentAsyncScope(scope) && request === authRequestSequence;
    if (authStatus !== 'authenticated' || !instance.path) {
      return;
    }

    try {
      const result = await window.electron.invoke('minecraft-check-refresh-auth', {
        clientPath: instance.path
      });
      if (!currentAuth()) return;

      if (result.success && result.refreshed) {
        successMessage.set('Authentication refreshed');
        setTimeout(() => successMessage.set(''), 3000);
      } else if (!result.success && result.needsReauth) {
        errorMessage.set('Authentication expired. Use the "Re-authenticate" button in Settings.');
        setTimeout(() => errorMessage.set(''), 5000);
      }
    } catch (err) {
    }
  }
  // Download required mods
  async function onDownloadModsClick(options = {}) {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    const { applyRemovals = false, downloadSourceOverride = null } = options || {};
    logger.info('Starting mod download process', {
      category: 'ui',
      data: {
        component: 'ClientInterface',
        function: 'onDownloadModsClick',
        applyRemovals,
        downloadSourceOverride,
        currentDownloadStatus: downloadStatus,
        modSyncStatus: modSyncStatus ? {
          synchronized: modSyncStatus.synchronized,
          missingModsCount: modSyncStatus.missingMods?.length || 0,
          outdatedModsCount: modSyncStatus.outdatedMods?.length || 0
        } : null
      }
    });
    
    // Show immediate loading state
    downloadStatus = 'downloading';
    downloadProgress = 0;
    
    try {
      pendingDownloadSourceSwitch = null;
      await downloadMods({ applyRemovals, downloadSourceOverride });
    } catch (error) {
      logger.error('Mod download failed', {
        category: 'ui',
        data: {
          component: 'ClientInterface',
          function: 'onDownloadModsClick',
          errorMessage: error.message
        }
      });
      errorMessage.set(`Download error: ${error.message}`);
      setTimeout(() => errorMessage.set(''), 5000);
      downloadStatus = 'needed'; // Reset status on error
    }
  }  // Download required mods
  async function downloadMods(options = {}) {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    const {
      applyRemovals = false,
      downloadSourceOverride = null
    } = typeof options === 'object' && options !== null
      ? options
      : { applyRemovals: options };

    // Validate required parameters
    if (!instance?.path) {
      errorMessage.set('No client path configured');
      setTimeout(() => errorMessage.set(''), 5000);
      return;
    }

    // Check if we have mods to remove
    const modsToRemove = [...(modSyncStatus?.requiredRemovals || []), ...(modSyncStatus?.optionalRemovals || [])];
      
    const totalDownloadsNeeded = ((modSyncStatus?.missingMods?.length || 0) + (modSyncStatus?.outdatedMods?.length || 0) + (modSyncStatus?.missingOptionalMods?.length || 0) + (modSyncStatus?.outdatedOptionalMods?.length || 0) + (modSyncStatus?.clientModUpdates?.length || 0));
    const hasRemovals = modsToRemove.length > 0;
    const hasDownloads = totalDownloadsNeeded > 0;
    const shouldApplyRemovals = applyRemovals || (!hasDownloads && hasRemovals);

    const performRemovals = async () => {
      return invokeLegacyContent('minecraft-remove-server-managed-mods', {
        clientPath: instance.path,
        modsToRemove: modsToRemove.map(m => m.fileName)
      });
    };
    
    if (hasRemovals && !hasDownloads && shouldApplyRemovals) {
      // Set removing state
      isDownloadingMods = true;
      downloadStatus = 'downloading';
      try {
        const result = await performRemovals();

        if (result.success && result.removed && result.removed.length > 0) {
          downloadStatus = 'ready';
          successMessage.set(`Successfully removed ${result.removed.length} mod${result.removed.length > 1 ? 's' : ''}`);
          setTimeout(() => successMessage.set(''), 3000);
          
          // Remove from the server managed files store
          removeServerManagedFiles(result.removed);
          
          // Clear modSyncStatus removal arrays immediately to prevent UI showing empty state
          if (modSyncStatus) {
            modSyncStatus = {
              ...modSyncStatus,
              requiredRemovals: [],
              optionalRemovals: [],
              synchronized: true // Mark as synchronized since removals are complete
            };
          }
          
          // Refresh the mod sync status after a short delay
          setTimeout(async () => {
            await checkModSynchronization();
          }, 1500);
        } else {
          downloadStatus = 'needed';
          errorMessage.set(`Failed to remove mods: ${result.error || 'Unknown error'}`);
          setTimeout(() => errorMessage.set(''), 5000);
        }
      } catch (err) {
        downloadStatus = 'needed';
        errorMessage.set('Error removing mods: ' + err.message);
        setTimeout(() => errorMessage.set(''), 5000);
      } finally {
        isDownloadingMods = false;
      }
      return;
    }

    
    // Check if we have any work to do (server mods OR client mod updates)
    const hasServerMods = requiredMods && requiredMods.length > 0;
    const hasClientUpdates = modSyncStatus?.clientModUpdates && modSyncStatus.clientModUpdates.length > 0;
    
    if (!hasServerMods && !hasClientUpdates) {
      downloadStatus = 'ready';
      return;
    }
    
    // Set downloading state
    isDownloadingMods = true;
      // Validate that each server mod has necessary properties (only if we have server mods)
    if (hasServerMods) {
      const invalidMods = requiredMods.filter(mod => !mod.fileName);
      if (invalidMods.length > 0) {
        errorMessage.set(`Invalid mod data: ${invalidMods.length} mods missing required properties`);
        setTimeout(() => errorMessage.set(''), 5000);
        isDownloadingMods = false;
        return;
      }
    }
    
    // Reset download state
    downloadProgress = 0;
    currentDownloadFile = '';    fileProgress = 0;
    
    // Set downloading status to show immediate feedback
    downloadStatus = 'downloading';    try {
      // Prepare mods for bulk update - get full mod data with download URLs
      const modsNeedingUpdates = [];
      const optionalModsNeedingUpdates = [];
      
      // Helper function to find full mod data by filename
      const findFullModData = (fileName) => {
        // Search in requiredMods first
        let fullMod = requiredMods?.find(m => m.fileName === fileName);
        if (fullMod) return fullMod;
        
        // Search in serverInfo.allClientMods
        fullMod = serverInfo?.allClientMods?.find(m => m.fileName === fileName);
        return fullMod;
      };      // Collect client mod update filenames to prevent duplicates
      const clientModUpdateFileNames = new SvelteSet();
      if (modSyncStatus?.clientModUpdates) {
        for (const clientUpdate of modSyncStatus.clientModUpdates) {
          if (clientUpdate.fileName) {
            clientModUpdateFileNames.add(clientUpdate.fileName.toLowerCase());
          }
        }
      }

      // Add outdated required mods (with full data)
      if (modSyncStatus?.outdatedMods) {
        for (const outdatedMod of modSyncStatus.outdatedMods) {
          // Skip if this mod is already in clientModUpdates to prevent duplicates
          if (clientModUpdateFileNames.has(outdatedMod.fileName?.toLowerCase())) {
            continue;
          }
          // Server mods only (client mods are handled separately now)
          const fullModData = findFullModData(outdatedMod.fileName);
          if (fullModData && fullModData.downloadUrl) {
            modsNeedingUpdates.push(fullModData);
          }
        }
      }

      // Add client mod updates separately
      if (modSyncStatus?.clientModUpdates) {
        for (const clientUpdate of modSyncStatus.clientModUpdates) {
          modsNeedingUpdates.push(clientUpdate);
        }
      }
      
      // Add missing required mods (these should already have full data)
      if (modSyncStatus?.missingMods) {
        for (const missingMod of modSyncStatus.missingMods) {
          // Skip if this mod is already in clientModUpdates to prevent duplicates
          const missingFileName = missingMod.fileName || missingMod;
          if (clientModUpdateFileNames.has(missingFileName?.toLowerCase())) {
            continue;
          }
          const fullModData = findFullModData(missingFileName);
          if (fullModData && fullModData.downloadUrl) {
            modsNeedingUpdates.push(fullModData);
          }
        }
      }

      // Add outdated optional mods (with full data)
      if (modSyncStatus?.outdatedOptionalMods) {
        for (const outdatedOptionalMod of modSyncStatus.outdatedOptionalMods) {
          // Skip if this mod is already in clientModUpdates to prevent duplicates
          if (clientModUpdateFileNames.has(outdatedOptionalMod.fileName?.toLowerCase())) {
            continue;
          }
          const fullModData = findFullModData(outdatedOptionalMod.fileName);
          if (fullModData && fullModData.downloadUrl) {
            optionalModsNeedingUpdates.push(fullModData);
          }
        }
      }      
      // Note: We don't include missingOptionalMods because those are new optional mods, not updates

      // Deduplicate mods by fileName to prevent downloading the same mod twice
      const deduplicateByFileName = (mods) => {
        const seen = new SvelteSet();
        return mods.filter(mod => {
          if (!mod.fileName) return true; // Keep mods without fileName for error handling
          if (seen.has(mod.fileName.toLowerCase())) return false;
          seen.add(mod.fileName.toLowerCase());
          return true;
        });
      };

      const uniqueModsNeedingUpdates = deduplicateByFileName(modsNeedingUpdates);
      const uniqueOptionalModsNeedingUpdates = deduplicateByFileName(optionalModsNeedingUpdates);

      // Separate server mods from client mods
      const serverMods = uniqueModsNeedingUpdates.filter(mod => !mod.isClientMod);
      const clientMods = uniqueModsNeedingUpdates.filter(mod => mod.isClientMod);
      const serverOptionalMods = uniqueOptionalModsNeedingUpdates.filter(mod => !mod.isClientMod);
      const clientOptionalMods = uniqueOptionalModsNeedingUpdates.filter(mod => mod.isClientMod);

      let totalResults = { success: true, downloaded: 0, skipped: 0, removed: 0 };

      // Handle server mod downloads
      if (serverMods.length > 0 || serverOptionalMods.length > 0) {
        // Ensure allClientMods doesn't duplicate requiredMods/optionalMods
        let allClientModsParam = serverInfo?.allClientMods && serverInfo.allClientMods.length > 0
          ? serverInfo.allClientMods
          : [...serverMods, ...serverOptionalMods];

        // Remove any mods from allClientMods that are already in serverMods or serverOptionalMods
        const modsToDownloadSet = new SvelteSet();
        [...serverMods, ...serverOptionalMods].forEach(mod => {
          if (mod.fileName) {
            modsToDownloadSet.add(mod.fileName.toLowerCase());
          }
        });

        // Filter allClientMods to exclude mods that are already being downloaded
        allClientModsParam = allClientModsParam.filter(mod => {
          return !modsToDownloadSet.has(mod.fileName?.toLowerCase());
        });

        // Combine the filtered allClientMods with the mods to download
        allClientModsParam = [...serverMods, ...serverOptionalMods, ...allClientModsParam];

        const serverResult = await invokeLegacyContent('minecraft-download-mods', {
          clientPath: instance.path,
          requiredMods: serverMods,
          optionalMods: serverOptionalMods,
          allClientMods: allClientModsParam,
          downloadSourceOverride
        });
        
        if (serverResult.success) {
          totalResults.downloaded += Number(serverResult.downloaded) || 0;
          totalResults.skipped += Number(serverResult.skipped) || 0;
          totalResults.removed += Number(serverResult.removed) || 0;
          
          if (serverResult.downloadedFiles && serverResult.downloadedFiles.length > 0) {
            serverManagedFiles.update((current) => {
              const newSet = new SvelteSet(current);
              serverResult.downloadedFiles.forEach((m) => newSet.add(m.toLowerCase()));
              return newSet;
            });
          }
          if (serverResult.removedMods && serverResult.removedMods.length > 0) {
            removeServerManagedFiles(serverResult.removedMods);
          }
        } else {
          totalResults.success = false;
          totalResults.error = serverResult.error;
          totalResults.failures = [
            ...(totalResults.failures || []),
            ...(serverResult.failures || [])
          ];
          totalResults.attemptedSource = serverResult.attemptedSource;
          totalResults.sourceSelectionMode = serverResult.sourceSelectionMode;
          totalResults.fallbackAvailable = serverResult.fallbackAvailable;
          totalResults.fallbackSource = serverResult.fallbackSource;
        }
      }        // Handle client mod downloads (need to fetch download URLs first)
      if (clientMods.length > 0 || clientOptionalMods.length > 0) {
        const allClientUpdates = [...clientMods, ...clientOptionalMods];        
        // Fetch download URLs for client mod updates
        const clientUpdatesWithUrls = await Promise.all(allClientUpdates.map(async (update) => {
          try {
            if (!update.versionId) {
              errorMessage.set(`No version ID found for ${update.name}. Cannot download update.`);
              return null;
            }
            
            // Fetch version details from Modrinth API to get download URL
            const versionResponse = await fetch(`https://api.modrinth.com/v2/version/${update.versionId}`);
            if (!versionResponse.ok) {
              errorMessage.set(`API Error: Failed to fetch version details for ${update.name} (${versionResponse.status})`);
              return null;
            }
            
            const versionData = await versionResponse.json();
            
            const primaryFile = versionData.files?.find(f => f.primary) || versionData.files?.[0];
            if (!primaryFile || !primaryFile.url) {
              errorMessage.set(`No download file found for ${update.name}. Version may be invalid.`);
              return null;
            }          return {
            ...update,
            downloadUrl: primaryFile.url,
            // Note: Backend now maintains original filename instead of using API filename
            oldFileName: update.fileName // Keep track of original filename for backend consistency
          };
          } catch (error) {
            errorMessage.set(`Network error fetching download info for ${update.name}: ${error.message}`);
            return null;
          }
        }));
          // Filter out any failed URL fetches
        const validClientUpdates = clientUpdatesWithUrls.filter(update => update && update.downloadUrl);
        
        if (validClientUpdates.length > 0) {
          const clientResult = await invokeLegacyContent('download-client-mod-version-updates', {
            clientPath: instance.path,
            updates: validClientUpdates,
            minecraftVersion: serverInfo.minecraftVersion
          });          if (clientResult.success) {
            totalResults.downloaded += Number(clientResult.updated) || 0;
            // Clear client version updates after successful download
            setClientModVersionUpdates(null);
            // Also clear from localStorage to prevent race conditions
            localStorage.removeItem('clientModVersionUpdates');            // Force clear mod metadata cache for updated mods
            for (const update of validClientUpdates) {
              try {
                await invokeLegacyContent('clear-client-mod-cache', {
                  clientPath: instance.path,
                  fileName: update.fileName
                });

                await invokeLegacyContent('get-client-installed-mod-info', instance.path);
                setTimeout(async () => {
                  try {
                    await invokeLegacyContent('get-client-installed-mod-info', instance.path);
                  } catch (error) {
                  }
                }, 500);
              } catch (error) {
              }
            }
          } else {
            totalResults.success = false;
            totalResults.error = (totalResults.error ? totalResults.error + '; ' : '') + clientResult.error;
          }        } else {
          if (allClientUpdates.length > 0) {
            const failedUpdates = allClientUpdates.filter((_, index) => !clientUpdatesWithUrls[index] || !clientUpdatesWithUrls[index].downloadUrl);
            const failureReasons = failedUpdates.map(update => `${update.name}: Missing download URL`).join(', ');
            errorMessage.set(`Failed to download ${failedUpdates.length} client mod update${failedUpdates.length !== 1 ? 's' : ''}: ${failureReasons}`);
            setTimeout(() => errorMessage.set(''), 15000);
          }
        }
      }      // Handle client mod disables (incompatible mods)
      const clientDisables = (modSyncStatus?.clientModDisables || []).filter(mod => !mod.nonBlocking);
      if (clientDisables.length > 0) {
        for (const modToDisable of clientDisables) {
          try {
            const disableResult = await invokeLegacyContent('toggle-client-mod', {
              clientPath: instance.path,
              modFileName: modToDisable.fileName,
              enabled: false // Disable the mod
            });
            
            if (disableResult.success) {
              totalResults.disabled = (totalResults.disabled || 0) + 1;
            }
          } catch (error) {
          }
        }
        // Clear client version updates after disabling incompatible mods
        setClientModVersionUpdates(null);
        localStorage.removeItem('clientModVersionUpdates');
      }

      // Apply removals after downloads when requested so the user doesn't need a second click
      if (shouldApplyRemovals && hasRemovals && hasDownloads) {
        try {
          const removalResult = await performRemovals();
          
          if (removalResult.success) {
            if (removalResult.removed && removalResult.removed.length > 0) {
              removeServerManagedFiles(removalResult.removed);
              totalResults.removed = (totalResults.removed || 0) + removalResult.removed.length;
              totalResults.removedMods = [
                ...(totalResults.removedMods || []),
                ...removalResult.removed
              ];
            }

            // Clear pending removal indicators so the UI reflects the applied changes immediately
            if (modSyncStatus) {
              modSyncStatus = {
                ...modSyncStatus,
                requiredRemovals: [],
                optionalRemovals: []
              };
            }
          } else {
            totalResults.success = false;
            totalResults.error = (totalResults.error ? totalResults.error + '; ' : '') + (removalResult.error || 'Failed to remove mods');
          }
        } catch (error) {
          totalResults.success = false;
          totalResults.error = (totalResults.error ? totalResults.error + '; ' : '') + error.message;
        }
      }

      const result = totalResults;
      
        if (result.success) {
        downloadStatus = 'ready';
        downloadProgress = 100;
        pendingDownloadSourceSwitch = null;

        if (result.downloadedFiles && result.downloadedFiles.length > 0) {
          serverManagedFiles.update((current) => {
            const newSet = new SvelteSet(current);
            result.downloadedFiles.forEach((m) => newSet.add(m.toLowerCase()));
            return newSet;
          });
        }
        if (result.removedMods && result.removedMods.length > 0) {
          removeServerManagedFiles(result.removedMods);
        }
        // Note: Individual mod download notifications are handled by DownloadProgress.svelte
        // No need for a summary notification here to avoid duplicate notifications
        setTimeout(() => successMessage.set(''), 5000);
        schedulePostDownloadVerification({
          delayMs: 1800,
          scope: getAsyncScope()
        });
      } else {
        downloadStatus = 'needed';
        let failureMsg = 'Failed to download mods';
        const canSwitchSource = result.fallbackAvailable && result.fallbackSource;
        
        if (result.failures && result.failures.length > 0) {
          failureMsg = `Failed to download ${result.failures.length} mods`;
          
          // Show details of first few failures with more context
          const firstFailures = result.failures.slice(0, 2);
          const failureDetails = firstFailures.map(f => {
            let detail = `${f.fileName}: ${f.error}`;
            // Add URL info if it's a network error
            if (f.error.includes('ENOTFOUND') || f.error.includes('ECONNREFUSED') || f.error.includes('timeout')) {
              detail += ' (network/connection issue)';
            }
            return detail;
          }).join('; ');
          
          if (result.failures.length > 2) {
            failureMsg += ` | Details: ${failureDetails}... and ${result.failures.length - 2} more`;
          } else {
            failureMsg += ` | Details: ${failureDetails}`;
          }
        } else if (result.error) {
          failureMsg += `: ${result.error}`;
        }

        if (canSwitchSource) {
          pendingDownloadSourceSwitch = {
            attemptedSource: result.attemptedSource,
            fallbackSource: result.fallbackSource,
            applyRemovals
          };
          failureMsg += `. ${getDownloadSourceLabel(result.attemptedSource)} stopped; switch to ${getDownloadSourceLabel(result.fallbackSource)} only if you want to try that source.`;
        } else {
          pendingDownloadSourceSwitch = null;
        }
        
        errorMessage.set(failureMsg);
        setTimeout(() => errorMessage.set(''), 10000); // Longer timeout for detailed errors
      }
    } catch (err) {
      downloadStatus = 'needed';
      pendingDownloadSourceSwitch = null;
      
      let errorMsg = 'Error downloading mods';
      if (err.message) {
        if (err.message.includes('ENOTFOUND')) {
          errorMsg += ': Cannot connect to server (network error)';
        } else if (err.message.includes('ECONNREFUSED')) {
          errorMsg += ': Server connection refused';
        } else {
          errorMsg += `: ${err.message}`;
        }
      }
      
      errorMessage.set(errorMsg);
      setTimeout(() => errorMessage.set(''), 8000);
    } finally {
      isDownloadingMods = false;
      // Trigger a sync check after download completes
      setTimeout(() => checkSyncStatus(), 1000);
    }
  }
  
  // Download Minecraft client files
  async function downloadClient() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!serverInfo?.minecraftVersion) {
      errorMessage.set('No Minecraft version specified by server');
      setTimeout(() => errorMessage.set(''), 5000);
      return;
    }
    
    isDownloadingClient = true;
    clientSyncStatus = 'downloading';
          clientDownloadProgress = { type: 'Preparing', task: 'Starting download...', total: 0, current: 0 };
    
    try {
        const result = await invokeLegacyContent('minecraft-download-client', {
          clientPath: instance.path,
          minecraftVersion: serverInfo.minecraftVersion,
          requiredMods: requiredMods || [],
          serverInfo: {
            ...serverInfo,
            serverIp: instance.serverIp,
            serverProtocol: instance.serverProtocol
          }
        });
      
      
      if (result.success) {
        clientSyncStatus = 'ready';
        
        if (result.message) {
          successMessage.set(result.message);
          setTimeout(() => successMessage.set(''), 8000); // Longer timeout for longer message
        } else {
          successMessage.set(`Successfully downloaded Minecraft ${result.version} client files`);
          setTimeout(() => successMessage.set(''), 3000);
        }
        
        // Re-check client synchronization after download
        await checkClientSynchronization();
      } else {
        clientSyncStatus = 'needed';
        errorMessage.set('Failed to download client files: ' + result.error);
        setTimeout(() => errorMessage.set(''), 5000);
      }
    } catch (err) {
      clientSyncStatus = 'needed';
      errorMessage.set('Error downloading client files: ' + err.message);
      setTimeout(() => errorMessage.set(''), 5000);
    } finally {
      isDownloadingClient = false;
      // Trigger a sync check after download completes without disrupting ready status
      setTimeout(async () => {
        // Only perform sync check if we haven't already cleared the server info
        if (serverInfo && serverInfo.allClientMods && serverInfo.allClientMods.length > 0) {
          const wasReady = downloadStatus === 'ready';
          if (!wasReady) {
            downloadStatus = 'checking-updates';
          }
          
          await checkSyncStatus();
          
          // If we were ready before and still checking, restore ready status
          if (wasReady && downloadStatus === 'checking-updates') {
            downloadStatus = 'ready';
          }
        }
      }, 1000);
    }
  }
  
  // Clear and re-download client files (smart repair)
  async function redownloadClient() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!serverInfo?.minecraftVersion) {
      errorMessage.set('No Minecraft version specified by server');
      setTimeout(() => errorMessage.set(''), 5000);
      return;
    }
    
    try {
      
      // Clear existing client files first (smart repair - preserves libraries/assets)
      const clearResult = await invokeLegacyContent('minecraft-clear-client', {
        clientPath: instance.path,
        minecraftVersion: serverInfo.minecraftVersion
      });
      
      if (clearResult.success) {
        successMessage.set(`Client repair started: ${clearResult.message}`);
        setTimeout(() => successMessage.set(''), 3000);
        
        // Force re-check to show "needed" status
        clientSyncStatus = 'needed';
        
        // Then download fresh files
        await downloadClient();
      } else {
        errorMessage.set('Failed to clear client files: ' + clearResult.error);
        setTimeout(() => errorMessage.set(''), 5000);
      }
      
    } catch (err) {
      errorMessage.set('Error clearing client files: ' + err.message);
      setTimeout(() => errorMessage.set(''), 5000);
    }
  }

  // Full clear and re-download (everything including libraries and assets)
  async function redownloadClientFull() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!serverInfo?.minecraftVersion) {
      errorMessage.set('No Minecraft version specified by server');
      setTimeout(() => errorMessage.set(''), 5000);
      return;
    }
    
    try {
      
      // Clear ALL client files (full clear)
      const clearResult = await invokeLegacyContent('minecraft-clear-client-full', {
        clientPath: instance.path,
        minecraftVersion: serverInfo.minecraftVersion
      });
      
      if (clearResult.success) {
        successMessage.set(`Full client clear completed: ${clearResult.message}`);
        setTimeout(() => successMessage.set(''), 5000);
        
        // Force re-check to show "needed" status
        clientSyncStatus = 'needed';
        
        // Then download fresh files
        await downloadClient();
      } else {
        errorMessage.set('Failed to clear client files: ' + clearResult.error);
        setTimeout(() => errorMessage.set(''), 5000);
      }
      
    } catch (err) {
      errorMessage.set('Error clearing client files: ' + err.message);
      setTimeout(() => errorMessage.set(''), 5000);
    }
  }
    // Launch Minecraft client
  async function launchMinecraft(showDebugTerminal = false, maxMemoryGB = 2) {
    const launchScope = getAsyncScope();
    const launchInstance = instance;
    const request = ++launchRequestSequence;
    const currentLaunch = () => isCurrentAsyncScope(launchScope) && request === launchRequestSequence;
    const offlineLaunch = authStatus === 'offline';
    const offlineUsername = username;
    if (!legacyContentAllowed() && !(packState?.clientId === instance?.id && packState?.status === 'ready' && packState?.verified === true)) {
      errorMessage.set('Review and verify the matching client pack before launching.');
      return;
    }
    const normalizedMaxMemoryGB = Math.min(Math.max(Number(maxMemoryGB) || 2, 0.5), 64);

    logger.info('Launching Minecraft client', {
      category: 'ui',
      data: {
        component: 'ClientInterface',
        function: 'launchMinecraft',
        showDebugTerminal,
        maxMemoryGB: normalizedMaxMemoryGB,
        authStatus,
        clientSyncStatus,
        downloadStatus
      }
    });
    
    if (!hasClientIdentity()) {
      logger.warn('Cannot launch - authentication required', {
        category: 'ui',
        data: {
          component: 'ClientInterface',
          function: 'launchMinecraft',
          authStatus
        }
      });
      errorMessage.set('Choose a Microsoft account or an offline profile first');
      setTimeout(() => errorMessage.set(''), 5000);
      return;
    }
    
    if (legacyContentAllowed() && clientSyncStatus === 'needed') {
      errorMessage.set('Minecraft client files need to be downloaded first');
      setTimeout(() => errorMessage.set(''), 5000);
      return;
    }
    
    if (legacyContentAllowed() && downloadStatus === 'needed') {
      errorMessage.set('Required mods need to be downloaded first');
      setTimeout(() => errorMessage.set(''), 5000);
      return;
    }
    
    isLaunching = true;
    ownedLaunchScope=launchScope;
    launchStatus = 'launching';
    launchProgress = { type: 'Preparing', task: offlineLaunch ? 'Preparing offline profile...' : 'Refreshing authentication...', total: 0 };
    
    try {
      // CRITICAL FIX: Proactively refresh authentication before every launch
      // This ensures we never launch with stale/expired tokens

      
      const refreshResult = offlineLaunch ? { success: true } : await window.electron.invoke('minecraft-check-refresh-auth', {
        clientPath: launchInstance.path
      });
      if (!currentLaunch()) return;
      if (!legacyContentAllowed() && !(packState?.status === 'ready' && packState?.verified === true)) throw new Error('The matching pack requirement changed. Refresh and review it before launching.');
      
      if (!refreshResult.success) {
        // Authentication refresh failed - require re-authentication
        isLaunching = false;
        launchStatus = 'ready';
        const refreshErrorMessage = getReadableErrorMessage(refreshResult?.error);
        
        if (refreshResult.requiresAuth || refreshErrorMessage.includes('re-authenticate')) {
          authStatus = 'needs-auth';
          username = '';
          authData = null;
          errorMessage.set('Your Microsoft authentication has expired. Please re-authenticate in the Settings tab.');
        } else {
          errorMessage.set(`Authentication refresh failed: ${refreshErrorMessage}. Please try re-authenticating in Settings.`);
        }
        setTimeout(() => errorMessage.set(''), 8000);
        return;
      }
      
      if (refreshResult.refreshed) {

        successMessage.set('Authentication refreshed successfully');
        setTimeout(() => successMessage.set(''), 2000);
      } else {

      }
      
      // Update launch progress after auth refresh
      launchProgress = { type: 'Preparing', task: 'Initializing launcher...', total: 0 };
      
      const minecraftPort = serverInfo?.minecraftPort || '25565';
      const memoryInMB = Math.round(normalizedMaxMemoryGB * 1024);
      
      const launchRequest = legacyContentAllowed() ? {
        clientPath: launchInstance.path,
        minecraftVersion: serverInfo?.minecraftVersion || '1.20.1',
        serverIp: instance.serverIp,
        serverPort: minecraftPort, // This is the Minecraft game server port, not management port
        managementPort: instance.serverPort,
        clientName: instance.clientName,
        requiredMods,
        serverInfo,
        maxMemory: memoryInMB, // Convert GB to MB for launcher
        showDebugTerminal // Add debug terminal setting
      } : {clientPath:launchInstance.path,maxMemory:memoryInMB,showDebugTerminal};
      if (offlineLaunch) {
        launchRequest.authMode = 'offline';
        launchRequest.offlineUsername = offlineUsername;
      }
      const result = await window.electron.invoke('minecraft-launch', launchRequest);
      if (!currentLaunch()) return;
      
      if (result.success) {
        launchStatus = 'running';
        isLaunching = false;
        successMessage.set('Minecraft launched successfully!');
        setTimeout(() => successMessage.set(''), 3000);
      } else {
        launchStatus = 'error';
        isLaunching = false;
        
        // Handle specific error types
        let errorMsg = result.error || 'Unknown launch error';
        
        if (!offlineLaunch && (errorMsg.includes('Authentication expired') || errorMsg.includes('authserver.mojang.com') || errorMsg.includes('Invalid session') || errorMsg.includes('invalid session'))) {
          // Even though we refreshed, if we still get auth errors, require re-authentication
          authStatus = 'needs-auth';
          username = '';
          authData = null;
          errorMsg = 'Authentication failed after refresh. Please re-authenticate in the Settings tab.';
        } else if (errorMsg.includes('EMFILE') || errorMsg.includes('too many files')) {
          errorMsg = 'Too many files are open. Please close other applications and try again.';
        } else if (errorMsg.includes('ENOENT') || errorMsg.includes('not found')) {
          errorMsg = 'Minecraft client files may be corrupted. Try re-downloading via Settings -> Repair Client.';
        } else if (errorMsg.includes('Java') || errorMsg.includes('JVM')) {
          errorMsg = 'Java runtime error. Please ensure you have Java installed.';
        }
        
        errorMessage.set(errorMsg);
        setTimeout(() => errorMessage.set(''), 8000); // Longer timeout for detailed error messages
      }
    } catch (err) {
      if (!currentLaunch()) return;
      launchStatus = 'error';
      isLaunching = false;
      
      let errorMsg = err.message || 'Unknown launch error';
      
      // Handle network errors
      if (errorMsg.includes('ENOTFOUND') || errorMsg.includes('network')) {
        errorMsg = 'Network connection error. Please check your internet connection and try again.';
      } else if (!offlineLaunch && (errorMsg.includes('Authentication') || errorMsg.includes('Invalid session') || errorMsg.includes('invalid session'))) {
        authStatus = 'needs-auth';
        username = '';
        authData = null;
        errorMsg = 'Authentication error. Please re-authenticate in the Settings tab.';
      }
      
      errorMessage.set('Launch error: ' + errorMsg);
      setTimeout(() => errorMessage.set(''), 8000);
    }
  }
  
  // Stop Minecraft if running
  async function stopMinecraft() {
    const scope = getAsyncScope(), request = ++launchRequestSequence;
    ownedLaunchScope = null;
    try {
      isLaunching = false;
      launchStatus = 'ready';
      
      const result = await window.electron.invoke('minecraft-stop');
      if (!isCurrentAsyncScope(scope) || request !== launchRequestSequence) return;
      
      successMessage.set(result.message || 'Minecraft stopped successfully');
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      if (!isCurrentAsyncScope(scope) || request !== launchRequestSequence) return;
      launchStatus = 'ready'; // Reset status anyway
      errorMessage.set('Error stopping Minecraft: ' + err.message);
      setTimeout(() => errorMessage.set(''), 5000);
    }
  }


  
  // Set up launcher event listeners
  function setupLauncherEvents() {    // Download events
    // Real-time server status (browser panel + desktop). Previously the client tab only refreshed
    // status every manual/5m check causing lag. Listening to server-status events (emitted by
    // Electron safeSend or panel-shim poll) keeps $clientState.minecraftServerStatus in sync.
    try {
      if (window.electron && typeof window.electron.on === 'function') {
        listenLauncher('server-status', (rawStatus) => {
          const expectedServerInstanceId = serverInfo?.instanceId || null;

          if (!rawStatus || typeof rawStatus !== 'object') {
            return;
          }

          if (!expectedServerInstanceId) {
            return;
          }

          if (
            rawStatus.instanceId &&
            rawStatus.instanceId !== expectedServerInstanceId
          ) {
            return;
          }

          const status = typeof rawStatus.status === 'string'
            ? rawStatus.status
            : (typeof rawStatus.isRunning === 'boolean'
              ? (rawStatus.isRunning ? 'running' : 'stopped')
              : 'unknown');

          setMinecraftServerStatus(status === 'running' ? 'running' : (status === 'stopped' ? 'stopped' : 'unknown'));
          // When server transitions to running fetch fresh server info (mods/version) silently
          if (status === 'running') {
            try {
              const st = get(clientState);
              if (st.connectionStatus === 'connected') {
                getServerInfo(true).catch(() => {});
              }
            } catch { /* ignore */ }
          }
        });
      }
    } catch { /* ignore listener setup errors */ }

    // Global launch/download/report payloads lack client + operation provenance.
    // Apply scoped invoke outcomes instead of attributing these events to a local request.
    // Close signals are hints only: an authoritative matching status must confirm exit.
    listenLauncher('launcher-minecraft-closed', () => {void refreshLauncherStatus();});
    listenLauncher('launcher-minecraft-stopped', () => {void refreshLauncherStatus();});
    
    // Listen for server version changes to re-check app compatibility
    listenLauncher('server-version-changed', (data) => {
      const expectedServerInstanceId = serverInfo?.instanceId || null;
      if (
        data &&
        (
          (expectedServerInstanceId && data.instanceId === expectedServerInstanceId)
          || (!expectedServerInstanceId && data.port && data.port.toString() === instance.serverPort)
        )
      ) {
        // This event is for our server, check app version compatibility
        setTimeout(() => {
          checkAppVersionCompatibility();
        }, 1000); // Small delay to ensure server is ready
      }
    });
  }
  
  // Clean up event listeners
  function cleanupLauncherEvents() {
    launcherListenerRemovers.forEach(remove => remove());
    launcherListenerRemovers=[];
  }
  function setupChecks() {
    // Check connection immediately
    connectToServer();

    // Set up periodic connection check with backoff - ONLY if disconnected AND component is visible
    connectionCheckInterval = setInterval(() => {
      if ($clientState.connectionStatus === 'disconnected' && 
          $clientState.activeTab === 'play' && 
          document.visibilityState === 'visible') {
        connectToServer();
      }
    }, 60000); // Every 60 seconds
      
    // Set up periodic server status check - ONLY if connected AND component is visible (reduced frequency)
    // Revert to low-frequency background check (every 5 minutes) – we now do an immediate
    // direct status probe on manual refresh / tab activation for accuracy.
    statusCheckInterval = setInterval(() => {
      if ($clientState.connectionStatus === 'connected' &&
          $clientState.activeTab === 'play' &&
          document.visibilityState === 'visible') {
        checkServerStatus(true); // Silent periodic validation
      }
    }, 300000); // 5 minutes

    // Set up periodic mod synchronization check - ONLY if connected and not busy AND component is visible (reduced frequency)
    const modCheckInterval = setInterval(() => {
      if ($clientState.connectionStatus === 'connected' && 
          hasClientIdentity() &&
          !isDownloadingClient && !isDownloadingMods && !isCheckingSync &&
          $clientState.activeTab === 'play' && 
          document.visibilityState === 'visible') {
        requestPlayTabSync({ silentRefresh: true, delayMs: 24 });
      }
    }, 300000); // Every 5 minutes (reduced from 1 minute)

    // Note: Removed periodic authentication refresh as it was too aggressive
    // Authentication will be checked/refreshed automatically when launching Minecraft
    // This matches the behavior of other Minecraft launchers like ATLauncher
    
    // Set up periodic launcher status check - ONLY when Minecraft is running
    const launcherStatusInterval = setInterval(() => {void refreshLauncherStatus();}, 15000);
    // Return cleanup function
    return () => {
      if (connectionCheckInterval) clearInterval(connectionCheckInterval);
      if (statusCheckInterval) clearInterval(statusCheckInterval);
      if (launcherStatusInterval) clearInterval(launcherStatusInterval);
      if (modCheckInterval) clearInterval(modCheckInterval);    };
  }    // Reactive statement to refresh mod sync when switching to Play tab
  // Quick reactive server status refresh when switching to Play tab or regaining visibility
  // Direct status fetch helper for immediate accuracy (bypasses slower /info propagation)
  async function fetchImmediateStatus(scope = getAsyncScope()) {
    if (!isCurrentAsyncScope(scope)) return null;
    // Try regardless of connection status (could be race where we haven't marked connected yet)
    try {
  const primaryPort = instance.serverPort; // management server port (often 8080)
  const panelPortsToTry = [primaryPort]; // no implicit 8081 probe; browser panel not used in client instance
      let anyRunning = false;
      let sawDefinite = false; // saw at least one ok response
      let lastMapped = null;
      for (const p of panelPortsToTry) {
        try {
          const res = await fetchManagementRead('/api/server/status', 2200, scope);
          if (res.status === 404) continue; // skip to next port
          if (res.ok) {
            const data = res.data;
            if (!isCurrentAsyncScope(scope)) return null;
            if (data && typeof data.isRunning === 'boolean') {
              sawDefinite = true;
              if (data.isRunning) anyRunning = true;
              // Keep last mapped for potential stopped state only if we never see running
              lastMapped = data.isRunning ? 'running' : (lastMapped === 'running' ? 'running' : 'stopped');
              // Early exit optimization: if we already found running, no need to query remaining
              if (data.isRunning) break;
            }
          }
        } catch { /* silent per port */ }
      }
      if (sawDefinite) {
        const desired = anyRunning ? 'running' : lastMapped || 'stopped';
        const current = get(clientState).minecraftServerStatus;
        if (desired !== current) {
          // Avoid flicker: if current is running and desired is stopped but we only saw one source,
          // require confirmation (sawDefinite && !anyRunning already) across multiple ports.
          if (!(current === 'running' && desired === 'stopped' && panelPortsToTry.length > 1 && anyRunning === false)) {
            setMinecraftServerStatus(desired);
          }
        }
        return desired;
      }
    } catch (error) {
      if (!error?.stale) {
        // overall silent
      }
    }
    return null;
  }

  let acceleratedProbeActive = false;
  async function acceleratedStatusProbe(maxMs = 12000, scope = getAsyncScope()) {
    if (acceleratedProbeActive) return;
    acceleratedProbeActive = true;
    const start = Date.now();
    const initial = get(clientState).minecraftServerStatus;
    let attempt = 0;
    while (Date.now() - start < maxMs && isCurrentAsyncScope(scope)) {
      const result = await fetchImmediateStatus(scope);
      attempt++;
      if (result && result !== initial) break;
      const delay = Math.min(1500, 700 + attempt * 120); // gentle backoff
      await new Promise(r => setTimeout(r, delay));
    }
    acceleratedProbeActive = false;
  }

  // Enhanced manual / activation refresh logic
  $: if ($clientState.activeTab === 'play') {
    const now = Date.now();
    if (now - lastQuickStatusCheck > 4000) {
      lastQuickStatusCheck = now;
      if ($clientState.connectionStatus === 'connected') {
  const scope = getAsyncScope();
  // Fast probe + accelerated follow-up to catch transition within seconds
  fetchImmediateStatus(scope).then(() => acceleratedStatusProbe(10000, scope));
  getServerInfo(true, scope); // silent; may update required mods/version
      } else if ($clientState.connectionStatus === 'disconnected') {
        connectToServer();
      }
    }
    if (!visibilityListenerAdded) {
      visibilityListenerAdded = true;
      try {
        visibilityChangeHandler = () => {
          if (document.visibilityState === 'visible' && get(clientState).activeTab === 'play') {
            const scope = getAsyncScope();
            fetchImmediateStatus(scope).then(() => acceleratedStatusProbe(8000, scope));
            getServerInfo(true, scope);
          }
        };
        document.addEventListener('visibilitychange', visibilityChangeHandler);
      } catch { /* ignore */ }
    }
  }

  $: if (
    packState?.status === 'unmanaged' && $clientState.activeTab === 'mods' &&
    instance?.path &&
    serverInfo?.minecraftVersion
  ) {
    const autoCompatibilityKey = `${instance.path}:${serverInfo.minecraftVersion}`;
    if (autoCompatibilityKey !== lastAutoCompatibilityCheckKey) {
      scheduleAutoCompatibilityCheck();
    }
  }
  
  onMount(() => {
    interfaceMounted = true;
    activeClientKey = instanceKey;
    logger.info('ClientInterface component mounted', {
      category: 'ui',
      data: {
        component: 'ClientInterface',
        function: 'onMount',
        instancePath: instance?.path,
        instanceId: instance?.id,
        instanceName: instance?.name,
        serverIp: instance?.serverIp,
        serverPort: instance?.serverPort
      }
    });

    invalidateAsyncScope();
    setConnectionStatus('disconnected');
    setManagementServerStatus('unknown');
    setMinecraftServerStatus('unknown');
    clearAppVersions();
    
    // Initialize client functionality
    setupLauncherEvents();
    
    // Load any persisted mod state so the Play tab reflects accurate
    // synchronization status before visiting the Mods tab
    // Legacy persisted mod hydration starts only after main classifies unmanaged.

    const cleanupChecks = setupChecks();
    
    // Handle persistent mod state errors
    window.electron.on('mod-state-persistence-error', (errorData) => {
      if (errorData && errorData.message) {
        errorMessage.set(`Mod State Error: ${errorData.message}`);
        setTimeout(() => errorMessage.set(''), 8000);
      }
    });
    
    // Return cleanup function
    return () => {
      interfaceMounted = false;
      if (cleanupChecks) cleanupChecks();
      clearPlayTabSyncSchedule();
      clearAutoCompatibilitySchedule();
      clearPostDownloadVerificationSchedule();
      if (visibilityChangeHandler) {
        try {
          document.removeEventListener('visibilitychange', visibilityChangeHandler);
        } catch {
          // Ignore visibility listener cleanup issues
        }
        visibilityChangeHandler = null;
      }
      visibilityListenerAdded = false;
      invalidateAsyncScope();
      cleanupLauncherEvents();
    };
  });
  
  // Settings functions
  function promptDelete() {
    showDeleteConfirmation = true;
  }

  // Handle authentication state changes from child components
  function handleAuthStateChanged(event) {
    if (isLaunching || launchStatus === 'running' || launchStatus === 'launching') return;
    authRequestSequence += 1;
    const { authStatus: newAuthStatus, username: newUsername, authData: newAuthData } = event.detail;
    authStatus = newAuthStatus;
    username = newUsername;
    authData = newAuthData;
  }

  function handleInviteLinkUpdated(event) {
    const updates = event.detail || {};
    instance = {
      ...instance,
      serverIp: updates.serverIp || instance.serverIp,
      serverPort: updates.serverPort || instance.serverPort,
      serverProtocol: updates.serverProtocol || instance.serverProtocol,
      inviteSecret: updates.inviteSecret || instance.inviteSecret,
      managementCertFingerprint: typeof updates.managementCertFingerprint === 'string'
        ? updates.managementCertFingerprint
        : instance.managementCertFingerprint
    };
    dispatch('instance-updated', {
      id: instance.id,
      path: instance.path,
      serverIp: instance.serverIp,
      serverPort: instance.serverPort,
      serverProtocol: instance.serverProtocol,
      inviteSecret: instance.inviteSecret,
      managementCertFingerprint: instance.managementCertFingerprint
    });
    invalidateAsyncScope();
    setConnectionStatus('disconnected');
    connectToServer({ forceRegistration: true });
  }
  
  async function confirmDelete() {
    try {
      showDeleteConfirmation = false;
      
      const res = await window.electron.invoke('delete-instance', { 
        id: instance.id, 
        deleteFiles 
      });
      
      if (res.success) {
        if (res.warning) {
          errorMessage.set(res.warning);
          setTimeout(() => errorMessage.set(''), 5000);
        }
        dispatch('deleted', { id: instance.id });
      } else {
        errorMessage.set('Delete failed: ' + (res.error || 'Unknown error'));
        setTimeout(() => errorMessage.set(''), 5000);
      }
    } catch (err) {
      errorMessage.set('Error deleting instance: ' + (err.message || 'Unknown error'));
      setTimeout(() => errorMessage.set(''), 5000);
    }
  }

  async function openClientFolder() {
    if (!instance?.path) return;

    if (window._folderOpenInProgress) {
      return;
    }

    window._folderOpenInProgress = true;

    try {
      await openFolder(instance.path);
    } finally {
      setTimeout(() => {
        window._folderOpenInProgress = false;
      }, 1000);
    }
  }
  
  // Prevent sync check when downloads are in progress
  async function checkSyncStatus() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (isDownloadingClient || isDownloadingMods || isCheckingSync) {
      return;
    }

    if (!instance?.path || !serverInfo?.minecraftVersion) {
      return;
    }

    isCheckingSync = true;
    
    // Remember the current status to be conservative about changes
    const previousStatus = downloadStatus;

    try {
      // Refresh client and mod synchronization separately
      await checkClientSynchronization();
      await checkModSynchronization();

      // Be very conservative about status changes - only change if there's a clear issue
      if (clientSyncStatus !== 'ready') {
        downloadStatus = 'needs-client';
      } else if (modSyncStatus?.synchronized) {
        // If mods are synchronized and we were ready/checking, stay that way
        if (previousStatus === 'ready' || previousStatus === 'checking-updates') {
          downloadStatus = previousStatus;
        } else {
          downloadStatus = 'ready';
        }
      } else {
        // Only change from ready/checking states if there's actually work to do
        const hasActualWork = (modSyncStatus?.missingMods?.length || 0) > 0 || 
                            (modSyncStatus?.outdatedMods?.length || 0) > 0 ||
                            (modSyncStatus?.requiredRemovals?.length || 0) > 0 ||
                            (modSyncStatus?.optionalRemovals?.length || 0) > 0 ||
                            (modSyncStatus?.clientModUpdates?.length || 0) > 0;
        
        if (hasActualWork) {
          downloadStatus = 'needs-mods';
        } else if (previousStatus === 'ready' || previousStatus === 'checking-updates') {
          // If no actual work and we were in a good state, preserve it
          downloadStatus = previousStatus;
        } else {
          downloadStatus = 'ready';
        }
      }

    } catch (error) {
      // Only change to error if we weren't in a good state
      if (previousStatus !== 'ready' && previousStatus !== 'checking-updates') {
        downloadStatus = 'error';
      }
    } finally {
      isCheckingSync = false;
    }
  }
  // Handle acknowledging all dependencies at once
  async function onAcknowledgeAllDependencies() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!modSyncStatus?.acknowledgments) return;

    try {
      const acknowledgedFiles = [];
      
      for (const ack of modSyncStatus.acknowledgments) {
        await invokeLegacyContent('minecraft-acknowledge-dependency', {
          clientPath: instance.path,
          modFileName: ack.fileName
        });
        acknowledgedFiles.push(ack.fileName);
      }

      // Update acknowledged deps store
        acknowledgedDeps.update(set => {
          const updated = new SvelteSet(set);
        acknowledgedFiles.forEach(fileName => {
          updated.add(fileName.toLowerCase());
        });
          return updated;
        });

      // Remove from server-managed files
      removeServerManagedFiles(acknowledgedFiles);

      // Refresh after acknowledging all
      await checkModSynchronization();
      
      // Check if any newly acknowledged mods need version updates
      await checkClientModVersionCompatibility();

      successMessage.set('All dependencies acknowledged successfully');
    } catch (error) {
      errorMessage.set('Failed to acknowledge dependencies: ' + error.message);
    }
  }

  // Handle compatibility dialog actions
  function handleCompatibilityDialogContinue() {
    showCompatibilityDialog = false;
    compatibilityReport = null;
  }

  async function handleCompatibilityDialogUpdateMods() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!compatibilityReport?.needsUpdate) return;
    
    try {
      for (const mod of compatibilityReport.needsUpdate) {
        await invokeLegacyContent('install-client-mod', {
          id: mod.projectId,
          name: mod.name,
          selectedVersionId: mod.versionId,
          clientPath: instance.path,
          forceReinstall: true
        });
      }
      
      showCompatibilityDialog = false;
      await checkModSynchronization();
      successMessage.set('Client mods updated successfully');
    } catch (error) {
      errorMessage.set('Failed to update client mods: ' + error.message);
    }
  }

  async function handleCompatibilityDialogDisableIncompatible() {
    if (!legacyContentAllowed()) return {skipped:true,reason:'matching-pack'};
    const invokeLegacyContent = scopedLegacyContentInvoker();
    if (!compatibilityReport?.incompatible) return;
    
    try {
      for (const mod of compatibilityReport.incompatible) {
        await invokeLegacyContent('disable-client-mod', {
          clientPath: instance.path,
          fileName: mod.fileName
        });
      }
      
      showCompatibilityDialog = false;
      await checkModSynchronization();
      successMessage.set('Incompatible client mods disabled successfully');
    } catch (error) {
      errorMessage.set('Failed to disable incompatible mods: ' + error.message);
    }  }

  // ...existing code...

  // Handle show-message events from child components
  function handleShowMessage(event) {
    const { type, message } = event.detail;
    
    if (type === 'success' || type === 'info') {
      successMessage.set(message);
      setTimeout(() => successMessage.set(''), 5000);
    } else if (type === 'error') {
      errorMessage.set(message);
      setTimeout(() => errorMessage.set(''), 5000);
    }
  }
</script>

<style>
  .client-wrapper {
    width: 100%;
    background: #1a1a1a; /* Match app background */
  }

  /* Remove client-container - make this direct like server's tab-content */
  .client-interface {
    padding: 0.25rem 2rem 2rem 2rem; /* Same as server tab-content padding */
    position: relative;
    box-sizing: border-box;
    min-height: auto;
  }

  .client-content {
    /* Match server's content-panel exactly */
    width: var(--content-area-width) !important; /* 800px like content-panel */
    max-width: 100%;
    margin: 0 auto;
    box-sizing: border-box !important;
    padding: 0 !important; /* Let child components handle their own padding */
  }

  .download-source-banner {
    width: var(--content-area-width);
    max-width: 100%;
    margin: 0 auto 0.75rem auto;
    padding: 0.75rem 0.875rem;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 0.75rem;
    box-sizing: border-box;
    border: 1px solid rgba(245, 158, 11, 0.35);
    border-radius: 8px;
    background: rgba(245, 158, 11, 0.1);
    color: #f8fafc;
  }

  .download-source-copy {
    display: flex;
    flex-direction: column;
    gap: 0.2rem;
    min-width: 0;
    font-size: 0.875rem;
    line-height: 1.35;
  }

  .download-source-copy span {
    color: #cbd5e1;
  }

  .download-source-actions {
    display: flex;
    align-items: center;
    gap: 0.5rem;
    flex-shrink: 0;
  }

  .source-action,
  .source-dismiss {
    height: 2rem;
    border: 1px solid rgba(148, 163, 184, 0.28);
    border-radius: 6px;
    background: rgba(15, 23, 42, 0.72);
    color: #f8fafc;
    font-size: 0.8125rem;
    cursor: pointer;
  }

  .source-action {
    padding: 0 0.75rem;
  }

  .source-action.primary {
    border-color: rgba(16, 185, 129, 0.5);
    background: rgba(16, 185, 129, 0.18);
  }

  .source-action:disabled {
    opacity: 0.55;
    cursor: not-allowed;
  }

  .source-dismiss {
    width: 2rem;
    padding: 0;
  }

  @media (max-width: 760px) {
    .download-source-banner,
    .download-source-actions {
      align-items: stretch;
      flex-direction: column;
    }

    .source-action,
    .source-dismiss {
      width: 100%;
    }
  }
</style>

<div class="client-wrapper">
  <ClientHeader {tabs} {onOpenAppSettings} />
  <div class="client-interface">
  {#if pendingDownloadSourceSwitch}
    <div class="download-source-banner">
      <div class="download-source-copy">
        <strong>{getDownloadSourceLabel(pendingDownloadSourceSwitch.attemptedSource)} download failed.</strong>
        <span>Retry in a few minutes, or switch source for this download.</span>
      </div>
      <div class="download-source-actions">
        <button
          type="button"
          class="source-action"
          disabled={isDownloadingMods || downloadStatus === 'downloading'}
          on:click={() => onDownloadModsClick({ applyRemovals: pendingDownloadSourceSwitch.applyRemovals })}
        >
          Retry {getDownloadSourceLabel(pendingDownloadSourceSwitch.attemptedSource)}
        </button>
        <button
          type="button"
          class="source-action primary"
          disabled={isDownloadingMods || downloadStatus === 'downloading'}
          on:click={() => onDownloadModsClick({
            applyRemovals: pendingDownloadSourceSwitch.applyRemovals,
            downloadSourceOverride: pendingDownloadSourceSwitch.fallbackSource
          })}
        >
          Use {getDownloadSourceLabel(pendingDownloadSourceSwitch.fallbackSource)}
        </button>
        <button
          type="button"
          class="source-dismiss"
          aria-label="Dismiss source switch"
          on:click={() => pendingDownloadSourceSwitch = null}
        >
          x
        </button>
      </div>
    </div>
  {/if}
  <div class="client-content">
    <ClientModpackPanel bind:this={matchingPackPanel} clientId={instance?.id || ''} destinationLabel={`${instance?.name || 'Client'} — ${instance?.path || ''}`} on:state={handlePackState} />
    {#if $clientState.activeTab === 'play'}
      <PlayTab
        {packState}
        {authStatus}
        {authenticateWithMicrosoft}
        {selectOfflineProfile}
        {checkAuthentication}
        {username}
        {authData}
        {serverInfo}
        {requiredMods}
        {clientSyncStatus}
        {clientSyncInfo}
        {downloadStatus}
        {modSyncStatus}
        {filteredAcknowledgments}
        {downloadClient}
        {onDownloadModsClick}
        {onAcknowledgeAllDependencies}

  assetsWork={assetsWork}
  isDownloadingAssets={isDownloadingAssets}
  downloadMissingShaders={downloadMissingShaders}
  downloadMissingResourcePacks={downloadMissingResourcePacks}
  updateOutdatedShaders={updateOutdatedShaders}
  updateOutdatedResourcePacks={updateOutdatedResourcePacks}
  removeRemovableShaders={removeRemovableShaders}
  removeRemovableResourcePacks={removeRemovableResourcePacks}

        {isLaunching}
        {launchStatus}
        {launchMinecraft}
        {stopMinecraft}
        {launchProgress}
        {downloadProgress}
        {downloadSpeed}
        {currentDownloadFile}
        {fileProgress}
        {clientDownloadProgress}
        {handleRefreshFromDashboard}
        {lastCheck}
        {isChecking}
      />
    {:else if $clientState.activeTab === 'mods'}
      {#if modsTabOpen}
      <ModsTab
        {instance}
        bind:clientModManagerComponent
        {modSyncStatus}
        {downloadStatus}
        {getServerInfo}
        {refreshMods}
        {filteredAcknowledgments}
        clientModVersionUpdates={$clientState.clientModVersionUpdates}
      />
      {:else}<p role="status">Managed pack content is reviewed in Matching client pack.</p>{/if}
    {:else if $clientState.activeTab === 'settings'}
      <SettingsTab
        {packState}
        {instance}
        {authStatus}
        {authData}
        {username}
        {authenticateWithMicrosoft}
        {selectOfflineProfile}
        identityLocked={isLaunching || launchStatus === 'running' || launchStatus === 'launching'}
        {openClientFolder}
        bind:deleteFiles
        {promptDelete}
        {serverInfo}
        {clientSyncStatus}
        {clientSyncInfo}
        {clientDownloadProgress}
        {checkClientSynchronization}
        {redownloadClient}
        {redownloadClientFull}
        on:auth-state-changed={handleAuthStateChanged}
        on:invite-link-updated={handleInviteLinkUpdated}
        on:show-message={handleShowMessage}
      />
    {/if}
  </div>
  </div>
</div>
<!-- Delete Confirmation Dialog -->
<ConfirmationDialog
  bind:visible={showDeleteConfirmation}
  title="Delete Client Instance"
  message={deleteFiles ? 
    `Are you sure you want to delete the client instance "${instance.name}" and ALL CLIENT FILES? This action cannot be undone.` : 
    `Are you sure you want to delete the client instance "${instance.name}"? The client files will remain on disk.`}
  confirmText="Delete"
  cancelText="Cancel"
  confirmType="danger"
  backdropClosable={false}
  on:confirm={confirmDelete}
  on:cancel={() => showDeleteConfirmation = false}
/>

<!-- Client Mod Compatibility Dialog -->
<ClientModCompatibilityDialog
  bind:show={showCompatibilityDialog}
  {compatibilityReport}
  on:continue={handleCompatibilityDialogContinue}
  on:update-mods={handleCompatibilityDialogUpdateMods}
  on:disable-incompatible={handleCompatibilityDialogDisableIncompatible}
/>
