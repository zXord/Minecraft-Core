'use strict';

// Install on a server whose modpack management was detached. Detach keeps the
// manifest it recorded and sets modpackManaged false, so the Modpack tab's
// Install reviews the server as one Minecraft Core does not manage: every file
// already in the folder is the owner's, and the files the detached pack left
// behind are kept as the owner's add-ons. Start must run exactly that reviewed
// plan through the production runtime and the server-directory transaction:
// on a stopped server, on a running one that Start stops (the server saves its
// world as it stops) and starts again, and when the same pack is installed
// again over the files it left behind. A server Minecraft Core never managed,
// as every v26.6.1 server is, keeps the same behavior throughout.

const assert = require('node:assert/strict');
const crypto = require('node:crypto');
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const test = require('node:test');

const { fixtureAuthority, fixtureDurableFs, fixtureRecovery, fixtureRegistry } = require('./runtime-authority-fixture.cjs');
const { LIST_LINE, levelAutosave, runningServerFs } = require('./running-server-fs-fixture.cjs');
const {
  ProductionMutationRuntime,
  scanCandidateManifest
} = require('../../electron/services/modpack-lifecycle/production-mutation-runtime.cjs');
const { createArtifactSetPlan, finalizeVerifiedArtifactSet } = require('../../electron/services/modpacks/contracts.cjs');
const { planOwnership } = require('../../electron/services/modpacks/planning/ownership-planner.cjs');
const { scanManifest } = require('../../electron/services/modpacks/planning/production-candidate-preparer.cjs');
const { ProductionPlanningAdapter } = require('../../electron/services/modpacks/planning/production-planning-adapter.cjs');
const { assertPlanStillValid } = require('../../electron/services/modpacks/planning/preflight-planner.cjs');
const { createProductionServerSnapshot } = require('../../electron/services/modpacks/planning/production-server-snapshot.cjs');
const { ModpackStateRepository } = require('../../electron/services/modpacks/state/modpack-state-repository.cjs');

const NOW = '2026-10-31T06:00:00.000Z';
const INSTANCE_ID = 'server-detached';
const RUNTIME = Object.freeze({
  minecraftVersion: '1.21.1', loaderFamily: 'fabric', loaderVersion: '0.16.10',
  javaMajor: 21, os: 'win32', architecture: 'x64'
});
const NO_REPARSE = Object.freeze({ async isReparsePoint() { return false; } });
const SHA512 = 'b'.repeat(128);

// The pack the server ran before management was detached.
const OLD_PACK = Object.freeze({
  provider: 'modrinth', projectId: 'project-one', versionId: 'version-one', version: '1.0.0', title: 'Project One',
  files: Object.freeze({
    'config/old.json': '{"old":true}\n',
    'mods/old.jar': 'old pack mod',
    'pack-notes.txt': 'Old pack notes\n'
  })
});
// The pack the owner installs now.
const NEW_PACK = Object.freeze({
  provider: 'modrinth', projectId: 'project-two', versionId: 'version-two', version: '2.0.0', title: 'Project Two',
  files: Object.freeze({ 'mods/new.jar': 'new pack mod' })
});
// What the exact runtime preparation writes: the Fabric launcher and loader
// library, and Java. The earlier managed install wrote the same bytes.
const RUNTIME_FILES = Object.freeze({
  'fabric-server-launch.jar': 'fabric launcher bytes',
  'libraries/net/fabricmc/fabric-loader/0.16.10/fabric-loader-0.16.10.jar': 'fabric loader bytes'
});
const JAVA_FILE = 'java/bin/java.exe';
// What playing on the server left in the folder.
const SERVER_FILES = Object.freeze({
  'logs/latest.log': '[12:00:09] [Server thread/INFO]: Done (8.917s)! For help, type "help"\n',
  'server.properties': '#Minecraft server properties\nmotd=Detached\n',
  'usercache.json': '[]',
  'world/level.dat': 'level at detach',
  'world/level.dat_old': 'level before',
  'world/region/r.0.0.mca': 'region bytes',
  'world/session.lock': '☃'
});

const sha256 = bytes => crypto.createHash('sha256').update(bytes).digest('hex');

function writeFiles(root, files) {
  for (const [relative, bytes] of Object.entries(files)) {
    const filePath = path.join(root, ...relative.split('/'));
    fs.mkdirSync(path.dirname(filePath), { recursive: true });
    fs.writeFileSync(filePath, bytes);
  }
}

// Every server file by path with its SHA-256, without Minecraft Core's own state
// and the restore points Start saves in backups.
function tree(root) {
  const result = {};
  (function visit(directory, prefix) {
    for (const entry of fs.readdirSync(directory, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name, 'en-US'))) {
      if (!prefix && ['.minecraft-core-state', '.minecraft-core.json', 'backups'].includes(entry.name)) continue;
      const relative = prefix ? `${prefix}/${entry.name}` : entry.name;
      const absolute = path.join(directory, entry.name);
      if (entry.isDirectory()) visit(absolute, relative);
      else result[relative] = sha256(fs.readFileSync(absolute));
    }
  })(root, '');
  return result;
}

function read(root, relative) {
  return fs.readFileSync(path.join(root, ...relative.split('/')), 'utf8');
}

