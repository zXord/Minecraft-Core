// Integration test only. Run the two existing Electron management modules
// against the native peer, with user data and process discovery isolated.
const { createRequire, Module } = require('node:module');
const assert = require('node:assert/strict');
const path = require('node:path');
const https = require('node:https');
const fs = require('node:fs');
const reference = createRequire(path.join(process.env.MC_QA_REFERENCE || path.resolve(__dirname, '../../..'), 'package.json'));
const root = process.cwd();
const version = reference('./package.json').version;
const options = JSON.parse(fs.readFileSync(0,'utf8'));
const load = Module._load;
const quiet = () => {};
const blocked = () => { throw new Error('External requests are unavailable in this test'); };
global.fetch = blocked;
Module._load = function (request, parent, isMain) {
  if (request === 'electron') {
    return { app: { getVersion: () => version, getPath: () => root, setPath: quiet }, safeStorage: {isEncryptionAvailable: () => false} };
  }
  if (request.endsWith('/logger-handlers.cjs')) return {getLoggerHandlers: () => ({debug:quiet, info:quiet, warn:quiet, error:quiet})};
  if (request.endsWith('/app-store.cjs')) return {get: key => key === 'instances' ? [] : undefined};
  if (request.endsWith('/server-manager.cjs')) return {getServerState: () => ({isRunning:false})};
  if (request.endsWith('/system-metrics.cjs')) return {getLastMetrics: () => ({})};
  if (request.endsWith('/fetch.cjs')) return {fetch:blocked};
  return load.call(this, request, parent, isMain);
};
console.log = console.info = console.warn = quiet;
setTimeout(() => process.exit(2), 20000).unref();

async function readFromNative() {
  const { ManagementSessionBroker } = reference('./electron/services/management-session-broker.cjs');
  const { getPinnedHttpsAgent } = reference('./electron/utils/tls-utils.cjs');
  const broker = new ManagementSessionBroker({
    getPinnedHttpsAgent,
    resolveClient: async id => ({clientId:id, clientPath:root}),
    readClientConfig: async () => ({
      clientId:'guest',clientName:'Guest',serverProtocol:'https',serverIp:'127.0.0.1',serverPort:options.port,
      inviteSecret:options.secret,managementCertFingerprint:options.pin
    })
  });
  try {
    const {response} = await broker.readServerInfo('guest');
    assert.equal(response.appVersion, version);
    assert.equal(response.minecraftVersion, '1.21.1');
    assert.equal(response.minecraftServerStatus, 'stopped');
    assert.equal(response.clientModpack, null);
    assert.equal(response.requiredMods[0].fileName, 'Example.jar');
    assert.equal(response.requiredMods[0].checksum, '900150983cd24fb0d6963f7d28e17f72');
    assert.equal(response.serverProperties['online-mode'], 'false');
  } finally { broker.dispose(); }
}

function serveNativeClient(){
  const {ManagementServer,configureClientModpackResolver} = reference('./electron/services/management-server.cjs');
  configureClientModpackResolver(async () => null);
  const api = new ManagementServer('server-qa');
  api.serverPath = root;
  api.setInviteSecret(options.secret);
  api.checkMinecraftServerStatus = async () => 'running';
  api.appVersion = version;
  const server = https.createServer({key:options.key,cert:options.cert},api.app);
  server.listen(0, '127.0.0.1', () => process.stdout.write(String(server.address().port)+'\n'));
}
if(options.role === 'host') serveNativeClient();
else readFromNative().then(() => process.exit(0)).catch(error => {
  console.error(error.stack);
  process.exit(1);
});
