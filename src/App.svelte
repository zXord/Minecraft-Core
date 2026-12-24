<!-- @ts-ignore -->
<script>
  /// <reference path="./electron.d.ts" />
  import { onMount, onDestroy, setContext } from "svelte";
  import { serverState } from "./stores/serverState.js";
  import { errorMessage, cacheModInstanceState, restoreModInstanceState, resetModInstanceState, activateIgnoredUpdatesServerPath } from "./stores/modStore.js";
  import { route, navigate } from "./router.js";
  import { setupIpcListeners } from "./modules/serverListeners.js";

  // Dynamic route imports - components loaded on demand
  let ServerDashboard;
  let ModsPage;
  let ModpackPage;
  let SettingsPage;
  let ServerSetupWizard;
  let ClientSetupWizard;
  let PlayerList;
  let Backups;
  let ClientInterface;
  let AppSettingsModal;
  let modpackNavigationTarget = null;
  let modpackNavigationSequence = 0;

  // Cache for loaded route components to prevent re-fetching
  async function loadRoute(routeName) {
    switch(routeName) {
      case 'dashboard':
        if (!ServerDashboard) {
          const module = await import('./routes/ServerDashboard.svelte');
          ServerDashboard = module.default;
        }
        return ServerDashboard;
      case 'mods':
        if (!ModsPage) {
          const module = await import('./routes/ModsPage.svelte');
          ModsPage = module.default;
        }
        return ModsPage;
      case 'modpack':
        if (!ModpackPage) {
          const module = await import('./routes/ModpackPage.svelte');
          ModpackPage = module.default;
        }
        return ModpackPage;
      case 'settings':
        if (!SettingsPage) {
          const module = await import('./routes/SettingsPage.svelte');
          SettingsPage = module.default;
        }
        return SettingsPage;
      case 'server-setup':
        if (!ServerSetupWizard) {
          const module = await import('./components/setup/ServerSetupWizard.svelte');
          ServerSetupWizard = module.default;
        }
        return ServerSetupWizard;
      case 'client-setup':
        if (!ClientSetupWizard) {
          const module = await import('./components/client/ClientSetupWizard.svelte');
          ClientSetupWizard = module.default;
        }
        return ClientSetupWizard;
      case 'players':
        if (!PlayerList) {
          const module = await import('./components/players/PlayerList.svelte');
          PlayerList = module.default;
        }
        return PlayerList;
      case 'backups':
        if (!Backups) {
          const module = await import('./components/Backups.svelte');
          Backups = module.default;
        }
        return Backups;
      case 'client-interface':
        if (!ClientInterface) {
          const module = await import('./components/client/ClientInterface.svelte');
          ClientInterface = module.default;
        }
        return ClientInterface;
      case 'app-settings':
        if (!AppSettingsModal) {
          const module = await import('./components/common/AppSettingsModal.svelte');
          AppSettingsModal = module.default;
        }
        return AppSettingsModal;
    }
  }
  import { saveInstances } from "./modules/instanceUtils.js";
  import logger from "./utils/logger.js";

  // Components
  import StatusManager from "./components/common/StatusManager.svelte";
  import ConfirmationDialog from "./components/common/ConfirmationDialog.svelte";
  import UpdateNotification from "./components/common/UpdateNotification.svelte";
  import StartupHealthBanner from "./components/common/StartupHealthBanner.svelte";
  import { Toaster, toast } from "svelte-sonner";
  import { showExitConfirmation } from "./stores/exitStore.js";
  import ModAvailabilityNotifications from "./components/common/ModAvailabilityNotifications.svelte";
  import { deriveModpackNotificationPresentation, modpackNotificationStore } from "./stores/modpackNotificationStore.js";
  import { modpackApi } from "./utils/modpacks/modpackApi.js";
  import { getUpdateCount, autoUpdateChecksEnabled, waitForIgnoredUpdatesPersistence } from "./stores/modStore.js";
  const updateCountStore = getUpdateCount();
  import { checkForUpdates, loadServerConfig, loadMods, loadContent, setActiveModServerPath } from "./utils/mods/modAPI.js";
  let updateIntervalId = null;

  // --- Flow & Tabs ---
  let step = "loading"; // loading → chooseFolder → chooseVersion → done
  const tabs = ["dashboard", "players", "mods", "modpack", "backups", "settings"];
  let path = "";
  let isLoading = true; // Add loading state

  // Sidebar and instance management
  let isSidebarOpen = false;
  let instances = [];
  let currentInstance = null;
  let serverStatuses = {};
  let instanceType = "server"; // 'server' or 'client'
  let showInstanceSelector = false;
  let draggedInstanceId = null;
  let dragIndicator = { instanceId: null, placement: "before" };

  // Instance renaming functionality
  let editId = null;
  let editName = "";

  // App settings modal state
  let showAppSettings = false;
  let lastServerModContextPath = "";
  let serverPathRestorationPending = true;
  let serverPathRestorationReady = false;
  let pendingServerRestorationPath = "";
  let modpackStateTrackingReady = false;
  let trackedModpackServerId = "";
  let modpackStateRequestSequence = 0;
  let currentServerModpackManaged = false;
  let currentServerModpackStateKnown = false;
  let currentServerModpackStateGeneration = 0;

  // Error boundary state
  let hasError = false;
  let errorInfo = null; // Used for storing error details for potential debugging display
  $: activeServerPath =
    currentInstance?.type === "server" ? currentInstance.path || "" : "";
  $: activeServerId =
    currentInstance?.type === "server" ? currentInstance.id || "" : "";
  $: if (modpackStateTrackingReady && activeServerId !== trackedModpackServerId) {
    trackedModpackServerId = activeServerId;
    currentServerModpackManaged = false;
    currentServerModpackStateKnown = false;
    void refreshCurrentServerModpackState(activeServerId);
  }
  $: currentServerNotificationPresentation = deriveModpackNotificationPresentation({
    items: $modpackNotificationStore.items,
    serverId: activeServerId,
    managed: currentServerModpackManaged
  });

  async function refreshCurrentServerModpackState(serverId) {
    const requestSequence = ++modpackStateRequestSequence;
    if (!serverId) return;
    try {
      const state = await modpackApi.getState(serverId);
      if (requestSequence !== modpackStateRequestSequence || activeServerId !== serverId) return;
      currentServerModpackManaged = state?.modpackManaged === true;
      currentServerModpackStateKnown = typeof state?.modpackManaged === 'boolean';
      if (currentServerModpackStateKnown) currentServerModpackStateGeneration += 1;
    } catch (error) {
      if (requestSequence !== modpackStateRequestSequence || activeServerId !== serverId) return;
      currentServerModpackManaged = false;
      currentServerModpackStateKnown = false;
      logger.debug("Modpack navigation state is unavailable", {
        category: "ui",
        data: {
          component: "App",
          instanceId: serverId,
          errorType: error?.constructor?.name || "Error"
        }
      });
    }
  }

  // Session tracking
  const sessionId = Date.now().toString();

  // Create error boundary handler
  function handleError(error, componentInfo) {
    hasError = true;
    errorInfo = { error, componentInfo };

    logger.error(`Error boundary activated: ${error.message}`, {
      category: "ui",
      data: {
        component: "App",
        errorType: error.constructor.name,
        componentInfo,
        stack: error.stack,
      },
    });

    // Log global state change for error boundary activation
    logger.info("Global state change: error boundary activated", {
      category: "core",
      data: {
        component: "App",
        stateChange: "errorBoundary",
        previousValue: false,
        newValue: true,
        trigger: "component-error",
      },
    });

    return true; // Indicates error was handled
  }

  // Set error boundary handler in context for child components
  setContext("errorBoundary", handleError);

  function startRenaming(instance, event) {
    // Prevent triggering the instance selection
    event.stopPropagation();

    logger.debug("Instance renaming started", {
      category: "ui",
      data: {
        component: "App",
        action: "startRenaming",
        instanceId: instance.id,
        currentName: instance.name,
        instanceType: instance.type,
      },
    });

    editId = instance.id;
    editName = instance.name;
  }

  async function confirmRename(event) {
    // Prevent triggering the instance selection
    event.stopPropagation();

    logger.info("Instance rename confirmed", {
      category: "ui",
      data: {
        component: "App",
        action: "confirmRename",
        instanceId: editId,
        newName: editName.trim(),
        oldName: instances.find((i) => i.id === editId)?.name,
      },
    });

    try {
      const result = await window.electron.invoke("rename-instance", {
        id: editId,
        newName: editName.trim(),
      });

      if (result.success) {
        logger.info("Instance renamed successfully", {
          category: "core",
          data: {
            component: "App",
            instanceId: editId,
            newName: editName.trim(),
          },
        });

        instances = result.instances;

        // If we're renaming the current instance, update it
        if (currentInstance && currentInstance.id === editId) {
          currentInstance = instances.find((i) => i.id === editId);
          storeCurrentInstance(currentInstance);
        }

      } else {
        logger.error("Instance rename failed", {
          category: "core",
          data: {
            component: "App",
            instanceId: editId,
            error: result.error,
          },
        });
      }
    } catch (error) {
      logger.error(`Instance rename error: ${error.message}`, {
        category: "core",
        data: {
          component: "App",
          instanceId: editId,
          errorType: error.constructor.name,
        },
      });
    }

    // Reset edit state
    editId = null;
    editName = "";
  }

  function cancelRename(event) {
    // Prevent triggering the instance selection
    event.stopPropagation();

    logger.debug("Instance rename cancelled", {
      category: "ui",
      data: {
        component: "App",
        action: "cancelRename",
        instanceId: editId,
      },
    });

    // Just reset the edit state
    editId = null;
    editName = "";
  }

  // Save instances to persistent storage

  let startupAutoStartTriggered = false;

  function hydrateServerState(settings) {
    if (!settings) return;
    serverState.update((state) => ({
      ...state,
      port: settings.port || state.port,
      maxRam: settings.maxRam || state.maxRam,
    }));
  }

  async function loadServerSettingsForInstance(instance) {
    if (!instance || instance.type !== "server" || !instance.path) return;
    const settingsResult = await window.electron.invoke("get-settings", {
      instanceId: instance.id,
      serverPath: instance.path,
    });
    if (currentInstance?.id !== instance.id || currentInstance?.path !== instance.path || instanceType !== "server") return;
    if (settingsResult?.success && settingsResult.settings) {
      hydrateServerState(settingsResult.settings);
    }
  }

  async function restoreServerPath(newPath) {
    if (!newPath || !serverPathRestorationPending || step === "registering") return;
    if (!serverPathRestorationReady) {
      pendingServerRestorationPath = newPath;
      return;
    }
    const matchingInstance = instances.find(
      (instance) => instance.type === "server" && instance.path === newPath,
    );
    if (!matchingInstance) return;

    // Startup restoration needs the same stores and scoped settings as a
    // sidebar selection. A later startup echo must not replace a user choice.
    step = "done";
    try {
      await switchInstance(matchingInstance);
    } catch (error) {
      logger.warn("Restored server settings could not be loaded", {
        category: "core",
        data: { component: "App", errorType: error?.constructor?.name || "Error" },
      });
    }
  }

  function activateServerModContext(serverPath = "") {
    if (lastServerModContextPath) {
      cacheModInstanceState(lastServerModContextPath);
    }

    setActiveModServerPath(serverPath);
    void activateIgnoredUpdatesServerPath(serverPath);
    const restored = serverPath ? restoreModInstanceState(serverPath) : false;

    if (!restored) {
      resetModInstanceState();
    }

    lastServerModContextPath = serverPath;
    return restored;
  }

  async function primeServerModState(serverPath) {
    const isCurrent = () => lastServerModContextPath === serverPath;
    if (!serverPath || !isCurrent()) return;

    try {
      await loadServerConfig(serverPath);
      // Do not start a newer shared content request for an obsolete selection;
      // it would cancel a pending load for the server restored meanwhile.
      if (!isCurrent()) return;
      await loadMods(serverPath);
      if (!isCurrent()) return;
      try { await loadContent(serverPath, "shaders"); } catch {}
      if (!isCurrent()) return;
      try { await loadContent(serverPath, "resourcepacks"); } catch {}
      if (!isCurrent()) return;
      if (autoUpdateChecksEnabled.getForPath(serverPath)) {
        await checkForUpdates(serverPath);
      }
    } catch {
      /* silent prime errors */
    }
  }

  async function refreshServerStatuses() {
    try {
      const statuses = await window.electron.invoke("get-all-server-statuses");
      if (!Array.isArray(statuses)) return;

      const defaultStatuses = instances
        .filter((instance) => instance && instance.type === "server")
        .reduce((acc, instance) => {
          acc[instance.id] = {
            instanceId: instance.id,
            isRunning: false,
            status: "stopped",
            targetPath: instance.path || null,
          };
          return acc;
        }, {});

      serverStatuses = statuses.reduce((acc, status) => {
        if (status?.instanceId) {
          acc[status.instanceId] = status;
        }
        return acc;
      }, defaultStatuses);
    } catch (error) {
      logger.debug("Failed to refresh server statuses", {
        category: "core",
        data: {
          component: "App",
          errorMessage: error.message,
        },
      });
    }
  }

  function getInstanceStatus(instance, statuses) {
    if (!instance || instance.type !== "server") return null;
    return (
      statuses[instance.id] || {
        instanceId: instance.id,
        isRunning: false,
        status: "stopped",
        targetPath: instance.path || null,
      }
    );
  }

  function reorderInstanceById(sourceId, targetId, placement = "before") {
    if (!sourceId || !targetId || sourceId === targetId) return;

    const reordered = [...instances];
    const sourceIndex = reordered.findIndex((item) => item.id === sourceId);
    const targetIndex = reordered.findIndex((item) => item.id === targetId);

    if (sourceIndex < 0 || targetIndex < 0) return;

    const [moved] = reordered.splice(sourceIndex, 1);
    const adjustedTargetIndex = reordered.findIndex((item) => item.id === targetId);
    const insertionIndex =
      placement === "after" ? adjustedTargetIndex + 1 : adjustedTargetIndex;

    reordered.splice(insertionIndex, 0, moved);
    instances = reordered;
    saveInstancesIfNeeded();
  }

  function clearDragState() {
    draggedInstanceId = null;
    dragIndicator = { instanceId: null, placement: "before" };
  }

  function handleInstanceDragStart(instance, event) {
    event.stopPropagation();
    draggedInstanceId = instance.id;
    dragIndicator = { instanceId: instance.id, placement: "before" };

    if (event.dataTransfer) {
      event.dataTransfer.effectAllowed = "move";
      event.dataTransfer.setData("text/plain", instance.id);
    }
  }

  function handleInstanceDragOver(instance, event) {
    if (!draggedInstanceId || draggedInstanceId === instance.id) return;

    event.preventDefault();
    event.stopPropagation();

    const bounds = event.currentTarget?.getBoundingClientRect?.();
    const placement =
      bounds && event.clientY > bounds.top + bounds.height / 2 ? "after" : "before";

    if (
      dragIndicator.instanceId !== instance.id ||
      dragIndicator.placement !== placement
    ) {
      dragIndicator = { instanceId: instance.id, placement };
    }

    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = "move";
    }
  }

  function handleInstanceDragLeave(instance, event) {
    if (dragIndicator.instanceId !== instance.id) return;

    const nextTarget = event.relatedTarget;
    if (nextTarget && event.currentTarget?.contains?.(nextTarget)) {
      return;
    }

    dragIndicator = { instanceId: null, placement: "before" };
  }

  function handleInstanceDrop(instance, event) {
    if (!draggedInstanceId) return;

    event.preventDefault();
    event.stopPropagation();

    const bounds = event.currentTarget?.getBoundingClientRect?.();
    const placement =
      bounds && event.clientY > bounds.top + bounds.height / 2 ? "after" : "before";

    reorderInstanceById(draggedInstanceId, instance.id, placement);
    clearDragState();
  }

  function handleInstanceDragEnd() {
    clearDragState();
  }

  async function autoStartInstancesIfNeeded(instancesList) {
    if (startupAutoStartTriggered) return;
    if (!Array.isArray(instancesList) || instancesList.length === 0) return;
    for (const serverInstance of instancesList.filter((inst) => inst && inst.type === "server" && inst.path)) {
      try {
        await waitForIgnoredUpdatesPersistence(serverInstance.path);
        const settingsResult = await window.electron.invoke("get-settings", {
          instanceId: serverInstance.id,
          serverPath: serverInstance.path,
        });
        if (!settingsResult?.success || !settingsResult.settings) {
          continue;
        }

        const parsedManagementPort = Number.parseInt(String(settingsResult.settings.managementPort || ""), 10);
        const parsedMinecraftPort = Number.parseInt(String(settingsResult.settings.port || ""), 10);
        const parsedMaxRam = Number.parseInt(String(settingsResult.settings.maxRam || ""), 10);
        const managementPort = Number.isFinite(parsedManagementPort) ? parsedManagementPort : 8080;
        const minecraftPort = Number.isFinite(parsedMinecraftPort) ? parsedMinecraftPort : 25565;
        const maxRam = Number.isFinite(parsedMaxRam) ? parsedMaxRam : 4;

        if (settingsResult.settings.autoStartManagement) {
          await window.electron.invoke("start-management-server", {
            instanceId: serverInstance.id,
            serverPath: serverInstance.path,
            port: managementPort,
          });
        }

        if (settingsResult.settings.autoStartMinecraft) {
          await window.electron.invoke("start-server", {
            instanceId: serverInstance.id,
            targetPath: serverInstance.path,
            port: minecraftPort,
            maxRam,
            managementPort,
          });
        }
      } catch (error) {
        logger.debug("Auto-start instance failed", {
          category: "core",
          data: {
            component: "App",
            instanceId: serverInstance.id,
            errorMessage: error.message,
          },
        });
      }
    }
    startupAutoStartTriggered = true;
    await refreshServerStatuses();
  }

  onMount(() => {
    modpackNotificationStore.connect();
    modpackNotificationStore.listNotifications().catch(() => {});
    const unsubscribeModpackState = modpackApi.onStateChanged(state => {
      const stateServerId = state?.instanceId || state?.serverId || "";
      if (!stateServerId || stateServerId !== activeServerId) return;
      // Only a fresh main-owned state read can unlock loose mod edits after detach.
      currentServerModpackStateKnown = false;
      currentServerModpackStateGeneration += 1;
      void refreshCurrentServerModpackState(stateServerId);
    });
    modpackStateTrackingReady = true;

    // Enhanced component lifecycle logging
    logger.debug("App component mounted", {
      category: "ui",
      data: {
        component: "App",
        initialStep: step,
        initialInstanceType: instanceType,
        instanceCount: instances.length,
        windowSize: {
          width: window.innerWidth,
          height: window.innerHeight,
        },
        devicePixelRatio: window.devicePixelRatio,
      },
    });

    // Initialize logger instance detection
    logger.refreshInstanceDetection();
    window.appStartupCompleted = true;
    window.appStartupQuiescent = false;
    requestAnimationFrame(() => requestAnimationFrame(() => {
      // The updater's deferred startup request runs at 2s. Holding the smoke
      // readiness barrier beyond it proves that deferred mount work is quiet.
      setTimeout(() => { window.appStartupQuiescent = true; }, 2500);
    }));

    // Enhanced user session logging
    logger.info("User session started", {
      category: "core",
      data: {
        component: "App",
        sessionId,
        userAgent: navigator.userAgent,
        timestamp: new Date().toISOString(),
        language: navigator.language,
        platform: (() => {
          try {
            // Check if userAgentData exists (experimental API)
            const nav = navigator;
            if ("userAgentData" in nav && nav.userAgentData) {
              const userAgentData = nav.userAgentData;
              if (
                userAgentData &&
                typeof userAgentData === "object" &&
                "platform" in userAgentData
              ) {
                return String(userAgentData.platform);
              }
            }
            return navigator.platform;
          } catch {
            return navigator.platform;
          }
        })(),
        screenSize: {
          width: window.screen.width,
          height: window.screen.height,
        },
      },
    });

    // Make session ID available to other components
    setContext("sessionId", sessionId);

    // Background periodic mod/shader/resource pack update check (every 30 min)
    const runUpdateCheck = async () => {
      try {
        if (!autoUpdateChecksEnabled.getForPath(path)) {
          return;
        }
        const activeServerPath = currentInstance?.type === "server" ? currentInstance.path : "";
        if (activeServerPath && activeServerPath === path) {
          // Use force refresh to bypass cache and detect new releases
          // The checkForUpdates function will queue this if another check is running
          setActiveModServerPath(activeServerPath);
          await checkForUpdates(activeServerPath, true);
        }
      } catch (err) {
        // Log but don't crash on update check errors
        logger.debug('Background update check failed', {
          category: 'mods',
          data: {
            component: 'App',
            function: 'runUpdateCheck',
            error: err.message
          }
        });
      }
    };
    updateIntervalId = setInterval(runUpdateCheck, 30 * 60 * 1000);

    // Set up navigation tracking
    const unsubscribeRoute = route.subscribe((currentRoute) => {
      if (currentRoute) {
        logger.info("Navigation occurred", {
          category: "ui",
          data: {
            component: "App",
            route: currentRoute,
            sessionId,
            timestamp: new Date().toISOString(),
          },
        });
      }
    });

    setupIpcListeners();

    // Start periodic update checks
    setTimeout(() => {
      logger.debug("Starting periodic update checks", {
        category: "core",
        data: { component: "App", delay: 2000 },
      });
      window.electron.invoke("start-periodic-checks");
    }, 2000); // Start checking 2 seconds after app loads

    // 1) First, set up the restoration listeners BEFORE anything else
    window.electron.on("update-server-path", restoreServerPath);

    // switchInstance reads settings for the accepted instance. The legacy
    // restore-server-settings broadcast has no instance identity and can arrive
    // after a user selection, so it must not hydrate the selected server.

    // Show exit confirmation when main process requests it
    window.electron.on("app-close-request", () => {
      logger.info("App close request received", {
        category: "core",
        data: {
          component: "App",
          currentStep: step,
          hasCurrentInstance: !!currentInstance,
        },
      });

      logger.info("Global state change: showExitConfirmation set to true", {
        category: "core",
        data: {
          component: "App",
          stateChange: "showExitConfirmation",
          previousValue: false,
          newValue: true,
          trigger: "app-close-request",
        },
      });

      showExitConfirmation.set(true);
    });

    // Show app settings modal when requested from client
    window.electron.on("open-app-settings-modal", () => {
      logger.info("App settings modal open request received", {
        category: "ui",
        data: { component: "App" },
      });
      showAppSettings = true;
    });

    // 2) Check for initial instances loaded by main.js
    const checkExistingSetup = async () => {
      logger.debug("Checking existing setup", {
        category: "core",
        data: { component: "App", function: "checkExistingSetup" },
      });

      try {
        // Finish loading immediately to prevent "Loading" screen
        isLoading = false;

        // Try to get pre-loaded instances from main.js first
        let initialInstances = [];
        if (window.getInitialInstances) {
          const store = window.getInitialInstances();
          if (store.loaded && Array.isArray(store.instances)) {
            initialInstances = store.instances;
          }
        }

        // If no pre-loaded instances, fetch them (fallback)
        if (initialInstances.length === 0) {
          const instancesResult = await window.electron.invoke("get-instances");
          if (Array.isArray(instancesResult)) {
            initialInstances = instancesResult;
          }
        }

        if (initialInstances.length > 0) {
          logger.info("Valid instances found during setup check", {
            category: "core",
            data: {
              component: "App",
              instanceCount: initialInstances.length,
              instanceTypes: initialInstances.map((i) => i.type),
            },
          });

          // Valid instances found
          instances = initialInstances;

          // Native preload reads the persisted path asynchronously. Do not set a
          // provisional sidebar-first path: its persistence/acknowledgement can
          // replace the saved server before main's delayed restoration arrives.
          let savedServerPath = "";
          try {
            const saved = await window.serverPath?.get?.();
            savedServerPath = typeof saved === "string" ? saved : saved?.path || "";
          } catch {}

          // A user selection or setup made while the read was pending wins.
          if (serverPathRestorationPending) {
            currentInstance = instances.find(instance => instance.type === "server" && instance.path === pendingServerRestorationPath)
              || instances.find(instance => instance.type === "server" && instance.path === savedServerPath)
              || instances[0] || null;
            storeCurrentInstance(currentInstance);
            const startupInstance = currentInstance;

            // Set path and type based on the accepted startup instance.
            if (currentInstance.type === "server") {
              path = currentInstance.path;
              instanceType = "server";
            } else {
              path = "";
              instanceType = "client";
            }

            // Get settings for server instances
            if (currentInstance.type === "server") {
              await loadServerSettingsForInstance(currentInstance);
            }
            // Settings may finish after a user opened setup or selected another
            // instance. Only the accepted startup selection may open and prime.
            if (serverPathRestorationPending && currentInstance === startupInstance) {
              step = "done";
              if (path) {
                const restoredServerModState = activateServerModContext(path);
                if (!restoredServerModState) {
                  void primeServerModState(path);
                }
              }
            }
          }
          // Ensure management server auto-starts even if user lands on client first
          await autoStartInstancesIfNeeded(instances);
          refreshServerStatuses();
        } else {
          logger.info("No valid instances found during setup check", {
            category: "core",
            data: { component: "App", showingEmptyState: true },
          });
          // No valid instances found - but don't show instance selector automatically
          // User can manually open it via the sidebar button
          step = "done"; // Show the main UI with empty state
        }

        // Don't open sidebar automatically - let user open it manually if needed
        // isSidebarOpen = instances.length > 0;
      } catch (error) {
        logger.error(`Setup check failed: ${error.message}`, {
          category: "core",
          data: {
            component: "App",
            function: "checkExistingSetup",
            errorType: error.constructor.name,
          },
        });
        // If any error occurs, don't show the instance selector automatically
        step = "done";
        isLoading = false;
      } finally {
        serverPathRestorationReady = true;
        const restoredPath = pendingServerRestorationPath;
        pendingServerRestorationPath = "";
        await restoreServerPath(restoredPath);
      }
    };

    const handleServerStatusUpdate = (status) => {
      if (!status?.instanceId) return;
      serverStatuses = {
        ...serverStatuses,
        [status.instanceId]: status,
      };
    };

    checkExistingSetup();
    window.electron.on("server-status", handleServerStatusUpdate);

    // Update content area width based on current window size
    updateContentAreaWidth();

    // Listen for window resize events
    window.addEventListener("resize", updateContentAreaWidth);

    // Cleanup on component destroy
    return () => {
      modpackStateTrackingReady = false;
      modpackStateRequestSequence += 1;
      unsubscribeModpackState();
      modpackNotificationStore.destroy();
      logger.debug("App component cleanup", {
        category: "ui",
        data: {
          component: "App",
          finalStep: step,
          finalInstanceCount: instances.length,
          sessionDuration: Date.now() - parseInt(sessionId),
        },
      });

      // Clean up event listeners and subscriptions
      window.removeEventListener("resize", updateContentAreaWidth);
      if (unsubscribeRoute) unsubscribeRoute();
      window.electron.removeListener("server-status", handleServerStatusUpdate);

      logger.debug("Event listeners and subscriptions removed", {
        category: "ui",
        data: {
          component: "App",
          cleanupItems: ["resize", "route"],
        },
      });
    };
  });

  onDestroy(() => {
    if (updateIntervalId) {
      clearInterval(updateIntervalId);
      updateIntervalId = null;
    }
    // Enhanced component lifecycle logging for unmount
    logger.debug("App component unmounted", {
      category: "ui",
      data: {
        component: "App",
        finalInstanceCount: instances.length,
        currentInstanceType: instanceType,
        finalStep: step,
        sessionDuration: Date.now() - parseInt(sessionId),
      },
    });

    // Log user session end
    logger.info("User session ended", {
      category: "core",
      data: {
        component: "App",
        sessionId,
        sessionDuration: Date.now() - parseInt(sessionId),
        timestamp: new Date().toISOString(),
      },
    });
  });

  // Helper functions to handle reactive behavior manually
  function saveInstancesIfNeeded() {
    if (step === "done" && instances) {
      logger.debug("Auto-saving instances", {
        category: "storage",
        data: {
          component: "App",
          function: "saveInstancesIfNeeded",
          instanceCount: instances.length,
          trigger: "reactive-update",
        },
      });
      saveInstances(instances);
    }
  }

  function updateServerPath() {
    if (path && instanceType === "server" && window.serverPath) {
      logger.debug("Updating server path in global context", {
        category: "core",
        data: {
          component: "App",
          function: "updateServerPath",
          path,
          instanceType,
        },
      });
      window.serverPath.set(path);
    }
  }

  // Handle setup completion
  async function handleSetupComplete(event) {
    serverPathRestorationPending = false;
    const requestedInstanceId = event.detail.instanceId || "";
    let newPath = requestedInstanceId ? "" : event.detail.path;
    let createdInstance = null;
    logger.info("Setup completed", {
      category: "core",
      data: {
        component: "App",
        action: "handleSetupComplete",
        newPath,
        instanceType,
        existingInstanceCount: instances.length,
      },
    });

    // A completed modpack job publishes the reserved instance in the main
    // process. Resolve that registered record instead of accepting renderer
    // filesystem authority or creating a speculative instance.
    if (requestedInstanceId) {
      let persisted;
      try {
        persisted = await window.electron.invoke("get-instances");
      } catch (error) {
        logger.error("Failed to load the published modpack instance", {
          category: "storage",
          data: { component: "App", instanceId: requestedInstanceId, error: error?.message || String(error) },
        });
        return;
      }
      const reserved = Array.isArray(persisted)
        ? persisted.find((instance) => instance?.id === requestedInstanceId && instance?.type === "server" && instance?.path)
        : null;
      if (!reserved) {
        logger.error("Completed modpack job did not publish its reserved instance", {
          category: "storage",
          data: { component: "App", instanceId: requestedInstanceId, modpackJobId: event.detail.modpackJobId || null },
        });
        return;
      }
      newPath = reserved.path;
      instances = [
        ...instances.filter((instance) => instance.id !== reserved.id && instance.path !== reserved.path),
        reserved,
      ];
      currentInstance = reserved;
      createdInstance = reserved;
      storeCurrentInstance(reserved);
    }

    // Update path only after the main-process registration has been resolved.
    path = newPath;
    updateServerPath();

    // A published modpack instance is already registered by the main process,
    // so only the legacy manual setup writes the settings and the registry.
    if (!requestedInstanceId) {
      // Legacy manual setup (an Empty/Custom server or an existing server
      // folder) still owns its selected path and settings flow. The main
      // process answers a server's reads only once the server is registered,
      // and the views and the modpack state read query the selected server as
      // soon as it opens, so the new server is opened only after its
      // registration. The settings write and the registration both change the
      // new server folder, so the registration waits until the settings are
      // written.
      let pendingInstance = null;
      if (instances.length === 0) {
        // If no instances exist, this is the initial setup
        pendingInstance = {
          id: "default-server",
          name: "Default Server",
          type: "server",
          path: newPath,
        };
      } else if (instanceType === "server") {
        // Create a new server instance
        const nextServerCount = instances.filter((i) => i.type === "server").length + 1;
        pendingInstance = {
          id: `server-${Date.now()}`,
          name: `Server ${nextServerCount}`,
          type: "server",
          path: newPath,
        };
      }

      // The finished setup view gives way to a progress view, so it cannot
      // start another setup while this server is registered.
      step = "registering";
      try {
        const settingsResult = await window.electron.invoke("update-settings", {
          instanceId: pendingInstance?.id,
          serverPath: newPath,
        });
        if (!settingsResult || !settingsResult.success) {
          logger.warn("Failed to save settings for the new server", {
            category: "settings",
            data: {
              component: "App",
              instanceId: pendingInstance?.id,
              error: settingsResult?.error,
            },
          });
        }
      } catch (error) {
        logger.warn(`Failed to save settings for the new server: ${setupFailureText(error) || "unknown error"}`, {
          category: "settings",
          data: {
            component: "App",
            instanceId: pendingInstance?.id,
            errorType: error?.constructor?.name || typeof error,
          },
        });
      }

      try {
        // Persist the updated instances list - this part is crucial
        await saveInstancesAfterSetup({
          list: pendingInstance ? [...instances, pendingInstance] : instances,
        });

        // A failed save was reported with Try again; the server is still opened
        // for this session, as before.
        if (pendingInstance) {
          instances = [...instances.filter((instance) => instance.id !== pendingInstance.id), pendingInstance];
          currentInstance = pendingInstance;
          createdInstance = pendingInstance;
          storeCurrentInstance(pendingInstance);
        }
      } catch (error) {
        // Never leave the "Adding the server..." view up.
        step = "done";
        throw error;
      }
    }

    try {
      if (createdInstance?.type === "server" && createdInstance.path) {
        instanceType = "server";
        path = createdInstance.path;
        try {
          await loadServerSettingsForInstance(createdInstance);
        } catch (error) {
          logger.warn("Failed to hydrate new server instance settings", {
            category: "settings",
            data: {
              component: "App",
              instanceId: createdInstance.id,
              error: error?.message || String(error),
            },
          });
        }
        const restoredServerModState = activateServerModContext(createdInstance.path);
        if (!restoredServerModState) {
          void primeServerModState(createdInstance.path);
        }
        refreshServerStatuses();
      }
    } finally {
      // Return to main view, also when hydrating the new server failed.
      step = "done";
    }
  }

  // IPC failures are Errors in practice, but the setup has to finish whatever
  // was thrown, so the reason is read without assuming its shape.
  function setupFailureText(error) {
    if (typeof error === "string") return error.trim();
    return typeof error?.message === "string" ? error.message.trim() : "";
  }

  // Without this save a new Custom server is gone after the next restart, so
  // a failed save is shown to the user with a way to try again.
  async function saveInstancesAfterSetup({ retry = false, list = instances } = {}) {
    const unknownFailure = "The instance list could not be saved.";
    let failure = "";
    try {
      const result = await window.electron.invoke("save-instances", list);
      if (!result || !result.success) {
        failure = setupFailureText(result?.error) || unknownFailure;
      }
    } catch (error) {
      failure = setupFailureText(error) || unknownFailure;
    }

    if (!failure) {
      logger.info("Instances saved successfully after setup", {
        category: "storage",
        data: {
          component: "App",
          instanceCount: list.length,
          retry,
        },
      });
      if (retry) {
        toast.success("Server saved", {
          description: "The new server is now in your instance list.",
          duration: 5000,
        });
        // The new server was opened unregistered, so its modpack state could
        // not be read. A known state also has the Dashboard check it again.
        const serverId = currentInstance?.type === "server" ? currentInstance.id : "";
        if (serverId) void refreshCurrentServerModpackState(serverId);
      }
      return;
    }

    logger.error("Failed to save instances after setup", {
      category: "storage",
      data: {
        component: "App",
        instanceCount: list.length,
        error: failure,
        retry,
      },
    });
    toast.error("The new server was not saved", {
      description: `Minecraft Core could not add it to your instance list, so it will be missing after a restart. ${failure}`,
      duration: 15000,
      action: {
        label: "Try again",
        onClick: () => void saveInstancesAfterSetup({ retry: true }),
      },
    });
  }

  // Toggle sidebar visibility
  function toggleSidebar() {
    // Enhanced UI interaction logging
    logger.debug("Sidebar toggled", {
      category: "ui",
      data: {
        component: "App",
        action: "toggleSidebar",
        newState: !isSidebarOpen,
        instanceCount: instances.length,
        currentStep: step,
        timestamp: new Date().toISOString(),
      },
    });

    isSidebarOpen = !isSidebarOpen;

    // Log global state change
    logger.info("Global state change: sidebar visibility", {
      category: "ui",
      data: {
        component: "App",
        stateChange: "isSidebarOpen",
        previousValue: !isSidebarOpen,
        newValue: isSidebarOpen,
        trigger: "user-interaction",
      },
    });
  }

  // Show instance selection screen
  function showAddInstanceScreen() {
    if (step === "registering") return;
    serverPathRestorationPending = false;
    logger.info("Add instance screen requested", {
      category: "ui",
      data: {
        component: "App",
        action: "showAddInstanceScreen",
        currentInstanceCount: instances.length,
      },
    });

    showInstanceSelector = true;
  }

  // Select instance type and proceed to setup
  function selectInstanceType(type) {
    logger.info("Instance type selected", {
      category: "ui",
      data: {
        component: "App",
        action: "selectInstanceType",
        selectedType: type,
        currentInstances: instances.map((i) => i.type),
      },
    });

    instanceType = type;

    if (type === "server") {
      // Set step to chooseFolder to show setup wizard
      setTimeout(() => {
        step = "chooseFolder";
      }, 100);
    } else {
      // For client instances, don't create the instance until setup is complete
      // This prevents incomplete instances from being created
      currentInstance = null;
      storeCurrentInstance(null);

      // Set step to chooseFolder to show the client setup wizard
      setTimeout(() => {
        step = "chooseFolder";
      }, 100);
    }
    showInstanceSelector = false;
  }

  // Handle client setup completion
  function handleClientSetupComplete(event) {
    const {
      path: clientPath,
      serverIp,
      serverPort,
      serverProtocol,
      inviteSecret,
      managementCertFingerprint,
      clientId,
      clientName,
      sessionToken,
      lastConnected,
    } = event.detail;

    logger.info("Client setup completed", {
      category: "core",
      data: {
        component: "App",
        action: "handleClientSetupComplete",
        hasPath: !!clientPath,
        hasServerIp: !!serverIp,
        serverPort,
        serverProtocol,
        hasClientId: !!clientId,
      },
    });

    const existingInstance =
      instances.find((instance) => instance.type === "client" && instance.path === clientPath) || null;

    const newInstance = {
      ...(existingInstance || {}),
      id: clientId || existingInstance?.id || `client-${Date.now()}`,
      name: clientName || existingInstance?.name || "Minecraft Client",
      type: "client",
      path: clientPath,
      serverIp,
      serverPort,
      serverProtocol: serverProtocol || existingInstance?.serverProtocol || "https",
      inviteSecret: inviteSecret || existingInstance?.inviteSecret || "",
      managementCertFingerprint:
        managementCertFingerprint || existingInstance?.managementCertFingerprint || "",
      clientId: clientId || existingInstance?.clientId || "",
      clientName: clientName || existingInstance?.clientName || "",
      sessionToken: sessionToken || existingInstance?.sessionToken || "",
      lastConnected: lastConnected || existingInstance?.lastConnected || "",
    };

    instances = existingInstance
      ? instances.map((instance) => (instance.path === clientPath ? newInstance : instance))
      : [...instances, newInstance];
    instanceType = "client";
    path = "";
    currentInstance = newInstance;
    storeCurrentInstance(newInstance);
    activateServerModContext("");
    refreshServerStatuses();

    // Save instances to persistent storage
    window.electron
      .invoke("save-instances", instances)
      .then((result) => {
        if (!result || !result.success) {
          logger.error("Failed to save client instance", {
            category: "storage",
            data: {
              component: "App",
              instanceId: newInstance.id,
              error: result?.error,
            },
          });
        } else {
          logger.info("Client instance saved successfully", {
            category: "storage",
            data: {
              component: "App",
              instanceId: newInstance.id,
              instanceName: newInstance.name,
            },
          });
        }
        step = "done";
      })
      .catch((error) => {
        logger.error(`Failed to save client instance: ${error.message}`, {
          category: "storage",
          data: {
            component: "App",
            instanceId: newInstance.id,
            errorType: error.constructor.name,
          },
        });
        step = "done";
      });
  }

  // Store current instance in localStorage for logger
  function storeCurrentInstance(instance) {
    try {
      if (instance && typeof window !== "undefined") {
        localStorage.setItem(
          "currentInstance",
          JSON.stringify({
            id: instance.id,
            name: instance.name,
            type: instance.type,
            path: instance.path,
          }),
        );

        // Update logger instance
        logger.setInstance(instance.name || `${instance.type}-${instance.id}`);

        // Notify backend about instance change
        try {
          window.electron.invoke("set-current-instance", {
            name: instance.name,
            path: instance.path,
            type: instance.type,
            id: instance.id,
          });
        } catch (error) {
          // Failed to notify backend about instance change
        }
      } else {
        localStorage.removeItem("currentInstance");
        logger.setInstance("system");

        // Notify backend about instance change
        try {
          window.electron.invoke("set-current-instance", null);
        } catch (error) {
          // Failed to notify backend about instance change
        }
      }
    } catch (error) {
      logger.warn("Failed to store current instance in localStorage", {
        category: "storage",
        data: {
          component: "App",
          error: error.message,
          instanceId: instance?.id,
        },
      });
    }
  }

  function handleClientInstanceUpdated(event) {
    const detail = event?.detail || {};
    const targetId = detail.id;
    const targetPath = detail.path;
    if (!targetId && !targetPath) return;

    instances = instances.map((inst) => {
      if (!inst || inst.type !== "client") return inst;
      if (targetId && inst.id !== targetId && inst.path !== targetPath) return inst;
      if (!targetId && targetPath && inst.path !== targetPath) return inst;

      return {
        ...inst,
        ...(typeof detail.serverIp === "string" ? { serverIp: detail.serverIp } : {}),
        ...(detail.serverPort !== undefined ? { serverPort: detail.serverPort } : {}),
        ...(typeof detail.serverProtocol === "string" ? { serverProtocol: detail.serverProtocol } : {}),
        ...(typeof detail.inviteSecret === "string" ? { inviteSecret: detail.inviteSecret } : {}),
        ...(typeof detail.managementCertFingerprint === "string"
          ? { managementCertFingerprint: detail.managementCertFingerprint }
          : {})
      };
    });

    const updated = instances.find(
      (inst) =>
        inst &&
        inst.type === "client" &&
        ((targetId && inst.id === targetId) || (targetPath && inst.path === targetPath)),
    );
    if (updated) {
      currentInstance = updated;
      storeCurrentInstance(updated);
    }
  }

  // Switch between instances
  async function switchInstance(instance) {
    // The new server opens as soon as it is registered; switching meanwhile
    // would be overridden and leave the saved server path pointing elsewhere.
    if (step === "registering") return;
    serverPathRestorationPending = false;
    logger.info("Switching to instance", {
      category: "ui",
      data: {
        component: "App",
        action: "switchInstance",
        newInstanceId: instance.id,
        newInstanceType: instance.type,
        previousInstanceId: currentInstance?.id,
        previousInstanceType: currentInstance?.type,
      },
    });

    // Clean up any incomplete client instances before switching
    const originalCount = instances.length;
    instances = instances.filter((inst) => {
      if (inst.type === "client" && (!inst.path || !inst.serverIp)) {
        // This is an incomplete client instance, remove it
        return false;
      }
      return true;
    });

    if (instances.length !== originalCount) {
      logger.debug("Cleaned up incomplete client instances", {
        category: "core",
        data: {
          component: "App",
          removedCount: originalCount - instances.length,
        },
      });
    }

    currentInstance = instance;
    storeCurrentInstance(instance);

    if (instance.type === "server") {
      const nextServerPath = instance.path || "";
      path = nextServerPath;
      instanceType = "server";
      const restoredServerModState = activateServerModContext(nextServerPath);
      updateServerPath();
      await loadServerSettingsForInstance(instance);
      if (currentInstance !== instance || path !== nextServerPath) return;
      refreshServerStatuses();
      if (!restoredServerModState) {
        void primeServerModState(nextServerPath);
      }
    } else {
      instanceType = "client";
      path = "";
      activateServerModContext("");
    }
  }

  async function handleModpackNotificationNavigation(event) {
    const serverId = event?.detail?.serverId;
    const target = instances.find((instance) => instance?.type === "server" && instance.id === serverId);
    if (target && target.id !== currentInstance?.id) {
      await switchInstance(target);
    }
    modpackNavigationSequence += 1;
    modpackNavigationTarget = {
      token: modpackNavigationSequence,
      serverId,
      notificationId: event?.detail?.notificationId || null,
      notificationType: event?.detail?.notificationType || null,
      result: event?.detail?.result || null
    };
    navigate("/modpack");
  }

  // Update CSS variable for content area width based on window size
  function updateContentAreaWidth() {
    if (typeof window !== "undefined") {
      const windowWidth = window.innerWidth;
      let contentWidth;

      if (windowWidth <= 1000) {
        contentWidth = Math.max(800, windowWidth - 200); // Small: minimum 800px with 200px buffer
      } else if (windowWidth <= 1200) {
        contentWidth = Math.max(900, windowWidth - 200); // Medium: minimum 900px
      } else {
        contentWidth = Math.max(1000, windowWidth - 200); // Large: minimum 1000px
      }

      // Update the CSS variable
      document.documentElement.style.setProperty(
        "--content-area-width",
        `${contentWidth}px`,
      );

      // Also ensure no horizontal scrolling on body/html
      document.documentElement.style.overflowX = "hidden";
      document.body.style.overflowX = "hidden";

      // Log layout adjustment for performance tracking
      logger.debug("Layout adjusted for window size", {
        category: "performance",
        data: {
          component: "App",
          function: "updateContentAreaWidth",
          windowWidth,
          contentWidth,
          timestamp: new Date().toISOString(),
        },
      });
    }
  }
