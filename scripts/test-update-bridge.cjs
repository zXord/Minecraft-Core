'use strict';
// Exercise the real 26.6.1 updater against the staged files. Only redirect
// its HTTP transport to loopback and capture the Windows process handoff.
// This must never execute an installer, touch an existing profile or publish.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');
const { once } = require('node:events');
const { NsisUpdater } = require('electron-updater/out/NsisUpdater');
const { ElectronHttpExecutor } = require('electron-updater/out/electronHttpExecutor');
const { EXPECTED_APP_UPDATE_CONFIG, rustVersion, verifyReleaseArtifacts } = require('./verify-release-artifacts.cjs');

const legacy = '26.6.1';
const config = EXPECTED_APP_UPDATE_CONFIG;
const releases = `/${config.owner}/${config.repo}/releases`;

async function exercise(distRoot, { version, installer, latestYml, blockmap }, mode) {
  // GitHub can put an alpha first in the Atom feed while /latest still
  // identifies the public stable version used by installed launchers.
  const pendingAlpha = mode === 'alpha-first';
  const latest = pendingAlpha ? legacy : version;
  const tag = `v${latest}`;
  const download = `${releases}/download/${tag}/`;
  const installerPath = download + installer.name;
  const files = new Map([installer, latestYml, blockmap].map(f => [download + f.name, f]));
  const requests = [];
  const spawned = [];
  const temp = fs.mkdtempDisposableSync(path.join(os.tmpdir(), 'mc-legacy-feed-'));
  const server = http.createServer((req, res) => {
    const pathname = new URL(req.url, 'http://127.0.0.1').pathname;
    requests.push(pathname);
    if (pathname === `${releases}.atom`) {
      res.setHeader('Content-Type', 'application/atom+xml');
      const entry = (name, ref) => `<entry><title>${name}</title><link href="https://github.com${releases}/tag/${ref}"/><content>Upgrade</content></entry>`;
      const alpha = pendingAlpha ? entry('Core Launcher Alpha', `v${version}-alpha.1`) : '';
      res.end(`<feed>${alpha}${entry('Stable', tag)}</feed>`);
    } else if (pathname === `${releases}/latest`) {
      res.setHeader('Content-Type', 'application/json');
      res.end(JSON.stringify({ tag_name: tag }));
    } else if (files.has(pathname)) {
      const file = files.get(pathname);
      let bytes = fs.readFileSync(path.join(distRoot, file.name));
      if (pendingAlpha && file === latestYml) {
        bytes = Buffer.from(bytes.toString('utf8').replaceAll(version, legacy));
      }
      if (mode === 'changed' && pathname === installerPath) bytes[bytes.length - 1] ^= 1;
      res.setHeader('Content-Length', bytes.length);
      res.end(bytes);
    } else {
      // The old release and its differential download metadata can be gone.
      res.writeHead(404);
      res.end();
    }
  });
  try {
    server.listen(0, '127.0.0.1');
    await once(server, 'listening');
    const app = {
      name: 'Minecraft Core', version: mode === 'current' ? version : legacy, isPackaged: true,
      appUpdateConfigPath: path.join(temp.path, 'app-update.yml'),
      baseCachePath: temp.path, userDataPath: temp.path,
      whenReady: async () => {}
    };
    fs.writeFileSync(app.appUpdateConfigPath, Object.entries(config).map(([k, v]) => `${k}: ${v}\n`).join(''));
    const updater = new NsisUpdater(null, app);
    updater.autoDownload = false;
    updater.autoInstallOnAppQuit = false;
    updater.disableWebInstaller = true;
    updater.disableDifferentialDownload = mode !== 'missing-old';
    updater.logger = null;
    const executor = new ElectronHttpExecutor();
    executor.createRequest = (options, callback) => {
      assert.equal(options.protocol, 'https:');
      assert.equal(options.hostname, 'github.com');
      assert.ok(options.path.startsWith(releases));
      return http.request({ hostname: '127.0.0.1', port: server.address().port, path: options.path, headers: options.headers }, callback);
    };
    updater.httpExecutor = executor;
    updater.spawnLog = async (exe, args) => { spawned.push({ exe, args }); };
    const result = await updater.checkForUpdates();
    assert.equal(result.updateInfo.version, latest);
    assert.equal(result.isUpdateAvailable, !pendingAlpha && mode !== 'current');
    assert.equal(requests.some(p => p.includes('-alpha.')), false);
    assert.ok(requests.includes(`${releases}.atom`) && requests.includes(`${releases}/latest`));
    assert.ok(requests.includes(download + 'latest.yml'));
    if (pendingAlpha || mode === 'current') {
      assert.equal(requests.some(p => p.endsWith('.exe')), false);
    } else if (mode === 'changed') {
      await assert.rejects(updater.downloadUpdate(), /sha512 checksum mismatch/iu);
      assert.equal(updater.installerPath, null);
    } else {
      const [exe] = await updater.downloadUpdate();
      assert.equal(path.basename(exe), installer.name);
      assert.ok(exe.startsWith(temp.path + path.sep));
      assert.ok(fs.readFileSync(exe).equals(fs.readFileSync(path.join(distRoot, installer.name))));
      if (mode === 'missing-old') {
        assert.ok(requests.some(p => p.includes(`/v${legacy}/`) && p.endsWith('.blockmap')));
      }
      assert.equal(requests.filter(p => p === installerPath).length, 1);
      // The nonsilent quitAndInstall(false, true) path delegates here.
      assert.equal(updater.install(false, updater.autoRunAppAfterInstall), true);
      assert.deepEqual(spawned, [{ exe, args: ['--updated', '--force-run'] }]);
      return;
    }
    assert.deepEqual(spawned, []);
  } finally {
    server.closeAllConnections();
    server.close();
    temp.remove();
  }
}

async function testBridge(distRoot) {
  assert.equal(process.platform, 'win32', 'Run the compatibility check on Windows');
  assert.equal(require('electron-updater/package.json').version, '6.6.2');
  const artifacts = verifyReleaseArtifacts({ distRoot, version: rustVersion() });
  for (const mode of ['alpha-first', 'full', 'missing-old', 'current', 'changed']) {
    await exercise(distRoot, artifacts, mode);
    console.log(mode === 'alpha-first' ? 'PASS legacy updater stays on its stable release while the alpha is newest'
      : `PASS updater ${legacy} -> ${artifacts.version}, ${mode}`);
  }
}

module.exports = { testBridge };
if (require.main === module) {
  testBridge(process.argv[2]).catch(error => { console.error(error); process.exitCode = 1; });
}
