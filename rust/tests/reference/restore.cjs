// The original JS readers/writer run only on Rust-created temporary folders.
// Replace the Windows directory flush helper for this in-process format test.
const {createRequire} = require('node:module');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const reference = createRequire(path.join(process.env.MC_QA_REFERENCE || path.resolve(__dirname, '../../..'), 'package.json'));
const {createDurableFs} = reference('./electron/utils/durable-fs.cjs');
const {RestorePointService, normalizeMetadata} = reference('./electron/services/modpack-lifecycle/restore-point-service.cjs');
const {ModpackStateRepository} = reference('./electron/services/modpacks/state/modpack-state-repository.cjs');
const {verifyZipScopeStreaming} = reference('./electron/utils/backup-util.cjs');

const root = process.cwd();
const durableFs = createDurableFs({
    fsApi:fs,
    allowedRoots:[root],
    durableClient:{
        moveWriteThrough:fs.renameSync,replaceFileWriteThrough:fs.renameSync,flushDirectory(){},
        moveWriteThroughAsync:fs.promises.rename,replaceFileWriteThroughAsync:fs.promises.rename,async flushDirectoryAsync(){}
    }
});
const service = new RestorePointService({
    durableFs,
    async extractVerifiedArchiveFn(){throw new Error('Not used while checking backups');}
});
async function roundtrip(){
    const serverPath = path.resolve('legacy');
    const rt = JSON.parse(fs.readFileSync('runtime.json','utf8'));
    const point = await service.createVerifiedRestorePoint({serverPath,operationId:'before-change',sourceRevision:1,sourceRuntime:rt});
    assert.equal((await service.verifyRestorePoint(point)).ok,true);
    await service.unpinRestorePoint(point);
    const historyDirectory=path.join(serverPath,'.minecraft-core-state','history');
    fs.mkdirSync(historyDirectory,{recursive:true});
    const history = {schemaVersion:1,operationId:point.operationId,sequence:1,kind:'upgrade',outcome:'completed',
        timestamp:point.createdAt,sourceRevision:point.sourceRevision,targetRevision:2,sourceRuntime:rt,targetRuntime:rt,
        restorePointId:point.id,restorePointSha256:point.sha256,restorePointTotalBytes:point.totalBytes};
    fs.writeFileSync(path.join(historyDirectory,'before-change.json'),JSON.stringify(history));
    fs.writeFileSync('original-point.txt',point.name);
    const native = path.resolve('native');
    const records=new ModpackStateRepository({durableFs}).listHistory(native).items;
    assert.equal(records[0].kind,'detach');
    const choices=await service.listAvailableRestorePoints({serverPath:native,history:records});
    assert.equal(choices[0]?.operationKind,'detach');
    const metadata=fs.readdirSync(path.join(native,'backups')).filter(s=>s.endsWith('.json'))
        .map(s=>JSON.parse(fs.readFileSync(path.join(native,'backups',s),'utf8')))
        .find(m=>m.id===choices[0].restorePointId);
    const normalized=normalizeMetadata(metadata);
    const result=await verifyZipScopeStreaming(path.join(native,'backups',normalized.name),normalized.scope);
    assert.equal(result.archiveSha256,normalized.sha256);
    assert.equal(result.scopeSha256,normalized.scopeSha256);
    assert.equal(result.totalBytes,normalized.scope.totalBytes);
    assert.equal(result.fileCount,normalized.scope.fileCount);
}
roundtrip().catch(error=>{console.error(error);process.exitCode=1;});
