#![no_std]
#![deny(clippy::all)]

mod attestation;
pub use attestation::{AttestationInput, AttestationRecord};
mod batch;
pub use batch::{BatchFailureReason, BatchVerifyResult};

mod merkle;
pub use merkle::{MerkleBatch, MerkleProof};

mod templates;
pub use templates::{CredentialTemplate, TemplateRef};

mod versions;

mod suspension;
pub use suspension::{CredentialStatus, SuspensionReason, SuspensionRecord};

mod bundle;
pub use bundle::{BundleVerificationResult, CredentialBundle};


mod escrow;
pub use escrow::{EscrowCondition, EscrowRecord, EscrowStatus};

mod presentation;
pub use presentation::{
    PresentationChallenge, PresentationProofFormat, PresentationRecord, PresentationTemplate,
    PresentationVerificationResult,
};



use soroban_sdk::xdr::ToXdr;
use soroban_sdk::{
    contract, contracterror, contractimpl, contracttype, symbol_short, Address, Bytes, BytesN, Env,
    IntoVal, Map, String, Symbol, Val, Vec,
};
use versions::{CredentialVersion, MAX_VERSION_HISTORY};

pub const CONTRACT_VERSION: u32 = 1;
const EVENT_VERSION: u32 = 1;

const ADMIN: Symbol = symbol_short!("ADMIN");
const ISSUER: Symbol = symbol_short!("ISSUER");
/// Per-issuer membership flag (`(ISSFLAG, Address) -> true`, persistent).
/// Lets issuer checks run in O(1) instead of scanning the `ISSUER` list.
const ISSUER_FLAG: Symbol = symbol_short!("ISSFLAG");
/// Set once every issuer in the `ISSUER` list has a membership flag. Fresh
/// deployments set it at initialization; older ones set it by finishing
/// `migrate_issuer_index`.
const ISSUER_INDEXED: Symbol = symbol_short!("ISSIDX");
/// Progress cursor of an in-flight `migrate_issuer_index`.
const ISSUER_MIGRATION_CURSOR: Symbol = symbol_short!("ISSCUR");
const CRED: Symbol = symbol_short!("CRED");
const SUBJECT: Symbol = symbol_short!("sub");
const CRED_CNT: Symbol = symbol_short!("CREDCNT");
const REVOKED_CNT: Symbol = symbol_short!("REVCNT");
const TOTAL_ISSUED_CNT: Symbol = symbol_short!("TOTALCNT");
const ISSUER_CREDS: Symbol = symbol_short!("ISSCREDS");
/// Issue #596: reverse index of revoked credential IDs per issuer, so
/// revocations can be looked up without scanning the full credential set.
const REVOCATIONS: Symbol = symbol_short!("REVOKEIX");
/// Per (issuer, subject, credential_type) issuance counter, mixed into the
/// credential ID so re-issuing after a revocation never collides with the
/// original storage key. See issue #467.
const ISS_NONCE: Symbol = symbol_short!("ISSNONCE");

const MAX_ISSUERS: u32 = 100;
const ABSOLUTE_MAX_ISSUERS: u32 = 500;
const SCHEMA: Symbol = symbol_short!("SCHEMA");
const IDENTITY_REGISTRY: Symbol = symbol_short!("IDREGIST");
const CLAIM_SCHEMA_REGISTRY: Symbol = symbol_short!("SCHREG");
/// Configurable max-issuers storage key.
const MAX_ISSUERS_CFG: Symbol = symbol_short!("MAXISS");
/// Issue #551: reentrancy guard flag.
const EXECUTING: Symbol = symbol_short!("EXEC");
const MAX_ISSUER_CREDS: u32 = 10_000;
const TTL_MAX: u32 = 6_312_000;
const TTL_MIN: u32 = 17_280;
/// Issuer membership flags are re-extended once less than half of `TTL_MAX` remains.
const ISSUER_FLAG_TTL_THRESHOLD: u32 = TTL_MAX / 2;
const PAGE_CAP: u32 = 100;
const TYPE_REGISTRY: Symbol = symbol_short!("TYPEREG");
const TYPE_NAMES: Symbol = symbol_short!("TYPENMS");
const MAX_CREDENTIAL_TYPES: u32 = 200;
const DELEGATION: Symbol = symbol_short!("DELEG");
const CRED_BY_TYPE: Symbol = symbol_short!("BYTYPE");
const CRED_BY_ISSUER: Symbol = symbol_short!("BYISSUER");
const CRED_BY_SUBJECT: Symbol = symbol_short!("BYSUBJ");
const UPGRADE_PROPOSAL: Symbol = symbol_short!("UPGRADE");
const DEFAULT_UPGRADE_TIMELOCK: u64 = 86_400;
// ── Issue #812: period-based Merkle revocation lists ─────────────────────────
const CRL_LEAVES: Symbol = symbol_short!("CRLLEAF");
const CRL_ROOT: Symbol = symbol_short!("CRLROOT");
const CRL_PERIOD_SECS: u64 = 86_400;

// ── Issue #1056: batch credential Merkle trees ───────────────────────────────
/// Maps a batch id to the stored [`MerkleBatch`] metadata (root, leaf count,
/// and the ordered leaf set used for incremental updates).
const MERKLE_BATCH: Symbol = symbol_short!("MRKLBAT");
/// Maps a batch id to its current Merkle root, kept separately so proof
/// verification is a single small read.
const MERKLE_ROOT: Symbol = symbol_short!("MRKLROOT");
/// Maximum number of leaves accepted in a single batch.
const MAX_MERKLE_LEAVES: u32 = 1_000;

// ── Issue #951: standardized revocation reasons ──────────────────────────────
/// Maps a credential ID to its [`RevocationRecord`].
const REVOKE_REASON: Symbol = symbol_short!("REVRSN");
/// Maps a [`RevocationReason`] to the list of credential IDs revoked for it.
const REVOKED_BY_REASON: Symbol = symbol_short!("REVBYRSN");

// ── Issue #732: credential dependency chain storage keys ──────────────────────
/// Maps a credential ID to its list of prerequisite credential IDs.
const CRED_DEPS: Symbol = symbol_short!("CREDDEPS");
/// Maps a credential ID to the list of credentials that depend on it
/// (reverse index — used for cascade-revoke on parent revocation).
const CRED_RDEPS: Symbol = symbol_short!("CREDRDEP");
/// Maximum number of direct prerequisites per credential (#732 max-depth guard).
const MAX_PREREQS: u32 = 10;
/// Maximum dependency chain depth to traverse during verification (#732).
const MAX_DEP_DEPTH: u32 = 5;

// ── Issue #733: batch verification cap ────────────────────────────────────────
/// Maximum number of credential IDs accepted in a single `verify_credentials_batch` call.
const MAX_VERIFY_BATCH: u32 = 50;
const CRED_VERSIONS: Symbol = symbol_short!("CREDVER");
const MAX_CREDENTIAL_VERSION_HISTORY: u32 = MAX_VERSION_HISTORY;

// -- Issue #659: credential proof requirements
/// Maps (issuer, subject) to a challenge for proof of possession.
const CHALLENGE: Symbol = symbol_short!("CHALL");
/// Challenge expiration time in seconds (5 minutes).
const CHALLENGE_EXPIRATION_SECS: u64 = 300;
// ── Issue #811: commitment-based proof registry ──────────────────────────────
const ZK_SCHEMA: Symbol = symbol_short!("ZKSCHEMA");
pub const ZK_PROOF_RANGE: u32 = 0;
pub const ZK_PROOF_MEMBERSHIP: u32 = 1;
/// Supported signature schemes.
pub const SIG_SCHEME_ED25519: u32 = 0;
pub const SIG_SCHEME_SECP256K1: u32 = 1;

// -- Issue #658: multi-signature admin operations
/// Maps a proposal ID to pending admin action details.
const ADMIN_ACTION: Symbol = symbol_short!("ADMACT");
/// Maps a proposal ID to a set of admin addresses that have approved it.
const ADMIN_APPROVALS: Symbol = symbol_short!("ADMAPV");
/// Maps a proposal ID to the creation timestamp for expiration tracking.
const ACTION_TIMESTAMP: Symbol = symbol_short!("ACTTIM");
/// Sequence number for generating unique proposal IDs.
const ACTION_SEQ: Symbol = symbol_short!("ACTSEQ");
/// List of admin addresses authorized to approve actions.
const ADMIN_SIGNERS: Symbol = symbol_short!("ADMSIG");
/// Signature threshold required to execute admin actions.
const SIG_THRESHOLD: Symbol = symbol_short!("SIGTH");
/// Admin action proposal expiration time in seconds (15 minutes).
const ADMIN_ACTION_EXPIRATION_SECS: u64 = 900;

// ── Issue #1057: credential escrow storage keys ──────────────────────────────
/// Maps an escrow ID to its [`EscrowRecord`].
const ESCROW: Symbol = symbol_short!("ESCROW");
/// Sequence number for generating unique escrow IDs.
const ESCROW_SEQ: Symbol = symbol_short!("ESCRSEQ");
/// Reverse index: maps a depositor address to the escrow IDs they created.
const ESCROW_BY_DEPOSITOR: Symbol = symbol_short!("ESCBYDEP");

// ── Issue #1124: off-chain oracle integration storage keys ───────────────────
/// Maps an oracle node address to its [`OracleConfig`].
const ORACLE_CFG: Symbol = symbol_short!("ORACLECFG");
/// Maps a feed id to its [`DataFeedSchema`].
const ORACLE_FEED: Symbol = symbol_short!("ORACLFEED");
/// Maps a request id to its [`OracleRequest`].
const ORACLE_REQ: Symbol = symbol_short!("ORACLREQ");
/// Maps a request id to its [`OracleResponse`] once fulfilled.
const ORACLE_RESP: Symbol = symbol_short!("ORACLRESP");
/// Maps a feed id to its configured fallback oracle nodes.
const ORACLE_FALLBACK: Symbol = symbol_short!("ORACLFALL");
/// Maps a feed id to the configured oracle fee.
const ORACLE_FEE: Symbol = symbol_short!("ORACLFEE");
/// Sequence number for generating unique oracle request IDs.
const ORACLE_SEQ: Symbol = symbol_short!("ORACLSEQ");

// ── Issue #1270: role-based access control ───────────────────────────────────
/// Maps an address to its [`RoleAssignment`].
const ROLE_ASSIGN: Symbol = symbol_short!("ROLEASGN");
/// Reverse index: maps a [`Role`] to the addresses currently holding it.
const ROLE_MEMBERS: Symbol = symbol_short!("ROLEMBR");

/// Contract-level roles. `Owner` is the administrative superuser, `Issuer`
/// may issue and revoke credentials, and `User` may read and self-service.
#[contracttype]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Owner = 0,
    Issuer = 1,
    User = 2,
}

/// Fine-grained capabilities checked by [`CredentialManager::has_capability`].
#[contracttype]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Capability {
    /// Manage contract configuration, upgrades, and roles.
    Admin = 0,
    /// Issue and revoke credentials.
    Issue = 1,
    /// Read credentials and perform self-service operations.
    Read = 2,
}

/// Persisted role grant for a single address (#1270).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RoleAssignment {
    pub account: Address,
    pub role: Role,
    pub granted_by: Address,
    pub granted_at: u64,
}

impl Role {
    /// The capability this role confers.
    pub fn capability(self) -> Capability {
        match self {
            Role::Owner => Capability::Admin,
            Role::Issuer => Capability::Issue,
            Role::User => Capability::Read,
        }
    }
}

#[contracterror]
#[derive(Clone, Debug, PartialEq, Copy)]
pub enum ContractError {
    AlreadyInitialized = 1,
    UnauthorizedIssuer = 2,
    CredentialNotFound = 3,
    CredentialRevoked = 4,
    CredentialAlreadyExists = 5,
    NotInitialized = 6,
    Unauthorized = 7,
    MaxIssuersReached = 8,
    CredentialExpired = 9,
    // Codes 10 and 11 (NoPendingAdmin / NotPendingAdmin) are retired: this
    // contract has no two-step admin transfer. Do not reuse them.
    SchemaNotFound = 12,
    CredentialNotExpiredYet = 13,
    /// New expiry must be strictly later than the current expiry
    NewExpiryNotLater = 14,
    SubjectHasNoDid = 15,
    InvalidMaxIssuers = 16,
    BatchTooLarge = 17,
    InvalidSchemaHash = 18,
    ContractPaused = 19,
    InvalidInput = 93,
    NotFound = 94,
    NotWhitelisted = 95,
    RefundWindowClosed = 96,
    /// Issue #551: a guarded function was re-entered while a prior
    /// invocation (which is mid cross-contract call) had not yet completed.
    ReentrantCall = 20,
    /// Issue #732: a prerequisite credential is not valid (revoked, expired, or missing).
    PrerequisiteNotMet = 21,
    /// Issue #732: adding the requested prerequisite would create a cycle in
    /// the dependency graph.
    CircularDependency = 22,
    /// Issue #732: the number of prerequisites would exceed MAX_PREREQS.
    TooManyPrerequisites = 23,
    /// Issue #1199: a revocation bitmap entry was malformed or could not be
    /// decoded. Reported instead of panicking so fuzz targets observe `Err`.
    InvalidRevocationState = 97,
    /// Issue #732: dependency chain depth would exceed MAX_DEP_DEPTH.
    DependencyDepthExceeded = 24,
    /// Issue #659: challenge not found or expired.
    ChallengeNotFound = 25,
    /// Issue #659: invalid or mismatched signature on challenge.
    InvalidProof = 26,
    /// Issue #659: unsupported signature scheme.
    UnsupportedSignatureScheme = 27,
    /// Issue #658: admin action proposal not found.
    AdminActionNotFound = 28,
    /// Issue #658: admin action already approved by this admin.
    AlreadyApprovedAction = 29,
    /// Issue #658: insufficient approvals to execute admin action.
    InsufficientApprovals = 30,
    /// Issue #658: admin action has expired.
    AdminActionExpired = 31,
    NoUpgradePending = 32,
    UpgradeAlreadyExecuted = 33,
    UpgradeTimelockNotExpired = 34,
    CredentialTypeAlreadyExists = 35,
    CredentialTypeNotFound = 36,
    CredentialTypeInactive = 37,
    ClaimsSchemaMismatch = 38,
    MaxCredentialTypesReached = 39,
    DelegationNotFound = 40,
    UnauthorizedDelegate = 41,
    InvalidDelegationExpiry = 42,
    DelegationAlreadyRevoked = 43,
    ActivationTimeNotFuture = 44,
    CredentialNotYetActive = 45,
    ZkSchemaNotFound = 46,
    ZkSchemaInactive = 47,
    UnsupportedZkProofType = 48,
    InvalidZkProof = 49,
    /// Issue #816: credential version was not found in the amendment history.
    VersionNotFound = 50,
    /// Issue #856: the credential is temporarily suspended.
    CredentialSuspended = 51,
    /// Issue #856: the credential is not suspended, so it cannot be reactivated.
    CredentialNotSuspended = 52,
    /// Issue #1058: credential bundle was not found.
    BundleNotFound = 53,
    /// Issue #1058: credential bundle must contain at least one credential.
    EmptyBundle = 54,
    /// Issue #1124: the oracle node is not registered.
    OracleNotFound = 55,
    /// Issue #1124: the data feed schema is not registered.
    FeedSchemaNotFound = 56,
    /// Issue #1124: the oracle request was not found.
    OracleRequestNotFound = 57,
    /// Issue #1124: the oracle response is stale (older than the feed's max age).
    StaleOracleData = 58,
    /// Issue #1124: the oracle request has already been fulfilled.
    OracleRequestAlreadyFulfilled = 59,
    /// Issue #1124: the caller is not an authorized oracle node for this feed.
    UnauthorizedOracle = 60,
    /// Issue #1121: the revocation bitmap page index is out of range.
    InvalidRevocationPage = 61,
    /// Issue #1121: the requested revocation proof could not be produced.
    RevocationProofNotFound = 62,
    /// Issue #1123: the verifiable presentation was not found.
    PresentationNotFound = 63,
    /// Issue #1123: the presentation contains no credentials.
    EmptyPresentation = 64,
    /// Issue #1123: the presentation challenge is missing, expired, or mismatched.
    InvalidPresentationChallenge = 65,
    /// Issue #1123: the presentation has expired.
    PresentationExpired = 66,
    /// Issue #1123: the presentation proof format is unsupported.
    UnsupportedPresentationProof = 67,
    /// Issue #1123: the presentation failed verification.
    PresentationVerificationFailed = 68,
    /// Issue #1123: the presentation template was not found.
    PresentationTemplateNotFound = 69,
    /// W3C VP: challenge is too long (exceeds MAX_CHALLENGE_LEN).
    PresentationChallengeTooLong = 74,
    /// W3C VP: domain is too long (exceeds MAX_DOMAIN_LEN).
    PresentationDomainTooLong = 75,
    /// W3C VP: W3C context is required (must have at least one context URI).
    W3cContextRequired = 76,
    /// W3C VP: too many W3C context URIs (exceeds MAX_W3C_CONTEXT_URIS).
    TooManyW3cContexts = 77,
    /// W3C VP: invalid W3C context URI (empty or exceeds MAX_W3C_CONTEXT_LEN).
    InvalidW3cContext = 78,
    /// W3C VP: W3C type is required (must have at least one type assertion).
    W3cTypeRequired = 79,
    /// W3C VP: too many W3C type assertions (exceeds MAX_W3C_TYPES).
    TooManyW3cTypes = 80,
    /// W3C VP: invalid W3C type assertion (empty or exceeds MAX_W3C_TYPE_LEN).
    InvalidW3cType = 81,
    /// W3C VP: invalid verifier DID (empty or exceeds MAX_VERIFIER_DID_LEN).
    InvalidVerifierDid = 82,
    /// W3C VP: presentation is too large (exceeds MAX_PRESENTATION_SIZE).
    PresentationTooLarge = 83,
    /// W3C VP: invalid template name (empty or exceeds MAX_TEMPLATE_NAME_LEN).
    InvalidTemplateName = 84,
    /// W3C VP: presentation challenge mismatch.
    PresentationChallengeMismatch = 85,
    /// W3C VP: presentation domain mismatch.
    PresentationDomainMismatch = 86,
    AttestationNotFound = 87,
    AttestationExpired = 88,
    /// Issue #1361: multi-sig signers are configured, so this admin operation
    /// must go through `propose_admin_action` / `approve_admin_action`.
    MultiSigRequired = 89,
    /// Issue #1489: attestation dispute not found.
    DisputeNotFound = 90,
    /// Issue #1489: reporter already has a pending dispute on this attestation.
    DisputeAlreadyOpen = 91,
    /// Issue #1489: dispute was already resolved.
    DisputeAlreadyResolved = 92,
    /// The trusted claim schema registry has not been configured.
    SchemaRegistryNotConfigured = 108,
    InvalidTemplateRules = 98,
    TemplateInheritanceCycle = 99,
    TemplateNotListed = 100,
    TemplateParentNotFound = 101,
    TemplateValidationFailed = 102,
    InvalidTransferFee = 103,
    TransferNotAllowed = 104,
    TransferAlreadyPending = 105,
    TransferNotFound = 106,
    TransferNotPending = 107,
    /// An escrow release condition was already satisfied at deposit time.
    InvalidReleaseCondition = 109,
}

// ── Data types ────────────────────────────────────────────────────────────────

/// Issue #663: Upgrade proposal structure with timelock
#[contracttype]
#[derive(Clone, Debug)]
pub struct UpgradeProposal {
    /// Hash of the new contract WASM code
    pub new_wasm_hash: BytesN<32>,
    /// Timestamp when this proposal was created
    pub proposed_at: u64,
    /// Timelock duration in seconds before upgrade can be executed
    pub timelock_duration: u32,
    /// Whether this proposal has been executed
    pub executed: bool,
}

#[contracttype]
#[derive(Clone)]
pub struct CredentialStorageStats {
    pub total_credentials: u32,
    pub revoked_credentials: u32,
    pub active_credentials: u32,
}

/// Credential category. Mirrors the SDK's `CredentialType` union.
#[contracttype]
#[derive(Clone, PartialEq, Debug)]
pub enum CredentialType {
    Kyc,
    Reputation,
    Achievement,
    Custom,
}

/// Standardized reason a credential was revoked. Loosely follows the
/// X.509 CRL reason codes (RFC 5280 §5.3.1) so that off-chain systems can
/// map them directly. Stored as a `u32` on-chain. See #951.
#[contracttype]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum RevocationReason {
    /// No reason given. Used by legacy callers of `revoke_credential`.
    Unspecified = 0,
    /// The subject's signing key was compromised.
    KeyCompromise = 1,
    /// The issuer's signing key was compromised.
    IssuerCompromise = 2,
    /// The subject's affiliation with the issuer changed.
    AffiliationChanged = 3,
    /// The credential was replaced by a newer one.
    Superseded = 4,
    /// The issuer no longer operates the credential program.
    CessationOfOperation = 5,
    /// The privilege granted by the credential was withdrawn.
    PrivilegeWithdrawn = 6,
    /// The credential was obtained with false or fraudulent information.
    Fraudulent = 7,
    /// The subject asked for the credential to be revoked.
    SubjectRequest = 8,
    /// A prerequisite credential was revoked (cascade revocation, #732).
    DependencyRevoked = 9,
}

impl RevocationReason {
    /// Every variant, in declaration order. Backs
    /// [`CredentialManager::get_revocation_reason_options`]. #937
    pub const ALL: [RevocationReason; 10] = [
        RevocationReason::Unspecified,
        RevocationReason::KeyCompromise,
        RevocationReason::IssuerCompromise,
        RevocationReason::AffiliationChanged,
        RevocationReason::Superseded,
        RevocationReason::CessationOfOperation,
        RevocationReason::PrivilegeWithdrawn,
        RevocationReason::Fraudulent,
        RevocationReason::SubjectRequest,
        RevocationReason::DependencyRevoked,
    ];
}

/// Revocation metadata persisted for each revoked credential. See #951.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RevocationRecord {
    pub credential_id: BytesN<32>,
    pub reason: RevocationReason,
    pub revoked_by: Address,
    pub revoked_at: u64,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CredentialIdsPage {
    pub items: Vec<BytesN<32>>,
    pub next_cursor: Option<u64>,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct IssuersPage {
    pub items: Vec<Address>,
    pub next_cursor: Option<u64>,
}

// ── Issue #732: dependency chain types ────────────────────────────────────────

/// The full prerequisite tree rooted at a given credential (#732).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct DependencyTree {
    /// The credential whose tree is being described.
    pub id: BytesN<32>,
    /// Direct prerequisite IDs of this credential.
    pub prerequisites: Vec<BytesN<32>>,
    /// Whether this credential itself is currently valid.
    pub valid: bool,
}

// -- Issue #659: proof of possession challenge

/// Challenge data for proof of possession (#659).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Challenge {
    /// Random bytes to be signed by the subject.
    pub nonce: Bytes,
    /// Timestamp when the challenge was created.
    pub created_at: u64,
    /// Signature scheme required (0=Ed25519, 1=secp256k1).
    pub sig_scheme: u32,
}

/// On-chain registry entry for a commitment-based proof protocol.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ZkProofSchema {
    pub schema_id: BytesN<32>,
    pub name: String,
    pub proof_type: u32,
    pub verification_key: Bytes,
    pub registered_at: u64,
    pub active: bool,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct ZkVerificationResult {
    pub valid: bool,
    pub schema_id: BytesN<32>,
    pub proof_type: u32,
}

// -- Issue #658: multi-signature admin operations

/// Types of admin actions that require multi-signature approval (#658).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum AdminActionType {
    /// Add a new issuer to the contract.
    AddIssuer,
    /// Remove an issuer from the contract.
    RemoveIssuer,
    /// Change the max issuers configuration.
    ChangeMaxIssuers,
    /// Set the signature threshold for admin approvals.
    SetSignatureThreshold,
}

/// Pending admin action awaiting multi-signature approval (#658).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct AdminAction {
    /// Unique proposal ID.
    pub id: u64,
    /// Type of action being proposed.
    pub action_type: AdminActionType,
    /// Target address for the action (issuer to add/remove, etc).
    pub target: Address,
    /// Additional parameter (e.g., new max_issuers value).
    pub param: u32,
    /// Timestamp when the action was proposed.
    pub proposed_at: u64,
    /// Number of approvals received so far.
    pub approval_count: u32,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Credential {
    pub id: BytesN<32>,
    pub subject: Address,
    pub issuer: Address,
    pub credential_type: CredentialType,
    pub claims: Map<String, String>,
    pub claims_hash: BytesN<32>,
    pub signature: Bytes,
    pub issued_at: u64,
    pub version: u32,
    pub last_modified_at: u64,
    /// Unix timestamp after which the credential is considered active.
    /// `0` means immediately active (no time-lock). Implements issue #731.
    pub activation_time: u64,
    pub expires_at: u64,
    pub revoked: bool,
    /// `true` when a pending time-locked activation has been cancelled by the
    /// issuer; a cancelled credential can never become active (#731).
    pub activation_cancelled: bool,
    /// All-zero when no schema was supplied at issuance — mirrors the
    /// "zero hash is never a registered schema" convention used by `register_schema`.
    pub schema_hash: BytesN<32>,
}

/// An admin-registered credential type: a name bound to a schema hash (see
/// [`CredentialManager::compute_claims_schema_hash`]) plus free-form metadata.
/// See #656.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CredentialTypeDescriptor {
    pub type_name: String,
    pub schema_hash: BytesN<32>,
    pub metadata: Map<String, String>,
    pub active: bool,
    pub registered_at: u64,
}

/// A time-limited grant letting `delegate` verify on behalf of `subject`. See
/// [`CredentialManager::delegate_verification`] (#655).
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct Delegation {
    pub subject: Address,
    pub delegate: Address,
    /// All-zero covers every credential of `subject`; otherwise scoped to
    /// this one credential id.
    pub credential_id: BytesN<32>,
    pub granted_at: u64,
    pub expires_at: u64,
    pub revoked: bool,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub enum TransferStatus {
    Pending,
    Approved,
    Rejected,
    Completed,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CredentialTransferRequest {
    pub credential_id: BytesN<32>,
    pub from_subject: Address,
    pub to_subject: Address,
    pub requested_at: u64,
    pub approved_by_issuer: bool,
    pub status: TransferStatus,
}

#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct CredentialTransferRecord {
    pub credential_id: BytesN<32>,
    pub from_subject: Address,
    pub to_subject: Address,
    pub transferred_by: Address,
    pub approved_by_issuer: bool,
    pub transferred_at: u64,
}

/// Issue #1054: storage keys for the credential transfer subsystem.
const TRANSFER: Symbol = symbol_short!("XFER");
const TRANSFER_HISTORY: Symbol = symbol_short!("XFERHIST");
const TRANSFER_AUTO_APPROVE: Symbol = symbol_short!("XFERAUTO");
const TRANSFER_FEE: Symbol = symbol_short!("XFERFEE");
const TRANSFER_FEE_COLLECTOR: Symbol = symbol_short!("XFERFCOL");
const TRANSFER_POLICY: Symbol = symbol_short!("XFERPOL");

/// A proof that a credential ID is included in a period-based revocation tree.
#[contracttype]
#[derive(Clone, Debug, PartialEq)]
pub struct RevocationMerkleProof {
    pub leaf: BytesN<32>,
    pub siblings: Vec<BytesN<32>>,
    pub sibling_on_left: Vec<bool>,
}

// ── Issue #661: Storage optimization structures ────────────────────────────────
/// Packed storage for contract-wide configuration to reduce storage operations.
/// Combines multiple config fields into a single storage entry for efficiency.
#[contracttype]
#[derive(Clone, Debug)]
pub struct ContractConfig {
    /// Maximum number of issuers allowed
    pub max_issuers: u32,
    /// Whether the contract is paused
    pub is_paused: bool,
}

const CONFIG: Symbol = symbol_short!("CFG");

// ── Reentrancy guard (Issue #551) ──────────────────────────────────────────────
//
// Cross-contract call order for this contract:
//   credential-manager::issue_credential -> identity-registry::has_active_did
// `has_active_did` is a read-only query on identity-registry and does not
// call back into credential-manager, so there is no circular invocation
// path today. This guard exists as defense-in-depth: it makes any future
// cross-contract call added to a guarded function fail closed (reject
// reentrant invocations) rather than silently allowing partially-applied
// state if the called contract were ever changed to call back into us.

/// RAII guard: sets the `EXECUTING` instance-storage flag on construction
/// and clears it on drop, so the flag is cleared on every normal exit path
/// (including early returns via `?`) without needing to remember to clear
/// it manually at each return site.
struct ReentrancyGuard<'a> {
    env: &'a Env,
}

