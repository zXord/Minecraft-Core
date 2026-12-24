const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');

// Execute App's actual path listener and instance transition with the real mod
// stores/API. Only IPC and browser storage are in memory; no QA profiles change.
const source = fs.readFileSync(path.resolve(__dirname, '../src/App.svelte'), 'utf8');
let sequence = 0;

function deferred() {
  let resolve;
  const promise = new Promise(done => { resolve = done; });
  return { promise, resolve };
}

async function createApp(t, { coldStart = false, savedServer = 'A', holdAutoStart = false } = {}) {
  const saved = ['window', 'localStorage'].map(key => [key, Object.hasOwn(globalThis, key), globalThis[key]]);
  const suffix = ++sequence;
  const instances = ['A', 'B', 'C'].map(id => ({ id, name: id, type: 'server', path: `C:\\memory-only-${suffix}\\${id}` }));
  const [a, b, c] = instances;
  const rows = new Map([[a.path, ['Fabric_API.jar']], [b.path, ['Fabric_API.jar', 'Sodium.jar', 'Lithium.jar']], [c.path, ['Other.jar']]]);
  const disk = new Map(instances.map(instance => [instance.path, {}]));
  const calls = [];
  const settingsGates = new Map();
  const configGates = new Map();
  const modsGates = new Map();
  const instanceGate = deferred();
  const autoStartGate = deferred();
  const lifecycle = { autoStarts: 0, statusRefreshes: 0 };
  const setupTimers = [];
  if (!holdAutoStart) autoStartGate.resolve();
  let globalPath = instances.find(instance => instance.id === savedServer)?.path || '';
  let savedPathGate;
  let emitPath = () => {};
  const echoes = new Set();
  async function flushMainEvents() {
    while (echoes.size) await Promise.all([...echoes]);
  }
  const local = new Map([['minecraft-core:auto-update-checks-enabled', 'false']]);
  globalThis.localStorage = {
    getItem: key => local.get(key) ?? null,
    setItem: (key, value) => local.set(key, String(value)),
    removeItem: key => local.delete(key),
  };
  globalThis.window = {
    // Native preload returns an IPC promise with {path, serverSettings}.
    // Its setter persists in main and emits an update-server-path acknowledgement.
    serverPath: {
      get: () => window.electron.invoke('get-last-server-path'),
      set: value => window.electron.invoke('set-server-path', value)
    },
    electron: {
      async invoke(channel, ...args) {
        calls.push({ channel, args: structuredClone(args) });
        const serverPath = args[0];
        if (channel === 'get-last-server-path') {
          const capturedPath = globalPath;
          await savedPathGate?.promise;
          return { path: capturedPath, serverSettings: {} };
        }
        if (channel === 'set-server-path') {
          globalPath = serverPath;
          const echo = new Promise((resolve, reject) => setImmediate(() => {
            Promise.resolve(emitPath(serverPath)).then(resolve, reject);
          }));
          echoes.add(echo);
          echo.finally(() => echoes.delete(echo));
          return { success: true, path: serverPath };
        }
        if (channel === 'get-instances') { await instanceGate.promise; return instances; }
        if (channel === 'get-ignored-mod-updates') return { success: true, found: true, data: structuredClone(disk.get(serverPath) || {}) };
        if (channel === 'save-ignored-mod-updates') {
          disk.set(serverPath, JSON.parse(args[1]));
          return { success: true, changed: true };
        }
        if (channel === 'get-settings') {
          await settingsGates.get(serverPath.serverPath)?.promise;
          return { success: true, settings: { port: 25000 + instances.findIndex(item => item.path === serverPath.serverPath), maxRam: '4G' } };
        }
        if (channel === 'read-config') {
          await configGates.get(serverPath)?.promise;
          return { version: serverPath === a.path ? '1.20.1' : '1.21.1', loader: 'fabric' };
        }
        if (channel === 'list-mods') {
          await modsGates.get(serverPath)?.promise;
          return { modFiles: [...rows.get(serverPath)], mods: rows.get(serverPath).map(fileName => ({ fileName, category: 'client' })) };
        }
        if (channel === 'list-shaders' || channel === 'list-resourcepacks') return { mods: [] };
        if (channel === 'get-installed-mod-info') return rows.get(serverPath).map(fileName => ({ fileName, versionNumber: '0.8.12', versionId: 'old-version', name: fileName }));
        if (channel === 'get-mod-categories') return (rows.get(globalPath) || []).map(modId => ({ modId, category: 'client', required: true }));
        if (channel === 'save-mod-categories') return { success: true };
        if (channel === 'get-all-server-statuses') return [];
        throw new Error(`Unexpected IPC: ${channel}`);
      }
    }
  };
  const [{ parse }, { get, writable }, modStore, modApi] = await Promise.all([
    import('svelte/compiler'), import('svelte/store'), import('../src/stores/modStore.js'), import('../src/utils/mods/modAPI.js')
  ]);
  await modStore.activateIgnoredUpdatesServerPath('');
  modStore.resetModInstanceState();
  const ast = parse(source, { modern: true });
  const declarations = ast.instance.content.body;
  const functions = new Map(declarations.filter(node => node.type === 'FunctionDeclaration').map(node => [node.id.name, source.slice(node.start, node.end)]));
  let pathListener;
  let settingsListener;
  let setupDeclaration;
  function walk(node) {
    if (!node || typeof node !== 'object') return;
    if (node.type === 'CallExpression' && source.slice(node.callee.start, node.callee.end) === 'window.electron.on' && node.arguments[0]?.value === 'update-server-path') pathListener = node.arguments[1];
    if (node.type === 'CallExpression' && source.slice(node.callee.start, node.callee.end) === 'window.electron.on' && node.arguments[0]?.value === 'restore-server-settings') settingsListener = node.arguments[1];
    if (node.type === 'VariableDeclarator' && node.id?.name === 'checkExistingSetup') setupDeclaration = `const ${source.slice(node.start, node.end)};`;
    for (const value of Object.values(node)) {
      if (Array.isArray(value)) value.forEach(walk);
      else if (value && typeof value === 'object') walk(value);
    }
  }
  walk(ast.instance);
  assert.ok(pathListener, 'App registers the real restoration listener');
  const selected = ['activateServerModContext', 'primeServerModState', 'switchInstance', 'showAddInstanceScreen', 'selectInstanceType', 'updateServerPath', 'hydrateServerState', 'loadServerSettingsForInstance'];
  if (pathListener.type === 'Identifier') selected.push(pathListener.name);
  const dependencies = {
    ...modStore, ...modApi, initialInstances: instances, coldStart,
    logger: { debug() {}, info() {}, warn() {}, error() {} },
    serverState: writable({ port: 25565, maxRam: '2G' }),
    refreshServerStatuses() { lifecycle.statusRefreshes += 1; }, storeCurrentInstance() {},
    autoStartInstancesIfNeeded() { lifecycle.autoStarts += 1; return autoStartGate.promise; },
    setTimeout(callback, delay) { setupTimers.push({ callback, delay }); },
    autoUpdateChecksEnabled: { getForPath: () => false }
  };
  delete dependencies.isLoading;
  const app = new Function(...Object.keys(dependencies), `
    let instances = coldStart ? [] : initialInstances, currentInstance = instances[0];
    let path = currentInstance?.path || '', instanceType = 'server', step = 'done', isLoading = false;
    let lastServerModContextPath = '', showInstanceSelector = false;
    let serverPathRestorationPending = true;
    let serverPathRestorationReady = !coldStart, pendingServerRestorationPath = '';
    ${selected.map(name => functions.get(name)).join('\n')}
    ${setupDeclaration}
    const jobs = new Set(), primes = [], activations = [];
    const originalActivate = activateServerModContext;
    activateServerModContext = (...args) => {
      activations.push(args[0]); return originalActivate(...args);
    };
    const originalPrime = primeServerModState;
    primeServerModState = (...args) => {
      primes.push(args[0]);
      const job = originalPrime(...args); jobs.add(job);
      job.finally(() => jobs.delete(job)); return job;
    };
    const originalSwitch = switchInstance;
    switchInstance = (...args) => {
      const job = originalSwitch(...args); jobs.add(job);
      job.finally(() => jobs.delete(job)); return job;
    };
    return {
      emitPath: ${source.slice(pathListener.start, pathListener.end)}, switchInstance,
      emitLegacySettings: ${settingsListener ? source.slice(settingsListener.start, settingsListener.end) : '() => {}'},
      boot: checkExistingSetup,
      showAddInstanceScreen, selectInstanceType, primes, activations,
      state: () => ({ currentInstance, path, instanceType, step }),
      setStep(value) { step = value; },
      async drain() { while (jobs.size) await Promise.all([...jobs]); }
    };
  `)(...Object.values(dependencies));
  emitPath = app.emitPath;
  t.after(async () => {
    for (const gates of [settingsGates, configGates, modsGates]) for (const gate of gates.values()) gate.resolve();
    instanceGate.resolve();
    autoStartGate.resolve();
    savedPathGate?.resolve();
    await app.drain();
    await flushMainEvents();
    for (const instance of instances) await modStore.waitForIgnoredUpdatesPersistence(instance.path);
    await modStore.activateIgnoredUpdatesServerPath('');
    for (const [key, present, value] of saved) {
      if (present) globalThis[key] = value;
      else delete globalThis[key];
    }
  });
  if (!coldStart) {
    instanceGate.resolve();
    await app.boot();
    await app.drain();
    await flushMainEvents();
    await modStore.waitForIgnoredUpdatesPersistence(a.path);
  }
  return {
    app, a, b, c, calls, disk, settingsGates, configGates, modsGates, instanceGate, autoStartGate,
    modStore, get, serverState: dependencies.serverState, globalPath: () => globalPath, flushMainEvents, lifecycle,
    runSetupTimer() {
      const timer = setupTimers.shift();
      assert.equal(timer?.delay, 100);
      timer.callback();
    },
    holdSavedPathRead() { savedPathGate = deferred(); return savedPathGate; },
    // initializeLastServer captures the persistent path, then emits it at 500ms.
    // Tests explicitly advance that scheduled callback after real setImmediate acks.
    scheduleStartupRestoration() {
      const capturedPath = globalPath;
      return { delayMs: 500, fire: () => emitPath(capturedPath) };
    }
  };
}

