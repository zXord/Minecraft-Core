// Real client-compiled ModpackPage -> ArchiveGuidedReview -> ModpackPlanReview.
// Only the IPC boundary is mocked: production backend tests establish the risk
// token's authority; these browser checks establish visible consent and routing.
// No Electron app, dev server, network, Minecraft runtime or production build.
import { expect, test } from '@playwright/test';
import fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { build } from 'esbuild';
import { compile } from 'svelte/compiler';

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..');
const PREVIOUS = { minecraftVersion: '1.21.1', loaderFamily: 'fabric', loaderVersion: '0.16.14', javaMajor: 21, os: 'win32', architecture: 'x64' };
const OLDER = { ...PREVIOUS, minecraftVersion: '1.20.1', loaderVersion: '0.15.11', javaMajor: 17 };
const ACK_LABEL = 'I understand this runtime change can make the retained world incompatible or damage its data.';
let bundle;
let componentCss;

test.beforeAll(async () => {
  const styles = [];
  const fixture = `<script>
    import ModpackPage from './src/routes/ModpackPage.svelte';
    const currentInstance = { id: 'retained-risk-server', type: 'server', name: 'Retained world fixture', path: 'C:/QA/RetainedWorld' };
  </script><ModpackPage {currentInstance} serverPath={currentInstance.path} />`;
  const result = await build({
    absWorkingDir: ROOT,
    stdin: { resolveDir: ROOT, contents: `import Fixture from 'retained-risk-fixture'; import { mount } from 'svelte'; mount(Fixture, { target: document.querySelector('#fixture') });` },
    bundle: true, write: false, platform: 'browser', format: 'iife', conditions: ['browser'],
    plugins: [{ name: 'real-retained-runtime-flow', setup(builder) {
      builder.onResolve({ filter: /^retained-risk-fixture$/ }, () => ({ path: 'RetainedRiskFixture.svelte', namespace: 'fixture' }));
      builder.onLoad({ filter: /./, namespace: 'fixture' }, () => ({
        contents: compile(fixture, { filename: path.join(ROOT, 'RetainedRiskFixture.svelte'), generate: 'client', css: 'external' }).js.code,
        resolveDir: ROOT
      }));
      builder.onLoad({ filter: /\.svelte$/, namespace: 'file' }, async ({ path: filename }) => {
        const component = compile(await fs.readFile(filename, 'utf8'), { filename, generate: 'client', css: 'external' });
        if (component.css) styles.push(component.css.code.replace(/@import[^;]+;/gu, ''));
        return { contents: component.js.code, resolveDir: path.dirname(filename) };
      });
    } }]
  });
  bundle = result.outputFiles[0].text;
  componentCss = await fs.readFile(path.join(ROOT, 'src/components/modpacks/modpack-ui.css'), 'utf8') + styles.join('\n');
});

test.beforeEach(async ({ page }) => {
  await page.route('**/*', route => route.abort());
  await page.setContent('<!doctype html><title>Retained world consent</title><main id="fixture"></main>');
  await page.addStyleTag({ content: `body { background: #17191d; color: #eee; font-family: system-ui; } #fixture { max-width: 1040px; margin: 24px auto; } ${componentCss}` });
  const errors = [];
  page.on('pageerror', error => errors.push(error.message));
  page.runtimeRiskErrors = errors;
});

test.afterEach(async ({ page }) => { expect(page.runtimeRiskErrors).toEqual([]); });

