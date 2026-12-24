const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const fsp = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const Module = require('node:module');
const { EventEmitter } = require('node:events');
const { Readable } = require('node:stream');
const https = require('node:https');
const http = require('node:http');

async function fixture(work, options = {}) {
  const root = await fsp.mkdtemp(path.join(os.tmpdir(), 'mc-session-legacy-'));
  const clientPath = path.join(root, 'client'); await fsp.mkdir(clientPath);
  const requests = [], hooks = [], agents = [], writes = [], launches = [], streams = [], transports = [];
  let releaseOpen = () => {};
  let signalOpen;
  const openStarted = new Promise(resolve => { signalOpen = resolve; });
  let manifestBeforeClose = false;
  const saved = { baseOrigin: 'https://saved.test:8443', sessionToken: 'memory-current', managementCertFingerprint: 'a'.repeat(64), binding: 'binding', bindingGeneration: 'generation', revision: 4 };
  let current = true;
  const assertCurrent = async () => { if (!current) throw new Error('saved binding changed'); };
  const context = Object.freeze({ ...saved, assertCurrent });
  const launcher = new EventEmitter();
  launcher.getStatus = () => ({}); launcher.loadAuthData = async () => ({success:true});
  launcher.launchMinecraftProper = async value => { launches.push(value); return {success:true}; };
  const originalLoad = Module._load, originalGet = https.get, originalHttpGet = http.get;
  const originalOpen = fs.open, originalCreateWriteStream = fs.createWriteStream, originalWriteFileSync = fs.writeFileSync;
  const modPath = path.join(clientPath, 'mods', 'a.jar');
  if (options.holdModOpen) {
    let heldOpen = false;
    fs.open = function(target, ...args) {
      if (target !== modPath || heldOpen) return originalOpen.call(this, target, ...args);
      heldOpen = true;
      releaseOpen = () => {
        releaseOpen = () => {};
        if (options.fileOpenFailure) args.at(-1)(Object.assign(new Error('fixture open refused'), { code: 'EACCES' }));
        else originalOpen.call(this, target, ...args);
      };
      signalOpen();
    };
  }
  fs.createWriteStream = function(target, ...args) {
    const stream = originalCreateWriteStream.call(this, target, ...args);
    if (target === modPath) streams.push(stream);
    return stream;
  };
  fs.writeFileSync = function(target, ...args) {
    if (target === path.join(clientPath, 'minecraft-core-manifests', 'a.jar.json')) {
      manifestBeforeClose ||= streams.some(stream => !stream.closed);
    }
    return originalWriteFileSync.call(this, target, ...args);
  };
  const modulePath = path.resolve(__dirname, '../electron/ipc/minecraft-launcher-handlers.cjs');
  Module._load = function(request, parent, isMain) {
    if (request === 'electron') return {app:{getPath:()=>root,getVersion:()=> 'test'},net:null,session:{defaultSession:null}};
    if (request.includes('logger-handlers.cjs')) return {getLoggerHandlers:()=>({debug(){},info(){},warn(){},error(){}})};
    if (request.includes('services/minecraft-launcher/index.cjs')) return {getMinecraftLauncher:()=>launcher};
    if (request.includes('services/minecraft-launcher/utils.cjs')) return {calculateFileChecksum:()=>'',calculateFileChecksumAsync:async()=>''};
    if (request.includes('app-store.cjs')) return {get:key=>key==='instances'?[{id:'registered',type:'client',path:clientPath}]:{},set:(...args)=>writes.push(args)};
    if (request.includes('config-manager.cjs')) return {getInstanceConfig:async()=>({primarySource:options.source||'server',fallbackSource:'modrinth'})};
    if (request.includes('tls-utils.cjs')) return {
      getPinnedHttpsAgent:async(...args)=>{agents.push(args);if(options.agentFailure)throw new Error('pin rejected');if(options.agentDrift)current=false;return {savedAgent:true};},
      getManagementHttpsAgent:async()=>assert.fail('registered runtime must not default TLS'),
      fetchPeerFingerprint:async()=>assert.fail('registered runtime must not discover pins')
    };
    if (request.includes('servers-dat.cjs')) return {ensureServersDat:async(...args)=>{options.onServers?.(args);return options.serversFailure?{success:false,error:'saved binding changed'}:{success:true};}};
    return originalLoad(request,parent,isMain);
  };
  https.get = (url, requestOptions, callback) => {
    requests.push({url,options:requestOptions});
    const request = new EventEmitter();request.setTimeout=(_milliseconds, handler)=>{request.timeout=handler;};request.abort=()=>{};
    transports.push({url,request});
    process.nextTick(()=>{
      const health = url.endsWith('/health');
      if (!health && options.requestError) {
        request.emit('error', Object.assign(new Error('fixture transport failed'), {code:'ECONNRESET'}));
        request.emit('error', new Error('duplicate transport failure'));
        return;
      }
      if (!health && options.timeout) { request.timeout(); return; }
      const response=Readable.from([options.body || 'denied']);
      response.statusCode=health?200:options.redirectStatus && !url.endsWith('/redirected.jar')?302:options.redirectStatus || options.statusCode || 401;
      response.headers=response.statusCode===302?{location:'/api/mods/download/redirected.jar'}:{};
      callback(response);
      if (!health && options.responseError) response.destroy(new Error('fixture response failed'));
    });
    return request;
  };
  http.get = https.get;
  delete require.cache[modulePath];
  try {
    const {createMinecraftLauncherHandlers}=require(modulePath);
    const handlers=createMinecraftLauncherHandlers({isDestroyed:()=>false,webContents:{send(){}}},{
      acquireLegacyManagementContext:async value=>{hooks.push(value);if(options.acquireFailure)throw new Error('unregistered authority');return context;}
    });
    await work({handlers,clientPath,requests,hooks,agents,writes,launches,context,streams,transports,openStarted,releaseOpen:()=>releaseOpen(),manifestBeforeClose:()=>manifestBeforeClose,setStale:()=>{current=false;}});
  } finally {
    releaseOpen();
    await Promise.all(streams.map(stream => stream.closed ? undefined : new Promise(resolve => {stream.once('close',resolve);stream.destroy();})));
    https.get=originalGet;http.get=originalHttpGet;Module._load=originalLoad;fs.open=originalOpen;fs.createWriteStream=originalCreateWriteStream;fs.writeFileSync=originalWriteFileSync;delete require.cache[modulePath];await fsp.rm(root,{recursive:true,force:true});
  }
}
const forged = {serverIp:'forged.test',serverPort:'9443',serverProtocol:'https',sessionToken:'renderer-forged',managementCertFingerprint:'b'.repeat(64),registered:true};