test('delayed saved-server restoration loads B mods and saves Ignore only to B', async t => {
  const h = await createApp(t);
  assert.deepEqual(h.get(h.modStore.installedMods), ['Fabric_API.jar']);
  await h.app.emitPath(h.b.path);
  await h.app.drain();
  await h.modStore.waitForIgnoredUpdatesPersistence(h.b.path);
  assert.equal(h.app.state().currentInstance.id, 'B');
  assert.equal(h.globalPath(), h.b.path, 'the global IPC path must follow the restored server');
  assert.deepEqual(h.get(h.modStore.installedMods), ['Fabric_API.jar', 'Sodium.jar', 'Lithium.jar']);
  assert.equal(h.get(h.modStore.serverConfig).version, '1.21.1');
  h.modStore.ignoreUpdate('Sodium.jar', 'new-version', '0.8.13');
  await h.modStore.waitForIgnoredUpdatesPersistence(h.b.path);
  assert.deepEqual(h.calls.filter(call => call.channel === 'save-ignored-mod-updates').map(call => call.args[0]), [h.b.path]);
  assert.deepEqual(h.disk.get(h.a.path), {});
  assert.deepEqual(h.disk.get(h.b.path)['Sodium.jar'], { ids: ['new-version'], vers: ['0.8.13'] });
});

