'use strict';
// The Rust installer is the only executable. Electron 26.6.1 reads the two
// companion files. Nothing in this script has access to a publishing token.
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { buildBlockMap } = require('app-builder-lib/out/targets/blockmap/blockmap');
const { verifyArchiveRuntime } = require('./verify-archive-runtime.cjs');
const {
  exactDirectory, exactRegularFile, digestFile, rustVersion, verifyReleaseArtifacts
} = require('./verify-release-artifacts.cjs');

// Compare the actual NSIS payload with the files whose Windows manifests
// and notices passed the package gate. Never run or extract the installer.
async function checkEmbeddedFiles(root, installer) {
  const repo = path.resolve(__dirname, '..');
  await verifyArchiveRuntime(repo);
  const engine = path.join(repo, 'vendor', '7zip', 'x64', '7z.exe');
  const payload = exactDirectory(path.join(root, 'Core Launcher'), 'The Rust payload');
  // Setup runs the application from its private directory first, then
  // installs those exact bytes under the permanent launcher filename.
  for (const [name, entry] of [
    ['minecraft-core.exe', '$PLUGINSDIR\\CoreSetup.exe'],
    ['Third-party notices.txt', 'Third-party notices.txt']
  ]) {
    const source = exactRegularFile(payload, name);
    const content = execFileSync(engine, ['e', '-tNsis', '-so', '--', installer, entry], {
      maxBuffer: 160 * 1024 * 1024, timeout: 60000, windowsHide: true
    });
    if (source.size !== content.length || !content.equals(fs.readFileSync(source.filePath))) {
      throw new Error(`Embedded ${name} does not match the Rust package`);
    }
  }
}

async function stageRustRelease(packageRoot, output) {
  const version = rustVersion();
  const name = `Core-Launcher-Setup-${version}.exe`;
  const root = exactDirectory(packageRoot, 'The verified Windows installer directory');
  const exe = exactRegularFile(root, name);
  const checksum = exactRegularFile(root, `${name}.sha256`);
  if (checksum.size > 512 || exe.size > 300 * 1024 * 1024) throw new Error('Unexpected package size');
  const source = digestFile(exe);
  if (fs.readFileSync(checksum.filePath, 'utf8').trim() !== `${source.sha256}  ${name}`) {
    throw new Error('Installer does not match its package checksum');
  }
  await checkEmbeddedFiles(root, exe.filePath);
  const distRoot = path.resolve(output);
  // Refuse mixed output, stale artifacts and accidental replacement.
  exactDirectory(path.dirname(distRoot), 'The parent release directory');
  fs.mkdirSync(distRoot);
  const target = path.join(distRoot, name);
  fs.copyFileSync(exe.filePath, target, fs.constants.COPYFILE_EXCL);
  const { sha512, size } = await buildBlockMap(target, 'gzip', `${target}.blockmap`);
  if (size !== source.size || sha512 !== source.sha512) throw new Error('Installer changed during staging');
  const lines = [
    `version: ${version}`, 'files:', `  - url: ${name}`, `    sha512: ${sha512}`, `    size: ${size}`,
    `path: ${name}`, `sha512: ${sha512}`, `releaseDate: '${new Date().toISOString()}'`, ''
  ];
  fs.writeFileSync(path.join(distRoot, 'latest.yml'), lines.join('\n'), { flag: 'wx' });
  const result = verifyReleaseArtifacts({ distRoot, version });
  if (result.installer.sha256 !== source.sha256) throw new Error('Release does not match the verified package');
  return result;
}

module.exports = { stageRustRelease };
if (require.main === module) {
  const args = process.argv.slice(2);
  if (args.length !== 2 || args.some(arg => !arg || arg.startsWith('-'))) {
    console.error('Usage: node scripts/stage-rust-release.cjs <verified-installer-folder> <new-feed-folder>');
    process.exitCode = 1;
  } else {
    stageRustRelease(...args)
      .then(result => console.log(`Staged ${result.installer.name} and update metadata locally. SHA-256 ${result.installer.sha256}`))
      .catch(error => { console.error(error.message); process.exitCode = 1; });
  }
}
