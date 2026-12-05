import {
  ApiError,
  capabilityKeyId,
  canonicalJson,
  scopeAllows,
  type ArtifactDescriptor,
  type ArtifactKind,
  type AvailabilityStatus,
  type CapabilityAuthorisationPayload,
  type CapabilityScopeAction,
  type DeploymentStatus,
  type PrincipalType,
  type PublishPayload,
  type RegistryEntryStatus,
  type RegistryIndexEntry,
  type VerificationStatus,
} from "./domain";

export type NamespaceStatus = "active" | "review_pending" | "reserved" | "rejected" | "quarantined";

export interface ReservedNamespaceRecord {
  namespace: string;
  match_type: "exact" | "prefix" | "typosquat";
  reason: string;
}

export interface CapabilityRecord {
  key_id: string;
  principal_type: PrincipalType;
  principal_id: string;
  capability_pubkey: string;
  scopes: string[];
  expires_at: string;
  revoked_at?: string | null;
  created_at: string;
  last_used_at?: string | null;
}

export type AuthorisationSessionStatus = "pending" | "authorised" | "review_pending";
export const AUTHORISATION_SESSION_TERMINAL_RETENTION_HOURS = 24;

export interface AuthorisationSessionRecord {
  session_id: string;
  poll_token_hash: string;
  browser_token_hash: string;
  registry_origin: string;
  website_origin: string;
  capability_pubkey: string;
  requested_scopes: string[];
  capability_expires_at: string;
  cli_version: string;
  namespace: string;
  name: string;
  artifact_kind: ArtifactKind;
  status: AuthorisationSessionStatus;
  principal_type?: PrincipalType | null;
  principal_id?: string | null;
  payload?: CapabilityAuthorisationPayload | null;
  challenge_token_hash?: string | null;
  capability_key_id?: string | null;
  namespace_status?: NamespaceClaimResult["status"] | null;
  created_at: string;
  updated_at: string;
  expires_at: string;
  completed_at?: string | null;
}

export interface SnapshotRecord {
  snapshot_hash: string;
  r2_key: string;
  source_hash: string;
  size_bytes: number;
  content_type: string;
}

export interface PackageVersionRecord {
  namespace: string;
  name: string;
  version: string;
  status: RegistryEntryStatus;
  artifact: ArtifactDescriptor;
  verification_status: VerificationStatus;
  deployment_status: DeploymentStatus;
  availability_status: AvailabilityStatus;
  /** Accepted commitment evidence that was observed in a currently live mainnet Cell. */
  current_commitment_evidence_hash?: string | null;
  source_hash: string;
  manifest_hash: string;
  /** Source language contract, independent of compiler and wire versions. */
  edition?: "2027";
  /** Complete resolved compatibility identity across independent axes. */
  compatibility_profile_hash?: string;
  capability_key_id: string;
  principal_type: PrincipalType;
  principal_id: string;
  registry_entry: RegistryIndexEntry;
  snapshot_hash: string;
  direct_url: string;
  created_at: string;
  registry_environment?: "production" | "testnet-sandbox";
  network?: "mainnet" | "testnet";
  expires_at?: string | null;
  expired_at?: string | null;
  purge_after?: string | null;
  static_purged_at?: string | null;
  source_purged_at?: string | null;
}

export interface PackageVersionQuery {
  query?: string;
  namespace?: string;
  name?: string;
  snapshot_hash?: string;
  artifact_kind?: ArtifactKind;
  verification_status?: VerificationStatus;
  verification_statuses?: VerificationStatus[];
  deployment_status?: DeploymentStatus;
  availability_status?: AvailabilityStatus;
  status?: RegistryEntryStatus;
  statuses?: RegistryEntryStatus[];
  limit: number;
  offset: number;
}

export interface ArtifactPackagePage {
  records: PackageVersionRecord[];
  has_more: boolean;
}

export const MAX_ARTIFACT_PAGE_RELEASES = 1000;

export function assertArtifactPageSize(releaseCount: number): void {
  if (releaseCount > MAX_ARTIFACT_PAGE_RELEASES) {
    throw new ApiError(413, "artifact_page_too_large", `artifact page exceeds ${MAX_ARTIFACT_PAGE_RELEASES} releases; reduce limit or narrow the query filters`);
  }
}

export type PackageEvidenceKind = "verified_build" | "reproduced_build" | "deployed" | "on_chain_committed";

export interface PackageEvidenceRecord {
  namespace: string;
  name: string;
  version: string;
  kind: PackageEvidenceKind;
  evidence_hash: string;
  evidence: Record<string, unknown>;
  request_id: string;
  admin_actor: string;
  created_at: string;
}

export interface ScriptInterfaceLookup {
  code_hash: string;
  network: "mainnet" | "testnet";
  hash_type?: "data" | "data1" | "data2" | "type";
  data_hash?: string;
  limit: number;
}

export interface ScriptInterfaceCandidate {
  version: PackageVersionRecord;
  deployment: PackageEvidenceRecord;
}

export interface PromotePackageVersionInput {
  namespace: string;
  name: string;
  version: string;
  kind: PackageEvidenceKind;
  evidence_hash: string;
  evidence: Record<string, unknown>;
  request_id: string;
  admin_actor: string;
  capability_usage?: PublishAdmissionInput["capability_usage"];
  authorization_clock?: () => Date;
  idempotency?: PublishAdmissionInput["idempotency"];
}

export interface IdempotencyRecord {
  key: string;
  request_hash: string;
  request_id: string;
  status: "processing" | "completed";
  response_status?: number;
  response_body?: Record<string, unknown>;
  expires_at: string;
  created_at: string;
  completed_at?: string | null;
}

export interface MaintenanceResult {
  used_nonces_deleted: number;
  idempotency_keys_deleted: number;
  quota_events_deleted: number;
  public_failure_audit_events_deleted?: number;
  package_versions_expired?: number;
  authorisation_sessions_deleted?: number;
  static_objects?: SandboxObjectCandidate[];
  source_objects?: SandboxObjectCandidate[];
}

export const PUBLIC_FAILURE_AUDIT_EVENTS = ["auth.failure", "rate_limit.blocked", "request.failed"];
export const PUBLIC_FAILURE_AUDIT_RETENTION_DAYS = 30;
export const PUBLIC_AUTH_FAILURE_SOURCE_LIMIT = 20;
export const PUBLIC_AUTH_FAILURE_WINDOW_SECONDS = 3600;

export function publicFailureAuditTypes(event: AuditEventInput): string[] {
  if (!PUBLIC_FAILURE_AUDIT_EVENTS.includes(event.event_type)) {
    throw new Error("public failure audit requires a public failure event type");
  }
  return event.event_type === "auth.failure" ? ["auth.failure"] : ["rate_limit.blocked", "request.failed"];
}

export interface SandboxObjectCandidate {
  key: string;
  namespace?: string;
  name?: string;
  version?: string;
  snapshot_hash?: string;
}

export type VerificationJobStatus =
  | "queued"
  | "running"
  | "publishing"
  | "retry_wait"
  | "succeeded"
  | "dead_letter";

export interface VerificationJobRecord {
  id: string;
  namespace: string;
  name: string;
  version: string;
  status: VerificationJobStatus;
  attempt_count: number;
  max_attempts: number;
  available_at: string;
  lease_owner?: string | null;
  lease_expires_at?: string | null;
  evidence_hash?: string | null;
  evidence?: Record<string, unknown> | null;
  last_error_code?: string | null;
  last_error_message?: string | null;
  created_at: string;
  updated_at: string;
  started_at?: string | null;
  completed_at?: string | null;
  source_hash: string;
  manifest_hash: string;
  artifact: ArtifactDescriptor;
  compatibility_profile_hash?: string;
  snapshot_hash: string;
  snapshot_object_key: string;
  snapshot_size_bytes: number;
  snapshot_content_type: string;
}

export interface VerificationQueueMetrics {
  counts: Record<VerificationJobStatus, number>;
  oldest_available_at?: string | null;
  oldest_dead_letter_at?: string | null;
}

export interface RejectedSnapshotPurge {
  job_id: string;
  attempt_count: number;
  error_code: string;
  retryable: boolean;
  /** Sweeper reads bind cleanup to the exact tombstone, even after job rebinding. */
  snapshot_hash?: string;
  // Cleanup may be retried after an acknowledgement is lost. Missing objects
  // must count as successful deletion; a thrown error never revives admission.
  delete_object: (key: string) => Promise<void>;
}

export type PendingRejectedSnapshotPurge = Omit<RejectedSnapshotPurge, "delete_object"> & { snapshot_hash: string };

export function pendingRejectedSnapshotPurge(snapshotHash: string, reason: string): PendingRejectedSnapshotPurge {
  const prefix = "verification_rejected_pending_delete:";
  if (!reason.startsWith(prefix)) throw new Error("invalid pending snapshot cleanup reason");
  const identity: unknown = JSON.parse(reason.slice(prefix.length));
  if (!Array.isArray(identity) || identity.length !== 3 || typeof identity[0] !== "string" || !identity[0]
    || !Number.isSafeInteger(identity[1]) || identity[1] < 0 || typeof identity[2] !== "string" || !identity[2]) {
    throw new Error("invalid pending snapshot cleanup identity");
  }
  return { snapshot_hash: snapshotHash, job_id: identity[0], attempt_count: identity[1], error_code: identity[2], retryable: false };
}

export function assertSnapshotCleanupLimit(limit: number): void {
  if (!Number.isSafeInteger(limit) || limit < 1 || limit > 100) throw new Error("snapshot cleanup limit must be 1..100");
}

export function rejectedSnapshotPurgeReason(input: RejectedSnapshotPurge): string {
  return `verification_rejected_pending_delete:${JSON.stringify([input.job_id, input.attempt_count, input.error_code])}`;
}

export type IdempotencyReservation =
  | { state: "reserved"; record: IdempotencyRecord }
  | { state: "in_progress"; record: IdempotencyRecord }
  | { state: "completed"; record: IdempotencyRecord }
  | { state: "conflict"; record: IdempotencyRecord };

export interface AuditEventInput {
  request_id: string;
  event_type: string;
  principal_type?: string;
  principal_id?: string;
  capability_key_id?: string;
  namespace?: string;
  name?: string;
  version?: string;
  ip_hash?: string;
  user_agent?: string;
  data?: Record<string, unknown>;
}

/** Cooldown uses one caller-supplied clock; equality at the lower bound is expired. */
export function namespaceClaimWindow(now: string, seconds: number): { at: string; since: string } {
  const time = Date.parse(now);
  if (!Number.isFinite(time) || !Number.isSafeInteger(seconds) || seconds < 0
    || !Number.isFinite(new Date(time - seconds * 1000).getTime())) {
    throw new ApiError(400, "invalid_namespace_claim_time", "namespace claim requires a valid clock and cooldown");
  }
  return { at: new Date(time).toISOString(), since: new Date(time - seconds * 1000).toISOString() };
}