// A server folder Minecraft Core runs: the files play left behind, the exact
// runtime and the files of the old pack. `shape` is what Minecraft Core
// recorded: 'managed' installed the old pack as a managed modpack, 'detached'
// then detached it through the real state repository (management stops, the
// manifest is kept), and 'never-managed' records nothing, as on every v26.6.1
// server, which has only its server settings file. `pack` is the pack the
// owner installs now, in the reviewed template.
async function serverFixture(t, { shape = 'detached', pack = OLD_PACK, seededWorld = false, targetRuntime = RUNTIME } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'minecraft-core-detached-adoption-'));
  t.after(() => fs.rmSync(root, { recursive: true, force: true, maxRetries: 10, retryDelay: 100 }));
  const serverPath = path.join(root, 'Server');
  writeFiles(serverPath, { ...SERVER_FILES, ...RUNTIME_FILES, [JAVA_FILE]: 'trusted java', ...OLD_PACK.files });
  const stateRepository = new ModpackStateRepository({
    fsApi: fs, durableFs: fixtureDurableFs(root), clock: () => new Date(NOW)
  });
  if (shape === 'never-managed' || shape === 'plain-files-only') {
    fs.writeFileSync(path.join(serverPath, '.minecraft-core.json'), `${JSON.stringify({ port: 25565, maxRam: 4 }, null, 2)}\n`);
    if (shape === 'plain-files-only') stateRepository.recordFilesOnlyCandidate(serverPath, {
      operationId: 'job-import', timestamp: NOW, contentRevision: 1,
      source: { provider: OLD_PACK.provider, projectId: OLD_PACK.projectId, versionId: OLD_PACK.versionId, version: OLD_PACK.version, title: OLD_PACK.title },
      provenance: { classification: 'files-only', inspectionFingerprint: 'a'.repeat(64) }
    });
  } else {
    // The earlier install recorded the pack's files, its runtime, and every
    // other file in the folder (the world included) as the owner's. A pack that
    // seeded its world shipped world/level.dat, recorded as its seeded file.
    const installedPack = seededWorld
      ? { ...OLD_PACK.files, 'world/level.dat': SERVER_FILES['world/level.dat'] }
      : OLD_PACK.files;
    const manifest = await scanCandidateManifest({
      candidatePath: serverPath,
      installationId: 'installation-old',
      incomingManifest: {
        schemaVersion: 1,
        installationId: 'installation-old',
        entries: Object.entries(installedPack).sort(([left], [right]) => left.localeCompare(right, 'en-US')).map(([key, bytes]) => ({
          path: key, pathKey: key, origin: 'pack', managementPolicy: 'replaceable-managed',
          role: key.startsWith('mods/') ? 'mod' : key.startsWith('world/') ? 'world' : 'configuration',
          installedHash: sha256(bytes), size: String(Buffer.byteLength(bytes)), priorBaseline: null
        }))
      },
      runtimePathKeys: new Set([...Object.keys(RUNTIME_FILES), JAVA_FILE, 'server.properties']),
      worldDirectories: ['world', 'world_nether', 'world_the_end'],
      reparseInspector: NO_REPARSE
    });
    stateRepository.writeCandidate(serverPath, {
      schemaVersion: 1, modpackManaged: true,
      source: { provider: OLD_PACK.provider, projectId: OLD_PACK.projectId, versionId: OLD_PACK.versionId, version: OLD_PACK.version, title: OLD_PACK.title },
      runtime: RUNTIME, selectedOptionalFiles: [], installedAt: '2026-10-01T00:00:00.000Z', contentRevision: 1, manifest
    });
    if (shape === 'detached') {
      stateRepository.detachCandidate(serverPath, { operationId: 'job-detach', timestamp: '2026-10-15T00:00:00.000Z', contentRevision: 2 });
    }
    if (shape === 'uninstalled' || shape === 'files-only') stateRepository.uninstallCandidate(serverPath, {
      operationId: 'job-uninstall', timestamp: NOW, contentRevision: 2, removePathKeys: [],
      confirmation: { unchangedManagedRemovalCount: '0', preservedCategories: [],
        possibleNonRunnable: shape === 'files-only', instanceRetained: true, worldsRetained: true }
    });
  }
  const templatePath = path.join(root, 'template');
  writeFiles(templatePath, pack.files);
  return {
    root, serverPath, stateRepository, templatePath, pack, shape, targetRuntime, running: false,
    incomingManifest: (await scanManifest(templatePath, `installation-${pack.versionId}`, { reparseInspector: NO_REPARSE })).manifest,
    at: relative => path.join(serverPath, ...relative.split('/'))
  };
}

function verifiedSet(pack) {
  const plan = createArtifactSetPlan({
    provider: pack.provider,
    project: { id: pack.projectId, slug: pack.projectId, title: pack.title },
    release: { id: pack.versionId, version: pack.version, channel: 'release', publishedAt: '2026-08-01T00:00:00.000Z' },
    artifactSet: {
      kind: 'single', primaryPartId: 'part-one', groupingScheme: 'single', providerImmutable: true, attestationStatus: 'verified',
      parts: [{ partId: 'part-one', fileName: 'pack.mrpack', size: '1', providerDigest: { algorithm: 'sha512', value: SHA512 } }]
    }
  });
  return finalizeVerifiedArtifactSet(plan, [{ partId: 'part-one', measuredSize: '1', sha256: 'a'.repeat(64), sha512: SHA512 }]);
}

function inspection(pack, targetRuntime = RUNTIME) {
  return {
    inspectionId: 'inspection-one',
    verifiedArtifactSet: verifiedSet(pack),
    result: {
      type: 'archive-inspection', archiveFamily: 'mrpack', integrity: 'tested', selectedRoot: null,
      artifactSet: { completeness: 'verified-complete-set', fingerprint: 'a'.repeat(64) },
      classification: {
        kind: 'mrpack-server', confidence: 'exact', blocked: false,
        runtime: { minecraftVersion: targetRuntime.minecraftVersion, loaderFamily: targetRuntime.loaderFamily, loaderVersion: targetRuntime.loaderVersion }
      },
      limitEvidence: { totals: { entryCount: 1, expandedBytes: '1' } }
    }
  };
}

// The review: the production planning adapter over the real state and live
// snapshot. `fsPromises` is what the review reads the server folder through.
function adapterFor(server, { fsPromises = fsp, planOwnershipFn = planOwnership } = {}) {
  const { serverPath, stateRepository } = server;
  return new ProductionPlanningAdapter({
    instanceResolver: { async resolveInstance(instanceId) { return { instanceId, serverPath, priorRunning: server.running }; } },
    stateRepository,
    readContentRevision: () => stateRepository.read(serverPath)?.state?.contentRevision ?? 0,
    reparseInspector: NO_REPARSE,
    preparePlanInputs: async () => {
      server.prepared = (server.prepared || 0) + 1;
      return { runtime: server.targetRuntime, incomingManifest: server.incomingManifest, candidateBytes: '1', execution: { templateOutputId: 'output-template' } };
    },
    snapshotServer: createProductionServerSnapshot({ fsApi: fs, fsPromises, reparseInspector: NO_REPARSE, stateRepository }),
    fsApi: fs,
    availableBytes: async () => '100000000000',
    validateServerPorts: async () => ({ valid: true, errors: [] }),
    workspaceRegistry: { createPlanningSession() { return 'planning-1'; }, createStagingOutput() { return 'output-1'; }, releaseOwner() { return 1; } },
    resolveRestorePoint: async () => { throw new Error('not a rollback'); },
    listAvailableRestorePoints: async () => [],
    planOwnershipFn
  });
}