test('late restoration cannot replace a server the user has already selected', async t => {
  const h = await createApp(t);
  await h.app.switchInstance(h.c);
  await h.app.drain();
  await h.app.emitPath(h.b.path);
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'C');
  assert.equal(h.globalPath(), h.c.path);
  assert.deepEqual(h.get(h.modStore.installedMods), ['Other.jar']);
  assert.equal(h.calls.some(call => call.channel === 'get-ignored-mod-updates' && call.args[0] === h.b.path), false);
  assert.deepEqual(h.app.activations, [h.a.path, h.c.path], 'late restoration must not reactivate the user-selected context');
  assert.equal(h.lifecycle.autoStarts, 1);
  assert.equal(h.lifecycle.statusRefreshes, 2, 'the user switch and startup each retain their status refresh');
});

test('starting setup during the startup settings read leaves setup open and still runs auto-start', async t => {
  const h = await createApp(t, { coldStart: true, savedServer: 'B' });
  const settings = deferred();
  h.settingsGates.set(h.b.path, settings);
  h.instanceGate.resolve();
  const boot = h.app.boot();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(h.app.state().currentInstance.id, 'B');
  h.app.showAddInstanceScreen();
  h.app.selectInstanceType('server');
  h.runSetupTimer();
  assert.equal(h.app.state().step, 'chooseFolder');
  settings.resolve();
  await boot;
  await h.app.drain();
  assert.equal(h.app.state().step, 'chooseFolder', 'the old startup continuation must not close setup');
  assert.deepEqual(h.app.activations, [], 'setup must not activate the old server context');
  assert.equal(h.lifecycle.autoStarts, 1);
  assert.equal(h.lifecycle.statusRefreshes, 1);
});