test('asset401 dispatch uses main saved origin/token/pin exactly once, never renderer authority or replay',()=>fixture(async f=>{
  const result=await f.handlers['minecraft-download-assets']({}, {clientPath:f.clientPath,type:'shaderpacks',requiredItems:[{fileName:'a.zip'}],serverInfo:forged});
  assert.equal(result.success,false);assert.deepEqual(f.hooks,[f.clientPath]);assert.equal(f.requests.length,1);
  assert.equal(f.requests[0].url,'https://saved.test:8443/api/assets/download/shaderpacks/a.zip');
  assert.deepEqual(f.requests[0].options.headers,{'X-Session-Token':'memory-current'});
  assert.deepEqual(f.agents,[['saved.test','8443','a'.repeat(64)]]);assert.deepEqual(f.writes,[]);
}));
test('server mod401 uses one retained main context without content replay',()=>fixture(async f=>{
  await fsp.mkdir(path.join(f.clientPath,'mods'));
  const result=await f.handlers['minecraft-download-mods']({}, {clientPath:f.clientPath,requiredMods:[{fileName:'a.jar',downloadUrl:'/api/mods/download/a.jar'}],serverInfo:forged});
  assert.equal(result.success,false);assert.deepEqual(f.hooks,[f.clientPath]);
  const content=f.requests.filter(r=>r.url.includes('/api/mods/download/'));
  assert.equal(content.length,1);assert.equal(content[0].url,'https://saved.test:8443/api/mods/download/a.jar');
  assert.deepEqual(content[0].options.headers,{'X-Session-Token':'memory-current'});
  assert.ok(f.requests.filter(r=>r.url.endsWith('/health')).every(r=>!r.options.headers));
}));