/** Package insertion cannot claim a namespace or grant its owner authority. */
export function assertPackageNamespace(
  namespace: NamespaceRecord | undefined,
  owner: { principal_type: PrincipalType; principal_id: string },
): void {
  if (!namespace) throw new ApiError(409, "namespace_not_claimed", "namespace must be claimed before publishing");
  if (namespace.status !== "active") throw new ApiError(409, "namespace_not_active", "namespace is not active");
  if (namespace.owner_principal_type !== owner.principal_type || namespace.owner_principal_id !== owner.principal_id) {
    throw new ApiError(403, "namespace_owner_mismatch", "capability principal does not own this namespace");
  }
}

export function assertPublisherAuthority(
  capability: Pick<CapabilityRecord, "principal_type" | "principal_id" | "scopes" | "expires_at" | "revoked_at"> | undefined,
  usage: PublishAdmissionInput["capability_usage"],
  action: CapabilityScopeAction,
  namespace: string,
  name: string,
  now: number,
): void {
  if (capability?.revoked_at) {
    throw new ApiError(403, "capability_revoked", "capability was revoked before the write committed");
  }
  if (!capability || !(Date.parse(capability.expires_at) > now)
      || capability.principal_type !== usage.principal_type || capability.principal_id !== usage.principal_id) {
    throw new ApiError(403, "capability_inactive", "publisher capability is no longer active for this principal");
  }
  if (!scopeAllows(capability.scopes, action, namespace, name)) {
    throw new ApiError(403, "capability_scope_denied", "publisher capability no longer grants this action");
  }
}

export interface AuditEventRecord extends AuditEventInput {
  id: string;
  created_at: string;
}

export interface PublishAdmissionInput {
  package: {
    namespace: string;
    name: string;
    principal_type: PrincipalType;
    principal_id: string;
    source_repo?: string;
    request_id: string;
  };
  snapshot: SnapshotRecord;
  version: PackageVersionRecord;
  capability_usage: {
    key_id: string;
    principal_type: PrincipalType;
    principal_id: string;
    request_id: string;
    action: string;
    namespace?: string;
    name?: string;
    version?: string;
  };
  authorization_clock?: () => Date;
  audit_event: AuditEventInput;
  idempotency?: {
    key: string;
    request_hash: string;
    response_status: number;
    response_body: Record<string, unknown>;
  };
}

export interface UpdatePackageVersionStatusInput {
  namespace: string;
  name: string;
  version: string;
  status: AvailabilityStatus;
  reason?: string;
  request_id: string;
  admin_actor: string;
  audit_event_type?: string;
  capability_usage?: PublishAdmissionInput["capability_usage"];
  authorization_clock?: () => Date;
  idempotency?: PublishAdmissionInput["idempotency"];
  allow_quarantine_transition?: boolean;
}

export interface ListAuditEventsInput {
  event_type?: string;
  principal_type?: string;
  principal_id?: string;
  namespace?: string;
  name?: string;
  version?: string;
  before?: string;
  limit: number;
}

export interface NamespaceClaimResult {
  namespace: string;
  status: "active" | "review_pending";
  review_reason?: string;
}

export interface NamespaceRecord {
  namespace: string;
  status: NamespaceStatus;
  review_reason?: string;
  owner_principal_type: PrincipalType;
  owner_principal_id: string;
}

export interface AuthorisationSessionCompletionInput {
  session_id: string;
  expected_challenge_token_hash: string;
  payload: CapabilityAuthorisationPayload;
  principal_signature: unknown;
  nonce: {
    nonce_key: string;
    protocol: string;
    action: string;
    nonce: string;
    expires_at: string;
    principal_type: PrincipalType;
    principal_id: string;
  };
  request_id: string;
  now_iso: string;
  namespace_claim_cooldown_seconds: number;
}

export interface AuthorisationSessionCompletionResult {
  session: AuthorisationSessionRecord;
  replayed: boolean;
}

export interface RegistryStore {
  healthCheck(): Promise<void>;
  withMaintenanceLease<T>(name: string, task: () => Promise<T>): Promise<T | null>;
  recordCapability(input: {
    payload: CapabilityAuthorisationPayload;
    principal_signature: unknown;
    request_id: string;
  }): Promise<CapabilityRecord>;
  getCapability(keyId: string): Promise<CapabilityRecord | null>;
  createAuthorisationSession(input: AuthorisationSessionRecord & { request_id: string }): Promise<AuthorisationSessionRecord>;
  getAuthorisationSession(sessionId: string): Promise<AuthorisationSessionRecord | null>;
  prepareAuthorisationSession(input: {
    session_id: string;
    principal_type: PrincipalType;
    principal_id: string;
    payload: CapabilityAuthorisationPayload;
    challenge_token_hash: string;
    request_id: string;
  }): Promise<AuthorisationSessionRecord>;
  finaliseAuthorisationSession(input: AuthorisationSessionCompletionInput): Promise<AuthorisationSessionCompletionResult>;
  revokeCapability(input: {
    key_id: string;
    principal_type: PrincipalType;
    principal_id: string;
    request_id: string;
    reason?: string;
  }): Promise<CapabilityRecord>;
  getNamespace(namespace: string): Promise<NamespaceRecord | null>;
  claimNamespace(input: {
    namespace: string;
    principal_type: PrincipalType;
    principal_id: string;
    request_id: string;
    claim_cooldown_seconds?: number;
    now_iso: string;
  }): Promise<NamespaceClaimResult>;
  upsertReservedNamespace(input: ReservedNamespaceRecord & {
    request_id: string;
    admin_actor: string;
  }): Promise<ReservedNamespaceRecord>;
  updateNamespaceStatus(input: {
    namespace: string;
    status: NamespaceStatus;
    review_reason?: string;
    request_id: string;
    admin_actor: string;
  }): Promise<NamespaceRecord>;
  ensurePackage(input: {
    namespace: string;
    name: string;
    principal_type: PrincipalType;
    principal_id: string;
    source_repo?: string;
    request_id: string;
  }): Promise<void>;
  recordSnapshot(input: SnapshotRecord): Promise<void>;
  getSnapshot(snapshotHash: string): Promise<SnapshotRecord | null>;
  purgeRejectedSnapshot(input: RejectedSnapshotPurge): Promise<boolean>;
  listPendingRejectedSnapshotPurges(input: { limit: number; after_snapshot_hash: string }): Promise<PendingRejectedSnapshotPurge[]>;
  getSnapshots(snapshotHashes: string[]): Promise<Map<string, SnapshotRecord>>;
  getPackageVersion(namespace: string, name: string, version: string): Promise<PackageVersionRecord | null>;
  listPackageVersions(input: PackageVersionQuery): Promise<PackageVersionRecord[]>;
  listArtifactPackagePage(input: PackageVersionQuery): Promise<ArtifactPackagePage>;
  recordPackageVersion(input: PackageVersionRecord): Promise<PackageVersionRecord>;
  admitPackageVersion(input: PublishAdmissionInput): Promise<PackageVersionRecord>;
  listPackageEvidence(namespace: string, name: string, version: string): Promise<PackageEvidenceRecord[]>;
  listPackageEvidenceForPackage(namespace: string, name: string): Promise<PackageEvidenceRecord[]>;
  findScriptInterfaceCandidates(input: ScriptInterfaceLookup): Promise<ScriptInterfaceCandidate[]>;
  promotePackageVersion(input: PromotePackageVersionInput): Promise<{
    version: PackageVersionRecord;
    evidence: PackageEvidenceRecord;
  }>;
  recordChainVerifiedDeployment(input: PromotePackageVersionInput): Promise<{
    version: PackageVersionRecord;
    evidence: PackageEvidenceRecord;
  }>;
  reconcilePackageVersionLifecycle(input: {
    namespace: string;
    name: string;
    version: string;
    status: "verified_build" | "deployed";
    deployment_status: "undeployed" | "deployed" | "chain_verified";
    request_id: string;
    reason: string;
  }): Promise<PackageVersionRecord>;
  recordCapabilityUsage(input: {
    key_id: string;
    principal_type: PrincipalType;
    principal_id: string;
    request_id: string;
    action: string;
    namespace?: string;
    name?: string;
    version?: string;
  }): Promise<void>;
  updatePackageVersionStatus(input: UpdatePackageVersionStatusInput): Promise<PackageVersionRecord>;
  appendAuditEvent(event: AuditEventInput): Promise<void>;
  appendPublicFailureAuditEvent(event: AuditEventInput, limit: number, windowSeconds: number): Promise<void>;
  listAuditEvents(input: ListAuditEventsInput): Promise<AuditEventRecord[]>;
  countRecentQuotaEvents(quotaKey: string, bucket: string, sinceIso: string): Promise<number>;
  recordQuotaEvent(quotaKey: string, bucket: string): Promise<void>;
  /** Atomically count the window and record the event; false means the quota is exhausted. */
  tryConsumeQuota(quotaKey: string, bucket: string, limit: number, windowSeconds: number): Promise<boolean>;
  consumeNonce(input: {
    nonce_key: string;
    protocol: string;
    action: string;
    nonce: string;
    request_id: string;
    expires_at: string;
    principal_type?: string;
    principal_id?: string;
    capability_key_id?: string;
  }): Promise<boolean>;
  releaseNonce(input: {
    nonce_key: string;
    request_id: string;
  }): Promise<void>;
  reserveIdempotencyKey(input: {
    key: string;
    request_hash: string;
    request_id: string;
    expires_at: string;
  }): Promise<IdempotencyReservation>;
  getIdempotencyKey(key: string): Promise<IdempotencyRecord | null>;
  completeIdempotencyKey(input: {
    key: string;
    request_hash: string;
    response_status: number;
    response_body: Record<string, unknown>;
  }): Promise<IdempotencyRecord>;
  releaseProcessingIdempotencyKey(input: {
    key: string;
    request_hash: string;
  }): Promise<void>;
  cleanupExpiredState(input: {
    now_iso: string;
    quota_events_before_iso: string;
  }): Promise<MaintenanceResult>;
  markSandboxObjectsPurged(input: {
    static_objects: SandboxObjectCandidate[];
    source_objects: SandboxObjectCandidate[];
    purged_at: string;
  }): Promise<void>;
  claimVerificationJob(input: {
    worker_id: string;
    lease_seconds: number;
    now_iso: string;
  }): Promise<VerificationJobRecord | null>;
  promoteVerifiedBuildForJob(input: {
    job_id: string;
    worker_id: string;
    evidence_hash: string;
    evidence: Record<string, unknown>;
    request_id: string;
    admin_actor: string;
  }): Promise<{
    job: VerificationJobRecord;
    version: PackageVersionRecord;
    evidence: PackageEvidenceRecord;
  }>;
  completeVerificationJob(input: {
    job_id: string;
    worker_id: string;
  }): Promise<VerificationJobRecord>;
  requestStaticSync(input: {
    namespace: string;
    name: string;
    version: string;
    error_message: string;
  }): Promise<void>;
  failVerificationJob(input: {
    job_id: string;
    worker_id: string;
    error_code: string;
    error_message: string;
    retryable: boolean;
    retry_after_seconds: number;
    request_id: string;
  }): Promise<VerificationJobRecord>;
  retryVerificationJob(input: {
    job_id: string;
    request_id: string;
    admin_actor: string;
  }): Promise<VerificationJobRecord>;
  getVerificationQueueMetrics(): Promise<VerificationQueueMetrics>;
}

