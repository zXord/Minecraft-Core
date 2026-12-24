<script>
  import { createEventDispatcher, onMount, onDestroy } from 'svelte';
  import { get } from 'svelte/store';
  
  import { SvelteSet, SvelteMap } from 'svelte/reactivity';import { fly } from 'svelte/transition';
  
  // Import existing stores
  import {
    installedMods,
    installedModInfo,
    modsWithUpdates,
    expandedInstalledMod,
    isCheckingUpdates,
    isLoading,
    successMessage,
    errorMessage,
    disabledMods,
    disabledModUpdates,
    getCategorizedMods,
    modCategories,
    updateModRequired,
    loadModCategories,
    activeContentType,
    CONTENT_TYPES,
    installedShaders,
    installedResourcePacks,
    installedShaderInfo,
    installedResourcePackInfo,
    loaderType,
    minecraftVersion,
    ignoreUpdate,
    autoUpdateChecksEnabled,
    updateCheckProgress
  } from '../../../stores/modStore.js';
  import { serverState } from '../../../stores/serverState.js';
  import { formatInstallationDate, formatLastUpdated, formatTooltipDate } from '../../../utils/dateUtils.js';
  
  // Import existing API functions
  import { loadMods, loadContent, deleteMod, deleteContent, checkForUpdates, enableAndUpdateMod, fetchModVersions, checkDisabledModUpdates, installMod, queueInstallDownload } from '../../../utils/mods/modAPI.js';
  import { safeInvoke } from '../../../utils/ipcUtils.js';
  import { MANAGED_MOD_EDIT_MESSAGE, modJarEditsBlocked } from '../../../utils/mods/managedModEditPolicy.js';
  import { checkDependencyCompatibility, checkVersionCompatibility } from '../../../utils/mods/modCompatibility.js';
  import { checkModDependencies } from '../../../utils/mods/modDependencyHelper.js';

  
  // Import confirmation dialog
  import ConfirmationDialog from '../../common/ConfirmationDialog.svelte';

  // Import Modrinth matching components
  import ModrinthMatchConfirmation from './ModrinthMatchConfirmation.svelte';
  import ModrinthManualMatchingModal from './ModrinthManualMatchingModal.svelte';
  import { 
    modrinthMatchingActions, 
    confirmedModrinthMatches,
    pendingModrinthConfirmations
  } from '../../../stores/modrinthMatchingStore.js';
  import { clientState } from '../../../stores/clientStore.js';

  // Props
  export let serverPath = '';
  export let modpackManaged = null;
  export let modpackStateGeneration = 0;
  $: modEditsBlocked = modJarEditsBlocked(modpackManaged, $activeContentType);
  $: modEditLockTitle = modEditsBlocked
    ? (modpackManaged === true ? MANAGED_MOD_EDIT_MESSAGE : 'Checking modpack ownership. Individual mod changes are unavailable until ownership is known.')
    : null;
  let componentActive = true;
  onDestroy(() => { componentActive = false; });
  let disabledSaveInProgress = false;
  let disabledHydrationMounted = false;
  let disabledReadSequence = 0;

  // Ownership may finish loading after mount. Retry its disabled-row read for
  // the new context instead of abandoning initialization with the old result.
  $: if (disabledHydrationMounted && componentActive) {
    void hydrateDisabledMods(serverPath, modpackStateGeneration);
  }

  async function hydrateDisabledMods(targetPath, generation) {
    const requestSequence = ++disabledReadSequence;
    if (!targetPath) return;
    try {
      autoUpdateChecksEnabled.loadForPath(targetPath);
      const disabledModsList = await safeInvoke('get-disabled-mods', targetPath);
      if (!componentActive || requestSequence !== disabledReadSequence ||
        targetPath !== serverPath || generation !== modpackStateGeneration) return;
      if (Array.isArray(disabledModsList)) {
        disabledMods.set(new SvelteSet(disabledModsList));
        if (autoUpdateChecksEnabled.getForPath(targetPath)) {
          try { await checkDisabledModUpdates(targetPath); } catch {}
        }
      }
    } catch (error) {
    }
  }

  function captureEditContext() {
    const targetPath = serverPath;
    const generation = modpackStateGeneration;
    const contentType = $activeContentType;
    return { serverPath: targetPath, contentType,
      isCurrent: () => componentActive && targetPath === serverPath && generation === modpackStateGeneration &&
        contentType === $activeContentType && !modJarEditsBlocked(modpackManaged, contentType) };
  }

  async function saveDisabledSet(next) {
    if (!componentActive || modEditsBlocked || disabledSaveInProgress) return false;
    const targetPath = serverPath;
    const generation = modpackStateGeneration;
    disabledSaveInProgress = true;
    try {
      const result = await safeInvoke('save-disabled-mods', targetPath, Array.from(next));
      if (!componentActive || targetPath !== serverPath || generation !== modpackStateGeneration || modEditsBlocked) return false;
      if (result === false || result?.success === false || result?.ok === false) {
        throw new Error(result?.error?.message || result?.error || 'Unable to save disabled mods');
      }
      // Pessimistic commit: a main refusal leaves the previous disabled set intact.
      disabledMods.set(new SvelteSet(next));
      return true;
    } catch (error) {
      if (componentActive && targetPath === serverPath && generation === modpackStateGeneration) {
        errorMessage.set(`Failed to toggle mod: ${error.message}`);
      }
      return false;
    } finally {
      disabledSaveInProgress = false;
    }
  }

  // Event dispatcher
  const dispatch = createEventDispatcher();

  const PROJECT_INFO_CACHE_KEY = 'minecraft-core:project-environment-cache';

  function readPersistedProjectInfoCache() {
    if (typeof localStorage === 'undefined') {
      return {};
    }

    try {
      const rawCache = localStorage.getItem(PROJECT_INFO_CACHE_KEY);
      if (!rawCache) {
        return {};
      }

      const parsedCache = JSON.parse(rawCache);
      if (!parsedCache || typeof parsedCache !== 'object' || Array.isArray(parsedCache)) {
        return {};
      }

      const normalizedCache = {};
      for (const [projectId, value] of Object.entries(parsedCache)) {
        if (!projectId || !value || typeof value !== 'object' || Array.isArray(value)) {
          continue;
        }

        normalizedCache[projectId] = {
          projectId,
          clientSide: value.clientSide ?? null,
          serverSide: value.serverSide ?? null,
          projectType: value.projectType ?? value.project_type ?? null
        };
      }

      return normalizedCache;
    } catch {
      return {};
    }
  }

  // Local state
  let selectedMods = new SvelteSet();
  let installedModVersionsCache = {};
  let projectInfoCache = readPersistedProjectInfoCache();
  let projectInfoLoading = {};
  let projectInfoCacheSaveTimer = null;
  let instanceVersionContext = {
    loader: 'vanilla',
    minecraftVersion: '',
    gameVersion: '',
    useFilter: false
  };
  let lastContextServerPath = '';
  let contextRequestId = 0;
  let lastProjectPrefetchSignature = '';
  let confirmDeleteVisible = false;
  let modToDelete = null;

  let updateAllInProgress = false;
  let checkingCompatibility = false;
  let compatibilityResults = null;
  let compatibilityProgress = { active: false, current: 0, total: 0 };
  let bulkDownloadInProgress = false;
  let bulkDownloadProgress = 0;  
  
  // Initialize drop zone state from localStorage
  let dropZoneCollapsed = localStorage.getItem('minecraft-core-drop-zone-collapsed') === 'true';
  
  // State for enhancements  
  let searchTerm = '';
  let isDragover = false;

  // Get stores 
  const categorizedModsStore = getCategorizedMods();

  // Reactive list of installed info based on content type (ensures proper reactivity on first load)
  $: currentInfoList = $activeContentType === CONTENT_TYPES.SHADERS
    ? $installedShaderInfo
    : $activeContentType === CONTENT_TYPES.RESOURCE_PACKS
      ? $installedResourcePackInfo
      : $installedModInfo;

  // Track if we've attempted to load version info to prevent infinite loops
  let versionLoadAttempted = false;
  let loadingVersionInfo = false;
  // Defer short loads to avoid UI flicker in the Current column
  let showLoadingIndicator = false;
  let loadingTimer = null;
  // Also suppress Modrinth matching UI for a brief window right after load completes
  let suppressMatchingUi = false;
  let suppressTimer = null;
  // Additionally, suppress initial UI swaps right after this component mounts (e.g., when switching tabs)
  let initialUiSuppression = true;
  let initialSuppressionTimer = null;

  // Last-known versions cache to render instantly without flicker
  const LAST_VERSIONS_KEY = 'minecraft-core:last-known-versions';
  let lastVersionsCache = {};
  let saveCacheTimer = null;

  function cacheKey(contentType, server) {
    return `${server || ''}::${contentType || 'MODS'}`;
  }
  function loadLastVersions() {
    try {
      const raw = localStorage.getItem(LAST_VERSIONS_KEY);
      lastVersionsCache = raw ? JSON.parse(raw) : {};
    } catch {
      lastVersionsCache = {};
    }
  }
  function scheduleSaveCache() {
    if (saveCacheTimer) clearTimeout(saveCacheTimer);
    saveCacheTimer = setTimeout(() => {
      try { localStorage.setItem(LAST_VERSIONS_KEY, JSON.stringify(lastVersionsCache)); } catch {}
      saveCacheTimer = null;
    }, 200);
  }
  function setCachedVersion(fileName, version, contentType = $activeContentType) {
    if (!fileName || !version) return;
    const key = cacheKey(contentType, serverPath);
    if (!lastVersionsCache[key]) lastVersionsCache[key] = {};
    if (lastVersionsCache[key][fileName] === version) return;
    lastVersionsCache[key][fileName] = version;
    scheduleSaveCache();
  }
  function getCachedVersion(fileName, contentType = $activeContentType) {
    const key = cacheKey(contentType, serverPath);
    return (lastVersionsCache[key] && lastVersionsCache[key][fileName]) || null;
  }
  function removeCachedVersion(fileName, contentType = $activeContentType) {
    const key = cacheKey(contentType, serverPath);
    if (lastVersionsCache[key] && lastVersionsCache[key][fileName]) {
      delete lastVersionsCache[key][fileName];
      scheduleSaveCache();
    }
  }

  function normalizeConfigValue(value, fallback = '') {
    if (typeof value === 'string') {
      const trimmed = value.trim();
      return trimmed || fallback;
    }

    return fallback;
  }

  function getInstalledVersionLookupKey(projectId, contentType = $activeContentType, overrideContext = null) {
    const normalizedProjectId = projectId || 'no-project';
    const normalizedContentType = contentType || CONTENT_TYPES.MODS;
    const effectiveContext = overrideContext || instanceVersionContext || null;
    const normalizedLoader =
      normalizedContentType === CONTENT_TYPES.MODS
        ? (effectiveContext?.loader || $loaderType || 'vanilla')
        : 'noloader';
    const normalizedVersion =
      effectiveContext?.gameVersion
      || effectiveContext?.minecraftVersion
      || $minecraftVersion
      || 'all';
    return `${serverPath || ''}:${normalizedContentType}:${normalizedProjectId}:${normalizedLoader}:${normalizedVersion}`;
  }

  function isEnvironmentRequired(value) {
    if (typeof value === 'boolean') {
      return value;
    }
    if (typeof value === 'string') {
      const normalized = value.trim().toLowerCase();
      return normalized === 'required' || normalized === 'optional' || normalized === 'supported' || normalized === 'true';
    }
    return false;
  }

  function getRecommendedLocation(modInfo, confirmedMatch, projectInfo = null) {
    const metadata = confirmedMatch?.modrinthData || projectInfo || modInfo || null;
    if (!metadata) {
      return null;
    }

    const supportsClient = isEnvironmentRequired(metadata.clientSide ?? metadata.client_side);
    const supportsServer = isEnvironmentRequired(metadata.serverSide ?? metadata.server_side);

    if (supportsClient && supportsServer) {
      return 'both';
    }
    if (supportsClient) {
      return 'client-only';
    }
    if (supportsServer) {
      return 'server-only';
    }

    return null;
  }

  function getRecommendedLocationLabel(recommendedValue) {
    if (recommendedValue === 'server-only') {
      return 'Server Only';
    }
    if (recommendedValue === 'client-only') {
      return 'Client Only';
    }
    if (recommendedValue === 'both') {
      return 'Client & Server';
    }
    return '';
  }

  function getLocationOptionLabel(optionValue, recommendedValue) {
    const baseLabel = optionValue === 'server-only'
      ? 'Server Only'
      : optionValue === 'client-only'
        ? 'Client Only'
        : optionValue === 'both'
          ? 'Client & Server'
          : 'Select location';

    if (recommendedValue && optionValue === recommendedValue) {
      return `★ ${baseLabel}`;
    }

    return baseLabel;
  }

  function getLocationSelectTitle(recommendedValue) {
    if (!recommendedValue) {
      return 'Choose where this mod should be installed';
    }

    const label = recommendedValue === 'server-only'
      ? 'Server Only'
      : recommendedValue === 'client-only'
        ? 'Client Only'
        : 'Client & Server';

    return `Recommended from mod metadata: ${label}`;
  }

  async function refreshInstanceVersionContext() {
    const requestId = ++contextRequestId;
    const currentServerPath = serverPath;

    if (!currentServerPath) {
      instanceVersionContext = {
        loader: 'vanilla',
        minecraftVersion: '',
        gameVersion: '',
        useFilter: false
      };
      return;
    }

    const config = await safeInvoke('read-config', currentServerPath);

    if (requestId !== contextRequestId || currentServerPath !== serverPath) {
      return;
    }

    const currentVersion = normalizeConfigValue(config?.version);
    instanceVersionContext = {
      loader: normalizeConfigValue(config?.loader, 'vanilla'),
      minecraftVersion: currentVersion,
      gameVersion: currentVersion || undefined,
      useFilter: false
    };
  }

  function normalizeProjectEnvironment(projectInfo) {
    if (!projectInfo) {
      return null;
    }

    return {
      projectId: projectInfo.projectId || projectInfo.id || null,
      clientSide: projectInfo.clientSide ?? projectInfo.client_side ?? null,
      serverSide: projectInfo.serverSide ?? projectInfo.server_side ?? null,
      projectType: projectInfo.projectType ?? projectInfo.project_type ?? null
    };
  }

  function schedulePersistProjectInfoCache() {
    if (typeof localStorage === 'undefined') {
      return;
    }

    if (projectInfoCacheSaveTimer) {
      clearTimeout(projectInfoCacheSaveTimer);
    }

    projectInfoCacheSaveTimer = setTimeout(() => {
      try {
        localStorage.setItem(PROJECT_INFO_CACHE_KEY, JSON.stringify(projectInfoCache));
      } catch {
        // Ignore storage write failures and keep the in-memory cache.
      } finally {
        projectInfoCacheSaveTimer = null;
      }
    }, 100);
  }

  function storeProjectInfoInCache(projectInfo) {
    const normalizedProjectInfo = normalizeProjectEnvironment(projectInfo);
    if (!normalizedProjectInfo?.projectId) {
      return;
    }

    const existingProjectInfo = projectInfoCache[normalizedProjectInfo.projectId];
    if (
      existingProjectInfo
      && existingProjectInfo.clientSide === normalizedProjectInfo.clientSide
      && existingProjectInfo.serverSide === normalizedProjectInfo.serverSide
      && existingProjectInfo.projectType === normalizedProjectInfo.projectType
    ) {
      return;
    }

    projectInfoCache = {
      ...projectInfoCache,
      [normalizedProjectInfo.projectId]: normalizedProjectInfo
    };
    schedulePersistProjectInfoCache();
  }

  async function fetchProjectInfo(projectId) {
    if (!projectId || projectInfoCache[projectId] || projectInfoLoading[projectId]) {
      return;
    }

    projectInfoLoading = {
      ...projectInfoLoading,
      [projectId]: true
    };

    try {
      const projectInfo = await safeInvoke('get-project-info', {
        projectId,
        source: 'modrinth'
      });

      storeProjectInfoInCache(projectInfo);
    } catch (_) {
      // Ignore project metadata errors; location selector falls back gracefully.
    } finally {
      projectInfoLoading = {
        ...projectInfoLoading,
        [projectId]: false
      };
    }
  }

  function getProjectType(projectInfo) {
    const rawProjectType = projectInfo?.projectType ?? projectInfo?.project_type ?? '';
    return typeof rawProjectType === 'string' ? rawProjectType.trim().toLowerCase() : '';
  }

  function mapProjectTypeToContentType(projectType) {
    switch (projectType) {
      case 'shader':
      case 'shaderpack':
        return CONTENT_TYPES.SHADERS;
      case 'resourcepack':
      case 'resource_pack':
        return CONTENT_TYPES.RESOURCE_PACKS;
      case 'mod':
      case 'plugin':
      case 'datapack':
        return CONTENT_TYPES.MODS;
      default:
        return null;
    }
  }

  function getDependencyFallbackContentType(dependencyName = '') {
    const normalizedName = String(dependencyName || '').trim().toLowerCase();

    if (/shader\s?pack|shaderpack|\bshaders\b/.test(normalizedName)) {
      return CONTENT_TYPES.SHADERS;
    }

    if (/resource\s?pack|resourcepack|texture\s?pack|textures\.zip/.test(normalizedName)) {
      return CONTENT_TYPES.RESOURCE_PACKS;
    }

    return CONTENT_TYPES.MODS;
  }

  async function resolveDependencyContentType(dependency) {
    const projectId = dependency?.projectId;
    if (!projectId) {
      return getDependencyFallbackContentType(dependency?.name);
    }

    const cachedProjectInfo = projectInfoCache[projectId];
    if (cachedProjectInfo) {
      const cachedContentType = mapProjectTypeToContentType(getProjectType(cachedProjectInfo));
      if (cachedContentType) {
        return cachedContentType;
      }

      return CONTENT_TYPES.MODS;
    }

    try {
      const projectInfo = await safeInvoke('get-project-info', {
        projectId,
        source: 'modrinth'
      });

      storeProjectInfoInCache(projectInfo);
      const resolvedContentType = mapProjectTypeToContentType(getProjectType(projectInfo));
      return resolvedContentType || CONTENT_TYPES.MODS;
    } catch (_) {
      return CONTENT_TYPES.MODS;
    }
  }

  async function resolveDependencyVersionId(dependency) {
    if (!dependency?.projectId || !dependency.versionRequirement) {
      return null;
    }

    try {
      const loader = instanceVersionContext?.loader || get(loaderType);
      const mcVersion = instanceVersionContext?.minecraftVersion || get(minecraftVersion);
      if (!mcVersion) {
        try {
          await safeInvoke('log-message', {
            level: 'warn',
            category: 'mods',
            message: 'Dependency version fetch without mcVersion',
            data: { projectId: dependency.projectId }
          });
        } catch {}
      }
      try { await safeInvoke('logger-allow-burst', 15000); } catch {}

      const versions = await safeInvoke('get-mod-versions', {
        modId: dependency.projectId,
        source: 'modrinth',
        loader,
        mcVersion
      });

      if (!versions || versions.length === 0) {
        return null;
      }

      const sortedVersions = [...versions].sort((a, b) => {
        const dateA = a.datePublished ? new Date(a.datePublished).getTime() : 0;
        const dateB = b.datePublished ? new Date(b.datePublished).getTime() : 0;
        return dateB - dateA;
      });

      for (const version of sortedVersions) {
        if (checkVersionCompatibility(version.versionNumber, dependency.versionRequirement)) {
          return version.id;
        }
      }

      return sortedVersions[0]?.id || null;
    } catch (_) {
      return null;
    }
  }

  function buildCompatibilityResults(issues, totalChecked) {
    const normalizedIssues = Array.isArray(issues) ? issues : [];
    return {
      totalChecked: totalChecked || 0,
      totalIssues: normalizedIssues.flatMap((item) => item.issues || []).length,
      modsWithIssues: normalizedIssues.length,
      issues: normalizedIssues
    };
  }

  function removeResolvedDependenciesFromCompatibilityResults(projectIds = []) {
    if (!compatibilityResults || !Array.isArray(compatibilityResults.issues)) {
      return;
    }

    const resolvedProjectIds = new Set((projectIds || []).filter(Boolean));
    if (resolvedProjectIds.size === 0) {
      return;
    }

    const remainingIssues = compatibilityResults.issues
      .map((modIssue) => {
        const unresolvedIssues = (modIssue.issues || []).filter((issue) => {
          if (issue?.type !== 'missing') {
            return true;
          }

          const dependencyProjectId = issue?.dependency?.projectId;
          return !dependencyProjectId || !resolvedProjectIds.has(dependencyProjectId);
        });

        if (unresolvedIssues.length === 0) {
          return null;
        }

        return {
          ...modIssue,
          issues: unresolvedIssues
        };
      })
      .filter(Boolean);

    compatibilityResults = buildCompatibilityResults(remainingIssues, compatibilityResults.totalChecked);
  }

  async function prefetchInstalledProjectInfo() {
    if (!serverPath || $activeContentType !== CONTENT_TYPES.MODS) {
      return;
    }

    const projectIds = Array.from(
      new Set(
        currentInfoList
          .map((info) => info?.projectId)
          .filter(Boolean)
      )
    ).sort();

    const signature = `${serverPath}:${projectIds.join('|')}`;
    if (!projectIds.length || signature === lastProjectPrefetchSignature) {
      return;
    }

    lastProjectPrefetchSignature = signature;

    const missingProjectIds = projectIds.filter((projectId) => !projectInfoCache[projectId]);
    if (!missingProjectIds.length) {
      return;
    }

    await Promise.all(missingProjectIds.map((projectId) => fetchProjectInfo(projectId)));
  }

  // Imperative grace handler to avoid reactive loop warnings
  let _prevBusy = false;
  function updateLoadingGrace() {
    const busy = get(isLoading) || loadingVersionInfo;
    // Track transitions to set a short post-load suppression window
    if (!_prevBusy && busy) {
      // Loading started
      if (!loadingTimer) {
        loadingTimer = setTimeout(() => {
          showLoadingIndicator = true;
        }, 250);
      }
      // Cancel any suppression when loading starts again
      if (suppressTimer) {
        clearTimeout(suppressTimer);
        suppressTimer = null;
      }
      suppressMatchingUi = false;
  } else if (_prevBusy && !busy) {
      // Loading just finished
      if (loadingTimer) {
        clearTimeout(loadingTimer);
        loadingTimer = null;
      }
      showLoadingIndicator = false;
      // Start brief suppression to avoid UI flicker as data settles
      suppressMatchingUi = true;
      if (suppressTimer) clearTimeout(suppressTimer);
      suppressTimer = setTimeout(() => {
        suppressMatchingUi = false;
        suppressTimer = null;
      }, 200);
    } else if (!busy) {
      // Idle steady state
      if (loadingTimer) {
        clearTimeout(loadingTimer);
        loadingTimer = null;
      }
      showLoadingIndicator = false;
    }
  _prevBusy = busy;
  }

  // Subscribe to global isLoading changes to keep indicator in sync
  let unsubscribeIsLoading;
  onMount(() => {
  // Load cache on mount
  loadLastVersions();

    // Initial mount suppression to avoid brief UI swap when returning to the tab
    initialUiSuppression = true;
    if (initialSuppressionTimer) clearTimeout(initialSuppressionTimer);
    initialSuppressionTimer = setTimeout(() => {
      initialUiSuppression = false;
      initialSuppressionTimer = null;
    }, 300);

    unsubscribeIsLoading = isLoading.subscribe(() => {
      updateLoadingGrace();
    });
  });

  // Function to check and load version info if needed
  async function checkAndLoadVersionInfo(contentType, serverPathParam) {
    if (versionLoadAttempted || loadingVersionInfo || !serverPathParam || !contentType) {
      return;
    }

    // Get current values without reactive access
    const currentInfo = getCurrentInfoStore();
    let currentItems = [];
    
    try {
      if (contentType === CONTENT_TYPES.SHADERS) {
        currentItems = get(installedShaders) || [];
      } else if (contentType === CONTENT_TYPES.RESOURCE_PACKS) {
        currentItems = get(installedResourcePacks) || [];
      } else {
        currentItems = get(installedMods) || [];
      }
    } catch (error) {
      // Error getting current items
      return;
    }
    
    // If we have installed items but no version info, trigger a refresh
    if (currentItems.length > 0 && (!currentInfo || currentInfo.length === 0 || currentInfo.every(info => !info || !info.versionNumber))) {
      versionLoadAttempted = true;

      
      try {
  loadingVersionInfo = true;
  updateLoadingGrace();
        if (contentType === CONTENT_TYPES.MODS) {
          await loadMods(serverPathParam);
        } else {
          await loadContent(serverPathParam, contentType);
        }
        // Reset the flag after a delay to allow future refreshes if needed
        setTimeout(() => {
          versionLoadAttempted = false;
        }, 2000);
      } catch (error) {
        // Failed to refresh version info
        versionLoadAttempted = false;
      } finally {
  loadingVersionInfo = false;
  updateLoadingGrace();
      }
    }
  }

  // Track content type changes to trigger version loading
  let lastActiveContentType = $activeContentType;

  // Helper function to get the appropriate info store based on content type
  function getCurrentInfoStore() {
    switch ($activeContentType) {
      case CONTENT_TYPES.SHADERS:
        return $installedShaderInfo || [];
      case CONTENT_TYPES.RESOURCE_PACKS:
        return $installedResourcePackInfo || [];
      case CONTENT_TYPES.MODS:
      default:
        return $installedModInfo || [];
    }
  }

  // Update cache whenever fresh version info arrives
  $: if (currentInfoList && currentInfoList.length) {
    for (const info of currentInfoList) {
      if (info && info.fileName && info.versionNumber && info.versionNumber !== 'Unknown') {
        setCachedVersion(info.fileName, info.versionNumber);
      }
    }
  }

  $: if (serverPath !== lastContextServerPath) {
    lastContextServerPath = serverPath;
    installedModVersionsCache = {};
    lastProjectPrefetchSignature = '';
    autoUpdateChecksEnabled.loadForPath(serverPath);
    void refreshInstanceVersionContext();
  }

  $: if (
    serverPath
    && $activeContentType === CONTENT_TYPES.MODS
    && currentInfoList.length > 0
  ) {
    void prefetchInstalledProjectInfo();
  }

  $: if ($activeContentType === CONTENT_TYPES.MODS && $confirmedModrinthMatches.size > 0) {
    for (const confirmedMatch of $confirmedModrinthMatches.values()) {
      if (!confirmedMatch) continue;
      storeProjectInfoInCache({
        projectId: confirmedMatch.projectId || confirmedMatch.modrinthData?.projectId || confirmedMatch.modrinthData?.id,
        clientSide: confirmedMatch.modrinthData?.clientSide ?? confirmedMatch.modrinthData?.client_side,
        serverSide: confirmedMatch.modrinthData?.serverSide ?? confirmedMatch.modrinthData?.server_side,
        projectType: confirmedMatch.modrinthData?.projectType ?? confirmedMatch.modrinthData?.project_type
      });
    }
  }

  // Briefly suppress UI only when content type actually changes
  $: if ($activeContentType !== undefined && $activeContentType !== lastActiveContentType) {
    suppressUiBriefly(250);
    lastActiveContentType = $activeContentType;
  }

  function suppressUiBriefly(ms = 250) {
    // Start suppression for both matching UI and initial placeholders
    suppressMatchingUi = true;
    initialUiSuppression = true;
    if (suppressTimer) clearTimeout(suppressTimer);
    if (initialSuppressionTimer) clearTimeout(initialSuppressionTimer);
    suppressTimer = setTimeout(() => { suppressMatchingUi = false; suppressTimer = null; }, ms);
    initialSuppressionTimer = setTimeout(() => { initialUiSuppression = false; initialSuppressionTimer = null; }, ms);
  }

  // Cleanup any pending timers
  onDestroy(() => {
    if (loadingTimer) {
      clearTimeout(loadingTimer);
      loadingTimer = null;
    }
    if (suppressTimer) {
      clearTimeout(suppressTimer);
      suppressTimer = null;
    }
    if (initialSuppressionTimer) {
      clearTimeout(initialSuppressionTimer);
      initialSuppressionTimer = null;
    }
    if (unsubscribeIsLoading) {
      unsubscribeIsLoading();
      unsubscribeIsLoading = null;
    }
    if (saveCacheTimer) {
      clearTimeout(saveCacheTimer);
      saveCacheTimer = null;
    }
    if (projectInfoCacheSaveTimer) {
      clearTimeout(projectInfoCacheSaveTimer);
      projectInfoCacheSaveTimer = null;
    }
  });



  // Generate enhanced tooltip content with installation date information
  function generateVersionTooltip(modInfo) {
    if (!modInfo || !modInfo.versionNumber) {
      return 'No version information available';
    }

    let tooltip = `Version: ${modInfo.versionNumber}`;
    
    // Add installation date information with improved formatting
    const installDate = modInfo.installationDate || modInfo.installedAt || modInfo.dateInstalled;
    if (installDate) {
      try {
        const friendlyDate = formatTooltipDate(installDate);
        const relativeDate = formatInstallationDate(installDate);
        tooltip += `\n\nInstalled: ${friendlyDate}`;
        tooltip += `\n(${relativeDate})`;
      } catch (error) {
        // Error formatting installation date
        tooltip += `\n\nInstallation date: ${installDate}`;
      }
    } else {
      tooltip += `\n\nInstallation date: Unknown`;
    }
    
    // Add last updated information if different from installation
    if (modInfo.lastUpdated && modInfo.lastUpdated !== installDate) {
      try {
        const friendlyUpdateDate = formatTooltipDate(modInfo.lastUpdated);
        const relativeUpdateDate = formatLastUpdated(modInfo.lastUpdated);
        tooltip += `\n\nLast Updated: ${friendlyUpdateDate}`;
        tooltip += `\n(${relativeUpdateDate})`;
      } catch (error) {
        // Error formatting last updated date
        tooltip += `\n\nLast Updated: ${modInfo.lastUpdated}`;
      }
    }
    
    return tooltip;
  }

  function normalizeFileName(name) {
    if (!name) return '';
    return String(name).split(/[\\/]/).pop();
  }

  function findDisabledUpdate(updates, modName) {
    if (!updates || typeof updates.has !== 'function' || !modName) return null;
    if (updates.has(modName)) return updates.get(modName);
    const normalized = normalizeFileName(modName);
    if (normalized && normalized !== modName && updates.has(normalized)) {
      return updates.get(normalized);
    }
    return null;
  }

  function isDisabledUpdateActionable(updateInfo, modName = '') {
    if (!updateInfo || typeof updateInfo !== 'object') return false;
    if (!updateInfo.projectId || !updateInfo.latestVersionId || !updateInfo.latestVersion) {
      return false;
    }

    const normalizedTarget = normalizeFileName(updateInfo.fileName || modName);
    const normalizedModName = normalizeFileName(modName);

    return !normalizedModName || !normalizedTarget || normalizedTarget === normalizedModName;
  }

  const UNASSIGNED_CATEGORY = 'unassigned';
  const UNASSIGNED_DIR = 'mods_unassigned';

  let categoryByFile = new Map();

  $: categoryByFile = new Map(($categorizedModsStore || []).map(entry => [entry.fileName, entry.category]));

  function resolveModCategory(modName) {
    if (!modName) return UNASSIGNED_CATEGORY;
    const direct = categoryByFile.get(modName);
    if (direct) return direct;
    const normalized = normalizeFileName(modName);
    if (normalized && normalized !== modName) {
      const normalizedCategory = categoryByFile.get(normalized);
      if (normalizedCategory) return normalizedCategory;
    }
    return UNASSIGNED_CATEGORY;
  }

  function isClientOnlyMod(modName) {
    return resolveModCategory(modName) === 'client-only';
  }

  function getInstalledModInfoEntry(modName) {
    return infoByFile.get(modName) || null;
  }

  function getSuggestedLocationForMod(modName) {
    return recommendedLocationByFile.get(modName) || null;
  }

  function getSuggestedLocationAssignments(modNames) {
    if (!Array.isArray(modNames)) {
      return [];
    }

    return modNames
      .filter(modName => modName && resolveModCategory(modName) === UNASSIGNED_CATEGORY && !$disabledMods.has(modName))
      .map(modName => ({
        modName,
        category: getSuggestedLocationForMod(modName)
      }))
      .filter(assignment => assignment.category && assignment.category !== UNASSIGNED_CATEGORY);
  }

  function selectionHasNonClientOnly(mods) {
    for (const modName of mods) {
      if (!isClientOnlyMod(modName)) return true;
    }
    return false;
  }

  function getModFilePath(fileName, category, isDisabled) {
    const suffix = isDisabled ? '.disabled' : '';
    if (category === 'client-only') {
      return `${serverPath}/client/mods/${fileName}${suffix}`;
    }
    if (category === 'both' || category === 'server-only') {
      return `${serverPath}/mods/${fileName}${suffix}`;
    }
    return `${serverPath}/${UNASSIGNED_DIR}/${fileName}${suffix}`;
  }

  // Reactive values for content-type specific data
  $: currentInstalledItems = $activeContentType === CONTENT_TYPES.SHADERS ? $installedShaders :
                            $activeContentType === CONTENT_TYPES.RESOURCE_PACKS ? $installedResourcePacks :
                            $installedMods;

  $: infoByFile = new Map(
    (currentInfoList || [])
      .filter(info => info?.fileName)
      .map(info => [info.fileName, info])
  );

  $: categorizedModInfoByFile = new Map(
    ($categorizedModsStore || [])
      .filter(info => info?.fileName)
      .map(info => [info.fileName, info])
  );

  $: recommendedLocationByFile = (() => {
    const suggestions = new Map();

    if ($activeContentType !== CONTENT_TYPES.MODS) {
      return suggestions;
    }

    for (const modName of currentInstalledItems) {
      if (!modName) {
        continue;
      }

      const modInfo = infoByFile.get(modName) || null;
      const confirmedMatch = $confirmedModrinthMatches.get(modName);
      const projectId =
        confirmedMatch?.projectId
        || confirmedMatch?.modrinthData?.projectId
        || confirmedMatch?.modrinthData?.id
        || modInfo?.projectId
        || null;

      suggestions.set(
        modName,
        getRecommendedLocation(
          modInfo,
          confirmedMatch,
          projectId ? projectInfoCache[projectId] : null
        )
      );
    }

    return suggestions;
  })();
  
  // Content-type specific update count
  $: updateCount = (() => {
    const allUpdates = $modsWithUpdates;
    const currentItems = $activeContentType === CONTENT_TYPES.SHADERS ? $installedShaders :
                        $activeContentType === CONTENT_TYPES.RESOURCE_PACKS ? $installedResourcePacks :
                        $installedMods;

    let count = 0;
    for (const [fileName] of allUpdates.entries()) {
      if (fileName.startsWith('project:')) continue;
      if ($activeContentType === CONTENT_TYPES.MODS && $disabledMods.has(fileName)) continue;
      if (currentItems.includes(fileName)) {
        count++;
      }
    }

    if ($activeContentType === CONTENT_TYPES.MODS && $disabledModUpdates) {
      const disabledSet = $disabledMods;
      const modNames = $installedModInfo ? new Set($installedModInfo.map(m => m.fileName)) : null;
      for (const [name, updateInfo] of $disabledModUpdates.entries()) {
        if (!isDisabledUpdateActionable(updateInfo, name)) continue;
        if ((modNames && modNames.has(name)) || (disabledSet && disabledSet.has && disabledSet.has(name))) {
          count++;
        }
      }
    }

    return count;
  })();
  $: serverRunning = $serverState.status === 'Running';

  let allUpdatesClientOnly = false;
  let updateAllBlockedByServer = false;

  $: {
    const updateTargets = [];
    for (const [modName] of $modsWithUpdates.entries()) {
      if (modName.startsWith('project:')) continue;
      if ($disabledMods.has(modName)) continue;
      updateTargets.push(modName);
    }
    for (const [modName, updateInfo] of $disabledModUpdates.entries()) {
      if (!isDisabledUpdateActionable(updateInfo, modName)) continue;
      updateTargets.push(modName);
    }
    allUpdatesClientOnly = updateTargets.length > 0 &&
      updateTargets.every(modName => resolveModCategory(modName) === 'client-only');
  }
  $: updateAllBlockedByServer = serverRunning && !allUpdatesClientOnly;
  
  // Reactive statement to load content when content type changes
  $: if ($activeContentType && serverPath) {
    (async () => {
        try {
          if ($activeContentType === CONTENT_TYPES.MODS) {
            await loadMods(serverPath);
            if (autoUpdateChecksEnabled.getForPath(serverPath)) {
              try { await checkDisabledModUpdates(serverPath); } catch {}
            }
          } else {
            await loadContent(serverPath, $activeContentType);
          }
      } catch (error) {
        // Silently handle content loading errors
      }
    })();
  }
  
  // Auto-collapse drop zone after successful mod upload
  $: if (currentInstalledItems.length > 0) {
    // Only auto-collapse if we haven't done so already
    if (!localStorage.getItem('minecraft-core-drop-zone-collapsed')) {
      dropZoneCollapsed = true;
      localStorage.setItem('minecraft-core-drop-zone-collapsed', 'true');
    }
  }
  
  // Filter items based on search term
  $: normalizedSearchTerm = searchTerm.trim().toLowerCase();

  $: filteredMods = currentInstalledItems.filter(mod => {
    if (!normalizedSearchTerm) return true;
    const modInfo = infoByFile.get(mod);
    const modCategoryInfo = categorizedModInfoByFile.get(mod);
    
    return (
      mod.toLowerCase().includes(normalizedSearchTerm) ||
      (modInfo?.name && modInfo.name.toLowerCase().includes(normalizedSearchTerm)) ||
      (modCategoryInfo?.name && modCategoryInfo.name.toLowerCase().includes(normalizedSearchTerm))
    );
  });

  let suggestedLocationAssignments = [];
  let applyingSuggestedLocations = false;

  $: suggestedLocationAssignments =
    $activeContentType === CONTENT_TYPES.MODS
      ? getSuggestedLocationAssignments(filteredMods)
      : [];
  
  function toggleDropZone() {
    if (modEditsBlocked) return;
    dropZoneCollapsed = !dropZoneCollapsed;
  }
  
  // Enhanced drag and drop handlers
  function handleDragOver(event) {
    if (modEditsBlocked) { event.preventDefault(); return; }
    event.preventDefault();
    if (!isDragover) {
      isDragover = true;
    }
  }

  function handleDragLeave(event) {
    // Only hide highlight if leaving the component entirely
    if (!event.currentTarget.contains(event.relatedTarget)) {
      isDragover = false;
    }
  }

  function handleDrop(event) {
    if (modEditsBlocked) { event.preventDefault(); return; }
    event.preventDefault();
    isDragover = false;
    
    const files = event.dataTransfer?.files;
    if (!files || files.length === 0) return;
    
    // Filter for JAR files
    const jarFiles = Array.from(files).filter(file => 
      file.name.toLowerCase().endsWith('.jar')
    );
    
    if (jarFiles.length === 0) {
      errorMessage.set('No valid JAR files found.');
      return;
    }
    
    installModFiles(jarFiles);
  }

  // Handle drag enter on the add mods button
  function handleAddButtonDragEnter(event) {
    if (modEditsBlocked) return;
    event.preventDefault();
    isDragover = true;
  }



  // Check if mod has compatibility issues (placeholder for now)
  function hasCompatibilityIssues(_mod) {
    // This would integrate with your existing compatibility checking logic
    // For now, return false as a placeholder
    return false;
  }
  

  
  // Handle file input change
  function handleBrowseFiles() {
    if (modEditsBlocked) return;
    // Simple file selection without type issues
    const input = document.createElement('input');
    input.type = 'file';
    input.multiple = true;
    input.accept = '.jar';
    
    input.onchange = (event) => {
      const target = event.target;
      const files = target && target['files'];
      if (!files || files.length === 0) return;
      
      // Filter for JAR files
      const jarFiles = Array.from(files).filter(file => 
        file.name.toLowerCase().endsWith('.jar')
      );
      
      if (jarFiles.length === 0) {
        errorMessage.set('No valid JAR files found.');
        return;
      }
      
      installModFiles(jarFiles);
    };
    
    input.click();
  }

  // Install mod files (used by both drag&drop and browse)
  async function installModFiles(files) {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    try {
      const installedMods = [];
      let failedCount = 0;
      
      for (const file of files) {
        if (!context.isCurrent()) return;
        const result = await safeInvoke('add-mod', context.serverPath, file.path);
        if (!context.isCurrent()) return;
        if (result && result.success) {
          installedMods.push({
            fileName: result.fileName,
            targetPath: result.targetPath,
            originalPath: file.path
          });
        } else failedCount++;
      }
      
      // Refresh the mod list
      if (!installedMods.length) {
        errorMessage.set(`${failedCount} mod file(s) failed or were refused.`);
        return;
      }
      await loadMods(context.serverPath, context);
      if (!context.isCurrent()) return;
      dispatch('modAdded');
      
      // Trigger Modrinth matching for each installed mod
      for (const mod of installedMods) {
        if (!context.isCurrent()) return;
        await triggerModrinthMatching(mod.fileName, mod.targetPath, context);
      }
      if (!context.isCurrent()) return;
      
      successMessage.set(`Successfully installed ${installedMods.length} mod(s)!`);
      if (failedCount) errorMessage.set(`${failedCount} mod file(s) failed or were refused.`);
      
      // Collapse the drop zone after successful installation
      dropZoneCollapsed = true;
      localStorage.setItem('minecraft-core-drop-zone-collapsed', 'true');
    } catch (error) {
      if (context.isCurrent()) errorMessage.set(`Error installing mod files: ${error.message || 'Unknown error'}`);
    }
  }

  // Trigger Modrinth matching for a newly added mod
  async function triggerModrinthMatching(fileName, modPath, context = null) {
    const isCurrent = context?.isCurrent || (() => componentActive);
    if (!isCurrent()) return;
    try {
      // Set checking state
      modrinthMatchingActions.setSearchState(fileName, 'checking');
      
      const result = await safeInvoke('search-modrinth-matches', {
        modPath,
        modName: fileName.replace(/\.jar$/i, ''),
        modVersion: null,
        loader: get(loaderType)
      });
      if (!isCurrent()) return;

      if (result && result.success && result.matches && result.matches.length > 0) {
        const topMatch = result.matches[0];
        
        // If we have any reasonable match, set up a pending confirmation
        if (topMatch.matchScore > 0.3) {
          const setPendingResult = await safeInvoke('set-mod-pending-confirmation', {
            fileName,
            matches: result.matches,
            metadata: result.metadata,
            searchedName: result.searchedName,
            searchedVersion: result.searchedVersion
          });
          if (!isCurrent()) return;
          
          if (setPendingResult && setPendingResult.success) {
            // Immediately refresh pending confirmations to show UI
            const pending = await safeInvoke('get-all-pending-confirmations');
            if (!isCurrent()) return;
            if (pending?.success && Array.isArray(pending.pending)) {
              pendingModrinthConfirmations.set(new Map(pending.pending.map(item => [item.fileName, item])));
            }
          }
          
          // Set found state and clear search state after a short delay to show the result
          modrinthMatchingActions.setSearchState(fileName, 'found');
          setTimeout(() => {
            if (isCurrent()) modrinthMatchingActions.clearSearchState(fileName);
          }, 1000);
        } else {
          // Low confidence matches - show as no matches
          modrinthMatchingActions.setSearchState(fileName, 'no-matches');
        }
      } else {
        modrinthMatchingActions.setSearchState(fileName, 'no-matches');
      }
    } catch (error) {
      if (isCurrent()) modrinthMatchingActions.setSearchState(fileName, 'failed', { error: error.message });
    }
  }

  // Modrinth matching event handlers
  async function handleMatchConfirmed(event) {
    const { fileName, match } = event.detail;
    
    try {
      const result = await modrinthMatchingActions.confirmMatch(fileName, match.project_id, match);
      if (result) {        
        // Clear all related states immediately
        modrinthMatchingActions.clearSearchState(fileName);
        
        // Refresh both stores to update UI immediately
        await Promise.all([
          modrinthMatchingActions.loadPendingConfirmations(),
          modrinthMatchingActions.loadConfirmedMatches()
        ]);
      }
    } catch (error) {
    }
  }

  async function handleMatchRejected(event) {
    const { fileName } = event.detail;
    
    try {
      const result = await modrinthMatchingActions.rejectMatch(fileName);
      if (result) {
        // Clear the pending confirmation from UI
        await modrinthMatchingActions.loadPendingConfirmations();
      }
    } catch (error) {
      // do nothing
    }
  }

  // Handle auto search trigger
  async function handleTriggerAutoSearch(event) {
    const { fileName } = event.detail;
    
    const category = resolveModCategory(fileName);
    const isDisabled = $disabledMods && $disabledMods.has(fileName);
    const modPath = getModFilePath(fileName, category, isDisabled);
    await triggerModrinthMatching(fileName, modPath);
  }

  // Handle manual search trigger
  function handleTriggerManualSearch(event) {
    const { fileName } = event.detail;
    
    // Find the mod data for this fileName
    const modData = findModData(fileName);
    
    modrinthMatchingActions.showManualMatchingModal(modData || { fileName });
  }

  function findModData(fileName) {
    // Check in installed mods first
    if ($clientState.installedMods) {
      const found = $clientState.installedMods.find(mod => mod.fileName === fileName);
      if (found) {
        return { fileName, ...found };
      }
    }
    
    // Check pending match data
    const pendingData = $pendingModrinthConfirmations.get(fileName);
    if (pendingData) {
      return { fileName, pendingData };
    }
    
    // Return basic structure
    return { fileName };
  }

  // Function to reset a confirmed match and re-trigger matching
  async function resetModMatch(fileName) {
    try {
      const success = await modrinthMatchingActions.resetMatchingDecision(fileName);
      if (success) {
        // Refresh confirmed matches
        await modrinthMatchingActions.loadConfirmedMatches();
        
        // Re-trigger Modrinth matching for this mod
        const category = resolveModCategory(fileName);
        const isDisabled = $disabledMods && $disabledMods.has(fileName);
        const modPath = getModFilePath(fileName, category, isDisabled);
        await triggerModrinthMatching(fileName, modPath);
      }
    } catch (error) {
    }
  }

  // Helper functions
  const locColor = { 
    'server-only': '#2c82ff', 
    'client-only': '#34d58a', 
    'both': '#f5aa28',
    'unassigned': '#6b7280'
  };

  function toggleSelect(modName) {
    if (selectedMods.has(modName)) {
      selectedMods.delete(modName);
    } else {
      selectedMods.add(modName);
    }
    selectedMods = new SvelteSet(selectedMods);
  }



  function toggleSelectAll() {
    if (selectedMods.size === filteredMods.length) {
      selectedMods = new SvelteSet();
    } else {
      selectedMods = new SvelteSet(filteredMods);
    }
  }



  // Mod management functions
  async function handleCheckUpdates() {
    try {
      const currentContentType = $activeContentType || CONTENT_TYPES.MODS;
      if (currentContentType === CONTENT_TYPES.MODS) {
        await loadMods(serverPath);
      } else {
        await loadContent(serverPath, currentContentType);
      }

      // Force fresh data when user explicitly clicks "Check for Updates"
      await checkForUpdates(serverPath, true, {
        contentTypes: [currentContentType]
      });
      successMessage.set('Update check completed successfully!');
      setTimeout(() => successMessage.set(''), 3000);
    } catch (error) {
      errorMessage.set(`Failed to check for updates: ${error.message}`);
    }
  }

  async function checkAllModsCompatibility() {
    if (checkingCompatibility) return;

    checkingCompatibility = true;
    compatibilityProgress = { active: false, current: 0, total: 0 };

    try {
      await Promise.allSettled([
        loadMods(serverPath),
        modrinthMatchingActions.loadConfirmedMatches()
      ]);

      const latestInstalledMods = get(installedMods) || [];
      const latestInstalledInfo = get(installedModInfo) || [];
      const latestDisabledMods = get(disabledMods) || new SvelteSet();
      const latestConfirmedMatches = get(confirmedModrinthMatches) || new Map();
      const installedInfoByFile = new Map(
        latestInstalledInfo
          .filter((mod) => mod?.fileName)
          .map((mod) => [mod.fileName, mod])
      );

      const modsWithInfo = latestInstalledMods
        .map((fileName) => {
          if (!fileName || latestDisabledMods.has(fileName)) {
            return null;
          }

          const modInfo = installedInfoByFile.get(fileName) || {};
          const confirmedMatch = latestConfirmedMatches.get(fileName);
          const projectId =
            confirmedMatch?.projectId
            || confirmedMatch?.modrinthData?.projectId
            || confirmedMatch?.modrinthData?.id
            || modInfo?.projectId
            || null;

          if (!projectId) {
            return null;
          }

          return {
            ...modInfo,
            fileName,
            projectId,
            source: modInfo?.source || confirmedMatch?.source || 'modrinth'
          };
        })
        .filter(Boolean);
      compatibilityProgress = {
        active: modsWithInfo.length > 0,
        current: 0,
        total: modsWithInfo.length
      };

      if (modsWithInfo.length === 0) {
        compatibilityResults = null;
        successMessage.set('No enabled mods with project information found');
        return;
      }
      
      successMessage.set('Checking mod compatibility...');
      
      const allIssues = [];
      let checkedCount = 0;
      
      for (const mod of modsWithInfo) {
        try {
          if (!mod.projectId || !mod.fileName) continue;
          
          const deps = await checkModDependencies({
            id: mod.projectId,
            selectedVersionId: mod.versionId,
            source: mod.source || 'modrinth'
          }, new Set(), { interactive: true });
          
          if (deps && deps.length > 0) {
            const issues = await checkDependencyCompatibility(deps, mod.projectId);
            if (issues.length > 0) {
              allIssues.push({
                mod: mod.fileName,
                modName: mod.name || mod.fileName,
                issues
              });
            }
          }
        } catch (error) {
        } finally {
          checkedCount++;
          compatibilityProgress = {
            active: true,
            current: checkedCount,
            total: modsWithInfo.length
          };
        }
      }
      
      // Store results for display
      compatibilityResults = buildCompatibilityResults(allIssues, checkedCount);
      
      if (allIssues.length > 0) {
        successMessage.set(`Found ${allIssues.flatMap(i => i.issues).length} compatibility issues in ${allIssues.length} mods - see details below`);
      } else {
        successMessage.set(`All mods compatible! Checked ${checkedCount} enabled mods.`);
      }
    } catch (error) {
      errorMessage.set(`Failed to check compatibility: ${error.message}`);
    } finally {
      checkingCompatibility = false;
      compatibilityProgress = { active: false, current: 0, total: 0 };
    }
  }

  async function updateAllMods() {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    const enabledModsToUpdate = [];
    const disabledModsToUpdate = [];
    
    // Collect enabled mods with updates
    for (const [modName, updateInfo] of $modsWithUpdates.entries()) {
      if (modName.startsWith('project:')) continue;
      if ($disabledMods.has(modName)) continue; // Skip disabled mods here, we'll handle them separately
      
      const modInfo = getCurrentInfoStore().find(m => m.fileName === modName);
      if (modInfo && modInfo.projectId) {
        enabledModsToUpdate.push({
          modName,
          projectId: modInfo.projectId,
          versionId: updateInfo.id,
          version: updateInfo
        });
      }
    }
    
    // Collect disabled mods with updates
    for (const [modName, updateInfo] of $disabledModUpdates.entries()) {
      if (!isDisabledUpdateActionable(updateInfo, modName)) continue;
      disabledModsToUpdate.push({
        modName,
        projectId: updateInfo.projectId,
        targetVersion: updateInfo.latestVersion,
        targetVersionId: updateInfo.latestVersionId
      });
    }
    
    const totalMods = enabledModsToUpdate.length + disabledModsToUpdate.length;
    if (totalMods === 0) return;

    if (serverRunning && !allUpdatesClientOnly) {
      errorMessage.set('Stop the server to update server or shared mods.');
      return;
    }
    
    updateAllInProgress = true;
    
    try {
      let enabledCount = 0;
      let disabledCount = 0;
      let failedCount = 0;
      
      // Update enabled mods - use direct install instead of dispatch to avoid intermediate reloads
      for (const mod of enabledModsToUpdate) {
        if (!context.isCurrent()) return;
        try {
          const baseName = mod.modName.replace(/\.jar$/i, '');
          const modObj = {
            id: mod.projectId,
            name: baseName,
            title: baseName,
            selectedVersionId: mod.versionId,
            source: 'modrinth'
          };
          
          const success = await installMod(modObj, context.serverPath, { ...context, skipReload: true });
          if (!context.isCurrent()) return;
          if (success) {
            enabledCount++;
            modsWithUpdates.update(updates => {
              const next = new SvelteMap(updates);
              next.delete(mod.modName);
              next.delete('project:' + mod.projectId);
              return next;
            });
          } else failedCount++;
        } catch (error) {
          if (!context.isCurrent()) return;
          failedCount++;
        }
      }
      
      // Enable and update disabled mods (skip reload for each to improve speed)
      for (const mod of disabledModsToUpdate) {
        if (!context.isCurrent()) return;
        const success = await enableAndUpdateMod(
          context.serverPath,
          mod.modName,
          mod.projectId,
          mod.targetVersion,
          mod.targetVersionId,
          true,
          context
        );
        if (!context.isCurrent()) return;
        if (success) {
          disabledCount++;
        } else failedCount++;
      }
      const updatedCount = enabledCount + disabledCount;
      if (updatedCount) await loadMods(context.serverPath, context);
      if (!context.isCurrent()) return;
      const enabledText = enabledCount ? `${enabledCount} updated` : '';
      const disabledText = disabledCount ? `${disabledCount} enabled and updated` : '';
      const combinedText = [enabledText, disabledText].filter(Boolean).join(', ');
      if (updatedCount) successMessage.set(`Successfully processed ${updatedCount} mods (${combinedText})!`);
      if (failedCount) errorMessage.set(`${failedCount} mod update${failedCount === 1 ? '' : 's'} failed or were refused. Pending updates were kept.`);
    } catch (error) {
      if (context.isCurrent()) errorMessage.set(`Failed to update all mods: ${error.message}`);
    } finally {
      updateAllInProgress = false;
    }
  }

  async function handleDeleteSelected() {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    if (selectedMods.size === 0) return;
    if (serverRunning && $activeContentType === CONTENT_TYPES.MODS) {
      const selectedModsArray = Array.from(selectedMods);
      if (selectionHasNonClientOnly(selectedModsArray)) {
        errorMessage.set('Stop the server to delete server or shared mods.');
        return;
      }
    }
    
    try {
      let deletedCount = 0;
      for (const itemName of [...selectedMods]) {
        if (!context.isCurrent()) return;
        const accepted = context.contentType === CONTENT_TYPES.MODS
          ? await deleteMod(itemName, context.serverPath, false, context)
          : await deleteContent(itemName, context.serverPath, context.contentType, false, context);
        if (!context.isCurrent()) return;
        if (!accepted) continue;
        deletedCount++;
        removeCachedVersion(itemName, context.contentType);
        selectedMods = new SvelteSet([...selectedMods].filter(name => name !== itemName));
      }
      
      // Reload once after all deletions
      if (!deletedCount) return;
      await loadContent(context.serverPath, context.contentType, context);
      if (!context.isCurrent()) return;
      
      dispatch('modRemoved');
    } catch (error) {
      if (!context.isCurrent()) return;
      const itemType = $activeContentType === CONTENT_TYPES.MODS ? 'mods' :
                      $activeContentType === CONTENT_TYPES.SHADERS ? 'shaders' : 'resource packs';
      errorMessage.set(`Failed to delete selected ${itemType}: ${error.message}`);
    }
  }

  async function handleBulkToggle() {
    if (modEditsBlocked || disabledSaveInProgress) return;
    if (selectedMods.size === 0) return;
    
    // Determine what action to take based on selected mods
    const selectedModsArray = Array.from(selectedMods);
    if (serverRunning && selectionHasNonClientOnly(selectedModsArray)) {
      errorMessage.set('Stop the server to enable or disable server or shared mods.');
      return;
    }
    const enabledSelected = selectedModsArray.filter(mod => !$disabledMods.has(mod));
    const disabledSelected = selectedModsArray.filter(mod => $disabledMods.has(mod));
    
    let action = '';
    let isMixedSelection = false;
    
    if (disabledSelected.length > 0 && enabledSelected.length === 0) {
      // All selected are disabled - enable them all
      action = 'enable all';
    } else if (enabledSelected.length > 0 && disabledSelected.length === 0) {
      // All selected are enabled - disable them all  
      action = 'disable all';
    } else {
      // Mixed selection - toggle each mod individually
      action = 'toggle each';
      isMixedSelection = true;
    }
    
    try {
      const nextDisabledMods = (() => {
        const mods = $disabledMods;
        const newMods = new SvelteSet(mods);
        
        if (isMixedSelection) {
          // For mixed selections, toggle each mod individually
          for (const modName of selectedMods) {
            if (newMods.has(modName)) {
              // Mod is disabled, enable it
              newMods.delete(modName);
            } else {
              // Mod is enabled, disable it
              newMods.add(modName);
            }
          }
        } else {
          // For uniform selections, apply the same action to all
          for (const modName of selectedMods) {
            if (action === 'enable all') {
              newMods.delete(modName); // Enable (remove from disabled set)
            } else if (action === 'disable all') {
              newMods.add(modName); // Disable (add to disabled set)
            }
          }
        }
        
        return newMods;
      })();

      if (!await saveDisabledSet(nextDisabledMods)) return;
      selectedMods = new SvelteSet();
      
      const count = selectedModsArray.length;
      let actionText;
      
      if (isMixedSelection) {
        actionText = 'toggled';
      } else if (action === 'enable all') {
        actionText = 'enabled';
      } else {
        actionText = 'disabled';
      }
      
      successMessage.set(`${count} mod${count > 1 ? 's' : ''} ${actionText} successfully.`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (error) {
      errorMessage.set(`Failed to ${action.replace(' all', '').replace(' each', '')} selected mods: ${error.message}`);
    }
  }



  async function toggleVersionSelector(modName) {
    if (modEditsBlocked) return;
    const isExpanded = $expandedInstalledMod === modName;
    
    if (isExpanded) {
      expandedInstalledMod.set(null);
      return;
    }
    
    expandedInstalledMod.set(modName);
    
    const modInfo = infoByFile.get(modName);
    const confirmedMatch = $confirmedModrinthMatches.get(modName);
    
    // Determine which project ID to use - prefer confirmed Modrinth match
    let projectId = null;
    if (confirmedMatch && confirmedMatch.projectId) {
      projectId = confirmedMatch.projectId;
    } else if (modInfo && modInfo.projectId) {
      projectId = modInfo.projectId;
    }
    
    if (projectId) {
      try {
        if (!instanceVersionContext?.minecraftVersion && serverPath) {
          await refreshInstanceVersionContext();
        }
        const versionLookupContext = instanceVersionContext;
        const versionLookupKey = getInstalledVersionLookupKey(projectId, $activeContentType, versionLookupContext);
        // Pass the correct content type for version fetching
        const versions = await fetchModVersions(
          projectId,
          'modrinth',
          false,
          false,
          $activeContentType,
          versionLookupContext
        );
        installedModVersionsCache = { 
          ...installedModVersionsCache, 
          [versionLookupKey]: versions 
        };
      } catch (error) {
        const versionLookupKey = getInstalledVersionLookupKey(projectId, $activeContentType, instanceVersionContext);
        installedModVersionsCache = { 
          ...installedModVersionsCache, 
          [versionLookupKey]: [] 
        };
      }
    } else {
      const versionLookupKey = getInstalledVersionLookupKey('no-project', $activeContentType, instanceVersionContext);
      installedModVersionsCache = { 
        ...installedModVersionsCache, 
        [versionLookupKey]: [] 
      };
    }
  }

  async function switchToVersion(modName, projectId, versionId) {
    if (modEditsBlocked) return;
    try {
      dispatch('updateMod', { modName, projectId, versionId });
      expandedInstalledMod.set(null);
    } catch (error) {
      errorMessage.set(`Failed to switch version: ${error.message}`);
    }
  }

  function updateModToLatest(modName) {
    if (modEditsBlocked) return;
    const updateInfo = $modsWithUpdates.get(modName);
    const modInfo = infoByFile.get(modName);
    
    if (!updateInfo || !modInfo || !modInfo.projectId) return;
    
    dispatch('updateMod', {
      modName,
      projectId: modInfo.projectId,
      versionId: updateInfo.id
    });
  }

  function updateContentToLatest(contentName) {
    const updateInfo = $modsWithUpdates.get(contentName);
    const contentInfo = infoByFile.get(contentName);
    
    if (!updateInfo || !contentInfo || !contentInfo.projectId) return;
    
    // Use the same event name as mods, but pass the content type
    dispatch('updateMod', {
      modName: contentName,
      projectId: contentInfo.projectId,
      versionId: updateInfo.id,
      contentType: $activeContentType
    });
  }

  async function switchToContentVersion(contentName, projectId, versionId) {
    try {
      // Use the same event name as mods, but pass the content type
      dispatch('updateMod', { 
        modName: contentName, 
        projectId, 
        versionId,
        contentType: $activeContentType
      });
      expandedInstalledMod.set(null);
    } catch (error) {
      errorMessage.set(`Failed to switch version: ${error.message}`);
    }
  }

  function showDeleteConfirmation(modName) {
    if (modEditsBlocked) return;
    modToDelete = modName;
    confirmDeleteVisible = true;
  }

  async function confirmDeleteMod() {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    const targetMod = modToDelete;
    if (modToDelete) {
      if (serverRunning && $activeContentType === CONTENT_TYPES.MODS && !isClientOnlyMod(modToDelete)) {
        errorMessage.set('Stop the server to delete server or shared mods.');
        modToDelete = null;
        confirmDeleteVisible = false;
        return;
      }
      let deleteSuccess;
      
      if ($activeContentType === CONTENT_TYPES.MODS) {
        const wasDisabled = $disabledMods.has(modToDelete);
        deleteSuccess = await deleteMod(targetMod, context.serverPath, true, context);
        if (!context.isCurrent()) return;
        if (deleteSuccess) removeCachedVersion(targetMod, CONTENT_TYPES.MODS);
        
        if (deleteSuccess && wasDisabled) {
          const next = new SvelteSet($disabledMods);
          next.delete(targetMod);
          if (!await saveDisabledSet(next)) return;
        }
      } else {
        // For shaders and resource packs, use the generic delete function
        deleteSuccess = await deleteContent(targetMod, context.serverPath, context.contentType, true, context);
        if (!context.isCurrent()) return;
        if (deleteSuccess) removeCachedVersion(targetMod, context.contentType);
      }
      
      modToDelete = null;
      confirmDeleteVisible = false;
      if (deleteSuccess) dispatch('modRemoved');
    }
  }



  async function confirmToggleModStatus(modName, isDisabled) {
    if (modEditsBlocked || disabledSaveInProgress) return;
    try {
      if (serverRunning && !isClientOnlyMod(modName)) {
        errorMessage.set('Stop the server to enable or disable server or shared mods.');
        return;
      }
          const newMods = new SvelteSet($disabledMods);
        if (isDisabled) {
          newMods.delete(modName);
      } else {
          newMods.add(modName);
        }
      if (!await saveDisabledSet(newMods)) return;
      
      const action = isDisabled ? 'enabled' : 'disabled';
      successMessage.set(`Mod ${modName} ${action} successfully.`);
        setTimeout(() => successMessage.set(''), 3000);
      } catch (error) {
        errorMessage.set(`Failed to toggle mod: ${error.message}`);
    }
  }

  async function handleEnableAndUpdate(modFileName) {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    const updatesMap = get(disabledModUpdates);
    const updateInfo = findDisabledUpdate(updatesMap, modFileName);

    if (!updateInfo) {
      errorMessage.set('No update information available for this mod');
      return;
    }

    const updateKey = updateInfo.fileName || normalizeFileName(modFileName);

    try {
      const success = await enableAndUpdateMod(
        context.serverPath,
        updateKey || modFileName,
        updateInfo.projectId,
        updateInfo.latestVersion,
        updateInfo.latestVersionId,
        false,
        context
      );
    } catch (error) {
      if (context.isCurrent()) errorMessage.set(`Failed to enable and update mod: ${error.message}`);
    }
  }

  async function handleDependencyDownload(dependency) {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    if (!dependency.projectId) {
      errorMessage.set('Cannot download dependency: missing project information');
      return;
    }

    try {
      successMessage.set(`Downloading dependency: ${dependency.name}...`);
      const dependencyContentType = await resolveDependencyContentType(dependency);
      if (!context.isCurrent()) return;
      const dependencyMod = {
        id: dependency.projectId,
        name: dependency.name,
        title: dependency.name,
        source: 'modrinth'
      };

      dependencyMod.downloadId = queueInstallDownload(dependencyMod, dependencyContentType, {
        statusMessage: 'Queued from compatibility report...'
      });

      const versionId = await resolveDependencyVersionId(dependency);
      if (!context.isCurrent()) return;
      if (versionId) {
        dependencyMod.selectedVersionId = versionId;
      }

      // Dispatch install event to parent component (ServerModManager)
      dispatch('install', { 
        mod: dependencyMod, 
        versionId: versionId,
        isDependency: true, // Flag to indicate this is a dependency installation
        contentType: dependencyContentType, // Pass the determined content type for dependencies
        onSuccess: async () => {
          if (!context.isCurrent()) return;
          removeResolvedDependenciesFromCompatibilityResults([dependency.projectId]);
          successMessage.set(`Successfully installed dependency: ${dependency.name}`);
        },
        onError: (error) => {
          if (!context.isCurrent()) return;
          errorMessage.set(`Failed to install dependency ${dependency.name}: ${error.message || error}`);
        }
      });

    } catch (error) {
      if (context.isCurrent()) errorMessage.set(`Failed to download dependency: ${error.message}`);
    }
  }

  async function handleBulkDependencyDownload(missingDependencies) {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    if (bulkDownloadInProgress || missingDependencies.length === 0) {
      return;
    }

    bulkDownloadInProgress = true;
    bulkDownloadProgress = 0;
    
    const totalDependencies = missingDependencies.length;
    const successfulInstalls = [];
    const failedInstalls = [];
    
    try {
      successMessage.set(`Starting bulk download of ${totalDependencies} dependencies...`);
      
      // Create a unique list of dependencies to avoid duplicates
      const uniqueDependencies = [];
      const seenProjectIds = new SvelteSet();
      
      for (const issue of missingDependencies) {
        const projectId = issue.dependency?.projectId;
        if (projectId && !seenProjectIds.has(projectId)) {
          seenProjectIds.add(projectId);
          uniqueDependencies.push(issue.dependency);
        }
      }
      
      // Download dependencies one by one to avoid overwhelming the system
      for (let i = 0; i < uniqueDependencies.length; i++) {
        if (!context.isCurrent()) return;
        const dependency = uniqueDependencies[i];
        bulkDownloadProgress = i + 1;
        
        try {
          successMessage.set(`Installing dependency ${i + 1}/${uniqueDependencies.length}: ${dependency.name}...`);
          const dependencyContentType = await resolveDependencyContentType(dependency);
          if (!context.isCurrent()) return;
          const dependencyMod = {
            id: dependency.projectId,
            name: dependency.name,
            title: dependency.name,
            source: 'modrinth'
          };

          dependencyMod.downloadId = queueInstallDownload(dependencyMod, dependencyContentType, {
            statusMessage: 'Queued from compatibility report...'
          });

          const versionId = await resolveDependencyVersionId(dependency);
          if (!context.isCurrent()) return;
          if (versionId) {
            dependencyMod.selectedVersionId = versionId;
          }

          // Install the dependency using a Promise to handle the callback-based system
          await new Promise((resolve, reject) => {
            dispatch('install', { 
              mod: dependencyMod, 
              versionId: versionId,
              isDependency: true,
              contentType: dependencyContentType, // Pass the determined content type for dependencies
              onSuccess: async () => {
                if (!context.isCurrent()) { resolve(); return; }
                successfulInstalls.push(dependency.name);
                removeResolvedDependenciesFromCompatibilityResults([dependency.projectId]);
                resolve();
              },
              onError: (error) => {
                if (!context.isCurrent()) { resolve(); return; }
                failedInstalls.push({ name: dependency.name, error: error.message || error });
                reject(error);
              },
              onStale: resolve
            });
          });
          if (!context.isCurrent()) return;
          
        } catch (error) {
          if (!context.isCurrent()) return;
          // Failed to install dependency
          if (!failedInstalls.some((failedInstall) => failedInstall.name === dependency.name)) {
            failedInstalls.push({ name: dependency.name, error: error.message || error });
          }
        }
      }
      
      bulkDownloadProgress = uniqueDependencies.length;
      if (!context.isCurrent()) return;
      
      // Show final results
      if (failedInstalls.length === 0) {
        successMessage.set(`Successfully installed all ${successfulInstalls.length} dependencies!`);
      } else if (successfulInstalls.length === 0) {
        errorMessage.set(`Failed to install all dependencies. ${failedInstalls.length} failed.`);
      } else {
        successMessage.set(`Partially successful: ${successfulInstalls.length} installed, ${failedInstalls.length} failed.`);
        
        // Show details of failed installations
        const failedNames = failedInstalls.map(f => f.name).join(', ');
        setTimeout(() => {
          if (context.isCurrent()) errorMessage.set(`Failed dependencies: ${failedNames}`);
        }, 3000);
      }
    } catch (error) {
      if (context.isCurrent()) errorMessage.set(`Bulk dependency download failed: ${error.message || error}`);
    } finally {
      bulkDownloadInProgress = false;
      bulkDownloadProgress = 0;
    }
  }

  async function applyCategoryChange(modName, newCategory, { reloadAfter = false } = {}) {
    if (modEditsBlocked) return false;
    const context = captureEditContext();
    const previousCategory = resolveModCategory(modName);

    if (!modName || !newCategory || previousCategory === newCategory) {
      return { changed: false };
    }

    const result = await safeInvoke('move-mod-file', {
      fileName: modName,
      newCategory,
      serverPath: context.serverPath
    });
    if (!context.isCurrent()) return { changed: false };

    if (!result || !result.success) {
      throw new Error(result?.error || 'Unknown error occurred');
    }

    // The legacy category helper commits before persistence and can roll back
    // into a newer context. Keep this edit's commit behind its own predicate.
    const nextCategories = new SvelteMap($modCategories);
    nextCategories.set(modName, { required: true, ...nextCategories.get(modName), category: newCategory });
    let categorySaved = false;
    try {
      const saved = await safeInvoke('save-mod-categories', Array.from(nextCategories, ([modId, info]) => ({ modId, ...info })));
      categorySaved = saved !== false && saved?.success !== false && saved?.ok !== false;
    } catch { /* retain prior category and roll back the move below */ }
    if (!context.isCurrent()) return { changed: false };
    if (!categorySaved) {
      try {
        await safeInvoke('move-mod-file', {
          fileName: modName,
          newCategory: previousCategory,
          serverPath: context.serverPath
        });
      } catch {
        // Ignore rollback failures; a full reload below will surface actual disk state.
      }

      if (!context.isCurrent()) return { changed: false };
      await loadMods(context.serverPath, context);
      if (!context.isCurrent()) return { changed: false };
      throw new Error('Failed to save mod category');
    }

    modCategories.set(nextCategories);
    if (reloadAfter) await loadMods(context.serverPath, context);
    if (!context.isCurrent()) return { changed: false };

    return { changed: true };
  }

  async function handleCategoryChange(modName, event) {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    try {
      const newCategory = event.target.value;
      const result = await applyCategoryChange(modName, newCategory);
      if (!context.isCurrent() || !result?.changed) return;
      successMessage.set(`Changed ${modName} to "${newCategory}"`);
      setTimeout(() => { if (context.isCurrent()) successMessage.set(''); }, 3000);
    } catch (err) {
      if (context.isCurrent()) errorMessage.set(`Failed to update mod category: ${err.message}`);
    }
  }

  async function handleRequirementChange(modName, event) {
    try {
      const required = event.target.checked;
      await updateModRequired(modName, required);
      successMessage.set(`${modName} is now ${required ? 'required' : 'optional'} for clients`);
      setTimeout(() => successMessage.set(''), 3000);
    } catch (err) {
      errorMessage.set(`Failed to update mod requirement: ${err.message}`);
    }
  }

  async function handleApplySuggestedLocations() {
    if (modEditsBlocked) return;
    const context = captureEditContext();
    if (applyingSuggestedLocations || suggestedLocationAssignments.length === 0) {
      return;
    }

    applyingSuggestedLocations = true;
    const assignments = [...suggestedLocationAssignments];
    const appliedMods = [];
    const failedMods = [];

    try {
      for (const assignment of assignments) {
        if (!context.isCurrent()) return;
        try {
          const result = await applyCategoryChange(assignment.modName, assignment.category, { reloadAfter: false });
          if (!context.isCurrent()) return;
          if (result?.changed) appliedMods.push(assignment.modName);
        } catch (error) {
          failedMods.push(`${assignment.modName} (${error.message})`);
        }
      }

      if (appliedMods.length > 0) {
        await loadMods(context.serverPath, context);
      }
      if (!context.isCurrent()) return;

      if (appliedMods.length > 0) {
        successMessage.set(`Filled ${appliedMods.length} empty location${appliedMods.length === 1 ? '' : 's'} from suggestions.`);
        setTimeout(() => { if (context.isCurrent()) successMessage.set(''); }, 3000);
      }

      if (failedMods.length > 0) {
        errorMessage.set(`Could not apply suggested locations for: ${failedMods.join(', ')}`);
      }
    } finally {
      applyingSuggestedLocations = false;
    }
  }

  // Simple keyboard shortcut for search focus
  function handleGlobalKeyDown(event) {
    if (event.key === '/' && event.target.tagName !== 'INPUT' && event.target.tagName !== 'TEXTAREA') {
      event.preventDefault();
      const searchInput = document.querySelector('.search-input');
      if (searchInput instanceof HTMLInputElement) {
        searchInput.focus();
      }
    }
  }

  onMount(() => {
    // Add global keyboard listener for search shortcut
    document.addEventListener('keydown', handleGlobalKeyDown);
    disabledHydrationMounted = true;
    const initializationPath = serverPath;
    const initializationGeneration = modpackStateGeneration;
    const currentInitialization = () => componentActive && initializationPath === serverPath &&
      initializationGeneration === modpackStateGeneration;
    
    // Load mod categories from storage on startup
    const initAsync = async () => {
    try {
      await loadModCategories();
      if (!currentInitialization()) return;
      
      if (serverPath) {
        // Load Modrinth matching data
        try {
          await modrinthMatchingActions.loadPendingConfirmations();
          await modrinthMatchingActions.loadConfirmedMatches();
        } catch (error) {
        }

        // Ensure mod info is loaded for the current content type
        // This helps fix the initial "No version info" display issue
        
        // Try multiple times with increasing delays to ensure version info is loaded
        const attemptVersionLoad = async (attempt = 1, maxAttempts = 3) => {
          if (versionLoadAttempted) return;
          
          const currentInfo = getCurrentInfoStore();
          const currentItems = $activeContentType === CONTENT_TYPES.SHADERS ? $installedShaders :
                              $activeContentType === CONTENT_TYPES.RESOURCE_PACKS ? $installedResourcePacks :
                              $installedMods;
          

          
          if (currentItems.length > 0 && (currentInfo.length === 0 || currentInfo.every(info => !info || !info.versionNumber))) {
            versionLoadAttempted = true;
            try {
              loadingVersionInfo = true;
              updateLoadingGrace();
              const currentContentType = get(activeContentType);
              if (currentContentType === CONTENT_TYPES.MODS) {
                await loadMods(serverPath);
              } else {
                await loadContent(serverPath, currentContentType);
              }
              
              // Check if we got version info, if not and we have more attempts, try again
              const updatedInfo = getCurrentInfoStore();
              if (attempt < maxAttempts && updatedInfo.every(info => !info || !info.versionNumber)) {
                versionLoadAttempted = false; // Reset for next attempt
                setTimeout(() => attemptVersionLoad(attempt + 1, maxAttempts), 500 * attempt);
              } else {
                // Reset after successful load or max attempts
                setTimeout(() => {
                  versionLoadAttempted = false;
                }, 2000);
              }
            } catch (error) {
              // Version load attempt failed
              versionLoadAttempted = false;
              if (attempt < maxAttempts) {
                setTimeout(() => attemptVersionLoad(attempt + 1, maxAttempts), 500 * attempt);
              }
            } finally {
              loadingVersionInfo = false;
              updateLoadingGrace();
            }
          }
        };
        
        // Start the first attempt after a small delay
        setTimeout(() => attemptVersionLoad(), 200);
        
        // Set up content type change monitoring
        const checkContentTypeChange = () => {
          if ($activeContentType !== lastActiveContentType) {
            lastActiveContentType = $activeContentType;
            versionLoadAttempted = false;
            loadingVersionInfo = false;
            updateLoadingGrace();
            // Check version info after a small delay to allow stores to update
            setTimeout(() => checkAndLoadVersionInfo($activeContentType, serverPath), 100);
          }
        };
        
        // Check for content type changes periodically
        const contentTypeInterval = setInterval(checkContentTypeChange, 300);
        
        // Clean up interval on component destroy
        return () => {
          clearInterval(contentTypeInterval);
        };
      }
    } catch (error) {
    }
    };
    
    // Start async initialization
    initAsync();
    // Return cleanup function
    return () => {
      document.removeEventListener('keydown', handleGlobalKeyDown);
    };
  });
</script>

<!-- Header actions -->
<div class="mods-header">
  <div class="left">
    <!-- Unified toolbar -->
    <div class="mods-toolbar">
      <button
        class="icon-btn"
        on:click={handleCheckUpdates}
        disabled={$isCheckingUpdates}
        title={$isCheckingUpdates
          ? ($updateCheckProgress.total > 0
            ? `Checking updates ${$updateCheckProgress.current}/${$updateCheckProgress.total}`
            : 'Checking for updates...')
          : 'Check for Updates'}
      >
        <span>🔄</span>
        {#if $updateCheckProgress.active && $updateCheckProgress.total > 0}
          <span class="toolbar-progress">{$updateCheckProgress.current}/{$updateCheckProgress.total}</span>
        {/if}
      </button>
      <!-- Only show compatibility check for mods -->
      {#if $activeContentType === CONTENT_TYPES.MODS}
        <button
          class="icon-btn"
          on:click={checkAllModsCompatibility}
          disabled={checkingCompatibility}
          title={checkingCompatibility
            ? (compatibilityProgress.total > 0
              ? `Checking compatibility ${compatibilityProgress.current}/${compatibilityProgress.total}`
              : 'Checking compatibility...')
            : 'Check Compatibility'}
        >
          <span>{#if checkingCompatibility}⏳{:else}✅{/if}</span>
          {#if compatibilityProgress.active && compatibilityProgress.total > 0}
            <span class="toolbar-progress">{compatibilityProgress.current}/{compatibilityProgress.total}</span>
          {/if}
        </button>
      {/if}
      
      <!-- Search box -->
      <div class="search-container">
        <input 
          type="text" 
          class="search-input" 
          placeholder="Search {$activeContentType === CONTENT_TYPES.SHADERS ? 'shaders' : $activeContentType === CONTENT_TYPES.RESOURCE_PACKS ? 'resource packs' : 'mods'} ( / )"
          bind:value={searchTerm}
        />
        {#if searchTerm}
          <button class="search-clear" on:click={() => searchTerm = ''} title="Clear search">×</button>
        {/if}
      </div>
      
      <!-- Add content button -->
      <button class="add-mods-btn-outline" 
              disabled={modEditsBlocked}
              class:drag-highlight={isDragover}
              on:click={toggleDropZone} 
              on:dragenter={handleAddButtonDragEnter}
              on:dragover={handleDragOver}
              on:dragleave={handleDragLeave}
              on:drop={handleDrop}
              title="Add {$activeContentType === CONTENT_TYPES.SHADERS ? 'shaders' : $activeContentType === CONTENT_TYPES.RESOURCE_PACKS ? 'resource packs' : 'mods'} by dragging files or clicking to browse">
        📦 Add {$activeContentType === CONTENT_TYPES.SHADERS ? 'Shaders' : $activeContentType === CONTENT_TYPES.RESOURCE_PACKS ? 'Resource Packs' : 'Mods'}
      </button>
      
      <!-- Search hint -->
      <label
        class="toolbar-check"
        title="Automatically check for updates in the background"
      >
        <input
          type="checkbox"
          checked={$autoUpdateChecksEnabled}
          on:change={(event) => autoUpdateChecksEnabled.setForPath(serverPath, event.currentTarget.checked)}
        />
        <span>Auto-check updates</span>
      </label>

      <div class="keyboard-hint" title="Use Tab to navigate between controls, / to focus search">
        ⌨️
      </div>
    </div>
  </div>

  {#if updateCount > 0}
    <button class="primary sm"
            on:click={updateAllMods}
            disabled={modEditsBlocked || updateAllInProgress || updateAllBlockedByServer}
            title={modEditLockTitle || (updateAllBlockedByServer ? 'Stop the server to update server or shared mods.' : 'Update all outdated mods')}>
      {#if updateAllBlockedByServer}🔒{/if} ⬆️ {updateAllInProgress ? 'Updating...' : `Update All (${updateCount})`}
    </button>
  {/if}

  {#if selectedMods.size > 0}
    {@const selectedModsArray = Array.from(selectedMods)}
    {@const enabledSelected = selectedModsArray.filter(mod => !$disabledMods.has(mod))}
    {@const disabledSelected = selectedModsArray.filter(mod => $disabledMods.has(mod))}
    {@const selectionHasNonClientOnlyMods = $activeContentType === CONTENT_TYPES.MODS && selectionHasNonClientOnly(selectedModsArray)}
    {@const bulkActionBlockedByServer = modEditsBlocked || disabledSaveInProgress || (serverRunning && ($activeContentType !== CONTENT_TYPES.MODS || selectionHasNonClientOnlyMods))}
    {@const buttonText = disabledSelected.length > 0 && enabledSelected.length === 0 ? 'Enable' : 
                        enabledSelected.length > 0 && disabledSelected.length === 0 ? 'Disable' : 
                        'Toggle'}
    {@const buttonClass = disabledSelected.length > 0 && enabledSelected.length === 0 ? 'primary' : 
                          enabledSelected.length > 0 && disabledSelected.length === 0 ? 'warn' :
                          'primary'}
    <div class="bulk">
      <button class="danger sm" on:click={handleDeleteSelected} disabled={bulkActionBlockedByServer}>
        {#if bulkActionBlockedByServer}🔒{/if} 🗑 Delete Selected ({selectedMods.size})
      </button>
      <!-- Only show disable/enable for mods, not for shaders or resource packs -->
      {#if $activeContentType === CONTENT_TYPES.MODS}
        <button class="{buttonClass} sm" on:click={handleBulkToggle} disabled={bulkActionBlockedByServer}>
          {#if bulkActionBlockedByServer}🔒{/if} 
          {buttonText === 'Enable' ? '✅' : buttonText === 'Disable' ? '🚫' : '⚡'} 
          {buttonText} Selected ({selectedMods.size})
        </button>
      {/if}
    </div>
  {/if}
</div>

<!-- Compatibility Results Display -->
{#if compatibilityResults}
  <div class="compatibility-results">
    <div class="results-header">
      <h4>🔍 Compatibility Check Results</h4>
      <button class="close-results" on:click={() => compatibilityResults = null} title="Close results">×</button>
    </div>
    
    <div class="results-summary">
      <span class="summary-stat">
        <strong>{compatibilityResults.totalChecked}</strong> mods checked
      </span>
      {#if checkingCompatibility && compatibilityProgress.total > 0}
        <span class="summary-stat">
          <strong>{compatibilityProgress.current}/{compatibilityProgress.total}</strong> checking now
        </span>
      {/if}
      <span class="summary-stat">
        <strong>{compatibilityResults.totalIssues}</strong> issues found
      </span>
      <span class="summary-stat">
        <strong>{compatibilityResults.modsWithIssues}</strong> mods affected
      </span>
    </div>
    
    {#if compatibilityResults.issues.length > 0}
      {@const allMissingDependencies = compatibilityResults.issues.flatMap(modIssue => 
        modIssue.issues.filter(issue => issue.type === 'missing' && issue.dependency?.projectId)
      )}
      
      {@const groupedDependencies = (() => {
        const groups = new SvelteMap();
        
        // Group all issues by dependency
        for (const modIssue of compatibilityResults.issues) {
          for (const issue of modIssue.issues) {
            if (issue.dependency?.projectId) {
              const depId = issue.dependency.projectId;
              if (!groups.has(depId)) {
                groups.set(depId, {
                  dependency: issue.dependency,
                  type: issue.type,
                  versionInfo: issue.versionInfo,
                  message: issue.message,
                  affectedMods: []
                });
              }
              groups.get(depId).affectedMods.push({
                modName: modIssue.modName,
                mod: modIssue.mod
              });
            }
          }
        }
        
        return Array.from(groups.values());
      })()}
      
      {@const uniqueMissingDependencies = groupedDependencies.filter(group => group.type === 'missing')}
      
      {#if uniqueMissingDependencies.length > 1}
        <div class="bulk-download-section">
          <button 
            class="bulk-download-btn"
            on:click={() => handleBulkDependencyDownload(allMissingDependencies)}
            disabled={modEditsBlocked || serverRunning || bulkDownloadInProgress}
            title={modEditLockTitle || (serverRunning ? 'Server must be stopped to install dependencies' : `Download all ${uniqueMissingDependencies.length} missing dependencies`)}
          >
            {#if serverRunning}🔒{:else if bulkDownloadInProgress}⏳{:else}📦{/if} 
            {bulkDownloadInProgress ? `Downloading... (${bulkDownloadProgress}/${uniqueMissingDependencies.length})` : `Download All Dependencies (${uniqueMissingDependencies.length})`}
          </button>
        </div>
      {/if}
      
      <div class="issues-list">
        {#each groupedDependencies as dependencyGroup (dependencyGroup.dependency.projectId)}
          <div class="dependency-group dependency-{dependencyGroup.type}">
            <div class="dependency-header">
              <span class="dependency-type">
                {#if dependencyGroup.type === 'missing'}
                  ❌ Missing Dependency
                {:else if dependencyGroup.type === 'disabled'}
                  ⚠️ Disabled Dependency
                {:else if dependencyGroup.type === 'version_mismatch'}
                  🔄 Version Mismatch
                {:else if dependencyGroup.type === 'update_available'}
                  ⬆️ Update Available
                {:else}
                  ℹ️ {dependencyGroup.type}
                {/if}
              </span>
              <strong class="dependency-name">{dependencyGroup.dependency.name || 'Unknown'}</strong>
              {#if dependencyGroup.versionInfo}
                <span class="version-info">({dependencyGroup.versionInfo})</span>
              {/if}
              {#if dependencyGroup.type === 'missing' && dependencyGroup.dependency.projectId}
                <button 
                  class="dependency-download-btn"
                  on:click={() => handleDependencyDownload(dependencyGroup.dependency)}
                  disabled={modEditsBlocked || serverRunning}
                  title={modEditLockTitle || (serverRunning ? 'Server must be stopped to install dependencies' : `Download ${dependencyGroup.dependency.name}`)}
                >
                  {#if serverRunning}🔒{/if} Download
                </button>
              {/if}
            </div>
            <div class="affected-mods">
              <span class="affected-label">Required by:</span>
              <span class="affected-list">
                {dependencyGroup.affectedMods.map(mod => mod.modName).join(', ')}
              </span>
            </div>
            <div class="dependency-message">
              {dependencyGroup.message}
            </div>
          </div>
        {/each}
      </div>
    {:else}
      <div class="no-issues">
        <p>✅ All checked mods are compatible with no dependency issues!</p>
      </div>
    {/if}
  </div>
{/if}

<!-- Optional expanded drop zone (only shown when button is clicked) -->
{#if !dropZoneCollapsed}
<div class="drop-zone-container">
    <div class="drop-zone-full" 
         class:drag-highlight={isDragover}
         on:dragenter={handleAddButtonDragEnter}
         on:dragover={handleDragOver}
         on:dragleave={handleDragLeave}
         on:drop={handleDrop}
         role="button"
         tabindex="0"
         aria-label="Drop zone for mod files"
         transition:fly="{{ y: -20, duration: 300 }}">
      <div class="drop-zone-content">
        <div class="drop-icon">📦</div>
        <p>Drag and drop .jar files here</p>
        <p class="drop-or">or</p>
        <button class="browse-btn" disabled={modEditsBlocked} on:click={handleBrowseFiles}>Browse Files</button>
      </div>
      <button class="collapse-btn" on:click={toggleDropZone} title="Collapse drop zone">−</button>
    </div>
</div>
{/if}

<!-- Content table -->
<div class="table-container">
{#if $activeContentType === CONTENT_TYPES.MODS}
  <!-- Mods table with full functionality -->
  <table class="mods-table">
    <thead>
      <tr>
        <th class="chk sel-all" title="Select all" on:click={toggleSelectAll}>
          {#if selectedMods.size === filteredMods.length && selectedMods.size > 0}
            ■
          {:else if selectedMods.size > 0}
            ◩
          {:else}
            ▢
          {/if}
          <input type="checkbox"
                 checked={selectedMods.size === filteredMods.length}
                 indeterminate={selectedMods.size && selectedMods.size !== filteredMods.length}
                 on:change={toggleSelectAll}
                 style="opacity: 0; position: absolute; pointer-events: none;">
        </th>
        <th>Mod Name</th>
        <th class="loc">
          <div class="loc-head">
            <span>Location</span>
            <button
              type="button"
              class="loc-fill-btn"
              title={suggestedLocationAssignments.length
                ? `Fill ${suggestedLocationAssignments.length} unassigned mod location${suggestedLocationAssignments.length === 1 ? '' : 's'} with the suggested value`
                : 'No unassigned mods with suggestions right now'}
              disabled={modEditsBlocked || applyingSuggestedLocations || suggestedLocationAssignments.length === 0}
              on:click={handleApplySuggestedLocations}>
              {#if applyingSuggestedLocations}
                Applying...
              {:else}
                Fill Empty{suggestedLocationAssignments.length ? ` (${suggestedLocationAssignments.length})` : ''}
              {/if}
            </button>
          </div>
        </th>
        <th class="ver">Current</th>
        <th class="alert">⚠️</th>
        <th class="status">Status</th>
        <th class="upd">Update</th>
        <th class="act">Actions</th>
      </tr>
    </thead>

  <tbody>
    {#if filteredMods.length === 0 && searchTerm}
      <tr>
        <td colspan="8" class="no-results">
          No mods found matching "{searchTerm}"
        </td>
      </tr>
    {:else}
      {#each filteredMods as mod (mod)}
      {@const modInfo = infoByFile.get(mod) || null}
      {@const modCategoryInfo = categorizedModInfoByFile.get(mod) || null}
      {@const confirmedMatch = $confirmedModrinthMatches.get(mod)}
      {@const location = modCategoryInfo?.category || UNASSIGNED_CATEGORY}
        {@const recommendedLocation = recommendedLocationByFile.get(mod)}
        {@const isDisabled = $disabledMods.has(mod)}
        {@const canUpdateWhileRunning = location === 'client-only'}
        {@const updateBlockedByServer = modEditsBlocked || (serverRunning && !canUpdateWhileRunning)}
        {@const manageBlockedByServer = modEditsBlocked || disabledSaveInProgress || (serverRunning && !canUpdateWhileRunning)}
        {@const locationSelectionDisabled = modEditsBlocked || isDisabled || (serverRunning && location !== UNASSIGNED_CATEGORY && location !== 'client-only')}
        {@const borderColor = locColor[location] || '#2c82ff'}
        
        <tr class:selected={selectedMods.has(mod)} 
            class:disabled={isDisabled}
            style="border-left-color:{borderColor}; border-left-width: 4px; border-left-style: solid;">
        <!-- checkbox -->
        <td>
          <input type="checkbox"
                 checked={selectedMods.has(mod)}
                 on:change={() => toggleSelect(mod)} />
        </td>

        <!-- name + MC version tag -->
        <td>
          {#each [mod] as modKey (modKey)}
            {@const confirmedMatch = $confirmedModrinthMatches.get(mod)}
            <strong>
              {#if confirmedMatch}
                {confirmedMatch.modrinthData.title}
              {:else}
                {modCategoryInfo?.name || mod}
              {/if}
            </strong>
          {/each}
          {#if modInfo && modInfo.mcVersion}
            <span class="mc-tag">MC {modInfo.mcVersion}</span>
          {/if}
        </td>

        <!-- location selector -->
        <td>
          <select
            class={`loc-select loc-select--${location}`}
            title={modEditLockTitle || getLocationSelectTitle(recommendedLocation)}
            disabled={locationSelectionDisabled}
            value={location}
            on:change={(e) => handleCategoryChange(mod, e)}>
            <option value={UNASSIGNED_CATEGORY}>{getLocationOptionLabel(UNASSIGNED_CATEGORY, recommendedLocation)}</option>
            <option value="server-only">{getLocationOptionLabel('server-only', recommendedLocation)}</option>
            <option value="client-only">{getLocationOptionLabel('client-only', recommendedLocation)}</option>
            <option value="both">{getLocationOptionLabel('both', recommendedLocation)}</option>
          </select>
          {#if recommendedLocation}
            <div class="location-hint">
              Suggested: {getRecommendedLocationLabel(recommendedLocation)}
            </div>
          {/if}
          {#if (location === 'client-only' || location === 'both')}
            <label class="req">
              <input type="checkbox"
                       disabled={isDisabled}
                     checked={modCategoryInfo?.required}
                     on:change={(e) => handleRequirementChange(mod, e)} />
              required
            </label>
          {/if}
        </td>

        <!-- current version -->
        <td class="ver">
          {#each [mod] as modKey (modKey)}
            {@const confirmedMatch = $confirmedModrinthMatches.get(mod)}
            
            {#if confirmedMatch}
              <!-- Show just the version like other mods -->
              {#if confirmedMatch.modrinthData.selectedVersion}
                <code title="Modrinth version: {confirmedMatch.modrinthData.selectedVersion.versionNumber || confirmedMatch.modrinthData.selectedVersion.version_number}">
                  {confirmedMatch.modrinthData.selectedVersion.versionNumber || confirmedMatch.modrinthData.selectedVersion.version_number}
                </code>
                <button 
                  class="reset-match-btn" 
                  title="Reset Modrinth match and search again"
                  on:click={() => resetModMatch(mod)}
                >
                  🔄
                </button>
              {:else if modInfo && modInfo.versionNumber}
                <code title={generateVersionTooltip(modInfo)}>{modInfo.versionNumber}</code>
                <button 
                  class="reset-match-btn" 
                  title="Reset Modrinth match and search again"
                  on:click={() => resetModMatch(mod)}
                >
                  🔄
                </button>
              {:else}
                {@const cached = getCachedVersion(mod)}
                {#if cached}
                  <code title="Cached version (refreshing in background)">{cached}</code>
                {:else if showLoadingIndicator}
                  <span class="loading">Loading...</span>
                {:else if $isLoading || loadingVersionInfo}
                  <span class="loading" style="visibility:hidden;">Loading...</span>
                {:else}
                  {#if !initialUiSuppression}
                    <div class="no-version-info">
                      <span>No version info</span>
                      <button 
                        class="reset-match-btn" 
                        title="Reset Modrinth match and search again"
                        on:click={() => resetModMatch(mod)}
                      >
                        🔄
                      </button>
                    </div>
                  {/if}
                {/if}
              {/if}
            {:else if modInfo && modInfo.versionNumber}
              <!-- Show basic version info when no confirmed match but mod has version info -->
              <code title={generateVersionTooltip(modInfo)}>{modInfo.versionNumber}</code>
            {:else}
              <!-- No version info and no confirmed match - check if we're loading -->
              {@const cached = getCachedVersion(mod)}
              {#if cached}
                <code title="Cached version (refreshing in background)">{cached}</code>
              {:else if showLoadingIndicator}
                <span class="loading">Loading...</span>
              {:else if $isLoading || loadingVersionInfo}
                <span class="loading" style="visibility:hidden;">Loading...</span>
              {:else}
                {#if !initialUiSuppression}
                  <div class="no-version-info">
                    <span>No version info</span>
                  </div>
                {/if}
              {/if}
              
              <!-- Modrinth matching UI for unmatched mods without version info -->
              {#if !suppressMatchingUi && !initialUiSuppression && !getCachedVersion(mod)}
                <ModrinthMatchConfirmation 
                  fileName={mod}
                  on:matchConfirmed={handleMatchConfirmed}
                  on:matchRejected={handleMatchRejected}
                  on:triggerAutoSearch={handleTriggerAutoSearch}
                  on:triggerManualSearch={handleTriggerManualSearch}
                />
              {/if}
            {/if}
          {/each}
        </td>

          <!-- warning/error column -->
          <td class="alert">
            {#if hasCompatibilityIssues(mod)}
              <span class="warn-badge" title="Compatibility issues detected">⚠️</span>
            {/if}
          </td>

          <!-- status column -->
          <td class="status">
            {#if isDisabled}
              <span class="status-badge disabled">Disabled</span>
            {:else}
              <span class="status-badge enabled">Enabled</span>
            {/if}
          </td>

        <!-- update badge / selector trigger -->
        <td class="upd">
          {#if isDisabled}
            {@const disabledUpdateInfo = findDisabledUpdate($disabledModUpdates, mod)}
            {#if $isCheckingUpdates}
              <span class="tag ok" title="Checking for updates...">Checking...</span>
            {:else if disabledUpdateInfo && isDisabledUpdateActionable(disabledUpdateInfo, mod)}
              <div class="update-actions compact">
                <button class="tag new clickable upd-btn"
                        disabled={updateBlockedByServer}
                        on:click={() => handleEnableAndUpdate(mod)}
                        title={modEditLockTitle || (updateBlockedByServer ? 'Stop the server to enable and update server or shared mods.' : `Enable and update to ${disabledUpdateInfo.latestVersion}`)}>
                  {#if updateBlockedByServer}🔒{/if} ↑ <span class="ver-label">{disabledUpdateInfo.latestVersion}</span>
                </button>
                <button class="ghost sm ignore-btn"
                        aria-label="Ignore this version"
                        title="Ignore this version (won't show until a newer one exists)"
                        on:click={() => {
                          const ui = disabledUpdateInfo;
                          if (!ui) return;
                          const updateKey = ui.fileName || normalizeFileName(mod);
                          disabledModUpdates.update(m => {
                            const nm = new SvelteMap(m);
                            if (updateKey) nm.delete(updateKey);
                            if (updateKey && updateKey !== mod) nm.delete(mod);
                            return nm;
                          });
                          ignoreUpdate(updateKey || mod, ui.latestVersionId, ui.latestVersion);
                        }}>
                  ✖
                </button>
              </div>
            {:else}
              <span class="tag ok" title="Enable to check for updates">-</span>
            {/if}
          {:else if $isCheckingUpdates}
            <span class="tag ok" title="Checking for updates...">Checking...</span>
          {:else if $modsWithUpdates.has(mod)}
            {@const updateInfo = $modsWithUpdates.get(mod)}
            <div class="update-actions compact">
              <button class="tag new clickable upd-btn"
                      disabled={updateBlockedByServer}
                      on:click={() => updateModToLatest(mod)}
                      title={modEditLockTitle || (updateBlockedByServer ? 'Stop the server to update server or shared mods.' : `Update to ${updateInfo.versionNumber}`)}>
                {#if updateBlockedByServer}🔒{/if} ↑ <span class="ver-label">{updateInfo.versionNumber}</span>
              </button>
              <button class="ghost sm ignore-btn"
                      aria-label="Ignore this version"
                      title="Ignore this version (won't show until a newer one exists)"
                      on:click={() => {
                        const ui = updateInfo;
                        if (!ui) return;
                        modsWithUpdates.update(m => {
                          const nm = new SvelteMap(m);
                          nm.delete(mod);
                          try {
                            const info = $installedModInfo.find(i => i.fileName === mod);
                            if (info && info.projectId) nm.delete(`project:${info.projectId}`);
                          } catch {}
                          return nm;
                        });
                        ignoreUpdate(mod, ui.id, ui.versionNumber || ui.version_number || ui.name);
                      }}>
                ✖
              </button>
            </div>
          {:else}
            <span class="tag ok" title={isDisabled ? 'Mod is disabled' : 'Up to date'}>{isDisabled ? '—' : 'Up to date'}</span>
          {/if}
        </td>

        <!-- action buttons -->
        <td class="act">
          <button class="danger sm"
                  disabled={manageBlockedByServer}
                  title={modEditLockTitle || (manageBlockedByServer ? 'Stop the server to delete server or shared mods' : 'Delete mod')}
                  on:click={() => showDeleteConfirmation(mod)}>
            {#if manageBlockedByServer}🔒{/if} 🗑
          </button>

            {#if isDisabled}
              <button class="primary sm"
                      disabled={manageBlockedByServer}
                      title={modEditLockTitle || (manageBlockedByServer ? 'Stop the server to enable server or shared mods' : 'Enable mod')}
                      on:click={() => confirmToggleModStatus(mod, true)}>
                {#if manageBlockedByServer}🔒{/if} Enable
              </button>
            {:else}
          <button class="warn sm"
                  disabled={manageBlockedByServer}
                  title={modEditLockTitle || (manageBlockedByServer ? 'Stop the server to disable server or shared mods' : 'Disable mod')}
                      on:click={() => confirmToggleModStatus(mod, false)}>
                {#if manageBlockedByServer}🔒{/if} Disable
          </button>
              
              <button class="ghost sm" 
                      title={modEditLockTitle || 'Change version'}
                      disabled={manageBlockedByServer}
                      on:click={() => toggleVersionSelector(mod)}>
                {#if manageBlockedByServer}🔒{/if} {$expandedInstalledMod === mod ? '▲' : '▼'}
              </button>
            {/if}
        </td>
      </tr>

        {#if !isDisabled && $expandedInstalledMod === mod}
          {@const confirmedMatch = $confirmedModrinthMatches.get(mod)}
          {@const projectId = confirmedMatch?.projectId || modInfo?.projectId}
          {@const versionLookupKey = getInstalledVersionLookupKey(projectId, CONTENT_TYPES.MODS, instanceVersionContext)}
          
        <tr transition:fly="{{ x: 10, duration: 100 }}">
            <td colspan="8">
            <div class="versions">
              {#if !projectId}
                <span class="err">No project information available</span>
              {:else if !installedModVersionsCache[versionLookupKey]}
                <span class="loading">Loading versions...</span>
              {:else if installedModVersionsCache[versionLookupKey]?.length === 0}
                <span class="err">No versions available</span>
              {:else}
                {#each installedModVersionsCache[versionLookupKey] || [] as version (version.id)}
                  {@const isCurrentVersion = modInfo && modInfo.versionId === version.id}
                  <button
                    class:sel={isCurrentVersion}
                    disabled={modEditsBlocked || isCurrentVersion}
                    on:click={() => switchToVersion(mod, projectId, version.id)}>
                    {version.versionNumber || version.name}
                    {#if isCurrentVersion} (current){/if}
                  </button>
                {/each}
              {/if}
            </div>
          </td>
        </tr>
      {/if}
    {/each}
      {/if}
    </tbody>
  </table>
{:else}
  <!-- Enhanced table for shaders and resource packs -->
  <table class="mods-table">
    <thead>
      <tr>
        <th class="chk sel-all" title="Select all" on:click={toggleSelectAll}>
          {#if selectedMods.size === filteredMods.length && selectedMods.size > 0}
            ■
          {:else if selectedMods.size > 0}
            ◩
          {:else}
            ▢
          {/if}
          <input type="checkbox"
                 checked={selectedMods.size === filteredMods.length}
                 indeterminate={selectedMods.size && selectedMods.size !== filteredMods.length}
                 on:change={toggleSelectAll}
                 style="opacity: 0; position: absolute; pointer-events: none;">
        </th>
        <th>{$activeContentType === CONTENT_TYPES.SHADERS ? 'Shader' : 'Resource Pack'} Name</th>
        <th class="loc">Location</th>
        <th class="ver">Current</th>
        <th class="upd">Update</th>
        <th class="act">Actions</th>
      </tr>
    </thead>

    <tbody>
      {#if filteredMods.length === 0 && searchTerm}
        <tr>
          <td colspan="6" class="no-results">
            No {$activeContentType === CONTENT_TYPES.SHADERS ? 'shaders' : 'resource packs'} found matching "{searchTerm}"
          </td>
        </tr>
      {:else}
        {#each filteredMods as item (item)}
          {@const info = infoByFile.get(item) || null}
          <tr class:selected={selectedMods.has(item)}>
            <!-- checkbox -->
            <td>
              <input type="checkbox"
                     checked={selectedMods.has(item)}
                     on:change={() => toggleSelect(item)} />
            </td>

            <!-- name -->
            <td>
              <strong>{item.replace(/\.(zip|jar)$/i, '')}</strong>
            </td>

            <!-- location (read-only for now) -->
            <td class="loc">
              <span class="tag ok">Client Only</span>
            </td>

            <!-- current version -->
            <td class="ver">
              {#if info && info.versionNumber && info.versionNumber !== 'Unknown'}
                <code title={generateVersionTooltip(info)}>{info.versionNumber}</code>
              {:else if info && info.versionNumber === 'Unknown'}
                <span class="no-versions" title="Version information not available in file">Unknown</span>
              {:else}
                {#if showLoadingIndicator}
                  <span class="loading">Loading...</span>
                {:else if $isLoading || loadingVersionInfo}
                  <span class="loading" style="visibility:hidden;">Loading...</span>
                {:else}
                  <span class="no-versions">No version info</span>
                {/if}
              {/if}
            </td>

            <!-- update column -->
            <td class="upd">
              {#if $isCheckingUpdates}
                <span class="tag ok" title="Checking for updates...">Checking...</span>
              {:else if $modsWithUpdates.has(item)}
        {@const updateInfo = $modsWithUpdates.get(item)}
                <div class="update-actions compact">
                  <button class="tag new clickable upd-btn" 
            title={`Update to ${updateInfo?.versionNumber || updateInfo?.latestVersion || updateInfo?.version_number || updateInfo?.name || 'latest'}`}
                            on:click={() => updateContentToLatest(item)}>
          ↑ <span class="ver-label">{updateInfo?.versionNumber || updateInfo?.latestVersion || updateInfo?.version_number || 'latest'}</span>
                  </button>
                  <button class="ghost sm ignore-btn"
                          aria-label="Ignore this version"
                          title="Ignore this version (won't show until a newer one exists)"
                          on:click={() => {
                            const ui = updateInfo; // snapshot
                            if (!ui) return;
                            modsWithUpdates.update(m => { 
                              const nm = new SvelteMap(m); 
                              nm.delete(item); 
                              try {
                                const info = $installedModInfo.find(i => i.fileName === item);
                                if (info && info.projectId) nm.delete(`project:${info.projectId}`);
                              } catch {}
                              return nm; 
                            });
                            ignoreUpdate(item, ui.id, ui.versionNumber || ui.version_number || ui.latestVersion || ui.name);
                          }}>
                    ✖
                  </button>
                </div>
              {:else}
                <span class="tag ok">Up to date</span>
              {/if}
            </td>

            <!-- action buttons -->
            <td class="act">
              <button class="danger sm"
                      disabled={serverRunning}
                      title={serverRunning ? 'Stop the server to delete files' : `Delete ${$activeContentType === CONTENT_TYPES.SHADERS ? 'shader' : 'resource pack'}`}
                      on:click={() => showDeleteConfirmation(item)}>
                {#if serverRunning}🔒{/if} 🗑
              </button>
              {#if info && info.projectId}
                <button class="ghost sm" 
                        title="Change version" 
                        disabled={serverRunning}
                        on:click={() => toggleVersionSelector(item)}>
                  {#if serverRunning}🔒{/if} {$expandedInstalledMod === item ? '▲' : '▼'}
                </button>
              {/if}
            </td>
          </tr>
          
          <!-- Version selector for shaders/resource packs -->
          {#if $expandedInstalledMod === item && info && info.projectId}
            {@const projectId = info.projectId}
            {@const versionLookupKey = getInstalledVersionLookupKey(projectId, $activeContentType, instanceVersionContext)}
            <tr transition:fly="{{ x: 10, duration: 100 }}">
              <td colspan="6" style="padding: 0;">
                <div class="versions">
                {#if installedModVersionsCache[versionLookupKey] === undefined}
                  <span class="loading">Loading versions...</span>
                {:else if installedModVersionsCache[versionLookupKey]?.length === 0}
                  <span class="err">No versions available</span>
                {:else}
                  {#each installedModVersionsCache[versionLookupKey] || [] as version (version.id)}
                    {@const isCurrentVersion = info && info.versionId === version.id}
                    <button
                      class:sel={isCurrentVersion}
                      disabled={isCurrentVersion}
                      on:click={() => switchToContentVersion(item, projectId, version.id)}
                    >
                      {version.versionNumber}
                    </button>
                  {/each}
                {/if}
                </div>
              </td>
            </tr>
          {/if}
        {/each}
      {/if}
    </tbody>
  </table>
{/if}
    </div>



<!-- Confirmation Dialogs -->
<ConfirmationDialog
  bind:visible={confirmDeleteVisible}
  title="Delete Mod"
  message={modToDelete ? `Are you sure you want to delete ${modToDelete}?` : 'Are you sure you want to delete this mod?'}
  confirmText="Delete"
  cancelText="Cancel"
  confirmType="danger"
  on:confirm={confirmDeleteMod}
  on:cancel={() => { confirmDeleteVisible = false; }}
/>

<!-- Modrinth Manual Matching Modal -->
<ModrinthManualMatchingModal
  on:matchConfirmed={handleMatchConfirmed}
/>


<style>
  /* ——————————————————— CSS variables (scoped to component) ——————————————————— */
  .mods-table {
    --row-py: 3px;
    --cell-px: 6px;
    --top-nav: 60px;
  }
  
  /* Color tokens for theming */
  :root {
    --col-ok: #14a047;
    --col-warn: #c9801f;
    --col-danger: #b33;
    --col-primary: #0a84ff;
    --col-server: #2c82ff;
    --col-client: #34d58a;
    --col-both: #f5aa28;
    --bg-primary: #181818;
    --bg-secondary: #141414;
    --bg-tertiary: #1a1a1a;
    --text-primary: #ddd;
    --text-secondary: #aaa;
    --border-color: #333;
  }

  /* ——————————————————— container & table ——————————————————— */
  
  .mods-header { 
    display: flex; 
    justify-content: space-between; 
    align-items: center; 
    gap: 8px; 
    margin-bottom: 6px; 
    flex-wrap: wrap;
  }
  .mods-header .left { display: flex; gap: 6px; flex-wrap: wrap; }
  .bulk { display: flex; gap: 6px; align-items: center; flex-wrap: wrap; }
  
  /* Unified toolbar */
  .mods-toolbar {
    display: flex; 
    align-items: center; 
    gap: 4px; 
    background: var(--bg-tertiary); 
    padding: 3px 8px; 
    border-radius: 6px;
    margin-bottom: 4px;
  }
  
  /* Compatibility Results Styling */
  .compatibility-results {
    background: var(--bg-tertiary);
    border: 1px solid var(--border-color);
    border-radius: 6px;
    padding: 12px;
    margin-bottom: 12px;
    font-size: 0.9rem;
  }
  
  .results-header {
    display: flex;
    justify-content: space-between;
    align-items: center;
    margin-bottom: 8px;
  }
  
  .results-header h4 {
    margin: 0;
    color: var(--text-primary);
    font-size: 1rem;
  }
  
  .close-results {
    background: none;
    border: none;
    color: var(--text-secondary);
    cursor: pointer;
    font-size: 1.2rem;
    padding: 2px 6px;
    border-radius: 3px;
    transition: all 0.15s;
  }
  
  .close-results:hover {
    background: rgba(255, 255, 255, 0.1);
    color: var(--text-primary);
  }
  
  .results-summary {
    display: flex;
    gap: 16px;
    margin-bottom: 12px;
    padding: 8px;
    background: var(--bg-secondary);
    border-radius: 4px;
    flex-wrap: wrap;
  }
  
  .summary-stat {
    color: var(--text-secondary);
    font-size: 0.85rem;
  }
  
  .summary-stat strong {
    color: var(--text-primary);
  }
  
  .issues-list {
    max-height: 300px;
    overflow-y: auto;
  }
  
  .dependency-group {
    margin-bottom: 12px;
    padding: 12px;
    background: var(--bg-secondary);
    border-radius: 6px;
    border-left: 3px solid var(--col-warn);
  }
  
  .dependency-group.dependency-missing {
    border-left-color: var(--col-danger);
  }
  
  .dependency-group.dependency-version_mismatch {
    border-left-color: var(--col-primary);
  }
  
  .dependency-group.dependency-update_available {
    border-left-color: var(--col-ok);
  }
  
  .dependency-group.dependency-disabled {
    border-left-color: var(--col-warn);
  }
  
  .dependency-header {
    display: flex;
    align-items: center;
    gap: 8px;
    margin-bottom: 8px;
    flex-wrap: wrap;
  }
  
  .dependency-type {
    flex-shrink: 0;
    font-weight: 500;
    color: var(--text-primary);
    font-size: 0.9rem;
  }
  
  .dependency-name {
    color: var(--text-primary);
    font-size: 1rem;
  }
  
  .affected-mods {
    margin-bottom: 6px;
    font-size: 0.85rem;
  }
  
  .affected-label {
    color: var(--text-secondary);
    font-weight: 500;
  }
  
  .affected-list {
    color: var(--text-primary);
    margin-left: 4px;
  }
  
  .dependency-message {
    color: var(--text-secondary);
    font-size: 0.8rem;
    font-style: italic;
  }
  
  .version-info {
    color: var(--col-primary);
    font-weight: 500;
  }
  
  .issue-message {
    font-style: italic;
    color: var(--text-secondary);
  }
  
  .dependency-download-btn {
    background: var(--col-primary);
    color: white;
    border: none;
    padding: 4px 8px;
    border-radius: 4px;
    font-size: 0.8rem;
    cursor: pointer;
    transition: all 0.15s;
    margin-left: 8px;
    flex-shrink: 0;
  }
  
  .dependency-download-btn:hover:not(:disabled) {
    background: #0066cc;
    transform: translateY(-1px);
  }
  
  .dependency-download-btn:disabled {
    background: var(--text-secondary);
    cursor: not-allowed;
    opacity: 0.6;
  }
  
  .bulk-download-section {
    margin-bottom: 12px;
    padding: 8px;
    background: var(--bg-secondary);
    border-radius: 4px;
    border-left: 3px solid var(--col-primary);
  }
  
  .bulk-download-btn {
    background: var(--col-primary);
    color: white;
    border: none;
    padding: 8px 16px;
    border-radius: 4px;
    font-size: 0.9rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.15s;
    width: 100%;
  }
  
  .bulk-download-btn:hover:not(:disabled) {
    background: #0066cc;
    transform: translateY(-1px);
  }
  
  .bulk-download-btn:disabled {
    background: var(--text-secondary);
    cursor: not-allowed;
    opacity: 0.6;
  }
  
  .no-issues {
    text-align: center;
    padding: 16px;
    color: var(--col-ok);
  }
  
  .no-issues p {
    margin: 0;
    font-size: 0.9rem;
  }
  
  /* Table container - ensure no width constraints */
  .table-container {
    width: 100%;
  }
  
  .mods-table { 
    width: 100%; 
    border-collapse: collapse; 
    font-size: 0.9rem;
    background: linear-gradient(to bottom, var(--bg-primary), var(--bg-secondary));
    table-layout: fixed; /* FORCE FIXED LAYOUT - prevents action column cutoff */
    margin-top: 8px;
  }
  .mods-table th, .mods-table td { 
    padding: var(--row-py) var(--cell-px); 
    overflow: hidden; /* Prevent content spillover */
    text-overflow: ellipsis; /* Add ellipsis for long text */
    white-space: nowrap; /* Prevent text wrapping that breaks layout */
  }
  .mods-table tr { 
    border-left: 4px solid transparent; 
    transition: background-color 0.15s, box-shadow 0.15s, border-left-color 0.15s; 
  }
  .mods-table thead { 
    background: var(--bg-tertiary); 
    position: sticky; 
    top: calc(var(--top-nav) + 6px); 
    z-index: 6; 
  }
  .mods-table tbody tr:nth-child(even) { background: rgba(24, 24, 24, 0.8); }
  .mods-table tbody tr:hover { 
    background: #212121; 
    box-shadow: 0 0 4px rgba(255, 255, 255, 0.1);
  }
  .mods-table tbody tr:hover[style*="border-left-color:#2c82ff"] {
    box-shadow: 0 0 6px rgba(44, 130, 255, 0.3);
  }
  .mods-table tbody tr:hover[style*="border-left-color:#34d58a"] {
    box-shadow: 0 0 6px rgba(52, 213, 138, 0.3);
  }
  .mods-table tbody tr:hover[style*="border-left-color:#f5aa28"] {
    box-shadow: 0 0 6px rgba(245, 170, 40, 0.3);
  }
  .mods-table tbody tr:focus-within { 
    background: #232323; 
    outline: 1px solid #3a90ff; 
  }
  
  /* Column widths - Main table - PERCENTAGE BASED */
  .mods-table th.chk, .mods-table td:nth-child(1) { width: 5%; min-width: 40px; }
  .mods-table th:nth-child(2), .mods-table td:nth-child(2) { width: 25%; min-width: 150px; } /* Mod name */
  .mods-table th.loc, .mods-table td:nth-child(3) { width: 20%; min-width: 170px; } /* Location */
  .mods-table th.ver, .mods-table td:nth-child(4) { width: 20%; min-width: 200px; } /* Current */
  .mods-table th.alert, .mods-table td:nth-child(5) { width: 4%; min-width: 28px; } /* Alert */
  .mods-table th.status, .mods-table td:nth-child(6) { width: 10%; min-width: 70px; } /* Status */
  .mods-table th.upd, .mods-table td:nth-child(7) { width: 10%; min-width: 70px; } /* Update */
  .mods-table th.act, .mods-table td:nth-child(8) { width: 11%; min-width: 90px; } /* Actions */
  

  .loc-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
  }

  .loc-fill-btn {
    font-size: 0.7rem;
    line-height: 1.2;
    padding: 3px 6px;
    border-radius: 999px;
    border: 1px solid rgba(245, 170, 40, 0.35);
    background: rgba(245, 170, 40, 0.12);
    color: var(--text-primary);
    cursor: pointer;
    transition: background 0.15s ease, border-color 0.15s ease, opacity 0.15s ease;
    white-space: nowrap;
  }

  .loc-fill-btn:hover:not(:disabled) {
    background: rgba(245, 170, 40, 0.2);
    border-color: rgba(245, 170, 40, 0.55);
  }

  .loc-fill-btn:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }


  /* ——————————————————— row specifics ——————————————————— */
  tr.selected { background: #23324a; }
  
  /* Disabled mod styling - exactly like client mods */
  tr.disabled {
    opacity: 0.7;
    background: rgba(139, 69, 19, 0.15) !important;
    transition: all 0.3s ease;
  }
  
  .mc-tag { 
    background: var(--border-color); 
    color: var(--text-secondary); 
    padding: 0 4px; 
    border-radius: 3px; 
    margin-left: 4px; 
    font-size: 0.75rem; 
  }
  .loc-select { 
    font-size: 0.75rem; 
    background: var(--bg-secondary); 
    border: 1px solid var(--border-color); 
    color: var(--text-primary); 
    border-radius: 3px; 
    padding: 1px 2px;
    appearance: none;
    background-image: url('data:image/svg+xml;charset=US-ASCII,<svg xmlns="http://www.w3.org/2000/svg" width="10" height="6" fill="%23999"><path d="M0 0l5 6 5-6z"/></svg>');
    background-repeat: no-repeat;
    background-position: 95% 50%;
    background-size: 10px;
    padding-right: 16px;
  }
  .loc-select--server-only {
    border-color: var(--col-server);
    box-shadow: inset 0 0 0 1px rgba(44, 130, 255, 0.25);
  }
  .loc-select--client-only {
    border-color: var(--col-client);
    box-shadow: inset 0 0 0 1px rgba(52, 213, 138, 0.25);
  }
  .loc-select--both {
    border-color: var(--col-both);
    box-shadow: inset 0 0 0 1px rgba(245, 170, 40, 0.3);
  }
  .loc-select--unassigned {
    border-color: var(--border-color);
  }
  .location-hint {
    margin-top: 4px;
    font-size: 0.72rem;
    color: var(--text-secondary);
  }
  .req { 
    font-size: 0.75rem; 
    color: var(--text-secondary); 
    margin-left: 4px; 
    display: flex;
    align-items: center;
    gap: 2px;
  }
  .ver, .upd, .alert, .status { text-align: center; white-space: nowrap; }
  
  /* Version column specific styling with hover tooltip */
  .ver {
    font-size: 0.8rem; /* Slightly smaller to prevent truncation */
    position: relative;
  }
  
  .ver code {
    font-size: 0.75rem; /* Even smaller for version numbers */
    padding: 1px 3px;
    background: rgba(255, 255, 255, 0.1);
    border-radius: 2px;
    cursor: help; /* Show it's hoverable */
  }

  .version-button {
    font-size: 0.75rem;
    padding: 1px 3px;
    background: rgba(255, 255, 255, 0.1);
    border-radius: 2px;
    border: none;
    color: inherit;
    font-family: monospace;
    cursor: pointer;
    transition: all 0.15s;
  }

  .version-button:hover {
    background: rgba(255, 255, 255, 0.2);
    transform: translateY(-1px);
  }

  .reset-match-btn {
    background: none;
    border: none;
    font-size: 0.6rem;
    cursor: pointer;
    opacity: 0.5;
    padding: 1px 2px;
    border-radius: 2px;
    transition: opacity 0.2s, background-color 0.2s;
    margin-left: 4px;
    color: #94a3b8;
    vertical-align: middle;
  }

  .reset-match-btn:hover {
    opacity: 1;
    background: rgba(255, 255, 255, 0.1);
    color: #f1f5f9;
  }
  
  /* Hover tooltip for version with enhanced installation date display */
  .ver code:hover::after {
    content: attr(title);
    position: absolute;
    bottom: 100%;
    left: 50%;
    transform: translateX(-50%);
    background: #2a2a2a;
    color: #e2e8f0;
    padding: 10px 14px;
    border-radius: 8px;
    font-size: 0.8rem;
    white-space: pre-line;
    z-index: 1000;
    pointer-events: none;
    border: 1px solid #4a5568;
    box-shadow: 0 6px 16px rgba(0, 0, 0, 0.4);
    max-width: 280px;
    text-align: left;
    line-height: 1.5;
    font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif;
  }
  
  /* Update column with tooltip */
  .upd {
    position: relative;
  }
  /* Prevent stray text nodes (e.g., a lone '.') from rendering next to the button */
  td.upd { font-size: 0; }
  td.upd > .tag { font-size: 0.72rem; }
  td.upd { width: 170px; } /* ensure enough horizontal space for update + ignore */
  
  .tag.clickable:hover::after {
    content: attr(title);
    position: absolute;
    bottom: 100%;
    left: 50%;
    transform: translateX(-50%);
    background: #333;
    color: white;
    padding: 4px 8px;
    border-radius: 4px;
    font-size: 0.8rem;
    white-space: nowrap;
    z-index: 1000;
    pointer-events: none;
    border: 1px solid #555;
  }
  
  .alert { 
    text-align: center; 
    padding: 0 !important;
    width: 28px;
  }
  .warn-badge {
    font-size: 0.9rem;
    color: var(--col-warn);
    cursor: help;
    transition: all 0.15s;
    opacity: 0.7;
  }
  .warn-badge:hover {
    color: #ff9500;
    filter: drop-shadow(0 0 2px rgba(255, 149, 0, 0.5));
    opacity: 1;
  }
  
  /* Checkbox column */
  .chk {
    position: relative;
    text-align: center;
  }
  .sel-all {
    color: #666;
    cursor: pointer;
    user-select: none;
    transition: color 0.15s;
  }
  .sel-all:hover {
    color: var(--text-secondary);
  }
  .chk input[type="checkbox"] {
    position: relative;
    z-index: 1;
  }
  .ok { color: var(--col-ok); font-size: 0.75rem; }
  .act { 
    white-space: nowrap; 
    text-align: center; /* Center align for better visual balance */
  }
  
  .act button {
    display: block;
    margin-bottom: 2px;
    width: 100%;
    font-size: 0.7rem;
    padding: 1px 4px;
  }
  
  .act button:last-child {
    margin-bottom: 0;
  }
  .no-results {
    text-align: center;
    color: #666;
    font-style: italic;
    padding: 20px !important;
  }
  
  /* ——————————————————— compact tag badges ——————————————————— */
  .tag {
    display: inline-block; 
    padding: 0 6px; 
    border-radius: 3px;
    font-size: 0.72rem; 
    line-height: 18px; 
    user-select: none;
    border: none;
    font-family: inherit;
  }
  .tag.ok { background: #123b20; color: var(--col-ok); }
  .tag.new { background: #0b2c48; color: #4af; }
  .tag.clickable { 
    cursor: pointer; 
    transition: all 0.15s; 
  }
  .tag.clickable:hover:not(:disabled) { 
    background: #165a7a; 
    color: #6cf; 
  }
  .tag.clickable:disabled { 
    opacity: 0.5; 
    cursor: not-allowed; 
  }

  /* Update actions wrapper (update + ignore) */
  .update-actions { display: inline-flex; align-items: center; gap: 4px; }
  .ignore-btn { 
    line-height: 1; 
    padding: 2px 4px; 
    background: #222; 
    border: 1px solid #333; 
    color: #888; 
  }
  .ignore-btn:hover:not(:disabled) { background:#333; color:#bbb; }
  .update-actions.compact { 
    max-width: 100%; 
    display: flex; 
    align-items: stretch; 
    gap: 4px; 
  }
  .update-actions.compact .upd-btn { 
    flex: 1 1 auto; 
    min-width: 0; 
    display: inline-flex; 
    align-items: center; 
    gap: 2px; 
  }
  .update-actions.compact .ignore-btn { 
    flex: 0 0 26px; 
    display: inline-flex; 
    justify-content: center; 
    align-items: center; 
  }
  .update-actions.compact .upd-btn .ver-label { 
    max-width: calc(100% - 4px); 
    overflow: hidden; 
    text-overflow: ellipsis; 
    white-space: nowrap; 
    display: inline-block; 
  }

  /* Status badges */
  .status-badge {
    padding: 0.25rem 0.5rem;
    border-radius: 4px;
    font-size: 0.55rem; /* Further reduced from 0.6rem for consistency */
    font-weight: 500;
    text-transform: uppercase;
  }

  .status-badge.enabled {
    background: rgba(34, 197, 94, 0.2);
    color: #22c55e;
    border: 1px solid rgba(34, 197, 94, 0.3);
  }

  .status-badge.disabled {
    background: rgba(239, 68, 68, 0.2);
    color: #ef4444;
    border: 1px solid rgba(239, 68, 68, 0.3);
  }

  /* ——————————————————— versions expander ——————————————————— */
  .versions { 
    display: flex; 
    flex-wrap: wrap; 
    gap: 4px; 
    padding: 8px; 
    background: #101010; 
    border: 1px solid #333; 
    border-radius: 4px;
    width: 100%;
    box-sizing: border-box;
  }
  .versions button { 
    padding: 4px 8px; 
    font-size: 0.75rem; 
    border-radius: 3px; 
    background: #262626; 
    border: 1px solid #444; 
    color: #ccc; 
    cursor: pointer;
    flex-shrink: 0;
    white-space: nowrap;
  }
  .versions button:hover:not(:disabled) { background: #2d2d2d; }
  .versions button.sel { 
    background: #09f; 
    border-color: #49f; 
    color: #fff; 
    cursor: default; 
  }
  .err, .loading { color: #f66; font-size: 0.8rem; }

  /* ——————————————————— buttons ——————————————————— */
  button { font: inherit; cursor: pointer; border: none; border-radius: 3px; }
  button:disabled { opacity: 0.5; cursor: not-allowed; }
  .sm { font-size: 0.75rem; padding: 2px 6px; }
  .ghost { background: none; color: #bbb; }
  .ghost:hover:not(:disabled) { color: #eee; }
  .primary { background: var(--col-primary); color: #fff; }
  .primary:hover:not(:disabled) { background: #006dd9; }
  .danger { background: var(--col-danger); color: #fff; }
  .danger:hover:not(:disabled) { background: #922; }
  .warn { background: var(--col-warn); color: #222; }
  .warn:hover:not(:disabled) { background: #ad7f00; }


  /* ——————————————————— toolbar buttons ——————————————————— */
  .icon-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 4px 8px; 
    font-size: 0.8rem; 
    background: none; 
    color: #bbb;
    border: none;
    border-radius: 3px;
    cursor: pointer;
    transition: all 0.15s;
  }
  .icon-btn:hover:not(:disabled) { 
    color: #fff; 
    background: #2a2a2a; 
    border-radius: 4px;
    box-shadow: 0 1px 3px rgba(0, 0, 0, 0.3);
  }

  .toolbar-progress {
    font-variant-numeric: tabular-nums;
    color: #ddd;
  }
  
  .add-mods-btn-outline {
    padding: 4px 8px;
    font-size: 0.8rem;
    background: none;
    color: #bbb;
    border: 1px solid #444;
    border-radius: 3px;
    cursor: pointer;
    transition: all 0.15s;
  }
  .add-mods-btn-outline:hover:not(:disabled) {
    color: #ddd;
    border-color: #666;
    background: #2a2a2a;
  }
  .add-mods-btn-outline.drag-highlight {
    outline: 2px dashed #4af;
    background: #111;
    color: #4af;
  }
  
  /* ——————————————————— search box ——————————————————— */
  .search-container {
    position: relative;
    display: flex;
    align-items: center;
  }
  .search-input {
    width: 160px;
    padding: 3px 8px;
    font-size: 0.8rem;
    background: var(--bg-tertiary);
    border: 1px solid var(--border-color);
    color: var(--text-primary);
    border-radius: 3px;
    transition: all 0.15s;
  }
  .search-input:focus {
    outline: none;
    border-color: #4af;
    background: #222;
    box-shadow: 0 0 0 2px rgba(68, 170, 255, 0.2);
  }
  .search-clear {
    position: absolute;
    right: 4px;
    background: none;
    border: none;
    color: #888;
    font-size: 1rem;
    cursor: pointer;
    padding: 0;
    width: 16px;
    height: 16px;
    display: flex;
    align-items: center;
    justify-content: center;
    border-radius: 2px;
  }
  .search-clear:hover {
    background: #333;
    color: #ccc;
  }

  .toolbar-check {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 2px 6px;
    border-radius: 4px;
    color: #bbb;
    font-size: 0.78rem;
    user-select: none;
  }

  .toolbar-check input {
    margin: 0;
    accent-color: var(--col-primary);
  }

  .toolbar-check:hover {
    background: #252525;
    color: #ddd;
  }
  
  /* ——————————————————— keyboard hint ——————————————————— */
  .keyboard-hint {
    font-size: 0.9rem;
    color: #666;
    cursor: help;
    padding: 2px 4px;
    border-radius: 3px;
    transition: color 0.15s;
  }
  .keyboard-hint:hover {
    color: #aaa;
  }
  
  /* ——————————————————— drop zone ——————————————————— */
  .drop-zone-container {
    margin: 8px 0;
    display: flex;
    justify-content: center;
    align-items: center;
  }
  .drop-zone-full.drag-highlight {
    outline: 2px dashed #4af;
    background: rgba(68, 170, 255, 0.1);
  }
  
  .drop-zone-full {
    position: relative;
    padding: 24px;
    border: 2px dashed #444;
    border-radius: 8px;
    background: #1a1a1a;
    text-align: center;
    max-width: 600px;
    width: 100%;
  }
  .drop-zone-content {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
  }
  .drop-icon {
    font-size: 2rem;
  }
  .drop-or {
    color: #666;
    margin: 0;
  }
  .browse-btn {
    background: #2a2a2a;
    color: #ddd;
    border: 1px solid #444;
    padding: 8px 16px;
    border-radius: 4px;
    cursor: pointer;
  }
  .browse-btn:hover {
    background: #333;
  }
  .collapse-btn {
    position: absolute;
    top: 8px;
    right: 8px;
    background: #333;
    color: #bbb;
    border: none;
    width: 24px;
    height: 24px;
    border-radius: 3px;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .collapse-btn:hover {
    background: #444;
    color: #ddd;
  }



  /* ——————————————————— responsive ——————————————————— */
  @media (min-width: 900px) {
    /* Adaptive row height - more compact when there's space */
    .mods-table {
      --row-py: 2px;
  }
    .mods-table tbody tr {
      height: 44px;
    }
  }
  
  @media (max-width: 768px) {
    .mods-header { flex-direction: column; align-items: stretch; }
    .mods-header .left { justify-content: center; }
    .bulk { justify-content: center; }
    .loc { display: none; }
    .act { text-align: center; }  }
  
  /* Exception columns that need wrapping */
  .mods-table td:nth-child(3), /* Location column */
  .mods-table td:nth-child(4), /* Current version (now allows wrapping for confirmation UI) */
  .mods-table td:nth-child(8) { /* Actions column */
    white-space: normal; /* Allow wrapping for these columns */
  }
  
  /* Update column should stay nowrap */
  .mods-table td:nth-child(7) { /* Update */
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
