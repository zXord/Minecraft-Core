const { strictJsonClone } = require('../../utils/durable-fs.cjs');
const { formatProgressBytes } = require('../../utils/progress-bytes.cjs');
const { ModpackError, FAILURE_CODES, deepFreeze } = require('../modpacks/errors.cjs');
const {
  existingSwapCallsiteFromError,
  failureDiagnosticFromError,
  filesystemFailureDiagnosticFromError,
  normalizeFailureDiagnostic,
  publicationFailureDiagnosticFromError
} = require('./publication-failure-diagnostic.cjs');
const { runtimeDiagnosticFromError } = require('./server-runtime-writer-authority.cjs');
const { validatePublicJob } = require('./operation-store.cjs');
const { isDeepStrictEqual } = require('node:util');
const { randomUUID } = require('node:crypto');
const { normalizeRecoveryTargetPath } = require('./recovery-target-envelope.cjs');
const {
  classifyLaunchDestination,
  isDestinationRecoveryClosure,
  isUnstartedLaunchCancellation,
  isUnstartedLaunchFailure
} = require('./new-server-launch-closure.cjs');
const { readLaunchRecoveryEvidence } = require('./operation-recovery-reconciler.cjs');

const IDENTIFIER = /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/;
const SOURCE_AUTHORITY_KEY = /(?:path|directory|destination|command|argument|executable)/i;
const PLANNING_AUTHORITY_KEY = /(?:path|url|uri|cache|workspace|directory|destination|command|argument|executable|token|secret|password|artifactSetId|inputDirectoryId|outputDirectoryId|planningSessionId)/i;
const PUBLIC_INTERNAL_KEY = /(?:path|url|uri|cache|workspace|directory|destination|command|argument|executable|token|secret|password|provider.?internal|artifactSetId|inputDirectoryId|outputDirectoryId|planningSessionId)/i;
const INTERNAL_ID = /^(?:artifact-set|input|output|planning|workspace|cache)-/i;
const SHA256 = /^[a-f0-9]{64}$/;
const EXECUTION_CHOICE_KEYS = Object.freeze(['acceptEula', 'startAfterInstall', 'restorePointId']);
const MANAGEMENT_OPERATION_KINDS = new Set(['detach', 'uninstall', 'repair', 'rollback-restore-point']);
const MUTATION_RUNTIME_METHODS = Object.freeze([
  'resolveInstance', 'suspendAutoRestart', 'quiesce', 'revalidate', 'createRestorePoint', 'buildCandidate',
  'validateCandidate', 'publishCandidate', 'registerPublishedInstance', 'commitCandidate', 'startFinal',
  'validateLive', 'persistOutcome', 'cleanup', 'rollback', 'abandonCandidate', 'restorePriorState'
]);
const MUTATION_OPERATION_KINDS = new Set([
  'install-new', 'install-existing', 'update', 'downgrade', 'switch', 'repair', 'rollback-restore-point', 'detach',
  'import-files-only-new', 'uninstall-managed'
]);
const EULA_REQUIRED_OPERATION_KINDS = new Set([
  'install-new', 'install-existing', 'update', 'downgrade', 'switch', 'repair'
]);
const TERMINAL_JOB_PHASES = new Set(['completed', 'cancelled', 'rolled-back', 'failed', 'recovery-required']);
const TERMINAL_RESOLUTION_KIND = 'terminal-resolution';
const CANDIDATE_PROGRESS_PHASES = new Set(['staging', 'validating-candidate']);
const MAX_OUTCOME_ACTIONS = 16;
const MAX_PUBLIC_VERIFY_MISMATCHES = 64;
// Leave headroom under OperationStore's unchanged 16 KiB object limit.
const MAX_PUBLIC_VERIFY_OUTCOME_BYTES = 12 * 1024;
const MAX_PUBLIC_INSPECTION_ROOT_CANDIDATES = 4_096;
const SAFE_FAILURE_STEPS = new Set([
  'acquire-mutation', 'suspend-auto-restart', 'quiesce', 'revalidate-plan'
]);
const NEW_SERVER_OPERATION_KINDS = new Set(['install-new', 'import-files-only-new']);
const INSPECTION_PROGRESS_PHASES = new Set(['resolving', 'downloading', 'verifying', 'materialize', 'list', 'validate', 'classify', 'complete']);
const PREFLIGHT_PROGRESS_PHASES = new Set([
  'validating-destination', 'preparing-candidate', 'scanning-server', 'verifying-restore-point', 'calculating-changes',
  'checking-capacity', 'sealing-plan', 'complete'
]);
const PREFLIGHT_PROGRESS_ACTIVITIES = new Set([
  'extracting', 'verifying-archive', 'downloading-pack-files', 'assembling-files', 'hashing-candidate-files'
]);
const MAX_INSPECTION_PROGRESS_BYTES = 16 * 1024 * 1024 * 1024;
const SHAPE_CHECKED_CAPTURES = new WeakSet();

function invalid(cause) {
  if (cause instanceof ModpackError && cause.code === 'INVALID_REQUEST') return cause;
  return new ModpackError('INVALID_REQUEST', 'The modpack lifecycle request is invalid', { cause });
}

function stale(cause) {
  return new ModpackError('PLAN_STALE', 'The reviewed modpack plan is stale', { cause });
}

function cancelled(cause) {
  return new ModpackError('CANCELLED', 'The modpack operation was cancelled', { cause });
}

function recoveryRequired(cause) {
  if (cause instanceof ModpackError && cause.code === 'RECOVERY_REQUIRED') return cause;
  return new ModpackError('RECOVERY_REQUIRED', 'The modpack operation requires recovery', { cause });
}

function strictObject(value, allowedKeys, requiredKeys = allowedKeys) {
  if (!value || typeof value !== 'object' || Array.isArray(value) || Object.getPrototypeOf(value) !== Object.prototype ||
      Object.getOwnPropertySymbols(value).length !== 0) throw invalid();
  const descriptors = Object.getOwnPropertyDescriptors(value);
  const names = Object.keys(descriptors);
  if (names.some(name => !allowedKeys.includes(name)) || requiredKeys.some(name => !Object.hasOwn(descriptors, name))) throw invalid();
  for (const descriptor of Object.values(descriptors)) {
    if (!descriptor.enumerable || !Object.hasOwn(descriptor, 'value')) throw invalid();
  }
  return descriptors;
}

function clone(value) {
  try { return strictJsonClone(value); }
  catch (error) { throw invalid(error); }
}

function assertIdentifier(value) {
  if (typeof value !== 'string' || !IDENTIFIER.test(value)) throw invalid();
  return value;
}

function assertSafeString(value, { allowRemoteUrl = false, allowInternalId = false } = {}) {
  if (typeof value !== 'string' || value.length > 8192 || value !== value.normalize('NFC') ||
      /(?:^|\s)[A-Za-z]:[\\/]/u.test(value) || /(?:^|\s)\\\\/u.test(value) || /\bfile:\/\//iu.test(value) ||
      (!allowRemoteUrl && /\bhttps?:\/\//iu.test(value)) || (!allowInternalId && INTERNAL_ID.test(value))) throw invalid();
  for (const character of value) {
    const code = character.codePointAt(0);
    if (code <= 0x1f || code === 0x7f) throw invalid();
  }
  return value;
}

function validateClosedValue(value, options, field = 'request', depth = 0) {
  if (depth > 12) throw invalid();
  if (value === null || typeof value === 'boolean') return value;
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw invalid();
    return value;
  }
  if (typeof value === 'string') {
    return assertSafeString(value, {
      allowRemoteUrl: options.allowRemoteUrl,
      allowInternalId: options.allowInternalId || field === 'request.inspectionId'
    });
  }
  if (Array.isArray(value)) {
    if (Object.getPrototypeOf(value) !== Array.prototype || value.length > 10_000) throw invalid();
    return value.map((item, index) => validateClosedValue(item, options, `${field}.${index}`, depth + 1));
  }
  if (!value || typeof value !== 'object' || Object.getPrototypeOf(value) !== Object.prototype ||
      Object.getOwnPropertySymbols(value).length !== 0) throw invalid();
  const descriptors = Object.getOwnPropertyDescriptors(value);
  if (Object.keys(descriptors).length > 512) throw invalid();
  const result = {};
  for (const [key, descriptor] of Object.entries(descriptors)) {
    if (!descriptor.enumerable || !Object.hasOwn(descriptor, 'value') || !/^[A-Za-z][A-Za-z0-9._-]{0,127}$/.test(key)) throw invalid();
    const qualified = `${field}.${key}`;
    const keyAllowed = options.allowedAuthorityKeys?.has(qualified) || options.allowedMetadataKeys?.has(qualified);
    if (!keyAllowed && options.forbiddenKey.test(key)) throw invalid();
    result[key] = validateClosedValue(descriptor.value, options, qualified, depth + 1);
  }
  return result;
}

function sourceRequest(value) {
  const cloned = clone(value);
  return deepFreeze(validateClosedValue(cloned, {
    allowRemoteUrl: true,
    allowInternalId: true,
    forbiddenKey: SOURCE_AUTHORITY_KEY
  }));
}

function planningRequest(value) {
  const cloned = clone(value);
  const normalized = validateClosedValue(cloned, {
    allowRemoteUrl: false,
    allowInternalId: false,
    forbiddenKey: PLANNING_AUTHORITY_KEY,
    allowedAuthorityKeys: new Set([
      'request.inspectionId',
      'request.selections.conflictChoices.paths'
    ])
  });
  assertIdentifier(normalized.inspectionId);
  return deepFreeze(normalized);
}

function managementPlanningRequest(value) {
  const descriptors = strictObject(value, ['instanceId', 'operationKind', 'selectionRef'], ['instanceId', 'operationKind']);
  const instanceId = assertIdentifier(descriptors.instanceId.value);
  const operationKind = descriptors.operationKind.value;
  if (!MANAGEMENT_OPERATION_KINDS.has(operationKind)) throw invalid();
  const selectionRef = descriptors.selectionRef?.value ?? null;
  if (selectionRef !== null) assertIdentifier(selectionRef);
  if (operationKind === 'rollback-restore-point' && selectionRef === null) throw invalid();
  if (['detach', 'uninstall'].includes(operationKind) && selectionRef !== null) throw invalid();
  return deepFreeze({ instanceId, operationKind, selectionRef });
}

function publicView(value) {
  const cloned = clone(value);
  const normalized = validateClosedValue(cloned, {
    allowRemoteUrl: false,
    allowInternalId: false,
    forbiddenKey: PUBLIC_INTERNAL_KEY,
    allowedAuthorityKeys: new Set(['public.inspectionId']),
    allowedMetadataKeys: new Set([
      'public.limitEvidence.totals.directoryCount',
      'public.limitEvidence.totals.maximumPathLength'
    ])
  }, 'public');
  return deepFreeze(normalized);
}

function publicVerificationOutcome(outcome, instanceId, fullResult) {
  const { mismatches } = fullResult;
  if (!Array.isArray(mismatches) || fullResult.mismatchCount !== String(mismatches.length) ||
      fullResult.healthy !== (mismatches.length === 0)) throw invalid();
  const result = {
    instanceId,
    type: fullResult.type,
    contentRevision: fullResult.contentRevision,
    checkedFiles: fullResult.checkedFiles,
    mismatchCount: fullResult.mismatchCount,
    healthy: fullResult.healthy,
    repairAvailable: fullResult.repairAvailable,
    repair: fullResult.repair === null ? null : {
      operationKind: fullResult.repair.operationKind,
      mismatchCount: fullResult.repair.mismatchCount
    },
    mismatches: [],
    verifiedAt: fullResult.verifiedAt
  };
  const projected = { ...outcome, result };
  const updateSampleCounts = () => {
    result.shownMismatchCount = String(result.mismatches.length);
    result.omittedMismatchCount = String(mismatches.length - result.mismatches.length);
    result.mismatchesTruncated = result.mismatches.length < mismatches.length;
  };
  // Omit labels needing shortening or redaction: displayed names are complete
  // relative labels, never shortened filesystem/action capabilities. The store
  // remains the final redaction boundary; these checks also prevent redaction
  // expansion from invalidating the measured UTF-8 budget.
  const safeLabel = value => typeof value === 'string' && value.length > 0 && value.length <= 1024 &&
    !/(?:\b(?:https?|file):\/\/|\\\\|\b[A-Za-z]:[\\/]|\bBearer\s+|\b(?:token|password|secret)\s*[=:])/iu.test(value);
  for (const mismatch of mismatches) {
    if (result.mismatches.length >= MAX_PUBLIC_VERIFY_MISMATCHES) break;
    if (![mismatch.entryName, mismatch.origin, mismatch.role, mismatch.status].every(safeLabel) ||
        /^[\\/]/u.test(mismatch.entryName) || /(?:^|[\\/])\.\.(?:[\\/]|$)/u.test(mismatch.entryName)) continue;
    result.mismatches.push({
      entryName: mismatch.entryName, origin: mismatch.origin, role: mismatch.role, status: mismatch.status
    });
    updateSampleCounts();
    if (Buffer.byteLength(JSON.stringify(projected), 'utf8') > MAX_PUBLIC_VERIFY_OUTCOME_BYTES) {
      result.mismatches.pop();
    }
  }
  updateSampleCounts();
  if (!result.mismatchesTruncated) {
    // Existing small results retain their public DTO shape.
    delete result.shownMismatchCount;
    delete result.omittedMismatchCount;
    delete result.mismatchesTruncated;
  }
  if (Buffer.byteLength(JSON.stringify(projected), 'utf8') > MAX_PUBLIC_VERIFY_OUTCOME_BYTES) throw invalid();
  return projected;
}

function boundedPublicRootCandidates(value) {
  if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype ||
      value.length <= MAX_PUBLIC_INSPECTION_ROOT_CANDIDATES) return value;
  return value.slice(0, MAX_PUBLIC_INSPECTION_ROOT_CANDIDATES);
}

function publicInspectionProjection(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value) || Object.getPrototypeOf(value) !== Object.prototype ||
      Object.getOwnPropertySymbols(value).length !== 0) throw invalid();
  const descriptors = Object.getOwnPropertyDescriptors(value);
  const projected = {};
  for (const [key, descriptor] of Object.entries(descriptors)) {
    if (!descriptor.enumerable || !Object.hasOwn(descriptor, 'value')) throw invalid();
    // Archive entries are persisted for planning/extraction, but are too large
    // for the renderer-facing inspection result.
    if (key === 'entries') continue;
    projected[key] = key === 'rootCandidates'
      ? boundedPublicRootCandidates(descriptor.value)
      : descriptor.value;
  }
  return projected;
}

function defaultYieldControl() {
  return new Promise(resolve => setImmediate(resolve));
}

function createActiveOperation(controller, serverId) {
  let resolveSettled;
  let isSettled = false;
  let isSettling = false;
  const settled = new Promise(resolve => { resolveSettled = resolve; });
  return Object.freeze({
    serverId,
    abort() {
      if (isSettling || isSettled) return false;
      controller.abort();
      return true;
    },
    beginSettlement() {
      if (isSettled) return false;
      isSettling = true;
      return true;
    },
    isSettling() { return isSettling; },
    settled,
    settle() {
      if (isSettled) return false;
      isSettling = true;
      isSettled = true;
      resolveSettled();
      return true;
    }
  });
}

function terminalResolution(jobId, request) {
  return deepFreeze({ kind: TERMINAL_RESOLUTION_KIND, jobId, request });
}

function progressBytes(value) {
  if (typeof value === 'number' && Number.isSafeInteger(value) && value >= 0 && value <= MAX_INSPECTION_PROGRESS_BYTES) return value;
  if (typeof value === 'string' && /^(?:0|[1-9][0-9]*)$/u.test(value)) {
    const parsed = Number(value);
    if (Number.isSafeInteger(parsed) && parsed <= MAX_INSPECTION_PROGRESS_BYTES) return parsed;
  }
  return null;
}

function normalizeInspectionProgress(value) {
  if (!value || typeof value !== 'object' || Array.isArray(value) || !INSPECTION_PROGRESS_PHASES.has(value.phase)) return null;
  const event = { phase: value.phase };
  const transferredBytes = progressBytes(value.transferredBytes ?? value.setBytes ?? value.measuredBytes);
  const totalBytes = progressBytes(value.totalBytes);
  if (transferredBytes !== null) event.transferredBytes = transferredBytes;
  if (totalBytes !== null) event.totalBytes = totalBytes;
  if (transferredBytes !== null && totalBytes !== null && totalBytes > 0) {
    event.percent = Math.min(100, Math.floor((transferredBytes * 100) / totalBytes));
  }
  return deepFreeze(event);
}

function inspectionProgressReporter(callback) {
  if (callback === undefined) return () => {};
  if (typeof callback !== 'function') throw invalid();
  return value => {
    const event = normalizeInspectionProgress(value);
    if (!event) return;
    try {
      Promise.resolve(callback(event)).catch(() => {});
    } catch { /* renderer progress is best effort */ }
  };
}

