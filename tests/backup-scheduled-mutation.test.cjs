const assert = require('node:assert/strict');
const { AsyncResource } = require('node:async_hooks');
const fs = require('node:fs');
const Module = require('node:module');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');
const AdmZip = require('adm-zip');

// Only process/UI boundaries are replaced. Timers retain the real ambient
// async context; backup creation, IPC policy, coordinator and config writes run.
const store = new Map();
const logs = [];
const notifications = [];
const logger = Object.fromEntries(['debug', 'info', 'warn', 'error'].map(level =>
  [level, (message, details) => logs.push({ level, message, details })]));
const stubs = new Map([
  ['app-store.cjs', { get: key => store.get(key), set: (key, value) => store.set(key, value) }],
  ['logger-handlers.cjs', { getLoggerHandlers: () => logger }],
  ['safe-send.cjs', { safeSend: (channel, payload) => notifications.push({ channel, payload }) }],
  ['server-manager.cjs', {
    getServerState: () => ({ isRunning: false, status: 'Stopped' }),
    sendServerCommand() { assert.fail('a stopped fixture must not receive server commands'); }
  }]
]);
const originalLoad = Module._load;
Module._load = function loadBoundaries(request, parent, isMain) {
  return stubs.get(path.posix.basename(request)) || originalLoad(request, parent, isMain);
};
test.after(() => { Module._load = originalLoad; });

const backupHandlers = require('../electron/ipc/backup-handlers.cjs');
const backupService = require('../electron/services/backup-service.cjs');
const { ServerMutationCoordinator } = require('../electron/services/server-mutation-coordinator.cjs');
const { createServerMutationPolicy, runInWriteLane } = require('../electron/services/server-mutation-policy.cjs');
const context = require('../electron/services/server-mutation-context.cjs');
const { configureServerConfigDurableFsFactory, updateServerConfig } = require('../electron/utils/config-manager.cjs');
const { createDurableFs } = require('../electron/utils/durable-fs.cjs');
const { createInstanceConfigFsFactory } = require('../electron/utils/instance-config-fs.cjs');
const { ModpackStateRepository } = require('../electron/services/modpacks/state/modpack-state-repository.cjs');

let sequence = 0;
const strictFactory = roots => createDurableFs({
    fsApi: fs, allowedRoots: [...roots], tempNameFactory: () => `scheduled-backup-${++sequence}`,
    durableClient: {
      moveWriteThrough: (source, target) => fs.renameSync(source, target),
      replaceFileWriteThrough: (source, target) => fs.renameSync(source, target),
      flushDirectory() {}
    }
  });
const configFsFactory = createInstanceConfigFsFactory({ strictFactory });
configureServerConfigDurableFsFactory(configFsFactory);
const coordinator = new ServerMutationCoordinator({ durableFsFactory: configFsFactory, ordinaryWaitTimeoutMs: 0 });
coordinator.completeStartupRecovery([]);
context.installServerMutationCoordinator(coordinator);