</script>

<main class="app-container">
  {#if hasError}
    <!-- Error boundary UI -->
    <div class="error-boundary">
      <h2>Something went wrong</h2>
      <p>
        The application encountered an error. Please try refreshing the page.
      </p>
      {#if errorInfo && errorInfo.error}
        <details
          style="margin: 10px 0; font-family: monospace; font-size: 12px;"
        >
          <summary>Error Details (for debugging)</summary>
          <pre>{errorInfo.error.message}</pre>
        </details>
      {/if}
      <button
        on:click={() => {
          hasError = false;
          errorInfo = null;
          logger.info("Error boundary reset by user", {
            category: "ui",
            data: {
              component: "App",
              action: "resetErrorBoundary",
              sessionId,
            },
          });
        }}
      >
        Try Again
      </button>
    </div>
  {:else}
    <!-- Sidebar toggle button -->
    <button class="sidebar-toggle" on:click={toggleSidebar}> ☰ </button>
    {#if isSidebarOpen}
      <div
        class="sidebar-overlay"
        role="button"
        tabindex="0"
        on:click={() => (isSidebarOpen = false)}
        on:keydown={(e) => e.key === "Escape" && (isSidebarOpen = false)}
      ></div>
    {/if}

    <!-- Sidebar -->
    <div class="sidebar" class:open={isSidebarOpen}>
      <h2>Instances</h2>
      <div class="instances-list">
        {#each instances as instance (instance.id)}
          <div
            class="instance-item"
            class:active={currentInstance && currentInstance.id === instance.id}
            class:dragging={draggedInstanceId === instance.id}
            class:drag-over-before={
              dragIndicator.instanceId === instance.id &&
              dragIndicator.placement === "before" &&
              draggedInstanceId !== instance.id
            }
            class:drag-over-after={
              dragIndicator.instanceId === instance.id &&
              dragIndicator.placement === "after" &&
              draggedInstanceId !== instance.id
            }
            role="button"
            tabindex="0"
            on:click={() => switchInstance(instance)}
            on:keydown={(e) =>
              (e.key === "Enter" || e.key === " ") && switchInstance(instance)}
            on:dragover={(e) => handleInstanceDragOver(instance, e)}
            on:dragleave={(e) => handleInstanceDragLeave(instance, e)}
            on:drop={(e) => handleInstanceDrop(instance, e)}
          >
            <span
              class="instance-drag-handle"
              draggable={editId !== instance.id}
              role="presentation"
              title="Drag to reorder"
              on:mousedown|stopPropagation
              on:click|stopPropagation
              on:dragstart={(e) => handleInstanceDragStart(instance, e)}
              on:dragend={handleInstanceDragEnd}
            >
              ⋮⋮
            </span>
            <span class="instance-icon"
              >{instance.type === "server" ? "🖥️" : "👤"}</span
            >
            {#if editId === instance.id}
              <!-- Edit mode -->
              <div class="rename-controls" role="group">
                <input
                  type="text"
                  bind:value={editName}
                  class="rename-input"
                  on:click|stopPropagation
                  on:keydown={(e) => {
                    e.stopPropagation();
                    if (e.key === "Enter") confirmRename(e);
                    if (e.key === "Escape") cancelRename(e);
                  }}
                />
                <div class="rename-actions">
                  <button
                    class="rename-btn confirm"
                    on:click={(e) => {
                      e.stopPropagation();
                      confirmRename(e);
                    }}
                    title="Save">✓</button
                  >
                  <button
                    class="rename-btn cancel"
                    on:click={(e) => {
                      e.stopPropagation();
                      cancelRename(e);
                    }}
                    title="Cancel">✕</button
                  >
                </div>
              </div>
            {:else}
              <!-- Display mode -->
              <div class="instance-details">
                <span class="instance-name" title={instance.name}>{instance.name}</span>
                {#if instance.type === "server" && getInstanceStatus(instance, serverStatuses)}
                  <span
                    class="instance-status-badge"
                    class:running={getInstanceStatus(instance, serverStatuses)?.isRunning}
                  >
                    {getInstanceStatus(instance, serverStatuses)?.isRunning ? "Running" : "Stopped"}
                  </span>
                {/if}
              </div>
              <div class="instance-actions">
                <button
                  class="instance-action-btn"
                  on:click={(e) => startRenaming(instance, e)}
                  title="Rename"
                >
                  ✏️
                </button>
              </div>
            {/if}
          </div>
        {/each}
      </div>
      {#if !window.IS_BROWSER_PANEL}
        <button class="add-instance-btn" on:click={showAddInstanceScreen}>
          <span class="plus-icon">+</span> Add Instance
        </button>
      {/if}
    </div>

    <!-- Instance type selector modal -->
    {#if showInstanceSelector}
      <div
        class="modal-overlay"
        role="dialog"
        aria-modal="true"
        tabindex="0"
        on:click={() => (showInstanceSelector = false)}
        on:keydown={(e) => e.key === "Escape" && (showInstanceSelector = false)}
      >
        <div class="modal-content welcome-modal" role="document">
          <h1>Welcome to Minecraft Core</h1>
          <p>Choose an instance type to get started:</p>
          <div class="instance-type-container">
            <div
              class="instance-type-card"
              role="button"
              tabindex="0"
              on:click={() => {
                instanceType = "server";
                showInstanceSelector = false;
                step = "chooseFolder";
              }}
              on:keydown={(e) =>
                (e.key === "Enter" || e.key === " ") &&
                (() => {
                  instanceType = "server";
                  showInstanceSelector = false;
                  step = "chooseFolder";
                })()}
            >
              <div class="instance-type-icon">🖥️</div>
              <h3>Server Manager</h3>
              <p>Create and manage Minecraft servers</p>
            </div>

            <div
              class="instance-type-card"
              role="button"
              tabindex="0"
              on:click={() => selectInstanceType("client")}
              on:keydown={(e) =>
                (e.key === "Enter" || e.key === " ") &&
                selectInstanceType("client")}
            >
              <div class="instance-type-icon">👤</div>
              <h3>Client Interface</h3>
              <p>Connect to Minecraft servers as a player</p>
            </div>
          </div>
        </div>
      </div>
    {/if}

    <div class="main-content" class:modpack-route={step === 'done' && $route === '/modpack'}>
      <StartupHealthBanner />
      {#if step === "chooseFolder"}
        <div class="setup-container">
          {#if instanceType === "server"}
            {#await loadRoute('server-setup')}
              <div class="route-loading"><div class="loading-spinner"></div><p>Loading server setup...</p></div>
            {:then Component}
              <svelte:component
                this={Component}
                defaultMaxRam={$serverState.maxRam}
                defaultServerPort={25565}
                on:setup-complete={(event) => {
                  handleSetupComplete(event);
                }}
              />
            {:catch error}
              <div class="route-error"><p>Failed to load server setup. Please restart the app.</p></div>
            {/await}
          {:else if instanceType === "client"}
            {#await loadRoute('client-setup')}
              <div class="route-loading"><div class="loading-spinner"></div><p>Loading client setup...</p></div>
            {:then Component}
              <svelte:component
                this={Component}
                on:setup-complete={(event) => {
                  handleClientSetupComplete(event);
                }}
              />
            {:catch error}
              <div class="route-error"><p>Failed to load client setup. Please restart the app.</p></div>
            {/await}
          {/if}
        </div>
      {:else if step === "registering"}
        <div class="route-loading"><div class="loading-spinner"></div><p>Adding the server...</p></div>
      {:else if isLoading}
        <!-- Loading screen -->
        <div class="loading-screen">
          <p>Loading your Minecraft server...</p>
        </div>
      {:else if step === "done"}
        {#if currentInstance === null || instances.length === 0}
          <!-- Empty state - show welcome message -->
          <div class="empty-state">
            <div class="empty-state-content">
              <h1>Welcome to Minecraft Core</h1>
              <p>
                You haven't created any instances yet. Get started by creating
                your first server or client instance.
              </p>
              {#if !window.IS_BROWSER_PANEL}
                <button
                  class="create-instance-btn"
                  on:click={showAddInstanceScreen}
                >
                  <span class="plus-icon">+</span> Create Your First Instance
                </button>
              {/if}
            </div>
          </div>
        {:else if instanceType === "server"}
          <header class="server-header">
            <div class="header-title-row">
              <h1>Minecraft Core</h1>
              <div class="header-actions">
                <button
                  class="app-settings-button"
                  on:click={() => {
                    logger.info("App settings button clicked", {
                      category: "ui",
                      data: {
                        component: "App",
                        action: "openAppSettings",
                      },
                    });
                    showAppSettings = true;
                  }}
                  title="App Settings"
                  aria-label="Open app settings"
                >
                  ⚙️
                </button>
              </div>
            </div>
            <div class="server-tabs">
              {#each tabs as t (t)}
                <button
                  class="server-tab-button {$route === '/' + t ? 'active' : ''}"
                  aria-label={t === "modpack"
                    ? currentServerNotificationPresentation.currentServerUnreadCount > 0
                      ? `Modpack, ${currentServerNotificationPresentation.currentServerUnreadCount} unread ${currentServerNotificationPresentation.currentServerUnreadCount === 1 ? "notification" : "notifications"}`
                      : "Modpack"
                    : undefined}
                  on:click={() => {
                    logger.info("Tab navigation", {
                      category: "ui",
                      data: {
                        component: "App",
                        action: "navigate",
                        fromRoute: $route,
                        toRoute: "/" + t,
                        tab: t,
                      },
                    });
                    navigate("/" + t);
                  }}
                >
                  {#if t === "dashboard"}
                    📊 Dashboard
                  {:else if t === "players"}
                    👥 Players
                  {:else if t === "mods"}
                    🧩 Mods {#if $updateCountStore > 0}<span class="nav-update-badge" title="Pending content updates">{$updateCountStore}</span>{/if}
                  {:else if t === "modpack"}
                    📦 Modpack {#if currentServerNotificationPresentation.currentServerUnreadCount > 0}<span class="nav-update-badge" aria-hidden="true" title="Unread modpack notifications">{currentServerNotificationPresentation.currentServerUnreadCount}</span>{/if}
                  {:else if t === "backups"}
                    💾 Backups
                  {:else if t === "settings"}
                    ⚙️ Settings
                  {/if}
                </button>
              {/each}
            </div>
          </header>

          <!-- Tab content container -->
          <div class="tab-content">
            {#key `${currentInstance?.id || "server"}:${$route}`}
            {#if $route === "/dashboard"}
              <div class="content-panel">
                {#await loadRoute('dashboard')}
                  <div class="route-loading">
                    <div class="loading-spinner"></div>
                    <p>Loading Dashboard...</p>
                  </div>
                {:then Component}
                  <svelte:component this={Component} serverPath={activeServerPath} {currentInstance}
                    modpackStateGeneration={currentServerModpackStateGeneration}
                    modpackManaged={trackedModpackServerId === activeServerId && currentServerModpackStateKnown
                      ? currentServerModpackManaged : null} />
                {:catch error}
                  <div class="route-error">
                    <p>Failed to load Dashboard. Please try again.</p>
                    <button on:click={() => {
                      logger.error(`Dashboard chunk load failed: ${error.message}`, {
                        category: "ui",
                        data: { component: "App", route: "dashboard", error: error.message }
                      });
                      window.location.reload();
                    }}>Refresh</button>
                  </div>
                {/await}
              </div>
            {:else if $route === "/players"}
              <div class="content-panel">
                {#await loadRoute('players')}
                  <div class="route-loading"><div class="loading-spinner"></div><p>Loading Players...</p></div>
                {:then Component}
                  <svelte:component this={Component} serverPath={activeServerPath} />
                {:catch error}
                  <div class="route-error"><p>Failed to load Players. Please try again.</p></div>
                {/await}
              </div>
            {:else if $route === "/mods"}
              <div class="content-panel">
                {#await loadRoute('mods')}
                  <div class="route-loading">
                    <div class="loading-spinner"></div>
                    <p>Loading Mods...</p>
                  </div>
                {:then Component}
                  <svelte:component this={Component} serverPath={activeServerPath}
                    modpackStateGeneration={currentServerModpackStateGeneration}
                    modpackManaged={trackedModpackServerId === activeServerId && currentServerModpackStateKnown
                      ? currentServerModpackManaged : null}
                    on:openModpack={() => navigate('/modpack')} />
                {:catch error}
                  <div class="route-error">
                    <p>Failed to load Mods page. Please try again.</p>
                    <button on:click={() => {
                      logger.error(`Mods chunk load failed: ${error.message}`, {
                        category: "ui",
                        data: { component: "App", route: "mods", error: error.message }
                      });
                      window.location.reload();
                    }}>Refresh</button>
                  </div>
                {/await}
              </div>
            {:else if $route === "/modpack"}
              <div class="content-panel">
                {#await loadRoute('modpack')}
                  <div class="route-loading">
                    <div class="loading-spinner"></div>
                    <p>Loading Modpack...</p>
                  </div>
                {:then Component}
                  <svelte:component this={Component} serverPath={activeServerPath} {currentInstance} navigationTarget={modpackNavigationTarget} />
                {:catch error}
                  <div class="route-error">
                    <p>Failed to load the Modpack page. Please try again.</p>
                    <button on:click={() => {
                      logger.error(`Modpack chunk load failed: ${error.message}`, {
                        category: "ui",
                        data: { component: "App", route: "modpack", error: error.message }
                      });
                      window.location.reload();
                    }}>Refresh</button>
                  </div>
                {/await}
              </div>
            {:else if $route === "/backups"}
              <div class="content-panel">
                {#await loadRoute('backups')}
                  <div class="route-loading"><div class="loading-spinner"></div><p>Loading Backups...</p></div>
                {:then Component}
                  <svelte:component this={Component} serverPath={activeServerPath} />
                {:catch error}
                  <div class="route-error"><p>Failed to load Backups. Please try again.</p></div>
                {/await}
              </div>
            {:else if $route === "/settings"}
              <div class="content-panel">
                {#await loadRoute('settings')}
                  <div class="route-loading">
                    <div class="loading-spinner"></div>
                    <p>Loading Settings...</p>
                  </div>
                {:then Component}
                  <svelte:component this={Component}
                    serverPath={activeServerPath}
                    {currentInstance}
                    on:deleted={(e) => {
                      logger.info("Instance deleted from settings", {
                        category: "core",
                        data: {
                          component: "App",
                          deletedInstanceId: e.detail.id,
                          remainingInstances: instances.length - 1,
                        },
                      });

                      // Remove the instance from the list
                      instances = instances.filter((i) => i.id !== e.detail.id);

                      // Switch to a different instance if available, otherwise show empty state
                      if (instances.length > 0) {
                        currentInstance = instances[0];
                        storeCurrentInstance(instances[0]);
                        logger.info(
                          "Switched to remaining instance after deletion",
                          {
                            category: "core",
                            data: {
                              component: "App",
                              newInstanceId: currentInstance.id,
                              newInstanceType: currentInstance.type,
                            },
                          },
                        );
                        if (currentInstance.type === "server") {
                          path = currentInstance.path;
                          instanceType = "server";
                        } else {
                          instanceType = "client";
                        }
                      } else {
                        logger.info(
                          "No instances remaining after deletion, showing empty state",
                          {
                            category: "core",
                            data: { component: "App" },
                          },
                        );
                        // Show empty state instead of forcing instance selector
                        currentInstance = null;
                        storeCurrentInstance(null);
                        step = "done";
                      }
                    }}
                  />
                {:catch error}
                  <div class="route-error">
                    <p>Failed to load Settings page. Please try again.</p>
                    <button on:click={() => {
                      logger.error(`Settings chunk load failed: ${error.message}`, {
                        category: "ui",
                        data: { component: "App", route: "settings", error: error.message }
                      });
                      window.location.reload();
                    }}>Refresh</button>
                  </div>
                {/await}
              </div>
            {/if}
            {/key}
          </div>
        {:else if instanceType === "client"}
          {#if currentInstance && currentInstance.path && currentInstance.serverIp}
            {#key currentInstance.id}
              {#await loadRoute('client-interface')}
                <div class="route-loading"><div class="loading-spinner"></div><p>Loading Client...</p></div>
              {:then Component}
              <svelte:component
                this={Component}
                instance={currentInstance}
                onOpenAppSettings={() => (showAppSettings = true)}
                on:instance-updated={handleClientInstanceUpdated}
                on:deleted={(e) => {
                  logger.info("Client instance deleted", {
                    category: "core",
                    data: {
                      component: "App",
                      deletedInstanceId: e.detail.id,
                      remainingInstances: instances.length - 1,
                    },
                  });

                  // Remove the instance from the list
                  instances = instances.filter((i) => i.id !== e.detail.id);

                  // Switch to a different instance if available, otherwise show empty state
                  if (instances.length > 0) {
                    currentInstance = instances[0];
                    storeCurrentInstance(instances[0]);
                    logger.info(
                      "Switched to remaining instance after client deletion",
                      {
                        category: "core",
                        data: {
                          component: "App",
                          newInstanceId: currentInstance.id,
                          newInstanceType: currentInstance.type,
                        },
                      },
                    );
                    if (currentInstance.type === "server") {
                      path = currentInstance.path;
                      instanceType = "server";
                    } else {
                      instanceType = "client";
                    }
                  } else {
                    logger.info(
                      "No instances remaining after client deletion, showing empty state",
                      {
                        category: "core",
                        data: { component: "App" },
                      },
                    );
                    // Show empty state instead of forcing instance selector
                    currentInstance = null;
                    storeCurrentInstance(null);
                    step = "done";
                  }
                }}
              />
              {:catch error}
                <div class="route-error"><p>Failed to load the client interface. Please try again.</p></div>
              {/await}
            {/key}
          {:else}
            <!-- Client instance exists but is not configured - show setup wizard -->
            <div class="setup-container">
              {#await loadRoute('client-setup')}
                <div class="route-loading"><div class="loading-spinner"></div><p>Loading client setup...</p></div>
              {:then Component}
                <svelte:component
                  this={Component}
                  on:setup-complete={(event) => {
                    handleClientSetupComplete(event);
                  }}
                />
              {:catch error}
                <div class="route-error"><p>Failed to load client setup. Please restart the app.</p></div>
              {/await}
            </div>
          {/if}
        {/if}
    {/if}
    </div>
    <ConfirmationDialog
      bind:visible={$showExitConfirmation}
      title="Minecraft Server Running"
      message="The Minecraft server is still running. Stop the server and quit?"
      confirmText="Quit"
      cancelText="Cancel"
      confirmType="danger"
      backdropClosable={false}
      on:confirm={() => {
        logger.info("Exit confirmation accepted", {
          category: "core",
          data: {
            component: "App",
            action: "exitConfirmed",
          },
        });
        window.electron.invoke("app-close-response", true);
        showExitConfirmation.set(false);
      }}
      on:cancel={() => {
        logger.info("Exit confirmation cancelled", {
          category: "core",
          data: {
            component: "App",
            action: "exitCancelled",
          },
        });
        window.electron.invoke("app-close-response", false);
        showExitConfirmation.set(false);
      }}
    />
    {#if showAppSettings}
      {#await loadRoute('app-settings')}
        <div class="route-loading"><div class="loading-spinner"></div><p>Loading settings...</p></div>
      {:then Component}
        <svelte:component
          this={Component}
          bind:visible={showAppSettings}
          on:close={() => (showAppSettings = false)}
        />
      {:catch error}
        <div class="route-error"><p>Failed to load app settings. Please try again.</p></div>
      {/await}
    {/if}
  <StatusManager />
  <ModAvailabilityNotifications />
    <UpdateNotification />
    <Toaster richColors theme="dark" closeButton />
  {/if}
</main>

<style>
  /* Override global app.css styles that interfere with our layout */
  :global(body) {
    display: block !important;
    place-items: unset !important;
  }

  :global(#app) {
    max-width: none !important;
    margin: 0 !important;
    padding: 0 !important;
    text-align: left !important;
    width: 100% !important;
    height: 100vh !important;
  }

  /* Main layout */
  .app-container {
    display: flex;
    width: 100%;
    min-height: 100vh;
    position: relative;
    background-color: #1a1a1a;
    color: #ffffff;
  }

  .main-content {
    flex: 1;
    min-width: 0;
    padding: 0;
    margin-left: 0;
    box-sizing: border-box; /* Match other containers */
    display: flex;
    flex-direction: column;
    min-height: 100vh;
    position: relative;
  }

  /* Setup container */
  .setup-container {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    min-height: 100vh;
    padding: 2rem;
    text-align: center;
  }

  .setup-container :global(h1),
  .setup-container :global(h2) {
    color: white;
    margin-bottom: 2rem;
  }

  .setup-container :global(label) {
    display: block;
    margin: 1rem 0;
    font-size: 1rem;
  }

  /* Server header design - matching client header style */
  .server-header {
    background-color: #1f2937;
    padding: 0.5rem 2rem 0 2rem;
    display: flex;
    flex-direction: column;
    align-items: center;
    border-bottom: none;
    margin: 0;
    min-height: 120px; /* Same as client header */
  }

  .header-title-row {
    display: flex;
    align-items: center;
    justify-content: center;
    position: relative;
    width: 100%;
  }

  .header-actions {
    position: absolute;
    right: 0;
    display: flex;
    align-items: center;
    gap: 0.55rem;
  }

  h1 {
    margin: 0;
    color: white;
    text-align: center;
  }

  .app-settings-button {
    position: relative;
    background: rgba(255, 255, 255, 0.1);
    border: 1px solid rgba(255, 255, 255, 0.2);
    color: rgba(255, 255, 255, 0.8);
    border-radius: 6px;
    padding: 0.5rem;
    font-size: 1.1rem;
    cursor: pointer;
    transition: all 0.2s;
    display: flex;
    align-items: center;
    justify-content: center;
    width: 2.5rem;
    height: 2.5rem;
  }

  .app-settings-button:hover {
    background: rgba(255, 255, 255, 0.15);
    color: white;
    border-color: rgba(255, 255, 255, 0.3);
    transform: scale(1.05);
  }

  /* Server tabs - horizontal layout like client */
  .server-tabs {
    display: flex;
    gap: 0.5rem;
    margin-top: 1rem;
    justify-content: center;
    flex-wrap: wrap;
  }

  .server-tab-button {
    background: rgba(255, 255, 255, 0.1);
    border: 1px solid rgba(255, 255, 255, 0.2);
    color: rgba(255, 255, 255, 0.8);
    border-radius: 6px;
    padding: 0.5rem 1rem;
    font-size: 0.9rem;
    font-weight: 500;
    cursor: pointer;
    transition: all 0.2s;
    display: flex;
    align-items: center;
    gap: 0.5rem;
    white-space: nowrap;
  }

  .server-tab-button:hover:not(.active) {
    background: rgba(255, 255, 255, 0.15);
    color: white;
    border-color: rgba(255, 255, 255, 0.3);
    transform: translateY(-1px);
  }

  .server-tab-button.active {
    background: rgba(59, 130, 246, 0.2);
    color: #3b82f6;
    border-color: rgba(59, 130, 246, 0.4);
  }

  .server-tab-button.active:hover {
    background: rgba(59, 130, 246, 0.3);
    border-color: rgba(59, 130, 246, 0.6);
  }

  /* Tab content - FIXED HORIZONTAL SIZING FOR ALL TABS */
  .tab-content {
    padding: 0 2rem 2rem 2rem; /* Reduced top padding from 1rem to 0.25rem */
    position: relative;
    box-sizing: border-box;
    min-height: auto;
  }

  /* Force remove all top spacing from mod manager */
  :global(.mod-manager) {
    margin-top: 0 !important;
    padding-top: 0 !important;
  }

  :global(.content-type-tabs) {
    margin-top: 0 !important;
    padding-top: 0 !important;
  }

  .content-panel {
    /* RESPONSIVE WIDTH FOR ALL TAB CONTENT */
    width: var(--content-area-width) !important;
    max-width: 100%;
    margin: 0 auto;
    box-sizing: border-box !important;
    padding: 0 !important; /* Consistent padding */
  }

  /* This flow fits the available window; other routes retain their sizing. */
  .main-content.modpack-route { min-width: 0; }
  .modpack-route .server-header,
  .modpack-route .tab-content { min-width: 0; max-width: 100%; box-sizing: border-box; }
  .modpack-route .content-panel { width: 100% !important; min-width: 0; max-width: 1120px; }

  /* Force consistent dimensions for server tab content only - don't interfere with client */
  .content-panel > :global(.dashboard-panel),
  .content-panel > :global(.mod-manager),
  .content-panel > :global(.backups-tab),
  .content-panel > :global(.players-page-container),
  .content-panel > :global(.settings-page) {
    /* Prevent overflow while maintaining responsiveness */
    width: 100%;
    max-width: 100%;
    box-sizing: border-box;
    padding: 1rem;
    overflow-x: hidden; /* Prevent horizontal overflow */
  }

  /* Override any component-specific size rules - SAFER APPROACH */
  :global(.backups-tab),
  :global(.mod-manager),
  :global(.dashboard-panel),
  :global(.players-page-container) {
    width: 100%;
    max-width: 100%;
    box-sizing: border-box;
    padding: 1rem;
    overflow-x: hidden; /* Prevent horizontal overflow */
  }

  /* Sidebar styles */
  .sidebar {
    position: fixed;
    left: -250px;
    top: 0;
    width: 250px;
    height: 100vh;
    background-color: #1f2937;
    color: white;
    transition: left 0.3s ease;
    z-index: 10;
    padding: 1rem;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    /* Ensure no visual leakage when closed */
    border-right: none;
    box-shadow: none;
    /* Completely hide when closed */
    visibility: hidden;
    box-sizing: border-box;
  }

  .sidebar.open {
    left: 0;
    box-shadow: 2px 0 10px rgba(0, 0, 0, 0.3);
    visibility: visible;
  }

  .sidebar-toggle {
    position: fixed;
    top: 10px;
    left: 10px;
    z-index: 20;
    background-color: #1f2937;
    color: white;
    border: none;
    border-radius: 4px;
    width: 40px;
    height: 40px;
    font-size: 1.5rem;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  .sidebar-overlay {
    position: fixed;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    background-color: rgba(0, 0, 0, 0.3);
    z-index: 5;
  }

  .instances-list {
    flex: 1;
    margin-bottom: 1rem;
    overflow-y: auto;
    min-height: 0;
    max-height: calc(100vh - 180px);
  }

  .instance-item {
    padding: 0.75rem;
    border-radius: 4px;
    margin-bottom: 0.5rem;
    cursor: pointer;
    display: flex;
    align-items: center;
    background-color: #374151;
    position: relative;
  }

  .instance-item.active {
    background-color: #3b82f6;
  }

  .instance-item.dragging {
    opacity: 0.55;
  }

  .instance-item.drag-over-before::before,
  .instance-item.drag-over-after::after {
    content: "";
    position: absolute;
    left: 0.6rem;
    right: 0.6rem;
    height: 3px;
    border-radius: 999px;
    background: rgba(96, 165, 250, 0.95);
    pointer-events: none;
  }

  .instance-item.drag-over-before::before {
    top: -0.2rem;
  }

  .instance-item.drag-over-after::after {
    bottom: -0.2rem;
  }

  .instance-drag-handle {
    color: rgba(255, 255, 255, 0.45);
    cursor: grab;
    flex-shrink: 0;
    font-size: 0.95rem;
    line-height: 1;
    margin-right: 0.45rem;
    padding: 0.2rem 0.15rem;
    user-select: none;
  }

  .instance-item:hover .instance-drag-handle {
    color: rgba(255, 255, 255, 0.75);
  }

  .instance-icon {
    margin-right: 0.5rem;
    font-size: 1.2rem;
    flex-shrink: 0;
  }

  .instance-details {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: 0.3rem;
  }

  .instance-name {
    display: block;
    overflow: hidden;
    min-width: 0;
    line-height: 1.2;
    white-space: normal;
    word-break: break-word;
    display: -webkit-box;
    -webkit-line-clamp: 2;
    -webkit-box-orient: vertical;
  }

  .instance-status-badge {
    font-size: 0.7rem;
    padding: 0.15rem 0.4rem;
    border-radius: 999px;
    background: rgba(255, 255, 255, 0.12);
    color: rgba(255, 255, 255, 0.85);
    margin-left: 0;
    flex-shrink: 0;
    align-self: flex-start;
  }

  .instance-status-badge.running {
    background: rgba(34, 197, 94, 0.18);
    color: #86efac;
  }

  .rename-controls {
    display: flex;
    flex: 1;
    align-items: center;
    gap: 0.5rem;
    min-width: 0;
  }

  .rename-input {
    flex: 1;
    padding: 0.35rem;
    border: 1px solid #4b5563;
    border-radius: 4px;
    background-color: #2d3748;
    color: white;
    font-size: 0.9rem;
    min-width: 0;
    width: 100%;
  }

  .rename-actions {
    display: flex;
    gap: 0.25rem;
    flex-shrink: 0;
  }

  .rename-btn {
    background-color: #3b82f6;
    color: white;
    border: none;
    border-radius: 4px;
    padding: 0.25rem 0.5rem;
    cursor: pointer;
    font-size: 0.8rem;
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 24px;
    height: 24px;
  }

  .rename-btn.confirm {
    background-color: #10b981;
  }

  .rename-btn.cancel {
    background-color: #ef4444;
  }

  .instance-actions {
    display: flex;
    align-items: center;
    margin-left: 0.5rem;
    flex-shrink: 0;
  }

  .instance-action-btn {
    background: none;
    border: none;
    cursor: pointer;
    font-size: 0.9rem;
    color: rgba(255, 255, 255, 0.6);
    opacity: 0;
    transition: opacity 0.2s;
    padding: 0.2rem;
  }

  .instance-item:hover .instance-action-btn {
    opacity: 1;
  }

  .instance-action-btn:hover {
    color: white;
  }

  .add-instance-btn {
    background-color: #3b82f6;
    color: white;
    border: none;
    border-radius: 4px;
    padding: 0.75rem;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: bold;
    flex-shrink: 0;
    margin-top: auto;
  }

  .plus-icon {
    margin-right: 0.5rem;
    font-size: 1.2rem;
  }

  /* Modal styles */
  .modal-overlay {
    position: fixed;
    top: 0;
    left: 0;
    width: 100%;
    height: 100%;
    background-color: rgba(0, 0, 0, 0.5);
    display: flex;
    align-items: center;
    justify-content: center;
    z-index: 30;
  }

  .modal-content {
    background-color: #2d3748;
    color: white;
    border-radius: 8px;
    padding: 2rem;
    width: 80%;
    max-width: 800px;
    box-shadow: 0 4px 6px rgba(0, 0, 0, 0.3);
  }

  .welcome-modal {
    text-align: center;
  }

  .welcome-modal h1 {
    color: #3b82f6;
    margin-bottom: 1rem;
  }

  .welcome-modal p {
    margin-bottom: 2rem;
    font-size: 1.1rem;
  }

  .instance-type-container {
    display: flex;
    justify-content: space-between;
    margin: 2rem 0;
  }

  .instance-type-card {
    flex: 1;
    margin: 0 1rem;
    padding: 2rem;
    border-radius: 8px;
    border: 2px solid #4b5563;
    text-align: center;
    cursor: pointer;
    transition: all 0.2s ease;
    background-color: #374151;
    position: relative;
  }

  .instance-type-card:hover:not(.disabled) {
    border-color: #3b82f6;
    transform: translateY(-5px);
  }

  .instance-type-card.disabled {
    opacity: 0.6;
    cursor: not-allowed;
    border-color: #6b7280;
  }

  .disabled-notice {
    position: absolute;
    bottom: 1rem;
    left: 0;
    right: 0;
    text-align: center;
    color: #ef4444;
    font-size: 0.9rem;
    font-weight: bold;
  }
  .instance-type-icon {
    font-size: 3rem;
    margin-bottom: 1rem;
  }
  /* Loading screen */
  .loading-screen {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    height: 100vh;
  }

  /* Empty state */
  .empty-state {
    display: flex;
    align-items: center;
    justify-content: center;
    flex: 1;
    min-height: 100vh;
    width: 100%;
  }

  .empty-state-content {
    text-align: center;
    max-width: 600px;
    padding: 2rem;
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
  }

  .empty-state-content h1 {
    color: #3b82f6;
    margin-bottom: 1rem;
    font-size: 2.5rem;
  }

  .empty-state-content p {
    color: #d1d5db;
    margin-bottom: 2rem;
    font-size: 1.2rem;
    line-height: 1.6;
  }

  .create-instance-btn {
    background-color: #3b82f6;
    color: white;
    border: none;
    border-radius: 8px;
    padding: 1rem 2rem;
    cursor: pointer;
    display: flex;
    align-items: center;
    justify-content: center;
    font-weight: bold;
    font-size: 1.1rem;
    transition: all 0.2s ease;
    gap: 0.5rem;
  }

  .create-instance-btn:hover {
    background-color: #2563eb;
    transform: translateY(-2px);
  }

  .create-instance-btn .plus-icon {
    font-size: 1.3rem;
  }

  /* Minimal client styling - let component handle its own layout */
  :global(.client-interface) {
    background-color: #1a1a1a;
    color: white;
  }

  :global(.client-interface h2),
  :global(.client-interface h3) {
    color: white;
  }

  :global(.client-interface .connection-form),
  :global(.client-interface .server-list) {
    background-color: #2d3748;
    border: 1px solid #4b5563;
  }

  :global(.client-interface .empty-state) {
    background-color: #374151;
    color: #a0aec0;
  }

  :global(.client-interface th) {
    background-color: #1f2937;
  }

  :global(.client-interface td) {
    border-bottom: 1px solid #4b5563;
  }

  /* Error boundary styles */
  .error-boundary {
    padding: 2rem;
    margin: 2rem auto;
    max-width: 600px;
    background-color: #fff1f0;
    border: 1px solid #ffccc7;
    border-radius: 4px;
    text-align: center;
    color: #333;
  }

  .error-boundary h2 {
    color: #cf1322;
    margin-bottom: 1rem;
  }

  .error-boundary p {
    margin-bottom: 1.5rem;
  }

  .error-boundary button {
    margin-top: 1rem;
    padding: 0.5rem 1rem;
    background-color: #1890ff;
    color: white;
    border: none;
    border-radius: 4px;
    cursor: pointer;
  }

  .error-boundary button:hover {
      background-color: #40a9ff;
    }
    .nav-update-badge {background:#ef4444;color:#fff;font-size:0.55rem;padding:2px 6px;border-radius:10px;font-weight:600;margin-left:4px;display:inline-block;min-width:18px;text-align:center;}

  /* Route loading and error states */
  .route-loading {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 4rem 2rem;
    color: rgba(255, 255, 255, 0.8);
  }

  .route-loading p {
    margin-top: 1rem;
    font-size: 1rem;
  }

  .loading-spinner {
    width: 40px;
    height: 40px;
    border: 4px solid rgba(59, 130, 246, 0.2);
    border-top-color: #3b82f6;
    border-radius: 50%;
    animation: spin 0.8s linear infinite;
  }

  @keyframes spin {
    to { transform: rotate(360deg); }
  }

  .route-error {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    padding: 4rem 2rem;
    text-align: center;
  }

  .route-error p {
    color: #ef4444;
    font-size: 1.1rem;
    margin-bottom: 1.5rem;
  }

  .route-error button {
    background-color: #3b82f6;
    color: white;
    border: none;
    border-radius: 6px;
    padding: 0.75rem 1.5rem;
    font-size: 1rem;
    cursor: pointer;
    transition: all 0.2s;
  }

  .route-error button:hover {
    background-color: #2563eb;
    transform: translateY(-1px);
  }

  :global([data-sonner-toast][data-styled='true']) :global([data-close-button]) {
    background: rgba(255, 255, 255, 0.92);
    border: 1px solid rgba(148, 163, 184, 0.35);
    color: #111827;
    opacity: 1;
    box-shadow: 0 6px 20px rgba(15, 23, 42, 0.22);
  }

  :global([data-sonner-toast][data-styled='true']) :global([data-close-button]:hover) {
    background: #ffffff;
    color: #020617;
    border-color: rgba(96, 165, 250, 0.45);
  }

  :global([data-sonner-toast][data-styled='true']) :global([data-close-button] svg) {
    color: inherit;
    opacity: 1;
  }
  </style>
