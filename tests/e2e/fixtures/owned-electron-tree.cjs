'use strict';

const { execFile: nativeExecFile } = require('node:child_process');
const path = require('node:path');

function failure(code, pid, message, cause) {
  return Object.assign(new Error(`${message} (owned launcher ${pid ?? 'missing'})`, { cause }), { code, pid });
}

async function withDeadline(promise, timeoutMs, error) {
  let timer;
  try {
    return await Promise.race([promise, new Promise((_, reject) => {
      timer = setTimeout(() => reject(error), timeoutMs);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

async function killOwnedElectronTree(electronApp, {
  platform = process.platform,
  execFile = nativeExecFile,
  timeoutMs = 10000
} = {}) {
  // Playwright's Windows process() is the shell launcher, not Electron itself.
  // Capture it once and refuse stale handles rather than targeting a reusable PID.
  const child = electronApp.process();
  const pid = child?.pid;
  if (!Number.isSafeInteger(pid) || pid <= 0 || pid === process.pid ||
      child.killed || child.exitCode != null || child.signalCode != null) {
    throw failure('E2E_ELECTRON_LAUNCHER_UNAVAILABLE', pid, 'Cannot verify an active owned launcher');
  }
  if (!Number.isFinite(timeoutMs) || timeoutMs <= 0) throw new TypeError('A finite positive cleanup deadline is required');

  let onClose;
  let onError;
  const closed = new Promise((resolve, reject) => {
    onClose = resolve;
    onError = error => reject(failure('E2E_ELECTRON_TREE_TERMINATION_FAILED', pid, error.message, error));
    // Register before issuing termination: close includes inherited-pipe cleanup.
    child.once('close', onClose);
    child.once('error', onError);
  });
  try {
    const terminated = new Promise((resolve, reject) => {
      if (platform === 'win32') {
        const command = path.win32.join(process.env.SystemRoot || 'C:\\Windows', 'System32', 'taskkill.exe');
        execFile(command, ['/PID', String(pid), '/T', '/F'], {
          shell: false, windowsHide: true, timeout: timeoutMs
        }, error => {
          if (!error) return resolve();
          const code = error.killed ? 'E2E_ELECTRON_TREE_TERMINATION_TIMEOUT' : 'E2E_ELECTRON_TREE_TERMINATION_FAILED';
          reject(failure(code, pid, `Owned tree termination failed: ${error.message}`, error));
        });
      } else {
        if (!child.kill('SIGKILL')) throw failure('E2E_ELECTRON_TREE_TERMINATION_FAILED', pid, 'SIGKILL was not delivered');
        resolve();
      }
    }).catch(error => {
      if (error?.code?.startsWith('E2E_ELECTRON_')) throw error;
      throw failure('E2E_ELECTRON_TREE_TERMINATION_FAILED', pid, `Owned tree termination failed: ${error.message}`, error);
    });
    await withDeadline(Promise.all([terminated, closed]), timeoutMs,
      failure('E2E_ELECTRON_TREE_TERMINATION_TIMEOUT', pid, 'Owned process tree or inherited pipes did not close'));
  } finally {
    child.off('close', onClose);
    child.off('error', onError);
  }

  // Crash the complete tree before allowing Playwright's graceful close/cleanup.
  const cleanup = Promise.resolve().then(() => electronApp.close()).catch(error => {
    throw failure('E2E_ELECTRON_CLEANUP_FAILED', pid, `Playwright cleanup failed: ${error.message}`, error);
  });
  await withDeadline(cleanup, timeoutMs,
    failure('E2E_ELECTRON_CLEANUP_TIMEOUT', pid, 'Playwright cleanup did not settle after the crash'));
}

module.exports = { killOwnedElectronTree };
