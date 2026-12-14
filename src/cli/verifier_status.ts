// Status-only contracts exclude result pipes and typed proof policies.
export interface StatusBinding {
  readonly name: string;
  readonly scope: string;
  readonly operation: "exec" | "spawn-wait";
  readonly adapter: "u8-args-v1" | "no-args-v1" | "hex4-v1";
  readonly code_hash: string;
  readonly evidence_tier: "trusted-external";
  readonly child_rejection: ProtocolFailureIdentity | null;
}

export type ProcessEvent =
  | { kind: "replaced" | "exec-failed" | "spawn-failed" | "wait-failed" }
  | { kind: "waited"; child_exit: number };

export type StatusOutcome =
  | { kind: "replaced" | "resumed" }
  | { kind: "transport-failure"; operation: "exec" | "spawn" | "wait"; parent_exit: number }
  | { kind: "child-rejection"; child_exit: number; parent_exit: number; protocol: ProtocolFailureIdentity | null };

export interface StatusReview {
  readonly binding: StatusBinding;
  readonly argv: readonly (readonly number[])[];
  readonly outcome: StatusOutcome;
}

export const statusVerifierBindings: readonly StatusBinding[] = Object.freeze(builderManifest.status_verifiers);
for (const binding of statusVerifierBindings) {
  if (binding.child_rejection) Object.freeze(binding.child_rejection);
  Object.freeze(binding);
}

function statusArgv(adapter: StatusBinding["adapter"], inputs: readonly Uint8Array[]): number[][] {
  if (!Array.isArray(inputs) || inputs.length > 4) throw new Error("Invalid status verifier arguments");
  const count = inputs.length;
  if ((adapter === "no-args-v1" && count !== 0) || (adapter === "hex4-v1" && count !== 4)) {
    throw new Error("Incorrect status verifier argument count");
  }
  const argv: number[][] = [];
  let size = 0;
  for (let i = 0; i < count; i++) {
    const part = inputs[i];
    if (!(part instanceof Uint8Array) || part.length > 256 - size) throw new Error("Invalid status verifier argument width");
    const bytes = new Uint8Array(part);
    size += bytes.length;
    if (adapter === "u8-args-v1") {
      if (bytes.length !== 1) throw new Error("Expected one byte per EXEC argument");
      argv.push(bytes[0] === 0 ? [] : [bytes[0]]);
    } else {
      const text = Array.from(bytes, b => b.toString(16).padStart(2, "0")).join("");
      argv.push(Array.from(new TextEncoder().encode(text)));
    }
  }
  return argv;
}

function statusOutcome(binding: StatusBinding, event: ProcessEvent): StatusOutcome {
  if (!event || typeof event !== "object" || !Object.hasOwn(event, "kind")) throw new Error("Missing verifier process event");
  const kind = event.kind;
  const waited = kind === "waited";
  if (Reflect.ownKeys(event).length !== (waited ? 2 : 1) || waited !== Object.hasOwn(event, "child_exit")) {
    throw new Error("Only a successful WAIT carries a child exit");
  }
  const failed = runtimeErrorInfoByName("syscall-failed")?.code;
  if (failed === undefined) throw new Error("Missing process transport failure code");
  if (binding.operation === "exec") {
    if (kind === "replaced") return {kind: "replaced"};
    if (kind === "exec-failed") return {kind: "transport-failure", operation: "exec", parent_exit: failed};
  } else {
    if (kind === "spawn-failed" || kind === "wait-failed") {
      return {kind: "transport-failure", operation: kind === "spawn-failed" ? "spawn" : "wait", parent_exit: failed};
    }
    if (kind === "waited") {
      const child_exit = event.child_exit;
      if (!Number.isInteger(child_exit) || child_exit < -128 || child_exit > 127) throw new Error("Expected signed child exit");
      if (child_exit === 0) return {kind: "resumed"};
      const protocol = binding.child_rejection;
      return {kind: "child-rejection", child_exit, parent_exit: protocol?.exit ?? failed, protocol};
    }
  }
  throw new Error("Process event differs from status verifier operation");
}

/** Reconstruct the expected argv and status handling. The caller supplies resolved program bytes and the observation. */
export function reviewStatusVerifier(name: string, program: Uint8Array, inputs: readonly Uint8Array[], event: ProcessEvent): StatusReview {
  const binding = statusVerifierBindings.find(row => row.name === name);
  if (!binding) throw new Error("Unknown status verifier binding");
  if (!(program instanceof Uint8Array) || !program.length) throw new Error("Missing verifier program");
  const digest = transcriptBlake2b(new TextEncoder().encode("ckb-default-hash"), [new Uint8Array(program)]);
  if (Array.from(digest, b => b.toString(16).padStart(2, "0")).join("") !== binding.code_hash) {
    throw new Error("Resolved status verifier program differs from its declared CellDep data hash");
  }
  return {binding, argv: statusArgv(binding.adapter, inputs), outcome: statusOutcome(binding, event)};
}

