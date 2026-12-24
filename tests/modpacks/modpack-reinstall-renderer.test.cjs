const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const test = require('node:test');
const { pathToFileURL } = require('node:url');

// After Detach or "Uninstall managed pack files" a server keeps its lifecycle
// history, but no managed pack is active on it. The Modpack tab must offer to
// install a pack there again: an install on the existing server, whose review
// reads the server's current files first. Update, downgrade and switch work
// only on a managed pack, so the Versions panel must not offer them there.
// Managed servers and servers Minecraft Core never managed keep their panels.

const ROOT = path.resolve(__dirname, '../..');
const INACTIVE_MODES = Object.freeze(['detached', 'files-only', 'uninstalled']);
const NO_ACTIVE_PACK = 'No managed pack is active on this server';
const REVIEWS_FILES_FIRST = 'Installing a pack reviews this server\'s current files first.';
const RUNTIME = Object.freeze({
  minecraftVersion: '1.21.1', loaderFamily: 'fabric', loaderVersion: '0.16.10', javaMajor: 21, os: 'win32', architecture: 'x64'
});
const SOURCES = Object.freeze({
  modrinth: { provider: 'modrinth', projectId: 'fixture-pack', versionId: 'version-current', version: '1.0.0', title: 'Fixture Factory Pack' },
  github: {
    provider: 'github', repositoryId: '1001', releaseId: '2001', githubOwner: 'FixtureOrg', githubRepo: 'FixturePack',
    version: 'v2.0.0', title: 'Fixture GitHub Server Pack'
  },
  local: { provider: 'local', version: 'local-1', title: 'Fixture Local Pack' }
});

function source(relativePath) {
  return fs.readFileSync(path.join(ROOT, relativePath), 'utf8');
}

function moduleUrl(specifier) {
  return pathToFileURL(require.resolve(specifier)).href;
}

async function loadServerComponent(relativePath) {
  const { compile } = await import('svelte/compiler');
  const absolutePath = path.join(ROOT, relativePath);
  let code = compile(source(relativePath), { filename: absolutePath, generate: 'server', dev: false }).js.code;
  code = code
    .replace("from 'svelte/internal/server'", `from '${moduleUrl('svelte/internal/server')}'`)
    .replace("from 'svelte'", `from '${moduleUrl('svelte')}'`)
    .replace(
      "from '../../utils/modpacks/modpackApi.js'",
      `from '${pathToFileURL(path.join(ROOT, 'src/utils/modpacks/modpackApi.js')).href}'`
    );
  return (await import(`data:text/javascript;base64,${Buffer.from(code).toString('base64')}`)).default;
}

async function renderer(relativePath) {
  const { render } = await import('svelte/server');
  const Component = await loadServerComponent(relativePath);
  return props => render(Component, { props }).body;
}

// Every button the panel offers, with its visible label.
function buttons(html) {
  return [...html.matchAll(/<button\b([^>]*)>([\s\S]*?)<\/button>/gu)].map(([, attributes, label]) => ({
    label: label.replace(/<[^>]*>/gu, '').trim(),
    disabled: /\sdisabled(?:[\s=>]|$)/u.test(attributes)
  }));
}

function labels(html) {
  return buttons(html).map(button => button.label);
}

// The public state of a server whose pack was detached (management stopped,
// the recorded runtime kept) or uninstalled (no runtime, nothing managed).
function inactiveState(lifecycleMode, provider = 'modrinth') {
  return {
    type: 'modpack-state', instanceId: 'server-e2e', modpackManaged: false, lifecycleMode,
    source: { ...SOURCES[provider] },
    runtime: lifecycleMode === 'detached' ? { ...RUNTIME } : null,
    selectedOptionalFiles: [], installedAt: '2026-08-01T12:00:00.000Z', contentRevision: 3,
    managedFileCount: lifecycleMode === 'detached' ? '2' : '0'
  };
}

function managedState(provider) {
  return {
    type: 'modpack-state', instanceId: 'server-e2e', modpackManaged: true, lifecycleMode: 'managed',
    source: { ...SOURCES[provider] }, runtime: { ...RUNTIME }, selectedOptionalFiles: [],
    installedAt: '2026-08-01T12:00:00.000Z', contentRevision: 1, managedFileCount: '2'
  };
}

const UNMANAGED_STATE = Object.freeze({
  type: 'modpack-state', instanceId: 'server-e2e', modpackManaged: false, lifecycleMode: 'unmanaged',
  source: null, runtime: null, selectedOptionalFiles: [], installedAt: null, contentRevision: null, managedFileCount: '0'
});