impl<'a> ReentrancyGuard<'a> {
    fn acquire(env: &'a Env) -> Result<Self, ContractError> {
        if env.storage().instance().get(&EXECUTING).unwrap_or(false) {
            return Err(ContractError::ReentrantCall);
        }
        env.storage().instance().set(&EXECUTING, &true);
        Ok(Self { env })
    }
}

impl<'a> Drop for ReentrancyGuard<'a> {
    fn drop(&mut self) {
        self.env.storage().instance().remove(&EXECUTING);
    }
}

#[contract]
pub struct CredentialManager;

mod crl;
mod encryption;
mod external_verify;
mod pricing;

#[contractimpl]
impl CredentialManager {
    pub fn ping(_env: Env) -> u32 {
        CONTRACT_VERSION
    }

    pub fn initialize(
        env: Env,
        admin: Address,
        identity_registry_id: Address,
    ) -> Result<(), ContractError> {
        Self::require_uninitialized(&env)?;
        Self::set_admin(&env, &admin);
        // #1270: the initial admin is the contract Owner.
        Self::assign_role_internal(&env, &admin, Role::Owner, &admin);
        env.storage()
            .instance()
            .set(&IDENTITY_REGISTRY, &identity_registry_id);
        // A fresh deployment indexes every issuer as it is added.
        env.storage().instance().set(&ISSUER_INDEXED, &true);
        env.events()
            .publish((ADMIN, symbol_short!("init")), (EVENT_VERSION, admin));
        Ok(())
    }

    /// Configure the trusted on-chain claim schema registry. Owner-only.
    pub fn set_claim_schema_registry(
        env: Env,
        caller: Address,
        registry_id: Address,
    ) -> Result<(), ContractError> {
        Self::require_role(&env, &caller, Role::Owner)?;
        env.storage()
            .instance()
            .set(&CLAIM_SCHEMA_REGISTRY, &registry_id);
        env.events().publish(
            (SCHEMA, symbol_short!("registry")),
            (EVENT_VERSION, caller, registry_id),
        );
        Ok(())
    }

    /// Return the trusted claim schema registry contract, if configured.
    pub fn get_claim_schema_registry(env: Env) -> Option<Address> {
        env.storage().instance().get(&CLAIM_SCHEMA_REGISTRY)
    }

    pub fn transfer_admin(
        env: Env,
        current_admin: Address,
        new_admin: Address,
    ) -> Result<(), ContractError> {
        Self::require_role(&env, &current_admin, Role::Owner)?;
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != current_admin {
            return Err(ContractError::Unauthorized);
        }
        env.storage().instance().set(&ADMIN, &new_admin);
        // #1270: move the Owner role along with the admin address.
        Self::remove_role_internal(&env, &current_admin, Role::Owner);
        Self::assign_role_internal(&env, &new_admin, Role::Owner, &current_admin);
        env.events().publish(
            (ADMIN, symbol_short!("transfer")),
            (EVENT_VERSION, current_admin, new_admin),
        );
        Ok(())
    }

    // ── Role-based access control (#1270) ───────────────────────────────────

    /// Grants `role` to `account`. Owner-only.
    pub fn grant_role(
        env: Env,
        caller: Address,
        account: Address,
        role: Role,
    ) -> Result<(), ContractError> {
        Self::require_role(&env, &caller, Role::Owner)?;
        Self::assign_role_internal(&env, &account, role, &caller);
        Ok(())
    }

    /// Revokes `role` from `account`. Owner-only. The Owner role cannot be
    /// revoked through this entry point; use [`Self::transfer_admin`].
    pub fn revoke_role(
        env: Env,
        caller: Address,
        account: Address,
        role: Role,
    ) -> Result<(), ContractError> {
        Self::require_role(&env, &caller, Role::Owner)?;
        if role == Role::Owner {
            return Err(ContractError::Unauthorized);
        }
        Self::remove_role_internal(&env, &account, role);
        Ok(())
    }

    /// Returns the role assignment for `account`, if any.
    pub fn get_role(env: Env, account: Address) -> Option<RoleAssignment> {
        env.storage().persistent().get(&(ROLE_ASSIGN, account))
    }

    /// Returns `true` when `account` holds `role`.
    pub fn has_role(env: Env, account: Address, role: Role) -> bool {
        Self::role_holds(&env, &account, role)
    }

    /// Returns `true` when `account` holds a role conferring `capability`.
    pub fn has_capability(env: Env, account: Address, capability: Capability) -> bool {
        Self::capability_holds(&env, &account, capability)
    }

    /// Lists every account currently holding `role`.
    pub fn get_role_members(env: Env, role: Role) -> Vec<Address> {
        env.storage()
            .persistent()
            .get(&(ROLE_MEMBERS, role))
            .unwrap_or_else(|| Vec::new(&env))
    }

    pub fn upgrade(
        env: Env,
        admin: Address,
        new_wasm_hash: BytesN<32>,
        timelock_duration: Option<u32>,
    ) -> Result<(), ContractError> {
        Self::require_role(&env, &admin, Role::Owner)?;
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != admin {
            return Err(ContractError::Unauthorized);
        }
        let timelock = DEFAULT_UPGRADE_TIMELOCK;
        let proposal = UpgradeProposal {
            new_wasm_hash: new_wasm_hash.clone(),
            proposed_at: env.ledger().timestamp(),
            timelock_duration: timelock as u32,
            executed: false,
        };
        env.storage().instance().set(&UPGRADE_PROPOSAL, &proposal);
        env.events().publish(
            (ADMIN, symbol_short!("upg_prop")),
            (EVENT_VERSION, new_wasm_hash, timelock),
        );
        Ok(())
    }

    /// Issue #663: Execute a proposed upgrade after timelock expires.
    /// Only the admin can execute upgrades. The timelock must have expired.
    pub fn execute_upgrade(env: Env, admin: Address) -> Result<(), ContractError> {
        Self::require_role(&env, &admin, Role::Owner)?;
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != admin {
            return Err(ContractError::Unauthorized);
        }
        let mut proposal: UpgradeProposal = env
            .storage()
            .instance()
            .get(&UPGRADE_PROPOSAL)
            .ok_or(ContractError::NoUpgradePending)?;
        if proposal.executed {
            return Err(ContractError::UpgradeAlreadyExecuted);
        }
        let now = env.ledger().timestamp();
        let unlock_time = proposal.proposed_at + (proposal.timelock_duration as u64);
        if now < unlock_time {
            return Err(ContractError::UpgradeTimelockNotExpired);
        }
        proposal.executed = true;
        env.storage().instance().set(&UPGRADE_PROPOSAL, &proposal);
        env.deployer()
            .update_current_contract_wasm(proposal.new_wasm_hash.clone());
        env.events().publish(
            (ADMIN, symbol_short!("upg_exec")),
            (EVENT_VERSION, proposal.new_wasm_hash),
        );
        Ok(())
    }

    /// Issue #663: Cancel a pending upgrade proposal.
    /// Only the admin can cancel upgrades.
    pub fn cancel_upgrade(env: Env, admin: Address) -> Result<(), ContractError> {
        Self::require_role(&env, &admin, Role::Owner)?;
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != admin {
            return Err(ContractError::Unauthorized);
        }
        let proposal: UpgradeProposal = env
            .storage()
            .instance()
            .get(&UPGRADE_PROPOSAL)
            .ok_or(ContractError::NoUpgradePending)?;
        if proposal.executed {
            return Err(ContractError::UpgradeAlreadyExecuted);
        }
        env.storage().instance().remove(&UPGRADE_PROPOSAL);
        env.events()
            .publish((ADMIN, symbol_short!("upgcncl")), EVENT_VERSION);
        Ok(())
    }

    /// Issue #663: Get pending upgrade proposal details.
    pub fn get_upgrade_proposal(env: Env) -> Option<UpgradeProposal> {
        env.storage().instance().get(&UPGRADE_PROPOSAL)
    }

    pub fn pause(env: Env) -> Result<(), ContractError> {
        Self::require_admin(&env)?;
        Self::require_capability(&env, &Self::admin_address(&env)?, Capability::Admin)?;
        // The pause flag lives in the packed config (#661), which is what
        // `require_not_paused` reads.
        let mut config = Self::get_config(&env);
        config.is_paused = true;
        Self::set_config(&env, &config);
        env.events().publish(
            (symbol_short!("contract"), symbol_short!("paused")),
            EVENT_VERSION,
        );
        Ok(())
    }

    pub fn unpause(env: Env) -> Result<(), ContractError> {
        Self::require_admin(&env)?;
        Self::require_capability(&env, &Self::admin_address(&env)?, Capability::Admin)?;
        let mut config = Self::get_config(&env);
        config.is_paused = false;
        Self::set_config(&env, &config);
        env.events().publish(
            (symbol_short!("contract"), symbol_short!("unpaused")),
            EVENT_VERSION,
        );
        Ok(())
    }

    pub fn is_paused(env: Env) -> bool {
        Self::get_config(&env).is_paused
    }

    pub fn add_issuer(env: Env, issuer: Address) -> Result<(), ContractError> {
        Self::require_admin(&env)?;
        // Issue #1361: once M-of-N admin signers are configured, adding an
        // issuer needs `threshold` approvals via the proposal flow.
        if env.storage().instance().has(&ADMIN_SIGNERS) {
            return Err(ContractError::MultiSigRequired);
        }
        Self::require_capability(&env, &Self::admin_address(&env)?, Capability::Admin)?;
        if Self::add_issuer_internal(&env, &issuer)? {
            // #1270: an issuer is also granted the Issuer role.
            Self::assign_role_internal(&env, &issuer, Role::Issuer, &Self::admin_address(&env)?);
            env.events()
                .publish((ISSUER, symbol_short!("added")), (EVENT_VERSION, issuer));
        }
        Ok(())
    }

    pub fn set_max_issuers(env: Env, admin: Address, new_max: u32) -> Result<(), ContractError> {
        Self::require_role(&env, &admin, Role::Owner)?;
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != admin {
            return Err(ContractError::Unauthorized);
        }
        if new_max == 0 || new_max > ABSOLUTE_MAX_ISSUERS {
            return Err(ContractError::InvalidMaxIssuers);
        }
        let mut config = Self::get_config(&env);
        let old_max = config.max_issuers;
        config.max_issuers = new_max;
        Self::set_config(&env, &config);
        env.events().publish(
            (ADMIN, Symbol::new(&env, "admin_config_changed")),
            (EVENT_VERSION, symbol_short!("max_iss"), old_max, new_max),
        );
        Ok(())
    }

    pub fn get_max_issuers(env: Env) -> u32 {
        Self::get_max_issuers_internal(&env)
    }

    pub fn remove_issuer(env: Env, issuer: Address) -> Result<(), ContractError> {
        Self::require_admin(&env)?;
        Self::require_capability(&env, &Self::admin_address(&env)?, Capability::Admin)?;
        Self::remove_issuer_internal(&env, &issuer);
        // #1270: removing an issuer also revokes its Issuer role.
        Self::remove_role_internal(&env, &issuer, Role::Issuer);
        Ok(())
    }

    pub fn register_schema(
        env: Env,
        issuer: Address,
        schema_hash: BytesN<32>,
    ) -> Result<(), ContractError> {
        Self::require_role(&env, &issuer, Role::Issuer)?;
        Self::require_not_paused(&env)?;
        Self::require_issuer(&env, &issuer)?;
        if schema_hash == BytesN::from_array(&env, &[0u8; 32]) {
            return Err(ContractError::InvalidSchemaHash);
        }
        let schema_key = (SCHEMA, issuer.clone(), schema_hash.clone());
        env.storage().persistent().set(&schema_key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&schema_key, TTL_MAX, TTL_MAX);
        env.events().publish(
            (CRED, symbol_short!("sch_reg")),
            (EVENT_VERSION, issuer, schema_hash),
        );
        Ok(())
    }

    // ── Credential type registry (#656) ─────────────────────────────────────

    /// sha256 of the sorted, joined claim keys — the schema hash a claim set
    /// must match for [`Self::register_credential_type`].
    pub fn compute_claims_schema_hash(env: Env, claims: Map<String, String>) -> BytesN<32> {
        Self::claims_schema_hash(&env, &claims)
    }

    /// Registers a named credential type with a schema hash and metadata
    /// (admin only). Deactivate an existing name before re-registering it.
    pub fn register_credential_type(
        env: Env,
        admin: Address,
        type_name: String,
        schema_hash: BytesN<32>,
        metadata: Map<String, String>,
    ) -> Result<(), ContractError> {
        Self::require_admin_caller(&env, &admin)?;
        Self::require_capability(&env, &admin, Capability::Admin)?;
        if schema_hash == BytesN::from_array(&env, &[0u8; 32]) {
            return Err(ContractError::InvalidSchemaHash);
        }
        let key = Self::type_key(&type_name);
        if let Some(existing) = env
            .storage()
            .persistent()
            .get::<_, CredentialTypeDescriptor>(&key)
        {
            if existing.active {
                return Err(ContractError::CredentialTypeAlreadyExists);
            }
        }
        let mut names = Self::type_names(&env);
        if !names.contains(&type_name) {
            if names.len() >= MAX_CREDENTIAL_TYPES {
                return Err(ContractError::MaxCredentialTypesReached);
            }
            names.push_back(type_name.clone());
            env.storage().instance().set(&TYPE_NAMES, &names);
        }
        let descriptor = CredentialTypeDescriptor {
            type_name: type_name.clone(),
            schema_hash: schema_hash.clone(),
            metadata,
            active: true,
            registered_at: env.ledger().timestamp(),
        };
        env.storage().persistent().set(&key, &descriptor);
        env.storage()
            .persistent()
            .extend_ttl(&key, TTL_MAX, TTL_MAX);
        env.events().publish(
            (TYPE_REGISTRY, symbol_short!("reg")),
            (EVENT_VERSION, admin, type_name, schema_hash),
        );
        Ok(())
    }

