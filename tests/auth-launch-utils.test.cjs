const test = require('node:test');
const assert = require('node:assert/strict');

const {
  getAuthErrorMessage,
  shouldFallbackToEmbeddedMicrosoftAuth,
  resolveOfflineLaunchAuth
} = require('../electron/services/minecraft-launcher/auth-launch-utils.cjs');

test('auth launch utils normalize string and Error instances consistently', () => {
  assert.equal(getAuthErrorMessage('error.gui.raw.noBrowser'), 'error.gui.raw.noBrowser');
  assert.equal(getAuthErrorMessage(new Error('spawn msedge.exe ENOENT')), 'spawn msedge.exe ENOENT');
});

test('offline identity derives the standard case-sensitive OfflinePlayer UUID without supplied tokens', () => {
  const identity = resolveOfflineLaunchAuth({ authMode: 'offline', offlineUsername: 'Steve', access_token: 'forged' });
  assert.equal(identity.name, 'Steve');
  assert.equal(identity.uuid, '5627dd98-e6be-3c21-b8a8-e92344183641');
  assert.equal(identity.access_token, '0');
  assert.equal(identity.userType, 'legacy');
  assert.equal(identity.authMode, 'offline');
  assert.equal(identity.xuid, '');
  assert.equal(Object.isFrozen(identity), true);
  assert.deepEqual(resolveOfflineLaunchAuth({ authMode: 'offline', offlineUsername: 'Steve' }), identity);
  assert.notEqual(resolveOfflineLaunchAuth({ authMode: 'offline', offlineUsername: 'steve' }).uuid, identity.uuid);
});

test('only an explicit offline mode constructs an offline identity', () => {
  assert.equal(resolveOfflineLaunchAuth({ offlineUsername: 'Steve' }), null);
  assert.equal(resolveOfflineLaunchAuth({ authMode: 'microsoft', offlineUsername: 'Steve' }), null);
  for (const authMode of [null, '', 'Offline', 'guest', true, {}]) {
    assert.throws(() => resolveOfflineLaunchAuth({ authMode, offlineUsername: 'Steve' }), /authentication mode/i);
  }
});

test('offline usernames validate exact ASCII input rather than silently normalizing it', () => {
  for (const offlineUsername of ['', 'ab', 'abcdefghijklmnopq', ' Steve', 'Steve ', 'a-b', 'éve', 'A\nB', null, 123, {}]) {
    assert.throws(() => resolveOfflineLaunchAuth({ authMode: 'offline', offlineUsername }), /3.16.*letters.*digits.*underscores/i);
  }
  for (const offlineUsername of ['abc', 'A_1', 'abcdefghijklmnop']) {
    assert.equal(resolveOfflineLaunchAuth({ authMode: 'offline', offlineUsername }).name, offlineUsername);
  }
});

test('embedded auth fallback only triggers for browser launch/environment failures', () => {
  assert.equal(shouldFallbackToEmbeddedMicrosoftAuth('error.gui.raw.noBrowser'), true);
  assert.equal(shouldFallbackToEmbeddedMicrosoftAuth(new Error('spawn msedge.exe ENOENT')), true);
  assert.equal(shouldFallbackToEmbeddedMicrosoftAuth(new Error('spawn msedge.exe EACCES')), true);

  assert.equal(shouldFallbackToEmbeddedMicrosoftAuth('error.gui.closed'), false);
  assert.equal(shouldFallbackToEmbeddedMicrosoftAuth(new Error('Failed to login to Microsoft account')), false);
});
