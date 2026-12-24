const test = require('node:test');
const assert = require('node:assert/strict');
const path = require('path');

const {
  buildLaunchReplacements,
  expandVersionArguments
} = require('../electron/services/minecraft-launcher/proper-launcher.cjs');

test('proper argument substitutions distinguish offline identity from Microsoft accounts', () => {
  const options = { clientPath: 'fixture-client', minecraftVersion: '1.20.1', authData: {
    authMode: 'offline', name: 'Steve', uuid: '5627dd98-e6be-3c21-b8a8-e92344183641', access_token: '0', userType: 'legacy'
  } };
  const replacements = buildLaunchReplacements(options);
  for (const key of ['auth_userType', 'auth_user_type', 'user_type']) assert.equal(replacements[key], 'legacy');
  assert.equal(replacements.auth_access_token, '0');
  assert.equal(replacements.auth_player_name, 'Steve');
  const microsoft = buildLaunchReplacements({ ...options, authData: { name: 'RealAccount', access_token: 'real-token' } });
  assert.equal(microsoft.user_type, 'msa');
  assert.equal(microsoft.auth_access_token, 'real-token');
});

test('proper launcher replacements include the Forge library directory token', () => {
  const clientPath = path.join('C:', 'Minecraft', 'Client');
  const replacements = buildLaunchReplacements({
    authData: {
      name: 'player',
      uuid: 'uuid',
      access_token: 'token'
    },
    clientPath,
    launchJson: {
      assetIndex: { id: '1.20.1' },
      type: 'release'
    },
    launchVersion: '1.20.1-forge-47.4.18',
    minecraftVersion: '1.20.1',
    nativesDir: path.join(clientPath, 'versions', '1.20.1-forge-47.4.18', 'natives'),
    classpathSeparator: ';',
    classpathValue: 'A;B'
  });

  assert.equal(replacements.library_directory, path.join(clientPath, 'libraries'));
});

test('proper launcher expands Forge module-path placeholders before launch', () => {
  const clientPath = path.join('C:', 'Minecraft', 'Client');
  const replacements = buildLaunchReplacements({
    authData: {
      name: 'player',
      uuid: 'uuid',
      access_token: 'token'
    },
    clientPath,
    launchJson: {
      assetIndex: { id: '1.20.1' },
      type: 'release'
    },
    launchVersion: '1.20.1-forge-47.4.18',
    minecraftVersion: '1.20.1',
    nativesDir: path.join(clientPath, 'versions', '1.20.1-forge-47.4.18', 'natives'),
    classpathSeparator: ';',
    classpathValue: 'A;B'
  });

  const args = expandVersionArguments([
    '-DlibraryDirectory=${library_directory}',
    '-p',
    '${library_directory}/cpw/mods/bootstraplauncher.jar${classpath_separator}${library_directory}/cpw/mods/securejarhandler.jar'
  ], replacements);

  assert.deepEqual(args, [
    `-DlibraryDirectory=${path.join(clientPath, 'libraries')}`,
    '-p',
    `${path.join(clientPath, 'libraries')}/cpw/mods/bootstraplauncher.jar;${path.join(clientPath, 'libraries')}/cpw/mods/securejarhandler.jar`
  ]);
});