function fixture(t, { parentAlias = false, managed = false } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'minecraft-core-scheduled-backup-'));
  t.after(() => {
    backupHandlers.clearBackupIntervals();
    assert.ok(root.startsWith(path.join(os.tmpdir(), 'minecraft-core-scheduled-backup-')));
    fs.rmSync(root, { recursive: true, force: true });
  });
  const physicalPath = path.join(root, 'physical', 'server');
  fs.mkdirSync(path.join(physicalPath, 'world'), { recursive: true });
  if (parentAlias) fs.symlinkSync(path.join(root, 'physical'), path.join(root, 'alias'), process.platform === 'win32' ? 'junction' : 'dir');
  const serverPath = parentAlias ? path.join(root, 'alias', 'server') : physicalPath;
  fs.mkdirSync(path.join(serverPath, 'backups'));
  fs.writeFileSync(path.join(serverPath, 'world', 'level.dat'), 'preserved test world');
  const configPath = path.join(serverPath, '.minecraft-core.json');
  fs.writeFileSync(configPath, JSON.stringify({ port: 25576, maxRam: 3, contentRevision: 4 }));
  if (managed) {
    const repository = new ModpackStateRepository({ durableFs: strictFactory([root]) });
    repository.writeCandidate(serverPath, {
      schemaVersion: 1, modpackManaged: true,
      source: { provider: 'github', repositoryId: '123', releaseId: '456', githubOwner: 'Pack-Team', githubRepo: 'Pack',
        version: 'v2', title: 'Pack', selectedAssetIds: ['10'], artifactSetDigest: 'a'.repeat(64) },
      runtime: { minecraftVersion: '1.21.1', loaderFamily: 'fabric', loaderVersion: '0.19.5', javaMajor: 21, os: 'win32', architecture: 'x64' },
      selectedOptionalFiles: [], installedAt: '2026-11-01T00:00:00.000Z', contentRevision: 4,
      manifest: { schemaVersion: 1, installationId: 'scheduled-install', entries: [] }
    });
  }
  const instance = { id: `scheduled-server-${++sequence}`, type: 'server', path: serverPath };
  store.clear();
  store.set('instances', [instance]);
  logs.length = 0;
  notifications.length = 0;
  const timers = [];
  const realSetTimeout = global.setTimeout;
  const realClearTimeout = global.clearTimeout;
  t.mock.method(global, 'setTimeout', (callback, delay, ...args) => {
    // Archiver uses zero-delay timers internally; only the delayed scheduler
    // boundaries are controlled, so stream creation still runs normally.
    if (delay < 1000) return realSetTimeout(callback, delay, ...args);
    const timer = {
      delay, lease: context.getCurrentServerMutationLease(),
      fire: AsyncResource.bind(() => { timer.fired = true; return callback(...args); }),
      unref() { return this; }
    };
    timers.push(timer);
    return timer;
  });
  t.mock.method(global, 'clearTimeout', timer => {
    if (timers.includes(timer)) timer.cancelled = true;
    else realClearTimeout(timer);
  });
  const handlers = backupHandlers.createBackupHandlers();
  const policy = createServerMutationPolicy({ coordinator, getInstances: () => store.get('instances') });
  const configure = policy.wrapHandler('backups:configure-automation', handlers['backups:configure-automation']);
  const settings = { enabled: true, frequency: 'daily', type: 'world', retentionCount: 5,
    runOnLaunch: false, hour: 3, minute: 0, day: 0, serverPath };
  return {
    serverPath, configPath, instance, timers, settings,
    selector: { instanceId: instance.id, serverPath },
    readConfig: () => JSON.parse(fs.readFileSync(configPath, 'utf8')),
    configure: patch => configure({ sender: { id: 1 } }, { ...settings, ...patch })
  };
}

function assertCompleted(f, trigger, priorRevision, completedRuns = 1) {
  const failure = logs.find(entry => /(?:Scheduled|App-launch) backup failed:/.test(entry.message));
  assert.equal(failure, undefined, failure?.message);
  const config = f.readConfig();
  assert.ok(Number.isFinite(Date.parse(config.backupAutomation.lastRun)), 'successful archive publishes lastRun');
  assert.equal(config.contentRevision, priorRevision + 1, 'fresh metadata publication advances revision once');
  assert.deepEqual([config.port, config.maxRam], [25576, 3]);
  const names = fs.readdirSync(path.join(f.serverPath, 'backups')).filter(name => name.endsWith('.zip'));
  // Two quick runs can share the existing second-resolution archive name.
  assert.ok(names.length >= 1 && names.length <= completedRuns);
  const archive = new AdmZip(path.join(f.serverPath, 'backups', names[0]));
  assert.equal(archive.readAsText('world/level.dat'), 'preserved test world');
  const metadata = JSON.parse(fs.readFileSync(path.join(f.serverPath, 'backups', names[0].replace(/\.zip$/, '.json'))));
  assert.equal(metadata.trigger, trigger);
  assert.equal(metadata.status, 'complete');
  assert.ok(notifications.some(entry => entry.channel === 'backup-notification' && entry.payload.success === true));
}

test('IPC-configured timer completes after its configure mutation lease is released', async t => {
  const f = fixture(t);
  assert.equal((await f.configure()).success, true);
  assert.equal(f.timers.length, 1);
  const timer = f.timers[0];
  assert.equal(coordinator.isLiveLease(timer.lease), false);
  assert.throws(() => timer.lease.markDirty(), { code: 'INVALID_REQUEST' });
  const priorRevision = f.readConfig().contentRevision;
  await timer.fire();
  assertCompleted(f, 'auto', priorRevision);
  assert.equal(f.timers.length, 2, 'successful scheduled backup arms its next timer');
  assert.ok(f.timers[1].delay > 0);
  assert.equal(coordinator.isLiveLease(f.timers[1].lease), false);
  await f.timers[1].fire();
  assertCompleted(f, 'auto', priorRevision + 1, 2);
  assert.equal(f.timers.length, 3, 'the subsequent timer also completes with fresh authority');
});