const DEFAULT_RESERVED_NAMESPACES: ReservedNamespaceRecord[] = [
  { namespace: "admin", match_type: "exact", reason: "core registry administration namespace" },
  { namespace: "api", match_type: "exact", reason: "production API hostname namespace" },
  { namespace: "cellscript", match_type: "exact", reason: "core CellScript ecosystem namespace" },
  { namespace: "ckb", match_type: "exact", reason: "core CKB ecosystem namespace" },
  { namespace: "joyid", match_type: "exact", reason: "wallet identity provider namespace" },
  { namespace: "nervos", match_type: "exact", reason: "core Nervos ecosystem namespace" },
  { namespace: "official", match_type: "exact", reason: "reserved for official package labels" },
  { namespace: "registry", match_type: "exact", reason: "core registry service namespace" },
  { namespace: "security", match_type: "exact", reason: "reserved for security advisory workflows" },
  { namespace: "support", match_type: "exact", reason: "reserved for support workflows" },
  { namespace: "www", match_type: "exact", reason: "production website hostname namespace" },
];

function nowIso(): string {
  return new Date().toISOString();
}

function packageVersionIsPublic(record: PackageVersionRecord, now = Date.now()): boolean {
  return !record.expires_at || Date.parse(record.expires_at) > now;
}

function sandboxStaticObjectKey(namespace: string, name: string, version: string): string {
  return `artifacts/${namespace}/${name}/releases/${version}.json`;
}

export class MemoryRegistryStore implements RegistryStore {
  capabilities = new Map<string, CapabilityRecord>();
  authorisationSessions = new Map<string, AuthorisationSessionRecord>();
  namespaces = new Map<string, NamespaceRecord>();
  packageVersions = new Map<string, PackageVersionRecord>();
  packageEvidence = new Map<string, PackageEvidenceRecord>();
  snapshots = new Map<string, SnapshotRecord>();
  reservedNamespaces = new Map<string, ReservedNamespaceRecord>(DEFAULT_RESERVED_NAMESPACES.map((record) => [record.namespace, record]));
  auditEvents: AuditEventRecord[] = [];
  quotaEvents: Array<{ quotaKey: string; bucket: string; at: string }> = [];
  usedNonces = new Map<string, {
    protocol: string;
    action: string;
    nonce: string;
    request_id: string;
    expires_at: string;
    principal_type?: string;
    principal_id?: string;
    capability_key_id?: string;
    created_at: string;
  }>();
  idempotencyKeys = new Map<string, IdempotencyRecord>();
  verificationJobs = new Map<string, VerificationJobRecord>();
  maintenanceLeases = new Set<string>();
  private authorisationSessionCompletionLocks = new Map<string, Promise<void>>();
  private purgedSnapshots = new Set<string>();
  private pendingRejectedSnapshotPurges = new Map<string, string>();

  async healthCheck(): Promise<void> {}

  async withMaintenanceLease<T>(name: string, task: () => Promise<T>): Promise<T | null> {
    if (this.maintenanceLeases.has(name)) return null;
    this.maintenanceLeases.add(name);
    try {
      return await task();
    } finally {
      this.maintenanceLeases.delete(name);
    }
  }

