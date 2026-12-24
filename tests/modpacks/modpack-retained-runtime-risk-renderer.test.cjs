'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const { pathToFileURL } = require('node:url');
const { parse } = require('svelte/compiler');

const ROOT = path.resolve(__dirname, '../..');
const GUIDED = 'src/components/setup/ArchiveGuidedReview.svelte';
const FINAL = 'src/components/modpacks/ModpackPlanReview.svelte';
const SOURCE = { minecraftVersion: '1.21.1', loaderFamily: 'fabric', loaderVersion: '0.16.10', javaMajor: 21, os: 'win32', architecture: 'x64' };
const TARGET = { ...SOURCE, minecraftVersion: '1.20.1', loaderVersion: '0.15.11', javaMajor: 17 };
const RISK = { kind: 'downgrade', sourceRuntime: SOURCE, targetRuntime: TARGET, acknowledgementId: 'a'.repeat(64) };
const INSPECTION = { inspectionId: 'inspection-one', integrity: 'tested', archiveFamily: 'mrpack', classification: { kind: 'mrpack-server', blocked: false, runtime: TARGET } };
const response = (risk = RISK) => ({ requiresRuntimeRiskReview: true, runtimeRisk: risk });

async function compiled(relativePath) {
  const { compile } = await import('svelte/compiler');
  const filename = path.resolve(ROOT, relativePath);
  return compile(fs.readFileSync(filename, 'utf8'), { filename, generate: 'server', dev: false }).js.code;
}

const moduleUrls = new Map();
async function componentUrl(relativePath) {
  const filename = path.resolve(ROOT, relativePath);
  if (moduleUrls.has(filename)) return moduleUrls.get(filename);
  let code = await compiled(relativePath);
  for (const match of [...code.matchAll(/from '([^']+)'/gu)]) {
    const specifier = match[1];
    const url = specifier.endsWith('.svelte')
      ? await componentUrl(path.resolve(path.dirname(filename), specifier))
      : pathToFileURL(specifier.startsWith('.') ? path.resolve(path.dirname(filename), specifier) : require.resolve(specifier)).href;
    code = code.replace(match[0], `from '${url}'`);
  }
  const url = `data:text/javascript;base64,${Buffer.from(`${code}\n//# sourceURL=${pathToFileURL(filename).href}`).toString('base64')}`;
  moduleUrls.set(filename, url);
  return url;
}

async function render(relativePath, props) {
  const { render: renderSvelte } = await import('svelte/server');
  const { default: Component } = await import(await componentUrl(relativePath));
  return renderSvelte(Component, { props }).body;
}

function parseCompiled(code) {
  const wrapped = `<script context="module">${code}</script>`;
  return { code: wrapped, ast: parse(wrapped).module.content };
}

// Run the actual Svelte-compiled instance and its ordered reactive statements.
// The only doubles are event delivery and DOM lifecycle hooks: no browser or
// backend is involved. This lets the tests inspect submitted selections after
// prop/checkbox changes, in addition to checking the real server-rendered UI.
async function guidedInstance(props) {
  const { code, ast } = parseCompiled(await compiled(GUIDED));
  const component = ast.body.find(node => node.type === 'ExportDefaultDeclaration').declaration;
  const statements = component.body.body[0].expression.arguments[0].body.body;
  const renderIndex = statements.findIndex(node => node.type === 'ExpressionStatement' && node.expression.callee?.object?.name === '$$renderer');
  const instance = statements.slice(0, renderIndex);
  const initial = instance.filter(node => node.type !== 'LabeledStatement').map(node => code.slice(node.start, node.end)).join('\n');
  const reactive = instance.filter(node => node.type === 'LabeledStatement').map(node => code.slice(node.start, node.end)).join('\n');
  const events = [];
  const api = await import(pathToFileURL(path.join(ROOT, 'src/utils/modpacks/modpackApi.js')).href);
  const internal = await import('svelte/internal/server');
  const create = new Function('$$props', '$', 'createEventDispatcher', 'onDestroy', 'tick', 'isPlanStaleError', 'planStaleReason', `
    ${initial}
    function flush() { ${reactive} }
    flush();
    return {
      set(next) {
        if ('inspection' in next) inspection = next.inspection;
        if ('reviewedPlan' in next) reviewedPlan = next.reviewedPlan;
        if ('operationKind' in next) operationKind = next.operationKind;
        if ('selectedRoot' in next) selectedRoot = next.selectedRoot;
        if ('runtimeMinecraftVersion' in next) runtimeMinecraftVersion = next.runtimeMinecraftVersion;
        if ('runtimeLoaderFamily' in next) runtimeLoaderFamily = next.runtimeLoaderFamily;
        if ('runtimeLoaderVersion' in next) runtimeLoaderVersion = next.runtimeLoaderVersion;
        flush();
      },
      acknowledge() { acknowledgeRetainedWorldRisk = true; flush(); },
      choose(conflict, choice) { chooseConflict(conflict, choice); flush(); },
      request() { requestPreflight(); },
      selections() { return planningSelections(); },
      canReview() { return canPreflight; },
      displayedRisk() { return displayedRuntimeRisk; }
    };
  `);
  return { instance: create(props, internal, () => (type, detail) => events.push({ type, detail }), () => {}, async () => {}, api.isPlanStaleError, api.planStaleReason), events };
}