test('app-launch timer completes after the ordinary context that initialized it is released', async t => {
  const f = fixture(t);
  assert.equal((await f.configure({ enabled: false, runOnLaunch: true })).success, true);
  await coordinator.runMutation(f.selector, {
    operation: 'initialize-backups', operationId: `initialize-${++sequence}`,
    revisionMode: 'auto', quiesce: null, ordinary: true
  }, () => backupHandlers.loadBackupManager());
  assert.equal(f.timers.length, 1);
  const timer = f.timers[0];
  assert.equal(timer.delay, 3000);
  assert.equal(coordinator.isLiveLease(timer.lease), false);
  const priorRevision = f.readConfig().contentRevision;
  await timer.fire();
  assertCompleted(f, 'app-launch', priorRevision);
  assert.equal(f.timers.length, 1, 'app-launch remains one shot when scheduled backups are disabled');
});

async function prepareTimer(f, trigger, { lifecycle = false } = {}) {
  await f.configure({ enabled: trigger === 'auto', runOnLaunch: trigger === 'app-launch' });
  if (trigger === 'app-launch') {
    await coordinator.runMutation({ ...f.selector, instanceId: coordinator.pathBinding(f.serverPath).instanceId }, {
      operation: 'initialize-backups', operationId: `initialize-${++sequence}`,
      revisionMode: 'auto', quiesce: null, ...(lifecycle ? {} : { ordinary: true })
    }, () => backupHandlers.loadBackupManager());
  }
  return f.timers[0];
}

function assertNoBackupWrite(f, before) {
  assert.equal(fs.readFileSync(f.configPath, 'utf8'), before);
  assert.deepEqual(fs.readdirSync(path.join(f.serverPath, 'backups')), []);
  assert.equal(notifications.some(entry => entry.channel === 'backup-notification' && entry.payload.success), false);
}

async function bindSharedClient(f) {
  const client = { id: `client-${f.instance.id}`, type: 'client', path: f.serverPath };
  store.set('instances', [client, f.instance]);
  await coordinator.runMutation({ instanceId: client.id, serverPath: f.serverPath }, {
    operation: 'client-settings', operationId: `client-binding-${++sequence}`,
    revisionMode: 'none', quiesce: null, ordinary: true
  }, () => {});
  return client;
}