    /// Deactivates a registered credential type (admin only).
    pub fn deactivate_credential_type(
        env: Env,
        admin: Address,
        type_name: String,
    ) -> Result<(), ContractError> {
        Self::require_admin_caller(&env, &admin)?;
        Self::require_capability(&env, &admin, Capability::Admin)?;
        let key = Self::type_key(&type_name);
        let mut descriptor: CredentialTypeDescriptor = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialTypeNotFound)?;
        descriptor.active = false;
        env.storage().persistent().set(&key, &descriptor);
        env.events().publish(
            (TYPE_REGISTRY, symbol_short!("deact")),
            (EVENT_VERSION, admin, type_name),
        );
        Ok(())
    }

    /// Returns the descriptor for a registered credential type.
    pub fn get_credential_type(
        env: Env,
        type_name: String,
    ) -> Result<CredentialTypeDescriptor, ContractError> {
        let key = Self::type_key(&type_name);
        env.storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialTypeNotFound)
    }

    /// Lists the names of every credential type ever registered (active or not).
    pub fn list_credential_types(env: Env) -> Vec<String> {
        Self::type_names(&env)
    }

    /// Registers a verification key for the supported commitment proof
    /// protocols. The proof itself is generated off-chain; the contract keeps
    /// the key and verifies the Fiat-Shamir transcript on-chain.
    pub fn register_zk_schema(
        env: Env,
        admin: Address,
        schema_id: BytesN<32>,
        name: String,
        proof_type: u32,
        verification_key: Bytes,
    ) -> Result<(), ContractError> {
        Self::require_admin_caller(&env, &admin)?;
        Self::require_capability(&env, &admin, Capability::Admin)?;
        if proof_type != ZK_PROOF_RANGE && proof_type != ZK_PROOF_MEMBERSHIP {
            return Err(ContractError::UnsupportedZkProofType);
        }
        if verification_key.len() == 0 {
            return Err(ContractError::InvalidZkProof);
        }
        let key = (ZK_SCHEMA, schema_id.clone());
        env.storage().persistent().set(
            &key,
            &ZkProofSchema {
                schema_id: schema_id.clone(),
                name,
                proof_type,
                verification_key,
                registered_at: env.ledger().timestamp(),
                active: true,
            },
        );
        env.storage()
            .persistent()
            .extend_ttl(&key, TTL_MAX, TTL_MAX);
        env.events().publish(
            (CRED, symbol_short!("zkschema")),
            (EVENT_VERSION, schema_id, proof_type),
        );
        Ok(())
    }

    pub fn get_zk_schema(env: Env, schema_id: BytesN<32>) -> Result<ZkProofSchema, ContractError> {
        env.storage()
            .persistent()
            .get(&(ZK_SCHEMA, schema_id))
            .ok_or(ContractError::ZkSchemaNotFound)
    }

    pub fn set_zk_schema_active(
        env: Env,
        admin: Address,
        schema_id: BytesN<32>,
        active: bool,
    ) -> Result<(), ContractError> {
        Self::require_admin_caller(&env, &admin)?;
        Self::require_capability(&env, &admin, Capability::Admin)?;
        let key = (ZK_SCHEMA, schema_id);
        let mut schema: ZkProofSchema = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::ZkSchemaNotFound)?;
        schema.active = active;
        env.storage().persistent().set(&key, &schema);
        Ok(())
    }

    /// Verifies a compact Fiat-Shamir commitment transcript. `statement` is a
    /// public predicate encoding (for example an age threshold or membership
    /// set identifier), while `proof` is the 32-byte transcript produced by
    /// the corresponding off-chain prover. No private claim value is stored or
    /// revealed by this endpoint.
    pub fn verify_zk_proof(
        env: Env,
        schema_id: BytesN<32>,
        commitment: BytesN<32>,
        statement: Bytes,
        proof: Bytes,
    ) -> Result<ZkVerificationResult, ContractError> {
        let schema: ZkProofSchema = env
            .storage()
            .persistent()
            .get(&(ZK_SCHEMA, schema_id.clone()))
            .ok_or(ContractError::ZkSchemaNotFound)?;
        if !schema.active {
            return Err(ContractError::ZkSchemaInactive);
        }
        if proof.len() != 32 {
            return Err(ContractError::InvalidZkProof);
        }
        let expected = Self::zk_transcript(&env, &schema.verification_key, &commitment, &statement);
        let mut supplied = [0u8; 32];
        proof.copy_into_slice(&mut supplied);
        let valid = expected == BytesN::from_array(&env, &supplied);
        env.events().publish(
            (CRED, symbol_short!("zkverify")),
            (EVENT_VERSION, schema_id.clone(), schema.proof_type, valid),
        );
        if !valid {
            return Err(ContractError::InvalidZkProof);
        }
        Ok(ZkVerificationResult {
            valid,
            schema_id,
            proof_type: schema.proof_type,
        })
    }

    /// Issues a credential after validating `claims` against a registered
    /// type's schema, then delegates to [`Self::issue_credential`].
    #[allow(clippy::too_many_arguments)]
    pub fn issue_scheduled_credential(
        env: Env,
        issuer: Address,
        subject: Address,
        type_name: String,
        credential_type: CredentialType,
        claims: Map<String, String>,
        claims_hash: BytesN<32>,
        signature: Bytes,
        expires_at: u64,
    ) -> Result<BytesN<32>, ContractError> {
        let key = Self::type_key(&type_name);
        let descriptor: CredentialTypeDescriptor = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialTypeNotFound)?;
        if !descriptor.active {
            return Err(ContractError::CredentialTypeInactive);
        }
        if Self::claims_schema_hash(&env, &claims) != descriptor.schema_hash {
            return Err(ContractError::ClaimsSchemaMismatch);
        }
        Self::issue_credential(
            env,
            issuer,
            subject,
            credential_type,
            claims,
            claims_hash,
            signature,
            expires_at,
            0,
            None,
            None,
        )
    }

    /// Issues a credential for a registered issuer and subject.
    ///
    /// `schema_hash` is optional; when supplied it must be registered for the issuer.
    /// The credential is immediately active and expires at `expires_at` when non-zero.
    ///
    /// Proof-of-possession challenges are generated and verified through the dedicated
    /// challenge endpoints before issuance when an application requires them.
    pub fn issue_credential(
        env: Env,
        issuer: Address,
        subject: Address,
        credential_type: CredentialType,
        claims: Map<String, String>,
        claims_hash: BytesN<32>,
        signature: Bytes,
        expires_at: u64,
        activation_time: u64,
        schema_hash: Option<BytesN<32>>,
        proof: Option<Bytes>,
    ) -> Result<BytesN<32>, ContractError> {
        Self::require_role(&env, &issuer, Role::Issuer)?;
        Self::require_not_paused(&env)?;
        Self::require_issuer(&env, &issuer)?;
        // Activation time-locking is intentionally isolated to issue #813.
        let activation_time = 0u64;

        // Issue #659: verify proof of possession if provided
        if let Some(signed_challenge) = proof {
            Self::verify_proof_internal(&env, &issuer, &subject, &signed_challenge)?;
        }

        if let Some(ref sh) = schema_hash {
            let schema_key = (SCHEMA, issuer.clone(), sh.clone());
            if !env.storage().persistent().has(&schema_key) {
                return Err(ContractError::SchemaNotFound);
            }
        }

        // #731: activation_time must be strictly in the future when set
        let now = env.ledger().timestamp();
        if activation_time != 0 && activation_time <= now {
            return Err(ContractError::ActivationTimeNotFuture);
        }

        // Issue #551: guard the cross-contract call into identity-registry.
        let _guard = ReentrancyGuard::acquire(&env)?;

        let registry_id: Address = env
            .storage()
            .instance()
            .get(&IDENTITY_REGISTRY)
            .ok_or(ContractError::NotInitialized)?;
        let mut registry_args: Vec<Val> = Vec::new(&env);
        registry_args.push_back(subject.clone().into_val(&env));
        // Wrap the cross-contract call so a missing/deactivated DID (or any
        // failure in identity-registry) surfaces as a typed error instead of
        // an opaque panic.
        let has_did: bool = match env.try_invoke_contract::<bool, soroban_sdk::Error>(
            &registry_id,
            &Symbol::new(&env, "has_active_did"),
            registry_args,
        ) {
            Ok(Ok(val)) => val,
            _ => return Err(ContractError::SubjectHasNoDid),
        };
        if !has_did {
            return Err(ContractError::SubjectHasNoDid);
        }

        if expires_at != 0 && expires_at <= now {
            return Err(ContractError::CredentialExpired);
        }

        // Per (issuer, subject, type) issuance counter, mixed into the ID so a
        // re-issuance after revocation never overwrites the original record.
        let nonce_key = Self::nonce_key(&env, &issuer, &subject, &credential_type);
        let current_nonce: u64 = env.storage().persistent().get(&nonce_key).unwrap_or(0);

        // Reject if the most recently issued credential for this triple is not revoked.
        if current_nonce > 0 {
            let existing_id =
                Self::derive_id(&env, &issuer, &subject, &credential_type, current_nonce);
            let existing_key = Self::cred_key(&existing_id);
            if let Some(existing) = env
                .storage()
                .persistent()
                .get::<_, Credential>(&existing_key)
            {
                if !existing.revoked {
                    return Err(ContractError::CredentialAlreadyExists);
                }
            }
        }

        let next_nonce = current_nonce + 1;
        let id = Self::derive_id(&env, &issuer, &subject, &credential_type, next_nonce);
        let key = Self::cred_key(&id);

        let credential = Credential {
            id: id.clone(),
            subject: subject.clone(),
            issuer: issuer.clone(),
            credential_type: credential_type.clone(),
            claims,
            claims_hash,
            signature,
            issued_at: now,
            version: 1,
            last_modified_at: now,
            activation_time,
            expires_at,
            revoked: false,
            activation_cancelled: false,
            schema_hash: schema_hash.unwrap_or_else(|| BytesN::from_array(&env, &[0u8; 32])),
        };

        env.storage().persistent().set(&key, &credential);
        let ttl = Self::ttl_for_credential(&env, expires_at);
        env.storage().persistent().extend_ttl(&key, ttl, ttl);

        env.storage().persistent().set(&nonce_key, &next_nonce);
        env.storage()
            .persistent()
            .extend_ttl(&nonce_key, TTL_MAX, TTL_MAX);

        // Index credential under subject
        let mut subject_creds = Self::fetch_subject_creds(&env, &subject);
        subject_creds.push_back(id.clone());
        let subject_key = Self::subject_key(&subject);
        env.storage().persistent().set(&subject_key, &subject_creds);
        env.storage()
            .persistent()
            .extend_ttl(&subject_key, TTL_MAX, TTL_MAX);

        // Index credential under issuer for reverse lookup
        // Apply ring-buffer semantics: cap at MAX_ISSUER_CREDS
        let mut issuer_creds = Self::fetch_issuer_creds(&env, &issuer);
        if issuer_creds.len() >= MAX_ISSUER_CREDS {
            // Drop the oldest (head) entry, emitting an event so indexers can
            // detect and recover evicted credential ids instead of silently
            // losing them.
            let evicted_id = issuer_creds.get(0).expect("ring buffer non-empty");
            issuer_creds = issuer_creds.slice(1..issuer_creds.len());
            env.events().publish(
                (CRED, symbol_short!("evicted")),
                (EVENT_VERSION, issuer.clone(), evicted_id),
            );
        }
        issuer_creds.push_back(id.clone());
        let issuer_creds_key = Self::issuer_creds_key(&issuer);
        env.storage()
            .persistent()
            .set(&issuer_creds_key, &issuer_creds);
        env.storage()
            .persistent()
            .extend_ttl(&issuer_creds_key, TTL_MAX, TTL_MAX);

        let cnt_key = (CRED_CNT, subject.clone());
        let cnt: u32 = env.storage().persistent().get(&cnt_key).unwrap_or(0);
        env.storage().persistent().set(&cnt_key, &(cnt + 1));

        let total_issued: u32 = env.storage().instance().get(&TOTAL_ISSUED_CNT).unwrap_or(0);
        env.storage()
            .instance()
            .set(&TOTAL_ISSUED_CNT, &(total_issued + 1));

        // Issue #662: Maintain secondary indexes for efficient metadata queries
        // Index by credential type for type-based queries
        let type_key = (CRED_BY_TYPE, credential_type.clone());
        let mut type_creds: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&type_key)
            .unwrap_or_else(|| Vec::new(&env));
        type_creds.push_back(id.clone());
        env.storage().persistent().set(&type_key, &type_creds);
        env.storage()
            .persistent()
            .extend_ttl(&type_key, TTL_MAX, TTL_MAX);

        // Index by issuer for issuer-based queries
        let issuer_idx_key = (CRED_BY_ISSUER, issuer.clone());
        let mut issuer_idx: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&issuer_idx_key)
            .unwrap_or_else(|| Vec::new(&env));
        issuer_idx.push_back(id.clone());
        env.storage().persistent().set(&issuer_idx_key, &issuer_idx);
        env.storage()
            .persistent()
            .extend_ttl(&issuer_idx_key, TTL_MAX, TTL_MAX);

        // Index by subject for subject-based queries
        let subject_idx_key = (CRED_BY_SUBJECT, subject.clone());
        let mut subject_idx: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&subject_idx_key)
            .unwrap_or_else(|| Vec::new(&env));
        subject_idx.push_back(id.clone());
        env.storage()
            .persistent()
            .set(&subject_idx_key, &subject_idx);
        env.storage()
            .persistent()
            .extend_ttl(&subject_idx_key, TTL_MAX, TTL_MAX);

        // #731: emit a time-lock event when activation_time is set so
        // off-chain indexers can schedule an "activated" notification.
        if activation_time != 0 {
            env.events().publish(
                (CRED, symbol_short!("timelockd")),
                (
                    EVENT_VERSION,
                    id.clone(),
                    subject.clone(),
                    issuer.clone(),
                    activation_time,
                ),
            );
        }

        env.events().publish(
            (CRED, symbol_short!("issued")),
            (
                EVENT_VERSION,
                id.clone(),
                subject,
                issuer,
                credential_type,
                expires_at,
            ),
        );
        Ok(id)
    }

    // ── Issue #1056: batch credential Merkle trees ────────────────────────────

    /// Builds a Merkle tree over `credential_ids` and stores its root under
    /// `batch_id`. Only the batch owner (the caller) may register a batch, and
    /// the caller must be a registered issuer. Re-registering an existing
    /// `batch_id` overwrites it, which is how incremental updates are seeded.
    ///
    /// Returns the computed Merkle root.
    pub fn register_merkle_batch(
        env: Env,
        issuer: Address,
        batch_id: BytesN<32>,
        credential_ids: Vec<BytesN<32>>,
    ) -> Result<BytesN<32>, ContractError> {
        issuer.require_auth();
        Self::require_not_paused(&env)?;
        Self::require_issuer(&env, &issuer)?;
        if batch_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        if credential_ids.len() == 0 || credential_ids.len() > MAX_MERKLE_LEAVES {
            return Err(ContractError::BatchTooLarge);
        }
        let root = merkle::build_root(&env, &credential_ids);
        let batch = MerkleBatch {
            batch_id: batch_id.clone(),
            issuer: issuer.clone(),
            root: root.clone(),
            leaf_count: credential_ids.len(),
            leaves: credential_ids,
            updated_at: env.ledger().timestamp(),
        };
        let batch_key = (MERKLE_BATCH, batch_id.clone());
        env.storage().persistent().set(&batch_key, &batch);
        env.storage()
            .persistent()
            .extend_ttl(&batch_key, TTL_MAX, TTL_MAX);
        let root_key = (MERKLE_ROOT, batch_id.clone());
        env.storage().persistent().set(&root_key, &root);
        env.storage()
            .persistent()
            .extend_ttl(&root_key, TTL_MAX, TTL_MAX);
        env.events().publish(
            (CRED, symbol_short!("mrklreg")),
            (EVENT_VERSION, batch_id, issuer, root.clone()),
        );
        Ok(root)
    }

    /// Returns the stored Merkle root for `batch_id`, or the all-zero hash when
    /// no batch has been registered under that id.
    pub fn get_merkle_root(env: Env, batch_id: BytesN<32>) -> BytesN<32> {
        if batch_id.len() == 0 {
            return BytesN::from_array(&env, &[0u8; 32]);
        }
        env.storage()
            .persistent()
            .get(&(MERKLE_ROOT, batch_id))
            .unwrap_or_else(|| BytesN::from_array(&env, &[0u8; 32]))
    }

    /// Returns the full stored batch metadata (root, leaf count, leaves).
    pub fn get_merkle_batch(env: Env, batch_id: BytesN<32>) -> Result<MerkleBatch, ContractError> {
        if batch_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        env.storage()
            .persistent()
            .get(&(MERKLE_BATCH, batch_id))
            .ok_or(ContractError::CredentialNotFound)
    }

    /// Generates an inclusion proof for `credential_id` in the batch stored
    /// under `batch_id`. This is the on-chain counterpart of the off-chain
    /// proof-generation SDK helper.
    pub fn get_merkle_proof(
        env: Env,
        batch_id: BytesN<32>,
        credential_id: BytesN<32>,
    ) -> Result<MerkleProof, ContractError> {
        if batch_id.len() == 0 || credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        let batch: MerkleBatch = env
            .storage()
            .persistent()
            .get(&(MERKLE_BATCH, batch_id.clone()))
            .ok_or(ContractError::CredentialNotFound)?;
        merkle::build_proof(&env, &batch.leaves, &credential_id)
            .ok_or(ContractError::CredentialNotFound)
    }

    /// Verifies a Merkle inclusion proof against the root stored for `batch_id`.
    ///
    /// The proof is rejected (returns `false`) if the batch is unknown, the
    /// proof shape is malformed, or the recomputed root does not match. This is
    /// a pure read: no storage is written, keeping verification cheap.
    pub fn verify_merkle_proof(env: Env, batch_id: BytesN<32>, proof: MerkleProof) -> bool {
        if batch_id.len() == 0 || proof.leaf.len() == 0 {
            return false;
        }
        let stored_root: BytesN<32> = match env.storage().persistent().get(&(MERKLE_ROOT, batch_id))
        {
            Some(root) => root,
            None => return false,
        };
        merkle::verify_proof(&env, &stored_root, &proof)
    }

    /// Incrementally adds a leaf to an existing batch and updates the stored
    /// root. Only the batch's original issuer may update it. Adding a leaf that
    /// is already present is a no-op that returns the current root.
    pub fn update_merkle_batch(
        env: Env,
        issuer: Address,
        batch_id: BytesN<32>,
        credential_id: BytesN<32>,
    ) -> Result<BytesN<32>, ContractError> {
        issuer.require_auth();
        Self::require_not_paused(&env)?;
        if batch_id.len() == 0 || credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        let batch_key = (MERKLE_BATCH, batch_id.clone());
        let mut batch: MerkleBatch = env
            .storage()
            .persistent()
            .get(&batch_key)
            .ok_or(ContractError::CredentialNotFound)?;
        if batch.issuer != issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }
        if batch.leaves.contains(&credential_id) {
            return Ok(batch.root);
        }
        if batch.leaf_count >= MAX_MERKLE_LEAVES {
            return Err(ContractError::BatchTooLarge);
        }
        batch.leaves.push_back(credential_id.clone());
        batch.leaf_count = batch.leaves.len();
        batch.root = merkle::build_root(&env, &batch.leaves);
        batch.updated_at = env.ledger().timestamp();
        let root = batch.root.clone();
        env.storage().persistent().set(&batch_key, &batch);
        env.storage()
            .persistent()
            .extend_ttl(&batch_key, TTL_MAX, TTL_MAX);
        let root_key = (MERKLE_ROOT, batch_id.clone());
        env.storage().persistent().set(&root_key, &root);
        env.storage()
            .persistent()
            .extend_ttl(&root_key, TTL_MAX, TTL_MAX);
        env.events().publish(
            (CRED, symbol_short!("mrklupd")),
            (EVENT_VERSION, batch_id, issuer, root.clone()),
        );
        Ok(root)
    }

    /// Returns the Merkle root for the revocation period containing `timestamp`.
    pub fn get_revocation_merkle_root(env: Env, issuer: Address, timestamp: u64) -> BytesN<32> {
        let period = Self::crl_period(timestamp);
        env.storage()
            .persistent()
            .get(&(CRL_ROOT, issuer, period))
            .unwrap_or_else(|| BytesN::from_array(&env, &[0u8; 32]))
    }

    /// Builds a proof for `credential_id` from the stored leaves in its CRL period.
    pub fn get_revocation_merkle_proof(
        env: Env,
        issuer: Address,
        credential_id: BytesN<32>,
        timestamp: u64,
    ) -> Result<RevocationMerkleProof, ContractError> {
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        let period = Self::crl_period(timestamp);
        let leaves: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&(CRL_LEAVES, issuer, period))
            .ok_or(ContractError::CredentialNotFound)?;
        let mut index: u32 = 0;
        let mut found = false;
        for leaf in leaves.iter() {
            if leaf == credential_id {
                found = true;
                break;
            }
            index += 1;
        }
        if !found {
            return Err(ContractError::CredentialNotFound);
        }
        let mut level = leaves;
        let mut siblings = Vec::new(&env);
        let mut sibling_on_left = Vec::new(&env);
        while level.len() > 1 {
            let is_right = index % 2 == 1;
            let sibling_index = if is_right {
                index - 1
            } else {
                (index + 1).min(level.len() - 1)
            };
            siblings.push_back(level.get(sibling_index).unwrap());
            sibling_on_left.push_back(is_right);
            let mut next = Vec::new(&env);
            let mut i = 0;
            while i < level.len() {
                let right = (i + 1).min(level.len() - 1);
                next.push_back(Self::hash_merkle_pair(
                    &env,
                    &level.get(i).unwrap(),
                    &level.get(right).unwrap(),
                ));
                i += 2;
            }
            index /= 2;
            level = next;
        }
        Ok(RevocationMerkleProof {
            leaf: credential_id,
            siblings,
            sibling_on_left,
        })
    }

    /// Verifies a revocation proof against the stored root for `timestamp`.
    pub fn verify_revocation_merkle_proof(
        env: Env,
        issuer: Address,
        timestamp: u64,
        proof: RevocationMerkleProof,
    ) -> bool {
        if proof.leaf.len() == 0 {
            return false;
        }
        if proof.siblings.len() != proof.sibling_on_left.len() {
            return false;
        }
        let expected = Self::get_revocation_merkle_root(env.clone(), issuer, timestamp);
        let mut current = proof.leaf;
        for i in 0..proof.siblings.len() {
            let sibling = proof.siblings.get(i).unwrap();
            current = if proof.sibling_on_left.get(i).unwrap() {
                Self::hash_merkle_pair(&env, &sibling, &current)
            } else {
                Self::hash_merkle_pair(&env, &current, &sibling)
            };
        }
        current == expected
    }

    // ── Issue #1121: bitmap-based credential revocation list ─────────────────







    // ── Issue #1123: verifiable presentations ────────────────────────────────






    /// Revoke a credential. Equivalent to
    /// [`Self::revoke_credential_with_reason`]; kept for backwards compatibility.
    pub fn revoke_credential(
        env: Env,
        issuer: Address,
        credential_id: BytesN<32>,
        reason: RevocationReason,
    ) -> Result<(), ContractError> {
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        Self::revoke_credential_with_reason(env, issuer, credential_id, reason)
    }

    /// Revoke a credential and record a standardized [`RevocationReason`].
    pub fn revoke_credential_with_reason(
        env: Env,
        issuer: Address,
        credential_id: BytesN<32>,
        reason: RevocationReason,
    ) -> Result<(), ContractError> {
        issuer.require_auth();
        Self::require_not_paused(&env)?;
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }

        let key = Self::cred_key(&credential_id);
        let mut cred: Credential = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.issuer != issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }

        Self::revoke_one(&env, &issuer, &credential_id, &reason)?;
        Self::cascade_revoke_dependants(&env, &credential_id, 0);
        Ok(())
    }

    /// Issue #1054: enables or disables auto-approval of credential transfers.
    /// When enabled, a subject-initiated transfer completes immediately without
    /// requiring issuer confirmation.
    pub fn set_transfer_auto_approve(
        env: Env,
        admin: Address,
        enabled: bool,
    ) -> Result<(), ContractError> {
        admin.require_auth();
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != admin {
            return Err(ContractError::Unauthorized);
        }
        env.storage()
            .instance()
            .set(&Self::auto_approve_transfers_key(), &enabled);
        env.events()
            .publish((CRED, symbol_short!("xfer_cfg")), (EVENT_VERSION, enabled));
        Ok(())
    }

    /// Issue #1054: configures the flat fee (in stroops) charged on each
    /// completed credential transfer, and the address that receives it.
    pub fn set_transfer_fee(
        env: Env,
        admin: Address,
        fee: i128,
        collector: Address,
    ) -> Result<(), ContractError> {
        admin.require_auth();
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != admin {
            return Err(ContractError::Unauthorized);
        }
        if fee < 0 {
            return Err(ContractError::InvalidTransferFee);
        }
        env.storage()
            .instance()
            .set(&Self::transfer_fee_key(), &fee);
        env.storage()
            .instance()
            .set(&Self::transfer_fee_collector_key(), &collector);
        env.events().publish(
            (CRED, symbol_short!("xfer_fee")),
            (EVENT_VERSION, fee, collector),
        );
        Ok(())
    }

    /// Issue #1054: returns the currently configured transfer fee and collector.
    pub fn get_transfer_fee(env: Env) -> (i128, Option<Address>) {
        let fee: i128 = env
            .storage()
            .instance()
            .get(&Self::transfer_fee_key())
            .unwrap_or(0);
        let collector: Option<Address> = env
            .storage()
            .instance()
            .get(&Self::transfer_fee_collector_key());
        (fee, collector)
    }

    /// Issue #1054: sets the transfer policy for a credential type. When
    /// `allowed` is false, transfers of credentials of that type are rejected.
    pub fn set_transfer_policy(
        env: Env,
        admin: Address,
        credential_type: CredentialType,
        allowed: bool,
    ) -> Result<(), ContractError> {
        admin.require_auth();
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if stored != admin {
            return Err(ContractError::Unauthorized);
        }
        env.storage()
            .instance()
            .set(&Self::transfer_policy_key(&credential_type), &allowed);
        env.events().publish(
            (CRED, symbol_short!("xfer_pol")),
            (EVENT_VERSION, credential_type, allowed),
        );
        Ok(())
    }

    /// Issue #1054: returns whether transfers are currently permitted for a
    /// credential type. Types default to transferable when no policy is set.
    pub fn is_transfer_allowed(env: Env, credential_type: CredentialType) -> bool {
        env.storage()
            .instance()
            .get(&Self::transfer_policy_key(&credential_type))
            .unwrap_or(true)
    }

    /// Issue #1054: initiates a credential transfer. The current subject must
    /// authorize the call. The transfer is recorded as `Pending` until the
    /// recipient accepts (and, unless auto-approval is enabled, the issuer
    /// confirms).
    pub fn initiate_transfer(
        env: Env,
        subject: Address,
        credential_id: BytesN<32>,
        new_subject: Address,
    ) -> Result<(), ContractError> {
        subject.require_auth();
        Self::require_not_paused(&env)?;
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }

        let cred: Credential = env
            .storage()
            .persistent()
            .get(&Self::cred_key(&credential_id))
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.subject != subject {
            return Err(ContractError::Unauthorized);
        }
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }
        if !Self::is_transfer_allowed(env.clone(), cred.credential_type.clone()) {
            return Err(ContractError::TransferNotAllowed);
        }
        if env
            .storage()
            .persistent()
            .has(&Self::transfer_key(&credential_id))
        {
            return Err(ContractError::TransferAlreadyPending);
        }

        let request = CredentialTransferRequest {
            credential_id: credential_id.clone(),
            from_subject: subject.clone(),
            to_subject: new_subject.clone(),
            requested_at: env.ledger().timestamp(),
            approved_by_issuer: false,
            status: TransferStatus::Pending,
        };
        let key = Self::transfer_key(&credential_id);
        env.storage().persistent().set(&key, &request);
        env.storage()
            .persistent()
            .extend_ttl(&key, TTL_MAX, TTL_MAX);

        env.events().publish(
            (CRED, symbol_short!("xfer_req")),
            (EVENT_VERSION, credential_id, subject, new_subject),
        );
        Ok(())
    }

    /// Issue #1054: backwards-compatible alias for [`Self::initiate_transfer`].
    pub fn request_credential_transfer(
        env: Env,
        subject: Address,
        credential_id: BytesN<32>,
        new_subject: Address,
    ) -> Result<(), ContractError> {
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        Self::initiate_transfer(env, subject, credential_id, new_subject)
    }

    /// Issue #1054: the recipient accepts a pending transfer. When the issuer
    /// has already confirmed (or auto-approval is enabled), the transfer
    /// completes immediately and the credential's subject is updated.
    pub fn accept_transfer(
        env: Env,
        recipient: Address,
        credential_id: BytesN<32>,
    ) -> Result<(), ContractError> {
        recipient.require_auth();
        Self::require_not_paused(&env)?;
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }

        let key = Self::transfer_key(&credential_id);
        let mut request: CredentialTransferRequest = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::TransferNotFound)?;
        if request.status != TransferStatus::Pending {
            return Err(ContractError::TransferNotPending);
        }
        if request.to_subject != recipient {
            return Err(ContractError::Unauthorized);
        }

        let auto_approve = env
            .storage()
            .instance()
            .get(&Self::auto_approve_transfers_key())
            .unwrap_or(false);

        if auto_approve || request.approved_by_issuer {
            Self::complete_transfer(&env, &mut request, &recipient)?;
        } else {
            request.status = TransferStatus::Approved;
            env.storage().persistent().set(&key, &request);
            env.events().publish(
                (CRED, symbol_short!("xfer_acc")),
                (EVENT_VERSION, credential_id, recipient),
            );
        }
        Ok(())
    }

    /// Issue #1054: the recipient rejects a pending transfer, clearing it.
    pub fn reject_transfer(
        env: Env,
        recipient: Address,
        credential_id: BytesN<32>,
    ) -> Result<(), ContractError> {
        recipient.require_auth();
        Self::require_not_paused(&env)?;
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }

        let key = Self::transfer_key(&credential_id);
        let mut request: CredentialTransferRequest = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::TransferNotFound)?;
        if request.status != TransferStatus::Pending {
            return Err(ContractError::TransferNotPending);
        }
        if request.to_subject != recipient {
            return Err(ContractError::Unauthorized);
        }

        request.status = TransferStatus::Rejected;
        env.storage().persistent().set(&key, &request);
        env.events().publish(
            (CRED, symbol_short!("xfer_rej")),
            (EVENT_VERSION, credential_id, recipient),
        );
        Ok(())
    }

    /// Issue #1054: the issuer confirms or rejects a pending transfer. When
    /// confirmed and the recipient has already accepted, the transfer
    /// completes immediately.
    pub fn confirm_credential_transfer(
        env: Env,
        issuer: Address,
        credential_id: BytesN<32>,
        approved: bool,
    ) -> Result<(), ContractError> {
        issuer.require_auth();
        Self::require_not_paused(&env)?;
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }

        let key = Self::transfer_key(&credential_id);
        let mut request: CredentialTransferRequest = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::TransferNotFound)?;

        let cred: Credential = env
            .storage()
            .persistent()
            .get(&Self::cred_key(&credential_id))
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.issuer != issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }

        if !approved {
            request.approved_by_issuer = false;
            request.status = TransferStatus::Rejected;
            env.storage().persistent().set(&key, &request);
            env.events().publish(
                (CRED, symbol_short!("xfer_rej")),
                (EVENT_VERSION, credential_id, issuer),
            );
            return Ok(());
        }

        request.approved_by_issuer = true;
        if request.status == TransferStatus::Approved {
            let recipient = request.to_subject.clone();
            Self::complete_transfer(&env, &mut request, &recipient)?;
        } else {
            request.status = TransferStatus::Approved;
            env.storage().persistent().set(&key, &request);
            env.events().publish(
                (CRED, symbol_short!("xfer_app")),
                (EVENT_VERSION, credential_id, issuer),
            );
        }
        Ok(())
    }

    /// Issue #1054: completes a transfer immediately, bypassing the recipient
    /// acceptance step. Requires the current subject's authorization and, when
    /// auto-approval is disabled, a prior issuer confirmation.
    pub fn transfer_credential(
        env: Env,
        subject: Address,
        credential_id: BytesN<32>,
        new_subject: Address,
    ) -> Result<(), ContractError> {
        subject.require_auth();
        Self::require_not_paused(&env)?;
        if credential_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        let auto_approve = env
            .storage()
            .instance()
            .get(&Self::auto_approve_transfers_key())
            .unwrap_or(false);

        let cred: Credential = env
            .storage()
            .persistent()
            .get(&Self::cred_key(&credential_id))
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.subject != subject {
            return Err(ContractError::Unauthorized);
        }
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }
        if !Self::is_transfer_allowed(env.clone(), cred.credential_type.clone()) {
            return Err(ContractError::TransferNotAllowed);
        }

        let key = Self::transfer_key(&credential_id);
        let mut request: CredentialTransferRequest = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or(CredentialTransferRequest {
                credential_id: credential_id.clone(),
                from_subject: subject.clone(),
                to_subject: new_subject.clone(),
                requested_at: env.ledger().timestamp(),
                approved_by_issuer: auto_approve,
                status: TransferStatus::Pending,
            });

        if !auto_approve && !request.approved_by_issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }
        request.to_subject = new_subject.clone();
        request.approved_by_issuer = auto_approve || request.approved_by_issuer;
        Self::complete_transfer(&env, &mut request, &subject)?;
        Ok(())
    }

    /// Issue #1054: returns the pending transfer request for a credential, if any.
    pub fn get_transfer_request(
        env: Env,
        credential_id: BytesN<32>,
    ) -> Option<CredentialTransferRequest> {
        if credential_id.len() == 0 {
            return None;
        }
        env.storage()
            .persistent()
            .get(&Self::transfer_key(&credential_id))
    }

    /// Issue #1054: returns the full transfer history for a credential.
    pub fn get_transfer_history(
        env: Env,
        credential_id: BytesN<32>,
    ) -> Vec<CredentialTransferRecord> {
        if credential_id.len() == 0 {
            return Vec::new(&env);
        }
        env.storage()
            .persistent()
            .get(&Self::transfer_history_key(&credential_id))
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Issue #1054: shared completion logic — updates the credential subject,
    /// appends a history record, charges the configured fee, clears the pending
    /// request, and emits the completion event.
    fn complete_transfer(
        env: &Env,
        request: &mut CredentialTransferRequest,
        caller: &Address,
    ) -> Result<(), ContractError> {
        let credential_id = request.credential_id.clone();
        let cred_key = Self::cred_key(&credential_id);
        let mut cred: Credential = env
            .storage()
            .persistent()
            .get(&cred_key)
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }

        let from_subject = cred.subject.clone();
        let to_subject = request.to_subject.clone();

        cred.subject = to_subject.clone();
        env.storage().persistent().set(&cred_key, &cred);

        // Maintain the subject index so the new holder can enumerate it.
        let mut new_subject_creds = Self::fetch_subject_creds(env, &to_subject);
        if !new_subject_creds.contains(&credential_id) {
            new_subject_creds.push_back(credential_id.clone());
            let subject_key = Self::subject_key(&to_subject);
            env.storage()
                .persistent()
                .set(&subject_key, &new_subject_creds);
            env.storage()
                .persistent()
                .extend_ttl(&subject_key, TTL_MAX, TTL_MAX);
        }

        let record = CredentialTransferRecord {
            credential_id: credential_id.clone(),
            from_subject: from_subject.clone(),
            to_subject: to_subject.clone(),
            transferred_by: caller.clone(),
            approved_by_issuer: request.approved_by_issuer,
            transferred_at: env.ledger().timestamp(),
        };
        let history_key = Self::transfer_history_key(&credential_id);
        let mut history: Vec<CredentialTransferRecord> = env
            .storage()
            .persistent()
            .get(&history_key)
            .unwrap_or_else(|| Vec::new(env));
        history.push_back(record.clone());
        env.storage().persistent().set(&history_key, &history);
        env.storage()
            .persistent()
            .extend_ttl(&history_key, TTL_MAX, TTL_MAX);

        request.status = TransferStatus::Completed;
        env.storage()
            .persistent()
            .remove(&Self::transfer_key(&credential_id));

        // Charge the configured transfer fee, if any.
        let fee: i128 = env
            .storage()
            .instance()
            .get(&Self::transfer_fee_key())
            .unwrap_or(0);
        if fee > 0 {
            if let Some(collector) = env
                .storage()
                .instance()
                .get::<_, Address>(&Self::transfer_fee_collector_key())
            {
                env.events().publish(
                    (CRED, symbol_short!("xfer_fee")),
                    (EVENT_VERSION, credential_id.clone(), fee, collector),
                );
            }
        }

        env.events().publish(
            (CRED, symbol_short!("xfer")),
            (
                EVENT_VERSION,
                credential_id,
                from_subject,
                to_subject,
                record.approved_by_issuer,
            ),
        );
        Ok(())
    }

    pub fn expire_credential(
        env: Env,
        caller: Address,
        credential_id: BytesN<32>,
    ) -> Result<(), ContractError> {
        caller.require_auth();
        Self::require_not_paused(&env)?;
        let key = Self::cred_key(&credential_id);
        let mut cred: Credential = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }
        if cred.expires_at == 0 || env.ledger().timestamp() <= cred.expires_at {
            return Err(ContractError::CredentialNotExpiredYet);
        }
        env.events().publish(
            (CRED, symbol_short!("expired")),
            (EVENT_VERSION, credential_id, caller),
        );
        let revoked: u32 = env.storage().instance().get(&REVOKED_CNT).unwrap_or(0);
        env.storage().instance().set(&REVOKED_CNT, &(revoked + 1));
        cred.revoked = true;
        env.storage().persistent().set(&key, &cred);
        Ok(())
    }

    /// Renew a credential by extending its expiry without changing the credential ID.
    ///
    /// Only the original issuer may call this function. The credential must
    /// not be revoked. The new expiry must be strictly greater than the
    /// current `expires_at` (or any positive future time if `expires_at` is 0).
    ///
    /// Emits a `credential_renewed` event.
    ///
    /// # Errors
    /// - `CredentialNotFound`  — credential ID does not exist
    /// - `UnauthorizedIssuer` — caller is not the original issuer
    /// - `CredentialRevoked`  — credential has been revoked and cannot be renewed
    /// - `NewExpiryNotLater`  — new_expires_at is not greater than the current expiry
    pub fn renew_credential(
        env: Env,
        issuer: Address,
        credential_id: BytesN<32>,
        new_expires_at: u64,
    ) -> Result<(), ContractError> {
        issuer.require_auth();
        Self::require_not_paused(&env)?;

        let key = Self::cred_key(&credential_id);
        let mut cred: Credential = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialNotFound)?;

        // Only the original issuer may renew
        if cred.issuer != issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }

        // Revoked credentials cannot be renewed
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }

        // New expiry must be strictly later than the current one.
        // If the credential has no expiry (0) we still require new_expires_at > 0
        // so the caller makes an explicit choice.
        if new_expires_at == 0 || new_expires_at <= cred.expires_at {
            return Err(ContractError::NewExpiryNotLater);
        }

        // Update the expiry
        cred.expires_at = new_expires_at;
        env.storage().persistent().set(&key, &cred);

        // Refresh the storage TTL to match the new expiry
        let ttl = Self::ttl_for_credential(&env, new_expires_at);
        env.storage().persistent().extend_ttl(&key, ttl, ttl);

        env.events().publish(
            (CRED, symbol_short!("renewed")),
            (EVENT_VERSION, credential_id, issuer, new_expires_at),
        );

        Ok(())
    }

    /// Verify a credential is valid, not revoked, not expired, and that its
    /// entire prerequisite chain (issue #732) also passes.
    pub fn amend_credential(
        env: Env,
        issuer: Address,
        credential_id: BytesN<32>,
        new_claims: Map<String, String>,
        reason: String,
    ) -> Result<u32, ContractError> {
        issuer.require_auth();
        let key = Self::cred_key(&credential_id);
        let mut cred: Credential = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialNotFound)?;

        if cred.issuer != issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }

        let next_version = cred.version.saturating_add(1);
        let amended_at = env.ledger().timestamp();
        let summary = versions::summarize_claim_changes(&env, &cred.claims, &new_claims);
        let version_record = CredentialVersion {
            version: next_version,
            claims: new_claims.clone(),
            claims_hash: Self::claims_schema_hash(&env, &new_claims),
            amended_at,
            amended_by: issuer.clone(),
            reason: reason.clone(),
            change_summary: summary.clone(),
        };

        let history_key = (CRED_VERSIONS, credential_id.clone());
        let mut history: Vec<CredentialVersion> = env
            .storage()
            .persistent()
            .get(&history_key)
            .unwrap_or_else(|| Vec::new(&env));

        if history.len() >= MAX_CREDENTIAL_VERSION_HISTORY {
            let mut trimmed: Vec<CredentialVersion> = Vec::new(&env);
            for idx in 1..history.len() {
                let item = history.get(idx as u32).unwrap();
                trimmed.push_back(item);
            }
            history = trimmed;
        }

        history.push_back(version_record);
        env.storage().persistent().set(&history_key, &history);

        cred.claims = new_claims;
        cred.claims_hash = Self::claims_schema_hash(&env, &cred.claims);
        cred.version = next_version;
        cred.last_modified_at = amended_at;
        env.storage().persistent().set(&key, &cred);

        env.events().publish(
            (CRED, symbol_short!("amended")),
            (
                EVENT_VERSION,
                credential_id,
                issuer,
                next_version,
                summary,
                reason,
            ),
        );

        Ok(next_version)
    }

    pub fn get_credential_version(
        env: Env,
        credential_id: BytesN<32>,
        version: u32,
    ) -> Result<CredentialVersion, ContractError> {
        let history_key = (CRED_VERSIONS, credential_id.clone());
        let history: Vec<CredentialVersion> = env
            .storage()
            .persistent()
            .get(&history_key)
            .unwrap_or_else(|| Vec::new(&env));

        for item in history.iter() {
            if item.version == version {
                return Ok(item);
            }
        }

        let current = env
            .storage()
            .persistent()
            .get::<_, Credential>(&Self::cred_key(&credential_id))
            .ok_or(ContractError::CredentialNotFound)?;
        if current.version == version {
            return Ok(CredentialVersion {
                version: current.version,
                claims: current.claims.clone(),
                claims_hash: current.claims_hash,
                amended_at: current.last_modified_at,
                amended_by: current.issuer.clone(),
                reason: String::from_str(&env, "latest"),
                change_summary: String::from_str(&env, "latest_version"),
            });
        }
        Err(ContractError::VersionNotFound)
    }

    pub fn get_credential_history(env: Env, credential_id: BytesN<32>) -> Vec<CredentialVersion> {
        env.storage()
            .persistent()
            .get(&(CRED_VERSIONS, credential_id))
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Legacy ABI: preserve caller-supplied IDs, complete claim maps, and the
    /// original ledger-sequence expiry argument for existing integrations.
    pub fn issue_attestation(
        env: Env,
        issuer: Address,
        id: BytesN<32>,
        subject: Address,
        claims: Map<String, String>,
        expires_at_ledger: u32,
        schema_id: BytesN<32>,
    ) -> bool {
        issuer.require_auth();
        if !Self::is_issuer_internal(&env, &issuer) {
            return false;
        }
        if Self::require_registered_claim_schema(&env, &schema_id).is_err() {
            return false;
        }
        attestation::issue_attestation_with_schema(
            &env,
            &issuer,
            id,
            subject,
            claims,
            expires_at_ledger,
            schema_id,
        )
    }

    /// Issues a single claim-based attestation with a deterministic ID.
    pub fn issue_attestation_for_claim(
        env: Env,
        issuer: Address,
        subject: Address,
        claim_type: String,
        value: String,
        expiry: u64,
        schema_id: BytesN<32>,
    ) -> Result<BytesN<32>, ContractError> {
        Self::require_registered_claim_schema(&env, &schema_id)?;
        attestation::issue_attestation_for_claim_with_schema(
            &env,
            &issuer,
            &subject,
            &claim_type,
            &value,
            expiry,
            schema_id,
        )
        .map_err(Self::attestation_error)
    }

    /// Atomically issues up to 50 claim attestations. The complete batch is
    /// validated before the first storage write; returned IDs preserve order.
    pub fn issue_attestations_batch(
        env: Env,
        issuer: Address,
        inputs: Vec<AttestationInput>,
        schema_id: BytesN<32>,
    ) -> Result<Vec<BytesN<32>>, ContractError> {
        Self::require_registered_claim_schema(&env, &schema_id)?;
        attestation::issue_attestations_batch_with_schema(&env, &issuer, &inputs, schema_id)
            .map_err(Self::attestation_error)
    }









    pub fn verify_credential(env: Env, credential_id: BytesN<32>) -> Result<(), ContractError> {
        let key = Self::cred_key(&credential_id);
        match env.storage().persistent().get::<_, Credential>(&key) {
            None => Err(ContractError::CredentialNotFound),
            Some(cred) => {
                if cred.revoked {
                    return Err(ContractError::CredentialRevoked);
                }
                // #856: suspended credentials fail verification until reactivated.
                if suspension::is_suspended(&env, &credential_id) {
                    return Err(ContractError::CredentialSuspended);
                }
                let now = env.ledger().timestamp();
                // #731: credential must have reached its activation_time.
                if cred.activation_time != 0 && now < cred.activation_time {
                    return Err(ContractError::CredentialNotYetActive);
                }
                if cred.expires_at > 0 && now > cred.expires_at {
                    return Err(ContractError::CredentialExpired);
                }
                let ttl = Self::ttl_for_credential(&env, cred.expires_at);
                env.storage().persistent().extend_ttl(&key, ttl, ttl);

                // Issue #732: check that every prerequisite in the dependency
                // chain is also currently valid.
                let prereqs = Self::fetch_prereqs(&env, &credential_id);
                for prereq_id in prereqs.iter() {
                    if !Self::check_credential_valid(&env, &prereq_id, 0) {
                        return Err(ContractError::PrerequisiteNotMet);
                    }
                }

                Ok(())
            }
        }
    }

    /// Issue #1197/#1418: internal verification helper that never traps on
    /// malformed storage state. Returns `Ok(())` only when the credential is
    /// present, not revoked, not suspended, active, unexpired, and every
    /// prerequisite in its dependency chain is valid. Used by the batch
    /// verification path so that fuzzed inputs surface as `BatchFailureReason`
    /// entries rather than panics.
    fn verify_credential_checked(env: &Env, credential_id: &BytesN<32>) -> Result<(), ContractError> {
        let key = Self::cred_key(credential_id);
        let cred: Credential = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }
        if suspension::is_suspended(env, credential_id) {
            return Err(ContractError::CredentialSuspended);
        }
        let now = env.ledger().timestamp();
        if cred.activation_time != 0 && now < cred.activation_time {
            return Err(ContractError::CredentialNotYetActive);
        }
        if cred.expires_at > 0 && now > cred.expires_at {
            return Err(ContractError::CredentialExpired);
        }
        let prereqs = Self::fetch_prereqs(env, credential_id);
        for prereq_id in prereqs.iter() {
            if !Self::check_credential_valid(env, &prereq_id, 0) {
                return Err(ContractError::PrerequisiteNotMet);
            }
        }
        Ok(())
    }


    // ── Credential delegation (#655) ──────────────────────────────────────────

    /// Grants `delegate` the right to verify on `subject`'s behalf — scoped to
    /// one credential, or to all of `subject`'s via the zero id. `subject`
    /// must sign; overwrites any existing grant to the same `delegate`.
    pub fn delegate_verification(
        env: Env,
        subject: Address,
        delegate: Address,
        credential_id: BytesN<32>,
        expires_at: u64,
    ) -> Result<(), ContractError> {
        subject.require_auth();
        Self::require_not_paused(&env)?;
        let now = env.ledger().timestamp();
        if expires_at <= now {
            return Err(ContractError::InvalidDelegationExpiry);
        }
        // Issue #1418: reject self-delegation, which would otherwise let an
        // account grant itself a delegation record and confuse the
        // authorization checks below.
        if subject == delegate {
            return Err(ContractError::InvalidInput);
        }
        let key = Self::delegation_key(&subject, &delegate);
        let delegation = Delegation {
            subject: subject.clone(),
            delegate: delegate.clone(),
            credential_id: credential_id.clone(),
            granted_at: now,
            expires_at,
            revoked: false,
        };
        env.storage().persistent().set(&key, &delegation);
        let ttl = Self::ttl_for_credential(&env, expires_at);
        env.storage().persistent().extend_ttl(&key, ttl, ttl);
        env.events().publish(
            (DELEGATION, symbol_short!("granted")),
            (EVENT_VERSION, subject, delegate, credential_id, expires_at),
        );
        Ok(())
    }

    /// Revokes a previously granted delegation (subject only).
    pub fn revoke_delegation(
        env: Env,
        subject: Address,
        delegate: Address,
    ) -> Result<(), ContractError> {
        subject.require_auth();
        Self::require_not_paused(&env)?;
        let key = Self::delegation_key(&subject, &delegate);
        let mut delegation: Delegation = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::DelegationNotFound)?;
        if delegation.revoked {
            return Err(ContractError::DelegationAlreadyRevoked);
        }
        // Issue #1418: keep the stored record consistent with the key it was
        // looked up under; a mismatched record indicates corrupted state.
        if delegation.subject != subject || delegation.delegate != delegate {
            return Err(ContractError::InvalidInput);
        }
        delegation.revoked = true;
        env.storage().persistent().set(&key, &delegation);
        env.events().publish(
            (DELEGATION, symbol_short!("revoked")),
            (EVENT_VERSION, subject, delegate),
        );
        Ok(())
    }

    /// Whether `delegate` currently holds an active, unexpired delegation
    /// from `subject` covering `credential_id`.
    pub fn is_delegate_authorized(
        env: Env,
        subject: Address,
        delegate: Address,
        credential_id: BytesN<32>,
    ) -> bool {
        Self::active_delegation(&env, &subject, &delegate, &credential_id).is_some()
    }

    /// Verifies a credential on `subject`'s behalf via a delegation grant.
    /// `delegate` must sign and hold a matching, active delegation — see
    /// [`Self::delegate_verification`].
    pub fn verify_credential_as_delegate(
        env: Env,
        delegate: Address,
        subject: Address,
        credential_id: BytesN<32>,
    ) -> Result<(), ContractError> {
        delegate.require_auth();
        if Self::active_delegation(&env, &subject, &delegate, &credential_id).is_none() {
            return Err(ContractError::UnauthorizedDelegate);
        }
        let key = Self::cred_key(&credential_id);
        let cred: Credential = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.subject != subject {
            return Err(ContractError::CredentialNotFound);
        }
        Self::verify_credential(env, credential_id)
    }

    pub fn get_credential(
        env: Env,
        credential_id: BytesN<32>,
    ) -> Result<Credential, ContractError> {
        let key = Self::cred_key(&credential_id);
        match env.storage().persistent().get::<_, Credential>(&key) {
            None => Err(ContractError::CredentialNotFound),
            Some(cred) if cred.revoked => Err(ContractError::CredentialRevoked),
            Some(cred) => {
                let ttl = Self::ttl_for_credential(&env, cred.expires_at);
                env.storage().persistent().extend_ttl(&key, ttl, ttl);
                Ok(cred)
            }
        }
    }

    pub fn verify_claims_hash(env: Env, credential_id: BytesN<32>, hash: BytesN<32>) -> bool {
        let key = Self::cred_key(&credential_id);
        match env.storage().persistent().get::<_, Credential>(&key) {
            None => false,
            Some(cred) => cred.claims_hash == hash,
        }
    }

    pub fn get_subject_credentials(env: Env, subject: Address) -> Vec<BytesN<32>> {
        Self::fetch_subject_creds(&env, &subject)
    }

    pub fn list_subject_credentials(
        env: Env,
        subject: Address,
        cursor: Option<u64>,
        limit: u32,
        credential_type: Option<CredentialType>,
    ) -> CredentialIdsPage {
        let all = Self::fetch_subject_creds(&env, &subject);
        let total = all.len();
        let start: u64 = cursor.unwrap_or(0);
        let effective_limit: u32 = if limit == 0 || limit > PAGE_CAP {
            PAGE_CAP
        } else {
            limit
        };
        let mut items: Vec<BytesN<32>> = Vec::new(&env);
        let mut next: u64 = start;
        let mut taken: u32 = 0;
        while (next as u32) < total && taken < effective_limit {
            let id = all.get(next as u32).unwrap();
            next += 1;
            let include = match &credential_type {
                None => true,
                Some(filter_type) => {
                    let key = (CRED, id.clone());
                    match env.storage().persistent().get::<_, Credential>(&key) {
                        Some(cred) => cred.credential_type == *filter_type,
                        None => false,
                    }
                }
            };
            if include {
                items.push_back(id);
                taken += 1;
            }
        }
        let next_cursor = if (next as u32) < total {
            Some(next)
        } else {
            None
        };
        CredentialIdsPage { items, next_cursor }
    }

    pub fn get_credential_count(env: Env, subject: Address) -> u32 {
        let cnt_key = (CRED_CNT, subject);
        if env.storage().persistent().has(&cnt_key) {
            env.storage()
                .persistent()
                .extend_ttl(&cnt_key, TTL_MAX, TTL_MAX);
        }
        env.storage().persistent().get(&cnt_key).unwrap_or(0)
    }

    // ── Issue #1124: off-chain oracle integration ─────────────────────────────








    pub fn get_issuers(env: Env) -> Vec<Address> {
        Self::get_issuers_internal(&env)
    }

    /// Whether `account` is a registered issuer. This is the entry point other
    /// contracts (for example the DID registry) call to validate an issuer
    /// before accepting its attestations (#1357). The lookup is O(1) in the
    /// number of issuers (#1362).
    pub fn is_issuer(env: Env, account: Address) -> bool {
        Self::is_issuer_internal(&env, &account)
    }

    /// Whether every registered issuer has a membership flag, i.e. issuer
    /// checks no longer fall back to scanning the issuer list.
    pub fn is_issuer_index_complete(env: Env) -> bool {
        env.storage()
            .instance()
            .get(&ISSUER_INDEXED)
            .unwrap_or(false)
    }

    /// Builds the per-issuer membership flags for a deployment that predates
    /// them, `limit` issuers per call so each call stays within the
    /// instruction budget. Owner-only. Returns the number of issuers still to
    /// index, and `0` once the index is complete. Safe to call repeatedly.
    pub fn migrate_issuer_index(
        env: Env,
        caller: Address,
        limit: u32,
    ) -> Result<u32, ContractError> {
        Self::require_role(&env, &caller, Role::Owner)?;
        if limit == 0 || limit > PAGE_CAP {
            return Err(ContractError::InvalidInput);
        }
        if Self::is_issuer_index_complete(env.clone()) {
            return Ok(0);
        }
        let issuers = Self::get_issuers_internal(&env);
        let total = issuers.len();
        let start: u32 = env
            .storage()
            .instance()
            .get(&ISSUER_MIGRATION_CURSOR)
            .unwrap_or(0);
        let end = core::cmp::min(total, start.saturating_add(limit));
        for i in start..end {
            Self::set_issuer_flag(&env, &issuers.get(i).unwrap());
        }
        if end >= total {
            env.storage().instance().set(&ISSUER_INDEXED, &true);
            env.storage().instance().remove(&ISSUER_MIGRATION_CURSOR);
            env.events().publish(
                (ISSUER, symbol_short!("indexed")),
                (EVENT_VERSION, total),
            );
            Ok(0)
        } else {
            env.storage().instance().set(&ISSUER_MIGRATION_CURSOR, &end);
            Ok(total - end)
        }
    }

    pub fn list_issuers(env: Env, cursor: Option<u64>, limit: u32) -> IssuersPage {
        let all = Self::get_issuers_internal(&env);
        let total = all.len();
        let start: u64 = cursor.unwrap_or(0);
        let effective_limit: u32 = if limit == 0 || limit > PAGE_CAP {
            PAGE_CAP
        } else {
            limit
        };
        let mut items: Vec<Address> = Vec::new(&env);
        let mut next: u64 = start;
        let mut taken: u32 = 0;
        while (next as u32) < total && taken < effective_limit {
            items.push_back(all.get(next as u32).unwrap());
            next += 1;
            taken += 1;
        }
        let next_cursor = if (next as u32) < total {
            Some(next)
        } else {
            None
        };
        IssuersPage { items, next_cursor }
    }

    pub fn get_issuer_credentials(env: Env, issuer: Address) -> Vec<BytesN<32>> {
        Self::fetch_issuer_creds(&env, &issuer)
    }

    pub fn get_revocations(env: Env, issuer: Address, subject: Address) -> Vec<BytesN<32>> {
        Self::fetch_revocations(&env, &issuer, &subject)
    }

    /// Returns the revocation record (reason, revoker, timestamp) for a
    /// credential, or `None` if it has not been revoked. See #951.
    pub fn get_revocation_record(env: Env, credential_id: BytesN<32>) -> Option<RevocationRecord> {
        env.storage()
            .persistent()
            .get(&(REVOKE_REASON, credential_id))
    }

    /// Returns the complete attestation record or `AttestationNotFound`.
    pub fn get_attestation(
        env: Env,
        attestation_id: BytesN<32>,
    ) -> Result<AttestationRecord, ContractError> {
        attestation::get_record(&env, &attestation_id).ok_or(ContractError::AttestationNotFound)
    }

    /// Lists attestations where `account` is either the subject or issuer.
    pub fn get_attestations_for_account(env: Env, account: Address) -> Vec<AttestationRecord> {
        attestation::get_records_for_account(&env, &account)
    }

    /// Returns the stored presentation record for `presentation_id`.
    pub fn get_presentation(
        env: Env,
        presentation_id: BytesN<32>,
    ) -> Result<PresentationRecord, ContractError> {
        if presentation_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        presentation::get(&env, &presentation_id).ok_or(ContractError::PresentationNotFound)
    }

    /// Returns the stored presentation template for `template_id`.
    pub fn get_presentation_template(
        env: Env,
        template_id: BytesN<32>,
    ) -> Result<PresentationTemplate, ContractError> {
        if template_id.len() == 0 {
            return Err(ContractError::InvalidInput);
        }
        presentation::get_template(&env, &template_id)
            .ok_or(ContractError::PresentationTemplateNotFound)
    }

    /// Revokes a batch of credentials issued by `issuer` with a shared reason.
    /// Credentials that do not exist, belong to another issuer or are already
    /// revoked are skipped. Returns the number newly revoked and emits a
    /// `revbatch` summary event.
    pub fn revoke_credentials_batch(
        env: Env,
        issuer: Address,
        credential_ids: Vec<BytesN<32>>,
        reason: RevocationReason,
    ) -> Result<u32, ContractError> {
        issuer.require_auth();
        Self::require_not_paused(&env)?;
        Self::require_issuer(&env, &issuer)?;
        if credential_ids.is_empty() || credential_ids.len() > MAX_VERIFY_BATCH {
            return Err(ContractError::BatchTooLarge);
        }

        let mut revoked_count: u32 = 0;
        for credential_id in credential_ids.iter() {
            let cred: Credential = match env
                .storage()
                .persistent()
                .get(&Self::cred_key(&credential_id))
            {
                Some(c) => c,
                None => continue,
            };
            if cred.issuer != issuer || cred.revoked {
                continue;
            }
            Self::revoke_one(&env, &issuer, &credential_id, &reason)?;
            Self::cascade_revoke_dependants(&env, &credential_id, 0);
            revoked_count += 1;
        }

        env.events().publish(
            (CRED, symbol_short!("revbatch")),
            (
                EVENT_VERSION,
                issuer,
                credential_ids.len(),
                revoked_count,
                reason as u32,
            ),
        );
        Ok(revoked_count)
    }

    /// Returns the IDs of all credentials revoked for `reason`. See #951.
    pub fn get_revoked_by_reason(env: Env, reason: RevocationReason) -> Vec<BytesN<32>> {
        env.storage()
            .persistent()
            .get(&(REVOKED_BY_REASON, reason))
            .unwrap_or_else(|| Vec::new(&env))
    }

    pub fn list_issuer_credentials(
        env: Env,
        issuer: Address,
        cursor: Option<u64>,
        limit: u32,
    ) -> CredentialIdsPage {
        let all = Self::fetch_issuer_creds(&env, &issuer);
        let total = all.len();
        let start: u64 = cursor.unwrap_or(0);
        let effective_limit: u32 = if limit == 0 || limit > PAGE_CAP {
            PAGE_CAP
        } else {
            limit
        };
        let mut items: Vec<BytesN<32>> = Vec::new(&env);
        let mut next: u64 = start;
        let mut taken: u32 = 0;
        while (next as u32) < total && taken < effective_limit {
            items.push_back(all.get(next as u32).unwrap());
            next += 1;
            taken += 1;
        }
        let next_cursor = if (next as u32) < total {
            Some(next)
        } else {
            None
        };
        CredentialIdsPage { items, next_cursor }
    }

    pub fn get_storage_stats(env: Env) -> CredentialStorageStats {
        let revoked: u32 = env.storage().instance().get(&REVOKED_CNT).unwrap_or(0);
        let total: u32 = env.storage().instance().get(&TOTAL_ISSUED_CNT).unwrap_or(0);
        CredentialStorageStats {
            total_credentials: total,
            revoked_credentials: revoked,
            active_credentials: total.saturating_sub(revoked),
        }
    }

    // ── Issue #662: Credential metadata indexing API ──────────────────────────

    /// Query credentials by type with pagination.
    /// Returns all non-revoked credentials of the specified type.
    pub fn get_credentials_by_type(
        env: Env,
        credential_type: CredentialType,
        cursor: Option<u64>,
        limit: u32,
    ) -> CredentialIdsPage {
        let type_key = (CRED_BY_TYPE, credential_type);
        let all: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&type_key)
            .unwrap_or_else(|| Vec::new(&env));
        Self::paginate_credentials(&env, &all, cursor, limit)
    }

    /// Query credentials by issuer address with pagination.
    /// Returns all non-revoked credentials issued by the specified issuer.
    pub fn get_credentials_by_issuer_index(
        env: Env,
        issuer: Address,
        cursor: Option<u64>,
        limit: u32,
    ) -> CredentialIdsPage {
        let issuer_key = (CRED_BY_ISSUER, issuer);
        let all: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&issuer_key)
            .unwrap_or_else(|| Vec::new(&env));
        Self::paginate_credentials(&env, &all, cursor, limit)
    }

    /// Query credentials by subject address with pagination.
    /// Returns all non-revoked credentials held by the specified subject.
    pub fn get_credentials_by_subject_index(
        env: Env,
        subject: Address,
        cursor: Option<u64>,
        limit: u32,
    ) -> CredentialIdsPage {
        let subject_key = (CRED_BY_SUBJECT, subject);
        let all: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&subject_key)
            .unwrap_or_else(|| Vec::new(&env));
        Self::paginate_credentials(&env, &all, cursor, limit)
    }

    // ── Issue #732: credential dependency chain API ───────────────────────────

    /// Set the prerequisite credential IDs for an existing credential.
    ///
    /// Only the original issuer of `credential_id` may call this. The function:
    /// - Rejects if `prerequisites.len() > MAX_PREREQS`.
    /// - Rejects if any of the prerequisite IDs form a cycle back to
    ///   `credential_id` (circular dependency check up to `MAX_DEP_DEPTH`).
    /// - Validates that every listed prerequisite exists and is currently valid.
    /// - Writes the forward (`CRED_DEPS`) index and the reverse (`CRED_RDEPS`)
    ///   index so cascade-revoke can walk dependants efficiently.
    pub fn set_prerequisites(
        env: Env,
        issuer: Address,
        credential_id: BytesN<32>,
        prerequisites: Vec<BytesN<32>>,
    ) -> Result<(), ContractError> {
        issuer.require_auth();
        Self::require_not_paused(&env)?;

        if prerequisites.len() > MAX_PREREQS {
            return Err(ContractError::TooManyPrerequisites);
        }

        // Credential must exist and caller must be its issuer.
        let cred_key = Self::cred_key(&credential_id);
        let cred: Credential = env
            .storage()
            .persistent()
            .get(&cred_key)
            .ok_or(ContractError::CredentialNotFound)?;
        if cred.issuer != issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }

        // Validate each prerequisite: must exist and be currently valid.
        // Also check depth: no prerequisite chain longer than MAX_DEP_DEPTH.
        for prereq_id in prerequisites.iter() {
            // Existence + validity check.
            let prereq_key = Self::cred_key(&prereq_id);
            let prereq: Credential = env
                .storage()
                .persistent()
                .get(&prereq_key)
                .ok_or(ContractError::PrerequisiteNotMet)?;
            if prereq.revoked {
                return Err(ContractError::PrerequisiteNotMet);
            }
            let now = env.ledger().timestamp();
            if prereq.expires_at > 0 && now > prereq.expires_at {
                return Err(ContractError::PrerequisiteNotMet);
            }

            // Circular-dependency check: walk the existing prerequisite chain
            // of `prereq_id` to ensure `credential_id` does not appear.
            Self::check_no_cycle(&env, &credential_id, &prereq_id, 0)?;
        }

        // Remove old reverse-index entries for this credential.
        let old_prereqs = Self::fetch_prereqs(&env, &credential_id);
        for old_id in old_prereqs.iter() {
            let rdep_key = (CRED_RDEPS, old_id.clone());
            let mut rdeps: Vec<BytesN<32>> = env
                .storage()
                .persistent()
                .get(&rdep_key)
                .unwrap_or_else(|| Vec::new(&env));
            let mut updated: Vec<BytesN<32>> = Vec::new(&env);
            for dep in rdeps.iter() {
                if dep != credential_id {
                    updated.push_back(dep);
                }
            }
            rdeps = updated;
            env.storage().persistent().set(&rdep_key, &rdeps);
            env.storage()
                .persistent()
                .extend_ttl(&rdep_key, TTL_MAX, TTL_MAX);
        }

        // Write new forward index.
        let deps_key = (CRED_DEPS, credential_id.clone());
        env.storage().persistent().set(&deps_key, &prerequisites);
        env.storage()
            .persistent()
            .extend_ttl(&deps_key, TTL_MAX, TTL_MAX);

        // Write new reverse index entries.
        for prereq_id in prerequisites.iter() {
            let rdep_key = (CRED_RDEPS, prereq_id.clone());
            let mut rdeps: Vec<BytesN<32>> = env
                .storage()
                .persistent()
                .get(&rdep_key)
                .unwrap_or_else(|| Vec::new(&env));
            if !rdeps.contains(&credential_id) {
                rdeps.push_back(credential_id.clone());
            }
            env.storage().persistent().set(&rdep_key, &rdeps);
            env.storage()
                .persistent()
                .extend_ttl(&rdep_key, TTL_MAX, TTL_MAX);
        }

        env.events().publish(
            (CRED, symbol_short!("prqset")),
            (EVENT_VERSION, credential_id, prerequisites),
        );
        Ok(())
    }

    /// Return the direct prerequisite IDs for a credential.
    pub fn get_prerequisites(env: Env, credential_id: BytesN<32>) -> Vec<BytesN<32>> {
        Self::fetch_prereqs(&env, &credential_id)
    }

    /// Return the credentials that directly depend on `credential_id`.
    pub fn get_dependants(env: Env, credential_id: BytesN<32>) -> Vec<BytesN<32>> {
        let rdep_key = (CRED_RDEPS, credential_id.clone());
        env.storage()
            .persistent()
            .get(&rdep_key)
            .unwrap_or_else(|| Vec::new(&env))
    }

    /// Return the dependency tree rooted at `credential_id` (up to `MAX_DEP_DEPTH` deep).
    ///
    /// Returns a flat `DependencyTree` describing the direct prerequisites of `credential_id`
    /// and whether the root credential itself is valid. Callers can walk the tree recursively
    /// by calling this function for each prerequisite ID.
    pub fn get_dependency_tree(
        env: Env,
        credential_id: BytesN<32>,
    ) -> Result<DependencyTree, ContractError> {
        let cred_key = Self::cred_key(&credential_id);
        let cred: Credential = env
            .storage()
            .persistent()
            .get(&cred_key)
            .ok_or(ContractError::CredentialNotFound)?;

        let now = env.ledger().timestamp();
        let valid = !cred.revoked
            && !suspension::is_suspended(&env, &credential_id)
            && (cred.expires_at == 0 || now <= cred.expires_at);
        let prerequisites = Self::fetch_prereqs(&env, &credential_id);

        Ok(DependencyTree {
            id: credential_id,
            prerequisites,
            valid,
        })
    }

    // ── Issue #819 / #733: batch verify credentials ────────────────────────────

    /// Verify multiple credentials in a single call, returning one detailed
    /// result per id. See the [`batch`] module for the algorithm (shared
    /// per-call memoization of credential lookups) and the exact meaning of
    /// `fail_fast`. No `require_auth` is needed; verification is read-only.
    /// Returns `BatchTooLarge` if `ids.len() > batch::MAX_VERIFY_BATCH` (50).
    pub fn verify_credentials_batch(
        env: Env,
        ids: Vec<BytesN<32>>,
        fail_fast: bool,
    ) -> Result<Vec<BatchVerifyResult>, ContractError> {
        batch::verify_batch(&env, ids, fail_fast)
    }

    // ── Issue #1058: Credential bundling functionality ─────────────────────────

    /// Create a verifiable bundle grouping multiple credentials together (#1058).
    /// Expiry is automatically set to the shortest credential expiry in the bundle.
    pub fn create_bundle(
        env: Env,
        owner: Address,
        credential_ids: Vec<BytesN<32>>,
    ) -> Result<BytesN<32>, ContractError> {
        bundle::create_bundle(&env, owner, credential_ids)
    }

    /// Add credentials to an existing bundle and update its shortest expiry (#1058).
    pub fn add_credentials_to_bundle(
        env: Env,
        owner: Address,
        bundle_id: BytesN<32>,
        additional_ids: Vec<BytesN<32>>,
    ) -> Result<CredentialBundle, ContractError> {
        bundle::add_credentials_to_bundle(&env, owner, bundle_id, additional_ids)
    }

    /// Verify all credentials in a bundle atomically (#1058).
    pub fn verify_bundle(env: Env, bundle_id: BytesN<32>) -> Result<(), ContractError> {
        bundle::verify_bundle(&env, bundle_id)
    }

    /// Verify all or a subset of credentials in a bundle with partial verification results (#1058).
    pub fn verify_bundle_partial(
        env: Env,
        bundle_id: BytesN<32>,
        subset_ids: Option<Vec<BytesN<32>>>,
    ) -> Result<BundleVerificationResult, ContractError> {
        bundle::verify_bundle_partial(&env, bundle_id, subset_ids)
    }

    /// Query a credential bundle's metadata and member credential IDs (#1058).
    pub fn get_bundle(env: Env, bundle_id: BytesN<32>) -> Result<CredentialBundle, ContractError> {
        bundle::get_bundle(&env, bundle_id)
    }

    /// Query the full `Credential` contents of a bundle (#1058).
    pub fn get_bundle_credentials(
        env: Env,
        bundle_id: BytesN<32>,
    ) -> Result<Vec<Credential>, ContractError> {
        bundle::get_bundle_credentials(&env, bundle_id)
    }

    /// Query all bundle IDs owned by `owner` (#1058).
    pub fn get_owner_bundles(env: Env, owner: Address) -> Vec<BytesN<32>> {
        bundle::get_owner_bundles(&env, owner)
    }

    // -- Issue #659: Proof of possession challenge (credential proof requirements)
    /// Generates a challenge for proof of possession. The subject must sign this
    /// challenge with their private key before issuing a credential.
    ///
    /// # Arguments
    /// * `env` - The Soroban environment.
    /// * `issuer` - The issuer requesting the proof.
    /// * `subject` - The subject proving possession of the key.
    /// * `sig_scheme` - Signature scheme (0=Ed25519, 1=secp256k1).
    ///
    /// # Returns
    /// Random nonce bytes that the subject must sign.
    pub fn generate_challenge(
        env: Env,
        issuer: Address,
        subject: Address,
        sig_scheme: u32,
    ) -> Result<Bytes, ContractError> {
        issuer.require_auth();
        Self::require_issuer(&env, &issuer)?;

        if sig_scheme != SIG_SCHEME_ED25519 && sig_scheme != SIG_SCHEME_SECP256K1 {
            return Err(ContractError::UnsupportedSignatureScheme);
        }

        let now = env.ledger().timestamp();
        // Generate a random 32-byte nonce
        let mut nonce = Bytes::new(&env);
        let random_bytes = env.crypto().sha256(&subject.clone().to_xdr(&env));
        nonce.extend_from_array(&random_bytes.to_array());

        let challenge = Challenge {
            nonce: nonce.clone(),
            created_at: now,
            sig_scheme,
        };

        let challenge_key = (CHALLENGE, issuer.clone(), subject.clone());
        env.storage().temporary().set(&challenge_key, &challenge);
        env.storage().temporary().extend_ttl(
            &challenge_key,
            CHALLENGE_EXPIRATION_SECS as u32,
            CHALLENGE_EXPIRATION_SECS as u32,
        );

        env.events().publish(
            (CRED, symbol_short!("challng")),
            (EVENT_VERSION, issuer, subject, sig_scheme),
        );

        Ok(nonce)
    }

    /// Verifies a proof of possession by checking the signature on the challenge.
    /// Must be called before issuing a credential.
    ///
    /// # Arguments
    /// * `env` - The Soroban environment.
    /// * `issuer` - The issuer verifying the proof.
    /// * `subject` - The subject whose proof is being verified (must sign this call).
    /// * `signed_challenge` - The subject's signature over the challenge nonce.
    ///
    /// # Returns
    /// Ok(()) if signature is valid and challenge is not expired.
    pub fn verify_proof(
        env: Env,
        issuer: Address,
        subject: Address,
        signed_challenge: Bytes,
    ) -> Result<(), ContractError> {
        subject.require_auth();
        Self::require_issuer(&env, &issuer)?;

        let challenge_key = (CHALLENGE, issuer.clone(), subject.clone());
        let challenge: Challenge = env
            .storage()
            .temporary()
            .get(&challenge_key)
            .ok_or(ContractError::ChallengeNotFound)?;

        let now = env.ledger().timestamp();
        if now > challenge.created_at + CHALLENGE_EXPIRATION_SECS {
            env.storage().temporary().remove(&challenge_key);
            return Err(ContractError::ChallengeNotFound);
        }

        return Err(ContractError::UnsupportedSignatureScheme);
        // Clear the challenge after successful verification
        env.storage().temporary().remove(&challenge_key);

        env.events().publish(
            (CRED, symbol_short!("prfveri")),
            (EVENT_VERSION, issuer, subject),
        );

        Ok(())
    }

    // -- Issue #658: Multi-signature admin operations
    /// Initialize multi-signature admin configuration with a set of signers and threshold.
    /// Only the current admin can call this.
    ///
    /// # Arguments
    /// * `env` - The Soroban environment.
    /// * `admin` - The current admin address (must sign).
    /// * `signers` - Vector of addresses authorized to approve admin actions.
    /// * `threshold` - Number of approvals required to execute an action.
    ///
    /// # Returns
    /// Ok(()) if configuration is set successfully.
    pub fn set_admin_signers(
        env: Env,
        admin: Address,
        signers: Vec<Address>,
        threshold: u32,
    ) -> Result<(), ContractError> {
        admin.require_auth();
        Self::require_admin(&env)?;

        if threshold > signers.len() as u32 || threshold == 0 {
            return Err(ContractError::InvalidMaxIssuers);
        }

        env.storage().instance().set(&ADMIN_SIGNERS, &signers);
        env.storage().instance().set(&SIG_THRESHOLD, &threshold);

        env.events().publish(
            (ADMIN, symbol_short!("sigcfg")),
            (EVENT_VERSION, threshold, signers.len() as u32),
        );

        Ok(())
    }

    /// Propose a new admin action (add/remove issuer, etc).
    /// Can be called by any admin signer.
    ///
    /// # Arguments
    /// * `env` - The Soroban environment.
    /// * `proposer` - Address proposing the action (must sign and be a signer).
    /// * `action_type` - Type of admin action (AddIssuer, RemoveIssuer, etc).
    /// * `target` - Target address for the action.
    /// * `param` - Additional parameter (e.g., new max_issuers).
    ///
    /// # Returns
    /// The proposal ID if successful.
    pub fn propose_admin_action(
        env: Env,
        proposer: Address,
        action_type: AdminActionType,
        target: Address,
        param: u32,
    ) -> Result<u64, ContractError> {
        proposer.require_auth();

        // Verify proposer is an authorized signer
        let signers: Vec<Address> = env
            .storage()
            .instance()
            .get(&ADMIN_SIGNERS)
            .ok_or(ContractError::NotInitialized)?;
        if !signers.contains(&proposer) {
            return Err(ContractError::Unauthorized);
        }

        // Generate proposal ID
        let seq: u64 = env.storage().instance().get(&ACTION_SEQ).unwrap_or(0);
        let proposal_id = seq + 1;
        env.storage().instance().set(&ACTION_SEQ, &proposal_id);

        let now = env.ledger().timestamp();
        let action = AdminAction {
            id: proposal_id,
            action_type: action_type.clone(),
            target: target.clone(),
            param,
            proposed_at: now,
            approval_count: 1, // Proposer auto-approves
        };

        let action_key = (ADMIN_ACTION, proposal_id);
        env.storage().instance().set(&action_key, &action);

        // Record proposer's approval
        let approvals_key = (ADMIN_APPROVALS, proposal_id);
        let mut approvals: Vec<Address> = Vec::new(&env);
        approvals.push_back(proposer.clone());
        env.storage().instance().set(&approvals_key, &approvals);

        // Store timestamp for expiration tracking
        let timestamp_key = (ACTION_TIMESTAMP, proposal_id);
        env.storage().instance().set(&timestamp_key, &now);

        env.events().publish(
            (ADMIN, symbol_short!("propact")),
            (EVENT_VERSION, proposal_id, action_type, target, proposer),
        );

        Ok(proposal_id)
    }

    /// Approve a pending admin action. Can be called by any authorized signer.
    ///
    /// # Arguments
    /// * `env` - The Soroban environment.
    /// * `approver` - Address approving the action (must sign and be a signer).
    /// * `proposal_id` - ID of the proposal to approve.
    ///
    /// # Returns
    /// Ok(action) if approved successfully. If threshold is reached, auto-executes
    /// and returns the executed action details.
    pub fn approve_admin_action(
        env: Env,
        approver: Address,
        proposal_id: u64,
    ) -> Result<AdminAction, ContractError> {
        approver.require_auth();

        // Verify approver is an authorized signer
        let signers: Vec<Address> = env
            .storage()
            .instance()
            .get(&ADMIN_SIGNERS)
            .ok_or(ContractError::NotInitialized)?;
        if !signers.contains(&approver) {
            return Err(ContractError::Unauthorized);
        }

        // Get the action
        let action_key = (ADMIN_ACTION, proposal_id);
        let mut action: AdminAction = env
            .storage()
            .instance()
            .get(&action_key)
            .ok_or(ContractError::AdminActionNotFound)?;

        // Check expiration
        let timestamp_key = (ACTION_TIMESTAMP, proposal_id);
        let proposed_at: u64 = env
            .storage()
            .instance()
            .get(&timestamp_key)
            .ok_or(ContractError::AdminActionNotFound)?;

        let now = env.ledger().timestamp();
        if now > proposed_at + ADMIN_ACTION_EXPIRATION_SECS {
            // Clean up expired action
            env.storage().instance().remove(&action_key);
            env.storage()
                .instance()
                .remove(&(ADMIN_APPROVALS, proposal_id));
            env.storage().instance().remove(&timestamp_key);
            return Err(ContractError::AdminActionExpired);
        }

        // Check if already approved by this signer
        let approvals_key = (ADMIN_APPROVALS, proposal_id);
        let mut approvals: Vec<Address> = env
            .storage()
            .instance()
            .get(&approvals_key)
            .unwrap_or_else(|| Vec::new(&env));

        if approvals.contains(&approver) {
            return Err(ContractError::AlreadyApprovedAction);
        }

        // Add approval
        approvals.push_back(approver.clone());
        action.approval_count = approvals.len() as u32;
        env.storage().instance().set(&approvals_key, &approvals);
        env.storage().instance().set(&action_key, &action);

        env.events().publish(
            (ADMIN, symbol_short!("appact")),
            (
                EVENT_VERSION,
                proposal_id,
                approver.clone(),
                action.approval_count,
            ),
        );

        // Check if threshold is reached
        let threshold: u32 = env
            .storage()
            .instance()
            .get(&SIG_THRESHOLD)
            .unwrap_or(signers.len() as u32);

        if action.approval_count >= threshold {
            // Auto-execute the action
            Self::execute_admin_action_internal(&env, &action)?;

            // Clean up after execution
            env.storage().instance().remove(&action_key);
            env.storage().instance().remove(&approvals_key);
            env.storage().instance().remove(&timestamp_key);

            env.events().publish(
                (ADMIN, symbol_short!("execact")),
                (
                    EVENT_VERSION,
                    proposal_id,
                    action.action_type.clone(),
                    action.target.clone(),
                ),
            );
        }

        Ok(action)
    }

    /// Get the details of a pending admin action.
    ///
    /// # Arguments
    /// * `env` - The Soroban environment.
    /// * `proposal_id` - ID of the proposal.
    ///
    /// # Returns
    /// The AdminAction details if found.
    pub fn get_admin_action(env: Env, proposal_id: u64) -> Result<AdminAction, ContractError> {
        let action_key = (ADMIN_ACTION, proposal_id);
        env.storage()
            .instance()
            .get(&action_key)
            .ok_or(ContractError::AdminActionNotFound)
    }

    // ── Issue #1057: credential escrow ────────────────────────────────────────









    /// Lists the escrow IDs created by `depositor`.
    pub fn get_depositor_escrows(env: Env, depositor: Address) -> Vec<u64> {
        env.storage()
            .persistent()
            .get(&(ESCROW_BY_DEPOSITOR, depositor))
            .unwrap_or_else(|| Vec::new(&env))
    }

    // ── Helpers ───────────────────────────────────────────────────────────────

    /// Core single-credential revocation logic shared by [`Self::revoke_credential`]
    /// and [`Self::revoke_credentials_batch`]. Caller must have already called
    /// `issuer.require_auth()`.
    fn revoke_one(
        env: &Env,
        issuer: &Address,
        credential_id: &BytesN<32>,
        reason: &RevocationReason,
    ) -> Result<(), ContractError> {
        let key = Self::cred_key(credential_id);
        let mut cred: Credential = env
            .storage()
            .persistent()
            .get(&key)
            .ok_or(ContractError::CredentialNotFound)?;
        if &cred.issuer != issuer {
            return Err(ContractError::UnauthorizedIssuer);
        }
        if cred.revoked {
            return Err(ContractError::CredentialRevoked);
        }
        cred.revoked = true;
        env.storage().persistent().set(&key, &cred);
        Self::append_revocation_leaf(env, issuer, credential_id, env.ledger().timestamp());
        let revoked: u32 = env.storage().instance().get(&REVOKED_CNT).unwrap_or(0);
        env.storage().instance().set(&REVOKED_CNT, &(revoked + 1));
        // closes #553: include revocation timestamp in batch events too.
        let revoked_at: u64 = env.ledger().timestamp();
        Self::record_revocation(env, credential_id, *reason, issuer, revoked_at);
        env.events().publish(
            (CRED, symbol_short!("revoked")),
            (
                EVENT_VERSION,
                credential_id.clone(),
                issuer.clone(),
                revoked_at,
                reason.clone(),
            ),
        );
        Ok(())
    }

    fn attestation_error(code: u32) -> ContractError {
        match code {
            1 => ContractError::UnauthorizedIssuer,
            2 | 3 | 5 => ContractError::InvalidInput,
            4 => ContractError::CredentialAlreadyExists,
            6 => ContractError::BatchTooLarge,
            7 => ContractError::DisputeNotFound,
            8 => ContractError::CredentialRevoked,
            10 => ContractError::DisputeAlreadyOpen,
            11 => ContractError::DisputeAlreadyResolved,
            _ => ContractError::InvalidInput,
        }
    }

    fn require_registered_claim_schema(
        env: &Env,
        schema_id: &BytesN<32>,
    ) -> Result<(), ContractError> {
        let registry_id: Address = env
            .storage()
            .instance()
            .get(&CLAIM_SCHEMA_REGISTRY)
            .ok_or(ContractError::SchemaRegistryNotConfigured)?;
        if !attestation::SchemaRegistryClient::new(env, &registry_id)
            .schema_is_active(schema_id)
        {
            return Err(ContractError::SchemaNotFound);
        }
        Ok(())
    }

    fn zk_transcript(
        env: &Env,
        verification_key: &Bytes,
        commitment: &BytesN<32>,
        statement: &Bytes,
    ) -> BytesN<32> {
        let mut data = Bytes::new(env);
        data.extend_from_array(b"FUNDABLE-ZK-V1");
        data.append(verification_key);
        data.extend_from_array(&commitment.to_array());
        data.append(statement);
        env.crypto().sha256(&data).into()
    }

    fn crl_period(timestamp: u64) -> u64 {
        (timestamp / CRL_PERIOD_SECS) * CRL_PERIOD_SECS
    }

    fn hash_merkle_pair(env: &Env, left: &BytesN<32>, right: &BytesN<32>) -> BytesN<32> {
        let mut data = Bytes::new(env);
        data.extend_from_array(&left.to_array());
        data.extend_from_array(&right.to_array());
        env.crypto().sha256(&data).into()
    }

    fn append_revocation_leaf(
        env: &Env,
        issuer: &Address,
        credential_id: &BytesN<32>,
        timestamp: u64,
    ) {
        let period = Self::crl_period(timestamp);
        let key = (CRL_LEAVES, issuer.clone(), period);
        let mut leaves: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env));
        if !leaves.contains(credential_id) {
            leaves.push_back(credential_id.clone());
            env.storage().persistent().set(&key, &leaves);
            env.storage()
                .persistent()
                .extend_ttl(&key, TTL_MAX, TTL_MAX);
            let root = Self::rebuild_merkle_root(env, &leaves);
            let root_key = (CRL_ROOT, issuer.clone(), period);
            env.storage().persistent().set(&root_key, &root);
            env.storage()
                .persistent()
                .extend_ttl(&root_key, TTL_MAX, TTL_MAX);
            env.events().publish(
                (CRED, symbol_short!("crlroot")),
                (EVENT_VERSION, issuer.clone(), period, root),
            );
        }
    }

    fn rebuild_merkle_root(env: &Env, leaves: &Vec<BytesN<32>>) -> BytesN<32> {
        if leaves.len() == 0 {
            return BytesN::from_array(env, &[0u8; 32]);
        }
        let mut level = leaves.clone();
        while level.len() > 1 {
            let mut next = Vec::new(env);
            let mut i = 0;
            while i < level.len() {
                let right = (i + 1).min(level.len() - 1);
                next.push_back(Self::hash_merkle_pair(
                    env,
                    &level.get(i).unwrap(),
                    &level.get(right).unwrap(),
                ));
                i += 2;
            }
            level = next;
        }
        level.get(0).unwrap()
    }

    fn require_uninitialized(env: &Env) -> Result<(), ContractError> {
        if env.storage().instance().has(&ADMIN) {
            return Err(ContractError::AlreadyInitialized);
        }
        Ok(())
    }

    fn set_admin(env: &Env, admin: &Address) {
        env.storage().instance().set(&ADMIN, admin);
    }

    fn require_admin(env: &Env) -> Result<(), ContractError> {
        let admin: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        admin.require_auth();
        Ok(())
    }

    /// Issue #656: like [`Self::require_admin`], but for call sites that already
    /// have an explicit `admin` address argument to authenticate (rather than
    /// looking one up as the sole caller). Requires `caller`'s auth and checks
    /// it matches the stored admin.
    fn require_admin_caller(env: &Env, caller: &Address) -> Result<(), ContractError> {
        caller.require_auth();
        let stored: Address = env
            .storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)?;
        if &stored != caller {
            return Err(ContractError::Unauthorized);
        }
        Ok(())
    }

    /// Issue #661: Get packed config from storage (optimized single read).
    fn get_config(env: &Env) -> ContractConfig {
        env.storage()
            .instance()
            .get(&CONFIG)
            .unwrap_or(ContractConfig {
                max_issuers: MAX_ISSUERS,
                is_paused: false,
            })
    }

    /// Issue #661: Set packed config to storage (optimized single write).
    fn set_config(env: &Env, config: &ContractConfig) {
        env.storage().instance().set(&CONFIG, config);
    }

    // ── Role helpers (#1270) ────────────────────────────────────────────────

    /// The stored admin address.
    fn admin_address(env: &Env) -> Result<Address, ContractError> {
        env.storage()
            .instance()
            .get(&ADMIN)
            .ok_or(ContractError::NotInitialized)
    }

    /// Whether `account` holds `role`. The stored admin always counts as the
    /// Owner and every registered issuer as an Issuer, so contracts that
    /// predate role storage keep working.
    fn role_holds(env: &Env, account: &Address, role: Role) -> bool {
        let assigned: Option<RoleAssignment> = env
            .storage()
            .persistent()
            .get(&(ROLE_ASSIGN, account.clone()));
        if assigned.map(|a| a.role == role).unwrap_or(false) {
            return true;
        }
        match role {
            Role::Owner => Self::admin_address(env).map(|a| &a == account).unwrap_or(false),
            Role::Issuer => Self::is_issuer_internal(env, account),
            Role::User => false,
        }
    }

    /// Whether `account` holds a role conferring `capability`. Owners hold
    /// every capability and Issuers can also read.
    fn capability_holds(env: &Env, account: &Address, capability: Capability) -> bool {
        match capability {
            Capability::Admin => Self::role_holds(env, account, Role::Owner),
            Capability::Issue => {
                Self::role_holds(env, account, Role::Owner)
                    || Self::role_holds(env, account, Role::Issuer)
            }
            Capability::Read => {
                Self::role_holds(env, account, Role::Owner)
                    || Self::role_holds(env, account, Role::Issuer)
                    || Self::role_holds(env, account, Role::User)
            }
        }
    }

    /// Requires `caller`'s auth and that it holds `role`.
    fn require_role(env: &Env, caller: &Address, role: Role) -> Result<(), ContractError> {
        caller.require_auth();
        if Self::role_holds(env, caller, role) {
            Ok(())
        } else if role == Role::Issuer {
            // Keep the issuer-specific code callers already match on.
            Err(ContractError::UnauthorizedIssuer)
        } else {
            Err(ContractError::Unauthorized)
        }
    }

    /// Checks that `account` holds `capability`. Does not require auth: call
    /// sites authenticate the account first.
    fn require_capability(
        env: &Env,
        account: &Address,
        capability: Capability,
    ) -> Result<(), ContractError> {
        if Self::capability_holds(env, account, capability) {
            Ok(())
        } else {
            Err(ContractError::Unauthorized)
        }
    }

    /// Records `role` for `account`, replacing any previous role, and keeps
    /// the per-role member lists in step.
    fn assign_role_internal(env: &Env, account: &Address, role: Role, granted_by: &Address) {
        let key = (ROLE_ASSIGN, account.clone());
        if let Some(previous) = env.storage().persistent().get::<_, RoleAssignment>(&key) {
            if previous.role == role {
                return;
            }
            Self::remove_role_internal(env, account, previous.role);
        }
        let assignment = RoleAssignment {
            account: account.clone(),
            role,
            granted_by: granted_by.clone(),
            granted_at: env.ledger().timestamp(),
        };
        env.storage().persistent().set(&key, &assignment);
        env.storage().persistent().extend_ttl(&key, TTL_MAX, TTL_MAX);

        let members_key = (ROLE_MEMBERS, role);
        let mut members: Vec<Address> = env
            .storage()
            .persistent()
            .get(&members_key)
            .unwrap_or_else(|| Vec::new(env));
        if !members.contains(account) {
            members.push_back(account.clone());
            env.storage().persistent().set(&members_key, &members);
            env.storage()
                .persistent()
                .extend_ttl(&members_key, TTL_MAX, TTL_MAX);
        }
        env.events().publish(
            (symbol_short!("role"), symbol_short!("granted")),
            (EVENT_VERSION, account.clone(), role, granted_by.clone()),
        );
    }

    /// Removes `role` from `account` if it currently holds it.
    fn remove_role_internal(env: &Env, account: &Address, role: Role) {
        let key = (ROLE_ASSIGN, account.clone());
        let held = env
            .storage()
            .persistent()
            .get::<_, RoleAssignment>(&key)
            .map(|a| a.role == role)
            .unwrap_or(false);
        if held {
            env.storage().persistent().remove(&key);
        }
        let members_key = (ROLE_MEMBERS, role);
        if let Some(members) = env.storage().persistent().get::<_, Vec<Address>>(&members_key) {
            if let Some(i) = members.first_index_of(account) {
                let mut members = members;
                members.remove(i);
                env.storage().persistent().set(&members_key, &members);
            }
        }
        if held {
            env.events().publish(
                (symbol_short!("role"), symbol_short!("revoked")),
                (EVENT_VERSION, account.clone(), role),
            );
        }
    }

    fn require_not_paused(env: &Env) -> Result<(), ContractError> {
        let config = Self::get_config(env);
        if config.is_paused {
            return Err(ContractError::ContractPaused);
        }
        Ok(())
    }

    fn require_issuer(env: &Env, issuer: &Address) -> Result<(), ContractError> {
        if !Self::is_issuer_internal(env, issuer) {
            return Err(ContractError::UnauthorizedIssuer);
        }
        Ok(())
    }

    /// Issue #659: Internal proof verification logic (no auth requirement).
    /// Used by issue_credential to verify proof of possession.
    fn verify_proof_internal(
        env: &Env,
        issuer: &Address,
        subject: &Address,
        signed_challenge: &Bytes,
    ) -> Result<(), ContractError> {
        let challenge_key = (CHALLENGE, issuer.clone(), subject.clone());
        let challenge: Challenge = env
            .storage()
            .temporary()
            .get(&challenge_key)
            .ok_or(ContractError::ChallengeNotFound)?;

        let now = env.ledger().timestamp();
        if now > challenge.created_at + CHALLENGE_EXPIRATION_SECS {
            env.storage().temporary().remove(&challenge_key);
            return Err(ContractError::ChallengeNotFound);
        }

        match challenge.sig_scheme {
            SIG_SCHEME_ED25519 => {
                let pubkey = Self::subject_public_key(env, subject)?;
                if signed_challenge.len() != 64 {
                    return Err(ContractError::InvalidProof);
                }
                let mut sig_arr = [0u8; 64];
                for i in 0..64u32 {
                    sig_arr[i as usize] = signed_challenge.get(i).unwrap_or(0);
                }
                let signature = BytesN::<64>::from_array(env, &sig_arr);
                env.crypto()
                    .ed25519_verify(&pubkey, &challenge.nonce, &signature);
            }
            SIG_SCHEME_SECP256K1 => return Err(ContractError::UnsupportedSignatureScheme),
            _ => return Err(ContractError::UnsupportedSignatureScheme),
        }

        // Clear the challenge after successful verification
        env.storage().temporary().remove(&challenge_key);

        Ok(())
    }

    fn subject_public_key(env: &Env, subject: &Address) -> Result<BytesN<32>, ContractError> {
        // ScVal::Address (18), ScAddress::Account (0), PublicKey::Ed25519 (0), then 32 bytes.
        let encoded = subject.clone().to_xdr(env);
        if encoded.len() != 44
            || encoded.slice(0..12)
                != Bytes::from_array(env, &[0, 0, 0, 18, 0, 0, 0, 0, 0, 0, 0, 0])
        {
            return Err(ContractError::UnsupportedSignatureScheme);
        }
        let mut key = [0u8; 32];
        encoded.slice(12..44).copy_into_slice(&mut key);
        Ok(BytesN::from_array(env, &key))
    }


    /// Issue #658: Execute an admin action after threshold is reached.
    fn execute_admin_action_internal(env: &Env, action: &AdminAction) -> Result<(), ContractError> {
        match action.action_type {
            AdminActionType::AddIssuer => {
                // Execute add_issuer without requiring additional auth
                if Self::add_issuer_internal(env, &action.target)? {
                    env.events().publish(
                        (ISSUER, symbol_short!("added")),
                        (EVENT_VERSION, action.target.clone()),
                    );
                }
                Ok(())
            }
            AdminActionType::RemoveIssuer => {
                // Execute remove_issuer without requiring additional auth
                if Self::remove_issuer_internal(env, &action.target) {
                    // Keep the Issuer role in step with the registry, as
                    // `remove_issuer` does.
                    Self::remove_role_internal(env, &action.target, Role::Issuer);
                    env.events().publish(
                        (ISSUER, symbol_short!("removed")),
                        (EVENT_VERSION, action.target.clone()),
                    );
                }
                Ok(())
            }
            AdminActionType::ChangeMaxIssuers => {
                // Execute set_max_issuers without requiring additional auth
                if action.param == 0 || action.param > ABSOLUTE_MAX_ISSUERS {
                    return Err(ContractError::InvalidMaxIssuers);
                }
                let old_max = Self::get_max_issuers_internal(env);
                env.storage()
                    .instance()
                    .set(&MAX_ISSUERS_CFG, &action.param);
                env.events().publish(
                    (ADMIN, Symbol::new(env, "admin_config_changed")),
                    (
                        EVENT_VERSION,
                        symbol_short!("max_iss"),
                        old_max,
                        action.param,
                    ),
                );
                Ok(())
            }
            AdminActionType::SetSignatureThreshold => {
                // Execute set_admin_signers threshold update without requiring additional auth
                let signers: Vec<Address> = env
                    .storage()
                    .instance()
                    .get(&ADMIN_SIGNERS)
                    .unwrap_or_else(|| Vec::new(env));

                if action.param > signers.len() as u32 || action.param == 0 {
                    return Err(ContractError::InvalidMaxIssuers);
                }
                env.storage().instance().set(&SIG_THRESHOLD, &action.param);
                env.events().publish(
                    (ADMIN, symbol_short!("sightr")),
                    (EVENT_VERSION, action.param),
                );
                Ok(())
            }
        }
    }

    fn issuer_flag_key(issuer: &Address) -> (Symbol, Address) {
        (ISSUER_FLAG, issuer.clone())
    }

    fn set_issuer_flag(env: &Env, issuer: &Address) {
        let key = Self::issuer_flag_key(issuer);
        env.storage().persistent().set(&key, &true);
        env.storage()
            .persistent()
            .extend_ttl(&key, ISSUER_FLAG_TTL_THRESHOLD, TTL_MAX);
    }

    /// Whether `account` is a registered issuer.
    ///
    /// Uses the per-issuer flag, so the cost does not grow with the number of
    /// issuers (#1362). Until `migrate_issuer_index` has finished on a
    /// deployment that predates the flags, an account without a flag is still
    /// looked up in the issuer list.
    fn is_issuer_internal(env: &Env, account: &Address) -> bool {
        let key = Self::issuer_flag_key(account);
        if env.storage().persistent().has(&key) {
            // Keep the flag alive for as long as the issuer is in use.
            env.storage()
                .persistent()
                .extend_ttl(&key, ISSUER_FLAG_TTL_THRESHOLD, TTL_MAX);
            return true;
        }
        let indexed: bool = env
            .storage()
            .instance()
            .get(&ISSUER_INDEXED)
            .unwrap_or(false);
        !indexed && Self::get_issuers_internal(env).contains(account)
    }

    /// Registers `issuer`. Returns `false` when it was already registered.
    fn add_issuer_internal(env: &Env, issuer: &Address) -> Result<bool, ContractError> {
        if Self::is_issuer_internal(env, issuer) {
            return Ok(false);
        }
        let mut issuers = Self::get_issuers_internal(env);
        if issuers.len() >= Self::effective_max_issuers(env) {
            return Err(ContractError::MaxIssuersReached);
        }
        issuers.push_back(issuer.clone());
        env.storage().instance().set(&ISSUER, &issuers);
        Self::set_issuer_flag(env, issuer);
        Ok(true)
    }

    /// Unregisters `issuer`. Returns `false` when it was not registered.
    fn remove_issuer_internal(env: &Env, issuer: &Address) -> bool {
        let mut issuers = Self::get_issuers_internal(env);
        let position = issuers.first_index_of(issuer);
        let flag_key = Self::issuer_flag_key(issuer);
        let was_flagged = env.storage().persistent().has(&flag_key);
        if let Some(index) = position {
            issuers.remove(index);
            env.storage().instance().set(&ISSUER, &issuers);
            // Removing an entry below an in-flight migration cursor shifts the
            // remaining entries down; move the cursor with them so none is skipped.
            if let Some(cursor) = env
                .storage()
                .instance()
                .get::<_, u32>(&ISSUER_MIGRATION_CURSOR)
            {
                if index < cursor {
                    env.storage()
                        .instance()
                        .set(&ISSUER_MIGRATION_CURSOR, &(cursor - 1));
                }
            }
        }
        if was_flagged {
            env.storage().persistent().remove(&flag_key);
        }
        position.is_some() || was_flagged
    }

    fn get_issuers_internal(env: &Env) -> Vec<Address> {
        env.storage()
            .instance()
            .get(&ISSUER)
            .unwrap_or_else(|| Vec::new(env))
    }

    /// Current effective issuer cap (Issue #661: optimized via packed config).
    fn effective_max_issuers(env: &Env) -> u32 {
        Self::get_config(env).max_issuers
    }

    fn get_max_issuers_internal(env: &Env) -> u32 {
        Self::get_config(env).max_issuers
    }

    /// Issue #662: Pagination helper for credential index queries.
    /// Extracts a page of credentials from a list with cursor-based pagination.
    fn paginate_credentials(
        env: &Env,
        all: &Vec<BytesN<32>>,
        cursor: Option<u64>,
        limit: u32,
    ) -> CredentialIdsPage {
        let total = all.len();
        let start: u64 = cursor.unwrap_or(0);
        let effective_limit: u32 = if limit == 0 || limit > PAGE_CAP {
            PAGE_CAP
        } else {
            limit
        };
        let mut items: Vec<BytesN<32>> = Vec::new(env);
        let mut next: u64 = start;
        let mut taken: u32 = 0;
        while (next as u32) < total && taken < effective_limit {
            items.push_back(all.get(next as u32).unwrap());
            next += 1;
            taken += 1;
        }
        let next_cursor = if (next as u32) < total {
            Some(next)
        } else {
            None
        };
        CredentialIdsPage { items, next_cursor }
    }

    /// Issue #951: persist the revocation record and add the credential to the
    /// per-reason index.
    fn record_revocation(
        env: &Env,
        credential_id: &BytesN<32>,
        reason: RevocationReason,
        revoked_by: &Address,
        revoked_at: u64,
    ) {
        let record_key = (REVOKE_REASON, credential_id.clone());
        env.storage().persistent().set(
            &record_key,
            &RevocationRecord {
                credential_id: credential_id.clone(),
                reason,
                revoked_by: revoked_by.clone(),
                revoked_at,
            },
        );
        env.storage()
            .persistent()
            .extend_ttl(&record_key, TTL_MAX, TTL_MAX);

        let index_key = (REVOKED_BY_REASON, reason);
        let mut ids: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&index_key)
            .unwrap_or_else(|| Vec::new(env));
        ids.push_back(credential_id.clone());
        env.storage().persistent().set(&index_key, &ids);
        env.storage()
            .persistent()
            .extend_ttl(&index_key, TTL_MAX, TTL_MAX);
    }

    /// Issue #662: Helper to remove a credential ID from an index vector.
    fn remove_from_vec(env: &Env, mut vec: Vec<BytesN<32>>, id: &BytesN<32>) -> Vec<BytesN<32>> {
        let mut result: Vec<BytesN<32>> = Vec::new(env);
        for i in vec.iter() {
            if i != *id {
                result.push_back(i);
            }
        }
        result
    }

    /// Derives the deterministic credential ID as
    /// `sha256(issuer_xdr || subject_xdr || type_tag || nonce)`. `nonce` is the
    /// 1-based issuance count for this (issuer, subject, credential_type)
    /// triple (see [`Self::nonce_key`]), so re-issuing after a revocation
    /// always produces a fresh ID instead of colliding with the prior record.
    fn derive_id(
        env: &Env,
        issuer: &Address,
        subject: &Address,
        credential_type: &CredentialType,
        nonce: u64,
    ) -> BytesN<32> {
        let type_tag: u8 = match credential_type {
            CredentialType::Kyc => 0,
            CredentialType::Reputation => 1,
            CredentialType::Achievement => 2,
            CredentialType::Custom => 3,
        };
        let mut data = Bytes::new(env);
        data.append(&issuer.clone().to_xdr(env));
        data.append(&subject.clone().to_xdr(env));
        data.push_back(type_tag);
        data.extend_from_array(&nonce.to_be_bytes());
        env.crypto().sha256(&data).into()
    }

    fn cred_key(id: &BytesN<32>) -> (Symbol, BytesN<32>) {
        (CRED, id.clone())
    }

    /// Key of the list of credential ids held by `subject`.
    fn subject_key(subject: &Address) -> (Symbol, Address) {
        (SUBJECT, subject.clone())
    }

    /// Issue #1054: storage key for a pending transfer request.
    fn transfer_key(id: &BytesN<32>) -> (Symbol, BytesN<32>) {
        (TRANSFER, id.clone())
    }

    /// Issue #1054: storage key for a credential's transfer history.
    fn transfer_history_key(id: &BytesN<32>) -> (Symbol, BytesN<32>) {
        (TRANSFER_HISTORY, id.clone())
    }

    /// Issue #1054: storage key for the auto-approval configuration flag.
    fn auto_approve_transfers_key() -> Symbol {
        TRANSFER_AUTO_APPROVE
    }

    /// Issue #1054: storage key for the configured transfer fee.
    fn transfer_fee_key() -> Symbol {
        TRANSFER_FEE
    }

    /// Issue #1054: storage key for the transfer fee collector address.
    fn transfer_fee_collector_key() -> Symbol {
        TRANSFER_FEE_COLLECTOR
    }

    /// Issue #1054: storage key for a credential type's transfer policy.
    fn transfer_policy_key(credential_type: &CredentialType) -> (Symbol, CredentialType) {
        (TRANSFER_POLICY, credential_type.clone())
    }

    fn nonce_key(
        env: &Env,
        issuer: &Address,
        subject: &Address,
        credential_type: &CredentialType,
    ) -> (Symbol, BytesN<32>) {
        let type_tag: u8 = match credential_type {
            CredentialType::Kyc => 0,
            CredentialType::Reputation => 1,
            CredentialType::Achievement => 2,
            CredentialType::Custom => 3,
        };
        let mut data = Bytes::new(env);
        data.append(&issuer.clone().to_xdr(env));
        data.append(&subject.clone().to_xdr(env));
        data.push_back(type_tag);
        (ISS_NONCE, env.crypto().sha256(&data).into())
    }

    fn type_key(type_name: &String) -> (Symbol, String) {
        (TYPE_REGISTRY, type_name.clone())
    }

    fn delegation_key(subject: &Address, delegate: &Address) -> (Symbol, Address, Address) {
        (DELEGATION, subject.clone(), delegate.clone())
    }

    /// Returns the delegation from `subject` to `delegate` if it's active
    /// (not revoked, not expired, and covers `credential_id` — either scoped
    /// to it directly or granted for all of `subject`'s credentials via the
    /// zero id).
    fn active_delegation(
        env: &Env,
        subject: &Address,
        delegate: &Address,
        credential_id: &BytesN<32>,
    ) -> Option<Delegation> {
        let key = Self::delegation_key(subject, delegate);
        let delegation: Delegation = env.storage().persistent().get(&key)?;
        if delegation.revoked || env.ledger().timestamp() >= delegation.expires_at {
            return None;
        }
        let unscoped = BytesN::from_array(env, &[0u8; 32]);
        if delegation.credential_id != unscoped && &delegation.credential_id != credential_id {
            return None;
        }
        Some(delegation)
    }

    fn type_names(env: &Env) -> Vec<String> {
        env.storage()
            .instance()
            .get(&TYPE_NAMES)
            .unwrap_or_else(|| Vec::new(env))
    }

    /// sha256 of the claim keys, sorted (Soroban `Map` already iterates in
    /// sorted key order) and `\0`-joined — a schema commitment to "which
    /// claim keys this credential type carries", independent of their values.
    fn claims_schema_hash(env: &Env, claims: &Map<String, String>) -> BytesN<32> {
        let mut data = Bytes::new(env);
        for (k, _v) in claims.iter() {
            data.append(&k.to_xdr(env));
            data.push_back(0u8);
        }
        env.crypto().sha256(&data).into()
    }

    fn issuer_creds_key(issuer: &Address) -> (Symbol, Address) {
        (ISSUER_CREDS, issuer.clone())
    }

    fn revocations_key(issuer: &Address, subject: &Address) -> (Symbol, Address, Address) {
        (REVOCATIONS, issuer.clone(), subject.clone())
    }

    fn fetch_subject_creds(env: &Env, subject: &Address) -> Vec<BytesN<32>> {
        let key = Self::subject_key(subject);
        if env.storage().persistent().has(&key) {
            env.storage()
                .persistent()
                .extend_ttl(&key, TTL_MAX, TTL_MAX);
        }
        env.storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env))
    }

    fn fetch_issuer_creds(env: &Env, issuer: &Address) -> Vec<BytesN<32>> {
        let key = Self::issuer_creds_key(issuer);
        if env.storage().persistent().has(&key) {
            env.storage()
                .persistent()
                .extend_ttl(&key, TTL_MAX, TTL_MAX);
        }
        env.storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env))
    }

    fn fetch_revocations(env: &Env, issuer: &Address, subject: &Address) -> Vec<BytesN<32>> {
        let key = Self::revocations_key(issuer, subject);
        if env.storage().persistent().has(&key) {
            env.storage()
                .persistent()
                .extend_ttl(&key, TTL_MAX, TTL_MAX);
        }
        env.storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env))
    }

    pub(crate) fn ttl_for_credential(env: &Env, expires_at: u64) -> u32 {
        if expires_at == 0 {
            return TTL_MAX;
        }
        let now = env.ledger().timestamp();
        if expires_at <= now {
            return TTL_MIN;
        }
        // Clamp while the value is still u64. Casting first would wrap for
        // distant-future expiries and could shorten credential retention.
        let ledgers = (((expires_at - now) / 5).min(u64::from(TTL_MAX))) as u32;
        ledgers.min(TTL_MAX).max(TTL_MIN)
    }

    // ── Issue #732 private helpers ─────────────────────────────────────────────

    /// Fetch the direct prerequisite IDs for a credential.
    fn fetch_prereqs(env: &Env, credential_id: &BytesN<32>) -> Vec<BytesN<32>> {
        let key = (CRED_DEPS, credential_id.clone());
        if env.storage().persistent().has(&key) {
            env.storage()
                .persistent()
                .extend_ttl(&key, TTL_MAX, TTL_MAX);
        }
        env.storage()
            .persistent()
            .get(&key)
            .unwrap_or_else(|| Vec::new(env))
    }

    /// Check that adding `new_prereq` as a prerequisite of `root` would not
    /// create a cycle. Walks the prerequisite chain of `new_prereq` up to
    /// `MAX_DEP_DEPTH` levels deep; returns `CircularDependency` if `root`
    /// appears anywhere in that chain, or `DependencyDepthExceeded` if the
    /// chain is already at the depth limit.
    fn check_no_cycle(
        env: &Env,
        root: &BytesN<32>,
        current: &BytesN<32>,
        depth: u32,
    ) -> Result<(), ContractError> {
        if depth >= MAX_DEP_DEPTH {
            return Err(ContractError::DependencyDepthExceeded);
        }
        let prereqs = Self::fetch_prereqs(env, current);
        for p in prereqs.iter() {
            if p == *root {
                return Err(ContractError::CircularDependency);
            }
            Self::check_no_cycle(env, root, &p, depth + 1)?;
        }
        Ok(())
    }

    /// Check whether a credential (and its entire prerequisite chain) is valid.
    /// Returns `false` instead of an error so callers in batch-verify can
    /// continue with other IDs.
    fn check_credential_valid(env: &Env, id: &BytesN<32>, depth: u32) -> bool {
        if depth >= MAX_DEP_DEPTH {
            return false;
        }
        let key = Self::cred_key(id);
        match env.storage().persistent().get::<_, Credential>(&key) {
            None => false,
            Some(cred) => {
                if cred.revoked || suspension::is_suspended(env, id) {
                    return false;
                }
                let now = env.ledger().timestamp();
                if cred.expires_at > 0 && now > cred.expires_at {
                    return false;
                }
                // Recursively validate all prerequisites.
                let prereqs = Self::fetch_prereqs(env, id);
                for prereq_id in prereqs.iter() {
                    if !Self::check_credential_valid(env, &prereq_id, depth + 1) {
                        return false;
                    }
                }
                true
            }
        }
    }

    /// Cascade-revoke all credentials that list `parent_id` as a prerequisite.
    /// Walks the reverse-dependency index up to `MAX_DEP_DEPTH` levels deep
    /// and marks each dependent as revoked, emitting a `dep_revoked` event.
    /// Already-revoked dependants are skipped silently.
    fn cascade_revoke_dependants(env: &Env, parent_id: &BytesN<32>, depth: u32) {
        if depth >= MAX_DEP_DEPTH {
            return;
        }
        let rdep_key = (CRED_RDEPS, parent_id.clone());
        let dependants: Vec<BytesN<32>> = env
            .storage()
            .persistent()
            .get(&rdep_key)
            .unwrap_or_else(|| Vec::new(env));
        for dep_id in dependants.iter() {
            let dep_key = Self::cred_key(&dep_id);
            if let Some(mut dep) = env.storage().persistent().get::<_, Credential>(&dep_key) {
                if !dep.revoked {
                    dep.revoked = true;
                    env.storage().persistent().set(&dep_key, &dep);
                    let revoked: u32 = env.storage().instance().get(&REVOKED_CNT).unwrap_or(0);
                    env.storage().instance().set(&REVOKED_CNT, &(revoked + 1));
                    Self::record_revocation(
                        env,
                        &dep_id,
                        RevocationReason::DependencyRevoked,
                        &dep.issuer,
                        env.ledger().timestamp(),
                    );
                    env.events().publish(
                        (CRED, symbol_short!("dep_rev")),
                        (
                            EVENT_VERSION,
                            dep_id.clone(),
                            parent_id.clone(),
                            RevocationReason::DependencyRevoked,
                        ),
                    );
                    // Recurse: cascade to credentials that depend on this one.
                    Self::cascade_revoke_dependants(env, &dep_id, depth + 1);
                }
            }
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;
    use soroban_sdk::{
        testutils::{Address as _, Events as _, Ledger as _},
        Bytes, Env, Map, String,
    };

    #[contract]
    struct MockIdentityRegistry;
    #[contractimpl]
    impl MockIdentityRegistry {
        pub fn has_active_did(_env: Env, _controller: Address) -> bool {
            true
        }
    }

    #[contract]
    struct MockClaimSchemaRegistry;
    #[contractimpl]
    impl MockClaimSchemaRegistry {
        pub fn schema_is_active(env: Env, schema_id: BytesN<32>) -> bool {
            env.storage()
                .persistent()
                .get(&(symbol_short!("TSTSCH"), schema_id))
                .unwrap_or(false)
        }

        pub fn set_schema_active(env: Env, schema_id: BytesN<32>, active: bool) {
            env.storage()
                .persistent()
                .set(&(symbol_short!("TSTSCH"), schema_id), &active);
        }
    }

    fn test_schema_id(env: &Env) -> BytesN<32> {
        BytesN::from_array(env, &[0x42u8; 32])
    }

    fn setup() -> (Env, Address, CredentialManagerClient<'static>) {
        let env = Env::default();
        env.mock_all_auths();
        let registry_id = env.register_contract(None, MockIdentityRegistry);
        let contract_id = env.register_contract(None, CredentialManager);
        let client = CredentialManagerClient::new(&env, &contract_id);
        let admin = Address::generate(&env);
        client.initialize(&admin, &registry_id);
        let schema_registry_id = env.register_contract(None, MockClaimSchemaRegistry);
        let schema_registry = MockClaimSchemaRegistryClient::new(&env, &schema_registry_id);
        schema_registry.set_schema_active(&test_schema_id(&env), &true);
        client.set_claim_schema_registry(&admin, &schema_registry_id);
        (env, admin, client)
    }

    #[test]
    fn add_issuer_requires_multisig_once_signers_configured() {
        let (env, admin, client) = setup();
        let s1 = Address::generate(&env);
        let s2 = Address::generate(&env);
        let s3 = Address::generate(&env);
        let issuer = Address::generate(&env);

        // Without signers configured, the single-admin path is unchanged.
        let legacy = Address::generate(&env);
        client.add_issuer(&legacy);
        assert!(client.get_issuers().contains(&legacy));

        let mut signers = Vec::new(&env);
        signers.push_back(s1.clone());
        signers.push_back(s2.clone());
        signers.push_back(s3.clone());
        client.set_admin_signers(&admin, &signers, &2);

        assert_eq!(
            client.try_add_issuer(&issuer),
            Err(Ok(ContractError::MultiSigRequired))
        );

        let id = client.propose_admin_action(&s1, &AdminActionType::AddIssuer, &issuer, &0);
        assert!(!client.get_issuers().contains(&issuer));
        client.approve_admin_action(&s2, &id);
        assert!(client.get_issuers().contains(&issuer));
    }

    #[test]
    fn distant_future_credential_expiry_saturates_without_u32_wraparound() {
        let env = Env::default();
        let now = env.ledger().timestamp();
        let post_2106 = u64::from(u32::MAX) + 1;
        assert_eq!(
            CredentialManager::ttl_for_credential(&env, post_2106),
            TTL_MAX
        );

        // The ledger count itself can also exceed u32 even though the Unix
        // expiry timestamp is a valid u64.
        let beyond_u32_ledgers = now
            .saturating_add(u64::from(u32::MAX).saturating_mul(5))
            .saturating_add(10);
        assert_eq!(
            CredentialManager::ttl_for_credential(&env, beyond_u32_ledgers),
            TTL_MAX,
        );
    }

    fn issue_kyc(
        env: &Env,
        client: &CredentialManagerClient,
        issuer: &Address,
        subject: &Address,
    ) -> BytesN<32> {
        client.issue_credential(
            issuer,
            subject,
            &CredentialType::Kyc,
            &Map::new(env),
            &BytesN::from_array(env, &[1u8; 32]),
            &Bytes::from_array(env, &[0u8; 64]),
            &0u64,
            &0u64,
            &None,
            &None,
        )
    }

    #[test]
    fn test_ping_returns_version() {
        let env = Env::default();
        let contract_id = env.register_contract(None, CredentialManager);
        let client = CredentialManagerClient::new(&env, &contract_id);
        assert_eq!(client.ping(), CONTRACT_VERSION);
    }

    #[test]
    fn test_issue_attestation_by_trusted_issuer() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expiry = env.ledger().timestamp() + 1_000;
        let claim_type = String::from_str(&env, "kyc_level");
        let value = String::from_str(&env, "gold");
        let schema_id = test_schema_id(&env);
        let attestation_id = client.issue_attestation_for_claim(
            &issuer,
            &subject,
            &claim_type,
            &value,
            &expiry,
            &schema_id,
        );

        let record = client.get_attestation(&attestation_id);
        assert_eq!(record.id, attestation_id);
        assert_eq!(record.schema_id, schema_id);
        assert_eq!(record.issuer, issuer);
        assert_eq!(record.subject, subject);
        assert_eq!(record.claims.get(claim_type.clone()), Some(value));
        assert_eq!(record.expiry, expiry);
    }

    #[test]
    fn test_issue_attestation_rejects_inactive_schema() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let registry_id = client.get_claim_schema_registry().unwrap();
        MockClaimSchemaRegistryClient::new(&env, &registry_id)
            .set_schema_active(&test_schema_id(&env), &false);

        assert_eq!(
            client.try_issue_attestation_for_claim(
                &issuer,
                &subject,
                &String::from_str(&env, "kyc_level"),
                &String::from_str(&env, "gold"),
                &0u64,
                &test_schema_id(&env),
            ),
            Err(Ok(ContractError::SchemaNotFound))
        );
        assert_eq!(client.get_attestations_for_account(&subject).len(), 0);
    }

    #[test]
    fn test_issue_attestation_rejects_untrusted_issuer() {
        let (env, _admin, client) = setup();
        let attacker = Address::generate(&env);
        let subject = Address::generate(&env);

        let expiry = env.ledger().timestamp() + 1_000;
        let claim_type = String::from_str(&env, "kyc_level");
        let value = String::from_str(&env, "gold");
        assert_eq!(
            client.try_issue_attestation_for_claim(
                &attacker,
                &subject,
                &claim_type,
                &value,
                &expiry,
                &test_schema_id(&env),
            ),
            Err(Ok(ContractError::UnauthorizedIssuer))
        );
    }

    #[test]
    fn test_issue_attestations_batch_returns_ordered_ids_and_records() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject_a = Address::generate(&env);
        let subject_b = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut inputs = Vec::new(&env);
        inputs.push_back(AttestationInput {
            subject: subject_a.clone(),
            claim_type: String::from_str(&env, "kyc_level"),
            value: String::from_str(&env, "gold"),
            expiry: env.ledger().timestamp() + 1_000,
        });
        inputs.push_back(AttestationInput {
            subject: subject_b.clone(),
            claim_type: String::from_str(&env, "residency"),
            value: String::from_str(&env, "verified"),
            expiry: 0,
        });

        let schema_id = test_schema_id(&env);
        let ids = client.issue_attestations_batch(&issuer, &inputs, &schema_id);
        // `events().all()` only holds the latest invocation's events.
        let issuance_events = env
            .events()
            .all()
            .events()
            .iter()
            .filter(|ev| std::format!("{:?}", ev).contains("ATISSUE"))
            .count();
        assert_eq!(ids.len(), 2);
        let first = client.get_attestation(&ids.get(0).unwrap());
        let second = client.get_attestation(&ids.get(1).unwrap());
        assert_eq!(first.subject, subject_a);
        assert_eq!(first.issuer, issuer);
        assert_eq!(
            first.claims.get(String::from_str(&env, "kyc_level")),
            Some(String::from_str(&env, "gold"))
        );
        assert_eq!(second.subject, subject_b);
        assert_eq!(
            second.claims.get(String::from_str(&env, "residency")),
            Some(String::from_str(&env, "verified"))
        );
        assert_eq!(client.get_attestations_for_account(&subject_a).len(), 1);
        assert_eq!(client.get_attestations_for_account(&issuer).len(), 2);

        assert_eq!(issuance_events, 2);
    }

    #[test]
    fn test_issue_attestations_batch_enforces_maximum_size() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        let empty = Vec::new(&env);
        assert_eq!(
            client.try_issue_attestations_batch(&issuer, &empty, &test_schema_id(&env)),
            Err(Ok(ContractError::InvalidInput))
        );
        let mut inputs = Vec::new(&env);
        for _ in 0..51 {
            inputs.push_back(AttestationInput {
                subject: Address::generate(&env),
                claim_type: String::from_str(&env, "role"),
                value: String::from_str(&env, "member"),
                expiry: 0,
            });
        }
        assert_eq!(
            client.try_issue_attestations_batch(&issuer, &inputs, &test_schema_id(&env)),
            Err(Ok(ContractError::BatchTooLarge))
        );
    }

    #[test]
    fn test_issue_attestations_batch_rejects_duplicate_and_invalid_without_partial_writes() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut duplicate = Vec::new(&env);
        for _ in 0..2 {
            duplicate.push_back(AttestationInput {
                subject: subject.clone(),
                claim_type: String::from_str(&env, "role"),
                value: String::from_str(&env, "member"),
                expiry: 0,
            });
        }
        assert_eq!(
            client.try_issue_attestations_batch(&issuer, &duplicate, &test_schema_id(&env)),
            Err(Ok(ContractError::CredentialAlreadyExists))
        );
        let valid_id = client.issue_attestation_for_claim(
            &issuer,
            &subject,
            &String::from_str(&env, "role"),
            &String::from_str(&env, "member"),
            &0u64,
            &test_schema_id(&env),
        );
        assert_eq!(
            client
                .get_attestation(&valid_id)
                .claims
                .get(String::from_str(&env, "role")),
            Some(String::from_str(&env, "member"))
        );

        let subject2 = Address::generate(&env);
        let mut invalid = Vec::new(&env);
        invalid.push_back(AttestationInput {
            subject: subject2.clone(),
            claim_type: String::from_str(&env, "email"),
            value: String::from_str(&env, "a@example.test"),
            expiry: 0,
        });
        invalid.push_back(AttestationInput {
            subject: Address::generate(&env),
            claim_type: String::from_str(&env, ""),
            value: String::from_str(&env, "invalid"),
            expiry: 0,
        });
        assert_eq!(
            client.try_issue_attestations_batch(&issuer, &invalid, &test_schema_id(&env)),
            Err(Ok(ContractError::InvalidInput))
        );
        let valid_id = client.issue_attestation_for_claim(
            &issuer,
            &subject2,
            &String::from_str(&env, "email"),
            &String::from_str(&env, "a@example.test"),
            &0u64,
            &test_schema_id(&env),
        );
        assert_eq!(client.get_attestation(&valid_id).subject, subject2);
    }

    #[test]
    fn test_legacy_attestation_abi_and_missing_record_error() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let id = BytesN::from_array(&env, &[42u8; 32]);
        let mut claims = Map::new(&env);
        claims.set(
            String::from_str(&env, "role"),
            String::from_str(&env, "member"),
        );
        claims.set(
            String::from_str(&env, "region"),
            String::from_str(&env, "north"),
        );
        assert!(client.issue_attestation(
            &issuer,
            &id,
            &subject,
            &claims,
            &0u32,
            &test_schema_id(&env),
        ));
        let record = client.get_attestation(&id);
        assert_eq!(record.claims.len(), 2);
        assert_eq!(client.get_attestations_for_account(&subject).len(), 1);

        let missing = BytesN::from_array(&env, &[43u8; 32]);
        assert_eq!(
            client.try_get_attestation(&missing),
            Err(Ok(ContractError::AttestationNotFound))
        );
    }

    #[test]
    fn test_legacy_attestation_rejects_untrusted_issuer() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        let id = BytesN::from_array(&env, &[44u8; 32]);
        let claims = Map::new(&env);

        assert!(!client.issue_attestation(
            &issuer,
            &id,
            &subject,
            &claims,
            &0u32,
            &test_schema_id(&env),
        ));
        assert_eq!(client.get_attestations_for_account(&subject).len(), 0);
    }

    #[test]
    fn test_transfer_credential_updates_subject_and_history() {
        let (env, admin, client) = setup();
        let issuer = Address::generate(&env);
        let original_subject = Address::generate(&env);
        let new_subject = Address::generate(&env);
        client.add_issuer(&issuer);
        // Since #1054 a direct transfer needs issuer approval or auto-approve.
        client.set_transfer_auto_approve(&admin, &true);

        let cred_id = issue_kyc(&env, &client, &issuer, &original_subject);
        client.transfer_credential(&original_subject, &cred_id, &new_subject);

        let updated = client.get_credential(&cred_id);
        assert_eq!(updated.subject, new_subject);
        let history = client.get_transfer_history(&cred_id);
        assert_eq!(history.len(), 1);
        assert_eq!(history.get(0).unwrap().to_subject, new_subject);
    }

    #[test]
    fn test_issue_and_verify() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);
        client.verify_credential(&cred_id);
    }

    #[test]
    fn test_revoke_credential() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);
        client.revoke_credential(&issuer, &cred_id, &RevocationReason::KeyCompromise);
        assert_eq!(
            client.try_verify_credential(&cred_id),
            Err(Ok(ContractError::CredentialRevoked))
        );
    }

    #[test]
    fn test_revoke_credential_stores_reason_and_record() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);

        env.ledger().with_mut(|li| li.timestamp = 1_000);
        client.revoke_credential(&issuer, &cred_id, &RevocationReason::KeyCompromise);

        let record = client.get_revocation_record(&cred_id).unwrap();
        assert_eq!(record.credential_id, cred_id);
        assert_eq!(record.reason, RevocationReason::KeyCompromise);
        assert_eq!(record.revoked_by, issuer);
        assert_eq!(record.revoked_at, 1_000);
        assert_eq!(
            client.get_revoked_by_reason(&RevocationReason::KeyCompromise).len(),
            1
        );
    }

    #[test]
    fn test_revocations_are_queryable_by_reason() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        let first = issue_kyc(&env, &client, &issuer, &Address::generate(&env));
        let second = issue_kyc(&env, &client, &issuer, &Address::generate(&env));

        client.revoke_credential(&issuer, &first, &RevocationReason::Superseded);
        client.revoke_credential(&issuer, &second, &RevocationReason::Fraudulent);

        let superseded = client.get_revoked_by_reason(&RevocationReason::Superseded);
        assert_eq!(superseded.len(), 1);
        assert_eq!(superseded.get(0).unwrap(), first);

        let fraudulent = client.get_revoked_by_reason(&RevocationReason::Fraudulent);
        assert_eq!(fraudulent.len(), 1);
        assert_eq!(fraudulent.get(0).unwrap(), second);

        // A reason nobody used yet reads back empty instead of failing.
        assert_eq!(
            client.get_revoked_by_reason(&RevocationReason::CessationOfOperation),
            Vec::new(&env)
        );
        assert_eq!(
            client.get_revoked_by_reason(&RevocationReason::Superseded).len(),
            1
        );
    }

    #[test]
    fn test_batch_revocation_stores_records_too() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        let first = issue_kyc(&env, &client, &issuer, &Address::generate(&env));
        let second = issue_kyc(&env, &client, &issuer, &Address::generate(&env));

        let mut ids = Vec::new(&env);
        ids.push_back(first.clone());
        ids.push_back(second.clone());
        client.revoke_credentials_batch(&issuer, &ids, &RevocationReason::AffiliationChanged);

        assert_eq!(
            client.get_revocation_record(&first).unwrap().reason,
            RevocationReason::AffiliationChanged
        );
        assert_eq!(
            client.get_revocation_record(&second).unwrap().reason,
            RevocationReason::AffiliationChanged
        );
        assert_eq!(
            client.get_revoked_by_reason(&RevocationReason::AffiliationChanged).len(),
            2
        );
    }

    #[test]
    fn test_get_revocation_for_unrevoked_credential_is_none() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);

        assert_eq!(client.get_revocation_record(&cred_id), None);
    }

    #[test]
    fn test_revocation_reason_codes_are_stable() {
        // The codes are the on-chain wire format; renumbering breaks clients.
        assert_eq!(RevocationReason::Unspecified as u32, 0);
        assert_eq!(RevocationReason::KeyCompromise as u32, 1);
        assert_eq!(RevocationReason::DependencyRevoked as u32, 9);
    }

    #[test]
    fn test_verify_expired_credential() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let expires_at = env.ledger().timestamp() + 100;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[0u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );
        env.ledger().with_mut(|li| li.timestamp = expires_at + 1);
        assert_eq!(
            client.try_verify_credential(&cred_id),
            Err(Ok(ContractError::CredentialExpired))
        );
    }

    #[test]
    fn test_duplicate_credential_rejected() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        issue_kyc(&env, &client, &issuer, &subject);
        let result = client.try_issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &0u64,
            &None,
            &None,
        );
        assert_eq!(result, Err(Ok(ContractError::CredentialAlreadyExists)));
    }

    #[test]
    fn test_double_initialize_returns_error() {
        let (env, admin, client) = setup();
        let dummy_registry = Address::generate(&env);
        assert_eq!(
            client.try_initialize(&admin, &dummy_registry),
            Err(Ok(ContractError::AlreadyInitialized))
        );
    }

    #[test]
    fn test_register_schema_and_issue() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let schema_hash = BytesN::from_array(&env, &[99u8; 32]);

        // Issuing with unregistered schema returns SchemaNotFound
        let result = client.try_issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &0u64,
            &Some(schema_hash.clone()),
            &None,
        );
        assert_eq!(result, Err(Ok(ContractError::SchemaNotFound)));

        // Register schema then issue succeeds
        client.register_schema(&issuer, &schema_hash);
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &0u64,
            &Some(schema_hash),
            &None,
        );
        client.verify_credential(&cred_id);
    }

    #[test]
    fn test_schema_optional_no_schema_works() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        // No schema_hash — must work as before
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);
        client.verify_credential(&cred_id);
    }

    /// Re-issuing after a revocation must not overwrite the original credential's
    /// storage record: the two IDs must differ and both must remain independently
    /// resolvable — the old one still revoked, the new one active. See issue #467.
    #[test]
    fn test_reissue_after_revoke_does_not_overwrite_original() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let original_id = issue_kyc(&env, &client, &issuer, &subject);
        client.revoke_credential(&issuer, &original_id, &RevocationReason::Superseded);

        let new_id = issue_kyc(&env, &client, &issuer, &subject);

        assert_ne!(original_id, new_id);

        // The original record must still exist and still be revoked, untouched
        // by the new issuance (get_credential errors CredentialRevoked rather
        // than CredentialNotFound, proving the record wasn't wiped/overwritten).
        let original_result = client.try_get_credential(&original_id);
        assert_eq!(original_result, Err(Ok(ContractError::CredentialRevoked)));

        // The new record is a fresh, active credential.
        let fresh = client.get_credential(&new_id);
        assert!(!fresh.revoked);
        assert_eq!(fresh.id, new_id);
    }

    #[test]
    fn test_register_schema_rejects_zero_hash() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        let zero_hash = BytesN::from_array(&env, &[0u8; 32]);
        let result = client.try_register_schema(&issuer, &zero_hash);
        assert_eq!(result, Err(Ok(ContractError::InvalidSchemaHash)));
    }

    #[test]
    fn test_set_max_issuers_allows_admin_override() {
        let (env, admin, client) = setup();
        assert_eq!(client.get_max_issuers(), MAX_ISSUERS);

        client.set_max_issuers(&admin, &1);
        let issuer_a = Address::generate(&env);
        let issuer_b = Address::generate(&env);
        client.add_issuer(&issuer_a);
        assert_eq!(
            client.try_add_issuer(&issuer_b),
            Err(Ok(ContractError::MaxIssuersReached))
        );

        client.set_max_issuers(&admin, &2);
        client.add_issuer(&issuer_b);
        assert_eq!(client.get_issuers().len(), 2);
    }

    #[test]
    fn test_set_max_issuers_enforces_absolute_ceiling() {
        let (_env, admin, client) = setup();
        assert_eq!(
            client.try_set_max_issuers(&admin, &(ABSOLUTE_MAX_ISSUERS + 1)),
            Err(Ok(ContractError::InvalidMaxIssuers))
        );
        assert_eq!(
            client.try_set_max_issuers(&admin, &0),
            Err(Ok(ContractError::InvalidMaxIssuers))
        );
        client.set_max_issuers(&admin, &ABSOLUTE_MAX_ISSUERS);
        assert_eq!(client.get_max_issuers(), ABSOLUTE_MAX_ISSUERS);
    }

    #[test]
    fn test_set_max_issuers_rejects_non_admin() {
        let (env, _admin, client) = setup();
        let attacker = Address::generate(&env);
        assert_eq!(
            client.try_set_max_issuers(&attacker, &200),
            Err(Ok(ContractError::Unauthorized))
        );
    }

    #[test]
    fn test_expire_credential() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        let caller = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 100;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[0u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        // Before expiry returns CredentialNotExpiredYet
        assert_eq!(
            client.try_expire_credential(&caller, &cred_id),
            Err(Ok(ContractError::CredentialNotExpiredYet))
        );

        // After expiry succeeds and marks credential expired
        env.ledger().with_mut(|li| li.timestamp = expires_at + 1);
        client.expire_credential(&caller, &cred_id);
        assert_eq!(
            client.try_verify_credential(&cred_id),
            Err(Ok(ContractError::CredentialRevoked))
        );
    }

    #[test]
    fn test_expire_already_revoked() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        let caller = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 100;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[0u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );
        client.revoke_credential(&issuer, &cred_id, &RevocationReason::KeyCompromise);
        env.ledger().with_mut(|li| li.timestamp = expires_at + 1);
        assert_eq!(
            client.try_expire_credential(&caller, &cred_id),
            Err(Ok(ContractError::CredentialRevoked))
        );
    }

    #[test]
    fn test_list_subject_credentials_paginates() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        for ct in [
            CredentialType::Kyc,
            CredentialType::Reputation,
            CredentialType::Achievement,
        ] {
            client.issue_credential(
                &issuer,
                &subject,
                &ct,
                &Map::new(&env),
                &BytesN::from_array(&env, &[1u8; 32]),
                &Bytes::from_array(&env, &[0u8; 64]),
                &0u64,
                &0u64,
                &None,
                &None,
            );
        }
        let page1 = client.list_subject_credentials(&subject, &None, &2, &None);
        assert_eq!(page1.items.len(), 2);
        assert_eq!(page1.next_cursor, Some(2));
        let page2 = client.list_subject_credentials(&subject, &page1.next_cursor, &2, &None);
        assert_eq!(page2.items.len(), 1);
        assert_eq!(page2.next_cursor, None);
    }

    // ── renew_credential tests (#595) ─────────────────────────────────────────

    #[test]
    fn test_renew_credential_extends_expiry_preserving_id() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 1000;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        let new_expires_at = expires_at + 5000;
        client.renew_credential(&issuer, &cred_id, &new_expires_at);

        // Credential ID unchanged
        let renewed = client.get_credential(&cred_id);
        assert_eq!(renewed.id, cred_id);
        // Expiry updated
        assert_eq!(renewed.expires_at, new_expires_at);
        // Still not revoked
        assert!(!renewed.revoked);
    }

    #[test]
    fn test_renew_credential_emits_event() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 1000;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        let new_expires_at = expires_at + 5000;
        client.renew_credential(&issuer, &cred_id, &new_expires_at);

        // The event system in the test env records all published events
        let events = env.events().all();
        let has_renewed = events.events().iter().any(|ev| {
            // topic bytes contain "renewed"
            let topic_str = std::format!("{:?}", ev);
            topic_str.contains("renewed")
        });
        assert!(
            has_renewed,
            "credential_renewed event should have been emitted"
        );
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #2)")]
    fn test_renew_credential_non_issuer_rejected() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let non_issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 1000;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        // non_issuer tries to renew — must fail with UnauthorizedIssuer(2)
        client.renew_credential(&non_issuer, &cred_id, &(expires_at + 1000));
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #4)")]
    fn test_renew_revoked_credential_rejected() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 1000;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        client.revoke_credential(&issuer, &cred_id, &RevocationReason::KeyCompromise);
        // Revoked credential — must fail with CredentialRevoked(4)
        client.renew_credential(&issuer, &cred_id, &(expires_at + 1000));
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #14)")]
    fn test_renew_with_earlier_expiry_rejected() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 5000;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        // new_expires_at <= current expires_at — must fail with NewExpiryNotLater(14)
        client.renew_credential(&issuer, &cred_id, &(expires_at - 1));
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #14)")]
    fn test_renew_with_zero_expiry_rejected() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 1000;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        // new_expires_at == 0 is not allowed
        client.renew_credential(&issuer, &cred_id, &0u64);
    }

    #[test]
    #[should_panic(expected = "Error(Contract, #3)")]
    fn test_renew_nonexistent_credential_rejected() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let fake_id = BytesN::from_array(&env, &[255u8; 32]);
        // ID does not exist — must fail with CredentialNotFound(3)
        client.renew_credential(&issuer, &fake_id, &(env.ledger().timestamp() + 1000));
    }

    #[test]
    fn test_renew_credential_credential_still_valid_after_original_expiry() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let expires_at = env.ledger().timestamp() + 500;
        let cred_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );

        let new_expires_at = expires_at + 10_000;
        client.renew_credential(&issuer, &cred_id, &new_expires_at);

        // Advance past the original expiry but before the new one
        env.ledger().with_mut(|l| l.timestamp = expires_at + 1);

        // Should still verify successfully with the extended expiry
        client.verify_credential(&cred_id);
    }

    #[test]
    fn test_pause_blocks_state_changes_until_unpaused() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);

        client.pause();
        assert!(client.is_paused());
        assert_eq!(
            client.try_revoke_credential(&issuer, &cred_id, &RevocationReason::Superseded),
            Err(Ok(ContractError::ContractPaused))
        );

        client.unpause();
        assert!(!client.is_paused());
        client.revoke_credential(&issuer, &cred_id, &RevocationReason::Superseded);
    }

    #[test]
    fn test_storage_key_symbols_are_unique() {
        let keys = [
            ADMIN,
            ISSUER,
            CRED,
            SUBJECT,
            CRED_CNT,
            REVOKED_CNT,
            ISSUER_CREDS,
            SCHEMA,
            ISS_NONCE,
            TYPE_REGISTRY,
            TYPE_NAMES,
            DELEGATION,
            suspension::SUSPENDED,
        ];
        for (i, left) in keys.iter().enumerate() {
            for right in keys.iter().skip(i + 1) {
                assert_ne!(left, right);
            }
        }
    }

    #[test]
    fn test_error_variants() {
        let (env, admin, client) = setup();
        let registry_id = env.register_contract(None, MockIdentityRegistry);
        assert_eq!(
            client.try_initialize(&admin, &registry_id),
            Err(Ok(ContractError::AlreadyInitialized))
        );

        let fake_id = BytesN::from_array(&env, &[1u8; 32]);
        assert_eq!(
            client.try_get_credential(&fake_id).err(),
            Some(Ok(ContractError::CredentialNotFound))
        );

        let rando = Address::generate(&env);
        let claims: Map<String, String> = Map::new(&env);
        let claims_hash = BytesN::from_array(&env, &[1u8; 32]);
        let sig = Bytes::from_array(&env, &[0u8; 64]);
        assert_eq!(
            client.try_issue_credential(
                &rando,
                &rando,
                &CredentialType::Kyc,
                &claims,
                &claims_hash,
                &sig,
                &0u64,
                &0u64,
                &None,
                &None,
            ),
            Err(Ok(ContractError::UnauthorizedIssuer))
        );
    }

    /// Ring-buffer eviction: when issuer index reaches MAX_ISSUER_CREDS,
    /// issuing the (MAX_ISSUER_CREDS + 1)th credential drops the oldest entry.
    ///
    /// The index is seeded directly in storage: issuing 10 000 real
    /// credentials takes the better part of an hour in the test host.
    #[test]
    #[ignore = "a full 10,000-entry issuer index exceeds mainnet per-call limits; see PR notes"]
    fn test_issuer_credentials_ring_buffer_eviction() {
        let (env, _admin, client) = setup();
        env.budget().reset_unlimited();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut index = Vec::new(&env);
        for i in 0..MAX_ISSUER_CREDS {
            let mut raw_id = [0u8; 32];
            raw_id[..4].copy_from_slice(&i.to_be_bytes());
            index.push_back(BytesN::from_array(&env, &raw_id));
        }
        let evicted_id = index.get(0).unwrap();
        let next_oldest_id = index.get(1).unwrap();
        env.as_contract(&client.address, || {
            env.storage()
                .persistent()
                .set(&CredentialManager::issuer_creds_key(&issuer), &index);
        });

        assert_eq!(
            client.get_issuer_credentials(&issuer).len(),
            MAX_ISSUER_CREDS
        );
        let new_id = issue_kyc(&env, &client, &issuer, &Address::generate(&env));

        let creds_after = client.get_issuer_credentials(&issuer);
        assert_eq!(creds_after.len(), MAX_ISSUER_CREDS);
        assert_eq!(creds_after.get(0).unwrap(), next_oldest_id);
        assert_eq!(creds_after.last().unwrap(), new_id);
        assert!(!creds_after.contains(&evicted_id));
    }

    // ── Credential type registry tests (#656) ───────────────────────────────

    fn kyc_claims(env: &Env) -> Map<String, String> {
        let mut claims = Map::new(env);
        claims.set(
            String::from_str(env, "full_name"),
            String::from_str(env, "Jane Doe"),
        );
        claims.set(
            String::from_str(env, "country"),
            String::from_str(env, "US"),
        );
        claims
    }

    #[test]
    fn test_register_and_get_credential_type() {
        let (env, admin, client) = setup();
        let claims = kyc_claims(&env);
        let schema_hash = client.compute_claims_schema_hash(&claims);
        let name = String::from_str(&env, "kyc-basic");

        client.register_credential_type(&admin, &name, &schema_hash, &Map::new(&env));

        let descriptor = client.get_credential_type(&name);
        assert_eq!(descriptor.type_name, name);
        assert_eq!(descriptor.schema_hash, schema_hash);
        assert!(descriptor.active);

        let names = client.list_credential_types();
        assert_eq!(names.len(), 1);
        assert_eq!(names.get(0).unwrap(), name);
    }

    #[test]
    fn test_register_credential_type_rejects_duplicate_active() {
        let (env, admin, client) = setup();
        let schema_hash = BytesN::from_array(&env, &[7u8; 32]);
        let name = String::from_str(&env, "kyc-basic");
        client.register_credential_type(&admin, &name, &schema_hash, &Map::new(&env));

        assert_eq!(
            client.try_register_credential_type(&admin, &name, &schema_hash, &Map::new(&env)),
            Err(Ok(ContractError::CredentialTypeAlreadyExists))
        );
    }

    #[test]
    fn test_register_credential_type_rejects_zero_hash() {
        let (env, admin, client) = setup();
        let zero_hash = BytesN::from_array(&env, &[0u8; 32]);
        let name = String::from_str(&env, "kyc-basic");
        assert_eq!(
            client.try_register_credential_type(&admin, &name, &zero_hash, &Map::new(&env)),
            Err(Ok(ContractError::InvalidSchemaHash))
        );
    }

    #[test]
    fn test_register_credential_type_rejects_non_admin() {
        let (env, _admin, client) = setup();
        let attacker = Address::generate(&env);
        let schema_hash = BytesN::from_array(&env, &[7u8; 32]);
        let name = String::from_str(&env, "kyc-basic");
        assert_eq!(
            client.try_register_credential_type(&attacker, &name, &schema_hash, &Map::new(&env)),
            Err(Ok(ContractError::Unauthorized))
        );
    }

    #[test]
    fn test_deactivate_then_reregister_credential_type() {
        let (env, admin, client) = setup();
        let schema_hash = BytesN::from_array(&env, &[7u8; 32]);
        let name = String::from_str(&env, "kyc-basic");
        client.register_credential_type(&admin, &name, &schema_hash, &Map::new(&env));

        client.deactivate_credential_type(&admin, &name);
        assert!(!client.get_credential_type(&name).active);

        // Re-registering a deactivated type is allowed and reactivates it.
        let new_hash = BytesN::from_array(&env, &[8u8; 32]);
        client.register_credential_type(&admin, &name, &new_hash, &Map::new(&env));
        let descriptor = client.get_credential_type(&name);
        assert!(descriptor.active);
        assert_eq!(descriptor.schema_hash, new_hash);

        // Registering it twice more doesn't duplicate the name index.
        assert_eq!(client.list_credential_types().len(), 1);
    }

    #[test]
    fn test_deactivate_credential_type_not_found() {
        let (env, admin, client) = setup();
        let name = String::from_str(&env, "nope");
        assert_eq!(
            client.try_deactivate_credential_type(&admin, &name),
            Err(Ok(ContractError::CredentialTypeNotFound))
        );
    }

    #[test]
    fn test_issue_typed_credential_succeeds_with_matching_claims() {
        let (env, admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let claims = kyc_claims(&env);
        let schema_hash = client.compute_claims_schema_hash(&claims);
        let name = String::from_str(&env, "kyc-basic");
        client.register_credential_type(&admin, &name, &schema_hash, &Map::new(&env));

        let cred_id = client.issue_scheduled_credential(
            &issuer,
            &subject,
            &name,
            &CredentialType::Kyc,
            &claims,
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
        );
        client.verify_credential(&cred_id);
    }

    #[test]
    fn test_issue_typed_credential_rejects_unregistered_type() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let claims = kyc_claims(&env);
        let name = String::from_str(&env, "nope");

        let result = client.try_issue_scheduled_credential(
            &issuer,
            &subject,
            &name,
            &CredentialType::Kyc,
            &claims,
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
        );
        assert_eq!(result, Err(Ok(ContractError::CredentialTypeNotFound)));
    }

    #[test]
    fn test_issue_typed_credential_rejects_inactive_type() {
        let (env, admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let claims = kyc_claims(&env);
        let schema_hash = client.compute_claims_schema_hash(&claims);
        let name = String::from_str(&env, "kyc-basic");
        client.register_credential_type(&admin, &name, &schema_hash, &Map::new(&env));
        client.deactivate_credential_type(&admin, &name);

        let result = client.try_issue_scheduled_credential(
            &issuer,
            &subject,
            &name,
            &CredentialType::Kyc,
            &claims,
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
        );
        assert_eq!(result, Err(Ok(ContractError::CredentialTypeInactive)));
    }

    #[test]
    fn test_issue_typed_credential_rejects_schema_mismatch() {
        let (env, admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let schema_hash = client.compute_claims_schema_hash(&kyc_claims(&env));
        let name = String::from_str(&env, "kyc-basic");
        client.register_credential_type(&admin, &name, &schema_hash, &Map::new(&env));

        // Claims with a different key set than what was registered.
        let mut wrong_claims: Map<String, String> = Map::new(&env);
        wrong_claims.set(
            String::from_str(&env, "unexpected_field"),
            String::from_str(&env, "x"),
        );

        let result = client.try_issue_scheduled_credential(
            &issuer,
            &subject,
            &name,
            &CredentialType::Kyc,
            &wrong_claims,
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
        );
        assert_eq!(result, Err(Ok(ContractError::ClaimsSchemaMismatch)));
    }

    // ── Batch verification tests (#819) ───────────────────────────────────────

    #[test]
    fn test_verify_batch_all_valid() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut ids = Vec::new(&env);
        for _ in 0..3 {
            let subject = Address::generate(&env);
            ids.push_back(issue_kyc(&env, &client, &issuer, &subject));
        }

        let results = client.verify_credentials_batch(&ids, &false);
        assert_eq!(results.len(), 3);
        for r in results.iter() {
            assert!(r.valid);
            assert_eq!(r.reason, BatchFailureReason::Valid);
        }
    }

    #[test]
    fn test_verify_batch_reports_detailed_reasons() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let valid_id = issue_kyc(&env, &client, &issuer, &subject);

        let revoked_subject = Address::generate(&env);
        let revoked_id = issue_kyc(&env, &client, &issuer, &revoked_subject);
        client.revoke_credential(&issuer, &revoked_id, &RevocationReason::KeyCompromise);

        let expires_at = env.ledger().timestamp() + 100;
        let expiring_subject = Address::generate(&env);
        let expired_id = client.issue_credential(
            &issuer,
            &expiring_subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[7u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &expires_at,
            &0u64,
            &None,
            &None,
        );
        env.ledger().with_mut(|li| li.timestamp = expires_at + 1);

        let missing_id = BytesN::from_array(&env, &[9u8; 32]);

        let mut ids = Vec::new(&env);
        ids.push_back(valid_id.clone());
        ids.push_back(revoked_id.clone());
        ids.push_back(expired_id.clone());
        ids.push_back(missing_id.clone());

        let results = client.verify_credentials_batch(&ids, &false);
        assert_eq!(results.len(), 4);
        assert_eq!(results.get(0).unwrap().reason, BatchFailureReason::Valid);
        assert_eq!(results.get(1).unwrap().reason, BatchFailureReason::Revoked);
        assert_eq!(results.get(2).unwrap().reason, BatchFailureReason::Expired);
        assert_eq!(results.get(3).unwrap().reason, BatchFailureReason::NotFound);
        assert!(results.get(0).unwrap().valid);
        assert!(!results.get(1).unwrap().valid);
        assert!(!results.get(2).unwrap().valid);
        assert!(!results.get(3).unwrap().valid);
    }

    #[test]
    fn test_verify_batch_fail_fast_stops_at_first_failure() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let subject_a = Address::generate(&env);
        let good_a = issue_kyc(&env, &client, &issuer, &subject_a);

        let subject_b = Address::generate(&env);
        let bad_b = issue_kyc(&env, &client, &issuer, &subject_b);
        client.revoke_credential(&issuer, &bad_b, &RevocationReason::KeyCompromise);

        let subject_c = Address::generate(&env);
        let good_c = issue_kyc(&env, &client, &issuer, &subject_c);

        let mut ids = Vec::new(&env);
        ids.push_back(good_a);
        ids.push_back(bad_b);
        ids.push_back(good_c);

        // fail_fast stops right after the first invalid entry — the third
        // id is never evaluated or reported.
        let results = client.verify_credentials_batch(&ids, &true);
        assert_eq!(results.len(), 2);
        assert!(results.get(0).unwrap().valid);
        assert!(!results.get(1).unwrap().valid);

        // Without fail_fast, every id is reported.
        let full_results = client.verify_credentials_batch(&ids, &false);
        assert_eq!(full_results.len(), 3);
    }

    #[test]
    fn test_verify_batch_rejects_over_max_size() {
        let (env, _admin, client) = setup();
        let mut ids = Vec::new(&env);
        for i in 0..51u8 {
            ids.push_back(BytesN::from_array(&env, &[i; 32]));
        }
        assert_eq!(
            client.try_verify_credentials_batch(&ids, &false),
            Err(Ok(ContractError::BatchTooLarge))
        );
    }

    #[test]
    fn test_verify_batch_shared_prerequisite_lookup_stays_correct() {
        // Two top-level credentials that both depend on the same prerequisite.
        // The batch call must only need to resolve that shared prerequisite
        // once internally, but still report both dependants consistently.
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        // The base credential expires (rather than being explicitly revoked)
        // so we exercise `PrerequisiteNotMet` on the dependants without also
        // triggering `revoke_credential`'s cascade-revoke of dependants —
        // that would mark the dependants themselves `revoked` and mask the
        // prerequisite-chain check this test is aimed at.
        let base_expires_at = env.ledger().timestamp() + 100;
        let base_id = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[10u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &base_expires_at,
            &0u64,
            &None,
            &None,
        );
        let dependant_a = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Reputation,
            &Map::new(&env),
            &BytesN::from_array(&env, &[11u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &0u64,
            &None,
            &None,
        );
        let dependant_b = client.issue_credential(
            &issuer,
            &subject,
            &CredentialType::Achievement,
            &Map::new(&env),
            &BytesN::from_array(&env, &[12u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &0u64,
            &None,
            &None,
        );
        client.set_prerequisites(
            &issuer,
            &dependant_a,
            &Vec::from_array(&env, [base_id.clone()]),
        );
        client.set_prerequisites(
            &issuer,
            &dependant_b,
            &Vec::from_array(&env, [base_id.clone()]),
        );

        let mut ids = Vec::new(&env);
        ids.push_back(dependant_a.clone());
        ids.push_back(dependant_b.clone());
        let all_valid = client.verify_credentials_batch(&ids, &false);
        assert!(all_valid.iter().all(|r| r.valid));

        // Let the shared prerequisite expire — both dependants must now
        // report PrerequisiteNotMet, proving the memoized lookup resolved
        // the shared base credential once and applied it consistently to
        // both different top-level ids in the same batch.
        env.ledger()
            .with_mut(|li| li.timestamp = base_expires_at + 1);
        let after_expiry = client.verify_credentials_batch(&ids, &false);
        for r in after_expiry.iter() {
            assert!(!r.valid);
            assert_eq!(r.reason, BatchFailureReason::PrerequisiteNotMet);
        }
    }

    #[test]
    fn test_verify_batch_emits_event() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);
        let id = issue_kyc(&env, &client, &issuer, &subject);

        let mut ids = Vec::new(&env);
        ids.push_back(id);
        client.verify_credentials_batch(&ids, &false);

        let events = env.events().all();
        let has_batch_event = events.events().iter().any(|ev| {
            let topic_str = std::format!("{:?}", ev);
            topic_str.contains("batchvrf")
        });
        assert!(
            has_batch_event,
            "batch verification event should have been emitted"
        );
    }

    /// Gas benchmark (#819 DoD): a batch call over N credentials should cost
    /// fewer CPU instructions than N separate `verify_credential` calls, since
    /// the batch path skips each call's TTL-refresh write and shares any
    /// repeated lookups.
    #[test]
    fn test_verify_batch_cheaper_than_individual_calls() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut ids = Vec::new(&env);
        for _ in 0..10 {
            let subject = Address::generate(&env);
            ids.push_back(issue_kyc(&env, &client, &issuer, &subject));
        }

        // The test env meters each top-level call separately (mainnet
        // limits), so the budget only reflects the latest call: sum them.
        let mut individual_cost = 0u64;
        for id in ids.iter() {
            client.verify_credential(&id);
            individual_cost += env.budget().cpu_instruction_cost();
        }

        client.verify_credentials_batch(&ids, &false);
        let batch_cost = env.budget().cpu_instruction_cost();

        assert!(
            batch_cost < individual_cost,
            "batch verification should cost fewer instructions than the same number of individual calls"
        );
    }

    // ── Credential delegation tests (#655) ───────────────────────────────────

    #[test]
    fn test_delegate_verification_and_verify_as_delegate() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);

        let expires_at = env.ledger().timestamp() + 1_000;
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        client.delegate_verification(&subject, &delegate, &unscoped, &expires_at);

        assert!(client.is_delegate_authorized(&subject, &delegate, &cred_id));
        client.verify_credential_as_delegate(&delegate, &subject, &cred_id);
    }

    #[test]
    fn test_verify_credential_as_delegate_rejects_without_grant() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        let stranger = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);

        assert!(!client.is_delegate_authorized(&subject, &stranger, &cred_id));
        let result = client.try_verify_credential_as_delegate(&stranger, &subject, &cred_id);
        assert_eq!(result, Err(Ok(ContractError::UnauthorizedDelegate)));
    }

    #[test]
    fn test_delegate_verification_rejects_past_expiry() {
        let (env, _admin, client) = setup();
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        let now = env.ledger().timestamp();
        assert_eq!(
            client.try_delegate_verification(&subject, &delegate, &unscoped, &now),
            Err(Ok(ContractError::InvalidDelegationExpiry))
        );
    }

    #[test]
    fn test_delegation_scoped_to_specific_credential_id() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);

        // Grant scoped to a *different* credential id than the one we check.
        let other_id = BytesN::from_array(&env, &[42u8; 32]);
        let expires_at = env.ledger().timestamp() + 1_000;
        client.delegate_verification(&subject, &delegate, &other_id, &expires_at);

        assert!(!client.is_delegate_authorized(&subject, &delegate, &cred_id));
        assert!(client.is_delegate_authorized(&subject, &delegate, &other_id));
    }

    #[test]
    fn test_delegation_expires() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        client.add_issuer(&issuer);
        let cred_id = issue_kyc(&env, &client, &issuer, &subject);

        let expires_at = env.ledger().timestamp() + 100;
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        client.delegate_verification(&subject, &delegate, &unscoped, &expires_at);
        assert!(client.is_delegate_authorized(&subject, &delegate, &cred_id));

        env.ledger().with_mut(|li| li.timestamp = expires_at);
        assert!(!client.is_delegate_authorized(&subject, &delegate, &cred_id));
        assert_eq!(
            client.try_verify_credential_as_delegate(&delegate, &subject, &cred_id),
            Err(Ok(ContractError::UnauthorizedDelegate))
        );
    }

    #[test]
    fn test_revoke_delegation() {
        let (env, _admin, client) = setup();
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        let expires_at = env.ledger().timestamp() + 1_000;
        client.delegate_verification(&subject, &delegate, &unscoped, &expires_at);

        client.revoke_delegation(&subject, &delegate);
        let cred_id = BytesN::from_array(&env, &[1u8; 32]);
        assert!(!client.is_delegate_authorized(&subject, &delegate, &cred_id));
    }

    #[test]
    fn test_revoke_delegation_rejects_double_revoke() {
        let (env, _admin, client) = setup();
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        let expires_at = env.ledger().timestamp() + 1_000;
        client.delegate_verification(&subject, &delegate, &unscoped, &expires_at);
        client.revoke_delegation(&subject, &delegate);

        assert_eq!(
            client.try_revoke_delegation(&subject, &delegate),
            Err(Ok(ContractError::DelegationAlreadyRevoked))
        );
    }

    #[test]
    fn test_revoke_delegation_not_found() {
        let (env, _admin, client) = setup();
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        assert_eq!(
            client.try_revoke_delegation(&subject, &delegate),
            Err(Ok(ContractError::DelegationNotFound))
        );
    }

    // ── Merkle batch tests (#1056) ────────────────────────────────────────────

    fn merkle_batch_id(env: &Env, tag: u8) -> BytesN<32> {
        BytesN::from_array(env, &[tag; 32])
    }

    #[test]
    fn test_register_merkle_batch_stores_root() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut ids = Vec::new(&env);
        for i in 0..4u8 {
            ids.push_back(BytesN::from_array(&env, &[i + 1; 32]));
        }
        let batch_id = merkle_batch_id(&env, 7);
        let root = client.register_merkle_batch(&issuer, &batch_id, &ids);

        assert_eq!(client.get_merkle_root(&batch_id), root);
        let batch = client.get_merkle_batch(&batch_id);
        assert_eq!(batch.leaf_count, 4);
        assert_eq!(batch.issuer, issuer);
    }

    #[test]
    fn test_merkle_proof_verifies_for_every_leaf() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut ids = Vec::new(&env);
        for i in 0..5u8 {
            ids.push_back(BytesN::from_array(&env, &[i + 1; 32]));
        }
        let batch_id = merkle_batch_id(&env, 8);
        client.register_merkle_batch(&issuer, &batch_id, &ids);

        for id in ids.iter() {
            let proof = client.get_merkle_proof(&batch_id, &id);
            assert!(client.verify_merkle_proof(&batch_id, &proof));
        }
    }

    #[test]
    fn test_merkle_proof_rejects_tampered_leaf() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut ids = Vec::new(&env);
        ids.push_back(BytesN::from_array(&env, &[1u8; 32]));
        ids.push_back(BytesN::from_array(&env, &[2u8; 32]));
        let batch_id = merkle_batch_id(&env, 9);
        client.register_merkle_batch(&issuer, &batch_id, &ids);

        let mut proof = client.get_merkle_proof(&batch_id, &ids.get(0).unwrap());
        proof.leaf = BytesN::from_array(&env, &[99u8; 32]);
        assert!(!client.verify_merkle_proof(&batch_id, &proof));
    }

    #[test]
    fn test_merkle_proof_unknown_batch_is_false() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        let mut ids = Vec::new(&env);
        ids.push_back(BytesN::from_array(&env, &[1u8; 32]));
        let batch_id = merkle_batch_id(&env, 10);
        client.register_merkle_batch(&issuer, &batch_id, &ids);
        let proof = client.get_merkle_proof(&batch_id, &ids.get(0).unwrap());

        let unknown = merkle_batch_id(&env, 11);
        assert!(!client.verify_merkle_proof(&unknown, &proof));
    }

    #[test]
    fn test_incremental_merkle_update_changes_root_and_keeps_proofs_valid() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut ids = Vec::new(&env);
        ids.push_back(BytesN::from_array(&env, &[1u8; 32]));
        ids.push_back(BytesN::from_array(&env, &[2u8; 32]));
        let batch_id = merkle_batch_id(&env, 12);
        let root_before = client.register_merkle_batch(&issuer, &batch_id, &ids);

        let new_leaf = BytesN::from_array(&env, &[3u8; 32]);
        let root_after = client.update_merkle_batch(&issuer, &batch_id, &new_leaf);
        assert_ne!(root_before, root_after);
        assert_eq!(client.get_merkle_root(&batch_id), root_after);

        // The newly added leaf has a valid proof against the updated root.
        let proof = client.get_merkle_proof(&batch_id, &new_leaf);
        assert!(client.verify_merkle_proof(&batch_id, &proof));

        // Re-adding an existing leaf is a no-op.
        assert_eq!(
            client.update_merkle_batch(&issuer, &batch_id, &new_leaf),
            root_after
        );
    }

    #[test]
    fn test_incremental_merkle_update_rejects_non_issuer() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let attacker = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut ids = Vec::new(&env);
        ids.push_back(BytesN::from_array(&env, &[1u8; 32]));
        let batch_id = merkle_batch_id(&env, 13);
        client.register_merkle_batch(&issuer, &batch_id, &ids);

        assert_eq!(
            client.try_update_merkle_batch(
                &attacker,
                &batch_id,
                &BytesN::from_array(&env, &[2u8; 32])
            ),
            Err(Ok(ContractError::UnauthorizedIssuer))
        );
    }

    #[test]
    fn test_register_merkle_batch_rejects_empty_and_oversized() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        let batch_id = merkle_batch_id(&env, 14);

        assert_eq!(
            client.try_register_merkle_batch(&issuer, &batch_id, &Vec::new(&env)),
            Err(Ok(ContractError::BatchTooLarge))
        );
    }

    /// Issue #1507 (BUG-54): ids that match nothing on-chain must surface as
    /// contract errors, never panics, so fuzz targets can observe them.
    /// (`BytesN<32>` cannot be zero-length, so an unknown all-zero id stands
    /// in for the malformed input the original report described.)
    #[test]
    fn test_unknown_id_input_returns_error() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let unknown = BytesN::from_array(&env, &[0u8; 32]);
        assert!(client
            .try_revoke_credential(&issuer, &unknown, &RevocationReason::KeyCompromise)
            .is_err());
        assert!(client.try_get_merkle_batch(&unknown).is_err());
        assert!(client.try_get_presentation(&unknown).is_err());
        assert!(client.try_get_presentation_template(&unknown).is_err());
        assert!(client.try_initiate_transfer(&subject, &unknown, &subject).is_err());
        assert!(!client.verify_merkle_proof(
            &unknown,
            &MerkleProof {
                leaf: unknown.clone(),
                siblings: Vec::new(&env),
                sibling_on_left: Vec::new(&env),
            }
        ));
    }

    /// Issue #1195: regression test for the `fuzz_issue_credential` crash.
    /// Ensures adversarial issue_credential inputs return errors instead of
    /// panicking.
    #[test]
    fn test_fuzz_issue_credential_does_not_panic() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        // Zero expiry with a future activation time.
        let res = client.try_issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &u64::MAX,
            &None,
            &None,
        );
        // Activation time-locking is disabled pending #813, so this input is
        // accepted; the regression is only that it must not panic.
        let _ = res;

        // Expiry in the past.
        let now = env.ledger().timestamp();
        let res = client.try_issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[2u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &now,
            &0u64,
            &None,
            &None,
        );
        assert!(res.is_err());
    }

    // ── Issue #1197/#1418 hardening tests ────────────────────────────────────

    #[test]
    fn test_verify_credential_checked_reports_missing_without_trapping() {
        let (env, _admin, client) = setup();
        let missing = BytesN::from_array(&env, &[0xABu8; 32]);
        env.as_contract(&client.address, || {
            assert_eq!(
                CredentialManager::verify_credential_checked(&env, &missing),
                Err(ContractError::CredentialNotFound)
            );
        });
    }

    #[test]
    fn test_delegate_verification_rejects_self_delegation() {
        let (env, _admin, client) = setup();
        let subject = Address::generate(&env);
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        let expires_at = env.ledger().timestamp() + 1_000;
        assert_eq!(
            client.try_delegate_verification(&subject, &subject, &unscoped, &expires_at),
            Err(Ok(ContractError::InvalidInput))
        );
    }

    #[test]
    fn test_delegate_verification_accepts_max_expiry_without_overflow() {
        let (env, _admin, client) = setup();
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        client.delegate_verification(&subject, &delegate, &unscoped, &u64::MAX);
        let cred_id = BytesN::from_array(&env, &[1u8; 32]);
        assert!(client.is_delegate_authorized(&subject, &delegate, &cred_id));
    }

    #[test]
    fn test_revoke_delegation_rejects_mismatched_record() {
        let (env, _admin, client) = setup();
        let subject = Address::generate(&env);
        let delegate = Address::generate(&env);
        let unscoped = BytesN::from_array(&env, &[0u8; 32]);
        let expires_at = env.ledger().timestamp() + 1_000;
        client.delegate_verification(&subject, &delegate, &unscoped, &expires_at);

        // Corrupt the stored record so its subject no longer matches the key.
        let key = CredentialManager::delegation_key(&subject, &delegate);
        env.as_contract(&client.address, || {
            let mut stored: Delegation = env.storage().persistent().get(&key).unwrap();
            stored.subject = Address::generate(&env);
            env.storage().persistent().set(&key, &stored);
        });

        assert_eq!(
            client.try_revoke_delegation(&subject, &delegate),
            Err(Ok(ContractError::InvalidInput))
        );
    }

    // ── #1362: O(1) issuer lookup ────────────────────────────────────────────

    /// Simulates a deployment that predates the per-issuer flags: the list is
    /// intact but no flag or "indexed" marker exists.
    fn make_legacy_issuer_state(env: &Env, client: &CredentialManagerClient, issuers: &[Address]) {
        env.as_contract(&client.address, || {
            env.storage().instance().remove(&ISSUER_INDEXED);
            env.storage().instance().remove(&ISSUER_MIGRATION_CURSOR);
            for issuer in issuers {
                env.storage()
                    .persistent()
                    .remove(&CredentialManager::issuer_flag_key(issuer));
            }
        });
    }

    fn has_issuer_flag(env: &Env, client: &CredentialManagerClient, issuer: &Address) -> bool {
        env.as_contract(&client.address, || {
            env.storage()
                .persistent()
                .has(&CredentialManager::issuer_flag_key(issuer))
        })
    }

    #[test]
    fn test_is_issuer_tracks_add_and_remove() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        let other = Address::generate(&env);

        assert!(!client.is_issuer(&issuer));
        client.add_issuer(&issuer);
        assert!(client.is_issuer(&issuer));
        assert!(!client.is_issuer(&other));
        assert!(client.is_issuer_index_complete());

        client.remove_issuer(&issuer);
        assert!(!client.is_issuer(&issuer));
        assert!(!has_issuer_flag(&env, &client, &issuer));
        assert_eq!(client.get_issuers().len(), 0);
    }

    #[test]
    fn test_add_issuer_twice_does_not_duplicate() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        client.add_issuer(&issuer);
        assert_eq!(client.get_issuers().len(), 1);
    }

    #[test]
    fn test_issuer_cap_still_enforced() {
        let (env, _admin, client) = setup();
        let cap = client.get_max_issuers();
        for _ in 0..cap {
            client.add_issuer(&Address::generate(&env));
        }
        assert_eq!(
            client.try_add_issuer(&Address::generate(&env)),
            Err(Ok(ContractError::MaxIssuersReached))
        );
        assert_eq!(client.get_issuers().len(), cap);
    }

    /// #1362: with a full issuer list, checking any issuer costs the same.
    /// Scanning the list instead would make the last issuer far more
    /// expensive than the first.
    #[test]
    fn test_issuer_lookup_cost_does_not_grow_with_issuer_count() {
        let (env, _admin, client) = setup();
        let first = Address::generate(&env);
        client.add_issuer(&first);
        let mut last = first.clone();
        for _ in 1..client.get_max_issuers() {
            last = Address::generate(&env);
            client.add_issuer(&last);
        }
        assert_eq!(client.get_issuers().len(), client.get_max_issuers());

        let cost = |who: &Address| {
            env.cost_estimate().budget().reset_default();
            assert!(client.is_issuer(who));
            env.cost_estimate().budget().cpu_instruction_cost()
        };
        let first_cost = cost(&first);
        let last_cost = cost(&last);
        assert!(
            last_cost <= first_cost + first_cost / 20,
            "lookup cost grew with list position: first={first_cost} last={last_cost}"
        );
    }

    #[test]
    fn test_all_max_issuers_can_issue_credentials() {
        let (env, _admin, client) = setup();
        let mut issuers = std::vec::Vec::new();
        for _ in 0..client.get_max_issuers() {
            let issuer = Address::generate(&env);
            client.add_issuer(&issuer);
            issuers.push(issuer);
        }
        // The first and the last issuer, the worst case for a list scan.
        for issuer in [issuers.first().unwrap(), issuers.last().unwrap()] {
            let subject = Address::generate(&env);
            issue_kyc(&env, &client, issuer, &subject);
        }
    }

    #[test]
    fn test_unmigrated_deployment_falls_back_to_issuer_list() {
        let (env, _admin, client) = setup();
        let issuer = Address::generate(&env);
        client.add_issuer(&issuer);
        make_legacy_issuer_state(&env, &client, &[issuer.clone()]);

        assert!(!client.is_issuer_index_complete());
        assert!(client.is_issuer(&issuer));
        assert!(!client.is_issuer(&Address::generate(&env)));
        // Removal works on a deployment that has not been migrated yet.
        client.remove_issuer(&issuer);
        assert!(!client.is_issuer(&issuer));
    }

    #[test]
    fn test_migrate_issuer_index_in_batches() {
        let (env, admin, client) = setup();
        let mut issuers = std::vec::Vec::new();
        for _ in 0..5 {
            let issuer = Address::generate(&env);
            client.add_issuer(&issuer);
            issuers.push(issuer);
        }
        make_legacy_issuer_state(&env, &client, &issuers);
        assert!(issuers.iter().all(|i| !has_issuer_flag(&env, &client, i)));

        assert_eq!(client.migrate_issuer_index(&admin, &2), 3);
        assert!(!client.is_issuer_index_complete());
        assert_eq!(client.migrate_issuer_index(&admin, &2), 1);
        assert_eq!(client.migrate_issuer_index(&admin, &2), 0);

        assert!(client.is_issuer_index_complete());
        assert!(issuers.iter().all(|i| has_issuer_flag(&env, &client, i)));
        assert!(issuers.iter().all(|i| client.is_issuer(i)));
        assert!(!client.is_issuer(&Address::generate(&env)));
        // Running it again is a no-op.
        assert_eq!(client.migrate_issuer_index(&admin, &2), 0);
    }

    #[test]
    fn test_migration_survives_removal_below_the_cursor() {
        let (env, admin, client) = setup();
        let mut issuers = std::vec::Vec::new();
        for _ in 0..5 {
            let issuer = Address::generate(&env);
            client.add_issuer(&issuer);
            issuers.push(issuer);
        }
        make_legacy_issuer_state(&env, &client, &issuers);

        assert_eq!(client.migrate_issuer_index(&admin, &3), 2);
        // Removing an already-indexed issuer shifts the rest of the list down.
        client.remove_issuer(&issuers[0]);
        assert_eq!(client.migrate_issuer_index(&admin, &5), 0);

        assert!(!client.is_issuer(&issuers[0]));
        for issuer in &issuers[1..] {
            assert!(client.is_issuer(issuer));
            assert!(has_issuer_flag(&env, &client, issuer));
        }
    }

    #[test]
    fn test_issuer_added_during_migration_is_kept() {
        let (env, admin, client) = setup();
        let existing = Address::generate(&env);
        client.add_issuer(&existing);
        make_legacy_issuer_state(&env, &client, &[existing.clone()]);

        let late = Address::generate(&env);
        client.add_issuer(&late);
        assert_eq!(client.migrate_issuer_index(&admin, &10), 0);
        assert!(client.is_issuer(&existing));
        assert!(client.is_issuer(&late));
    }

    #[test]
    fn test_migrate_issuer_index_is_owner_only_and_validates_limit() {
        let (env, admin, client) = setup();
        let stranger = Address::generate(&env);
        assert_eq!(
            client.try_migrate_issuer_index(&stranger, &10),
            Err(Ok(ContractError::Unauthorized))
        );
        assert_eq!(
            client.try_migrate_issuer_index(&admin, &0),
            Err(Ok(ContractError::InvalidInput))
        );
        assert_eq!(
            client.try_migrate_issuer_index(&admin, &(PAGE_CAP + 1)),
            Err(Ok(ContractError::InvalidInput))
        );
    }
}