async function review(server, { adapter = adapterFor(server), operationKind = 'install-existing', conflictChoices = { paths: {}, categories: {} }, selections = {}, inspectionId = 'inspection-one' } = {}) {
  const result = await adapter.createPlan({
    request: {
      inspectionId, instanceId: INSTANCE_ID, operationKind,
      selections: {
        optionalFileIds: [], conflictChoices, acknowledgeMissingProviderDigest: false,
        acknowledgeDowngradeWorldRisk: operationKind === 'downgrade', selectedRoot: null, runtimeChoice: null, ...selections
      }
    },
    inspection: { ...inspection(server.pack, server.targetRuntime), inspectionId },
    source: { provider: server.pack.provider, projectId: server.pack.projectId, versionId: server.pack.versionId, version: server.pack.version, title: server.pack.title }
  });
  return { ...result, adapter };
}

// The running server's activity while the review reads the folder: it holds
// its world lock, logs its reply to the periodic "list" command and autosaves.
function serverActivity(server) {
  const save = levelAutosave(server.at('world'));
  return runningServerFs({
    locked: [server.at('world/session.lock')],
    after: {
      [`lstat ${server.at('logs/latest.log')}`]: () => fsp.appendFile(server.at('logs/latest.log'), LIST_LINE),
      [`lstat ${server.at('world/level.dat')}`]: () => { save.begin(); save.finish(); }
    }
  });
}

// Start (modpacks:start-operation) for a reviewed plan through the production
// runtime, its real server-directory transaction, restore point and state
// repository, in the order the lifecycle service runs it: hold auto-restart and
// stop the server, then under the mutation lease revalidate, save a verified
// restore point, build and boot-test the candidate, swap it in, validate the
// server (starting it again when it ran), record the outcome, restore
// auto-restart and clean up. `onStop` is what the server writes as it stops;
// `onStep` names each runtime step before it runs.
async function start(server, reviewed, {
  jobId = 'job-install', operationKind = 'install-existing', onStop = () => {}, onStep = () => {},
  planOwnershipFn = planOwnership
} = {}) {
  const { root, serverPath, stateRepository } = server;
  const { plan, adapter } = reviewed;
  const jobRoot = path.join(root, jobId);
  fs.mkdirSync(jobRoot);
  const recoveryRegistry = fixtureRegistry(jobRoot);
  const authority = fixtureAuthority({
    instanceId: INSTANCE_ID, serverPath, jobId, baseRevision: plan.operation.expectedContentRevision, registry: recoveryRegistry
  });
  const run = { jobId, steps: [], afterStop: null };
  const runtimePolicy = {
    async suspend() { run.steps.push('hold auto-restart'); return { held: true }; },
    async ensureStopped() {
      run.steps.push('stop');
      if (server.running) {
        await onStop();
        server.running = false;
      }
      run.afterStop = tree(serverPath);
      return { stopped: true };
    },
    async adoptValidatedHandoff({ handoff }) {
      assert.equal(handoff?.processHandle?.pid, 4242);
      run.steps.push('adopt the running server');
      server.running = true;
      return { adopted: true };
    },
    async restoreAutoRestart() { run.steps.push('restore auto-restart'); return { restored: true }; }
  };
  const recoveryServices = {
    registry: recoveryRegistry,
    runtimeWriterAuthority: { async run(_jobId, work) { return work(); }, async assertRecoveryAllowed(record) { return record; } },
    runtimePolicy
  };
  recoveryServices.recoveryService = fixtureRecovery({
    authority, registry: recoveryRegistry, durableFs: fixtureDurableFs(root), runtimePolicy, reparseInspector: NO_REPARSE
  });
  const runtime = new ProductionMutationRuntime({
    coordinator: authority.coordinator,
    clock: () => new Date(NOW),
    availableBytes: async () => '999999999999',
    destinationReservations: { resolve() { return null; }, consume() { return true; }, release() { return true; } },
    durableFsFactory: () => fixtureDurableFs(root),
    fsApi: fs,
    healthValidator: {
      async validateCandidate() { run.steps.push('boot-test the candidate'); return { evidence: { ok: true } }; },
      async validateLive({ serverPath: livePath, keepRunning }) {
        assert.equal(path.resolve(livePath), path.resolve(serverPath));
        run.steps.push(keepRunning ? 'start the server' : 'boot-test the server');
        return { evidence: { ok: true }, handoff: keepRunning ? { processHandle: { pid: 4242 } } : null };
      }
    },
    instanceResolver: { async resolveInstance(instanceId) { return { instanceId, serverPath, priorRunning: server.running }; } },
    javaManagerFactory: runtimeTarget => ({
      async ensureJava() {
        writeFiles(runtimeTarget, { [JAVA_FILE]: 'trusted java' });
        return { success: true, javaPath: path.join(runtimeTarget, ...JAVA_FILE.split('/')) };
      }
    }),
    planOwnershipFn,
    planningAdapter: adapter,
    prepareRuntime: async ({ targetPath }) => {
      writeFiles(targetPath, RUNTIME_FILES);
      return { prepared: true };
    },
    recoveryServices,
    releaseTrackingStore: { async list() { return []; }, async remove() { return false; }, async upsert() {} },
    revisionPublisher: { async publishOnce() { return { published: true }; } },
    reparseInspector: NO_REPARSE,
    snapshotServer: createProductionServerSnapshot({ fsApi: fs, reparseInspector: NO_REPARSE, stateRepository }),
    stateRepository,
    store: { get: key => (key === 'instances' ? [] : null), set() {} },
    instanceContext: { updateInstances() {} },
    userDataPath: jobRoot,
    workspaceRegistry: { resolveOwnedWorkspace({ id, kind }) { return { id, kind, path: server.templatePath }; } }
  });
  const choices = { acceptEula: false, startAfterInstall: false, restorePointId: null };
  const resolved = await runtime.resolveInstance({ jobId, plan });
  const running = resolved.priorRunning || choices.startAfterInstall;
  const restartToken = await runtime.suspendAutoRestart({ jobId, plan, resolved });
  await runtime.quiesce({ jobId, plan, resolved, restartToken });
  await authority.run(async lease => {
    onStep('revalidate');
    await runtime.revalidate({ jobId, plan, choices, selectedRestorePoint: null, resolved, lease });
    onStep('restore-point');
    const restorePoint = await runtime.createRestorePoint({ jobId, plan, choices, resolved, lease });
    onStep('build');
    const candidate = await runtime.buildCandidate({ jobId, operationKind, plan, choices, restorePoint, resolved, lease });
    onStep('commit');
    await runtime.validateCandidate({ jobId, operationKind, plan, choices, candidate, resolved, lease });
    lease.markDirty();
    const committed = await runtime.commitCandidate({ jobId, operationKind, plan, choices, candidate, restorePoint, resolved, lease });
    if (running) await runtime.startFinal({ jobId, plan, choices, committed, resolved, lease });
    const validation = await runtime.validateLive({ jobId, operationKind, plan, choices, committed, resolved, running, lease });
    await runtime.persistOutcome({ jobId, operationKind, plan, choices, committed, restorePoint, validation, resolved, running, lease });
    await runtime.restorePriorState({ jobId, plan, resolved, restartToken, running, lease });
    await runtime.cleanup({ jobId, operationKind, plan, committed, resolved, lease });
    run.restorePoint = restorePoint;
  });
  run.after = tree(serverPath);
  run.state = stateRepository.read(serverPath);
  run.history = stateRepository.listHistory(serverPath, { cursor: null, limit: 200 }).items;
  return run;
}