test('slow restored-server settings cannot overwrite or prime a newer selection', async t => {
  const h = await createApp(t);
  const gate = deferred();
  h.settingsGates.set(h.b.path, gate);
  const restoration = h.app.emitPath(h.b.path);
  assert.ok(h.calls.some(call => call.channel === 'get-settings' && call.args[0].serverPath === h.b.path), 'restoration uses the canonical settings read');
  await h.app.switchInstance(h.c);
  gate.resolve();
  await restoration;
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'C');
  assert.equal(h.get(h.serverState).port, 25002);
  assert.deepEqual(h.get(h.modStore.installedMods), ['Other.jar']);
  assert.equal(h.app.primes.includes(h.b.path), false, 'obsolete selection must not launch a fresh shared-store load');
});

test('unknown path and registration echoes cannot change the selected context', async t => {
  const h = await createApp(t);
  await h.app.emitPath('C:\\not-registered');
  assert.equal(h.app.state().path, h.a.path);
  h.app.setStep('registering');
  await h.app.emitPath(h.b.path);
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'A');
  assert.equal(h.app.state().step, 'registering');
});

test('opening instance setup consumes startup restoration and duplicate echoes are inert', async t => {
  const h = await createApp(t);
  h.app.showAddInstanceScreen();
  await h.app.emitPath(h.b.path);
  assert.equal(h.app.state().currentInstance.id, 'A');
  await h.app.switchInstance(h.b);
  await h.app.drain();
  const primeCount = h.app.primes.length;
  await h.app.emitPath(h.b.path);
  await h.app.drain();
  assert.equal(h.app.primes.length, primeCount);
});

test('saved path received before the registry loads is restored once its instance is known', async t => {
  const h = await createApp(t, { coldStart: true });
  const boot = h.app.boot();
  await h.app.emitPath(h.b.path);
  assert.equal(h.app.state().currentInstance, undefined);
  h.instanceGate.resolve();
  await boot;
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'B');
  assert.equal(h.globalPath(), h.b.path);
  assert.deepEqual(h.get(h.modStore.installedMods), ['Fabric_API.jar', 'Sodium.jar', 'Lithium.jar']);
});

test('an early unregistered folder echo is never activated after the registry loads', async t => {
  const h = await createApp(t, { coldStart: true });
  const boot = h.app.boot();
  await h.app.emitPath('C:\\unregistered-folder-picker-result');
  h.instanceGate.resolve();
  await boot;
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'A');
  assert.equal(h.globalPath(), h.a.path);
  assert.equal(h.calls.some(call => call.args[0] === 'C:\\unregistered-folder-picker-result'), false);
});

test('a user selection during startup cancels the queued saved path', async t => {
  const h = await createApp(t, { coldStart: true });
  const settings = deferred();
  h.settingsGates.set(h.b.path, settings);
  const boot = h.app.boot();
  await h.app.emitPath(h.b.path);
  h.instanceGate.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(h.app.state().currentInstance.id, 'B');
  await h.app.switchInstance(h.c);
  await h.app.drain();
  settings.resolve();
  await boot;
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'C');
  assert.equal(h.globalPath(), h.c.path);
  assert.equal(h.get(h.serverState).port, 25002);
  assert.deepEqual(h.get(h.modStore.installedMods), ['Other.jar']);
  assert.equal(h.calls.some(call => call.channel === 'get-ignored-mod-updates' && call.args[0] === h.b.path), false);
  assert.deepEqual(h.app.activations, [h.c.path], 'startup must not reactivate the user-selected context');
  assert.equal(h.lifecycle.autoStarts, 1);
  assert.equal(h.lifecycle.statusRefreshes, 2, 'the user switch and startup each retain their status refresh');
});