async function openFixture(page, options = {}) {
  await page.evaluate(({ previous, target, options }) => {
    const clone = value => structuredClone(value);
    const s = window.runtimeRiskTest = {
      requests: [], riskResponses: [], acceptedPlans: [], inspections: 0, tokens: new Map(),
      previous, target, kind: 'downgrade', conflict: false, manualRuntime: false, ...options
    };
    const ok = value => ({ ok: true, value });
    window.electron = {
      on() {}, removeListener() {},
      async invoke(channel, request = {}) {
        s.requests.push({ channel, request: clone(request) });
        if (channel === 'modpacks:get-state') return ok({
          schemaVersion: 1, modpackManaged: false, lifecycleMode: 'files-only',
          source: { provider: 'local', title: 'Previously uninstalled pack', version: 'retained' },
          runtime: null, installedAt: '2026-10-31T12:00:00.000Z', contentRevision: 2,
          managedFileCount: 0, provenance: { classification: 'uninstalled' }
        });
        if (channel === 'modpacks:get-active-jobs') return ok({ serverId: request.serverId, items: [] });
        if (['modpacks:list-history', 'modpacks:list-notifications'].includes(channel)) return ok({ items: [], nextCursor: null });
        if (channel === 'modpacks:list-recovery') return ok([]);
        if (channel === 'modpacks:cancel-inspection') return ok(true);
        if (channel === 'modpacks:select-local-archive') return ok({ selectionId: 'local-risk-archive', displayName: 'Retained world pack.zip' });
        if (channel === 'modpacks:inspect') return ok({
          inspectionId: `retained-inspection-${++s.inspections}`, archiveFamily: 'zip', integrity: 'tested',
          rootCandidates: [], selectedRoot: null, warnings: [],
          classification: { kind: s.manualRuntime ? 'ambiguous-or-unknown' : 'prepared-server-pack', confidence: 'exact', blocked: false,
            runtime: s.manualRuntime ? null : clone(s.target) }
        });
        if (channel === 'modpacks:preflight') {
          if (request.operationKind !== 'install-existing' || request.instanceId !== 'retained-risk-server') {
            throw new Error('Inactive reinstall must review the existing server');
          }
          const targetRuntime = { ...s.target, ...request.selections.runtimeChoice };
          const context = JSON.stringify([request.inspectionId, request.instanceId, targetRuntime]);
          if (!s.tokens.has(context)) s.tokens.set(context, (s.tokens.size + 1).toString(16).padStart(64, '0'));
          const acknowledgementId = s.tokens.get(context);
          const runtimeRisk = { kind: s.kind, sourceRuntime: clone(s.previous), targetRuntime, acknowledgementId };
          if (request.selections.acknowledgeRetainedWorldRisk !== acknowledgementId) {
            const response = { requiresRuntimeRiskReview: true, runtimeRisk };
            s.riskResponses.push(clone(response));
            return ok(response);
          }
          if (s.conflict && request.selections.conflictChoices?.paths?.['retained-config']?.choice !== 'keep-mine') {
            return ok({ requiresConflictReview: true, conflicts: [{
              id: 'retained-config', label: 'config/retained.properties', role: 'configuration',
              reason: 'both-changed', protected: false, allowedChoices: ['keep-mine', 'use-pack'], alternateOptions: []
            }] });
          }
          const { acknowledgementId: _token, ...publicRisk } = runtimeRisk;
          const result = {
            planId: `retained-plan-${s.acceptedPlans.length + 1}`, planFingerprint: 'f'.repeat(64),
            planView: { title: 'Reviewed retained-world installation', source: { provider: 'local', version: 'selected' },
              runtime: { minecraft: targetRuntime.minecraftVersion, loader: targetRuntime.loaderFamily, loaderVersion: targetRuntime.loaderVersion, java: targetRuntime.javaMajor },
              runtimeRisk: publicRisk, changes: { added: 2, changed: 0, removed: 0, preserved: 14 }, warnings: [], blockers: [] }
          };
          s.acceptedPlans.push(clone(result));
          return ok(result);
        }
        throw new Error(`Unexpected IPC: ${channel}`);
      }
    };
  }, { previous: PREVIOUS, target: OLDER, options });
  await page.addScriptTag({ content: bundle });
  await expect(page.getByRole('region', { name: 'Modpack overview' })).toContainText('files-only');
  await expect(page.getByRole('button', { name: 'Install modpack', exact: true })).toBeEnabled();
  await page.getByRole('button', { name: 'Install modpack', exact: true }).click();
  await chooseLocalArchive(page);
}

async function chooseLocalArchive(page) {
  await page.getByRole('button', { name: /Local archive/u }).click();
  await expect(page.getByRole('heading', { name: 'Inspect evidence before installation' })).toBeVisible();
}

const review = page => page.getByRole('button', { name: 'Review planned changes', exact: true });
const warning = page => page.getByRole('region', { name: 'Retained world compatibility', exact: true });
const consent = page => page.getByRole('checkbox', { name: ACK_LABEL, exact: true });
const preflights = page => page.evaluate(() => window.runtimeRiskTest.requests.filter(item => item.channel === 'modpacks:preflight').map(item => item.request));
const risks = page => page.evaluate(() => window.runtimeRiskTest.riskResponses);

async function expectConsentGate(page) {
  await expect(warning(page)).toBeVisible();
  await expect(warning(page)).toContainText('retained world incompatible or damage its data');
  await expect(consent(page)).not.toBeChecked();
  await expect(review(page)).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Start reviewed operation', exact: true })).toHaveCount(0);
  await expect(page.getByRole('button', { name: 'Install this exact reviewed plan', exact: true })).toHaveCount(0);
  expect(await page.evaluate(() => window.runtimeRiskTest.acceptedPlans)).toEqual([]);
}