for (const risk of [RISK, { ...RISK, kind: 'loader-change', targetRuntime: { ...SOURCE, loaderFamily: 'forge', loaderVersion: '52.0.0' } }]) {
  test(`a retained-world ${risk.kind} response shows exact runtimes and blocks another review until acknowledged`, async () => {
    const html = await render(GUIDED, { inspection: INSPECTION, reviewedPlan: response(risk) });
    assert.match(html, /aria-label="Retained world compatibility"/u);
    for (const value of [risk.sourceRuntime.minecraftVersion, risk.targetRuntime.minecraftVersion, risk.targetRuntime.loaderFamily, risk.targetRuntime.loaderVersion]) assert.ok(html.includes(value), value);
    assert.match(html, /world[^<]*incompatible/iu);
    assert.match(html, /<input[^>]*type="checkbox"[^>]*>/u);
    assert.match(html, /<button[^>]*disabled[^>]*>Review planned changes<\/button>/u);
    assert.doesNotMatch(html, /Install this exact reviewed plan/u);
    const { instance, events } = await guidedInstance({ inspection: INSPECTION, reviewedPlan: response(risk) });
    instance.request();
    assert.equal(events.length, 0, 'no unacknowledged review is submitted');
    instance.acknowledge();
    instance.request();
    assert.equal(events.length, 1);
    assert.equal(events[0].type, 'preflight');
    assert.equal(events[0].detail.selections.acknowledgeRetainedWorldRisk, risk.acknowledgementId);
    assert.equal(events[0].detail.selections.acknowledgeDowngradeWorldRisk, false);
  });
}

test('accepted retained-world evidence survives conflict review, but a different token requires a new acknowledgement', async () => {
  const { instance } = await guidedInstance({ inspection: INSPECTION, reviewedPlan: response() });
  instance.acknowledge();
  const conflict = { id: 'config', label: 'Config', role: 'configuration', protected: false, allowedChoices: ['keep-mine'] };
  instance.set({ reviewedPlan: { requiresConflictReview: true, conflicts: [conflict] } });
  assert.equal(instance.canReview(), false);
  instance.choose(conflict, 'keep-mine');
  assert.equal(instance.canReview(), true);
  assert.equal(instance.selections().acknowledgeRetainedWorldRisk, RISK.acknowledgementId);
  instance.set({ reviewedPlan: response({ ...RISK, acknowledgementId: 'b'.repeat(64) }) });
  assert.equal(instance.canReview(), false);
  assert.equal(Object.hasOwn(instance.selections(), 'acknowledgeRetainedWorldRisk'), false);
  instance.acknowledge();
  assert.equal(instance.selections().acknowledgeRetainedWorldRisk, 'b'.repeat(64));
});

for (const next of [
  { inspection: { ...INSPECTION, inspectionId: 'inspection-two' } },
  { selectedRoot: 'different-root' },
  { runtimeMinecraftVersion: '1.19.4' },
  { runtimeLoaderFamily: 'forge' },
  { runtimeLoaderVersion: '0.14.0' },
  { operationKind: 'switch' }
]) test(`changing ${Object.keys(next)[0]} clears prior retained-world consent`, async () => {
  const { instance } = await guidedInstance({ inspection: INSPECTION, reviewedPlan: response() });
  instance.acknowledge();
  assert.equal(instance.selections().acknowledgeRetainedWorldRisk, RISK.acknowledgementId);
  instance.set(next);
  assert.equal(Object.hasOwn(instance.selections(), 'acknowledgeRetainedWorldRisk'), false);
});

test('ordinary installs and managed downgrades do not acquire retained-world consent', async () => {
  for (const operationKind of ['install-existing', 'install-new', 'downgrade']) {
    const html = await render(GUIDED, { inspection: INSPECTION, operationKind });
    assert.equal(html.includes('aria-label="Retained world compatibility"'), false);
    const { instance } = await guidedInstance({ inspection: INSPECTION, operationKind });
    assert.equal(Object.hasOwn(instance.selections(), 'acknowledgeRetainedWorldRisk'), false);
    assert.equal(instance.canReview(), operationKind !== 'downgrade');
  }
});