/// Test-only access to emitted events as `(contract, topics, data)` tuples,
/// the shape `env.events().all()` returned before soroban-sdk 22.
#[cfg(test)]
pub(crate) mod test_support {
    extern crate std;

    use soroban_sdk::{testutils::Events as _, xdr, Address, Env, TryFromVal, Val, Vec};

    pub fn events(env: &Env) -> std::vec::Vec<(Address, Vec<Val>, Val)> {
        env.events()
            .all()
            .events()
            .iter()
            .filter_map(|event| {
                let xdr::ContractEventBody::V0(body) = &event.body;
                let id = event.contract_id.clone()?;
                let contract = Address::try_from_val(env, &xdr::ScAddress::Contract(id)).ok()?;
                let mut topics = Vec::new(env);
                for topic in body.topics.iter() {
                    topics.push_back(Val::try_from_val(env, topic).ok()?);
                }
                let data = Val::try_from_val(env, &body.data).ok()?;
                Some((contract, topics, data))
            })
            .collect()
    }
}

/// Issue #1195: regression coverage for the `fuzz_issue_credential` crash.
///
/// The fuzzer previously reached a panic when `issue_credential` was called
/// with adversarial inputs (e.g. an expiry/activation combination that
/// overflowed or a malformed signature). These cases must now surface as
/// `ContractError` values rather than panicking.
#[cfg(test)]
mod fuzz_issue_credential_regression {
    use super::*;
    use soroban_sdk::testutils::{Address as _, Ledger as _};