  async recordCapability(input: {
    payload: CapabilityAuthorisationPayload;
    principal_signature: unknown;
    request_id: string;
  }): Promise<CapabilityRecord> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", () => this.recordCapabilityRecord(input));
  }

  private async recordCapabilityRecord(input: {
    payload: CapabilityAuthorisationPayload;
    principal_signature: unknown;
    request_id: string;
  }): Promise<CapabilityRecord> {
    const key_id = await capabilityKeyId(input.payload.capability_pubkey);
    const payloadHash = await hashForMemory(input.payload);
    const existing = this.capabilities.get(key_id);
    if (existing?.revoked_at) {
      throw new ApiError(409, "capability_key_revoked", "revoked capability keys cannot be reactivated");
    }
    // Mirror the SQL store: a reused delegated pubkey stays bound to its
    // first principal, so another wallet cannot re-register it for itself.
    if (existing
      && (existing.principal_type !== input.payload.principal_type
        || existing.principal_id !== input.payload.principal_id)) {
      throw new ApiError(409, "capability_principal_mismatch", "publishing key is already bound to another principal");
    }
    const record: CapabilityRecord = {
      key_id,
      principal_type: input.payload.principal_type,
      principal_id: input.payload.principal_id,
      capability_pubkey: input.payload.capability_pubkey,
      scopes: [...input.payload.requested_scopes],
      expires_at: input.payload.capability_expires_at,
      revoked_at: null,
      created_at: nowIso(),
    };
    this.capabilities.set(key_id, record);
    this.appendAuditEventRecord({
      request_id: input.request_id,
      event_type: "capability.created",
      principal_type: record.principal_type,
      principal_id: record.principal_id,
      capability_key_id: key_id,
      data: { scopes: record.scopes, payload_hash: payloadHash, principal_signature_present: !!input.principal_signature },
    });
    return record;
  }

  async getCapability(keyId: string): Promise<CapabilityRecord | null> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      return this.capabilities.get(keyId) ?? null;
    });
  }

  async createAuthorisationSession(
    input: AuthorisationSessionRecord & { request_id: string },
  ): Promise<AuthorisationSessionRecord> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      if (this.authorisationSessions.has(input.session_id)) {
        throw new ApiError(409, "authorisation_session_exists", "authorisation session already exists");
      }
      const { request_id: _requestId, ...record } = input;
      this.authorisationSessions.set(record.session_id, record);
      return record;
    });
  }

  async getAuthorisationSession(sessionId: string): Promise<AuthorisationSessionRecord | null> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      return this.authorisationSessions.get(sessionId) ?? null;
    });
  }

  async prepareAuthorisationSession(input: {
    session_id: string;
    principal_type: PrincipalType;
    principal_id: string;
    payload: CapabilityAuthorisationPayload;
    challenge_token_hash: string;
    request_id: string;
  }): Promise<AuthorisationSessionRecord> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const existing = this.authorisationSessions.get(input.session_id);
      if (!existing) throw new ApiError(404, "authorisation_session_not_found", "authorisation session was not found");
      if (existing.status !== "pending") {
        throw new ApiError(409, "authorisation_session_complete", "authorisation session has already completed");
      }
      const updated: AuthorisationSessionRecord = {
        ...existing,
        principal_type: input.principal_type,
        principal_id: input.principal_id,
        payload: input.payload,
        challenge_token_hash: input.challenge_token_hash,
        updated_at: nowIso(),
      };
      this.authorisationSessions.set(input.session_id, updated);
      return updated;
    });
  }

  async finaliseAuthorisationSession(
    input: AuthorisationSessionCompletionInput,
  ): Promise<AuthorisationSessionCompletionResult> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const existing = this.authorisationSessions.get(input.session_id);
      if (!existing) throw new ApiError(404, "authorisation_session_not_found", "authorisation session was not found");
      if (existing.status !== "pending") return { session: existing, replayed: true };
      if (Date.parse(existing.expires_at) <= Date.parse(input.now_iso)) {
        throw new ApiError(410, "authorisation_session_expired", "authorisation session has expired");
      }
      if (existing.challenge_token_hash !== input.expected_challenge_token_hash
        || !existing.payload
        || canonicalJson(existing.payload) !== canonicalJson(input.payload)) {
        throw new ApiError(409, "authorisation_challenge_stale", "authorisation challenge was replaced; request a new wallet challenge");
      }

      const capabilities = new Map(this.capabilities);
      const namespaces = new Map(this.namespaces);
      const usedNonces = new Map(this.usedNonces);
      const quotaEventCount = this.quotaEvents.length;
      const sessionBefore = existing;
      const auditEventCount = this.auditEvents.length;
      try {
        if (!await this.consumeNonceRecord({ ...input.nonce, request_id: input.request_id })) {
          throw new ApiError(409, "nonce_replay", "signed nonce has already been used");
        }
        const namespaceClaim = this.claimNamespaceRecord({
          namespace: existing.namespace,
          principal_type: input.payload.principal_type,
          principal_id: input.payload.principal_id,
          request_id: input.request_id,
          claim_cooldown_seconds: input.namespace_claim_cooldown_seconds,
        }, input.now_iso);
        const capabilityKey = await capabilityKeyId(input.payload.capability_pubkey);
        const existingCapability = this.capabilities.get(capabilityKey);
        if (existingCapability
          && (existingCapability.principal_type !== input.payload.principal_type
            || existingCapability.principal_id !== input.payload.principal_id)) {
          throw new ApiError(409, "capability_principal_mismatch", "publishing key is already bound to another principal");
        }
        const capability = await this.recordCapabilityRecord({
          payload: input.payload,
          principal_signature: input.principal_signature,
          request_id: input.request_id,
        });
        const completedAt = input.now_iso;
        const completed: AuthorisationSessionRecord = {
          ...existing,
          status: namespaceClaim.status === "active" ? "authorised" : "review_pending",
          capability_key_id: capability.key_id,
          namespace_status: namespaceClaim.status,
          challenge_token_hash: null,
          updated_at: completedAt,
          completed_at: completedAt,
        };
        this.authorisationSessions.set(input.session_id, completed);
        this.appendAuditEventRecord({
          request_id: input.request_id,
          event_type: "authorisation_session.completed",
          principal_type: input.payload.principal_type,
          principal_id: input.payload.principal_id,
          capability_key_id: capability.key_id,
          namespace: existing.namespace,
          name: existing.name,
          data: { session_id: existing.session_id, namespace_status: namespaceClaim.status },
        });
        return { session: completed, replayed: false };
      } catch (error) {
        this.capabilities = capabilities;
        this.namespaces = namespaces;
        this.usedNonces = usedNonces;
        this.quotaEvents.splice(quotaEventCount);
        this.authorisationSessions.set(input.session_id, sessionBefore);
        this.auditEvents.splice(auditEventCount);
        throw error;
      }
    });
  }

  private async withAuthorisationSessionCompletionLock<T>(sessionId: string, task: () => Promise<T>): Promise<T> {
    const previous = this.authorisationSessionCompletionLocks.get(sessionId) ?? Promise.resolve();
    let release = () => {};
    const current = new Promise<void>((resolve) => { release = resolve; });
    const queued = previous.then(() => current);
    this.authorisationSessionCompletionLocks.set(sessionId, queued);
    await previous;
    try {
      return await task();
    } finally {
      release();
      if (this.authorisationSessionCompletionLocks.get(sessionId) === queued) {
        this.authorisationSessionCompletionLocks.delete(sessionId);
      }
    }
  }

  async revokeCapability(input: {
    key_id: string;
    principal_type: PrincipalType;
    principal_id: string;
    request_id: string;
    reason?: string;
  }): Promise<CapabilityRecord> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const existing = this.capabilities.get(input.key_id);
      if (!existing) {
        throw new Error(`capability '${input.key_id}' not found`);
      }
      const revoked_at = nowIso();
      const record = { ...existing, revoked_at };
      this.capabilities.set(input.key_id, record);
      this.appendAuditEventRecord({
        request_id: input.request_id,
        event_type: "capability.revoked",
        principal_type: input.principal_type,
        principal_id: input.principal_id,
        capability_key_id: input.key_id,
        data: { reason: input.reason ?? null },
      });
      return record;
    });
  }

  async getNamespace(namespace: string): Promise<NamespaceRecord | null> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      return this.namespaces.get(namespace) ?? null;
    });
  }

  async claimNamespace(input: {
    namespace: string;
    principal_type: PrincipalType;
    principal_id: string;
    request_id: string;
    claim_cooldown_seconds?: number;
    now_iso: string;
  }): Promise<NamespaceClaimResult> {
    // Session completion snapshots and rolls back this same state. Join its
    // lock so an unrelated successful claim cannot be erased by that rollback.
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => this.claimNamespaceRecord(input, input.now_iso));
  }

  private claimNamespaceRecord(input: Omit<Parameters<RegistryStore["claimNamespace"]>[0], "now_iso">, time: string): NamespaceClaimResult {
    const { at, since } = namespaceClaimWindow(time, input.claim_cooldown_seconds ?? 0);
    const existing = this.namespaces.get(input.namespace);
    if (existing) {
      // Mirror the SQL store: a namespace already owned by another principal
      // rejects instead of silently returning the winner's record.
      if (existing.owner_principal_type !== input.principal_type || existing.owner_principal_id !== input.principal_id) {
        throw new ApiError(409, "namespace_already_claimed", "namespace is already claimed by another principal");
      }
      const status = existing.status === "active" ? "active" : "review_pending";
      return existing.review_reason
        ? { namespace: existing.namespace, status, review_reason: existing.review_reason }
        : { namespace: existing.namespace, status };
    }
    const reserved = this.reservedNamespaceFor(input.namespace);
    const review_reason = reserved?.reason ?? (input.namespace.length <= 3 ? "short_namespace_review" : undefined);
    // No await may split ownership/cooldown admission from publication. Both
    // concurrent claims and session completion use these same synchronous
    // state updates; rejected and idempotent claims consume no quota.
    const quotaKey = `principal:${input.principal_type}:${input.principal_id}`;
    const cooldown = input.claim_cooldown_seconds ?? 0;
    if (cooldown > 0) {
      if (this.quotaEvents.some((event) => event.quotaKey === quotaKey
        && event.bucket === "namespace_claim_cooldown" && Date.parse(event.at) > Date.parse(since))) {
        throw new ApiError(429, "namespace_claim_cooldown", "namespace claim cooldown is active");
      }
    }
    const result: NamespaceClaimResult = {
      namespace: input.namespace,
      status: review_reason ? "review_pending" : "active",
      ...(review_reason ? { review_reason } : {}),
    };
    this.appendAuditEventRecord({
      request_id: input.request_id,
      event_type: "namespace.claimed",
      principal_type: input.principal_type,
      principal_id: input.principal_id,
      namespace: input.namespace,
      data: { status: result.status, review_reason },
    });
    this.namespaces.set(input.namespace, {
      ...result,
      owner_principal_type: input.principal_type,
      owner_principal_id: input.principal_id,
    });
    if (cooldown > 0) this.quotaEvents.push({ quotaKey, bucket: "namespace_claim_cooldown", at });
    return result;
  }

  async upsertReservedNamespace(input: ReservedNamespaceRecord & {
    request_id: string;
    admin_actor: string;
  }): Promise<ReservedNamespaceRecord> {
    const record: ReservedNamespaceRecord = {
      namespace: input.namespace,
      match_type: input.match_type,
      reason: input.reason,
    };
    this.reservedNamespaces.set(input.namespace, record);
    await this.appendAuditEvent({
      request_id: input.request_id,
      event_type: "admin.reserved_namespace.upserted",
      namespace: input.namespace,
      data: { admin_actor: input.admin_actor, match_type: input.match_type, reason: input.reason },
    });
    return record;
  }

  async updateNamespaceStatus(input: {
    namespace: string;
    status: NamespaceStatus;
    review_reason?: string;
    request_id: string;
    admin_actor: string;
  }): Promise<NamespaceRecord> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const existing = this.namespaces.get(input.namespace);
      if (!existing) {
        throw new ApiError(404, "namespace_not_found", "namespace is not known to the registry");
      }
      const updated: NamespaceRecord = {
        ...existing,
        status: input.status,
        ...(input.review_reason ? { review_reason: input.review_reason } : {}),
      };
      if (!input.review_reason) {
        delete updated.review_reason;
      }
      this.namespaces.set(input.namespace, updated);
      this.appendAuditEventRecord({
        request_id: input.request_id,
        event_type: "admin.namespace.status_updated",
        principal_type: updated.owner_principal_type,
        principal_id: updated.owner_principal_id,
        namespace: input.namespace,
        data: { admin_actor: input.admin_actor, status: input.status, review_reason: input.review_reason ?? null },
      });
      return updated;
    });
  }

  async ensurePackage(input: PublishAdmissionInput["package"]): Promise<void> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => this.ensurePackageRecord(input));
  }

  private ensurePackageRecord(input: PublishAdmissionInput["package"]): void {
    assertPackageNamespace(this.namespaces.get(input.namespace), input);
    this.appendAuditEventRecord({
      request_id: input.request_id,
      event_type: "package.ensure",
      principal_type: input.principal_type,
      principal_id: input.principal_id,
      namespace: input.namespace,
      name: input.name,
      data: { source_repo: input.source_repo },
    });
  }

  private checkPublisher(
    usage: PublishAdmissionInput["capability_usage"],
    action: CapabilityScopeAction,
    namespace: string,
    name: string,
    clock?: () => Date,
  ): void {
    assertPackageNamespace(this.namespaces.get(namespace), usage);
    assertPublisherAuthority(this.capabilities.get(usage.key_id), usage, action, namespace, name, clock?.().getTime() ?? Date.now());
  }

  async recordSnapshot(input: SnapshotRecord): Promise<void> {
    // Mirror the SQL store: a hash already admitted under another namespace's
    // object key is a cross-tenant conflict, not a dedup hit, but a tombstoned
    // (rejected and purged) hash is reclaimable by the next namespace.
    if (this.purgedSnapshots.has(input.snapshot_hash)) {
      const purged = this.snapshots.get(input.snapshot_hash);
      if (this.pendingRejectedSnapshotPurges.has(input.snapshot_hash) || (purged && purged.r2_key === input.r2_key)) {
        throw new ApiError(409, "verification_snapshot_purged", "rejected source snapshot has been purged");
      }
      this.purgedSnapshots.delete(input.snapshot_hash);
      this.pendingRejectedSnapshotPurges.delete(input.snapshot_hash);
      this.snapshots.set(input.snapshot_hash, input);
      return;
    }
    const existing = this.snapshots.get(input.snapshot_hash);
    if (existing && existing.r2_key !== input.r2_key) {
      throw new ApiError(409, "snapshot_namespace_conflict", "snapshot content is already admitted under a different namespace object key");
    }
    this.snapshots.set(input.snapshot_hash, input);
  }

  async getSnapshot(snapshotHash: string): Promise<SnapshotRecord | null> {
    return this.purgedSnapshots.has(snapshotHash) ? null : this.snapshots.get(snapshotHash) ?? null;
  }

  async purgeRejectedSnapshot(input: RejectedSnapshotPurge): Promise<boolean> {
    if (input.retryable) return false;
    return this.withAuthorisationSessionCompletionLock("verification-snapshots", async () => {
      const job = this.verificationJobs.get(input.job_id);
      if (!job || job.status !== "dead_letter" || job.evidence_hash
        || (input.snapshot_hash !== undefined && job.snapshot_hash !== input.snapshot_hash)
        || job.attempt_count !== input.attempt_count || job.last_error_code !== input.error_code) return false;
      const key = `${job.namespace}/${job.name}@${job.version}`;
      const version = this.packageVersions.get(key);
      const snapshot = this.snapshots.get(job.snapshot_hash);
      const pendingReason = rejectedSnapshotPurgeReason(input);
      if (!version || !snapshot || version.snapshot_hash !== job.snapshot_hash
        || (version.source_purged_at && this.pendingRejectedSnapshotPurges.get(job.snapshot_hash) !== pendingReason)
        || (this.purgedSnapshots.has(job.snapshot_hash) && this.pendingRejectedSnapshotPurges.get(job.snapshot_hash) !== pendingReason)
        || !["pending", "rejected"].includes(version.verification_status)) return false;
      const protectedReference = [...this.packageVersions.entries()].some(([otherKey, other]) =>
        otherKey !== key && other.snapshot_hash === job.snapshot_hash && (other.verification_status !== "rejected"
          || [...this.verificationJobs.values()].some((otherJob) => otherJob.namespace === other.namespace
            && otherJob.name === other.name && otherJob.version === other.version
            && (otherJob.status !== "dead_letter" || !!otherJob.evidence_hash))));
      if (protectedReference) {
        this.packageVersions.set(key, { ...version, verification_status: "rejected" });
        return false;
      }
      // Logical removal is irreversible even if object deletion fails or its
      // acknowledgement is lost. Only the same rejection can resume cleanup.
      this.purgedSnapshots.add(job.snapshot_hash);
      this.pendingRejectedSnapshotPurges.set(job.snapshot_hash, pendingReason);
      const at = nowIso();
      for (const [otherKey, other] of this.packageVersions) {
        if (other.snapshot_hash === job.snapshot_hash) {
          this.packageVersions.set(otherKey, { ...other, verification_status: "rejected", source_purged_at: other.source_purged_at ?? at });
        }
      }
      await input.delete_object(snapshot.r2_key);
      this.pendingRejectedSnapshotPurges.delete(job.snapshot_hash);
      return true;
    });
  }

  async listPendingRejectedSnapshotPurges(input: { limit: number; after_snapshot_hash: string }): Promise<PendingRejectedSnapshotPurge[]> {
    assertSnapshotCleanupLimit(input.limit);
    return [...this.pendingRejectedSnapshotPurges.entries()]
      .filter(([hash]) => hash > input.after_snapshot_hash)
      .sort(([left], [right]) => left < right ? -1 : left > right ? 1 : 0)
      .slice(0, input.limit)
      .map(([hash, reason]) => pendingRejectedSnapshotPurge(hash, reason));
  }

  async getSnapshots(snapshotHashes: string[]): Promise<Map<string, SnapshotRecord>> {
    const records = new Map<string, SnapshotRecord>();
    for (const hash of new Set(snapshotHashes)) {
      const snapshot = this.snapshots.get(hash);
      if (snapshot && !this.purgedSnapshots.has(hash)) records.set(hash, snapshot);
    }
    return records;
  }

  async getPackageVersion(namespace: string, name: string, version: string): Promise<PackageVersionRecord | null> {
    const record = this.packageVersions.get(`${namespace}/${name}@${version}`);
    return record && packageVersionIsPublic(record) ? record : null;
  }

  async listPackageVersions(input: PackageVersionQuery): Promise<PackageVersionRecord[]> {
    const query = input.query?.toLowerCase();
    return [...this.packageVersions.values()]
      .filter(packageVersionIsPublic)
      .filter((record) => !input.namespace || record.namespace === input.namespace)
      .filter((record) => !input.name || record.name === input.name)
      .filter((record) => !input.snapshot_hash || record.snapshot_hash === input.snapshot_hash)
      .filter((record) => !input.artifact_kind || record.artifact.kind === input.artifact_kind)
      .filter((record) => !input.verification_status || record.verification_status === input.verification_status)
      .filter((record) => !input.verification_statuses || input.verification_statuses.includes(record.verification_status))
      .filter((record) => !input.deployment_status || record.deployment_status === input.deployment_status)
      .filter((record) => !input.availability_status || record.availability_status === input.availability_status)
      .filter((record) => !input.status || record.status === input.status)
      .filter((record) => !input.statuses || input.statuses.includes(record.status))
      .filter((record) => {
        if (!query) return true;
        return `${record.namespace}/${record.name}@${record.version} ${JSON.stringify(record.registry_entry)}`
          .toLowerCase()
          .includes(query);
      })
      .sort((left, right) => right.created_at.localeCompare(left.created_at))
      .slice(input.offset, input.offset + input.limit);
  }

  async listArtifactPackagePage(input: PackageVersionQuery): Promise<ArtifactPackagePage> {
    const all = await this.listPackageVersions({ ...input, limit: Number.MAX_SAFE_INTEGER, offset: 0 });
    const coordinates = [...new Set(all.map((record) => `${record.namespace}/${record.name}`))];
    const pageCoordinates = coordinates.slice(input.offset, input.offset + input.limit);
    const selected = new Set(pageCoordinates);
    const records = all.filter((record) => selected.has(`${record.namespace}/${record.name}`));
    assertArtifactPageSize(records.length);
    return {
      records,
      has_more: coordinates.length > input.offset + input.limit,
    };
  }

  async recordPackageVersion(input: PackageVersionRecord): Promise<PackageVersionRecord> {
    if (this.purgedSnapshots.has(input.snapshot_hash)) {
      throw new ApiError(409, "verification_snapshot_purged", "rejected source snapshot has been purged");
    }
    const key = `${input.namespace}/${input.name}@${input.version}`;
    const existing = this.packageVersions.get(key);
    if (existing) {
      throw new ApiError(409, "artifact_release_exists", "artifact release already exists and cannot be overwritten");
    }
    this.packageVersions.set(key, input);
    return input;
  }

  async admitPackageVersion(input: PublishAdmissionInput): Promise<PackageVersionRecord> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", () => this.admitPackageVersionRecord(input));
  }

  private async admitPackageVersionRecord(input: PublishAdmissionInput): Promise<PackageVersionRecord> {
    this.checkPublisher(input.capability_usage, "publish", input.version.namespace, input.version.name, input.authorization_clock);
    const versionKey = `${input.version.namespace}/${input.version.name}@${input.version.version}`;
    if (this.packageVersions.has(versionKey)) {
      throw new ApiError(409, "artifact_release_exists", "artifact release already exists and cannot be overwritten");
    }
    this.assertProcessingIdempotency(input.idempotency);

    this.ensurePackageRecord(input.package);
    await this.recordSnapshot(input.snapshot);
    await this.recordPackageVersion(input.version);
    this.enqueueVerificationJob(input.version, input.snapshot);
    this.recordCapabilityUsageRecord(input.capability_usage);
    this.appendAuditEventRecord(input.audit_event);
    if (input.idempotency) {
      await this.completeIdempotencyKey(input.idempotency);
    }
    return input.version;
  }

  async listPackageEvidence(namespace: string, name: string, version: string): Promise<PackageEvidenceRecord[]> {
    const prefix = `${namespace}/${name}@${version}:`;
    return [...this.packageEvidence.entries()]
      .filter(([key]) => key.startsWith(prefix))
      .map(([, record]) => record)
      .sort((left, right) => left.created_at.localeCompare(right.created_at));
  }

  async listPackageEvidenceForPackage(namespace: string, name: string): Promise<PackageEvidenceRecord[]> {
    const prefix = `${namespace}/${name}@`;
    return [...this.packageEvidence.entries()]
      .filter(([key]) => key.startsWith(prefix))
      .map(([, record]) => record)
      .sort((left, right) => left.created_at.localeCompare(right.created_at));
  }

  async findScriptInterfaceCandidates(input: ScriptInterfaceLookup): Promise<ScriptInterfaceCandidate[]> {
    const normalize = (value: unknown): string => typeof value === "string" ? value.replace(/^0x/i, "").toLowerCase() : "";
    const codeHash = normalize(input.code_hash);
    const dataHash = input.data_hash ? normalize(input.data_hash) : undefined;
    const candidates = new Map<string, ScriptInterfaceCandidate>();
    const coordinate = ({ version }: ScriptInterfaceCandidate): string => `${version.namespace}/${version.name}@${version.version}`;
    const compare = (left: ScriptInterfaceCandidate, right: ScriptInterfaceCandidate): number =>
      right.deployment.created_at.localeCompare(left.deployment.created_at) || coordinate(left).localeCompare(coordinate(right));
    for (const version of this.packageVersions.values()) {
      if (!packageVersionIsPublic(version)
        || version.availability_status !== "active"
        || version.deployment_status !== "chain_verified"
        || !["hash_bound", "verified", "evidence_required"].includes(version.verification_status)
        || version.artifact.kind !== "deployable_contract"
        || version.artifact.profile !== "ckb_executable") continue;
      const release = version.registry_entry.versions.find((entry) => entry.version === version.version) as Record<string, unknown> | undefined;
      const profileContract = release?.["profile_contract"] as Record<string, unknown> | undefined;
      const interfaceContract = profileContract?.["interface"] as Record<string, unknown> | undefined;
      if (interfaceContract?.["format"] !== "ls-idl") continue;
      const commitment = interfaceContract["commitment"] as Record<string, unknown> | undefined;
      const evidence = await this.listPackageEvidence(version.namespace, version.name, version.version);
      const deployment = evidence.filter((item) => item.kind === "deployed")
        .sort((left, right) => right.created_at.localeCompare(left.created_at) || left.evidence_hash.localeCompare(right.evidence_hash))[0];
      if (!deployment) continue;
      const value = deployment.evidence;
      if (value["network"] !== input.network
        || normalize(value["code_hash"]) !== codeHash
        || (input.hash_type && value["hash_type"] !== input.hash_type)
        || (dataHash && normalize(value["data_hash"]) !== dataHash)) continue;
      const key = JSON.stringify([value["hash_type"], normalize(value["data_hash"]), normalize(commitment?.["digest"])]);
      const candidate = { version, deployment };
      const previous = candidates.get(key);
      if (!previous || compare(candidate, previous) < 0) candidates.set(key, candidate);
    }
    return [...candidates.values()].sort(compare).slice(0, input.limit);
  }

  async promotePackageVersion(input: PromotePackageVersionInput): Promise<{
    version: PackageVersionRecord;
    evidence: PackageEvidenceRecord;
  }> {
    const versionKey = `${input.namespace}/${input.name}@${input.version}`;
    const existing = this.packageVersions.get(versionKey);
    if (!existing) {
      throw new ApiError(404, "artifact_release_not_found", "artifact release is not known to the registry");
    }
    if (this.purgedSnapshots.has(existing.snapshot_hash)) {
      throw new ApiError(409, "verification_snapshot_purged", "purged source cannot receive verification evidence");
    }
    assertPromotionTransition(existing, input.kind);
    this.assertProcessingIdempotency(input.idempotency);
    const evidenceKey = `${versionKey}:${input.kind}:${input.evidence_hash}`;
    const prior = this.packageEvidence.get(evidenceKey);
    const evidence: PackageEvidenceRecord = prior ?? {
      namespace: input.namespace,
      name: input.name,
      version: input.version,
      kind: input.kind,
      evidence_hash: input.evidence_hash,
      evidence: input.evidence,
      request_id: input.request_id,
      admin_actor: input.admin_actor,
      created_at: nowIso(),
    };
    this.packageEvidence.set(evidenceKey, evidence);
    const versionRecord: PackageVersionRecord = {
      ...existing,
      verification_status: verificationStatusForAcceptedEvidence(existing.verification_status, input.kind, input.evidence),
      deployment_status: input.kind === "on_chain_committed"
        ? "chain_verified"
        : input.kind === "deployed"
          ? "deployed"
          : existing.deployment_status,
      current_commitment_evidence_hash: input.kind === "on_chain_committed"
        ? input.evidence_hash
        : existing.current_commitment_evidence_hash ?? null,
    };
    versionRecord.status = deriveRegistryEntryStatus(versionRecord, existing.status);
    this.packageVersions.set(versionKey, versionRecord);
    await this.appendAuditEvent({
      request_id: input.request_id,
      event_type: `evidence.${input.kind}.accepted`,
      principal_type: existing.principal_type,
      principal_id: existing.principal_id,
      capability_key_id: existing.capability_key_id,
      namespace: input.namespace,
      name: input.name,
      version: input.version,
      data: { admin_actor: input.admin_actor, evidence_hash: input.evidence_hash },
    });
    if (input.capability_usage) {
      await this.recordCapabilityUsage(input.capability_usage);
    }
    if (input.idempotency) {
      await this.completeIdempotencyKey(input.idempotency);
    }
    return { version: versionRecord, evidence };
  }

  async recordChainVerifiedDeployment(input: PromotePackageVersionInput): Promise<{
    version: PackageVersionRecord;
    evidence: PackageEvidenceRecord;
  }> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", () => this.recordChainVerifiedDeploymentRecord(input));
  }

  private async recordChainVerifiedDeploymentRecord(input: PromotePackageVersionInput): Promise<{
    version: PackageVersionRecord;
    evidence: PackageEvidenceRecord;
  }> {
    if (input.kind !== "deployed") {
      throw new ApiError(500, "invalid_deployment_evidence_kind", "chain-verified deployment evidence must use kind deployed");
    }
    const versionKey = `${input.namespace}/${input.name}@${input.version}`;
    const existing = this.packageVersions.get(versionKey);
    if (!existing) {
      throw new ApiError(404, "artifact_release_not_found", "artifact release is not known to the registry");
    }
    if (input.capability_usage) {
      this.checkPublisher(input.capability_usage, "deployment", input.namespace, input.name, input.authorization_clock);
      if (existing.availability_status === "quarantined") {
        throw new ApiError(403, "quarantine_admin_required", "a quarantined release only accepts administrative transitions");
      }
    }
    if (existing.deployment_status === "not_applicable") {
      throw new ApiError(409, "deployment_not_applicable", "this artifact profile cannot have a CKB deployment");
    }
    if (!(existing.verification_status === "verified" || existing.verification_status === "hash_bound" || existing.verification_status === "evidence_required")) {
      throw new ApiError(409, "artifact_not_verified", "artifact verification must finish before recording a deployment");
    }
    if (packageVersionRequiresReproduction(existing) && existing.verification_status !== "verified") {
      throw new ApiError(409, "reproduction_evidence_missing", "reproducible artifacts require accepted independent reproduction evidence before deployment");
    }
    this.assertProcessingIdempotency(input.idempotency);
    const evidenceKey = `${versionKey}:${input.kind}:${input.evidence_hash}`;
    const evidence: PackageEvidenceRecord = this.packageEvidence.get(evidenceKey) ?? {
      namespace: input.namespace,
      name: input.name,
      version: input.version,
      kind: input.kind,
      evidence_hash: input.evidence_hash,
      evidence: input.evidence,
      request_id: input.request_id,
      admin_actor: input.admin_actor,
      created_at: nowIso(),
    };
    this.packageEvidence.set(evidenceKey, evidence);
    const versionRecord: PackageVersionRecord = {
      ...existing,
      deployment_status: "chain_verified",
      current_commitment_evidence_hash: null,
    };
    versionRecord.status = deriveRegistryEntryStatus(versionRecord, existing.status);
    this.packageVersions.set(versionKey, versionRecord);
    this.appendAuditEventRecord({
      request_id: input.request_id,
      event_type: "deployment.chain_verified",
      principal_type: existing.principal_type,
      principal_id: existing.principal_id,
      capability_key_id: existing.capability_key_id,
      namespace: input.namespace,
      name: input.name,
      version: input.version,
      data: { actor: input.admin_actor, evidence_hash: input.evidence_hash },
    });
    if (input.capability_usage) {
      this.recordCapabilityUsageRecord(input.capability_usage);
    }
    if (input.idempotency) {
      await this.completeIdempotencyKey(input.idempotency);
    }
    return { version: versionRecord, evidence };
  }

  async reconcilePackageVersionLifecycle(input: {
    namespace: string;
    name: string;
    version: string;
    status: "verified_build" | "deployed";
    deployment_status: "undeployed" | "deployed" | "chain_verified";
    request_id: string;
    reason: string;
  }): Promise<PackageVersionRecord> {
    const key = `${input.namespace}/${input.name}@${input.version}`;
    const existing = this.packageVersions.get(key);
    if (!existing) {
      throw new ApiError(404, "artifact_release_not_found", "artifact release is not known to the registry");
    }
    const updated: PackageVersionRecord = {
      ...existing,
      deployment_status: input.deployment_status,
      current_commitment_evidence_hash: null,
    };
    updated.status = deriveRegistryEntryStatus(updated, input.status);
    this.packageVersions.set(key, updated);
    await this.appendAuditEvent({
      request_id: input.request_id,
      event_type: "lifecycle.chain_state_reconciled",
      principal_type: existing.principal_type,
      principal_id: existing.principal_id,
      capability_key_id: existing.capability_key_id,
      namespace: input.namespace,
      name: input.name,
      version: input.version,
      data: { status: input.status, deployment_status: input.deployment_status, reason: input.reason },
    });
    return updated;
  }

  async recordCapabilityUsage(input: PublishAdmissionInput["capability_usage"]): Promise<void> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => this.recordCapabilityUsageRecord(input));
  }

  private recordCapabilityUsageRecord(input: PublishAdmissionInput["capability_usage"]): void {
    const existing = this.capabilities.get(input.key_id);
    if (existing) {
      this.capabilities.set(input.key_id, { ...existing, last_used_at: nowIso() });
    }
    this.appendAuditEventRecord({
      request_id: input.request_id,
      event_type: "capability.used",
      principal_type: input.principal_type,
      principal_id: input.principal_id,
      capability_key_id: input.key_id,
      ...(input.namespace ? { namespace: input.namespace } : {}),
      ...(input.name ? { name: input.name } : {}),
      ...(input.version ? { version: input.version } : {}),
      data: { action: input.action },
    });
  }

  async updatePackageVersionStatus(input: UpdatePackageVersionStatusInput): Promise<PackageVersionRecord> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", () => this.updatePackageVersionStatusRecord(input));
  }

  private async updatePackageVersionStatusRecord(input: UpdatePackageVersionStatusInput): Promise<PackageVersionRecord> {
    if (input.capability_usage) {
      this.checkPublisher(input.capability_usage, "availability", input.namespace, input.name, input.authorization_clock);
    }
    const key = `${input.namespace}/${input.name}@${input.version}`;
    const existing = this.packageVersions.get(key);
    if (!existing) {
      throw new ApiError(404, "artifact_release_not_found", "artifact release is not known to the registry");
    }
    this.assertProcessingIdempotency(input.idempotency);
    if (existing.availability_status === "quarantined" && !input.allow_quarantine_transition) {
      throw new ApiError(403, "quarantine_admin_required", "a quarantined release only accepts administrative transitions");
    }
    const updated: PackageVersionRecord = {
      ...existing,
      availability_status: input.status,
    };
    updated.status = deriveRegistryEntryStatus(updated, existing.status);
    this.packageVersions.set(key, updated);
    this.appendAuditEventRecord({
      request_id: input.request_id,
      event_type: input.audit_event_type ?? "admin.package_version.status_updated",
      principal_type: existing.principal_type,
      principal_id: existing.principal_id,
      capability_key_id: existing.capability_key_id,
      namespace: input.namespace,
      name: input.name,
      version: input.version,
      data: { admin_actor: input.admin_actor, status: input.status, reason: input.reason ?? null },
    });
    if (input.capability_usage) {
      this.recordCapabilityUsageRecord(input.capability_usage);
    }
    if (input.idempotency) {
      await this.completeIdempotencyKey(input.idempotency);
    }
    return updated;
  }

  async appendAuditEvent(event: AuditEventInput): Promise<void> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      this.appendAuditEventRecord(event);
    });
  }

  async appendPublicFailureAuditEvent(event: AuditEventInput, limit: number, windowSeconds: number): Promise<void> {
    const eventTypes = publicFailureAuditTypes(event);
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const now = Date.now();
      const cutoff = now - windowSeconds * 1000;
      if (this.auditEvents.filter((row) => eventTypes.includes(row.event_type) && Date.parse(row.created_at) > cutoff).length >= limit) {
        return;
      }
      const sourceCutoff = now - PUBLIC_AUTH_FAILURE_WINDOW_SECONDS * 1000;
      if (event.event_type === "auth.failure" && this.auditEvents.filter((row) => row.event_type === event.event_type
          && row.ip_hash === event.ip_hash && Date.parse(row.created_at) > sourceCutoff).length >= PUBLIC_AUTH_FAILURE_SOURCE_LIMIT) {
        return;
      }
      this.appendAuditEventRecord(event);
    });
  }

  private appendAuditEventRecord(event: AuditEventInput): void {
    this.auditEvents.push({
      id: `memory-audit-${this.auditEvents.length + 1}`,
      created_at: nowIso(),
      ...event,
    });
  }

  async listAuditEvents(input: ListAuditEventsInput): Promise<AuditEventRecord[]> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const before = input.before ? Date.parse(input.before) : Number.POSITIVE_INFINITY;
      return this.auditEvents
        .filter((event) => Date.parse(event.created_at) < before)
        .filter((event) => !input.event_type || event.event_type === input.event_type)
        .filter((event) => !input.principal_type || event.principal_type === input.principal_type)
        .filter((event) => !input.principal_id || event.principal_id === input.principal_id)
        .filter((event) => !input.namespace || event.namespace === input.namespace)
        .filter((event) => !input.name || event.name === input.name)
        .filter((event) => !input.version || event.version === input.version)
        .slice()
        .reverse()
        .slice(0, input.limit);
    });
  }

  async countRecentQuotaEvents(quotaKey: string, bucket: string, sinceIso: string): Promise<number> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const since = Date.parse(sinceIso);
      return this.quotaEvents.filter((event) => event.quotaKey === quotaKey && event.bucket === bucket && Date.parse(event.at) >= since).length;
    });
  }

  async recordQuotaEvent(quotaKey: string, bucket: string): Promise<void> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      this.quotaEvents.push({ quotaKey, bucket, at: nowIso() });
    });
  }

  async tryConsumeQuota(quotaKey: string, bucket: string, limit: number, windowSeconds: number): Promise<boolean> {
    // Session completion can roll back quota events. Join its lock, then keep
    // count and publication synchronous within the admitted operation.
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const at = nowIso();
      const since = Date.parse(at) - windowSeconds * 1000;
      const allowed = this.quotaEvents.filter((event) => event.quotaKey === quotaKey
        && event.bucket === bucket && Date.parse(event.at) >= since).length < limit;
      if (allowed) {
        this.quotaEvents.push({ quotaKey, bucket, at });
      }
      return allowed;
    });
  }

  async consumeNonce(input: {
    nonce_key: string;
    protocol: string;
    action: string;
    nonce: string;
    request_id: string;
    expires_at: string;
    principal_type?: string;
    principal_id?: string;
    capability_key_id?: string;
  }): Promise<boolean> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", () => this.consumeNonceRecord(input));
  }

  private async consumeNonceRecord(input: {
    nonce_key: string;
    protocol: string;
    action: string;
    nonce: string;
    request_id: string;
    expires_at: string;
    principal_type?: string;
    principal_id?: string;
    capability_key_id?: string;
  }): Promise<boolean> {
    if (this.usedNonces.has(input.nonce_key)) {
      return false;
    }
    const record = {
      protocol: input.protocol,
      action: input.action,
      nonce: input.nonce,
      request_id: input.request_id,
      expires_at: input.expires_at,
      created_at: nowIso(),
      ...(input.principal_type ? { principal_type: input.principal_type } : {}),
      ...(input.principal_id ? { principal_id: input.principal_id } : {}),
      ...(input.capability_key_id ? { capability_key_id: input.capability_key_id } : {}),
    };
    this.usedNonces.set(input.nonce_key, record);
    return true;
  }

  async releaseNonce(input: { nonce_key: string; request_id: string }): Promise<void> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const existing = this.usedNonces.get(input.nonce_key);
      if (existing?.request_id === input.request_id) {
        this.usedNonces.delete(input.nonce_key);
      }
    });
  }

  async reserveIdempotencyKey(input: {
    key: string;
    request_hash: string;
    request_id: string;
    expires_at: string;
  }): Promise<IdempotencyReservation> {
    const existing = this.idempotencyKeys.get(input.key);
    if (existing) {
      if (existing.request_hash !== input.request_hash) {
        return { state: "conflict", record: existing };
      }
      if (existing.status === "completed") {
        return { state: "completed", record: existing };
      }
      return { state: "in_progress", record: existing };
    }
    const record: IdempotencyRecord = {
      key: input.key,
      request_hash: input.request_hash,
      request_id: input.request_id,
      status: "processing",
      expires_at: input.expires_at,
      created_at: nowIso(),
      completed_at: null,
    };
    this.idempotencyKeys.set(input.key, record);
    return { state: "reserved", record };
  }

  async getIdempotencyKey(key: string): Promise<IdempotencyRecord | null> {
    return this.idempotencyKeys.get(key) ?? null;
  }

  async completeIdempotencyKey(input: {
    key: string;
    request_hash: string;
    response_status: number;
    response_body: Record<string, unknown>;
  }): Promise<IdempotencyRecord> {
    const existing = this.idempotencyKeys.get(input.key);
    if (!existing || existing.status !== "processing" || existing.request_hash !== input.request_hash) {
      throw new ApiError(409, "idempotency_key_conflict", "idempotency key is reserved for another request");
    }
    const completed: IdempotencyRecord = {
      ...existing,
      status: "completed",
      response_status: input.response_status,
      response_body: input.response_body,
      completed_at: nowIso(),
    };
    this.idempotencyKeys.set(input.key, completed);
    return completed;
  }

  async releaseProcessingIdempotencyKey(input: {
    key: string;
    request_hash: string;
  }): Promise<void> {
    const existing = this.idempotencyKeys.get(input.key);
    if (existing?.status === "processing" && existing.request_hash === input.request_hash) {
      this.idempotencyKeys.delete(input.key);
    }
  }

  async cleanupExpiredState(input: {
    now_iso: string;
    quota_events_before_iso: string;
  }): Promise<MaintenanceResult> {
    return this.withAuthorisationSessionCompletionLock("authorisation-store", async () => {
      const now = Date.parse(input.now_iso);
      const quotaCutoff = Date.parse(input.quota_events_before_iso);
      let usedNoncesDeleted = 0;
      let idempotencyKeysDeleted = 0;
      let packageVersionsExpired = 0;
      let authorisationSessionsDeleted = 0;

      for (const [key, record] of this.usedNonces.entries()) {
        if (Date.parse(record.expires_at) < now) {
          this.usedNonces.delete(key);
          usedNoncesDeleted += 1;
        }
      }
      for (const [key, record] of this.idempotencyKeys.entries()) {
        if (Date.parse(record.expires_at) < now) {
          this.idempotencyKeys.delete(key);
          idempotencyKeysDeleted += 1;
        }
      }
      for (const [key, record] of this.authorisationSessions.entries()) {
        const terminalRetentionDeadline = Date.parse(record.completed_at ?? record.updated_at)
          + AUTHORISATION_SESSION_TERMINAL_RETENTION_HOURS * 60 * 60 * 1000;
        const shouldDelete = record.status === "pending"
          ? Date.parse(record.expires_at) < now
          : terminalRetentionDeadline < now;
        if (shouldDelete) {
          this.authorisationSessions.delete(key);
          authorisationSessionsDeleted += 1;
        }
      }
      const quotaBefore = this.quotaEvents.length;
      this.quotaEvents = this.quotaEvents.filter((event) => Date.parse(event.at) >= quotaCutoff);
      const auditBefore = this.auditEvents.length;
      const auditCutoff = now - PUBLIC_FAILURE_AUDIT_RETENTION_DAYS * 24 * 60 * 60 * 1_000;
      this.auditEvents = this.auditEvents.filter((event) =>
        !PUBLIC_FAILURE_AUDIT_EVENTS.includes(event.event_type) || Date.parse(event.created_at) >= auditCutoff);

      for (const [key, record] of this.packageVersions.entries()) {
        if (record.expires_at && Date.parse(record.expires_at) <= now && !record.expired_at) {
          this.packageVersions.set(key, { ...record, expired_at: input.now_iso });
          packageVersionsExpired += 1;
        }
      }
      const staticObjects = [...this.packageVersions.values()]
        .filter((record) => record.expires_at && Date.parse(record.expires_at) <= now && !record.static_purged_at)
        .map((record) => ({
          key: sandboxStaticObjectKey(record.namespace, record.name, record.version),
          namespace: record.namespace,
          name: record.name,
          version: record.version,
        }));
      const sourceObjects = [...new Set(
        [...this.packageVersions.values()]
          .filter((record) => record.purge_after && Date.parse(record.purge_after) <= now && !record.source_purged_at)
          .map((record) => record.snapshot_hash),
      )]
        .filter((snapshotHash) => [...this.packageVersions.values()]
          .filter((record) => record.snapshot_hash === snapshotHash)
          .every((record) => !!record.purge_after && Date.parse(record.purge_after) <= now))
        .flatMap((snapshotHash) => {
          const snapshot = this.snapshots.get(snapshotHash);
          return snapshot ? [{ key: snapshot.r2_key, snapshot_hash: snapshotHash }] : [];
        });

      return {
        used_nonces_deleted: usedNoncesDeleted,
        idempotency_keys_deleted: idempotencyKeysDeleted,
        quota_events_deleted: quotaBefore - this.quotaEvents.length,
        public_failure_audit_events_deleted: auditBefore - this.auditEvents.length,
        package_versions_expired: packageVersionsExpired,
        authorisation_sessions_deleted: authorisationSessionsDeleted,
        static_objects: staticObjects,
        source_objects: sourceObjects,
      };
    });
  }

  async markSandboxObjectsPurged(input: {
    static_objects: SandboxObjectCandidate[];
    source_objects: SandboxObjectCandidate[];
    purged_at: string;
  }): Promise<void> {
    for (const candidate of input.static_objects) {
      if (!candidate.namespace || !candidate.name || !candidate.version) continue;
      const key = `${candidate.namespace}/${candidate.name}@${candidate.version}`;
      const record = this.packageVersions.get(key);
      if (record) this.packageVersions.set(key, { ...record, static_purged_at: input.purged_at });
    }
    const snapshots = new Set(input.source_objects.map((candidate) => candidate.snapshot_hash).filter(Boolean));
    for (const [key, record] of this.packageVersions.entries()) {
      if (snapshots.has(record.snapshot_hash)) {
        this.packageVersions.set(key, { ...record, source_purged_at: input.purged_at });
      }
    }
  }

  async claimVerificationJob(input: {
    worker_id: string;
    lease_seconds: number;
    now_iso: string;
  }): Promise<VerificationJobRecord | null> {
    const now = Date.parse(input.now_iso);
    const candidate = [...this.verificationJobs.values()]
      .filter((job) => {
        if ((job.status === "queued" || job.status === "retry_wait") && Date.parse(job.available_at) <= now) return true;
        if ((job.status === "running" || job.status === "publishing") && job.lease_expires_at) {
          return Date.parse(job.lease_expires_at) <= now;
        }
        return false;
      })
      .sort((left, right) => left.available_at.localeCompare(right.available_at) || left.created_at.localeCompare(right.created_at))[0];
    if (!candidate) return null;

    const hasEvidence = !!candidate.evidence_hash && !!candidate.evidence;
    const claimed: VerificationJobRecord = {
      ...candidate,
      status: hasEvidence ? "publishing" : "running",
      attempt_count: candidate.attempt_count + 1,
      lease_owner: input.worker_id,
      lease_expires_at: new Date(now + input.lease_seconds * 1_000).toISOString(),
      started_at: candidate.started_at ?? input.now_iso,
      updated_at: input.now_iso,
    };
    this.verificationJobs.set(claimed.id, claimed);
    return claimed;
  }

  async promoteVerifiedBuildForJob(input: {
    job_id: string;
    worker_id: string;
    evidence_hash: string;
    evidence: Record<string, unknown>;
    request_id: string;
    admin_actor: string;
  }): Promise<{ job: VerificationJobRecord; version: PackageVersionRecord; evidence: PackageEvidenceRecord }> {
    const job = this.requireOwnedVerificationJob(input.job_id, input.worker_id, "running");
    const promoted = await this.promotePackageVersion({
      namespace: job.namespace,
      name: job.name,
      version: job.version,
      kind: "verified_build",
      evidence_hash: input.evidence_hash,
      evidence: input.evidence,
      request_id: input.request_id,
      admin_actor: input.admin_actor,
    });
    const updated: VerificationJobRecord = {
      ...job,
      status: "publishing",
      evidence_hash: input.evidence_hash,
      evidence: input.evidence,
      updated_at: nowIso(),
    };
    this.verificationJobs.set(job.id, updated);
    return { job: updated, ...promoted };
  }

  async completeVerificationJob(input: { job_id: string; worker_id: string }): Promise<VerificationJobRecord> {
    const job = this.requireOwnedVerificationJob(input.job_id, input.worker_id, "publishing");
    const completedAt = nowIso();
    const completed: VerificationJobRecord = {
      ...job,
      status: "succeeded",
      lease_owner: null,
      lease_expires_at: null,
      completed_at: completedAt,
      updated_at: completedAt,
      last_error_code: null,
      last_error_message: null,
    };
    this.verificationJobs.set(job.id, completed);
    await this.appendAuditEvent({
      request_id: `verification:${job.id}`,
      event_type: "verification.succeeded",
      namespace: job.namespace,
      name: job.name,
      version: job.version,
      data: { job_id: job.id, attempt_count: job.attempt_count, evidence_hash: job.evidence_hash },
    });
    return completed;
  }

  async requestStaticSync(input: { namespace: string; name: string; version: string; error_message: string }): Promise<void> {
    const job = [...this.verificationJobs.values()].find((candidate) =>
      candidate.namespace === input.namespace && candidate.name === input.name && candidate.version === input.version
    );
    if (!job) return;
    if (job.status === "running" || job.status === "publishing") return;
    const requestedAt = nowIso();
    this.verificationJobs.set(job.id, {
      ...job,
      status: "retry_wait",
      lease_owner: null,
      lease_expires_at: null,
      available_at: requestedAt,
      completed_at: null,
      last_error_code: "static_registry_sync_deferred",
      last_error_message: input.error_message,
      updated_at: requestedAt,
    });
  }

  async failVerificationJob(input: {
    job_id: string;
    worker_id: string;
    error_code: string;
    error_message: string;
    retryable: boolean;
    retry_after_seconds: number;
    request_id: string;
  }): Promise<VerificationJobRecord> {
    const job = this.requireOwnedVerificationJob(input.job_id, input.worker_id);
    const retry = input.retryable && job.attempt_count < job.max_attempts;
    const now = new Date();
    const failed: VerificationJobRecord = {
      ...job,
      status: retry ? "retry_wait" : "dead_letter",
      available_at: new Date(now.getTime() + (retry ? input.retry_after_seconds : 0) * 1_000).toISOString(),
      lease_owner: null,
      lease_expires_at: null,
      last_error_code: input.error_code,
      last_error_message: input.error_message,
      updated_at: now.toISOString(),
    };
    this.verificationJobs.set(job.id, failed);
    await this.appendAuditEvent({
      request_id: input.request_id,
      event_type: retry ? "verification.retry_scheduled" : "verification.dead_lettered",
      namespace: job.namespace,
      name: job.name,
      version: job.version,
      data: {
        job_id: job.id,
        attempt_count: job.attempt_count,
        error_code: input.error_code,
        retry_after_seconds: retry ? input.retry_after_seconds : null,
      },
    });
    return failed;
  }

  async retryVerificationJob(input: {
    job_id: string;
    request_id: string;
    admin_actor: string;
  }): Promise<VerificationJobRecord> {
    return this.withAuthorisationSessionCompletionLock("verification-snapshots", () => this.retryVerificationJobRecord(input));
  }

  private async retryVerificationJobRecord(input: Parameters<RegistryStore["retryVerificationJob"]>[0]): Promise<VerificationJobRecord> {
    const job = this.verificationJobs.get(input.job_id);
    if (!job) throw new ApiError(404, "verification_job_not_found", "verification job was not found");
    if (job.status !== "dead_letter") {
      throw new ApiError(409, "verification_job_not_dead_letter", "only dead-letter verification jobs can be retried manually");
    }
    const version = this.packageVersions.get(`${job.namespace}/${job.name}@${job.version}`);
    if (this.purgedSnapshots.has(job.snapshot_hash) || version?.source_purged_at) {
      throw new ApiError(409, "verification_snapshot_purged", "purged rejected uploads cannot be retried; publish a corrected release");
    }
    const now = nowIso();
    const retried: VerificationJobRecord = {
      ...job,
      status: "queued",
      attempt_count: 0,
      available_at: now,
      lease_owner: null,
      lease_expires_at: null,
      last_error_code: null,
      last_error_message: null,
      updated_at: now,
    };
    this.verificationJobs.set(job.id, retried);
    await this.appendAuditEvent({
      request_id: input.request_id,
      event_type: "verification.requeued",
      namespace: job.namespace,
      name: job.name,
      version: job.version,
      data: { job_id: job.id, admin_actor: input.admin_actor },
    });
    return retried;
  }

  async getVerificationQueueMetrics(): Promise<VerificationQueueMetrics> {
    const counts: Record<VerificationJobStatus, number> = {
      queued: 0,
      running: 0,
      publishing: 0,
      retry_wait: 0,
      succeeded: 0,
      dead_letter: 0,
    };
    let oldestAvailable: string | undefined;
    let oldestDeadLetter: string | undefined;
    for (const job of this.verificationJobs.values()) {
      counts[job.status] += 1;
      if ((job.status === "queued" || job.status === "retry_wait") && (!oldestAvailable || job.available_at < oldestAvailable)) {
        oldestAvailable = job.available_at;
      }
      if (job.status === "dead_letter" && (!oldestDeadLetter || job.updated_at < oldestDeadLetter)) {
        oldestDeadLetter = job.updated_at;
      }
    }
    return {
      counts,
      oldest_available_at: oldestAvailable ?? null,
      oldest_dead_letter_at: oldestDeadLetter ?? null,
    };
  }

  private enqueueVerificationJob(version: PackageVersionRecord, snapshot: SnapshotRecord): void {
    const existing = [...this.verificationJobs.values()].find(
      (job) => job.namespace === version.namespace && job.name === version.name && job.version === version.version,
    );
    if (existing) return;
    const createdAt = nowIso();
    const job: VerificationJobRecord = {
      id: crypto.randomUUID(),
      namespace: version.namespace,
      name: version.name,
      version: version.version,
      status: "queued",
      attempt_count: 0,
      max_attempts: 3,
      available_at: createdAt,
      created_at: createdAt,
      updated_at: createdAt,
      source_hash: version.source_hash,
      manifest_hash: version.manifest_hash,
      artifact: version.artifact,
      ...(version.compatibility_profile_hash ? { compatibility_profile_hash: version.compatibility_profile_hash } : {}),
      snapshot_hash: snapshot.snapshot_hash,
      snapshot_object_key: snapshot.r2_key,
      snapshot_size_bytes: snapshot.size_bytes,
      snapshot_content_type: snapshot.content_type,
    };
    this.verificationJobs.set(job.id, job);
  }

  private requireOwnedVerificationJob(
    jobId: string,
    workerId: string,
    requiredStatus?: "running" | "publishing",
  ): VerificationJobRecord {
    const job = this.verificationJobs.get(jobId);
    if (!job) throw new ApiError(404, "verification_job_not_found", "verification job was not found");
    if (job.lease_owner !== workerId || !job.lease_expires_at || Date.parse(job.lease_expires_at) <= Date.now()) {
      throw new ApiError(409, "verification_job_lease_lost", "verification job lease is no longer owned by this worker");
    }
    if (requiredStatus ? job.status !== requiredStatus : job.status !== "running" && job.status !== "publishing") {
      throw new ApiError(409, "verification_job_state_conflict", "verification job is not in an active worker state");
    }
    return job;
  }

  private assertProcessingIdempotency(input: PublishAdmissionInput["idempotency"]): void {
    if (!input) return;
    const reservation = this.idempotencyKeys.get(input.key);
    if (reservation?.status !== "processing" || reservation.request_hash !== input.request_hash) {
      throw new ApiError(409, "idempotency_key_conflict", "idempotency key is reserved for another request");
    }
  }

  private reservedNamespaceFor(namespace: string): ReservedNamespaceRecord | undefined {
    for (const record of this.reservedNamespaces.values()) {
      if (record.match_type === "prefix" && namespace.startsWith(record.namespace)) {
        return record;
      }
      if ((record.match_type === "exact" || record.match_type === "typosquat") && namespace === record.namespace) {
        return record;
      }
    }
    return undefined;
  }
}