for (const trigger of ['auto', 'app-launch']) {
  test(`${trigger} preserves an existing canonical client binding for a shared server folder`, async t => {
    const f = fixture(t);
    const client = await bindSharedClient(f);
    const timer = await prepareTimer(f, trigger);
    const priorRevision = f.readConfig().contentRevision;
    await timer.fire();
    assertCompleted(f, trigger, priorRevision);
    assert.equal(coordinator.pathBinding(f.serverPath).instanceId, client.id);
  });

  for (const managed of [false, true]) {
    test(`${trigger} settles once after ${managed ? 'strict' : 'legacy advisory'} revision publication failure`, async t => {
      const f = fixture(t, { managed });
      const timer = await prepareTimer(f, trigger);
      const revision = f.readConfig().contentRevision;
      const originalBump = coordinator.bumpContentRevision;
      t.mock.method(coordinator, 'bumpContentRevision', (serverPath, options) => {
        if (options.operationId.startsWith('automated-backup-')) throw new Error('injected revision publication failure');
        return originalBump(serverPath, options);
      });
      await timer.fire();
      const outcomes = notifications.filter(entry => entry.channel === 'backup-notification').map(entry => entry.payload.success);
      assert.deepEqual(outcomes, [!managed]);
      assert.equal(f.timers.filter(value => !value.fired && !value.cancelled).length, trigger === 'auto' ? 1 : 0);
      assert.ok(f.readConfig().backupAutomation.lastRun, 'metadata was published before the revision fault');
      assert.equal(f.readConfig().contentRevision, revision);
    });
  }

  test(`${trigger} retains legacy parent-junction config writer support`, async t => {
    const f = fixture(t, { parentAlias: true });
    const timer = await prepareTimer(f, trigger);
    const priorRevision = f.readConfig().contentRevision;
    await timer.fire();
    assertCompleted(f, trigger, priorRevision);
    assert.equal(fs.lstatSync(path.dirname(f.serverPath)).isSymbolicLink(), true);
  });

  for (const change of ['settings', 'registration']) {
    test(`${trigger} rechecks ${change} after waiting for the backups metadata lane`, async t => {
      const f = fixture(t);
      const timer = await prepareTimer(f, trigger);
      let ready;
      let release;
      const admitted = new Promise(resolve => { ready = resolve; });
      const gate = new Promise(resolve => { release = resolve; });
      const held = coordinator.runMutation(f.selector, {
        operation: 'configure-backups', operationId: `configure-wait-${++sequence}`,
        revisionMode: 'auto', quiesce: null, ordinary: true
      }, lease => runInWriteLane(coordinator, 'backups-meta', lease.serverPath, async () => {
        ready();
        await gate;
        if (change === 'settings') {
          updateServerConfig(f.serverPath, { backupAutomation: { ...f.readConfig().backupAutomation, retentionCount: 11, hour: 8 } });
        } else store.set('instances', []);
      }));
      await admitted;
      const before = fs.readFileSync(f.configPath, 'utf8');
      const firing = timer.fire();
      await new Promise(resolve => setImmediate(resolve));
      const waitedForLane = f.timers.some(value => value.delay === 60_000);
      release();
      await held;
      await firing;
      assert.ok(waitedForLane, 'backup is waiting on the real shared lane');
      if (change === 'settings') {
        const config = f.readConfig();
        assert.ok(config.backupAutomation.lastRun);
        assert.equal(config.backupAutomation.retentionCount, 11);
        assert.equal(config.backupAutomation.hour, 8);
      } else assertNoBackupWrite(f, before);
    });
  }

  for (const barrier of ['lifecycle', 'recovery']) {
    test(`${trigger} refuses ${barrier} before archive, retention or settings writes`, async t => {
      const f = fixture(t);
      const timer = await prepareTimer(f, trigger);
      const before = fs.readFileSync(f.configPath, 'utf8');
      let release;
      let held;
      if (barrier === 'recovery') {
        coordinator.beginStartupRecovery();
        coordinator.installRecoveryBlocks([{ selector: f.selector, operationId: `recovery-${++sequence}` }]);
        coordinator.completeStartupRecovery([{ selector: f.selector, resolved: false }]);
      } else {
        let admitted;
        const ready = new Promise(resolve => { admitted = resolve; });
        const waiting = new Promise(resolve => { release = resolve; });
        held = coordinator.runMutation(f.selector, {
          operation: 'update-managed', operationId: `managed-${++sequence}`, revisionMode: 'none', quiesce: null
        }, () => { admitted(); return waiting; });
        await ready;
      }
      try {
        await timer.fire();
        assertNoBackupWrite(f, before);
        const failure = notifications.find(entry => entry.channel === 'backup-notification' && entry.payload.success === false);
        assert.ok(failure, 'refusal remains visible to the user');
      } finally {
        if (held) { release(); await held; }
        else {
          coordinator.beginStartupRecovery();
          coordinator.completeStartupRecovery([{ selector: f.selector, resolved: true }]);
        }
      }
    });
  }

  test(`${trigger} reads latest settings and preserves unrelated configuration`, async t => {
    const f = fixture(t);
    const timer = await prepareTimer(f, trigger);
    await f.configure({ enabled: trigger === 'auto', runOnLaunch: trigger === 'app-launch', retentionCount: 9, hour: 7 });
    const before = f.readConfig();
    await timer.fire();
    assertCompleted(f, trigger, before.contentRevision);
    assert.equal(f.readConfig().backupAutomation.retentionCount, 9);
    assert.equal(f.readConfig().backupAutomation.hour, 7);
  });

  test(`${trigger} does not run after its current option is disabled`, async t => {
    const f = fixture(t);
    const timer = await prepareTimer(f, trigger);
    await f.configure({ enabled: false, runOnLaunch: false });
    const before = fs.readFileSync(f.configPath, 'utf8');
    await timer.fire();
    assertNoBackupWrite(f, before);
    assert.equal(notifications.filter(entry => entry.channel === 'backup-notification').length, 0);
  });

  for (const change of ['removed', 'replaced', 'moved']) {
    test(`${trigger} never redirects an armed timer after its registration is ${change}`, async t => {
      const f = fixture(t);
      const timer = await prepareTimer(f, trigger);
      const before = fs.readFileSync(f.configPath, 'utf8');
      store.set('instances', change === 'removed' ? [] : [{ ...f.instance,
        ...(change === 'replaced' ? { id: `${f.instance.id}-replacement` } : { path: path.join(f.serverPath, 'different') })
      }]);
      await timer.fire();
      assertNoBackupWrite(f, before);
    });
    test(`${trigger} rejects a ${change} server registration even when its canonical client remains`, async t => {
      const f = fixture(t);
      const client = await bindSharedClient(f);
      const timer = await prepareTimer(f, trigger);
      const before = fs.readFileSync(f.configPath, 'utf8');
      store.set('instances', [client, ...(change === 'removed' ? [] : [{ ...f.instance,
        ...(change === 'replaced' ? { id: `${f.instance.id}-replacement` } : { path: path.join(f.serverPath, 'different') })
      }])]);
      await timer.fire();
      assertNoBackupWrite(f, before);
      assert.equal(coordinator.pathBinding(f.serverPath).instanceId, client.id);
    });
  }
}