for (const [name, options, checksum] of [
  ['HTTP 401', {}, null],
  ['duplicate request errors', {requestError:true}, null],
  ['request timeout', {timeout:true}, null],
  ['redirect HTTP 401', {redirectStatus:401}, null],
  ['response stream failure', {statusCode:200,responseError:true}, null],
  ['file open failure', {statusCode:200,fileOpenFailure:true}, null],
  ['checksum mismatch', {statusCode:200}, 'expected-checksum']
]) test(`selected-source ${name} waits for a held file open and removes no sibling or late partial`, {timeout:5000}, ()=>fixture(async f=>{
  const mods = path.join(f.clientPath,'mods');
  await fsp.mkdir(mods);
  await fsp.writeFile(path.join(mods,'unrelated.jar'),'keep this file');
  let settled = false;
  const pending = f.handlers['minecraft-download-mods']({}, {clientPath:f.clientPath,requiredMods:[{fileName:'a.jar',downloadUrl:'/api/mods/download/a.jar',...(checksum?{checksum}:{})}],serverInfo:forged});
  pending.then(()=>{settled=true;},()=>{settled=true;});
  await f.openStarted;
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(settled,false,'handler cannot settle while the target may still open');
  f.releaseOpen();
  const result = await pending;
  assert.equal(result.success,false);
  assert.ok(f.streams.every(stream=>stream.closed),'all attempt streams have closed');
  assert.equal(fs.existsSync(path.join(mods,'a.jar')),false);
  assert.equal(fs.readFileSync(path.join(mods,'unrelated.jar'),'utf8'),'keep this file');
  assert.equal(fs.existsSync(path.join(f.clientPath,'minecraft-core-manifests','a.jar.json')),false);
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(fs.existsSync(path.join(mods,'a.jar')),false,'no late empty file appears');
  assert.equal(f.requests.filter(request=>request.url.includes('/api/mods/download/')).length,options.redirectStatus?2:1);
  assert.deepEqual(f.hooks,[f.clientPath],'one retained management context');
},{...options,holdModOpen:true}));

for (const redirected of [false,true]) test(`selected-source ${redirected?'redirect ':''}success closes before publication and ignores late transport errors`, {timeout:5000}, ()=>fixture(async f=>{
  await fsp.mkdir(path.join(f.clientPath,'mods'));
  const pending=f.handlers['minecraft-download-mods']({}, {clientPath:f.clientPath,requiredMods:[{fileName:'a.jar',downloadUrl:'/api/mods/download/a.jar'}],serverInfo:forged});
  await f.openStarted;
  f.releaseOpen();
  const result=await pending;
  assert.equal(result.success,true);
  assert.equal(f.streams.length,redirected?2:1);
  assert.ok(f.streams.every(stream=>stream.closed));
  assert.equal(f.manifestBeforeClose(),false);
  assert.equal(fs.readFileSync(path.join(f.clientPath,'mods','a.jar'),'utf8'),'fixture jar bytes');
  assert.equal(JSON.parse(fs.readFileSync(path.join(f.clientPath,'minecraft-core-manifests','a.jar.json'),'utf8')).source,'server');
  assert.equal(f.requests.filter(request=>request.url.includes('/api/mods/download/')).length,redirected?2:1);
  for (const {url,request} of f.transports) if (url.includes('/api/mods/download/')) {
    request.emit('error',new Error('late error after success'));
    request.timeout?.();
  }
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(fs.readFileSync(path.join(f.clientPath,'mods','a.jar'),'utf8'),'fixture jar bytes');
},{holdModOpen:true,statusCode:200,...(redirected?{redirectStatus:200}:{}),body:'fixture jar bytes'}));