test('a legacy settings echo carries no authority to overwrite the selected server settings', async t => {
  const h = await createApp(t);
  await h.app.switchInstance(h.c);
  h.app.emitLegacySettings({ port: 25001, maxRam: '1G' });
  assert.equal(h.get(h.serverState).port, 25002);
});

test('late initial priming cannot cancel the restored server mod load', async t => {
  const h = await createApp(t, { coldStart: true });
  const oldConfig = deferred();
  const currentMods = deferred();
  h.configGates.set(h.a.path, oldConfig);
  h.modsGates.set(h.b.path, currentMods);
  const boot = h.app.boot();
  h.instanceGate.resolve();
  await boot;
  await h.app.emitPath(h.b.path);
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(h.calls.some(call => call.channel === 'list-mods' && call.args[0] === h.b.path));
  oldConfig.resolve();
  await new Promise(resolve => setImmediate(resolve));
  currentMods.resolve();
  await h.app.drain();
  assert.deepEqual(h.get(h.modStore.installedMods), ['Fabric_API.jar', 'Sodium.jar', 'Lithium.jar']);
  assert.equal(h.calls.some(call => call.channel === 'list-mods' && call.args[0] === h.a.path), false);
});

test('startup acknowledgements cannot consume the main process saved-server restoration', async t => {
  const h = await createApp(t, { coldStart: true, savedServer: 'B' });
  const startup = h.scheduleStartupRestoration();
  assert.equal(startup.delayMs, 500);
  h.instanceGate.resolve();
  await h.app.boot();
  await h.app.drain();
  await h.flushMainEvents();
  await startup.fire();
  await h.app.drain();
  await h.flushMainEvents();
  assert.equal(h.app.state().currentInstance.id, 'B');
  assert.equal(h.globalPath(), h.b.path);
  assert.equal(h.calls.some(call => call.channel === 'set-server-path' && call.args[0] === h.a.path), false);
});

test('startup preserves saved B before main has captured its delayed restoration path', async t => {
  const h = await createApp(t, { coldStart: true, savedServer: 'B' });
  h.instanceGate.resolve();
  await h.app.boot();
  await h.app.drain();
  await h.flushMainEvents();
  assert.equal(h.globalPath(), h.b.path, 'startup must never persist provisional sidebar-first A');
  const startup = h.scheduleStartupRestoration();
  await startup.fire();
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'B');
});

test('an early saved B event survives initialization before management auto-start completes', async t => {
  const h = await createApp(t, { coldStart: true, savedServer: 'B', holdAutoStart: true });
  const boot = h.app.boot();
  await h.app.emitPath(h.b.path);
  h.instanceGate.resolve();
  await new Promise(resolve => setImmediate(resolve));
  await h.flushMainEvents();
  h.autoStartGate.resolve();
  await boot;
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'B');
  assert.equal(h.globalPath(), h.b.path);
});

test('an explicit C selection wins while the authoritative saved-path read is pending', async t => {
  const h = await createApp(t, { coldStart: true, savedServer: 'B' });
  const savedPath = h.holdSavedPathRead();
  const startup = h.scheduleStartupRestoration();
  const boot = h.app.boot();
  h.instanceGate.resolve();
  await new Promise(resolve => setImmediate(resolve));
  assert.ok(h.calls.some(call => call.channel === 'get-last-server-path'), 'startup reads the authoritative preload path');
  await h.app.switchInstance(h.c);
  await h.flushMainEvents();
  savedPath.resolve();
  await boot;
  await startup.fire();
  await h.app.drain();
  assert.equal(h.app.state().currentInstance.id, 'C');
  assert.equal(h.globalPath(), h.c.path);
  assert.deepEqual(h.get(h.modStore.installedMods), ['Other.jar']);
  assert.equal(h.calls.some(call => call.channel === 'set-server-path' && call.args[0] !== h.c.path), false);
});
