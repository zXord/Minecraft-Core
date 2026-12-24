function getAuthErrorMessage(error) {
  if (typeof error === 'string') return error;
  if (error && typeof error.message === 'string' && error.message.trim()) {
    return error.message;
  }
  return String(error || 'Unknown error');
}

function shouldFallbackToEmbeddedMicrosoftAuth(error) {
  const message = getAuthErrorMessage(error).toLowerCase();

  return (
    message.includes('error.gui.raw.nobrowser') ||
    message.includes('no chromium browser was set') ||
    message.includes('spawn ') ||
    message.includes('enoent') ||
    message.includes('eacces')
  );
}

// Offline profiles are a per-launch choice, never a saved Microsoft session.
function resolveOfflineLaunchAuth({ authMode, offlineUsername } = {}) {
  if (authMode === undefined || authMode === 'microsoft') return null;
  if (authMode !== 'offline') throw new Error('Unknown Minecraft authentication mode');
  if (typeof offlineUsername !== 'string' || !/^[A-Za-z0-9_]{3,16}$/.test(offlineUsername)) {
    throw new Error('Offline username must contain 3–16 ASCII letters, digits or underscores');
  }
  const bytes = require('node:crypto').createHash('md5').update(`OfflinePlayer:${offlineUsername}`, 'utf8').digest();
  bytes[6] = (bytes[6] & 0x0f) | 0x30;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = bytes.toString('hex');
  const uuid = `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
  return Object.freeze({ authMode: 'offline', name: offlineUsername, uuid, access_token: '0',
    userType: 'legacy', xuid: '', client_token: '' });
}

module.exports = {
  getAuthErrorMessage,
  shouldFallbackToEmbeddedMicrosoftAuth,
  resolveOfflineLaunchAuth
};