function decisions(plan, keys) {
  return Object.fromEntries(keys.map(key => {
    const action = plan.ownership.actions.find(item => item.pathKey === key);
    return [key, action?.incomingPath ? [action.action, action.incomingPath] : action?.action ?? null];
  }));
}

// The tree Start must leave: the folder as Start found it once the server had
// stopped, with exactly the reviewed file changes applied, plus what the exact
// runtime preparation wrote. Runtime preparation writes the server's network
// settings into server.properties; it is checked on its own.
function assertAppliedExactly(server, plan, run) {
  const expected = { ...run.afterStop };
  const template = tree(server.templatePath);
  for (const action of plan.ownership.actions) {
    if (['add', 'restore-missing', 'replace'].includes(action.action)) expected[action.path] = template[action.path];
    else if (action.action === 'keep-both') expected[action.incomingPath] = template[action.path];
    else assert.ok(['absent', 'preserve-modified', 'preserve-orphan', 'preserve-user-addon', 'unchanged'].includes(action.action),
      `${action.path}: ${action.action}`);
  }
  for (const [key, bytes] of Object.entries(RUNTIME_FILES)) expected[key] = sha256(bytes);
  expected[JAVA_FILE] = sha256('trusted java');
  const { 'server.properties': properties, ...after } = run.after;
  delete expected['server.properties'];
  assert.deepEqual(after, expected, 'Start applied exactly the reviewed changes');
  assert.ok(properties);
  assert.match(read(server.serverPath, 'server.properties'), /^motd=Detached$/mu, 'the owner\'s server settings are kept');
  assert.equal(run.state.state.modpackManaged, true);
  assert.equal(run.state.state.contentRevision, plan.operation.expectedContentRevision + 1);
  assert.deepEqual(
    [run.state.state.source.projectId, run.state.state.source.versionId],
    [server.pack.projectId, server.pack.versionId]
  );
  const installed = run.history.find(entry => entry.operationId === run.jobId);
  assert.deepEqual([installed?.kind, installed?.outcome, installed?.restorePointId], ['install', 'completed', run.restorePoint.id]);
  assert.equal(installed.sequence, Math.max(...run.history.map(entry => entry.sequence)), 'the install is the latest history entry');
  // Start's private candidate and the rollback copy of the old folder are gone.
  assert.deepEqual(fs.readdirSync(server.root).filter(name => name.startsWith('.')), []);
}

function ownership(state, keys) {
  const entries = new Map(state.manifest.entries.map(entry => [entry.pathKey, entry]));
  return Object.fromEntries(keys.map(key => {
    const entry = entries.get(key);
    return [key, entry && {
      origin: entry.origin, managementPolicy: entry.managementPolicy, role: entry.role,
      installedHash: entry.installedHash, priorBaseline: entry.priorBaseline
    }];
  }));
}

const OLD_PACK_KEYS = Object.freeze(Object.keys(OLD_PACK.files));
const USER_FILE = Object.freeze({ origin: 'user', managementPolicy: 'protected', role: 'other', priorBaseline: null });
// What every Install review below decides for the files the old pack left
// behind and for the new pack's mod.
const ADOPTED = Object.freeze({
  'config/old.json': 'preserve-user-addon',
  'mods/new.jar': 'add',
  'mods/old.jar': 'preserve-user-addon',
  'pack-notes.txt': 'preserve-user-addon'
});