function inspectionOptions(value) {
  const descriptors = strictObject(value, ['onProgress', 'signal'], []);
  const onProgress = descriptors.onProgress?.value;
  const signal = descriptors.signal?.value;
  if (onProgress !== undefined && typeof onProgress !== 'function') throw invalid();
  if (signal !== undefined && (!signal || typeof signal.aborted !== 'boolean' ||
      typeof signal.addEventListener !== 'function' || typeof signal.removeEventListener !== 'function')) throw invalid();
  return { onProgress, signal };
}

function preflightOptions(value) {
  const descriptors = strictObject(value, ['onProgress'], []);
  const onProgress = descriptors.onProgress?.value;
  if (onProgress !== undefined && typeof onProgress !== 'function') throw invalid();
  return { onProgress };
}

function preflightProgressReporter(callback) {
  if (callback === undefined) return () => {};
  if (typeof callback !== 'function') throw invalid();
  return value => {
    if (!value || typeof value !== 'object' || Array.isArray(value) ||
        !PREFLIGHT_PROGRESS_PHASES.has(value.phase)) return;
    const event = { phase: value.phase };
    if (value.activity !== undefined) {
      const validActivity = PREFLIGHT_PROGRESS_ACTIVITIES.has(value.activity) && (
        value.phase === 'preparing-candidate' ||
        (value.phase === 'verifying-restore-point' && value.activity === 'verifying-archive')
      );
      if (!validActivity) return;
      event.activity = value.activity;
    }
    for (const [completed, total] of [
      ['completedItems', 'totalItems'], ['processedBytes', 'totalBytes']
    ]) {
      const hasCompleted = value[completed] !== undefined;
      const hasTotal = value[total] !== undefined;
      if (hasCompleted !== hasTotal) return;
      if (!hasCompleted) continue;
      const completedValue = Number(value[completed]);
      const totalValue = Number(value[total]);
      if (!Number.isSafeInteger(completedValue) || completedValue < 0 ||
          !Number.isSafeInteger(totalValue) || totalValue < 0 || completedValue > totalValue ||
          !['preparing-candidate', 'verifying-restore-point'].includes(value.phase)) return;
      event[completed] = completedValue;
      event[total] = totalValue;
    }
    try {
      Promise.resolve(callback(deepFreeze(event))).catch(() => {});
    } catch { /* renderer progress is best effort */ }
  };
}

function throwIfInspectionCancelled(signal) {
  if (signal?.aborted) throw cancelled();
}

function inspectionFailure(error, signal) {
  if (error instanceof ModpackError && error.code === 'CANCELLED') return error;
  if (signal?.aborted || error?.code === 'ABORT_ERR') return cancelled(error);
  return error;
}

function executionChoices(value) {
  const descriptors = strictObject(value, EXECUTION_CHOICE_KEYS, []);
  const acceptEula = descriptors.acceptEula?.value ?? false;
  const startAfterInstall = descriptors.startAfterInstall?.value ?? false;
  const restorePointId = descriptors.restorePointId?.value ?? null;
  if (typeof acceptEula !== 'boolean' || typeof startAfterInstall !== 'boolean' ||
      (restorePointId !== null && (typeof restorePointId !== 'string' || !IDENTIFIER.test(restorePointId)))) throw invalid();
  return deepFreeze({ acceptEula, startAfterInstall, restorePointId });
}

function candidateProgress(value) {
  const descriptors = strictObject(value, ['phase', 'percent', 'message', 'currentItem']);
  const phase = descriptors.phase.value;
  const percent = descriptors.percent.value;
  const message = assertSafeString(descriptors.message.value);
  if (!CANDIDATE_PROGRESS_PHASES.has(phase) || !Number.isSafeInteger(percent) || percent < 36 || percent > 63 ||
      message.length < 1 || message.length > 512 || descriptors.currentItem.value !== null) throw invalid();
  return deepFreeze({ phase, percent, message, currentItem: null });
}

const RESTORE_ACTIVITIES = [
  ['prepare-scope', 'Scanning current server files for the recovery snapshot', 'scope'],
  ['creation-scope', 'Rechecking server files before saving the recovery snapshot', 'scope'],
  ['archive-source-check', 'Checking snapshot source files before archive creation', 'scope'],
  ['archive-write', 'Saving the recovery snapshot', 'archive-write'],
  ['part-initial-hash', 'Checking the saved snapshot archive', 'archive-hash', 'initial'],
  ['part-entry-verify', 'Verifying saved snapshot files', 'entry-verify'],
  ['part-final-hash', 'Rechecking the saved archive after file verification', 'archive-hash', 'final'],
  ['source-recheck', 'Rechecking server files after saving the snapshot', 'scope'],
  ['publication', 'Publishing and checking the recovery snapshot', 'publication'],
  ['published-initial-hash', 'Checking the published snapshot archive', 'archive-hash', 'initial'],
  ['published-entry-verify', 'Verifying published snapshot files', 'entry-verify'],
  ['published-final-hash', 'Rechecking the published archive after file verification', 'archive-hash', 'final'],
  ['record-reference', 'Recording the verified recovery snapshot', 'record-reference']
];
const RESTORE_RECONCILIATION = [
  'publication-reconciliation', 'Reconciling and checking the published recovery snapshot', 'publication'
];

function restorePointCreationProgress(value) {
  const keys = ['phase', 'activity', 'kind', 'hashPass', 'processedBytes', 'totalBytes', 'entriesProcessed', 'entriesTotal'];
  const descriptors = strictObject(value, keys, ['phase']);
  const read = key => descriptors[key]?.value;
  if (read('phase') === 'complete') {
    if (Object.keys(descriptors).length !== 1) throw invalid();
    return { rank: 14, kind: 'complete' };
  }
  const rank = read('activity') === RESTORE_RECONCILIATION[0] ? 13 :
    RESTORE_ACTIVITIES.findIndex(([activity]) => activity === read('activity'));
  if (rank < 0) throw invalid();
  const [, , phase, hashPass] = rank === 13 ? RESTORE_RECONCILIATION : RESTORE_ACTIVITIES[rank];
  const kind = read('kind');
  const processedBytes = read('processedBytes');
  const totalBytes = read('totalBytes');
  if (read('phase') !== phase || read('hashPass') !== hashPass ||
      (hashPass === undefined && descriptors.hashPass !== undefined) ||
      !['start', 'progress'].includes(kind) || !Number.isSafeInteger(processedBytes) || processedBytes < 0) throw invalid();
  const measured = ['archive-write', 'archive-hash', 'entry-verify'].includes(phase);
  if (measured ? !Number.isSafeInteger(totalBytes) || totalBytes < processedBytes :
      totalBytes !== null || processedBytes !== 0 || kind !== 'start') throw invalid();
  const entriesProcessed = read('entriesProcessed');
  const entriesTotal = read('entriesTotal');
  if (phase === 'archive-write') {
    if (!Number.isSafeInteger(entriesProcessed) || entriesProcessed < 0 ||
        !Number.isSafeInteger(entriesTotal) || entriesTotal < entriesProcessed) throw invalid();
  } else if (descriptors.entriesProcessed || descriptors.entriesTotal) throw invalid();
  if (kind === 'start' && (processedBytes !== 0 || (entriesProcessed ?? 0) !== 0)) throw invalid();
  return { rank, kind, processedBytes, totalBytes, entriesProcessed, entriesTotal };
}

function snapshotMessage(sample, lastPercent) {
  if (sample.kind === 'complete') return {
    phase: 'snapshotting', percent: 34, message: 'Verified recovery snapshot ready', currentItem: null
  };
  const details = [];
  if (sample.entriesTotal > 0) details.push(`${sample.entriesProcessed} of ${sample.entriesTotal} files`);
  if (sample.totalBytes > 0) {
    const bytes = formatProgressBytes(sample.processedBytes, sample.totalBytes);
    if (bytes !== null) details.push(bytes);
  }
  const ratio = (steps, processed = sample.processedBytes, total = sample.totalBytes) =>
    total > 0 ? Math.floor(processed * steps / total) : 0;
  let percent = 16;
  if (sample.rank === 3) percent = 17 + Math.min(7, sample.totalBytes > 0 ? ratio(7) : ratio(7, sample.entriesProcessed, sample.entriesTotal));
  else if (sample.rank === 4) percent = 25 + Math.min(3, ratio(3));
  else if (sample.rank === 5) percent = 29 + Math.min(4, ratio(4));
  const label = (sample.rank === 13 ? RESTORE_RECONCILIATION : RESTORE_ACTIVITIES[sample.rank])[1];
  return {
    phase: 'snapshotting', percent: Math.max(lastPercent, percent),
    message: details.length ? `${label} (${details.join(', ')})` : label, currentItem: null
  };
}

function createRestorePointCreationProgressQueue(onProgress, clock) {
  let active = false;
  let lastRank = -1;
  let lastPercent = 16;
  let failure = null;
  const pending = [];
  const idleWaiters = [];
  const activities = new Map();
  const fail = error => {
    failure = error;
    pending.splice(0);
    for (const state of activities.values()) state.reject(error);
  };
  const pump = async () => {
    if (active || failure !== null) return;
    active = true;
    try {
      while (pending.length && failure === null) {
        const sample = pending.shift();
        const state = activities.get(sample.rank);
        try {
          await onProgress(() => {
            if (sample.kind === 'progress') {
              const now = clock();
              if (now - state.epoch < 10_000) return null;
              state.epoch = now;
            }
            const progress = snapshotMessage(sample, lastPercent);
            lastPercent = progress.percent;
            return progress;
          });
          if (sample.kind === 'start') {
            state.epoch = clock();
            state.resolve();
          }
        } catch (error) { fail(error); }
      }
    } finally {
      active = false;
      for (const resolve of idleWaiters.splice(0)) resolve();
    }
  };
  return {
    push(value) {
      const sample = restorePointCreationProgress(value);
      if (failure !== null) {
        if (sample.kind !== 'start') return;
        const receipt = Promise.reject(failure);
        void receipt.catch(() => {});
        return receipt;
      }
      if (sample.kind === 'complete') {
        pending.push(sample);
      } else if (sample.kind === 'start') {
        const prior = activities.get(sample.rank);
        if (prior) {
          if (prior.totalBytes !== sample.totalBytes || prior.entriesTotal !== sample.entriesTotal) throw invalid();
          return prior.receipt;
        }
        const allowed = lastRank === -1 ? [0, 1].includes(sample.rank) :
          sample.rank === 13 ? [8, 9, 10, 11].includes(lastRank) :
          lastRank === 13 ? sample.rank === 12 : sample.rank === lastRank + 1;
        if (!allowed) throw invalid();
        lastRank = sample.rank;
        let resolve;
        let reject;
        const receipt = new Promise((yes, no) => { resolve = yes; reject = no; });
        void receipt.catch(() => {});
        activities.set(sample.rank, { ...sample, receipt, resolve, reject, epoch: null });
        for (let index = pending.length - 1; index >= 0; index--) {
          if (pending[index].kind === 'progress') pending.splice(index, 1);
        }
        pending.push(sample);
        void pump();
        return receipt;
      } else {
        if (sample.rank < lastRank) return;
        const state = activities.get(sample.rank);
        if (!state || sample.rank !== lastRank || state.totalBytes !== sample.totalBytes ||
            state.entriesTotal !== sample.entriesTotal) throw invalid();
        if (sample.processedBytes < state.processedBytes ||
            (sample.entriesProcessed ?? 0) < (state.entriesProcessed ?? 0)) return;
        state.processedBytes = sample.processedBytes;
        state.entriesProcessed = sample.entriesProcessed;
        const index = pending.findIndex(item => item.rank === sample.rank && item.kind === 'progress');
        if (index < 0) pending.push(sample);
        else pending[index] = sample;
      }
      void pump();
    },
    async drain() {
      while (active || pending.length) await new Promise(resolve => idleWaiters.push(resolve));
      if (failure !== null) throw failure;
    }
  };
}

function normalizeIssuedActions(value) {
  if (!Array.isArray(value) || Object.getPrototypeOf(value) !== Array.prototype || value.length > MAX_OUTCOME_ACTIONS) throw invalid();
  const seen = new Set();
  return value.map(item => {
    const descriptors = strictObject(item, ['actionId', 'opaqueRef']);
    const actionId = assertIdentifier(descriptors.actionId.value);
    const opaqueRef = assertIdentifier(descriptors.opaqueRef.value);
    if (seen.has(actionId)) throw invalid();
    seen.add(actionId);
    return { actionId, opaqueRef };
  });
}

function hasVerifiedRetainedArtifact(plan) {
  const artifact = plan?.artifact;
  if (!artifact || typeof artifact !== 'object' || Array.isArray(artifact) ||
      !SHA256.test(artifact.setDigest || '') || !Array.isArray(artifact.parts) || artifact.parts.length < 1) return false;
  const partIds = new Set();
  for (const part of artifact.parts) {
    if (!part || typeof part !== 'object' || Array.isArray(part) ||
        typeof part.partId !== 'string' || !IDENTIFIER.test(part.partId) || partIds.has(part.partId) ||
        typeof part.measuredSize !== 'string' || !/^(?:0|[1-9][0-9]*)$/.test(part.measuredSize) ||
        !SHA256.test(part.sha256 || '')) return false;
    partIds.add(part.partId);
  }
  return true;
}

function mutationOperationKind(plan) {
  const operation = plan?.operation;
  if (!operation || typeof operation !== 'object' || Array.isArray(operation)) throw stale();
  let kind;
  if (operation.kind === 'install') {
    if (operation.serverKind === 'new') kind = 'install-new';
    else if (operation.serverKind === 'existing') kind = 'install-existing';
  } else if (operation.kind === 'files-only' && operation.serverKind === 'new' &&
      plan.requirements?.filesOnlySafetyConfirmed === true && plan.inspection?.kind === 'files-only') {
    kind = 'import-files-only-new';
  } else if (operation.kind === 'uninstall' && operation.serverKind === 'existing') {
    const confirmation = plan.ownership?.confirmation;
    if (!confirmation || typeof confirmation.unchangedManagedRemovalCount !== 'string' ||
        !/^(0|[1-9][0-9]*)$/.test(confirmation.unchangedManagedRemovalCount) ||
        !Array.isArray(confirmation.preservedCategories) || typeof confirmation.possibleNonRunnable !== 'boolean' ||
        confirmation.instanceRetained !== true || confirmation.worldsRetained !== true) throw stale();
    kind = 'uninstall-managed';
  } else if (operation.kind === 'upgrade') {
    kind = 'update';
  } else if (['downgrade', 'switch', 'repair', 'rollback-restore-point', 'detach'].includes(operation.kind)) {
    kind = operation.kind;
  }
  if (!MUTATION_OPERATION_KINDS.has(kind) || typeof operation.instanceId !== 'string' ||
      !IDENTIFIER.test(operation.instanceId) || !Number.isSafeInteger(operation.expectedContentRevision) ||
      operation.expectedContentRevision < 0) throw stale();
  return kind;
}

function selectedPinnedRestorePoint(plan, choices) {
  if (!Array.isArray(plan.restorePoints) || choices.restorePointId === null) return null;
  return plan.restorePoints.find(point => point && typeof point === 'object' && point.id === choices.restorePointId) || null;
}

function safeErrorCode(error) {
  return typeof error?.code === 'string' && /^[A-Z][A-Z0-9_]{0,63}$/.test(error.code) ? error.code : 'COMMIT_FAILED';
}

function safeFailureLogMessage(error) {
  if (!(error instanceof ModpackError)) return 'The operation stopped';
  const descriptor = Object.getOwnPropertyDescriptor(error, 'safeMessage');
  return descriptor && Object.hasOwn(descriptor, 'value') && typeof descriptor.value === 'string'
    ? descriptor.value
    : 'The operation stopped';
}

function safeFailureField(error) {
  if (!(error instanceof ModpackError) || error.code !== 'PLAN_STALE') return null;
  try {
    const details = Object.getOwnPropertyDescriptor(error, 'details');
    if (!details || !Object.hasOwn(details, 'value')) return null;
    const value = details.value;
    if (!value || typeof value !== 'object' || Array.isArray(value) ||
        Object.getPrototypeOf(value) !== Object.prototype || Object.getOwnPropertySymbols(value).length !== 0) return null;
    const field = Object.getOwnPropertyDescriptor(value, 'field');
    return field && Object.hasOwn(field, 'value') &&
      typeof field.value === 'string' && /^[A-Za-z][A-Za-z0-9.]{0,127}$/.test(field.value)
      ? field.value
      : null;
  } catch {
    return null;
  }
}