export function assertPromotionTransition(current: PackageVersionRecord, next: PackageEvidenceKind): void {
  if (current.source_purged_at) {
    throw new ApiError(409, "verification_snapshot_purged", "purged source cannot receive verification evidence");
  }
  let allowed = false;
  if (next === "verified_build") {
    allowed = true;
  } else if (next === "reproduced_build") {
    allowed = current.verification_status !== "pending" && current.verification_status !== "rejected";
  } else if (next === "deployed") {
    allowed = current.deployment_status !== "not_applicable"
      && ["hash_bound", "verified", "evidence_required"].includes(current.verification_status)
      && (!packageVersionRequiresReproduction(current) || current.verification_status === "verified");
  } else if (next === "on_chain_committed") {
    allowed = current.deployment_status === "deployed" || current.deployment_status === "chain_verified";
  }
  if (!allowed) {
    throw new ApiError(
      409,
      "invalid_evidence_transition",
      `cannot accept '${next}' evidence for verification='${current.verification_status}', deployment='${current.deployment_status}', availability='${current.availability_status}'`,
    );
  }
}

export function deriveRegistryEntryStatus(
  version: Pick<PackageVersionRecord, "verification_status" | "deployment_status" | "availability_status" | "current_commitment_evidence_hash">,
  pendingStatus: RegistryEntryStatus = "source_published",
): RegistryEntryStatus {
  if (version.availability_status !== "active") return version.availability_status;
  if (version.current_commitment_evidence_hash) return "on_chain_committed";
  if (version.deployment_status === "deployed" || version.deployment_status === "chain_verified") return "deployed";
  if (["hash_bound", "verified", "evidence_required"].includes(version.verification_status)) return "verified_build";
  return pendingStatus === "indexed_pending" ? "indexed_pending" : "source_published";
}