for (const shape of ['detached', 'never-managed']) {
  test(`Install on a ${shape} server that is stopped runs exactly the reviewed plan`, async t => {
    const server = await serverFixture(t, { shape, pack: NEW_PACK });
    if (shape === 'detached') {
      const detached = server.stateRepository.read(server.serverPath);
      assert.equal(detached.state.modpackManaged, false);
      assert.deepEqual(detached.manifest.entries.filter(entry => entry.origin === 'pack').map(entry => entry.pathKey), OLD_PACK_KEYS);
    }
    const reviewed = await review(server);
    // Every file already in the folder is the owner's: the files the old pack
    // left behind are kept, and the new pack's mod is added.
    assert.deepEqual(decisions(reviewed.plan, Object.keys(ADOPTED)), ADOPTED);
    const before = tree(server.serverPath);

    const run = await start(server, reviewed);

    assert.deepEqual(run.afterStop, before, 'nothing changed before Start checked the stopped server');
    assert.deepEqual(run.steps, ['hold auto-restart', 'stop', 'boot-test the candidate', 'boot-test the server', 'restore auto-restart']);
    assertAppliedExactly(server, reviewed.plan, run);
    assert.equal(server.running, false, 'a server that was stopped stays stopped');
    // The detached pack's files are now the owner's; only the new pack's file is
    // the pack's, exactly as on a server Minecraft Core never managed.
    assert.deepEqual(ownership(run.state, Object.keys(ADOPTED)), {
      'config/old.json': { ...USER_FILE, installedHash: sha256(OLD_PACK.files['config/old.json']) },
      'mods/new.jar': {
        origin: 'pack', managementPolicy: 'replaceable-managed', role: 'mod',
        installedHash: sha256(NEW_PACK.files['mods/new.jar']), priorBaseline: null
      },
      'mods/old.jar': { ...USER_FILE, installedHash: sha256(OLD_PACK.files['mods/old.jar']) },
      'pack-notes.txt': { ...USER_FILE, installedHash: sha256(OLD_PACK.files['pack-notes.txt']) }
    });
  });

  test(`Install on a ${shape} server that is running stops it, applies exactly the reviewed plan and starts it again`, async t => {
    const server = await serverFixture(t, { shape, pack: NEW_PACK });
    server.running = true;
    const reviewed = await review(server, { adapter: adapterFor(server, { fsPromises: serverActivity(server) }) });
    // The review left the world lock the server held, and the level.dat it
    // saved while the review read it, for Start to read once it has stopped.
    const reviewedKeys = reviewed.plan.preconditions.paths.map(condition => condition.pathKey);
    assert.equal(reviewedKeys.includes('world/session.lock'), false);
    assert.equal(reviewedKeys.includes('world/level.dat'), false);
    assert.deepEqual(decisions(reviewed.plan, Object.keys(ADOPTED)), ADOPTED);

    // Start stops the server first: it saves its world once more and releases its lock.
    const run = await start(server, reviewed, {
      onStop: () => writeFiles(server.serverPath, { 'world/level.dat': 'saved on stop', 'usercache.json': '[{"name":"Steve"}]' })
    });

    assert.deepEqual(run.steps, [
      'hold auto-restart', 'stop', 'boot-test the candidate', 'start the server', 'adopt the running server', 'restore auto-restart'
    ]);
    assertAppliedExactly(server, reviewed.plan, run);
    assert.equal(read(server.serverPath, 'world/level.dat'), 'saved on stop', 'the world the server saved as it stopped is kept');
    assert.equal(read(server.serverPath, 'world/session.lock'), '☃');
    assert.equal(read(server.serverPath, 'usercache.json'), '[{"name":"Steve"}]');
    for (const key of OLD_PACK_KEYS) assert.equal(read(server.serverPath, key), OLD_PACK.files[key], key);
    assert.equal(server.running, true, 'a server that was running runs again');
  });
}

test('Installing the detached pack again over the files it left runs exactly the reviewed choices', async t => {
  // The same release again: every file it left behind is identical to the
  // incoming one. They are the owner's now, so each is a collision the owner
  // decides, exactly as on a server Minecraft Core never managed.
  const results = {};
  for (const shape of ['detached', 'never-managed']) {
    const server = await serverFixture(t, { shape, pack: OLD_PACK });
    const adapter = adapterFor(server);
    const first = await review(server, { adapter });
    assert.equal(first.requiresConflictReview, true);
    assert.deepEqual(first.conflicts.map(conflict => [conflict.label, conflict.reason]), [
      ['config/old.json', 'user-path-collision'],
      ['mods/old.jar', 'user-path-collision'],
      ['pack-notes.txt', 'user-path-collision']
    ]);
    const conflict = label => first.conflicts.find(item => item.label === label);
    const reviewed = await review(server, {
      adapter,
      conflictChoices: {
        paths: {
          [conflict('config/old.json').id]: { choice: 'keep-mine' },
          [conflict('mods/old.jar').id]: { choice: 'use-pack' },
          [conflict('pack-notes.txt').id]: { choice: 'keep-both', alternateId: conflict('pack-notes.txt').alternateOptions[0].id }
        },
        categories: {}
      }
    });
    assert.deepEqual(decisions(reviewed.plan, OLD_PACK_KEYS), {
      'config/old.json': 'preserve-modified',
      'mods/old.jar': 'replace',
      'pack-notes.txt': ['keep-both', 'pack-notes.pack.txt']
    });

    const run = await start(server, reviewed);

    assertAppliedExactly(server, reviewed.plan, run);
    assert.equal(read(server.serverPath, 'pack-notes.pack.txt'), OLD_PACK.files['pack-notes.txt']);
    results[shape] = ownership(run.state, [...OLD_PACK_KEYS, 'pack-notes.pack.txt']);
  }
  assert.deepEqual(results.detached, {
    'config/old.json': { ...USER_FILE, installedHash: sha256(OLD_PACK.files['config/old.json']) },
    'mods/old.jar': {
      origin: 'pack', managementPolicy: 'replaceable-managed', role: 'mod',
      installedHash: sha256(OLD_PACK.files['mods/old.jar']), priorBaseline: null
    },
    'pack-notes.pack.txt': {
      origin: 'pack', managementPolicy: 'replaceable-managed', role: 'other',
      installedHash: sha256(OLD_PACK.files['pack-notes.txt']), priorBaseline: null
    },
    'pack-notes.txt': { ...USER_FILE, installedHash: sha256(OLD_PACK.files['pack-notes.txt']) }
  });
  assert.deepEqual(results.detached, results['never-managed'], 'detached and never-managed servers record the same ownership');
});

function filesInUse(error) {
  assert.equal(error?.code, 'PLAN_STALE');
  assert.deepEqual(error.toPublicResult().error.details, { reasonCode: 'server-files-in-use' });
  assert.match(error.message, /Stop the server, then review again\. Nothing was changed on the server\.$/u);
  return true;
}

// The same refusal when a file the review must hold exact was locked or changed
// while it read the running server.
function lockedWhileReviewed(error) {
  assert.equal(error?.code, 'PLAN_STALE');
  assert.deepEqual(error.toPublicResult().error.details, { reasonCode: 'server-files-in-use' });
  assert.match(error.message, /locked while this review read them\. If the server is running, stop it, then review again\. Nothing was changed on the server\.$/u);
  return true;
}

