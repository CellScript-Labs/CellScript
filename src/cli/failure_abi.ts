// The checker requires one protocol identity per assigned signed byte.
// Runtime codes form a separate namespace and can use the same byte.
export interface ProtocolFailureIdentity {
  readonly module: string;
  readonly declaration: string;
  readonly variant: string;
  readonly exit: number;
}

export interface FailureCandidates {
  readonly exit: number;
  readonly protocol: ProtocolFailureIdentity | null;
  readonly runtime: CellScriptRuntimeErrorInfo | null;
}

function failureAssignments(abi: { readonly assignments: readonly ProtocolFailureIdentity[] } | null): readonly ProtocolFailureIdentity[] {
  return Object.freeze(abi === null ? [] : abi.assignments.map(row => Object.freeze(row)));
}

export const protocolFailureCatalog = failureAssignments(builderManifest.failure_abi);
for (const error of runtimeErrorCatalog) Object.freeze(error);
Object.freeze(runtimeErrorCatalog);

/** Look up an observed signed Script exit. Catalog membership cannot identify the executed failure site. */
export function failureCandidatesForExit(exit: number): FailureCandidates | null {
  if (!Number.isInteger(exit) || exit < -128 || exit > 127) {
    throw new Error("A Script exit must be a signed byte");
  }
  if (exit === 0) return null;
  const protocol = protocolFailureCatalog.find(row => row.exit === exit) ?? null;
  return { exit, protocol, runtime: runtimeErrorInfoByCode(exit) };
}