test('a refused write-stream open preserves a prior mod that this attempt never opened', {timeout:5000}, ()=>fixture(async f=>{
  const modPath=path.join(f.clientPath,'mods','a.jar');
  await fsp.mkdir(path.dirname(modPath));
  await fsp.writeFile(modPath,'prior mod bytes');
  const pending=f.handlers['minecraft-download-mods']({}, {clientPath:f.clientPath,requiredMods:[{fileName:'a.jar',downloadUrl:'/api/mods/download/a.jar',checksum:'different-required-checksum'}],serverInfo:forged});
  await f.openStarted;
  f.releaseOpen();
  assert.equal((await pending).success,false);
  assert.equal(fs.readFileSync(modPath,'utf8'),'prior mod bytes');
  assert.ok(f.streams.every(stream=>stream.closed));
},{holdModOpen:true,fileOpenFailure:true,statusCode:200}));
for(const mode of ['agentFailure','agentDrift','acquireFailure'])test(`${mode} stops asset work before directories/network and cannot forge private context`,()=>fixture(async f=>{
  const result=await f.handlers['minecraft-download-assets']({}, {clientPath:f.clientPath,type:'shaderpacks',requiredItems:[{fileName:'a.zip'}],serverInfo:forged});
  assert.equal(result.success,false);assert.equal(f.requests.length,0);assert.deepEqual(fs.readdirSync(f.clientPath),[]);assert.deepEqual(f.writes,[]);
},{[mode]:true}));
test('unknown client path fails existing gate before acquiring authority',()=>fixture(async f=>{
  const result=await f.handlers['minecraft-download-assets']({}, {clientPath:path.join(f.clientPath,'unknown'),type:'shaderpacks',requiredItems:[{fileName:'a.zip'}],serverInfo:forged});
  assert.equal(result.success,false);assert.deepEqual(f.hooks,[]);assert.equal(f.requests.length,0);
}));
test('legacy server-list failure stops marker and launch, using the main internal prepared assertion',()=>fixture(async f=>{
  const result=await f.handlers['minecraft-launch']({}, {clientPath:f.clientPath,minecraftVersion:'1.20.1',serverIp:'forged.test',managementPort:'9443',serverInfo:forged});
  assert.equal(result.success,false);assert.deepEqual(f.hooks,[f.clientPath]);assert.deepEqual(f.launches,[]);assert.equal(fs.existsSync(path.join(f.clientPath,'.servers-initialized')),false);
},{serversFailure:true,onServers:args=>{assert.equal(args[1],'saved.test');assert.equal(args[2],'8443');assert.equal(args[6],'memory-current');assert.equal(args[8],'a'.repeat(64));assert.equal(typeof args[9].assertCurrent,'function');assert.deepEqual(args[9].agent,{savedAgent:true});}}));
test('game-port-only launch needs no management authority',()=>fixture(async f=>{
  const result=await f.handlers['minecraft-launch']({}, {clientPath:f.clientPath,minecraftVersion:'1.20.1',serverIp:'game.test',serverPort:'25565',managementPort:'9443',serverInfo:forged});
  assert.equal(result.success,true);assert.deepEqual(f.hooks,[]);assert.equal(f.launches.length,1);
}));
test('external asset metadata cannot forge a management-origin plaintext exception',()=>fixture(async f=>{
  const result=await f.handlers['minecraft-download-assets']({}, {clientPath:f.clientPath,type:'shaderpacks',requiredItems:[{fileName:'a.zip',downloadUrl:'http://forged.test:9443/a.zip'}],serverInfo:{...forged,serverProtocol:'http'}});
  assert.equal(result.success,false);assert.deepEqual(f.hooks,[]);assert.deepEqual(f.requests,[]);
}));