test('Install on a running detached server whose pack seeded its world is refused at review, so Start never stops it', async t => {
  // Start holds the world file the detached pack seeded exact, and the server
  // saves it as Start stops it, so the review refuses instead of Start after
  // the stop. The same review of the stopped server succeeds and Start runs it.
  const busy = await serverFixture(t, { pack: NEW_PACK, seededWorld: true });
  const seeded = busy.stateRepository.read(busy.serverPath).manifest.entries.find(entry => entry.pathKey === 'world/level.dat');
  assert.deepEqual([seeded.origin, seeded.managementPolicy], ['pack', 'preserve-after-seed']);
  busy.running = true;
  const before = tree(busy.serverPath);
  await assert.rejects(review(busy, { adapter: adapterFor(busy, { fsPromises: runningServerFs({ locked: [busy.at('world/session.lock')] }) }) }), filesInUse);
  assert.deepEqual(tree(busy.serverPath), before, 'the review changed nothing');
  assert.equal(busy.running, true);

  const stopped = await serverFixture(t, { pack: NEW_PACK, seededWorld: true });
  const reviewed = await review(stopped);
  assert.deepEqual(decisions(reviewed.plan, Object.keys(ADOPTED)), ADOPTED);
  const run = await start(stopped, reviewed);
  assertAppliedExactly(stopped, reviewed.plan, run);
  assert.equal(read(stopped.serverPath, 'world/level.dat'), SERVER_FILES['world/level.dat']);
});

test('Install on a running detached server that holds a file the detached pack recorded is refused at review', async t => {
  // A review of a running server leaves out only a passive file that Start can
  // read again once the server stopped. A path the manifest detach kept stays
  // exact, so a lock on it refuses the review up front, before Start stops the
  // server. Nothing recorded that file on a server Minecraft Core never
  // managed: the review leaves it out, and Start reads it after the stop.
  const holding = server => runningServerFs({ locked: [server.at('world/session.lock'), server.at('config/old.json')] });
  const detached = await serverFixture(t, { pack: NEW_PACK });
  detached.running = true;
  const before = tree(detached.serverPath);
  await assert.rejects(review(detached, { adapter: adapterFor(detached, { fsPromises: holding(detached) }) }), lockedWhileReviewed);
  assert.deepEqual(tree(detached.serverPath), before, 'the review changed nothing');
  assert.equal(detached.running, true);

  const neverManaged = await serverFixture(t, { shape: 'never-managed', pack: NEW_PACK });
  neverManaged.running = true;
  const reviewed = await review(neverManaged, { adapter: adapterFor(neverManaged, { fsPromises: holding(neverManaged) }) });
  assert.equal(reviewed.plan.preconditions.paths.some(condition => condition.pathKey === 'config/old.json'), false);
  const run = await start(neverManaged, reviewed);
  assertAppliedExactly(neverManaged, reviewed.plan, run);
  assert.equal(read(neverManaged.serverPath, 'config/old.json'), OLD_PACK.files['config/old.json']);
  assert.equal(neverManaged.running, true, 'a server that was running runs again');
});

test('Start refuses a file the detached pack recorded that changed after the review, and changes nothing', async t => {
  // Every recorded path stays exact, those of the manifest detach kept
  // included, as the review held them. On a server Minecraft Core never
  // managed nothing recorded the file, so Start keeps the owner's later edit.
  const edit = server => writeFiles(server.serverPath, { 'pack-notes.txt': 'Edited after the review\n' });
  const detached = await serverFixture(t, { pack: NEW_PACK });
  const reviewed = await review(detached);
  edit(detached);
  const before = tree(detached.serverPath);
  await assert.rejects(start(detached, reviewed), error => error?.code === 'PLAN_STALE');
  assert.deepEqual(tree(detached.serverPath), before, 'nothing was changed on the server');
  assert.equal(detached.stateRepository.read(detached.serverPath).state.modpackManaged, false);

  const neverManaged = await serverFixture(t, { shape: 'never-managed', pack: NEW_PACK });
  const neverManagedReview = await review(neverManaged);
  edit(neverManaged);
  const run = await start(neverManaged, neverManagedReview);
  assertAppliedExactly(neverManaged, neverManagedReview.plan, run);
  assert.equal(read(neverManaged.serverPath, 'pack-notes.txt'), 'Edited after the review\n');
});

test('Start refuses a file the detached pack recorded that changed after it revalidated the plan, and changes nothing', async t => {
  // Start's server-directory transaction captures the stopped server once more,
  // after revalidation, and holds the paths of the manifest detach kept exact
  // there too. Here the owner edits such a file as Start saves the restore
  // point. On a server Minecraft Core never managed nothing recorded the file,
  // so Start keeps the owner's edit and installs.
  const edit = server => writeFiles(server.serverPath, { 'pack-notes.txt': 'Edited after revalidation\n' });
  const detached = await serverFixture(t, { pack: NEW_PACK });
  const recorded = detached.stateRepository.read(detached.serverPath);
  const reviewed = await review(detached);
  let edited = null;
  await assert.rejects(start(detached, reviewed, {
    onStep: step => {
      if (step !== 'restore-point') return;
      edit(detached);
      edited = tree(detached.serverPath);
    }
  }), error => error?.code === 'PLAN_STALE');
  assert.ok(edited, 'Start revalidated the plan before the edit');
  assert.deepEqual(tree(detached.serverPath), edited, 'nothing was changed on the server');
  assert.deepEqual(detached.stateRepository.read(detached.serverPath), recorded, 'the detached state is unchanged');

  const neverManaged = await serverFixture(t, { shape: 'never-managed', pack: NEW_PACK });
  const neverManagedReview = await review(neverManaged);
  const run = await start(neverManaged, neverManagedReview, {
    onStep: step => { if (step === 'restore-point') edit(neverManaged); }
  });
  assert.equal(run.state.state.modpackManaged, true);
  assert.equal(read(neverManaged.serverPath, 'pack-notes.txt'), 'Edited after revalidation\n');
  assert.equal(read(neverManaged.serverPath, 'mods/new.jar'), NEW_PACK.files['mods/new.jar']);
});