function verificationStatusForAcceptedEvidence(
  current: VerificationStatus,
  kind: PackageEvidenceKind,
  evidence: Record<string, unknown>,
): VerificationStatus {
  if (kind === "reproduced_build") return "verified";
  if (kind !== "verified_build") return current;
  switch (evidence["verification_level"]) {
    case "compiled":
    case "structurally_verified":
      return "verified";
    case "hash_bound":
      return "hash_bound";
    case "evidence_required":
      return "evidence_required";
    default:
      throw new ApiError(500, "invalid_verification_level", "accepted build evidence has no recognised verification level");
  }
}

export function packageVersionRequiresReproduction(version: PackageVersionRecord): boolean {
  if (version.artifact.profile === "reproducible_build") return true;
  const release = version.registry_entry.versions.find((entry) => entry.version === version.version);
  const contract = release?.profile_contract;
  if (!contract || typeof contract !== "object" || Array.isArray(contract)) return false;
  const build = (contract as Record<string, unknown>)["build"];
  return Boolean(build && typeof build === "object" && !Array.isArray(build) && (build as Record<string, unknown>)["reproducible"] === true);
}

async function hashForMemory(value: unknown): Promise<string> {
  const { sha256Hex } = await import("./domain");
  return sha256Hex(canonicalJson(value));
}
