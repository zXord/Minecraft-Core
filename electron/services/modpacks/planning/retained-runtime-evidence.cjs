const { normalizeRuntimeTuple } = require('../contracts.cjs');

// Detach retains its runtime directly. Uninstall retains it only in history;
// its inactive provenance distinguishes that case from a plain files-only import.
function retainedRuntimeEvidence(currentState, stateRepository, serverPath) {
  const state = currentState?.state;
  if (!state || state.modpackManaged === true) return null;
  if (state.runtime) return { sourceRuntime: normalizeRuntimeTuple(state.runtime), history: null };
  const uninstalled = state.provenance?.classification === 'uninstalled' || state.lifecycleMode === 'uninstalled';
  if (!uninstalled) return null;
  const items = typeof stateRepository.listHistory === 'function'
    ? stateRepository.listHistory(serverPath, { cursor: null, limit: 200 }).items
    : [];
  const previous = items.find(item => item.kind === 'uninstall' && item.outcome === 'completed' &&
    item.targetRevision === state.contentRevision);
  return {
    sourceRuntime: previous?.sourceRuntime ? normalizeRuntimeTuple(previous.sourceRuntime) : null,
    history: previous ? {
      operationId: previous.operationId, sequence: previous.sequence,
      sourceRevision: previous.sourceRevision, targetRevision: previous.targetRevision
    } : null
  };
}

module.exports = { retainedRuntimeEvidence };
