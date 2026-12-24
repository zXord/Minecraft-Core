'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const { parse } = require('svelte/compiler');

const COMPONENT = path.resolve(__dirname, '../src/components/mods/components/InstalledModList.svelte');
const source = fs.readFileSync(COMPONENT, 'utf8');
const statements = parse(source).instance.content.body;
const text = node => source.slice(node.start, node.end);
const functions = statements.filter(node => node.type === 'FunctionDeclaration');
const readFunctions = functions.filter(node => text(node).includes("'get-disabled-mods'"));
const reactive = statements.filter(node => node.type === 'LabeledStatement' &&
  readFunctions.some(fn => text(node).includes(fn.id.name)));
const primitiveState = statements.filter(node => node.type === 'VariableDeclaration' &&
  node.declarations.every(declaration => declaration.id.type === 'Identifier' &&
    declaration.init?.type === 'Literal'));
const mount = statements.find(node => node.type === 'ExpressionStatement' &&
  node.expression.callee?.name === 'onMount' && text(node).includes('loadModCategories'));
const destroy = statements.filter(node => node.type === 'ExpressionStatement' &&
  node.expression.callee?.name === 'onDestroy' && text(node).includes('componentActive'));
assert.ok(mount, 'the component supplies its actual initialization lifecycle');

function deferred() {
  let resolve;
  let reject;
  const promise = new Promise((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
}

const settle = () => new Promise(resolve => setImmediate(resolve));

// Execute the real component's lifecycle, read functions and their reactive
// triggers. Only IPC, unrelated category/matching work and DOM/timer hooks are
// replaced. Assertions inspect the real Svelte store consumed by disabled rows.
async function component({ serverPath = 'server-b', categories, automaticChecks = false } = {}) {
  const { writable, get } = await import('svelte/store');
  const { SvelteSet } = await import('svelte/reactivity');
  const disabledMods = writable(new SvelteSet());
  const reads = [];
  const checks = [];
  const mounts = [];
  const destroys = [];
  const environment = {
    serverPath, modpackStateGeneration: 0, SvelteSet, disabledMods,
    loadModCategories: () => categories?.promise || Promise.resolve(),
    safeInvoke(channel, targetPath) {
      assert.equal(channel, 'get-disabled-mods');
      const result = deferred();
      reads.push({ targetPath, ...result });
      return result.promise;
    },
    autoUpdateChecksEnabled: { loadForPath() {}, getForPath: () => automaticChecks },
    checkDisabledModUpdates: async targetPath => { checks.push(targetPath); },
    modrinthMatchingActions: {
      loadPendingConfirmations: async () => {}, loadConfirmedMatches: async () => {}
    },
    onMount: callback => mounts.push(callback),
    onDestroy: callback => destroys.push(callback),
    document: { addEventListener() {}, removeEventListener() {} },
    setTimeout: () => 1, setInterval: () => 1, clearInterval() {}
  };
  const create = new Function('environment', `with (environment) {
    ${primitiveState.map(text).join('\n')}
    ${functions.map(text).join('\n')}
    ${destroy.map(text).join('\n')}
    ${text(mount)}
    return { flush() { ${reactive.map(text).join('\n')} } };
  }`);
  const instance = create(environment);
  const cleanups = mounts.map(callback => callback());
  instance.flush();
  return {
    reads, checks,
    disabled: () => Array.from(get(disabledMods)).sort(),
    set(next) { Object.assign(environment, next); instance.flush(); },
    destroy() {
      destroys.forEach(callback => callback());
      cleanups.forEach(callback => callback?.());
    }
  };
}

test('ownership completion replaces a pending disabled read for the same server', async () => {
  const view = await component();
  await settle();
  assert.equal(view.reads.length, 1);
  view.set({ modpackStateGeneration: 1 });
  await settle();
  assert.equal(view.reads.length, 2, 'the new ownership context must load disabled rows');
  view.reads[0].resolve(['obsolete.jar']);
  await settle();
  assert.deepEqual(view.disabled(), [], 'the superseded read must not publish');
  view.reads[1].resolve(['Lithium.jar']);
  await settle();
  assert.deepEqual(view.disabled(), ['Lithium.jar']);
  view.destroy();
});

test('ownership completion while categories load still hydrates disabled rows', async () => {
  const categories = deferred();
  const view = await component({ categories });
  view.set({ modpackStateGeneration: 1 });
  categories.resolve();
  await settle();
  assert.ok(view.reads.length > 0, 'disabled rows must not be abandoned with category initialization');
  for (const read of view.reads) read.resolve(['Lithium.jar']);
  await settle();
  assert.deepEqual(view.disabled(), ['Lithium.jar']);
  view.destroy();
});

test('a prior server read cannot overwrite the newly selected server disabled rows', async () => {
  const view = await component({ serverPath: 'server-a', automaticChecks: true });
  await settle();
  view.set({ serverPath: 'server-b' });
  await settle();
  assert.equal(view.reads.length, 2);
  assert.equal(view.reads[1].targetPath, 'server-b');
  view.reads[1].resolve(['Lithium.jar']);
  await settle();
  view.reads[0].resolve(['other-server.jar']);
  await settle();
  assert.deepEqual(view.disabled(), ['Lithium.jar']);
  assert.deepEqual(view.checks, ['server-b']);
  view.destroy();
});

test('destroying the component prevents a pending disabled read and update check from publishing', async () => {
  const view = await component({ automaticChecks: true });
  await settle();
  assert.equal(view.reads.length, 1);
  view.destroy();
  view.reads[0].resolve(['Lithium.jar']);
  await settle();
  assert.deepEqual(view.disabled(), []);
  assert.deepEqual(view.checks, []);
});

test('a later ownership refresh replaces previously hydrated disabled rows', async () => {
  const view = await component();
  await settle();
  view.reads[0].resolve(['Lithium.jar']);
  await settle();
  assert.deepEqual(view.disabled(), ['Lithium.jar']);
  view.set({ modpackStateGeneration: 1 });
  await settle();
  assert.equal(view.reads.length, 2);
  view.reads[1].resolve([]);
  await settle();
  assert.deepEqual(view.disabled(), []);
  view.destroy();
});

test('a failed read can be retried by a later ownership context', async () => {
  const view = await component();
  await settle();
  view.reads[0].reject(new Error('read unavailable'));
  await settle();
  assert.deepEqual(view.disabled(), []);
  view.set({ modpackStateGeneration: 1 });
  await settle();
  assert.equal(view.reads.length, 2);
  view.reads[1].resolve(['Lithium.jar']);
  await settle();
  assert.deepEqual(view.disabled(), ['Lithium.jar']);
  view.destroy();
});