test('a delayed risk response cannot describe or acknowledge a changed manual selection', async () => {
  const { instance } = await guidedInstance({ inspection: INSPECTION });
  instance.request();
  instance.set({ runtimeMinecraftVersion: '1.19.4' });
  instance.set({ reviewedPlan: response() });
  assert.equal(instance.displayedRisk(), null);
  assert.equal(Object.hasOwn(instance.selections(), 'acknowledgeRetainedWorldRisk'), false);
  instance.request();
  instance.set({ reviewedPlan: response({ ...RISK, acknowledgementId: 'd'.repeat(64), targetRuntime: { ...TARGET, minecraftVersion: '1.19.4' } }) });
  assert.equal(instance.canReview(), false);
  assert.equal(instance.displayedRisk().targetRuntime.minecraftVersion, '1.19.4');
});

test('an inactive server without a known prior runtime gets an explicit warning and consent gate', async () => {
  const runtimeRisk = { ...RISK, kind: 'unknown-runtime', sourceRuntime: null };
  const html = await render(GUIDED, { inspection: INSPECTION, reviewedPlan: response(runtimeRisk) });
  assert.match(html, /previous runtime[^<]*unavailable/iu);
  assert.match(html, /world[^<]*incompatible/iu);
  assert.match(html, /<button[^>]*disabled[^>]*>Review planned changes<\/button>/u);
  const { instance, events } = await guidedInstance({ inspection: INSPECTION, reviewedPlan: response(runtimeRisk) });
  instance.request();
  assert.equal(events.length, 0);
  instance.acknowledge();
  instance.request();
  assert.equal(events[0].detail.selections.acknowledgeRetainedWorldRisk, RISK.acknowledgementId);
  const { acknowledgementId, ...publicRisk } = runtimeRisk;
  const final = await render(FINAL, { reviewedPlan: { planId: 'unknown-plan', planFingerprint: 'e'.repeat(64), planView: { runtimeRisk: publicRisk } } });
  assert.match(final, /previous runtime[^<]*unavailable/iu);
});

test('the server page keeps the inspection open for runtime risk and conflict responses', async () => {
  const { code, ast } = parseCompiled(await compiled('src/routes/ModpackPage.svelte'));
  const component = ast.body.find(node => node.type === 'ExportDefaultDeclaration').declaration;
  const body = component.body.body[0].expression.arguments[0].body.body;
  const declaration = body.find(node => node.type === 'FunctionDeclaration' && node.id.name === 'buildPreflight');
  const invoke = new Function('environment', `with (environment) { return (${code.slice(declaration.start, declaration.end)})(); }`);
  for (const [nextPlan, expectedFlow] of [
    [response(), 'inspection'],
    [{ requiresConflictReview: true, conflicts: [] }, 'inspection'],
    [{ planId: 'exact-plan', planFingerprint: 'f'.repeat(64) }, 'review']
  ]) {
    const environment = {
      lifecycleAvailable: true, serverRequestScope: { begin: () => ({ serverId: 'server-one' }) },
      inspection: INSPECTION, operationKind: 'install-existing', busy: false, error: null,
      selectingDestination: false, preflightProgress: null, reviewedPlan: null, flow: 'inspection',
      currentServerRequest: () => true,
      modpackApi: { preflight: async request => {
        assert.equal(request.operationKind, 'install-existing');
        assert.equal(request.inspectionId, 'inspection-one');
        return nextPlan;
      } }
    };
    await invoke(environment);
    assert.equal(environment.flow, expectedFlow);
    assert.equal(environment.inspection, expectedFlow === 'inspection' ? INSPECTION : null);
    assert.equal(environment.reviewedPlan, nextPlan);
  }
});

test('the final reviewed plan discloses its own runtime risk without carrying an acknowledgement token', async () => {
  const { acknowledgementId, ...runtimeRisk } = RISK;
  const reviewedPlan = { planId: 'plan-one', planFingerprint: 'c'.repeat(64), planView: { runtimeRisk, changes: {}, blockers: [] } };
  for (const component of [GUIDED, FINAL]) {
    const html = await render(component, { inspection: INSPECTION, reviewedPlan, operationKind: 'install-existing' });
    assert.match(html, /aria-label="Retained world compatibility"/u);
    assert.ok(html.includes(SOURCE.minecraftVersion));
    assert.ok(html.includes(TARGET.minecraftVersion));
    assert.equal(html.includes(acknowledgementId), false);
  }
});