function destinationRecoveryFailureReason(error, { operationKind, failureStep } = {}) {
  if (!NEW_SERVER_OPERATION_KINDS.has(operationKind) || failureStep !== 'acquire-mutation' ||
      !(error instanceof ModpackError)) return null;
  try {
    const code = Object.getOwnPropertyDescriptor(error, 'code');
    const details = Object.getOwnPropertyDescriptor(error, 'details');
    if (!code || !Object.hasOwn(code, 'value') || code.value !== 'RECOVERY_REQUIRED' ||
        !details || !Object.hasOwn(details, 'value')) return null;
    const value = details.value;
    if (!value || typeof value !== 'object' || Array.isArray(value) ||
        Object.getPrototypeOf(value) !== Object.prototype || Object.getOwnPropertySymbols(value).length !== 0) return null;
    const operationId = Object.getOwnPropertyDescriptor(value, 'operationId');
    return operationId && Object.hasOwn(operationId, 'value') &&
      typeof operationId.value === 'string' && IDENTIFIER.test(operationId.value)
      ? 'destination-recovery'
      : null;
  } catch {
    return null;
  }
}

function publicSource(source) {
  if (!source) return null;
  const common = {
    provider: source.provider,
    version: source.version,
    title: source.title
  };
  if (source.provider === 'github') {
    return {
      ...common,
      repositoryId: source.repositoryId,
      releaseId: source.releaseId,
      githubOwner: source.githubOwner,
      githubRepo: source.githubRepo,
      ...(source.channel === undefined ? {} : {
        channel: source.channel,
        prerelease: source.prerelease,
        publishedAt: source.publishedAt
      })
    };
  }
  if (source.provider === 'modrinth') {
    return {
      ...common,
      projectId: source.projectId,
      versionId: source.versionId,
      ...(source.channel === undefined ? {} : {
        channel: source.channel,
        prerelease: source.prerelease,
        publishedAt: source.publishedAt
      })
    };
  }
  if (source.provider === 'local') {
    return { ...common, importId: source.importId, artifactSha256: source.artifactSha256 };
  }
  throw invalid();
}

function publicHistoryEntry(entry) {
  const result = {
    schemaVersion: entry.schemaVersion,
    operationId: entry.operationId,
    sequence: entry.sequence,
    kind: entry.kind,
    outcome: entry.outcome,
    timestamp: entry.timestamp,
    sourceRevision: entry.sourceRevision,
    targetRevision: entry.targetRevision
  };
  for (const key of ['restorePointId', 'restorePointSha256', 'sourceRuntime', 'targetRuntime']) {
    if (entry[key] !== undefined) result[key] = clone(entry[key]);
  }
  return result;
}

function assertResolvedInstance(value, expectedInstanceId) {
  const descriptors = strictObject(value, ['instanceId', 'serverPath', 'priorRunning']);
  const instanceId = descriptors.instanceId.value;
  const serverPath = descriptors.serverPath.value;
  const priorRunning = descriptors.priorRunning.value;
  if (instanceId !== expectedInstanceId || typeof serverPath !== 'string' || serverPath.length < 1 ||
      typeof priorRunning !== 'boolean') throw stale();
  return deepFreeze({ instanceId, serverPath, priorRunning });
}

class ModpackLifecycleService {
  #planResults = new WeakMap();
  #unrecordedLaunchClosures = new Map();
  #admittedTaskIds = new WeakMap();
  #admittedTaskSequence = 0;
  constructor({
    sourceResolver,
    artifactDownloader,
    archiveInspector,
    inspectionLoader,
    planningAdapter,
    planRegistry,
    operationStore,
    mutationCoordinator = null,
    mutationRuntime = null,
    instanceResolver = null,
    resolveServerSelection = null,
    stateRepository = null,
    stateObserver = null,
    stateEventSink = null,
    outcomeActionIssuer = null,
    assertAdmission = () => {},
    destinationReservations = null,
    launchOwner = null,
    launchRecoveryRegistry = null,
    launchRegistrationState = null,
    launchUnstartedTargetVerifier = null,
    launchTerminalPublicationAvailable = false,
    allowNewServerLaunchBindings = false,
    clock = () => Date.now(),
    workspaceRegistry = inspectionLoader?.workspaceRegistry ?? planRegistry?.workspaceRegistry ?? null,
    yieldControl = defaultYieldControl,
    snapshotProgressClock = () => performance.now()
  } = {}) {
    if (!sourceResolver || typeof sourceResolver.resolveArtifactSetPlan !== 'function' ||
        !artifactDownloader || typeof artifactDownloader.downloadSet !== 'function' ||
        !archiveInspector || typeof archiveInspector.inspectArchive !== 'function' ||
        !inspectionLoader || typeof inspectionLoader.loadInspection !== 'function' ||
        !planningAdapter || typeof planningAdapter.createPlan !== 'function' ||
        !planRegistry || typeof planRegistry.create !== 'function' || typeof planRegistry.get !== 'function' ||
        typeof planRegistry.claim !== 'function' ||
        !operationStore || typeof operationStore.get !== 'function' || typeof operationStore.requestCancellation !== 'function' ||
        (stateObserver !== null && (!stateObserver || typeof stateObserver.read !== 'function' ||
          typeof stateObserver.listHistory !== 'function')) ||
        (stateEventSink !== null && typeof stateEventSink !== 'function') ||
        (outcomeActionIssuer !== null && (!outcomeActionIssuer || typeof outcomeActionIssuer.issue !== 'function')) ||
        (workspaceRegistry !== null && (!workspaceRegistry || typeof workspaceRegistry.releaseOwner !== 'function')) ||
        typeof assertAdmission !== 'function' || typeof clock !== 'function' || typeof allowNewServerLaunchBindings !== 'boolean' ||
        (allowNewServerLaunchBindings && (!launchOwner || !destinationReservations)) ||
        (launchUnstartedTargetVerifier !== null && typeof launchUnstartedTargetVerifier !== 'function') ||
        typeof yieldControl !== 'function' || typeof snapshotProgressClock !== 'function') {
      throw invalid();
    }
    this.sourceResolver = sourceResolver;
    this.artifactDownloader = artifactDownloader;
    this.archiveInspector = archiveInspector;
    this.inspectionLoader = inspectionLoader;
    this.planningAdapter = planningAdapter;
    this.planRegistry = planRegistry;
    this.operationStore = operationStore;
    this.mutationCoordinator = mutationCoordinator;
    this.mutationRuntime = mutationRuntime;
    this.instanceResolver = instanceResolver;
    if (resolveServerSelection !== null && typeof resolveServerSelection !== 'function') throw invalid();
    this.resolveServerSelection = resolveServerSelection;
    this.stateRepository = stateRepository;
    // Read-only classification for getState and listHistory only. Planning,
    // verification and every mutation keep the strict repository.
    this.stateObserver = stateObserver ?? stateRepository;
    this.stateEventSink = stateEventSink;
    this.outcomeActionIssuer = outcomeActionIssuer;
    this.workspaceRegistry = workspaceRegistry;
    this.yieldControl = yieldControl;
    this.snapshotProgressClock = snapshotProgressClock;
    this.inspections = new Map();
    this.planningInspections = new Map();
    this.inspectionDisposals = new Map();
    this.activeOperations = new Map();
    this.releasedClaims = new Set();
    this.assertAdmission = assertAdmission;
    this.admissionClosing = false;
    this.admittedTasks = new Set();
    this.destinationReservations = destinationReservations;
    this.launchOwner = launchOwner;
    this.launchRecoveryRegistry = launchRecoveryRegistry;
    this.launchRegistrationState = launchRegistrationState;
    this.launchUnstartedTargetVerifier = launchUnstartedTargetVerifier;
    this.launchTerminalPublicationAvailable = launchTerminalPublicationAvailable;
    this.allowNewServerLaunchBindings = allowNewServerLaunchBindings;
    this.launchClock = clock;
    this.localAdmissionGeneration = 0;
    this.pendingNewServerAdmissions = new Map();
    this.newServerLaunchIds = new Set();
    this.launchSettlements = new Map();
    this.launchSnapshots = new Map();
    this.launchCursors = new Map();
    if (destinationReservations) {
      destinationReservations.beforeUnlaunchedRelease = instanceId => {
        this.localAdmissionGeneration++;
        return this.planRegistry.invalidateReservation(instanceId);
      };
      // A new-server destination gets the preflight folder-shape refusal when it
      // is picked, before any preflight download or inspection is reviewed.
      const captureReservation = destinationReservations.captureReservation;
      if (typeof planningAdapter.assertDestinationShape === 'function' && typeof captureReservation === 'function' &&
          !SHAPE_CHECKED_CAPTURES.has(captureReservation)) {
        const captureSupportedDestination = function captureSupportedDestination(request) {
          planningAdapter.assertDestinationShape(request?.targetPath);
          return captureReservation.call(this, request);
        };
        SHAPE_CHECKED_CAPTURES.add(captureSupportedDestination);
        destinationReservations.captureReservation = captureSupportedDestination;
      }
    }
  }

  get admissionGeneration() { return this.localAdmissionGeneration + (this.planRegistry.fenceGeneration ?? 0); }

  // Validated startup inventory/live publication only; not a public catalogue or
  // evidence cache. Every settlement rereads durable bytes and recovery authority.
  rememberNewServerLaunch({ job, binding }) {
    if (job.serverId !== binding.instanceId) throw invalid();
    this.newServerLaunchIds.add(job.jobId);
  }

  async recordUnrecordedLaunchClosure({ jobId, instanceId, targetPath }) {
    if (!this.newServerLaunchIds.has(jobId)) return false;
    const epoch = this.launchOwner.epoch;
    this.launchOwner.assertCurrent(epoch, { allowClosing: true });
    const launch = await this.operationStore.getNewServerLaunch(jobId, epoch);
    this.launchOwner.assertCurrent(epoch, { allowClosing: true });
    if (!launch || launch.binding.instanceId !== instanceId ||
        launch.binding.targetPath !== normalizeRecoveryTargetPath(targetPath)) throw recoveryRequired();
    this.#unrecordedLaunchClosures.set(jobId, { epoch, binding: launch.binding });
    return true;
  }