test('released lifecycle authority is not discarded to admit an app-launch backup', async t => {
  const f = fixture(t);
  const timer = await prepareTimer(f, 'app-launch', { lifecycle: true });
  const before = fs.readFileSync(f.configPath, 'utf8');
  await timer.fire();
  assertNoBackupWrite(f, before);
  assert.ok(logs.some(entry => entry.message === 'App-launch backup failed: The server mutation request is invalid'));
});

test('foreign mutation authority is not discarded to admit an app-launch backup', async t => {
  const f = fixture(t);
  await f.configure({ enabled: false, runOnLaunch: true });
  const foreign = new ServerMutationCoordinator({ durableFsFactory: configFsFactory });
  foreign.completeStartupRecovery([]);
  await foreign.runMutation(f.selector, {
    operation: 'initialize-backups', operationId: `foreign-${++sequence}`,
    revisionMode: 'auto', quiesce: null, ordinary: true
  }, () => backupHandlers.loadBackupManager());
  const before = fs.readFileSync(f.configPath, 'utf8');
  await f.timers[0].fire();
  assertNoBackupWrite(f, before);
  assert.ok(logs.some(entry => entry.message === 'App-launch backup failed: The server mutation request is invalid'));
});

for (const succeeds of [true, false]) {
  for (const change of ['replace', 'disable', 'shutdown']) {
    test(`an in-flight scheduled ${succeeds ? 'success' : 'failure'} cannot rearm after ${change}`, async t => {
      const f = fixture(t);
      const timer = await prepareTimer(f, 'auto');
      const before = f.readConfig();
      let entered;
      let release;
      const started = new Promise(resolve => { entered = resolve; });
      const gate = new Promise(resolve => { release = resolve; });
      const createBackup = backupService.safeCreateBackup;
      t.mock.method(backupService, 'safeCreateBackup', async request => {
        entered();
        await gate;
        if (!succeeds) throw new Error('injected archive failure');
        return createBackup(request);
      });
      const firing = timer.fire();
      await started;
      const changing = change === 'shutdown'
        ? Promise.resolve(backupHandlers.clearBackupIntervals())
        : f.configure({ enabled: change === 'replace', hour: 8, retentionCount: 11 });
      await new Promise(resolve => setImmediate(resolve));
      const queued = f.timers.some(value => value.delay === 60_000 && !value.cancelled);
      release();
      const [, configuration] = await Promise.all([firing, changing]);
      if (change !== 'shutdown') {
        assert.ok(queued, 'the real configure handler waits behind the in-flight backup lane');
        assert.equal(configuration.success, true);
      }
      const after = f.readConfig();
      assert.deepEqual([after.port, after.maxRam], [before.port, before.maxRam]);
      assert.equal(after.contentRevision, before.contentRevision + Number(succeeds) + Number(change !== 'shutdown'));
      if (succeeds) assert.ok(Number.isFinite(Date.parse(after.backupAutomation.lastRun)));
      else assert.equal(after.backupAutomation.lastRun, before.backupAutomation.lastRun);
      if (change !== 'shutdown') {
        assert.equal(after.backupAutomation.hour, 8);
        assert.equal(after.backupAutomation.retentionCount, 11);
        assert.equal(after.backupAutomation.enabled, change === 'replace');
      }
      assert.deepEqual(notifications.filter(value => value.channel === 'backup-notification').map(value => value.payload.success), [succeeds]);
      assert.equal(f.timers.filter(value => !value.fired && !value.cancelled).length, change === 'replace' ? 1 : 0,
        'the old completion must not replace or duplicate the newer scheduler');
    });
  }
}
