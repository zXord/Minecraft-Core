'use strict';

const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const { execFile, spawn } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { promisify } = require('node:util');
const test = require('node:test');
const { killOwnedElectronTree } = require('../e2e/fixtures/owned-electron-tree.cjs');

function fixture() {
  const child = Object.assign(new EventEmitter(), {
    pid: 43210, killed: false, exitCode: null, signalCode: null,
    kill() { throw new Error('Direct launcher kill leaves its Windows descendant alive'); }
  });
  let closed = 0;
  return { child, app: { process: () => child, async close() { closed += 1; } }, closed: () => closed };
}

test('Windows crash termination targets the owned tree and observes an immediate close', async () => {
  const f = fixture();
  let invoked = false;
  await killOwnedElectronTree(f.app, { platform: 'win32', timeoutMs: 100, execFile(command, args, options, callback) {
    invoked = true;
    assert.equal(path.win32.basename(command).toLowerCase(), 'taskkill.exe');
    assert.equal(path.win32.dirname(command).toLowerCase(), path.win32.join(process.env.SystemRoot || 'C:\\Windows', 'System32').toLowerCase());
    assert.deepEqual(args, ['/PID', '43210', '/T', '/F']);
    assert.equal(options.shell, false);
    assert.equal(options.windowsHide, true);
    assert.equal(options.timeout, 100);
    // A fast termination may close inherited pipes before execFile's callback.
    f.child.emit('close', 1, null);
    callback(null, '', '');
  } });
  assert.equal(invoked, true);
  assert.equal(f.closed(), 1);
  assert.equal(f.child.listenerCount('close'), 0);
  assert.equal(f.child.listenerCount('error'), 0);
});

test('Windows termination failure is surfaced without requesting graceful app shutdown', async () => {
  const f = fixture();
  await assert.rejects(killOwnedElectronTree(f.app, {
    platform: 'win32', timeoutMs: 100,
    execFile(_command, _args, _options, callback) { callback(Object.assign(new Error('Access denied'), { code: 5 }), '', 'Access denied'); }
  }), error => error.code === 'E2E_ELECTRON_TREE_TERMINATION_FAILED' && error.pid === 43210 && /Access denied/u.test(error.message));
  assert.equal(f.closed(), 0);
  assert.equal(f.child.listenerCount('close'), 0);
  assert.equal(f.child.listenerCount('error'), 0);
});

for (const stalled of ['tree command', 'inherited pipes']) {
  test(`Windows crash termination has a finite deadline for ${stalled}`, async () => {
    const f = fixture();
    await assert.rejects(killOwnedElectronTree(f.app, {
      platform: 'win32', timeoutMs: 20,
      execFile(_command, _args, _options, callback) { if (stalled === 'inherited pipes') callback(null, '', ''); }
    }), error => error.code === 'E2E_ELECTRON_TREE_TERMINATION_TIMEOUT' && error.pid === 43210);
    assert.equal(f.closed(), 0);
    assert.equal(f.child.listenerCount('close'), 0);
    assert.equal(f.child.listenerCount('error'), 0);
  });
}

test('successful tree termination still waits for bounded Playwright cleanup', async () => {
  const f = fixture();
  f.app.close = () => new Promise(() => {});
  await assert.rejects(killOwnedElectronTree(f.app, {
    platform: 'win32', timeoutMs: 20,
    execFile(_command, _args, _options, callback) { f.child.emit('close', 1, null); callback(null, '', ''); }
  }), error => error.code === 'E2E_ELECTRON_CLEANUP_TIMEOUT');
});

test('Playwright cleanup failures are not swallowed after tree termination', async () => {
  const f = fixture();
  f.app.close = async () => { throw new Error('cleanup failed'); };
  await assert.rejects(killOwnedElectronTree(f.app, {
    platform: 'win32', timeoutMs: 100,
    execFile(_command, _args, _options, callback) { f.child.emit('close', 1, null); callback(null, '', ''); }
  }), error => error.code === 'E2E_ELECTRON_CLEANUP_FAILED' && /cleanup failed/u.test(error.message));
});

for (const stale of [{ exitCode: 0 }, { signalCode: 'SIGKILL' }, { killed: true }, { pid: 0 }, { pid: process.pid }]) {
  test(`refuses an unavailable or stale owned launcher ${JSON.stringify(stale)}`, async () => {
    const f = fixture();
    Object.assign(f.child, stale);
    await assert.rejects(killOwnedElectronTree(f.app, {
      platform: 'win32', execFile() { assert.fail('Must not target a stale PID'); }
    }), error => error.code === 'E2E_ELECTRON_LAUNCHER_UNAVAILABLE');
    assert.equal(f.closed(), 0);
  });
}

test('POSIX crash termination preserves SIGKILL and waits for child cleanup', async () => {
  const f = fixture();
  const calls = [];
  f.child.kill = signal => {
    calls.push(signal);
    setImmediate(() => f.child.emit('close', null, signal));
    return true;
  };
  await killOwnedElectronTree(f.app, { platform: 'linux', timeoutMs: 100, execFile() { assert.fail('Windows command used on POSIX'); } });
  assert.deepEqual(calls, ['SIGKILL']);
  assert.equal(f.closed(), 1);
});