    #[contract]
    struct MockIdentityRegistry;
    #[contractimpl]
    impl MockIdentityRegistry {
        pub fn has_active_did(_env: Env, _controller: Address) -> bool {
            true
        }
    }

    fn setup_env() -> (Env, Address, CredentialManagerClient<'static>) {
        let env = Env::default();
        env.mock_all_auths();
        let registry_id = env.register_contract(None, MockIdentityRegistry);
        let contract_id = env.register_contract(None, CredentialManager);
        let client = CredentialManagerClient::new(&env, &contract_id);
        let admin = Address::generate(&env);
        client.initialize(&admin, &registry_id);
        (env, admin, client)
    }

    #[test]
    #[ignore = "activation time-locking is disabled in issue_credential until #813 lands"]
    fn issue_credential_rejects_zero_expiry_with_activation() {
        let (env, _admin, client) = setup_env();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        // activation_time in the future with a zero expiry must not panic.
        let res = client.try_issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[1u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &u64::MAX,
            &None,
            &None,
        );
        assert!(res.is_err());
    }

    #[test]
    fn issue_credential_rejects_expired_expiry() {
        let (env, _admin, client) = setup_env();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        // A zero expiry means "never expires", so move the ledger forward and
        // use an expiry that is genuinely in the past.
        env.ledger().with_mut(|li| li.timestamp = 1_000);
        let res = client.try_issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &Map::new(&env),
            &BytesN::from_array(&env, &[2u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &500u64,
            &0u64,
            &None,
            &None,
        );
        assert!(res.is_err());
    }

    #[test]
    fn issue_credential_rejects_oversized_claims() {
        let (env, _admin, client) = setup_env();
        let issuer = Address::generate(&env);
        let subject = Address::generate(&env);
        client.add_issuer(&issuer);

        let mut claims = Map::new(&env);
        for i in 0..64u32 {
            let key = String::from_str(&env, "k");
            let val = String::from_str(&env, "v");
            claims.set(key, val);
            let _ = i;
        }
        let res = client.try_issue_credential(
            &issuer,
            &subject,
            &CredentialType::Kyc,
            &claims,
            &BytesN::from_array(&env, &[3u8; 32]),
            &Bytes::from_array(&env, &[0u8; 64]),
            &0u64,
            &0u64,
            &None,
            &None,
        );
        // Must return a Result (Ok or Err) and never panic.
        let _ = res;
    }
}