for (const scenario of [
  { name: 'older Minecraft', kind: 'downgrade', previous: PREVIOUS, target: OLDER, conflict: true },
  { name: 'another loader family', kind: 'loader-change', previous: PREVIOUS, target: { ...PREVIOUS, loaderFamily: 'quilt', loaderVersion: '0.27.1' } },
  { name: 'missing uninstall runtime history', kind: 'unknown-runtime', previous: null, target: OLDER }
]) test(`files-only reinstall requires visible consent for ${scenario.name} before final review`, async ({ page }) => {
  await openFixture(page, scenario);
  await review(page).click();
  await expectConsentGate(page);
  const issued = (await risks(page))[0];
  expect(issued).toMatchObject({ requiresRuntimeRiskReview: true, runtimeRisk: { kind: scenario.kind } });
  expect(issued.planId).toBeUndefined();
  expect((await preflights(page))[0].selections).not.toHaveProperty('acknowledgeRetainedWorldRisk');
  if (scenario.previous) {
    await expect(warning(page)).toContainText(`Previous runtime: Minecraft ${scenario.previous.minecraftVersion} · ${scenario.previous.loaderFamily} ${scenario.previous.loaderVersion}`);
  } else {
    await expect(warning(page)).toContainText('The previous runtime is unavailable. Compatibility with the retained world cannot be established.');
  }
  await expect(warning(page)).toContainText(`Selected runtime: Minecraft ${scenario.target.minecraftVersion} · ${scenario.target.loaderFamily} ${scenario.target.loaderVersion}`);
  await expect(warning(page)).not.toContainText(issued.runtimeRisk.acknowledgementId);
  await consent(page).check();
  await expect(review(page)).toBeEnabled();
  await review(page).click();
  if (scenario.conflict) {
    await expect(page.getByRole('region', { name: 'Conflict choices' })).toBeVisible();
    await expect(consent(page)).toBeChecked();
    await page.getByRole('combobox', { name: 'Resolution for config/retained.properties', exact: true }).selectOption('keep-mine');
    await page.getByRole('button', { name: 'Re-run review with conflict choices', exact: true }).click();
  }
  await expect(page.getByRole('button', { name: 'Start reviewed operation', exact: true })).toBeVisible();
  await expect(warning(page)).toContainText('Reviewed compatibility with the retained world');
  await expect(warning(page)).toContainText('You acknowledged that this runtime change');
  await expect(warning(page)).toContainText(scenario.target.minecraftVersion);
  await expect(consent(page)).toHaveCount(0);
  const calls = await preflights(page);
  expect(calls).toHaveLength(scenario.conflict ? 3 : 2);
  for (const call of calls.slice(1)) {
    expect(call.operationKind).toBe('install-existing');
    expect(call.selections.acknowledgeRetainedWorldRisk).toBe(issued.runtimeRisk.acknowledgementId);
    expect(call.selections.acknowledgeDowngradeWorldRisk).toBe(false);
  }
  expect(await page.evaluate(() => window.runtimeRiskTest.requests.filter(item => item.channel === 'modpacks:start-operation'))).toEqual([]);
});

test('choosing another archive clears consent and requires its new inspection token', async ({ page }) => {
  await openFixture(page);
  await review(page).click();
  await expectConsentGate(page);
  await consent(page).check();
  await page.getByRole('button', { name: 'Choose another asset', exact: true }).click();
  await chooseLocalArchive(page);
  await expect(warning(page)).toHaveCount(0);
  await review(page).click();
  await expectConsentGate(page);
  const responses = await risks(page);
  expect(responses).toHaveLength(2);
  expect(responses[1].runtimeRisk.acknowledgementId).not.toBe(responses[0].runtimeRisk.acknowledgementId);
  const calls = await preflights(page);
  expect(calls[1].inspectionId).not.toBe(calls[0].inspectionId);
  expect(calls[1].selections).not.toHaveProperty('acknowledgeRetainedWorldRisk');
});

test('editing the selected runtime clears consent within the same mounted review', async ({ page }) => {
  await openFixture(page, { manualRuntime: true });
  const runtime = page.getByRole('group', { name: 'Enter the exact runtime', exact: true });
  await runtime.getByRole('textbox', { name: /Minecraft version/u }).fill('1.20.1');
  await runtime.getByRole('combobox', { name: /Loader family/u }).selectOption('fabric');
  await runtime.getByRole('textbox', { name: /Loader version/u }).fill('0.15.11');
  await review(page).click();
  await expectConsentGate(page);
  await consent(page).check();
  await expect(review(page)).toBeEnabled();
  await runtime.getByRole('textbox', { name: /Loader version/u }).fill('0.14.0');
  await expect(warning(page)).toHaveCount(0);
  await review(page).click();
  await expectConsentGate(page);
  await expect(warning(page)).toContainText('fabric 0.14.0');
  const calls = await preflights(page);
  expect(calls[1].inspectionId).toBe(calls[0].inspectionId);
  expect(calls[1].selections.runtimeChoice.loaderVersion).toBe('0.14.0');
  expect(calls[1].selections).not.toHaveProperty('acknowledgeRetainedWorldRisk');
  const responses = await risks(page);
  expect(responses[1].runtimeRisk.acknowledgementId).not.toBe(responses[0].runtimeRisk.acknowledgementId);
});