  // The executor's own knowledge, not a shape inferred later: this new-server
  // attempt stopped before revalidate (the first runtime step that may create
  // recovery evidence or touch the target), holds no recovery record, candidate or
  // restore point, proved its runtime and cleanup, and its destination is still
  // physically the captured reservation. Its terminal can then carry the release.
  // Recovery refusals keep their own handling and never record this closure.
  async #recordPreLeaseLaunchClosure({ claimed, operationKind, state, error, cleanupError }) {
    const jobId = claimed.jobId;
    if (!NEW_SERVER_OPERATION_KINDS.has(operationKind) || state.revalidateStarted || state.recoveryRecordPrepared ||
        state.candidateBuilt || state.restorePointAttempted || state.restorePoint !== null || cleanupError !== null ||
        error?.runtimeWritersUnproven === true || safeErrorCode(error) === 'RECOVERY_REQUIRED' ||
        this.mutationCoordinator?.globalRecoveryBlock === true || !this.newServerLaunchIds.has(jobId) ||
        !this.launchRecoveryRegistry || typeof this.launchRegistrationState !== 'function' ||
        typeof this.launchUnstartedTargetVerifier !== 'function') return false;
    try {
      const epoch = this.launchOwner.epoch;
      this.launchOwner.assertCurrent(epoch, { allowClosing: true });
      const launch = await this.operationStore.getNewServerLaunch(jobId, epoch);
      this.launchOwner.assertCurrent(epoch, { allowClosing: true });
      if (!launch || launch.job.operationKind !== operationKind || launch.binding.destinationDisposition !== 'held' ||
          launch.binding.instanceId !== claimed.plan.operation.instanceId) return false;
      if (await this.launchUnstartedTargetVerifier(launch) !== true) return false;
      this.launchOwner.assertCurrent(epoch, { allowClosing: true });
      this.#unrecordedLaunchClosures.set(jobId, { epoch, binding: launch.binding, preLease: true });
      return true;
    } catch {
      return false;
    }
  }

  settleJobDestination({ jobId, disposition, terminalUpdate } = {}) {
    if (!this.newServerLaunchIds.has(jobId)) return Promise.resolve(null); // known v1 fallback only
    const epoch = this.launchOwner.epoch;
    this.launchOwner.assertCurrent(epoch, { allowClosing: true });
    return this.#trackAdmittedTask(this.#settleJobDestination({ jobId, disposition, terminalUpdate, epoch }));
  }

  async #settleJobDestination({ jobId, disposition, terminalUpdate, epoch }) {
    if (!['released', 'consumed'].includes(disposition) || !this.launchRecoveryRegistry ||
        typeof this.launchRegistrationState !== 'function') throw recoveryRequired();
    const assertCurrent = () => this.launchOwner.assertCurrent(epoch, { allowClosing: true });
    let launch = await this.operationStore.getNewServerLaunch(jobId, epoch); assertCurrent();
    if (!launch) throw recoveryRequired();
    const initial = launch;
    return this.destinationReservations.withDestinationGate(initial.binding.targetPath, async () => {
      let lastError;
      for (let attempt = 0; attempt < 2; attempt++) {
        assertCurrent();
        launch = await this.operationStore.getNewServerLaunch(jobId, epoch); assertCurrent();
        if (!launch || launch.job.operationKind !== initial.job.operationKind ||
            !isDeepStrictEqual({ ...launch.binding, destinationDisposition: 'held' },
              { ...initial.binding, destinationDisposition: 'held' })) throw recoveryRequired();
        const evidence = await readLaunchRecoveryEvidence({ recoveryRegistry: this.launchRecoveryRegistry, launch, assertCurrent,
          terminalPublicationAvailable: this.launchTerminalPublicationAvailable });
        const registrationState = await this.launchRegistrationState(launch); assertCurrent();
        const live = this.#unrecordedLaunchClosures.get(jobId);
        const liveClosure = terminalUpdate && disposition === 'released' && live?.epoch === epoch &&
          isDeepStrictEqual({ ...launch.binding, destinationDisposition: 'held' }, { ...live.binding, destinationDisposition: 'held' }) &&
          evidence.cleanEvidence && registrationState === 'absent' &&
          (!live.preLease || await this.#reproveUnstartedTarget(launch, assertCurrent));
        const destinationRecovery = isDestinationRecoveryClosure(launch.job, evidence, registrationState);
        const unstartedClosure = !terminalUpdate && disposition === 'released' && launch.binding.destinationDisposition === 'held' &&
          await this.#verifyUnstartedLaunchClosure(launch, evidence, registrationState, assertCurrent);
        // The older recovery remains a restriction, not this attempt's closure.
        const classification = classifyLaunchDestination({ ...launch, registrationState,
          recoveryEvidence: destinationRecovery ? { destinationRecovery: true } : evidence });
        if (liveClosure || unstartedClosure) Object.assign(classification, { disposition: 'released', settlementStatus: 'repair-pending',
          reason: 'settlement-repair-required', recoveryAvailable: false });
        this.launchSettlements.set(jobId, classification);
        if (classification.disposition !== disposition || (terminalUpdate && !liveClosure &&
            launch.binding.destinationDisposition === 'held')) throw recoveryRequired();
        assertCurrent();
        try {
          await this.operationStore.settleNewServerDestination(jobId, { expectedInstanceId: launch.binding.instanceId,
            expectedRecordRevision: launch.recordRevision, nextDisposition: disposition, ...(terminalUpdate ? { terminalUpdate } : {}) }, epoch);
        } catch (error) {
          lastError = error; assertCurrent();
          const reread = await this.operationStore.getNewServerLaunch(jobId, epoch); assertCurrent();
          if (!reread || !isDeepStrictEqual({ ...reread.binding, destinationDisposition: 'held' },
              { ...initial.binding, destinationDisposition: 'held' })) throw recoveryRequired(error);
          if (reread.binding.destinationDisposition === disposition) {
            // Idempotent storage validation proves the exact terminal pair too.
            await this.operationStore.settleNewServerDestination(jobId, { expectedInstanceId: reread.binding.instanceId,
              expectedRecordRevision: reread.recordRevision, nextDisposition: disposition, ...(terminalUpdate ? { terminalUpdate } : {}) }, epoch);
          } else if (attempt === 0 && reread.binding.destinationDisposition === 'held') continue;
          else throw recoveryRequired(error);
        }
        const confirmed = await this.operationStore.getNewServerLaunch(jobId, epoch); assertCurrent();
        if (!confirmed || confirmed.binding.destinationDisposition !== disposition ||
            !isDeepStrictEqual({ ...confirmed.binding, destinationDisposition: 'held' },
              { ...initial.binding, destinationDisposition: 'held' })) throw recoveryRequired(lastError);
        // The durable disposition is confirmed: settle memory before anything that
        // can still refuse, so a caller never sees a held folder that disk released.
        this.destinationReservations.removeConfirmedJobHold({ jobId, instanceId: confirmed.binding.instanceId, disposition });
        this.#unrecordedLaunchClosures.delete(jobId);
        this.launchSettlements.set(jobId, classifyLaunchDestination({ ...confirmed, registrationState,
          recoveryEvidence: { owned: this.hasActiveJob(jobId) } }));
        if (disposition === 'released' && registrationState === 'absent' &&
            typeof this.mutationCoordinator?.retireAbandonedIncarnation === 'function') {
          try {
            this.mutationCoordinator.retireAbandonedIncarnation({ instanceId: confirmed.binding.instanceId,
              serverPath: confirmed.binding.targetPath }, { operationId: jobId });
          } catch {
            // Best effort: an unretired alias keeps refusing that folder (fail closed) until a restart.
            console.warn('Modpack setup: a released destination keeps its server alias until Minecraft Core restarts');
          }
        }
        return confirmed;
      }
      throw recoveryRequired(lastError);
    });
  }

  // A pre-lease closure was recorded outside the destination gate; reprove the
  // untouched target inside it before the terminal and its release are published.
  async #reproveUnstartedTarget(launch, assertCurrent) {
    let verified = false;
    try { verified = await this.launchUnstartedTargetVerifier(launch) === true; }
    catch { verified = false; }
    assertCurrent();
    return verified;
  }

  async #verifyUnstartedLaunchClosure(launch, evidence, registrationState, assertCurrent) {
    if (!(isUnstartedLaunchFailure(launch.job) || isUnstartedLaunchCancellation(launch.job)) ||
        !evidence.cleanEvidence || registrationState !== 'absent' ||
        typeof this.launchUnstartedTargetVerifier !== 'function' ||
        typeof this.mutationCoordinator?.assertUnstartedMutation !== 'function') return false;
    const assertUnowned = () => {
      assertCurrent();
      if (this.hasActiveJob(launch.job.jobId) || this.pendingNewServerAdmissions.size !== 0 ||
          !(this.planRegistry.claimedPlans instanceof Map) || [...this.planRegistry.claimedPlans.values()].some(claim =>
            claim.jobId === launch.job.jobId || claim.planId === launch.binding.planId)) throw recoveryRequired();
      this.mutationCoordinator.assertUnstartedMutation({ instanceId: launch.binding.instanceId,
        serverPath: launch.binding.targetPath }, { operationId: launch.job.jobId });
    };
    assertUnowned();
    if (await this.launchUnstartedTargetVerifier(launch) !== true) throw recoveryRequired();
    assertUnowned();
    const freshEvidence = await readLaunchRecoveryEvidence({ recoveryRegistry: this.launchRecoveryRegistry, launch, assertCurrent,
      allowTerminalPublication: false, terminalPublicationAvailable: this.launchTerminalPublicationAvailable });
    const freshRegistration = await this.launchRegistrationState(launch); assertUnowned();
    const fresh = await this.operationStore.getNewServerLaunch(launch.job.jobId, this.launchOwner.epoch); assertUnowned();
    if (!freshEvidence.cleanEvidence || freshRegistration !== 'absent' || !fresh ||
        !isDeepStrictEqual(fresh.recordRevision, launch.recordRevision) || !isDeepStrictEqual(fresh.binding, launch.binding)) throw recoveryRequired();
    if (await this.launchUnstartedTargetVerifier(fresh) !== true) throw recoveryRequired();
    assertUnowned();
    return true;
  }

  closeAdmission() {
    this.launchSnapshots.clear(); this.launchCursors.clear();
    if (!this.admissionClosing) { this.admissionClosing = true; this.localAdmissionGeneration++; }
  }

  #launchReadState(epoch) {
    this.launchOwner.assertCurrent(epoch);
    return { admission: this.admissionGeneration, publication: this.operationStore.getLaunchPublicationState(epoch) };
  }

  #launchReadStable(epoch, before) {
    const after = this.#launchReadState(epoch);
    return !before.publication.pending && !after.publication.pending && before.admission === after.admission &&
      before.publication.generation === after.publication.generation;
  }

  async reconcileNewServerLaunch(input) {
    const { validateModpackIpcRequest, validateModpackIpcResult } = require('../modpacks/ipc-schemas.cjs');
    const channel = 'modpacks:reconcile-new-server-launch';
    const request = validateModpackIpcRequest(channel, input);
    const finish = value => validateModpackIpcResult(channel, { ok: true, value: { ...request, ...value } }, request).value;
    if (!/^plan-launch-v1-[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(request.planId)) {
      return finish({ status: 'unavailable', reason: 'legacy-correlation-unavailable' });
    }
    const epoch = this.launchOwner?.epoch;
    const pending = () => {
      const entry = this.pendingNewServerAdmissions.get(request.planId);
      if (entry && entry.planFingerprint !== request.planFingerprint) throw invalid();
      return finish({ status: 'pending', ...(entry && this.launchClock() - entry.createdAt >= 30000 ? { reason: 'admission-unresolved' } : {}) });
    };
    let before;
    try { before = this.#launchReadState(epoch); } catch { return pending(); }
    let launch;
    try { launch = await this.operationStore.findNewServerLaunch(request, epoch); }
    catch (error) {
      try { this.launchOwner.assertCurrent(epoch); } catch { return pending(); }
      if (error?.code === 'INVALID_REQUEST') throw error;
      if (error?.code === 'PLAN_STALE') return pending();
      return finish({ status: 'recovery-required', reason: 'invalid-durable-evidence' });
    }
    try {
      if (!this.#launchReadStable(epoch, before)) return pending();
      const entry = this.pendingNewServerAdmissions.get(request.planId);
      if (entry && entry.planFingerprint !== request.planFingerprint) throw invalid();
      if (!launch) {
        if (entry) return pending();
        // get() can expire/invalidate/clean a plan. This read inspects only the
        // existing registry records; it never grants claim or cleanup authority.
        if (!(this.planRegistry.plans instanceof Map) || !(this.planRegistry.claimedPlans instanceof Map)) return pending();
        const record = this.planRegistry.plans.get(request.planId);
        const claimed = [...this.planRegistry.claimedPlans.values()].find(item => item.planId === request.planId);
        if ([record, claimed].some(item => item && item.fingerprint !== request.planFingerprint)) throw invalid();
        if (!record && !claimed && (typeof this.planRegistry.readIssuedNewServerPlanFingerprint !== 'function' ||
            this.planRegistry.readIssuedNewServerPlanFingerprint(request.planId) !== request.planFingerprint)) throw invalid();
        // A retained claim or elapsed clock alone is not a completed plan fence.
        if (claimed || (record?.claimable === true && this.launchClock() >= record.expiresAtMs)) return pending();
        const usable = record?.claimable === true;
        if (!this.#launchReadStable(epoch, before)) return pending();
        return finish({ status: usable ? 'not-observed' : 'not-started' });
      }
      launch = await this.destinationReservations.withDestinationGate(launch.binding.targetPath,
        () => this.operationStore.getNewServerLaunch(launch.job.jobId, epoch));
      if (!launch || !this.#launchReadStable(epoch, before)) return pending();
      // Terminal getJob may drain settlement, which needs the path gate.
      const job = await this.getJob(launch.job.jobId);
      if (!job || !this.#launchReadStable(epoch, before)) return pending();
      const current = await this.operationStore.getNewServerLaunch(job.jobId, epoch);
      if (!current || current.binding.planId !== request.planId || current.binding.planFingerprint !== request.planFingerprint ||
          current.job.serverId !== job.serverId || current.job.operationKind !== job.operationKind ||
          !isDeepStrictEqual({ ...current.binding, destinationDisposition: 'held' }, { ...launch.binding, destinationDisposition: 'held' })) {
        return finish({ status: 'recovery-required', reason: 'conflicting-evidence' });
      }
      let evidence = {};
      let registrationState = 'absent';
      if (this.launchRecoveryRegistry) {
        try {
          evidence = await readLaunchRecoveryEvidence({ recoveryRegistry: this.launchRecoveryRegistry, launch: current,
            assertCurrent: () => this.launchOwner.assertCurrent(epoch), allowTerminalPublication: false,
            terminalPublicationAvailable: this.launchTerminalPublicationAvailable });
        } catch {
          this.launchOwner.assertCurrent(epoch);
          evidence = { corrupt: true };
        }
        if (evidence.record && !evidence.active && !evidence.pendingTerminalPublication &&
            typeof this.launchRecoveryRegistry.loadPublishedTerminalEvidence === 'function') {
          try {
            const published = await this.launchRecoveryRegistry.loadPublishedTerminalEvidence(job.jobId, {
              expectedTarget: { kind: 'new', stableServerId: job.serverId, path: current.binding.targetPath },
              expectedOperationKind: job.operationKind === 'install-new' ? 'install' : 'import'
            });
            this.launchOwner.assertCurrent(epoch);
            evidence = { ...evidence, record: published.record, terminalPublished: true };
          } catch { this.launchOwner.assertCurrent(epoch); }
        }
      }
      if (typeof this.launchRegistrationState === 'function') {
        try { registrationState = await this.launchRegistrationState(current); }
        catch { this.launchOwner.assertCurrent(epoch); registrationState = 'conflict'; }
      }
      if (!this.#launchReadStable(epoch, before)) return pending();
      const verified = await this.operationStore.getNewServerLaunch(job.jobId, epoch);
      if (!verified || !isDeepStrictEqual(verified.recordRevision, current.recordRevision) || !this.#launchReadStable(epoch, before)) return pending();
      const destinationRecovery = isDestinationRecoveryClosure(current.job, evidence, registrationState);
      const classified = classifyLaunchDestination({ ...current, registrationState,
        recoveryEvidence: { ...(destinationRecovery ? { destinationRecovery: true } : evidence), owned: this.hasActiveJob(job.jobId) } });
      const settlement = current.binding.destinationDisposition !== 'held' &&
        ['repair-pending', 'recovery-required'].includes(classified.settlementStatus)
        ? { settlementStatus: 'support-required', reason: 'conflicting-evidence', recoveryAvailable: false } : classified;
      return finish({ status: 'started', job: current.job, settlement: {
        status: settlement.settlementStatus, destinationDisposition: current.binding.destinationDisposition,
        ...(settlement.reason ? { reason: settlement.reason } : {}), recoveryAvailable: settlement.recoveryAvailable
      } });
    } catch (error) {
      try { this.launchOwner.assertCurrent(epoch); } catch { return pending(); }
      if (error?.code === 'INVALID_REQUEST') throw error;
      if (error?.code === 'PLAN_STALE') return pending();
      return finish({ status: 'recovery-required', reason: 'invalid-durable-evidence' });
    }
  }

  async listNewServerLaunches(input = {}) {
    const { validateModpackIpcRequest, validateModpackIpcResult } = require('../modpacks/ipc-schemas.cjs');
    const channel = 'modpacks:list-new-server-launches'; const request = validateModpackIpcRequest(channel, input);
    const expired = () => new ModpackError('LAUNCH_CURSOR_EXPIRED', 'The setup list expired. Refresh it to continue.', { retryable: true });
    const epoch = this.launchOwner?.epoch; const now = this.launchClock(); const limit = request.limit ?? 50;
    let snapshot; let offset = 0;
    if (request.cursor) {
      const cursor = this.launchCursors.get(request.cursor); snapshot = cursor?.snapshot; offset = cursor?.offset;
      if (!snapshot || snapshot.epoch !== epoch || now >= snapshot.expiresAt || !this.launchSnapshots.has(snapshot.id)) throw expired();
      try { this.launchOwner.assertCurrent(epoch); } catch { throw expired(); }
    } else {
      const makeSlot = () => {
        if (this.launchSnapshots.size < 4) return;
        const oldestExpired = [...this.launchSnapshots.values()].filter(item => this.launchClock() >= item.expiresAt)
          .sort((a, b) => a.expiresAt - b.expiresAt)[0];
        if (!oldestExpired) throw new ModpackError('LAUNCH_DISCOVERY_CAPACITY', 'The setup list is busy. Try again shortly.', { retryable: true });
        this.launchSnapshots.delete(oldestExpired.id);
        for (const [token, cursor] of this.launchCursors) if (cursor.snapshot === oldestExpired) this.launchCursors.delete(token);
      };
      // Do not evict until the new immutable identity set is ready to install.
      if (this.launchSnapshots.size >= 4 && ![...this.launchSnapshots.values()].some(item => now >= item.expiresAt)) {
        throw new ModpackError('LAUNCH_DISCOVERY_CAPACITY', 'The setup list is busy. Try again shortly.', { retryable: true });
      }
      const before = this.#launchReadState(epoch);
      const pending = [...this.pendingNewServerAdmissions.values()].map(entry => ({ planId: entry.planId,
        planFingerprint: entry.planFingerprint, createdAt: new Date(entry.createdAt).toISOString() }));
      let launches;
      try { launches = await this.operationStore.listNewServerLaunchBindings(epoch); }
      catch (error) {
        if (error?.code !== 'PLAN_STALE') throw error;
        throw new ModpackError('PLAN_STALE', 'The setup list changed. Refresh it to continue.', { retryable: true });
      }
      if (!this.#launchReadStable(epoch, before)) throw new ModpackError('PLAN_STALE', 'The setup list changed. Refresh it to continue.', { retryable: true });
      const identities = new Map(pending.map(item => [item.planId, item]));
      for (const launch of launches) {
        const binding = launch.binding;
        identities.set(binding.planId, { planId: binding.planId, planFingerprint: binding.planFingerprint,
          createdAt: launch.job.createdAt, serverId: launch.job.serverId, operationKind: launch.job.operationKind, displayName: binding.displayName });
      }
      if (identities.size > 2000) throw new ModpackError('LAUNCH_LIST_LIMIT_EXCEEDED',
        'Too many setups are available to list. Use an exact setup reference.', { retryable: false });
      const items = [...identities.values()].sort((a, b) => b.createdAt < a.createdAt ? -1 : b.createdAt > a.createdAt ? 1 : a.planId < b.planId ? -1 : a.planId > b.planId ? 1 : 0);
      makeSlot(); // another concurrent capture may have taken the last slot
      snapshot = { id: randomUUID(), epoch, expiresAt: this.launchClock() + 120000, items: deepFreeze(items), cursors: new Map() };
      this.launchSnapshots.set(snapshot.id, snapshot);
    }
    const items = [];
    for (const identity of snapshot.items.slice(offset, offset + limit)) {
      const result = await this.reconcileNewServerLaunch({ planId: identity.planId, planFingerprint: identity.planFingerprint });
      const summary = { ...identity, status: result.status };
      if (result.status === 'started') {
        summary.serverId = result.job.serverId; summary.operationKind = result.job.operationKind;
        summary.jobId = result.job.jobId; summary.settlement = result.settlement;
        // A pending-only captured identity may become durable between pages.
        if (!summary.displayName) {
          const launch = await this.operationStore.getNewServerLaunch(result.job.jobId, epoch);
          if (!launch || launch.binding.planId !== identity.planId || launch.binding.planFingerprint !== identity.planFingerprint) throw recoveryRequired();
          summary.displayName = launch.binding.displayName;
        }
      }
      items.push(summary);
    }
    this.launchOwner.assertCurrent(epoch);
    if (this.launchClock() >= snapshot.expiresAt || !this.launchSnapshots.has(snapshot.id)) throw expired();
    let nextCursor = null;
    if (offset + limit < snapshot.items.length) {
      const nextOffset = offset + limit;
      nextCursor = snapshot.cursors.get(nextOffset);
      if (!nextCursor) {
        nextCursor = `launch-cursor-v1-${randomUUID()}`;
        snapshot.cursors.set(nextOffset, nextCursor);
        this.launchCursors.set(nextCursor, { snapshot, offset: nextOffset });
      }
    }
    return validateModpackIpcResult(channel, { ok: true, value: { items, nextCursor } }, request).value;
  }

  #trackAdmittedTask(value) {
    const task = Promise.resolve(value);
    this.admittedTasks.add(task);
    void task.finally(() => this.admittedTasks.delete(task)).catch(() => {});
    return task;
  }

  runAdmittedWork(work) {
    if (this.admissionClosing) return Promise.reject(stale());
    try { this.assertAdmission(); return this.#trackAdmittedTask(work()); }
    catch (error) { return Promise.reject(error); }
  }

  // drain()'s own predicate: admitted work (including recovery that has not yet
  // reached its coordinator reservation), running jobs and preflight inspections.
  hasActiveWork() {
    return this.admittedTasks.size > 0 || this.activeOperations.size > 0 || this.planningInspections.size > 0;
  }

  listActiveOperationIds() {
    const ids = new Set([...this.activeOperations.keys(), ...this.planningInspections.keys()]);
    for (const task of this.admittedTasks) {
      // Admitted work has no job identity yet; give it a stable process-local one.
      let id = this.#admittedTaskIds.get(task);
      if (!id) {
        id = `admitted-work-${++this.#admittedTaskSequence}`;
        this.#admittedTaskIds.set(task, id);
      }
      ids.add(id);
    }
    return Object.freeze([...ids]);
  }

  async drain() {
    while (this.hasActiveWork()) {
      await Promise.allSettled([...this.admittedTasks, ...[...this.activeOperations.values()].map(owner => owner.settled),
        ...[...this.planningInspections.values()].map(owner => owner.settled)]);
    }
  }

  getLaunchAdmissionState(ownerEpoch) {
    this.launchOwner.assertCurrent(ownerEpoch);
    const now = this.launchClock();
    return deepFreeze({ generation: this.admissionGeneration, pending: [...this.pendingNewServerAdmissions.values()].map(entry => ({
      planId: entry.planId, planFingerprint: entry.planFingerprint, createdAt: entry.createdAt,
      jobId: entry.jobId, instanceId: entry.instanceId,
      ...(now - entry.createdAt >= 30000 ? { reason: 'admission-unresolved' } : {})
    })) });
  }

  async dispose() {
    this.closeAdmission();
    await this.drain();
    for (const inspectionId of this.inspectionDisposals.keys()) await this.disposeInspection(inspectionId);
    const inspectionIds = [...this.inspections.keys()];
    if (inspectionIds.length === 0) return 0;
    if (!this.workspaceRegistry) throw invalid();
    let firstFailure = null;
    for (const inspectionId of inspectionIds) {
      try {
        await this.workspaceRegistry.releaseOwner(inspectionId);
        this.inspections.delete(inspectionId);
      }
      catch (error) { firstFailure ??= error; }
    }
    if (firstFailure) throw firstFailure;
    return inspectionIds.length;
  }

  async inspectSource(request, options = {}) {
    return this.runAdmittedWork(() => this.#inspectSource(request, options));
  }

  async #inspectSource(request, options = {}) {
    const normalizedRequest = sourceRequest(request);
    const { onProgress, signal } = inspectionOptions(options);
    const reportProgress = inspectionProgressReporter(onProgress);
    let promotedInspectionId = null;
    try {
      throwIfInspectionCancelled(signal);
      reportProgress({ phase: 'resolving' });
      const resolution = await this.sourceResolver.resolveArtifactSetPlan(normalizedRequest, {
        signal,
        onProgress: progress => reportProgress({ ...progress, phase: 'downloading' })
      });
      throwIfInspectionCancelled(signal);
      const descriptors = strictObject(resolution, ['artifactSetPlan', 'source']);
      const source = clone(descriptors.source.value);
      reportProgress({ phase: 'downloading' });
      const verifiedArtifactSet = await this.artifactDownloader.downloadSet(descriptors.artifactSetPlan.value, {
        signal,
        onProgress: progress => reportProgress({ ...progress, phase: 'downloading' })
      });
      throwIfInspectionCancelled(signal);
      reportProgress({ phase: 'verifying' });
      const inspected = await this.archiveInspector.inspectArchive({
        verifiedArtifactSet,
        signal,
        onProgress: reportProgress
      });
      promotedInspectionId = assertIdentifier(inspected?.inspectionId);
      throwIfInspectionCancelled(signal);
      const safeInspection = publicView(publicInspectionProjection(inspected));
      const inspectionId = assertIdentifier(safeInspection.inspectionId);
      if (inspectionId !== promotedInspectionId || this.inspections.has(inspectionId)) throw stale();
      this.inspections.set(inspectionId, deepFreeze({ source, request: clone(normalizedRequest) }));
      throwIfInspectionCancelled(signal);
      return safeInspection;
    } catch (error) {
      if (promotedInspectionId) {
        this.inspections.delete(promotedInspectionId);
        try { await this.workspaceRegistry?.releaseOwner(promotedInspectionId); } catch { /* preserve primary failure */ }
      }
      throw inspectionFailure(error, signal);
    }
  }

  async cancelInspection(inspectionId) {
    const normalizedInspectionId = assertIdentifier(inspectionId);
    if (this.planningInspections.has(normalizedInspectionId)) throw new ModpackError('OPERATION_IN_PROGRESS', 'Archive preflight is already in progress');
    const session = this.inspections.get(normalizedInspectionId);
    if (!session) return false;
    if (!this.workspaceRegistry) throw invalid();
    this.inspections.delete(normalizedInspectionId);
    try {
      await this.workspaceRegistry.releaseOwner(normalizedInspectionId);
      return true;
    } catch (error) {
      this.inspections.set(normalizedInspectionId, session);
      throw error;
    }
  }

  // Trusted owner teardown only; the renderer's explicit discard still rejects active preparation.
  disposeInspection(inspectionId) {
    const id = assertIdentifier(inspectionId);
    return this.#disposeInspection(id, this.planningInspections.get(id));
  }

  // Only the exact main-process result can extend teardown through the IPC delivery decision.
  disposeUndeliverablePlan(result) {
    const retained = this.#planResults.get(result);
    if (!retained) throw invalid();
    return this.#disposeInspection(retained.inspectionId, retained.planning);
  }

  #disposeInspection(id, attempt) {
    let disposal = this.inspectionDisposals.get(id);
    if (!disposal) {
      disposal = { attempt, inFlight: null };
      this.inspectionDisposals.set(id, disposal);
    } else if (attempt) {
      if (disposal.attempt && disposal.attempt !== attempt) throw invalid();
      disposal.attempt = attempt;
    }
    if (disposal.inFlight) return disposal.inFlight;
    const run = async () => {
      for (;;) {
        const target = disposal.attempt;
        if (target) await target.settled;
        // invalidate never releases a plan that has already been claimed by a runtime.
        const result = target?.planId
          ? await this.planRegistry.invalidate(target.planId)
          : await this.cancelInspection(id);
        // IPC may have supplied its branded result while fallback cancellation was awaiting.
        if (disposal.attempt !== target) continue;
        if (this.inspectionDisposals.get(id) === disposal) this.inspectionDisposals.delete(id);
        return result;
      }
    };
    disposal.inFlight = run().finally(() => { disposal.inFlight = null; });
    return disposal.inFlight;
  }

  async createPlan(request, options = {}) {
    return this.runAdmittedWork(() => this.#createPlan(request, options));
  }

  async #createPlan(request, options = {}) {
    const ownerEpoch = this.launchOwner?.epoch;
    const normalizedRequest = planningRequest(request);
    const { onProgress } = preflightOptions(options);
    const reportProgress = preflightProgressReporter(onProgress);
    const inspectionId = normalizedRequest.inspectionId;
    const session = this.inspections.get(inspectionId);
    if (!session) throw stale();
    if (this.planningInspections.has(inspectionId) || this.inspectionDisposals.has(inspectionId)) throw new ModpackError('OPERATION_IN_PROGRESS', 'Archive preflight or owner disposal is already in progress');
    let settle;
    const planning = { settled: new Promise(resolve => { settle = resolve; }), planId: null };
    this.planningInspections.set(inspectionId, planning);
    let preparationAttempt = null;
    let cleanupFailed = false;
    try {
      if (!this.workspaceRegistry || typeof this.workspaceRegistry.beginPreparationAttempt !== 'function') throw invalid();
      preparationAttempt = this.workspaceRegistry.beginPreparationAttempt({ ownerId: inspectionId });
      const retire = async (templateOutputId = null) => {
        try { await preparationAttempt.retire({ templateOutputId }); }
        catch (error) { cleanupFailed = error?.code === 'CLEANUP_FAILED'; throw error; }
      };
      let inspection;
      try { inspection = this.inspectionLoader.loadInspection(inspectionId); }
      catch (error) { throw error instanceof ModpackError ? error : stale(error); }
      if (!inspection || inspection.inspectionId !== inspectionId) throw stale();
      const planned = await this.planningAdapter.createPlan({
        request: normalizedRequest,
        inspection,
        source: deepFreeze(clone(session.source)),
        preparationAttempt,
        onProgress: reportProgress
      });
      if (planned?.requiresConflictReview === true || planned?.requiresRuntimeRiskReview === true) {
        const riskReview = planned.requiresRuntimeRiskReview === true;
        const descriptors = strictObject(planned, riskReview ? ['requiresRuntimeRiskReview', 'runtimeRisk'] : ['requiresConflictReview', 'conflicts']);
        if (riskReview ? !descriptors.runtimeRisk.value || typeof descriptors.runtimeRisk.value !== 'object'
          : !Array.isArray(descriptors.conflicts.value) || descriptors.conflicts.value.length < 1) throw invalid();
        const review = publicView(planned);
        await retire();
        reportProgress({ phase: 'complete' });
        return review;
      }
      const descriptors = strictObject(planned, ['plan', 'sanitizedView']);
      const plan = descriptors.plan.value;
      if (!plan || typeof plan !== 'object' || Array.isArray(plan) || typeof plan.fingerprint !== 'string') throw invalid();
      const hasExecutionRecord = typeof this.planningAdapter.getExecutionRecord === 'function';
      const execution = hasExecutionRecord ? this.planningAdapter.getExecutionRecord(plan).execution : null;
      if (hasExecutionRecord && typeof execution?.templateOutputId !== 'string') throw invalid();
      await retire(execution?.templateOutputId ?? null);
      this.launchOwner?.assertCurrent(ownerEpoch);
      // The registry still holds the attempt lease: only this exact capability may seal it.
      const created = this.planRegistry.create({
        plan,
        sanitizedView: descriptors.sanitizedView.value,
        fingerprint: plan.fingerprint,
        planningSessionId: inspectionId,
        preparationAttempt
      });
      planning.planId = created.planId;
      if (this.allowNewServerLaunchBindings && plan.operation?.serverKind === 'new') {
        const reservation = this.destinationReservations.resolve(plan.operation.instanceId);
        if (!reservation) throw stale();
        await this.destinationReservations.withDestinationGate(reservation.targetPath, async () => {
          this.launchOwner.assertCurrent(ownerEpoch);
          if (this.destinationReservations.resolve(reservation.instanceId) !== reservation ||
              this.destinationReservations.isDestinationHeld(reservation.instanceId)) throw stale();
          this.planRegistry.bindNewServerReservation(created.planId, reservation.instanceId);
          this.localAdmissionGeneration++;
        });
      }
      this.inspections.delete(inspectionId);
      const result = deepFreeze({
        planId: created.planId,
        planFingerprint: created.fingerprint,
        planView: created.planView,
        expiresAt: created.expiresAt
      });
      this.#planResults.set(result, { inspectionId, planning });
      reportProgress({ phase: 'complete' });
      return result;
    } catch (error) {
      if (planning.planId) {
        try { await this.planRegistry.invalidate(planning.planId); }
        catch (cause) { throw new ModpackError('CLEANUP_FAILED', 'Prepared archive cleanup failed; discard the inspection and try again', { cause, retryable: true }); }
      }
      // A created plan sealed/transferred the capability; invalidate owns its cleanup.
      if (preparationAttempt && !cleanupFailed && !planning.planId) {
        try { await preparationAttempt.retire(); }
        catch (cleanupError) {
          throw new ModpackError('CLEANUP_FAILED', 'Prepared archive cleanup failed; discard the inspection and try again', {
            cause: new AggregateError([error, cleanupError], 'Archive preflight and its cleanup failed'), retryable: true
          });
        }
      }
      throw error;
    } finally {
      try { preparationAttempt?.finish(); }
      finally { this.planningInspections.delete(inspectionId); settle(); }
    }
  }

  async createManagementPlan(requestValue, options = {}) {
    return this.runAdmittedWork(() => this.#createManagementPlan(requestValue, options));
  }

  async #createManagementPlan(requestValue, options = {}) {
    const request = managementPlanningRequest(requestValue);
    const { onProgress } = preflightOptions(options);
    const reportProgress = preflightProgressReporter(onProgress);
    if (typeof this.planningAdapter.createManagementPlan !== 'function' ||
        !this.stateRepository || typeof this.stateRepository.read !== 'function') throw invalid();
    const instance = await this.#resolveStateInstance(request.instanceId);
    const currentState = this.stateRepository.read(instance.serverPath);
    if (!currentState || (request.operationKind !== 'rollback-restore-point' &&
        (currentState.state.modpackManaged !== true || !currentState.manifest))) throw stale();
    const planned = await this.planningAdapter.createManagementPlan({
      request,
      currentState,
      instance,
      onProgress: reportProgress
    });
    const descriptors = strictObject(planned, ['plan', 'sanitizedView', 'planningSessionId']);
    const plan = descriptors.plan.value;
    if (!plan || typeof plan !== 'object' || Array.isArray(plan) || typeof plan.fingerprint !== 'string' ||
        !SHA256.test(plan.fingerprint)) throw invalid();
    const operationDescriptors = strictObject(plan.operation, [
      'kind', 'serverKind', 'instanceId', 'expectedContentRevision', 'downgrade'
    ], ['kind', 'serverKind', 'instanceId', 'expectedContentRevision']);
    if (operationDescriptors.kind.value !== request.operationKind || operationDescriptors.serverKind.value !== 'existing' ||
        operationDescriptors.instanceId.value !== request.instanceId ||
        operationDescriptors.expectedContentRevision.value < currentState.state.contentRevision ||
        (operationDescriptors.downgrade && operationDescriptors.downgrade.value !== false)) throw stale();
    if (request.operationKind === 'rollback-restore-point' &&
        (!Array.isArray(plan.restorePoints) || !plan.restorePoints.some(point =>
          point && typeof point === 'object' && point.id === request.selectionRef))) throw stale();
    const created = this.planRegistry.create({
      plan,
      sanitizedView: descriptors.sanitizedView.value,
      fingerprint: plan.fingerprint,
      planningSessionId: assertIdentifier(descriptors.planningSessionId.value)
    });
    const result = deepFreeze({
      planId: created.planId,
      planFingerprint: created.fingerprint,
      planView: created.planView,
      expiresAt: created.expiresAt
    });
    reportProgress({ phase: 'complete' });
    return result;
  }

  async getJob(jobId) {
    let normalized;
    try { normalized = assertIdentifier(jobId); }
    catch (error) { throw stale(error); }
    let job = await this.operationStore.get(normalized);
    if (!job) throw stale();
    const active = this.activeOperations.get(normalized);
    if (active && TERMINAL_JOB_PHASES.has(job.phase)) {
      await active.settled;
      job = await this.operationStore.get(normalized);
      if (!job) throw stale();
    }
    return job;
  }

  hasActiveJob(jobId) {
    return this.activeOperations.has(assertIdentifier(jobId));
  }

  async getActiveJobs(serverIdValue) {
    const serverId = assertIdentifier(serverIdValue);
    const resolver = this.resolveServerSelection || (id => this.instanceResolver?.resolveInstance(id));
    const selection = await resolver(serverId);
    if (selection?.instanceId !== serverId) throw stale();
    const visited = new Set();
    const results = [];
    while (true) {
      const next = [...this.activeOperations].find(([, owner]) => owner.serverId === serverId && !visited.has(owner));
      if (!next) break;
      const [jobId, owner] = next;
      visited.add(owner);
      let value;
      try { value = await this.operationStore.get(jobId); }
      catch (error) {
        if (this.activeOperations.get(jobId) !== owner) continue;
        throw error;
      }
      if (this.activeOperations.get(jobId) !== owner) continue;
      const job = validatePublicJob(value);
      if (job.jobId !== jobId || job.serverId !== serverId) throw stale();
      results.push({ owner, jobId, item: { ownership: TERMINAL_JOB_PHASES.has(job.phase) ? 'settling' : 'running', job } });
    }
    return deepFreeze({ serverId, items: results.filter(({ owner, jobId }) => this.activeOperations.get(jobId) === owner).map(({ item }) => item) });
  }

  async cancelJob(jobId) {
    return this.runAdmittedWork(() => this.#cancelJob(jobId));
  }

  async #cancelJob(jobId) {
    const existing = await this.getJob(jobId);
    const active = this.activeOperations.get(existing.jobId);
    if (active?.isSettling()) {
      await active.settled;
      const settled = await this.operationStore.get(existing.jobId);
      if (!settled) throw stale();
      return settled;
    }
    const cancelledJob = await this.operationStore.requestCancellation(existing.jobId);
    active?.abort();
    return cancelledJob;
  }

  async getState(instanceIdValue) {
    const instanceId = assertIdentifier(instanceIdValue);
    const resolved = await this.#resolveStateInstance(instanceId);
    if (!this.stateObserver || typeof this.stateObserver.read !== 'function') throw invalid();
    const current = this.stateObserver.read(resolved.serverPath);
    if (!current) {
      return deepFreeze({
        type: 'modpack-state',
        instanceId,
        modpackManaged: false,
        lifecycleMode: 'unmanaged',
        source: null,
        runtime: null,
        selectedOptionalFiles: [],
        installedAt: null,
        contentRevision: null,
        managedFileCount: '0'
      });
    }
    const managedFileCount = current.manifest
      ? current.manifest.entries.filter(entry =>
        ['pack', 'runtime'].includes(entry.origin) && entry.managementPolicy === 'replaceable-managed').length
      : 0;
    return deepFreeze({
      type: 'modpack-state',
      instanceId,
      modpackManaged: current.state.modpackManaged,
      lifecycleMode: current.state.lifecycleMode || (current.state.modpackManaged ? 'managed' : 'detached'),
      source: publicSource(current.state.source),
      runtime: current.state.runtime ? clone(current.state.runtime) : null,
      selectedOptionalFiles: [...current.state.selectedOptionalFiles],
      installedAt: current.state.installedAt,
      contentRevision: current.state.contentRevision,
      managedFileCount: String(managedFileCount)
    });
  }

  async listHistory(instanceIdValue, optionsValue = {}) {
    const instanceId = assertIdentifier(instanceIdValue);
    const descriptors = strictObject(optionsValue, ['cursor', 'limit'], []);
    const cursor = descriptors.cursor?.value ?? null;
    const limit = descriptors.limit?.value ?? 50;
    if ((cursor !== null && (typeof cursor !== 'string' || cursor.length < 1 || cursor.length > 512)) ||
        !Number.isSafeInteger(limit) || limit < 1 || limit > 200) throw invalid();
    const resolved = await this.#resolveStateInstance(instanceId);
    if (!this.stateObserver || typeof this.stateObserver.listHistory !== 'function') throw invalid();
    const page = this.stateObserver.listHistory(resolved.serverPath, { cursor, limit });
    return deepFreeze({
      instanceId,
      items: page.items.map(publicHistoryEntry),
      nextCursor: page.nextCursor
    });
  }

  async listRollbackOptions(instanceIdValue) {
    const instanceId = assertIdentifier(instanceIdValue);
    if (typeof this.planningAdapter.listRollbackOptions !== 'function') throw invalid();
    return publicView(await this.planningAdapter.listRollbackOptions({ instanceId }));
  }

  async verify(instanceIdValue) {
    return this.runAdmittedWork(() => this.#verify(instanceIdValue));
  }

  async #verify(instanceIdValue) {
    const instanceId = assertIdentifier(instanceIdValue);
    this.#assertVerificationDependencies();
    const queued = await this.operationStore.create({
      operationKind: 'verify',
      serverId: instanceId,
      planFingerprint: null
    });
    const controller = new AbortController();
    const active = createActiveOperation(controller, instanceId);
    this.activeOperations.set(queued.jobId, active);
    Promise.resolve().then(() => this.#executeVerification({
      jobId: queued.jobId,
      instanceId,
      signal: controller.signal,
      active
    })).catch(() => {}).finally(() => {
      if (this.activeOperations.get(queued.jobId) === active) this.activeOperations.delete(queued.jobId);
      active.settle();
    });
    return queued;
  }

  async startOperation(request) {
    return this.runAdmittedWork(() => this.#startOperation(request));
  }

  async #startOperation(request) {
    this.#assertMutationDependencies();
    const descriptors = strictObject(request, ['planId', 'planFingerprint', 'choices']);
    const planId = assertIdentifier(descriptors.planId.value);
    const planFingerprint = descriptors.planFingerprint.value;
    if (typeof planFingerprint !== 'string' || !SHA256.test(planFingerprint)) throw invalid();
    const choices = executionChoices(descriptors.choices.value);

    if (this.allowNewServerLaunchBindings && /^plan-launch-v1-/.test(planId)) {
      return this.#startNewServerLaunch({ planId, planFingerprint, choices });
    }

    let claimed = null;
    try {
      claimed = await this.planRegistry.claim({ planId, fingerprint: planFingerprint });
      if (!claimed || claimed.planId !== planId || claimed.fingerprint !== planFingerprint ||
          typeof claimed.jobId !== 'string' || !IDENTIFIER.test(claimed.jobId)) throw stale();
      const operationKind = mutationOperationKind(claimed.plan);
      if (EULA_REQUIRED_OPERATION_KINDS.has(operationKind) && choices.acceptEula !== true) {
        throw new ModpackError('INVALID_REQUEST', 'Minecraft EULA acceptance is required for this server operation');
      }
      if (operationKind === 'downgrade' &&
          claimed.plan.requirements?.downgradeWorldRiskAcknowledged !== true) throw stale();
      const selectedRestorePoint = operationKind === 'rollback-restore-point'
          ? selectedPinnedRestorePoint(claimed.plan, choices)
          : null;
      if (operationKind === 'rollback-restore-point' && !selectedRestorePoint) throw stale();
      if (choices.restorePointId !== null && operationKind !== 'rollback-restore-point') throw invalid();

      const queued = await this.operationStore.create({
        jobId: claimed.jobId,
        operationKind,
        serverId: claimed.plan.operation.instanceId,
        planFingerprint
      });
      const controller = new AbortController();
      const active = createActiveOperation(controller, claimed.plan.operation.instanceId);
      this.activeOperations.set(claimed.jobId, active);
      Promise.resolve().then(() => this.#executeOperation({
        claimed,
        choices,
        operationKind,
        selectedRestorePoint,
        signal: controller.signal,
        active
      })).catch(() => {}).finally(() => {
        if (this.activeOperations.get(claimed.jobId) === active) this.activeOperations.delete(claimed.jobId);
        active.settle();
      });
      return queued;
    } catch (error) {
      if (claimed) {
        try { await this.#releaseClaim(claimed.jobId); }
        catch (releaseError) { throw recoveryRequired(releaseError); }
      }
      throw error;
    }
  }

  async releaseServerDestination(instanceIdValue) {
    const instanceId = assertIdentifier(instanceIdValue);
    return this.runAdmittedWork(async () => {
      const reservations = this.destinationReservations;
      if (!reservations) throw invalid();
      const hold = [...reservations.jobHolds.values()].find(item => item.binding.instanceId === instanceId);
      if (hold && this.newServerLaunchIds.has(hold.jobId)) {
        // getJob waits for terminal settlement, which may need this same path
        // gate. Hydrate first, never while holding the destination gate.
        const job = await this.getJob(hold.jobId);
        const releasable = isUnstartedLaunchCancellation(job) || (job?.phase === 'failed' &&
          (job.outcome?.failureReason === 'destination-recovery' || isUnstartedLaunchFailure(job)));
        if (!releasable) return false;
        return Boolean(await this.settleJobDestination({ jobId: hold.jobId, disposition: 'released' }));
      }
      const record = reservations.peek(instanceId);
      if (!record || reservations.isDestinationHeld(instanceId)) return false;
      return reservations.withDestinationGate(record.targetPath, async () => {
        if (this.admissionClosing) return false;
        return reservations.releaseUnlaunched(instanceId, record);
      });
    });
  }

  async #startNewServerLaunch({ planId, planFingerprint, choices }) {
    if (this.pendingNewServerAdmissions.has(planId)) throw stale();
    if (this.pendingNewServerAdmissions.size >= 16) throw new ModpackError('OPERATION_IN_PROGRESS', 'Too many server launches are awaiting confirmation');
    const epoch = this.launchOwner.epoch;
    this.launchOwner.assertCurrent(epoch);
    const entry = { planId, planFingerprint, createdAt: this.launchClock(), jobId: null, instanceId: null };
    this.pendingNewServerAdmissions.set(planId, entry);
    this.localAdmissionGeneration++;
    let claimed = null;
    let retain = false;
    let heldAdmission = false;
    let reservationLapsed = false;
    const reservations = this.destinationReservations;
    // An expired unheld or missing reservation can never admit this one-use plan.
    const resolveReservation = instanceId => {
      let value;
      try { value = reservations.resolve(instanceId); }
      catch (error) {
        if (error?.code === 'PLAN_STALE') reservationLapsed = true;
        throw error;
      }
      if (!value) reservationLapsed = true;
      return value;
    };
    try {
      const reviewed = await this.planRegistry.get({ planId, fingerprint: planFingerprint });
      this.launchOwner.assertCurrent(epoch);
      const instanceId = reviewed.reservationInstanceId;
      if (!instanceId || reviewed.plan.operation?.instanceId !== instanceId) throw stale();
      entry.instanceId = instanceId;
      const reservation = resolveReservation(instanceId);
      if (!reservation) throw stale();
      return await reservations.withDestinationGate(reservation.targetPath, async () => {
        this.launchOwner.assertCurrent(epoch);
        const current = await this.planRegistry.get({ planId, fingerprint: planFingerprint });
        this.launchOwner.assertCurrent(epoch);
        if (current.plan !== reviewed.plan || current.reservationInstanceId !== instanceId ||
            resolveReservation(instanceId) !== reservation || reservations.isDestinationHeld(instanceId)) throw stale();
        const operationKind = mutationOperationKind(current.plan);
        if (!NEW_SERVER_OPERATION_KINDS.has(operationKind)) throw stale();
        if (EULA_REQUIRED_OPERATION_KINDS.has(operationKind) && choices.acceptEula !== true) {
          throw new ModpackError('INVALID_REQUEST', 'Minecraft EULA acceptance is required for this server operation');
        }
        if (choices.restorePointId !== null) throw invalid();
        reservations.holdAdmission(instanceId, planId);
        heldAdmission = true;
        claimed = await this.planRegistry.claim({ planId, fingerprint: planFingerprint });
        entry.jobId = claimed.jobId;
        this.launchOwner.assertCurrent(epoch);
        if (claimed.plan !== current.plan || claimed.reservationInstanceId !== instanceId) throw stale();
        const binding = deepFreeze({ planId, planFingerprint, instanceId,
          targetPath: normalizeRecoveryTargetPath(reservation.targetPath), capturedReservation: clone(reservation.reservation),
          displayName: reservation.displayName, destinationDisposition: 'held' });
        let witness = null;
        let queued;
        try {
          queued = await this.operationStore.create({ jobId: claimed.jobId, operationKind, serverId: instanceId,
            planFingerprint, launchBinding: binding }, epoch, { onPublicationAttempt: value => { witness = value; } });
        } catch (error) {
          // create's finally has completed: never wait on our own publication.
          let durable;
          try { durable = await this.operationStore.getNewServerLaunch(claimed.jobId, epoch); }
          catch (cause) { retain = true; throw recoveryRequired(cause); }
          if (!durable) {
            if (error?.code === 'TARGET_EXISTS') { retain = true; throw recoveryRequired(error); }
            throw error;
          }
          if (!witness || witness.expectedTargetSha256 !== null || !isDeepStrictEqual(durable.job, witness.job) ||
              !isDeepStrictEqual(durable.binding, witness.binding) || witness.job.sequence !== 0 ||
              witness.job.phase !== 'queued' || witness.binding.destinationDisposition !== 'held') {
            retain = true; throw recoveryRequired();
          }
          queued = durable.job;
        }
        // Once any durable job is known, a later handoff/owner error cannot run no-job cleanup.
        retain = true;
        this.rememberNewServerLaunch({ job: queued, binding });
        this.launchOwner.assertCurrent(epoch, { allowClosing: true });
        reservations.holdJobDestination({ jobId: claimed.jobId, binding });
        reservations.removeAdmissionHold(instanceId, planId);
        heldAdmission = false;
        await this.planRegistry.invalidateReservation(instanceId);
        this.launchOwner.assertCurrent(epoch, { allowClosing: true });
        if (this.activeOperations.has(claimed.jobId)) throw recoveryRequired();
        const controller = new AbortController();
        const active = createActiveOperation(controller, instanceId);
        this.activeOperations.set(claimed.jobId, active);
        Promise.resolve().then(() => this.#executeOperation({ claimed, choices, operationKind, selectedRestorePoint: null,
          signal: controller.signal, active })).catch(() => {}).finally(() => {
          if (this.activeOperations.get(claimed.jobId) === active) this.activeOperations.delete(claimed.jobId);
          active.settle();
        });
        this.pendingNewServerAdmissions.delete(planId);
        this.localAdmissionGeneration++;
        return queued;
      });
    } catch (error) {
      if (!retain) {
        try { if (claimed) await this.#releaseClaim(claimed.jobId); }
        catch (cause) { retain = true; throw recoveryRequired(cause); }
        if (!claimed && reservationLapsed) {
          // Never admitted and its reservation lapsed: fence the plan so exact reads
          // report not-started instead of a usable plan that later reads as pending
          // forever. The fence is synchronous; workspace cleanup must not delay this
          // reply, and a failed cleanup is retried when the registry is disposed.
          Promise.resolve(this.planRegistry.invalidate(planId)).catch(() => {});
        }
      }
      throw error;
    } finally {
      if (!retain) {
        if (heldAdmission) reservations.removeAdmissionHold(entry.instanceId, planId);
        this.pendingNewServerAdmissions.delete(planId);
        this.localAdmissionGeneration++;
      }
    }
  }

  #assertMutationDependencies() {
    if (!this.mutationCoordinator || typeof this.mutationCoordinator.runMutation !== 'function' ||
        !this.mutationRuntime || MUTATION_RUNTIME_METHODS.some(method => typeof this.mutationRuntime[method] !== 'function') ||
        typeof this.operationStore.create !== 'function' || typeof this.operationStore.transition !== 'function' ||
        typeof this.planRegistry.releaseClaim !== 'function') throw invalid();
  }

  #assertVerificationDependencies() {
    if (!this.instanceResolver || typeof this.instanceResolver.resolveInstance !== 'function' ||
        !this.stateRepository || typeof this.stateRepository.verifyManagedFiles !== 'function' ||
        typeof this.operationStore.create !== 'function' || typeof this.operationStore.transition !== 'function') throw invalid();
  }

  async #resolveStateInstance(instanceId) {
    if (!this.instanceResolver || typeof this.instanceResolver.resolveInstance !== 'function') throw invalid();
    const resolved = assertResolvedInstance(await this.instanceResolver.resolveInstance(instanceId), instanceId);
    return { instanceId, serverPath: resolved.serverPath, priorRunning: resolved.priorRunning };
  }

  async #emitStateChanged(instanceId) {
    if (this.stateEventSink === null) return;
    try {
      const state = await this.getState(instanceId);
      await this.stateEventSink(state);
    } catch {
      // Durable state is authoritative; event delivery must not invalidate a committed transaction.
    }
  }

  async #executeVerification({ jobId, instanceId, signal, active }) {
    try {
      await this.#transition(jobId, 'verifying', 10, 'Verifying managed files', signal);
      const resolved = assertResolvedInstance(await this.instanceResolver.resolveInstance(instanceId), instanceId);
      await this.#throwIfCancelled(jobId, signal);
      const result = await this.stateRepository.verifyManagedFiles(resolved.serverPath, { signal });
      await this.#throwIfCancelled(jobId, signal);
      active.beginSettlement();
      const outcome = await this.#withIssuedActions({
        status: 'completed',
        message: result.healthy ? 'All managed files match the installed manifest' : 'Managed file differences were found',
        operationKind: 'verify'
      }, {
        jobId,
        operationKind: 'verify',
        instanceId,
        phase: 'completed',
        status: 'completed',
        errorCode: null,
        plan: null,
        restorePointId: null,
        automaticRecovery: false
      });
      await this.#transition(jobId, 'completed', 100, 'Managed files verified', signal,
        publicVerificationOutcome(outcome, instanceId, result));
    } catch (error) {
      active.beginSettlement();
      await this.#finishVerificationFailure({ jobId, instanceId, error });
    }
  }

  async #finishVerificationFailure({ jobId, instanceId, error }) {
    for (let attempt = 0; attempt < 3; attempt += 1) {
      let current;
      try {
        current = await this.operationStore.get(jobId);
      } catch (readError) {
        if (attempt >= 2) throw readError;
        await this.yieldControl();
        continue;
      }
      if (!current) throw stale();
      if (TERMINAL_JOB_PHASES.has(current.phase)) return current;
      const wasCancelled = current.phase === 'cancelling' || error?.code === 'CANCELLED';
      if (wasCancelled && current.phase !== 'cancelling') {
        try { current = await this.operationStore.requestCancellation(jobId); }
        catch (cancellationError) {
          if (attempt < 2) {
            await this.yieldControl();
            continue;
          }
          throw cancellationError;
        }
      }
      const terminalPhase = wasCancelled ? 'cancelled' : 'failed';
      const errorCode = safeErrorCode(error);
      const filesystemFailure = wasCancelled ? null : filesystemFailureDiagnosticFromError(error);
      await this.#appendFailureEvent(jobId, error, null);
      const outcome = await this.#withIssuedActions({
        status: terminalPhase,
        message: wasCancelled ? 'Verification was cancelled' : 'Managed file verification failed',
        errorCode,
        ...(filesystemFailure === null ? {} : { failure: filesystemFailure })
      }, {
        jobId,
        operationKind: 'verify',
        instanceId,
        phase: terminalPhase,
        status: terminalPhase,
        errorCode,
        plan: null,
        restorePointId: null,
        automaticRecovery: false
      });
      try {
        return await this.operationStore.transition(jobId, {
          expectedPhase: current.phase,
          nextPhase: terminalPhase,
          patch: { outcome }
        });
      } catch (transitionError) {
        const latest = await this.operationStore.get(jobId).catch(() => null);
        if (latest && TERMINAL_JOB_PHASES.has(latest.phase)) return latest;
        if (attempt >= 2) throw transitionError;
        await this.yieldControl();
      }
    }
    throw recoveryRequired();
  }

  async #releaseClaim(jobId) {
    if (this.releasedClaims.has(jobId)) return true;
    if (await this.planRegistry.releaseClaim(jobId) !== true) throw recoveryRequired();
    this.releasedClaims.add(jobId);
    await this.yieldControl();
    return true;
  }

  async #executeOperation(context) {
    const { claimed, choices, operationKind, signal, active } = context;
    let resolved = null;
    let restartToken = null;
    let deferredTerminal = null;
    let callbackFailure = null;
    const state = {
      candidateBuilt: false,
      commitStarted: false,
      committedHealthy: false,
      recoveryRecordPrepared: false,
      restorePoint: null,
      restorePointAttempted: false,
      revalidateStarted: false,
      failureStep: null
    };
    try {
      await this.#throwIfCancelled(claimed.jobId, signal);
      resolved = assertResolvedInstance(await this.mutationRuntime.resolveInstance({
        jobId: claimed.jobId,
        plan: claimed.plan,
        choices,
        signal
      }), claimed.plan.operation.instanceId);
      await this.#transition(claimed.jobId, 'preflight', 5, 'Revalidating the reviewed plan', signal);
      const selector = { instanceId: resolved.instanceId, serverPath: resolved.serverPath };
      state.failureStep = 'acquire-mutation';
      const completedOutcome = await this.mutationCoordinator.runMutation(selector, {
        operation: operationKind,
        operationId: claimed.jobId,
        // A reserved new-server target has no live content revision until the
        // publication transaction succeeds. Its reservation, transaction
        // journal, and candidate identities are the authoritative guards.
        // Requiring a live lifecycle revision here can overwrite the real
        // pre-publication failure with PLAN_STALE after candidate I/O dirties
        // the lease, even though no canonical server exists yet.
        revisionMode: claimed.plan.operation.serverKind === 'new' ? 'none' : 'lifecycle',
        signal,
        quiesce: async quiesceContext => {
          state.failureStep = 'suspend-auto-restart';
          restartToken = await this.mutationRuntime.suspendAutoRestart({
            ...quiesceContext,
            jobId: claimed.jobId,
            plan: claimed.plan,
            resolved
          });
          state.failureStep = 'quiesce';
          await this.mutationRuntime.quiesce({
            ...quiesceContext,
            jobId: claimed.jobId,
            plan: claimed.plan,
            resolved,
            restartToken
          });
        }
      }, async lease => {
        try {
          state.failureStep = 'revalidate-plan';
          return await this.#executeUnderLease({ ...context, lease, resolved, restartToken, state });
        } catch (error) {
          active.beginSettlement();
          callbackFailure = error;
          deferredTerminal = await this.#handleFailure(
            { ...context, lease, resolved, restartToken, state, error },
            { deferTerminal: true }
          );
          throw error;
        }
      });
      await this.#transition(claimed.jobId, 'completed', 100, 'Modpack operation completed', null, completedOutcome);
    } catch (error) {
      if (deferredTerminal?.kind === TERMINAL_RESOLUTION_KIND) {
        const settlementContext = { ...context, state, resolved, restartToken };
        if (error !== callbackFailure) {
          await this.#publishRecoveryRequiredAfterRelease(settlementContext, error);
          return;
        }
        await this.#publishDeferredTerminal(deferredTerminal, settlementContext, error);
        return;
      }
      const job = await this.operationStore.get(claimed.jobId).catch(() => null);
      if (job && (TERMINAL_JOB_PHASES.has(job.phase) || job.phase === 'cleanup-pending')) return;
      // From this point cancellation must wait for the already-selected
      // failure outcome. This also covers resolve/quiesce/coordinator errors
      // that happen before the mutation callback gets a lease.
      active.beginSettlement();
      const settlementContext = { ...context, state, resolved, restartToken };
      try {
        const resolution = await this.#handleFailure(
          { ...settlementContext, lease: null, error },
          { deferTerminal: true }
        );
        if (resolution?.kind === TERMINAL_RESOLUTION_KIND) {
          await this.#publishDeferredTerminal(resolution, settlementContext, error);
        }
      } catch (settlementError) {
        await this.#publishRecoveryRequiredAfterRelease(settlementContext, settlementError);
      }
    }
  }

  async #tryPublishTerminal(resolution) {
    if (!resolution || resolution.kind !== TERMINAL_RESOLUTION_KIND) throw invalid();
    const closure = this.#unrecordedLaunchClosures.get(resolution.jobId);
    if (closure && ['failed', 'cancelled'].includes(resolution.request.nextPhase)) {
      // Settlement owns the single complete-reproof retry. Do not multiply it
      // with the generic terminal publisher's retry loop or accept phase alone.
      try {
        const settled = await this.settleJobDestination({ jobId: resolution.jobId,
          disposition: 'released', terminalUpdate: resolution.request });
        if (!settled) throw recoveryRequired();
        return { job: settled.job, error: null };
      } catch (error) {
        if (!closure.preLease) return { job: null, error };
        // A pre-lease closure only adds the release. When it cannot be proven
        // again, publish the ordinary held terminal, never recovery-required.
        if (this.#unrecordedLaunchClosures.get(resolution.jobId) === closure) {
          this.#unrecordedLaunchClosures.delete(resolution.jobId);
        }
      }
    }
    let lastError = null;
    let latest = null;
    for (let attempt = 0; attempt < 2; attempt += 1) {
      try { latest = await this.operationStore.get(resolution.jobId); }
      catch (error) {
        lastError = error;
        if (attempt === 0) await this.yieldControl();
        continue;
      }
      if (!latest) throw stale();
      if (TERMINAL_JOB_PHASES.has(latest.phase)) return { job: latest, error: null };
      if (latest.phase !== resolution.request.expectedPhase) {
        return { job: null, error: lastError || stale() };
      }
      try {
        const job = await this.operationStore.transition(resolution.jobId, resolution.request);
        return { job, error: null };
      } catch (error) {
        lastError = error;
        if (attempt === 0) await this.yieldControl();
      }
    }
    try {
      latest = await this.operationStore.get(resolution.jobId);
      if (latest && TERMINAL_JOB_PHASES.has(latest.phase)) return { job: latest, error: null };
    } catch (error) {
      lastError ||= error;
    }
    return { job: null, error: lastError || recoveryRequired() };
  }

  async #publishDeferredTerminal(resolution, context, primaryError) {
    await this.#appendFailureEvent(resolution.jobId, primaryError, context.state);
    const published = await this.#tryPublishTerminal(resolution);
    if (published.job) return published.job;
    return this.#publishRecoveryRequiredAfterRelease(context, published.error || primaryError);
  }

  async #publishRecoveryRequiredAfterRelease(context, error) {
    const { claimed, operationKind, selectedRestorePoint, state } = context;
    await this.#appendFailureEvent(claimed.jobId, error, state);
    const job = await this.operationStore.get(claimed.jobId);
    if (!job) throw stale();
    if (TERMINAL_JOB_PHASES.has(job.phase)) return job;
    const errorCode = safeErrorCode(error);
    const outcome = await this.#withIssuedActions({
      status: 'recovery-required',
      message: 'The server needs recovery before it can be used',
      errorCode,
      automatic: false
    }, {
      jobId: claimed.jobId,
      operationKind,
      instanceId: claimed.plan.operation.instanceId,
      phase: 'recovery-required',
      status: 'recovery-required',
      errorCode,
      plan: claimed.plan,
      restorePointId: state.restorePoint?.id || selectedRestorePoint?.id || null,
      automaticRecovery: false
    });
    const resolution = terminalResolution(claimed.jobId, {
      expectedPhase: job.phase,
      nextPhase: 'recovery-required',
      patch: { outcome }
    });
    const published = await this.#tryPublishTerminal(resolution);
    if (published.job) return published.job;
    throw recoveryRequired(published.error || error);
  }

  async #executeUnderLease(context) {
    const { claimed, choices, operationKind, selectedRestorePoint, signal, lease, resolved, restartToken, state } = context;
    await this.#throwIfCancelled(claimed.jobId, signal);
    // From here the runtime may create recovery evidence or touch the target.
    state.revalidateStarted = true;
    await this.mutationRuntime.revalidate({
      jobId: claimed.jobId,
      plan: claimed.plan,
      choices,
      selectedRestorePoint,
      resolved,
      lease,
      signal
    });
    // Successful production revalidation has already created the operation's
    // durable recovery record and retained runtime context. Mark that boundary
    // before consulting the independently persisted job cancellation state or
    // advancing its phase so either failure path performs idempotent recovery.
    state.recoveryRecordPrepared = true;
    state.failureStep = null;
    await this.#throwIfCancelled(claimed.jobId, signal);

    const existing = !['install-new', 'import-files-only-new'].includes(operationKind);
    const requiresRuntimeValidation = operationKind !== 'import-files-only-new' &&
      !(operationKind === 'uninstall-managed' && claimed.plan.ownership.confirmation.possibleNonRunnable);
    const requiresCommitFinalizationWithoutHealth = operationKind === 'import-files-only-new' ||
      (operationKind === 'uninstall-managed' && claimed.plan.ownership.confirmation.possibleNonRunnable);
    const shouldRun = requiresRuntimeValidation && (resolved.priorRunning || choices.startAfterInstall);
    // Existing servers retain the pre-swap candidate boot. New managed servers
    // are validated exactly once from their final canonical path so path-
    // sensitive server packs behave the same whether they remain running or not.
    const requiresCandidateValidation = requiresRuntimeValidation && existing;
    let restorePoint = selectedRestorePoint;
    if (existing) {
      await this.#transition(claimed.jobId, 'snapshotting', 15, 'Creating a verified restore point', signal);
      const snapshotProgress = createRestorePointCreationProgressQueue(
        progress => this.#updateSnapshotProgress(claimed.jobId, progress, signal), this.snapshotProgressClock
      );
      // A production attempt may durably create or advance its recovery record
      // before createRestorePoint returns (including immediately before it
      // reports cancellation). From this boundary onward, pre-commit failure
      // must ask the runtime to reconcile that record even without a returned
      // restore-point reference; an absent record is handled idempotently.
      state.restorePointAttempted = true;
      try {
        restorePoint = await this.mutationRuntime.createRestorePoint({
          jobId: claimed.jobId,
          plan: claimed.plan,
          choices,
          selectedRestorePoint,
          resolved,
          lease,
          signal,
          onProgress: value => snapshotProgress.push(value)
        });
        // The production runtime has already durably published both the
        // restore point and its recovery-registry reference before returning.
        // Record that fact before draining best-effort UI progress so a store
        // failure or cancellation at this boundary still reconciles the
        // pre-candidate recovery record.
        state.restorePoint = restorePoint;
        await snapshotProgress.drain();
        snapshotProgress.push({ phase: 'complete' });
        await snapshotProgress.drain();
      } catch (error) {
        try { await snapshotProgress.drain(); } catch { /* preserve the restore-point failure */ }
        throw error;
      }
      await this.#throwIfCancelled(claimed.jobId, signal);
    }

    await this.#transition(claimed.jobId, 'staging', 35, 'Building the server candidate', signal);
    state.candidateBuilt = true;
    const candidate = await this.mutationRuntime.buildCandidate({
      jobId: claimed.jobId,
      operationKind,
      plan: claimed.plan,
      choices,
      restorePoint,
      resolved,
      lease,
      signal,
      onProgress: progress => this.#updateCandidateProgress(claimed.jobId, progress, signal)
    });
    await this.#throwIfCancelled(claimed.jobId, signal);
    if (requiresCandidateValidation) {
      const current = await this.operationStore.get(claimed.jobId);
      if (!current) throw stale();
      if (current.phase === 'staging') {
        await this.#transition(claimed.jobId, 'validating-candidate', 50, 'Validating the server candidate', signal);
      } else if (current.phase !== 'validating-candidate') {
        throw stale();
      }
      await this.mutationRuntime.validateCandidate({
        jobId: claimed.jobId,
        operationKind,
        plan: claimed.plan,
        choices,
        candidate,
        resolved,
        lease,
        signal
      });
      await this.#throwIfCancelled(claimed.jobId, signal);
    }

    await this.#transition(claimed.jobId, 'committing', 65, 'Committing the reviewed changes', signal);
    state.commitStarted = true;
    lease.markDirty();
    let committed;
    if (!existing) {
      await this.#transition(claimed.jobId, 'publishing', 70, 'Publishing the new server', null);
      committed = await this.mutationRuntime.publishCandidate({
        jobId: claimed.jobId, plan: claimed.plan, choices, candidate, resolved, lease
      });
      await this.#transition(claimed.jobId, 'published', 75, 'New server published', null);
      await this.#transition(claimed.jobId, 'registering', 80, 'Registering the new server', null);
      await this.mutationRuntime.registerPublishedInstance({
        jobId: claimed.jobId, plan: claimed.plan, choices, committed, resolved, lease
      });
    } else {
      committed = await this.mutationRuntime.commitCandidate({
        jobId: claimed.jobId,
        operationKind,
        plan: claimed.plan,
        choices,
        candidate,
        restorePoint,
        resolved,
        lease
      });
    }

    if (shouldRun) {
      await this.#transition(claimed.jobId, 'starting', 85, 'Starting the committed server', null);
      await this.mutationRuntime.startFinal({
        jobId: claimed.jobId, plan: claimed.plan, choices, committed, resolved, lease
      });
    }
    let validation = {
      skipped: true,
      reason: operationKind === 'uninstall-managed' ? 'unmanaged-files-only' : 'files-only'
    };
    if (requiresRuntimeValidation || requiresCommitFinalizationWithoutHealth) {
      await this.#transition(
        claimed.jobId,
        'validating-live',
        90,
        requiresRuntimeValidation ? 'Validating the committed server' : 'Finalizing the files-only server state',
        null
      );
      validation = await this.mutationRuntime.validateLive({
        jobId: claimed.jobId,
        operationKind,
        plan: claimed.plan,
        choices,
        committed,
        resolved,
        running: shouldRun,
        lease
      });
      // validateLive is the durable commit boundary: production runtimes have
      // already marked recovery committed-healthy and published the revision.
      // From this point onward, side-effect failures must be reconciled as
      // cleanup-pending and must never roll the canonical server back.
      state.committedHealthy = true;
      await this.#transition(claimed.jobId, 'committed-healthy', 95, 'Committed server is healthy', null);
    } else if (existing) {
      await this.#transition(claimed.jobId, 'validating-live', 90, 'Recording the unmanaged files-only outcome', null);
    }
    await this.mutationRuntime.persistOutcome({
      jobId: claimed.jobId,
      operationKind,
      plan: claimed.plan,
      choices,
      committed,
      restorePoint,
      validation,
      resolved,
      running: shouldRun,
      lease
    });
    await this.#emitStateChanged(resolved.instanceId);
    if (!state.committedHealthy) {
      await this.#transition(claimed.jobId, 'committed-healthy', 95, 'Committed server is healthy', null);
      state.committedHealthy = true;
    }
    await this.mutationRuntime.restorePriorState({
      jobId: claimed.jobId,
      plan: claimed.plan,
      resolved,
      restartToken,
      running: shouldRun,
      lease
    });
    await this.#transition(claimed.jobId, 'cleanup', 98, 'Cleaning temporary files', null);
    await this.mutationRuntime.cleanup({
      jobId: claimed.jobId, operationKind, plan: claimed.plan, committed, resolved, lease
    });
    await this.#releaseClaim(claimed.jobId);
    const completedOutcome = await this.#withIssuedActions({
      status: 'completed',
      message: 'The modpack operation completed successfully',
      operationKind
    }, {
      jobId: claimed.jobId,
      operationKind,
      instanceId: resolved.instanceId,
      phase: 'completed',
      status: 'completed',
      errorCode: null,
      plan: claimed.plan,
      restorePointId: restorePoint?.id || null,
      automaticRecovery: false
    });
    return completedOutcome;
  }

  async #appendFailureEvent(jobId, error, state, swapFallback = false) {
    if (typeof this.operationStore.appendEvent !== 'function') return null;
    try {
      const current = await this.operationStore.get(jobId);
      if (!current || TERMINAL_JOB_PHASES.has(current.phase)) return current;
      const swapCallsite = swapFallback ? 'rollback-settlement' : existingSwapCallsiteFromError(error);
      if (swapCallsite) {
        const failureRole = swapFallback ? 'fallback' : 'primary';
        const code = error && Object.getOwnPropertyDescriptor(error, 'code')?.value;
        const errorCode = FAILURE_CODES.includes(code) ? code : 'COMMIT_FAILED';
        const failure = normalizeFailureDiagnostic(swapCallsite === 'candidate-promotion'
          ? publicationFailureDiagnosticFromError(error) : filesystemFailureDiagnosticFromError(error));
        const duplicate = Array.isArray(current.events) && current.events.some(event => {
          const details = event?.details;
          const priorFailure = normalizeFailureDiagnostic(details?.failure);
          return event?.channel === 'log' && details?.failureRole === failureRole &&
            details?.swapCallsite === swapCallsite && details?.errorCode === errorCode &&
            priorFailure?.stage === failure?.stage && priorFailure?.category === failure?.category &&
            priorFailure?.boundary === failure?.boundary;
        });
        if (duplicate) return current;
        const evidence = failure
          ? `${failure.stage}; ${failure.category}${failure.boundary ? `; ${failure.boundary}` : ''}`
          : 'native diagnostic unavailable';
        return await this.operationStore.appendEvent(jobId, {
          channel: 'log',
          message: `Existing swap ${failureRole} failure (${swapCallsite}; ${evidence}).`,
          details: { errorCode, failureRole, swapCallsite, ...(failure ? { failure } : {}) }
        });
      }
      const errorCode = error?.runtimeWritersUnproven === true && typeof error?.runtimeFailureCode === 'string'
        ? safeErrorCode({ code: error.runtimeFailureCode }) : safeErrorCode(error);
      const runtimeDiagnostic = runtimeDiagnosticFromError(error);
      const step = SAFE_FAILURE_STEPS.has(state?.failureStep) ? state.failureStep : null;
      const field = safeFailureField(error);
      const duplicate = Array.isArray(current.events) && current.events.some(event =>
        event?.channel === 'log' && event?.details?.errorCode === errorCode &&
        !event?.details?.failureRole && !event?.details?.swapCallsite &&
        (step === null || event?.details?.step === step) &&
        (field === null || event?.details?.field === field)
      );
      if (duplicate) return current;
      return await this.operationStore.appendEvent(jobId, {
        channel: 'log',
        message: runtimeDiagnostic
          ? `${errorCode}: Runtime preparation stopped (${runtimeDiagnostic.stage}; ${runtimeDiagnostic.reason}${runtimeDiagnostic.osCode ? `; ${runtimeDiagnostic.osCode}` : ''}${runtimeDiagnostic.changedIdentityFields ? `; changed identity fields ${runtimeDiagnostic.changedIdentityFields}` : ''})`
          : safeFailureLogMessage(error),
        details: {
          errorCode,
          ...(runtimeDiagnostic ? { runtimeDiagnostic } : {}),
          ...(step === null ? {} : { step }),
          ...(field === null ? {} : { field })
        }
      });
    } catch {
      // Diagnostic publication is best-effort. The terminal outcome remains authoritative.
      return null;
    }
  }

  async #handleFailure(context, { deferTerminal = false } = {}) {
    const { claimed, operationKind, plan, choices, selectedRestorePoint, lease, resolved, restartToken, state, error } = {
      plan: context.claimed.plan,
      ...context
    };
    let job = await this.operationStore.get(claimed.jobId);
    if (!job || TERMINAL_JOB_PHASES.has(job.phase) || job.phase === 'cleanup-pending') return;

    if (!state.committedHealthy && state.commitStarted && resolved &&
        typeof this.mutationRuntime.isDurablyCommitted === 'function') {
      try {
        state.committedHealthy = await this.mutationRuntime.isDurablyCommitted({
          jobId: claimed.jobId,
          plan,
          resolved
        }) === true;
      } catch {
        // The normal rollback path remains authoritative unless a durable
        // committed recovery record can be positively identified.
      }
    }

    if (state.committedHealthy || ['committed-healthy', 'cleanup'].includes(job.phase)) {
      // Settlement runs under the original mutation authority. Production must
      // hand unresolved healthy-source cleanup to the coordinator before that
      // lease is released; authenticated archive completion makes later policy
      // or claim errors ancillary. Never invent authority in after-release retry.
      if (lease && typeof this.mutationRuntime.quarantinePendingCleanup === 'function') {
        await this.mutationRuntime.quarantinePendingCleanup({
          jobId: claimed.jobId, operationKind, plan, resolved, lease, error
        });
      }
      if (state.committedHealthy && job.phase === 'registering') {
        job = await this.operationStore.transition(claimed.jobId, {
          expectedPhase: 'registering', nextPhase: 'committed-healthy', patch: {}
        });
      } else if (state.committedHealthy && job.phase === 'starting') {
        job = await this.operationStore.transition(claimed.jobId, {
          expectedPhase: 'starting', nextPhase: 'validating-live', patch: {}
        });
      }
      if (state.committedHealthy && job.phase === 'validating-live') {
        job = await this.operationStore.transition(claimed.jobId, {
          expectedPhase: 'validating-live', nextPhase: 'committed-healthy', patch: {}
        });
      }
      if (job.phase === 'committed-healthy') {
        job = await this.operationStore.transition(claimed.jobId, {
          expectedPhase: 'committed-healthy', nextPhase: 'cleanup-pending', patch: {}
        });
      } else if (job.phase === 'cleanup') {
        job = await this.operationStore.transition(claimed.jobId, {
          expectedPhase: 'cleanup', nextPhase: 'cleanup-pending', patch: {}
        });
      }
      return deferTerminal ? null : job;
    }

    if (!state.commitStarted) {
      // Presentation only: cancellation and optional publication failures must
      // never bypass precommit settlement under the original mutation lease.
      try {
        const current = await this.operationStore.get(claimed.jobId);
        if (current && !TERMINAL_JOB_PHASES.has(current.phase) && current.phase !== 'cleanup-pending' &&
            typeof this.operationStore.updateProgress === 'function') {
          await this.operationStore.updateProgress(claimed.jobId, {
            expectedPhase: current.phase,
            progress: {
              percent: current.progress?.percent ?? 0,
              message: current.phase === 'cancelling' || current.cancellationRequested || error?.code === 'CANCELLED'
                ? 'Cancelling; verifying safe cleanup of the candidate.'
                : 'The attempt failed; verifying safe cleanup of the candidate.',
              currentItem: null
            }
          });
        }
      } catch { /* optional progress must not replace the original failure or cleanup */ }
      let cleanupError = null;
      let abandonmentSucceeded = false;
      let policySucceeded = false;
      if ((state.recoveryRecordPrepared || state.candidateBuilt || state.restorePointAttempted ||
           state.restorePoint !== null) && resolved) {
        if (error?.preserveWorkspace === true && typeof this.operationStore.appendEvent === 'function') {
          try {
            await this.operationStore.appendEvent(claimed.jobId, {
              channel: 'log',
              message: 'Waiting for runtime workers to stop before safely cleaning the candidate',
              details: { step: 'wait-runtime-workers' }
            });
          } catch { /* progress reporting must not bypass the shutdown barrier */ }
        }
        try {
          const abandoned = await this.mutationRuntime.abandonCandidate({
            jobId: claimed.jobId, operationKind, plan, choices, resolved, lease, error
          });
          abandonmentSucceeded = abandoned?.resolved === true && abandoned.action === 'pre-swap-restored';
        } catch (candidateError) {
          cleanupError = candidateError;
        }
      }
      const runtimeUnproven = error?.runtimeWritersUnproven === true || cleanupError?.runtimeWritersUnproven === true;
      if (runtimeUnproven) this.mutationCoordinator.quarantineMutation(lease);
      if (!runtimeUnproven && restartToken !== null && resolved) {
        try {
          const policy = await this.mutationRuntime.restorePriorState({
            jobId: claimed.jobId, plan, resolved, restartToken, running: resolved.priorRunning, lease
          });
          policySucceeded = policy?.restored === true;
        } catch (policyError) {
          cleanupError ||= policyError;
        }
      }
      if (!runtimeUnproven && cleanupError === null && abandonmentSucceeded && policySucceeded &&
          typeof this.mutationRuntime.retireFailedRestorePoint === 'function') {
        try { await this.mutationRuntime.retireFailedRestorePoint({ jobId: claimed.jobId, plan, resolved, lease }); }
        catch (retirementError) {
          // Ordinary backup retention is separate from source cleanup and never
          // changes the failed/cancelled outcome or admission of a safe Repair.
          if (retirementError?.runtimeWritersUnproven === true) {
            this.mutationCoordinator.quarantineMutation(lease);
            throw retirementError;
          }
        }
      }
      if (!runtimeUnproven) {
        try { await this.#releaseClaim(claimed.jobId); }
        catch (releaseError) { cleanupError ||= releaseError; }
      }
      job = await this.operationStore.get(claimed.jobId);
      const wasCancelled = job.phase === 'cancelling' || error?.code === 'CANCELLED';
      if (wasCancelled && job.phase !== 'cancelling') {
        job = await this.operationStore.requestCancellation(claimed.jobId);
      }
      const terminalPhase = runtimeUnproven ? 'recovery-required' : wasCancelled ? 'cancelled' : 'failed';
      if (deferTerminal && terminalPhase !== 'recovery-required') {
        await this.#recordPreLeaseLaunchClosure({ claimed, operationKind, state, error, cleanupError });
      }
      const errorCode = runtimeUnproven && typeof error?.runtimeFailureCode === 'string'
        ? safeErrorCode({ code: error.runtimeFailureCode }) : safeErrorCode(error);
      const failureDiagnostic = wasCancelled ? null : failureDiagnosticFromError(error);
      const runtimeDiagnostic = runtimeDiagnosticFromError(error);
      const failureReason = wasCancelled ? null : destinationRecoveryFailureReason(error, {
        operationKind,
        failureStep: state.failureStep
      });
      const outcome = await this.#withIssuedActions({
        status: terminalPhase,
        message: runtimeUnproven
          ? 'Runtime shutdown could not be confirmed. Candidate files are retained and this server is blocked pending recovery.'
          : wasCancelled ? 'The operation was cancelled before the server changed' : 'The operation failed before the server changed',
        errorCode,
        cleanupPending: runtimeUnproven || cleanupError !== null,
        ...(cleanupError === null ? {} : { cleanupErrorCode: safeErrorCode(cleanupError) }),
        ...(failureReason === null ? {} : { failureReason }),
        ...(failureDiagnostic === null ? {} : { failure: failureDiagnostic }),
        ...(runtimeDiagnostic ? { runtimeDiagnostic } : {}),
        ...(hasVerifiedRetainedArtifact(plan) ? { retainedDownload: true } : {})
      }, {
        jobId: claimed.jobId,
        operationKind,
        instanceId: claimed.plan.operation.instanceId,
        phase: terminalPhase,
        status: terminalPhase,
        errorCode,
        plan,
        restorePointId: state.restorePoint?.id || selectedRestorePoint?.id || null,
        automaticRecovery: false
      });
      const request = {
        expectedPhase: job.phase,
        nextPhase: terminalPhase,
        patch: {
          outcome,
          ...(runtimeUnproven ? { progress: {
            percent: job.progress?.percent ?? 0,
            message: 'Runtime shutdown is unproven; files are retained for recovery',
            currentItem: null
          } } : {})
        }
      };
      return deferTerminal
        ? terminalResolution(claimed.jobId, request)
        : this.operationStore.transition(claimed.jobId, request);
    }

    const failedPhase = job.phase;
    const existingSwapFailed = plan.operation.serverKind === 'existing' &&
      existingSwapCallsiteFromError(error) !== null;
    if (existingSwapFailed) await this.#appendFailureEvent(claimed.jobId, error, state);
    try {
      if (job.phase !== 'rolling-back') {
        job = await this.operationStore.transition(claimed.jobId, {
          expectedPhase: job.phase,
          nextPhase: 'rolling-back',
          patch: {}
        });
      }
      const rollbackResult = await this.mutationRuntime.rollback({
        jobId: claimed.jobId,
        operationKind,
        plan,
        choices,
        selectedRestorePoint,
        resolved,
        restartToken,
        lease,
        error
      });
      if (restartToken !== null && resolved) {
        await this.mutationRuntime.restorePriorState({
          jobId: claimed.jobId, plan, resolved, restartToken, running: resolved.priorRunning, lease
        });
      }
      await this.#releaseClaim(claimed.jobId);
      const errorCode = safeErrorCode(error);
      const newServerFailed = plan.operation.serverKind === 'new';
      const newServerFailure = newServerFailed
        ? normalizeFailureDiagnostic(rollbackResult?.failure) ||
          (rollbackResult?.action === 'pre-publication-cleanup'
            ? publicationFailureDiagnosticFromError(error)
            : failureDiagnosticFromError(error))
        : null;
      const terminalPhase = newServerFailed ? 'failed' : 'rolled-back';
      const terminalMessage = newServerFailed
        ? rollbackResult?.action === 'pre-publication-cleanup'
          ? 'The new server was not published'
          : 'The failed new server was quarantined safely'
        : 'The original server was restored after the operation failed';
      const outcome = await this.#withIssuedActions({
        status: terminalPhase,
        message: terminalMessage,
        errorCode,
        ...(newServerFailure ? { failure: newServerFailure } : {})
      }, {
        jobId: claimed.jobId,
        operationKind,
        instanceId: claimed.plan.operation.instanceId,
        phase: terminalPhase,
        status: terminalPhase,
        errorCode,
        plan,
        restorePointId: state.restorePoint?.id || selectedRestorePoint?.id || null,
        automaticRecovery: false
      });
      const request = {
        expectedPhase: 'rolling-back',
        nextPhase: terminalPhase,
        patch: {
          outcome
        }
      };
      return deferTerminal
        ? terminalResolution(claimed.jobId, request)
        : this.operationStore.transition(claimed.jobId, request);
    } catch (rollbackError) {
      if (existingSwapFailed) await this.#appendFailureEvent(claimed.jobId, rollbackError, state, true);
      const latest = await this.operationStore.get(claimed.jobId);
      if (!latest || TERMINAL_JOB_PHASES.has(latest.phase)) return latest;
      const phase = latest.phase === 'rolling-back' ? latest.phase : job.phase;
      const errorCode = safeErrorCode(rollbackError);
      const publicationFailure = plan.operation.serverKind === 'new' && failedPhase === 'publishing'
        ? publicationFailureDiagnosticFromError(error)
        : null;
      const outcome = await this.#withIssuedActions({
        status: 'recovery-required',
        message: 'The server needs recovery before it can be used',
        errorCode,
        automatic: false,
        ...(publicationFailure ? { failure: publicationFailure } : {})
      }, {
        jobId: claimed.jobId,
        operationKind,
        instanceId: claimed.plan.operation.instanceId,
        phase: 'recovery-required',
        status: 'recovery-required',
        errorCode,
        plan,
        restorePointId: state.restorePoint?.id || selectedRestorePoint?.id || null,
        automaticRecovery: false
      });
      const request = {
        expectedPhase: phase,
        nextPhase: 'recovery-required',
        patch: {
          outcome
        }
      };
      return deferTerminal
        ? terminalResolution(claimed.jobId, request)
        : this.operationStore.transition(claimed.jobId, request);
    }
  }

  async #throwIfCancelled(jobId, signal) {
    if (signal?.aborted) throw cancelled();
    const job = await this.operationStore.get(jobId);
    if (!job || job.phase === 'cancelling' || job.cancellationRequested) throw cancelled();
  }

  async #updateCandidateProgress(jobId, value, signal) {
    const progress = candidateProgress(value);
    await this.#throwIfCancelled(jobId, signal);
    const current = await this.operationStore.get(jobId);
    if (!current) throw stale();
    if (current.phase === 'cancelling' || current.cancellationRequested) throw cancelled();
    if (current.progress !== null && progress.percent < current.progress.percent) throw stale();
    if (current.phase === progress.phase) {
      if (typeof this.operationStore.updateProgress !== 'function') return current;
      return this.operationStore.updateProgress(jobId, {
        expectedPhase: current.phase,
        progress: { percent: progress.percent, message: progress.message, currentItem: null }
      });
    }
    if (current.phase === 'staging' && progress.phase === 'validating-candidate') {
      return this.#transition(jobId, 'validating-candidate', progress.percent, progress.message, signal);
    }
    throw stale();
  }

  async #updateSnapshotProgress(jobId, admitProgress, signal) {
    await this.#throwIfCancelled(jobId, signal);
    const current = await this.operationStore.get(jobId);
    if (!current) throw stale();
    if (current.phase === 'cancelling' || current.cancellationRequested) throw cancelled();
    if (current.phase !== 'snapshotting') throw stale();
    if (typeof this.operationStore.updateProgress !== 'function') return current;
    const progress = admitProgress();
    if (progress === null) return current;
    if (progress?.phase !== 'snapshotting' || !Number.isSafeInteger(progress.percent) ||
        progress.percent < 16 || progress.percent > 34 || typeof progress.message !== 'string' ||
        progress.message.length < 1 || progress.message.length > 512 || progress.currentItem !== null) throw invalid();
    if (current.progress !== null && progress.percent < current.progress.percent) throw stale();
    return this.operationStore.updateProgress(jobId, {
      expectedPhase: 'snapshotting',
      progress: { percent: progress.percent, message: progress.message, currentItem: null }
    });
  }

  async #withIssuedActions(outcome, context) {
    if (this.outcomeActionIssuer === null) return outcome;
    try {
      const actions = normalizeIssuedActions(await this.outcomeActionIssuer.issue(deepFreeze({ ...context })));
      return { ...outcome, actions };
    } catch {
      return { ...outcome, actions: [], actionIssuanceFailed: true };
    }
  }

  async #transition(jobId, nextPhase, percent, message, signal, outcome = null) {
    if (signal) await this.#throwIfCancelled(jobId, signal);
    const current = await this.operationStore.get(jobId);
    if (!current) throw stale();
    if (current.phase === 'cancelling') throw cancelled();
    const patch = outcome === null
      ? { progress: { percent, message, currentItem: null } }
      : { progress: { percent, message, currentItem: null }, outcome };
    const transitioned = await this.operationStore.transition(jobId, {
      expectedPhase: current.phase,
      nextPhase,
      patch
    });
    await this.yieldControl();
    return transitioned;
  }
}

module.exports = { ModpackLifecycleService };