test('a rejected POSIX signal request cannot report a successful crash', async () => {
  const f = fixture();
  f.child.kill = () => false;
  await assert.rejects(killOwnedElectronTree(f.app, { platform: 'linux', timeoutMs: 100 }), {
    code: 'E2E_ELECTRON_TREE_TERMINATION_FAILED'
  });
  assert.equal(f.closed(), 0);
});

const execFileAsync = promisify(execFile);
async function identities(pids) {
  assert.ok(pids.every(pid => Number.isSafeInteger(pid) && pid > 0));
  const filter = pids.map(pid => `ProcessId=${pid}`).join(' or ');
  const command = `$items=@(Get-CimInstance Win32_Process -Filter '${filter}'); ConvertTo-Json -InputObject $items -Compress`;
  const { stdout } = await execFileAsync(path.join(process.env.SystemRoot, 'System32', 'WindowsPowerShell', 'v1.0', 'powershell.exe'),
    ['-NoProfile', '-NonInteractive', '-Command', command], { windowsHide: true, timeout: 10000 });
  return JSON.parse(stdout || '[]');
}

function ready(child) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => done(new Error('Owned process did not become ready')), 10000);
    let output = '';
    const onData = bytes => {
      output += bytes.toString();
      if (!output.includes('\n')) return;
      try { done(null, JSON.parse(output.split('\n')[0])); } catch (error) { done(error); }
    };
    const onError = error => done(error);
    function done(error, value) {
      clearTimeout(timer);
      child.stdout.off('data', onData);
      child.off('error', onError);
      error ? reject(error) : resolve(value);
    }
    child.stdout.on('data', onData);
    child.once('error', onError);
  });
}

test('owned Windows parent and descendant terminate while unrelated sibling survives', { skip: process.platform !== 'win32', timeout: 30000 }, async t => {
  const temporary = fs.realpathSync(os.tmpdir());
  const root = fs.mkdtempSync(path.join(temporary, 'e2e-owned-electron-tree-'));
  const script = path.join(root, 'owned-node.cjs');
  const nonce = crypto.randomUUID();
  fs.writeFileSync(script, `
    setTimeout(() => process.exit(2), 60000);
    process.stdout.write(JSON.stringify({ pid: process.pid }) + '\\n');
  `);
  const owned = new Map();
  const captured = [];
  // Cleanup proves the nonce/path and creation identity again before touching any PID.
  t.after(async () => {
    const current = captured.length ? await identities(captured) : [];
    for (const item of current) {
      const old = owned.get(item.ProcessId);
      assert.ok(item.CommandLine.includes(nonce) && item.CommandLine.includes(script), 'Cleanup refused an unrelated PID');
      if (old) assert.equal(item.CreationDate, old.CreationDate, 'Cleanup refused a reused PID');
      try { process.kill(item.ProcessId, 'SIGKILL'); } catch (error) { if (error.code !== 'ESRCH') throw error; }
    }
    assert.deepEqual(captured.length ? await identities(captured) : [], [], 'Owned probe processes remain after cleanup');
    assert.equal(fs.realpathSync(root), root);
    assert.equal(path.dirname(root), temporary);
    fs.rmSync(root, { recursive: true, force: true });
  });
  // Match Playwright's Windows shell launcher, rather than a Node fork's lifetime.
  const parent = spawn(`"${process.execPath}" "${script}" ${nonce}`, { shell: true, windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
  captured.push(parent.pid);
  const parentReady = await ready(parent);
  assert.notEqual(parentReady.pid, parent.pid);
  captured.push(parentReady.pid);
  const sibling = spawn(process.execPath, [script, nonce], { windowsHide: true, stdio: ['ignore', 'pipe', 'pipe'] });
  captured.push(sibling.pid);
  await ready(sibling);
  const before = await identities(captured);
  assert.equal(before.length, 3);
  for (const item of before) {
    const expectedExecutable = item.ProcessId === parent.pid ? process.env.ComSpec : process.execPath;
    assert.equal(path.resolve(item.ExecutablePath).toLowerCase(), path.resolve(expectedExecutable).toLowerCase());
    assert.ok(item.CommandLine.includes(nonce) && item.CommandLine.includes(script));
    owned.set(item.ProcessId, item);
  }
  assert.equal(owned.get(parentReady.pid).ParentProcessId, parent.pid);
  assert.equal(owned.get(parent.pid).ParentProcessId, process.pid);
  assert.equal(owned.get(sibling.pid).ParentProcessId, process.pid);
  t.diagnostic(`Independently verified owned launcher=${parent.pid}, descendant=${parentReady.pid}, unrelated sibling=${sibling.pid}; all identities bind the temporary script and nonce.`);
  let cleanupObserved = false;
  await killOwnedElectronTree({ process: () => parent, async close() { cleanupObserved = true; } }, { timeoutMs: 10000 });
  const after = await identities(captured);
  assert.deepEqual(after.map(item => item.ProcessId), [sibling.pid], 'Crash must remove parent and inherited-pipe descendant, but preserve unrelated sibling');
  assert.equal(after[0].CreationDate, owned.get(sibling.pid).CreationDate);
  assert.equal(cleanupObserved, true);
});