test('Update, downgrade, switch, repair, detach and uninstall reviews of a detached server are refused before anything is prepared', async t => {
  const server = await serverFixture(t, { pack: OLD_PACK });
  const before = tree(server.serverPath);
  for (const operationKind of ['update', 'downgrade', 'switch', 'repair']) {
    await assert.rejects(review(server, { operationKind }), error => error?.code === 'TARGET_EXISTS', operationKind);
  }
  const currentState = server.stateRepository.read(server.serverPath);
  for (const operationKind of ['detach', 'uninstall']) {
    await assert.rejects(adapterFor(server).createManagementPlan({
      request: { instanceId: INSTANCE_ID, operationKind, selectionRef: null },
      currentState,
      instance: { instanceId: INSTANCE_ID, serverPath: server.serverPath, priorRunning: false }
    }), error => error?.code === 'PLAN_STALE', operationKind);
  }
  assert.equal(server.prepared, undefined);
  assert.deepEqual(tree(server.serverPath), before);
});

// The manifest each step decided file ownership against. A review and the Start
// that runs it must decide against the same one, or Start cannot run the plan.
const UPDATE_PACK = Object.freeze({ ...OLD_PACK, versionId: 'version-two', version: '2.0.0', files: NEW_PACK.files });

for (const [label, changes, kind] of [
  ['older Minecraft', { minecraftVersion: '1.20.1' }, 'downgrade'],
  ['older loader', { loaderVersion: '0.15.11' }, 'downgrade'],
  ['another loader family', { loaderFamily: 'quilt', loaderVersion: '0.27.1' }, 'loader-change']
]) {
  test(`Detached reinstall requires an exact world-risk acknowledgement for ${label}`, async t => {
    const server = await serverFixture(t, { pack: NEW_PACK, targetRuntime: { ...RUNTIME, ...changes } });
    const before = tree(server.serverPath);
    const risk = await review(server);
    assert.equal(risk.requiresRuntimeRiskReview, true);
    assert.equal(risk.plan, undefined, 'an unacknowledged risk cannot yield an executable plan');
    assert.deepEqual(tree(server.serverPath), before);
    assert.equal(risk.runtimeRisk.kind, kind);
    assert.deepEqual(risk.runtimeRisk.sourceRuntime, RUNTIME);
    assert.deepEqual(risk.runtimeRisk.targetRuntime, server.targetRuntime);
    assert.match(risk.runtimeRisk.acknowledgementId, /^[a-f0-9]{64}$/);
    const accepted = await review(server, { adapter: risk.adapter,
      selections: { acknowledgeRetainedWorldRisk: risk.runtimeRisk.acknowledgementId } });
    assert.equal(accepted.plan.operation.kind, 'install');
    assert.equal(accepted.plan.operation.downgrade, false);
    assert.equal(accepted.plan.selections.acknowledgeDowngradeWorldRisk, false);
    assert.deepEqual(accepted.plan.requirements.retainedRuntimeRisk, risk.runtimeRisk);
    const { acknowledgementId, ...publicRisk } = risk.runtimeRisk;
    assert.deepEqual(accepted.sanitizedView.runtimeRisk, publicRisk);
    const forged = structuredClone(accepted.plan);
    delete forged.selections.acknowledgeRetainedWorldRisk;
    assert.throws(() => assertPlanStillValid(forged, {}), error => error?.code === 'PLAN_STALE');
    const run = await start(server, accepted);
    assert.equal(run.state.state.modpackManaged, true);
    assert.deepEqual(run.state.state.runtime, server.targetRuntime);
    assert.equal(read(server.serverPath, 'world/level.dat'), SERVER_FILES['world/level.dat']);
  });
}

test('A retained-world acknowledgement does not carry across inspection or runtime changes', async t => {
  const server = await serverFixture(t, { pack: NEW_PACK, targetRuntime: { ...RUNTIME, loaderVersion: '0.15.11' } });
  const risk = await review(server);
  assert.equal(risk.requiresRuntimeRiskReview, true);
  const selections = { acknowledgeRetainedWorldRisk: risk.runtimeRisk?.acknowledgementId || 'a'.repeat(64) };
  for (const change of ['inspection', 'target', 'source']) {
    const originalRead = server.stateRepository.read.bind(server.stateRepository);
    if (change === 'target') server.targetRuntime = { ...RUNTIME, loaderVersion: '0.14.0' };
    if (change === 'source') server.stateRepository.read = (...args) => {
      const state = originalRead(...args);
      return { ...state, state: { ...state.state, runtime: { ...RUNTIME, loaderVersion: '0.17.0' } } };
    };
    const next = await review(server, { adapter: risk.adapter, selections,
      inspectionId: change === 'inspection' ? 'inspection-two' : 'inspection-one' });
    assert.equal(next.requiresRuntimeRiskReview, true, change);
    assert.equal(next.plan, undefined, change);
    assert.notEqual(next.runtimeRisk.acknowledgementId, selections.acknowledgeRetainedWorldRisk, change);
    server.targetRuntime = { ...RUNTIME, loaderVersion: '0.15.11' };
    server.stateRepository.read = originalRead;
  }
});

test('Start refuses a retained runtime changed after its world-risk acknowledgement', async t => {
  const server = await serverFixture(t, { pack: NEW_PACK, targetRuntime: { ...RUNTIME, loaderVersion: '0.15.11' } });
  const risk = await review(server);
  assert.equal(risk.requiresRuntimeRiskReview, true);
  const accepted = await review(server, { adapter: risk.adapter,
    selections: { acknowledgeRetainedWorldRisk: risk.runtimeRisk?.acknowledgementId || 'a'.repeat(64) } });
  const originalRead = server.stateRepository.read.bind(server.stateRepository);
  const before = tree(server.serverPath);
  await assert.rejects(start(server, accepted, { onStep: step => {
    if (step === 'revalidate') server.stateRepository.read = (...args) => {
      const current = originalRead(...args);
      return { ...current, state: { ...current.state, runtime: { ...RUNTIME, loaderVersion: '0.17.0' } } };
    };
  } }), error => error?.code === 'PLAN_STALE');
  server.stateRepository.read = originalRead;
  assert.deepEqual(tree(server.serverPath), before);
});

