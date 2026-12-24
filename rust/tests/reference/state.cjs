// Invoke the old data format readers on disposable fixtures produced by Rust.
// These files and the Node interpreter are not part of the application.
const {createRequire} = require('node:module');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const reference = createRequire(path.join(process.env.MC_QA_REFERENCE || path.resolve(__dirname, '../../..'), 'package.json'));
const {normalizeStateInput, ModpackStateRepository} = reference('./electron/services/modpacks/state/modpack-state-repository.cjs');
const {serverPackFingerprint} = reference('./electron/services/client-modpacks/companion-contracts.cjs');
const {normalizeClientPackManifest} = reference('./electron/services/client-modpacks/client-pack-state.cjs');
const {CompanionStore} = reference('./electron/services/client-modpacks/companion-store.cjs');

function read(file) {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
}
function write(file, data) {
    fs.writeFileSync(file, JSON.stringify(data, null, 2) + '\n', 'utf8');
}

async function roundtrip() {
    const neverWrite = () => { throw Error("This reader must be read-only"); };
    const repo = new ModpackStateRepository({durableFs:{
        readFileBounded: file => fs.readFileSync(file),
        writeFileAtomic: neverWrite, writeJsonAtomic: neverWrite, flushDirectory: neverWrite
    }});
    const detached = path.resolve('detached');
    const view = repo.read(detached);
    assert.equal(view.state.modpackManaged, false);
    assert.equal(view.manifest.entries.length, 2);
    const events = repo.listHistory(detached).items;
    assert.deepEqual(events.map(r => r.kind), ['detach', 'install']);
    assert.equal(events[0].sourceRevision, events[1].targetRevision);
    assert.equal(events[0].targetRevision, view.state.contentRevision);
    assert.equal(read(path.join(detached, '.minecraft-core.json')).modpackManaged, false);
    assert.equal(read(path.resolve('server/.minecraft-core.json')).modpackManaged, true);
    write(path.join(detached,'.minecraft-core-state/history/from-electron.json'), {
        ...events[0], operationId:'from-electron', sequence:events[0].sequence+1, kind:'repair'
    });

    const directory = path.resolve('server/.minecraft-core-state');
    const serverFile = path.join(directory, 'modpack.json');
    const {manifestId, ...stored} = read(serverFile);
    assert.match(manifestId, /^[a-z0-9-]+$/i);
    const manifestFile = path.join(directory, 'manifests', manifestId + '.json');
    const {state, manifest} = normalizeStateInput({...stored, manifest: read(manifestFile)});
    assert.equal(state.manifestId, manifestId);
    const {computeArtifactSetDigest} = reference('./electron/services/modpacks/contracts.cjs');
    const crypto = require('node:crypto');
    const archive = fs.readFileSync('example.mrpack');
    const digest = algorithm => crypto.createHash(algorithm).update(archive).digest('hex');
    const selection = computeArtifactSetDigest([{
        partId: 'local-0001', fileName: 'example.mrpack', size: String(archive.length),
        updatedAt: new Date(Number(fs.statSync('example.mrpack', {bigint:true}).mtimeMs)).toISOString(),
        calculatedDigests: {sha256: digest('sha256'), sha512: digest('sha512')}
    }]);
    assert.equal(state.source.artifactSha256, selection);
    assert.equal(manifest.entries.length, 2);
    write(serverFile, state);
    write(manifestFile, manifest);

    const clientFile = path.resolve('client/.minecraft-core-client-pack.json');
    const client = normalizeClientPackManifest(read(clientFile));
    assert.equal(client.entries.length, 2);
    write(clientFile, client);

    const registry = new CompanionStore({
        filePath: path.resolve('profile/client-packs/companions.json'),
        durableFs: {readFileBounded: file => fs.readFileSync(file), writeJsonAtomic: write}
    });
    await registry.initialize();
    const item = await registry.get('server-1', client.descriptor.serverFingerprint);
    assert.deepEqual(item.descriptor, client.descriptor);
    await registry.put({serverId: 'server-2', descriptor: item.descriptor}, {expectedSequence: registry.sequence});

    const sources = read('sources.json');
    const hashes = [state, ...sources].map(serverPackFingerprint);
    write('hashes.json', hashes);
}
roundtrip().catch(error => {
    console.error(error);
    process.exitCode = 1;
});