test('the Overview of a detached or uninstalled server offers Install modpack and says it reviews the current files first', async () => {
  const overview = await renderer('src/components/modpacks/ModpackOverview.svelte');
  for (const lifecycleMode of INACTIVE_MODES) {
    const html = overview({ state: inactiveState(lifecycleMode), status: 'ready', actionsAvailable: true });
    // An install on the existing server; a files-only import creates a new
    // server and is refused on a server folder that already has files.
    assert.deepEqual(buttons(html), [{ label: 'Install modpack', disabled: false }], lifecycleMode);
    assert.ok(html.includes(NO_ACTIVE_PACK), lifecycleMode);
    assert.ok(html.includes(REVIEWS_FILES_FIRST), lifecycleMode);
    // The pack the server had stays on record, without claiming it can be
    // verified or repaired.
    assert.ok(html.includes('Fixture Factory Pack'), lifecycleMode);
    assert.match(html, new RegExp(`<span class="mp-badge warn[^"]*">${lifecycleMode}</span>`, 'u'));
    assert.equal(html.includes('can be verified or repaired'), false, lifecycleMode);
    // Like every lifecycle action, Install waits for the current status reads.
    assert.deepEqual(
      buttons(overview({ state: inactiveState(lifecycleMode), status: 'ready', actionsAvailable: false })),
      [{ label: 'Install modpack', disabled: true }],
      lifecycleMode
    );
  }
});

test('the Versions panel of a detached or uninstalled server offers Install instead of update, downgrade or switch', async () => {
  const versions = await renderer('src/components/modpacks/ModpackVersionPanel.svelte');
  for (const lifecycleMode of INACTIVE_MODES) {
    for (const provider of Object.keys(SOURCES)) {
      const html = versions({ state: inactiveState(lifecycleMode, provider) });
      const label = `${lifecycleMode} ${provider}`;
      assert.deepEqual(buttons(html), [{ label: 'Install modpack', disabled: false }], label);
      assert.ok(html.includes(NO_ACTIVE_PACK), label);
      assert.ok(html.includes(REVIEWS_FILES_FIRST), label);
      for (const deadEnd of ['Update, downgrade, or switch', 'Installed:', 'Load exact version history', 'Switch modpack', 'prerelease']) {
        assert.equal(html.includes(deadEnd), false, `${label}: ${deadEnd}`);
      }
    }
  }
});

test('managed and never-managed servers keep their Overview and Versions panels', async () => {
  const overview = await renderer('src/components/modpacks/ModpackOverview.svelte');
  const versions = await renderer('src/components/modpacks/ModpackVersionPanel.svelte');

  for (const provider of Object.keys(SOURCES)) {
    const managedOverview = overview({ state: managedState(provider), status: 'ready', actionsAvailable: true });
    assert.deepEqual(buttons(managedOverview), [], provider);
    assert.match(managedOverview, /<p class="mp-kicker[^"]*">Managed modpack<\/p>/u);
    assert.ok(managedOverview.includes('Ownership remains explicit'), provider);
    assert.equal(managedOverview.includes(NO_ACTIVE_PACK), false, provider);
  }
  const managedVersions = provider => versions({ state: managedState(provider) });
  assert.deepEqual(labels(managedVersions('modrinth')), ['Switch modpack', 'Load exact version history']);
  assert.deepEqual(labels(managedVersions('github')), ['Switch modpack', 'Load this repository\'s releases', 'Switch modpack or source']);
  assert.deepEqual(labels(managedVersions('local')), ['Switch modpack', 'Review another exact version or source']);
  for (const provider of Object.keys(SOURCES)) {
    const html = managedVersions(provider);
    assert.ok(html.includes('Update, downgrade, or switch'), provider);
    assert.ok(html.includes(`Installed: ${SOURCES[provider].version}.`), provider);
    assert.equal(html.includes(NO_ACTIVE_PACK), false, provider);
  }

  const unmanagedOverview = overview({ state: UNMANAGED_STATE, status: 'ready', actionsAvailable: true });
  assert.deepEqual(labels(unmanagedOverview), ['Install modpack', 'Import files only']);
  assert.ok(unmanagedOverview.includes('No managed modpack is attached'));
  assert.equal(unmanagedOverview.includes(NO_ACTIVE_PACK), false);
  const unmanagedVersions = versions({ state: UNMANAGED_STATE });
  assert.deepEqual(labels(unmanagedVersions), ['Switch modpack', 'Review another exact version or source']);
  assert.ok(unmanagedVersions.includes('Update, downgrade, or switch'));
  assert.equal(unmanagedVersions.includes(NO_ACTIVE_PACK), false);
});

test('the Modpack page sends Install from Overview and Versions to an install on the existing server', () => {
  const page = source('src/routes/ModpackPage.svelte');
  const tag = name => {
    const start = page.indexOf(`<${name} `);
    assert.ok(start >= 0, name);
    return page.slice(start, page.indexOf('/>', start));
  };
  assert.ok(tag('ModpackOverview').includes('on:install={() => beginSource(\'install-existing\')}'));
  const versions = tag('ModpackVersionPanel');
  assert.ok(versions.includes('on:install={() => beginSource(\'install-existing\')}'));
  // A managed server's version actions are unchanged.
  assert.ok(versions.includes('on:switch={() => beginSource(\'switch\')}'));
  assert.ok(versions.includes('on:select={(event) => inspectSelection(event.detail.request, event.detail.chronologicalOperation, true)}'));
  assert.ok(versions.includes('on:github={reviewManagedGithub}'));
});