for (const [shape, changes] of [
  ['detached', {}], ['detached', { minecraftVersion: '1.21.2' }],
  ['detached', { minecraftVersion: '1.21.2', loaderVersion: '0.15.11' }],
  ['detached', { loaderVersion: '0.17.0' }], ['never-managed', { minecraftVersion: '1.20.1' }],
  ['plain-files-only', { minecraftVersion: '1.20.1' }], ['uninstalled', {}], ['files-only', { minecraftVersion: '1.21.2' }]
]) {
  test(`Reinstall without retained runtime risk remains unchanged: ${shape} ${JSON.stringify(changes)}`, async t => {
    const server = await serverFixture(t, { shape, pack: NEW_PACK, targetRuntime: { ...RUNTIME, ...changes } });
    const result = await review(server);
    assert.equal(result.plan.operation.kind, 'install');
    assert.equal(Object.hasOwn(result.plan.requirements, 'retainedRuntimeRisk'), false);
    assert.equal(Object.hasOwn(result.plan.selections, 'acknowledgeRetainedWorldRisk'), false);
  });
}

for (const shape of ['uninstalled', 'files-only']) {
  test(`Reinstall on ${shape} uses its completed uninstall runtime history`, async t => {
    const server = await serverFixture(t, { shape, pack: NEW_PACK, targetRuntime: { ...RUNTIME, loaderVersion: '0.15.11' } });
    assert.equal(server.stateRepository.read(server.serverPath).state.runtime, null);
    const risk = await review(server);
    assert.equal(risk.requiresRuntimeRiskReview, true);
    assert.equal(risk.runtimeRisk.kind, 'downgrade');
    assert.deepEqual(risk.runtimeRisk.sourceRuntime, RUNTIME);
    const accepted = await review(server, { adapter: risk.adapter,
      selections: { acknowledgeRetainedWorldRisk: risk.runtimeRisk.acknowledgementId } });
    const run = await start(server, accepted);
    assert.equal(run.state.state.modpackManaged, true);
    assert.equal(read(server.serverPath, 'world/level.dat'), SERVER_FILES['world/level.dat']);
  });
}

test('Uninstalled runtime history unavailable requires an explicit unknown-runtime review', async t => {
  const server = await serverFixture(t, { shape: 'uninstalled', pack: NEW_PACK });
  server.stateRepository.listHistory = () => ({ items: [], nextCursor: null });
  const risk = await review(server);
  assert.equal(risk.requiresRuntimeRiskReview, true);
  assert.equal(risk.runtimeRisk.kind, 'unknown-runtime');
  assert.equal(risk.runtimeRisk.sourceRuntime, null);
  const accepted = await review(server, { adapter: risk.adapter,
    selections: { acknowledgeRetainedWorldRisk: risk.runtimeRisk.acknowledgementId } });
  assert.equal(accepted.plan.operation.kind, 'install');
  assert.equal(accepted.plan.requirements.retainedRuntimeRisk.kind, 'unknown-runtime');
});

test('An older uninstall record cannot stand in for missing current uninstall runtime evidence', async t => {
  const server = await serverFixture(t, { shape: 'uninstalled', pack: NEW_PACK });
  const originalHistory = server.stateRepository.listHistory(server.serverPath);
  server.stateRepository.listHistory = () => ({ ...originalHistory, items: originalHistory.items.map(item => ({
    ...item, targetRevision: 1, sourceRuntime: { ...RUNTIME, loaderVersion: '0.14.0' }
  })) });
  const risk = await review(server);
  assert.equal(risk.requiresRuntimeRiskReview, true);
  assert.equal(risk.runtimeRisk.kind, 'unknown-runtime');
  assert.equal(risk.runtimeRisk.sourceRuntime, null);
});

test('Start rechecks uninstall history identity even when its runtime tuple is unchanged', async t => {
  const server = await serverFixture(t, { shape: 'uninstalled', pack: NEW_PACK, targetRuntime: { ...RUNTIME, loaderVersion: '0.15.11' } });
  const risk = await review(server);
  const accepted = await review(server, { adapter: risk.adapter,
    selections: { acknowledgeRetainedWorldRisk: risk.runtimeRisk.acknowledgementId } });
  const listHistory = server.stateRepository.listHistory.bind(server.stateRepository);
  const before = tree(server.serverPath);
  await assert.rejects(start(server, accepted, { onStep: step => {
    if (step === 'revalidate') server.stateRepository.listHistory = (...args) => {
      const history = listHistory(...args);
      return { ...history, items: history.items.map(item => ({ ...item, operationId: 'changed-history' })) };
    };
  } }), error => error?.code === 'PLAN_STALE');
  assert.deepEqual(tree(server.serverPath), before);
});

for (const [shape, operationKind, pack, expected] of [
  ['detached', 'install-existing', NEW_PACK, 'none'],
  ['managed', 'update', UPDATE_PACK, 'installed']
]) {
  test(`Start decides ownership against the same manifest as the review of a ${shape} server`, async t => {
    const server = await serverFixture(t, { shape, pack });
    let step = 'review';
    const baselines = [];
    const observed = input => {
      baselines.push({ step, oldManifest: input.oldManifest });
      return planOwnership(input);
    };
    const reviewed = await review(server, { adapter: adapterFor(server, { planOwnershipFn: observed }), operationKind });
    assert.ok(reviewed.plan, 'the review produced a plan');
    // A passive file the owner adds after the review makes Start decide again.
    writeFiles(server.serverPath, { 'world/region/r.0.1.mca': 'saved after the review' });

    await start(server, reviewed, { operationKind, planOwnershipFn: observed, onStep: name => { step = name; } });

    const reviewedBaseline = baselines.find(item => item.step === 'review').oldManifest;
    assert.equal(reviewedBaseline === null, expected === 'none');
    if (expected === 'installed') assert.equal(reviewedBaseline.installationId, 'installation-old');
    assert.deepEqual([...new Set(baselines.map(item => item.step))], ['review', 'revalidate', 'build']);
    for (const item of baselines) assert.deepEqual(item.oldManifest, reviewedBaseline, item.step);
  });
}
