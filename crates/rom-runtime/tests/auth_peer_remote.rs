//! Comprehensive offline integration tests for `rom_runtime::{auth, keyring, peer, remote}`.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::{Arc, Barrier};

use chrono::{DateTime, Duration, TimeZone, Utc};
use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use rom_protocol::{AuthEnvironmentScope, AuthMcpClientAccess};
use rom_runtime::RuntimeError;
use rom_runtime::auth::{
    AuthRequest, AuthSigningKey, AuthorizationRequest, ClientMetadata, CreatePairingLink,
    CredentialKind, DpopFailureReason, DpopJwk, DpopProofInput, DpopProofVerifier,
    EnvironmentAuthService, EnvironmentIdentity, ExchangePairingCredential, GuestShareClaim,
    GuestShareState, GuestShareStatus, GuestShareTokens, HttpRoute, MCP_CLIENT_SUBJECT,
    McpOAuthService, PEER_LINK_SOFTWARE_ID, PairingClientMetadata, ReusableDevCredential, ScopeSet,
    ServerMode, SessionAudience, TokenRequest, all_grantable_scopes, base64url_encode,
    compute_access_token_hash, compute_jwk_thumbprint, normalize_hostname, pkce_challenge_s256,
    public_session_id, session_methods, validate_guest_hostname, verify_pkce_s256,
};
use rom_runtime::keyring::{
    FileBackedKeyringStore, MemoryKeyringStore, SecretReference, SecretStore, SecretValue,
    contains_secret_reference, requires_providers_manage,
};
use rom_runtime::peer::{
    FenceDecision, FencedOperation, InteractionMode, LinkOrigin, MODE_LIMIT_HEADER,
    PEER_LINK_THREAD_HISTORY_ROUTE, PEER_LINK_THREAD_ITEM_ROUTE, PEER_LINK_THREAD_STREAM_ROUTE,
    PeerLinkManager, PeerThreadRelay, UpsertPeerLink, enforce_link_origin_fence,
    fencing_link_origin, intersect_mode_ceiling, mode_limit_header, namespace_idempotency_key,
    thread_query, validate_peer_url,
};
use rom_runtime::remote::{
    AddressScope, CredentialTransport, EndpointScheme, HEALTH_ROUTE, RemoteServerOwnership,
    RouteTarget, ShareableEndpoint, SshTunnelDescriptor, build_tailscale_https_endpoint,
    classify_address, filter_tailscale_lan_addresses, is_tailscale_ip, is_tailscale_ipv4,
    is_tailscale_ipv4_str, is_tailscale_ipv6, lan_addresses_from, parse_tailscale_status,
    route_set_revoked, route_set_trust_hash, verify_route_identity,
};
use rom_storage::StorageEngine;
use serde_json::{Value, json};
use tempfile::tempdir;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

fn fixed_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 5, 12, 0, 0)
        .single()
        .expect("fixed UTC timestamp must be valid")
}

fn new_auth_service(
    dev: Option<ReusableDevCredential>,
) -> (EnvironmentAuthService, tempfile::TempDir) {
    let dir = tempdir().expect("tempdir must succeed");
    let storage = StorageEngine::open_in_memory().expect("in-memory SQLite must open");
    let identity = EnvironmentIdentity::initialize(dir.path()).expect("identity must initialize");
    let service = EnvironmentAuthService::new(storage, identity, AuthSigningKey::random())
        .with_dev_credential(dev);
    (service, dir)
}

fn admin_caller(
    service: &EnvironmentAuthService,
    now: DateTime<Utc>,
) -> rom_runtime::auth::AuthenticatedSession {
    let issued = service
        .issue_local_session(
            "local-admin",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            now,
        )
        .expect("local admin session must issue");
    service
        .authenticate(
            &AuthRequest::new("POST", "https://rom.local/api/auth").with_bearer(&issued.session_id),
            now,
        )
        .expect("local admin session must authenticate")
}

fn p256_keypair(seed_byte: u8) -> (SigningKey, DpopJwk, String) {
    let mut scalar = [0_u8; 32];
    scalar[0] = 0x11;
    scalar[31] = seed_byte.max(1);
    let signing_key = SigningKey::from_slice(&scalar).expect("valid P-256 test scalar");
    let verifying_key = signing_key.verifying_key();
    let encoded = verifying_key.to_encoded_point(false);
    let uncompressed = encoded.as_bytes();
    assert_eq!(uncompressed.len(), 65);
    assert_eq!(uncompressed[0], 0x04);
    let jwk = DpopJwk {
        kty: "EC".to_owned(),
        crv: "P-256".to_owned(),
        x: base64url_encode(&uncompressed[1..33]),
        y: base64url_encode(&uncompressed[33..65]),
        d: None,
    };
    let thumbprint = compute_jwk_thumbprint(&jwk).expect("thumbprint must compute");
    (signing_key, jwk, thumbprint)
}

fn mint_dpop_proof(
    signing_key: &SigningKey,
    jwk: &DpopJwk,
    htm: &str,
    htu: &str,
    jti: &str,
    iat: i64,
    ath: Option<&str>,
) -> String {
    let header_json = json!({
        "typ": "dpop+jwt",
        "alg": "ES256",
        "jwk": jwk,
    });
    let mut body_map = serde_json::Map::new();
    body_map.insert("htm".to_owned(), json!(htm));
    body_map.insert("htu".to_owned(), json!(htu));
    body_map.insert("jti".to_owned(), json!(jti));
    body_map.insert("iat".to_owned(), json!(iat));
    if let Some(ath_value) = ath {
        body_map.insert("ath".to_owned(), json!(ath_value));
    }
    let header_b64 = base64url_encode(serde_json::to_vec(&header_json).expect("header json"));
    let body_b64 =
        base64url_encode(serde_json::to_vec(&Value::Object(body_map)).expect("body json"));
    let signing_input = format!("{header_b64}.{body_b64}");
    let signature: Signature = signing_key.sign(signing_input.as_bytes());
    let sig_b64 = base64url_encode(signature.to_vec());
    format!("{signing_input}.{sig_b64}")
}

fn make_interface(name: &str, addr: if_addrs::IfAddr) -> if_addrs::Interface {
    if_addrs::Interface {
        name: name.to_owned(),
        addr,
        index: Some(1),
        #[cfg(windows)]
        adapter_name: name.to_owned(),
    }
}

// ================================================================================================
// Keyring & secret references
// ================================================================================================

#[test]
fn keyring_memory_file_references_and_redacted_debug() {
    let secret = SecretValue::new("super-secret-token-value");
    assert_eq!(format!("{secret:?}"), "[REDACTED]");
    assert_eq!(format!("{secret}"), "[REDACTED]");
    assert!(!format!("{secret:?}").contains("super-secret"));

    let signing = AuthSigningKey::new(b"hmac-signing-secret-material");
    assert_eq!(format!("{signing:?}"), "[REDACTED]");
    assert!(!format!("{signing:?}").contains("hmac-signing"));

    let memory = MemoryKeyringStore::new();
    assert!(memory.is_empty());
    memory.set_str("beta-key", "v2").expect("set beta");
    memory.set_str("alpha-key", "v1").expect("set alpha");
    assert_eq!(memory.len(), 2);
    assert_eq!(
        memory.list_keys().expect("list"),
        vec!["alpha-key".to_owned(), "beta-key".to_owned()]
    );
    assert_eq!(
        memory
            .get("alpha-key")
            .expect("get")
            .map(SecretValue::into_inner),
        Some("v1".to_owned())
    );
    memory.delete("alpha-key").expect("delete existing");
    memory
        .delete("absent-key")
        .expect("delete absent is idempotent");
    assert_eq!(memory.get("alpha-key").expect("get after delete"), None);
    assert!(matches!(
        memory.set_str("", "x"),
        Err(RuntimeError::InvalidInput(_))
    ));
    assert!(matches!(
        memory.set_str("../escape", "x"),
        Err(RuntimeError::InvalidInput(_))
    ));
    assert!(matches!(
        memory.set_str("dir/key", "x"),
        Err(RuntimeError::InvalidInput(_))
    ));

    let dir = tempdir().expect("tempdir");
    let file_store =
        FileBackedKeyringStore::open(dir.path().join("secrets")).expect("open file store");
    file_store
        .set_str("provider:openai-key", "sk-test-123")
        .expect("write secret with colon");
    file_store
        .set_str("peer-link-env1", "peer-bearer-456")
        .expect("write peer secret");
    assert_eq!(
        file_store
            .get("provider:openai-key")
            .expect("read secret")
            .map(SecretValue::into_inner),
        Some("sk-test-123".to_owned())
    );
    assert_eq!(
        file_store.list_keys().expect("list file keys"),
        vec![
            "peer-link-env1".to_owned(),
            "provider:openai-key".to_owned()
        ]
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let dir_mode = std::fs::metadata(file_store.directory())
            .expect("dir metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        let file_mode = std::fs::metadata(file_store.directory().join("peer-link-env1.secret"))
            .expect("file metadata")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(file_mode, 0o600);
    }

    file_store
        .delete("peer-link-env1")
        .expect("delete file secret");
    assert_eq!(
        file_store.get("peer-link-env1").expect("read deleted"),
        None
    );

    // Secret references & nested JSON detection
    let keyring_ref =
        SecretReference::parse("keyring:provider:openai-key").expect("parse keyring ref");
    assert!(!keyring_ref.is_environment_variable());
    assert_eq!(keyring_ref.to_string(), "keyring:provider:openai-key");
    assert_eq!(
        keyring_ref
            .resolve(&file_store)
            .expect("resolve keyring ref")
            .map(SecretValue::into_inner),
        Some("sk-test-123".to_owned())
    );

    let env_ref = SecretReference::parse("env:ROMULUS_TEST_API_KEY").expect("parse env ref");
    assert!(env_ref.is_environment_variable());
    assert_eq!(env_ref.name(), "ROMULUS_TEST_API_KEY");
    assert!(SecretReference::parse("plain-value").is_err());
    assert!(SecretReference::parse("keyring:").is_err());
    assert!(SecretReference::parse("env:BAD-NAME").is_err());

    let nested_with_ref = json!({
        "providers": {
            "openai": {
                "apiKey": "keyring:provider:openai-key"
            }
        }
    });
    assert!(contains_secret_reference(&nested_with_ref));
    assert!(requires_providers_manage(&nested_with_ref));

    let nested_env_array = json!({ "items": ["plain", "env:MY_TOKEN"] });
    assert!(contains_secret_reference(&nested_env_array));

    let plain_settings = json!({
        "providers": {
            "openai": {
                "apiKey": "typed-inline-value",
                "enabled": true,
                "retries": 3
            }
        }
    });
    assert!(!contains_secret_reference(&plain_settings));
    assert!(!requires_providers_manage(&plain_settings));
}

// ================================================================================================
// EnvironmentIdentity persistence & concurrent convergence
// ================================================================================================

#[test]
fn environment_identity_persists_and_converges_concurrently() {
    let dir = tempdir().expect("tempdir");
    let first = EnvironmentIdentity::initialize(dir.path()).expect("first init");
    let second = EnvironmentIdentity::initialize(dir.path()).expect("second init");
    assert_eq!(first.environment_id(), second.environment_id());
    assert!(!first.environment_id().is_empty());

    // Whitespace-only environment-id triggers recovery and produces a valid id.
    let recovery_dir = tempdir().expect("recovery tempdir");
    std::fs::write(recovery_dir.path().join("environment-id"), "   \n").expect("seed blank file");
    let recovered = EnvironmentIdentity::initialize(recovery_dir.path()).expect("recover blank");
    assert!(!recovered.environment_id().is_empty());
    let reread = EnvironmentIdentity::initialize(recovery_dir.path()).expect("reread recovered");
    assert_eq!(recovered.environment_id(), reread.environment_id());

    // 8 threads racing on an empty state directory must converge on a single winner.
    let race_dir = tempdir().expect("race tempdir");
    let shared_path = Arc::new(race_dir.path().to_path_buf());
    let thread_count = 8;
    let barrier = Arc::new(Barrier::new(thread_count));
    let mut handles = Vec::with_capacity(thread_count);
    for _ in 0..thread_count {
        let path = Arc::clone(&shared_path);
        let gate = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            gate.wait();
            EnvironmentIdentity::initialize(path.as_path())
                .expect("concurrent init must succeed")
                .environment_id()
                .to_owned()
        }));
    }
    let winners: BTreeSet<String> = handles
        .into_iter()
        .map(|handle| handle.join().expect("thread must join"))
        .collect();
    assert_eq!(
        winners.len(),
        1,
        "all concurrent initializers must converge on one winner"
    );
}

// ================================================================================================
// Scoped pairing links & atomic single-use exchange
// ================================================================================================

#[test]
fn pairing_links_are_narrowing_only_omit_secrets_and_exchange_atomically() {
    let now = fixed_now();
    let (service, _dir) = new_auth_service(None);
    let admin = admin_caller(&service, now);

    // Caller without access:write cannot mint pairing links.
    let mut read_only_caller = admin.clone();
    read_only_caller.scopes = BTreeSet::from([AuthEnvironmentScope::OrchestrationRead]);
    assert!(matches!(
        service.create_pairing_link(
            &read_only_caller,
            &CreatePairingLink::new(vec![AuthEnvironmentScope::OrchestrationRead]),
            now,
        ),
        Err(RuntimeError::Forbidden(_))
    ));

    // Caller with access:write cannot delegate scopes it does not hold (never widens).
    let mut partial_caller = admin.clone();
    partial_caller.scopes = BTreeSet::from([
        AuthEnvironmentScope::AccessWrite,
        AuthEnvironmentScope::OrchestrationRead,
    ]);
    assert!(matches!(
        service.create_pairing_link(
            &partial_caller,
            &CreatePairingLink::new(vec![
                AuthEnvironmentScope::OrchestrationRead,
                AuthEnvironmentScope::TerminalOperate,
            ]),
            now,
        ),
        Err(RuntimeError::Forbidden(_))
    ));

    // Non-grantable retired scope ReviewWrite cannot be delegated.
    assert!(matches!(
        service.create_pairing_link(
            &admin,
            &CreatePairingLink::new(vec![AuthEnvironmentScope::ReviewWrite]),
            now,
        ),
        Err(RuntimeError::Forbidden(_))
    ));

    // Valid scoped pairing link omits raw credential from list_pairing_links().
    let created = service
        .create_pairing_link(
            &admin,
            &CreatePairingLink::new(vec![
                AuthEnvironmentScope::OrchestrationRead,
                AuthEnvironmentScope::SettingsWrite,
            ])
            .with_label("Tablet"),
            now,
        )
        .expect("pairing link must be created");
    let listed = service.list_pairing_links().expect("list links");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].link_id, created.link_id);
    assert_eq!(listed[0].label.as_deref(), Some("Tablet"));
    assert!(listed[0].is_usable(now));
    assert!(!format!("{:?}", listed[0]).contains(created.credential.expose()));

    // Requesting disjoint/unknown scopes fails BEFORE consuming the credential.
    let disjoint = vec![
        "terminal:operate".to_owned(),
        "future:unknown_scope".to_owned(),
    ];
    assert!(matches!(
        service.exchange_pairing_credential(
            &ExchangePairingCredential::new(created.credential.expose())
                .with_requested_scopes(&disjoint),
            now,
        ),
        Err(RuntimeError::Forbidden(_))
    ));

    // Same credential is STILL unconsumed and exchanges cleanly, dropping unknown scopes and
    // narrowing to the intersection with the link's grant.
    let narrowed = vec![
        "orchestration:read".to_owned(),
        "terminal:operate".to_owned(),
        "retired:unknown".to_owned(),
    ];
    let issued = service
        .exchange_pairing_credential(
            &ExchangePairingCredential::new(created.credential.expose())
                .with_requested_scopes(&narrowed)
                .with_client(PairingClientMetadata {
                    label: Some("Tablet Safari".to_owned()),
                    device_type: Some("mobile".to_owned()),
                    ..PairingClientMetadata::default()
                }),
            now,
        )
        .expect("valid narrowed exchange must succeed");
    assert_eq!(
        issued.scopes,
        BTreeSet::from([AuthEnvironmentScope::OrchestrationRead])
    );

    // Second exchange of the same credential fails atomically.
    assert!(matches!(
        service.exchange_pairing_credential(
            &ExchangePairingCredential::new(created.credential.expose()),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Concurrent race on a fresh pairing credential: exactly one winner.
    let race_link = service
        .create_pairing_link(
            &admin,
            &CreatePairingLink::new(vec![AuthEnvironmentScope::OrchestrationRead]),
            now,
        )
        .expect("race link");
    let service = Arc::new(service);
    let credential = Arc::new(race_link.credential.expose().to_owned());
    let racers = 4;
    let barrier = Arc::new(Barrier::new(racers));
    let mut handles = Vec::with_capacity(racers);
    for _ in 0..racers {
        let svc = Arc::clone(&service);
        let cred = Arc::clone(&credential);
        let gate = Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            gate.wait();
            svc.exchange_pairing_credential(&ExchangePairingCredential::new(&cred), now)
                .is_ok()
        }));
    }
    let successes = handles
        .into_iter()
        .map(|handle| handle.join().expect("join"))
        .filter(|succeeded| *succeeded)
        .count();
    assert_eq!(
        successes, 1,
        "atomic single-use exchange must admit exactly one racer"
    );
}

// ================================================================================================
// Real ES256 P-256 DPoP proofs & WebSocket tickets
// ================================================================================================

#[test]
fn dpop_es256_proof_verification_never_falls_back_to_bearer() {
    let now = fixed_now();
    let (service, _dir) = new_auth_service(None);
    let admin = admin_caller(&service, now);
    let (client_key, client_jwk, thumbprint) = p256_keypair(7);
    let (other_key, other_jwk, _other_thumbprint) = p256_keypair(9);

    let link = service
        .create_pairing_link(
            &admin,
            &CreatePairingLink::new(vec![AuthEnvironmentScope::OrchestrationRead])
                .with_proof_key_thumbprint(&thumbprint),
            now,
        )
        .expect("bound pairing link");

    // Wrong thumbprint during exchange is rejected without consuming the link.
    assert!(matches!(
        service.exchange_pairing_credential(
            &ExchangePairingCredential::new(link.credential.expose())
                .with_proof_key_thumbprint("wrong-thumbprint"),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));

    let issued = service
        .exchange_pairing_credential(
            &ExchangePairingCredential::new(link.credential.expose())
                .with_proof_key_thumbprint(&thumbprint),
            now,
        )
        .expect("matching thumbprint exchange succeeds");
    let url = "https://rom.local/api/health";
    let ath = compute_access_token_hash(&issued.session_id);

    // 1. Valid ES256 DPoP proof authenticates as DpopAccessToken.
    let valid_proof = mint_dpop_proof(
        &client_key,
        &client_jwk,
        "GET",
        url,
        "jti-1",
        now.timestamp(),
        Some(&ath),
    );
    let session = service
        .authenticate(
            &AuthRequest::new("GET", url)
                .with_bearer(&issued.session_id)
                .with_dpop_proof(&valid_proof),
            now,
        )
        .expect("valid DPoP proof must authenticate");
    assert_eq!(session.credential, CredentialKind::DpopAccessToken);
    assert_eq!(
        session.proof_key_thumbprint.as_deref(),
        Some(thumbprint.as_str())
    );

    // 2. Replaying the exact same JTI fails with Unauthorized (never falls back to bearer).
    assert!(matches!(
        service.authenticate(
            &AuthRequest::new("GET", url)
                .with_bearer(&issued.session_id)
                .with_dpop_proof(&valid_proof),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));

    // 3. Missing DPoP proof on a bound session fails (never falls back to bearer).
    assert!(matches!(
        service.authenticate(
            &AuthRequest::new("GET", url).with_bearer(&issued.session_id),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));

    // 4. Proof signed by a different P-256 key fails (KeyMismatch).
    let wrong_key_proof = mint_dpop_proof(
        &other_key,
        &other_jwk,
        "GET",
        url,
        "jti-2",
        now.timestamp(),
        Some(&ath),
    );
    assert!(matches!(
        service.authenticate(
            &AuthRequest::new("GET", url)
                .with_bearer(&issued.session_id)
                .with_dpop_proof(&wrong_key_proof),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));

    // 5. Proof with wrong ath OR missing ath fails (TokenMismatch).
    let verifier = DpopProofVerifier::new();
    let wrong_ath_proof = mint_dpop_proof(
        &client_key,
        &client_jwk,
        "GET",
        url,
        "jti-3",
        now.timestamp(),
        Some(&compute_access_token_hash("different-token")),
    );
    let err = verifier
        .verify(
            &DpopProofInput::new(Some(&wrong_ath_proof), "GET", url)
                .with_expected_thumbprint(&thumbprint)
                .with_access_token(&issued.session_id),
            now,
        )
        .expect_err("wrong ath must fail");
    assert_eq!(err.reason, DpopFailureReason::TokenMismatch);

    let missing_ath_proof = mint_dpop_proof(
        &client_key,
        &client_jwk,
        "GET",
        url,
        "jti-4",
        now.timestamp(),
        None,
    );
    let err = verifier
        .verify(
            &DpopProofInput::new(Some(&missing_ath_proof), "GET", url)
                .with_expected_thumbprint(&thumbprint)
                .with_access_token(&issued.session_id),
            now,
        )
        .expect_err("missing ath when access_token is present must fail");
    assert_eq!(err.reason, DpopFailureReason::TokenMismatch);

    // 6. Direct verifier checks: JTI replay, clock skew, and private `d` coordinate rejection.
    let fresh_proof = mint_dpop_proof(
        &client_key,
        &client_jwk,
        "POST",
        "https://rom.local/api/ws-ticket",
        "jti-5",
        now.timestamp(),
        Some(&ath),
    );
    let verified = verifier
        .verify(
            &DpopProofInput::new(
                Some(&fresh_proof),
                "POST",
                "https://rom.local/api/ws-ticket?ignored=1",
            )
            .with_expected_thumbprint(&thumbprint)
            .with_access_token(&issued.session_id),
            now,
        )
        .expect("valid proof with query ignored by htu normalization");
    assert_eq!(verified.jti, "jti-5");
    let replay_err = verifier
        .verify(
            &DpopProofInput::new(
                Some(&fresh_proof),
                "POST",
                "https://rom.local/api/ws-ticket",
            )
            .with_expected_thumbprint(&thumbprint)
            .with_access_token(&issued.session_id),
            now,
        )
        .expect_err("replayed jti must fail");
    assert_eq!(replay_err.reason, DpopFailureReason::Replay);

    let mut private_jwk = client_jwk.clone();
    private_jwk.d = Some("leaked-private-scalar".to_owned());
    let private_jwk_proof = mint_dpop_proof(
        &client_key,
        &private_jwk,
        "GET",
        url,
        "jti-priv",
        now.timestamp(),
        Some(&ath),
    );
    let priv_err = verifier
        .verify(
            &DpopProofInput::new(Some(&private_jwk_proof), "GET", url)
                .with_expected_thumbprint(&thumbprint)
                .with_access_token(&issued.session_id),
            now,
        )
        .expect_err("proof carrying private scalar `d` must fail");
    assert_eq!(priv_err.reason, DpopFailureReason::InvalidProof);

    let stale_proof = mint_dpop_proof(
        &client_key,
        &client_jwk,
        "GET",
        url,
        "jti-stale",
        now.timestamp() - 600,
        Some(&ath),
    );
    let skew_err = verifier
        .verify(
            &DpopProofInput::new(Some(&stale_proof), "GET", url)
                .with_expected_thumbprint(&thumbprint)
                .with_access_token(&issued.session_id),
            now,
        )
        .expect_err("stale iat must fail");
    assert_eq!(skew_err.reason, DpopFailureReason::TimeWindow);

    // 7. WebSocket ticket minting, single-use consumption, and DPoP thumbprint enforcement.
    let ticket_bad = service
        .issue_ws_ticket(&session, now)
        .expect("issue bound ws ticket");
    // Wrong thumbprint fails AND spends the ticket so it cannot be retried.
    assert!(matches!(
        service.consume_ws_ticket(ticket_bad.ticket.expose(), Some("other-thumbprint"), now),
        Err(RuntimeError::Unauthorized(_))
    ));
    assert!(matches!(
        service.consume_ws_ticket(ticket_bad.ticket.expose(), Some(&thumbprint), now),
        Err(RuntimeError::Unauthorized(_))
    ));

    let ticket_ok = service
        .issue_ws_ticket(&session, now)
        .expect("issue second ws ticket");
    let ws_session = service
        .consume_ws_ticket(ticket_ok.ticket.expose(), Some(&thumbprint), now)
        .expect("matching thumbprint consumes ticket once");
    assert_eq!(ws_session.session_id, session.session_id);
    assert_eq!(ws_session.credential, CredentialKind::DpopAccessToken);
    // Second consumption fails (single-use).
    assert!(matches!(
        service.consume_ws_ticket(ticket_ok.ticket.expose(), Some(&thumbprint), now),
        Err(RuntimeError::Unauthorized(_))
    ));
    // Expired ticket fails.
    let expired_ticket = service
        .issue_ws_ticket(&session, now)
        .expect("issue expiring ticket");
    assert!(matches!(
        service.consume_ws_ticket(
            expired_ticket.ticket.expose(),
            Some(&thumbprint),
            now + Duration::seconds(120),
        ),
        Err(RuntimeError::Unauthorized(_))
    ));
}

// ================================================================================================
// Per-RPC authorization, MCP audience isolation, OAuth 2.1 PKCE, Guest shares, Dev auth & Desktop
// ================================================================================================

#[test]
fn rpc_authorization_enforces_secret_refs_project_scripts_and_mcp_isolation() {
    let now = fixed_now();
    let (service, _dir) = new_auth_service(None);
    let mut settings_only = admin_caller(&service, now);
    settings_only.scopes = BTreeSet::from([AuthEnvironmentScope::SettingsWrite]);

    // Plain settings write without secret refs or project scripts passes.
    let plain_patch = json!({ "theme": "dark" });
    let scopes = service
        .authorize_rpc(
            &settings_only,
            "server.checkOtlpEndpoint",
            Some(&plain_patch),
            false,
            false,
        )
        .expect("settings:write alone suffices");
    assert_eq!(scopes, vec![AuthEnvironmentScope::SettingsWrite]);

    // Naming a secret reference in input escalates to providers:manage.
    let secret_patch = json!({ "provider": { "apiKey": "keyring:openai" } });
    assert!(matches!(
        service.authorize_rpc(
            &settings_only,
            "server.checkOtlpEndpoint",
            Some(&secret_patch),
            false,
            false,
        ),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(matches!(
        service.authorize_rpc(
            &settings_only,
            "server.checkOtlpEndpoint",
            Some(&plain_patch),
            true,
            false,
        ),
        Err(RuntimeError::Forbidden(_))
    ));

    // Saving a project script escalates to orchestration:operate.
    assert!(matches!(
        service.authorize_rpc(
            &settings_only,
            "server.checkOtlpEndpoint",
            Some(&plain_patch),
            false,
            true,
        ),
        Err(RuntimeError::Forbidden(_))
    ));

    // Granting both escalated scopes lets both succeed.
    let mut full_editor = settings_only.clone();
    full_editor
        .scopes
        .insert(AuthEnvironmentScope::ProvidersManage);
    full_editor
        .scopes
        .insert(AuthEnvironmentScope::OrchestrationOperate);
    let required = service
        .authorize_rpc(
            &full_editor,
            "server.checkOtlpEndpoint",
            Some(&secret_patch),
            false,
            true,
        )
        .expect("escalated scopes satisfy rpc");
    assert!(required.contains(&AuthEnvironmentScope::ProvidersManage));
    assert!(required.contains(&AuthEnvironmentScope::OrchestrationOperate));

    // mcp-client audience is rejected on all environment RPCs and non-/mcp routes.
    let mut mcp_session = admin_caller(&service, now);
    mcp_session.subject = MCP_CLIENT_SUBJECT.to_owned();
    mcp_session.audience = SessionAudience::McpClient;
    assert!(matches!(
        service.authorize_rpc(&mcp_session, "server.refreshProviders", None, false, false),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(matches!(
        service.authorize_http(
            &mcp_session,
            &HttpRoute::Environment(vec![AuthEnvironmentScope::OrchestrationRead]),
        ),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(
        service
            .authorize_http(&mcp_session, &HttpRoute::Mcp)
            .is_ok()
    );
    assert!(
        service
            .authorize_http(&mcp_session, &HttpRoute::PeerRelay)
            .is_ok()
    );
    assert!(matches!(
        service.authorize_http(&full_editor, &HttpRoute::Guest),
        Err(RuntimeError::Forbidden(_))
    ));
}

#[test]
fn mcp_oauth_stateless_registration_and_pkce_s256_roundtrip() {
    let now = fixed_now();
    let oauth = McpOAuthService::new(AuthSigningKey::random());

    let registered = oauth
        .register_client(&ClientMetadata {
            client_name: Some("Mistral Vibe".to_owned()),
            redirect_uris: vec!["http://127.0.0.1:4100/callback".to_owned()],
            software_id: None,
        })
        .expect("register stateless client");
    let rebuilt = oauth
        .client_from_id(registered.client_id.expose())
        .expect("rebuild from signed id");
    assert_eq!(rebuilt, registered);
    assert!(oauth.client_from_id("tampered.signature").is_err());

    let verifier = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~";
    let challenge = pkce_challenge_s256(verifier);
    assert!(verify_pkce_s256(verifier, &challenge));
    assert!(!verify_pkce_s256(
        "wrong-verifier-with-valid-length-0123456789abcdef",
        &challenge
    ));

    // Loopback redirect matches on a different ephemeral port (RFC 8252 §7.3).
    let auth_req = AuthorizationRequest {
        client_id: registered.client_id.expose().to_owned(),
        redirect_uri: "http://127.0.0.1:5299/callback".to_owned(),
        code_challenge: challenge.clone(),
        code_challenge_method: Some("S256".to_owned()),
        state: Some("csrf-xyz".to_owned()),
        scope: Some("access:write".to_owned()),
        resource: Some("https://rom.local/mcp".to_owned()),
    };
    let verified_auth = oauth
        .validate_authorization(&auth_req, Some("https://rom.local/mcp"))
        .expect("valid authorization");
    let approved = oauth
        .approve(&verified_auth, AuthMcpClientAccess::Auto, now)
        .expect("approve authorization");

    // Wrong PKCE verifier rejects AND spends the code so it cannot be retried.
    let bad_exchange = TokenRequest::new(
        approved.code.expose(),
        &auth_req.redirect_uri,
        registered.client_id.expose(),
        "wrong-verifier-with-valid-length-0123456789abcdef",
    )
    .with_resource("https://rom.local/mcp");
    assert!(matches!(
        oauth.exchange_code(&bad_exchange, now),
        Err(RuntimeError::Unauthorized(_))
    ));
    let retry_with_good_verifier = TokenRequest::new(
        approved.code.expose(),
        &auth_req.redirect_uri,
        registered.client_id.expose(),
        verifier,
    )
    .with_resource("https://rom.local/mcp");
    assert!(matches!(
        oauth.exchange_code(&retry_with_good_verifier, now),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Fresh approval + correct verifier succeeds and yields mcp-client token.
    let approved_ok = oauth
        .approve(&verified_auth, AuthMcpClientAccess::Auto, now)
        .expect("second approval");
    let grant = oauth
        .exchange_code(
            &TokenRequest::new(
                approved_ok.code.expose(),
                &auth_req.redirect_uri,
                registered.client_id.expose(),
                verifier,
            )
            .with_resource("https://rom.local/mcp"),
            now,
        )
        .expect("valid PKCE exchange must succeed");
    assert_eq!(grant.access, AuthMcpClientAccess::Auto);
    let claims = oauth
        .verify_access_token(grant.access_token.expose(), now)
        .expect("verify MCP access token");
    assert_eq!(claims.subject, MCP_CLIENT_SUBJECT);
    assert_eq!(
        claims.scopes,
        ScopeSet::from([
            AuthEnvironmentScope::OrchestrationRead,
            AuthEnvironmentScope::OrchestrationOperate,
        ])
    );
    assert!(matches!(
        oauth.verify_access_token(grant.access_token.expose(), now + Duration::seconds(4_000),),
        Err(RuntimeError::Unauthorized(_))
    ));
}

#[test]
fn guest_share_tokens_verify_revoke_validate_hostname_and_never_act_as_sessions() {
    let now = fixed_now();
    let (service, _dir) = new_auth_service(None);
    let guest_tokens = GuestShareTokens::new(service.signing_key().clone());
    let claim = GuestShareClaim {
        thread_id: "thread-42".to_owned(),
        share_id: "share-9".to_owned(),
        generation: 2,
        hostname: "Share.Example.COM:443.".to_owned(),
    };
    assert_eq!(
        normalize_hostname("Share.Example.COM:443."),
        "share.example.com"
    );

    let token = guest_tokens.issue(&claim, now).expect("issue guest token");
    let served = vec!["share.example.com".to_owned()];
    let active_state = GuestShareState::active("thread-42", "share-9", 2, "share.example.com");

    let verified = guest_tokens
        .verify(
            token.expose(),
            "SHARE.EXAMPLE.COM:8443",
            &active_state,
            &served,
            now,
        )
        .expect("active guest token must verify");
    assert_eq!(verified.thread_id, "thread-42");
    assert_eq!(verified.generation, 2);

    // Closing, replacing, archiving, or bumping generation immediately invalidates the token.
    for status in [
        GuestShareStatus::Closed,
        GuestShareStatus::Replaced,
        GuestShareStatus::Archived,
    ] {
        let revoked_state = active_state.clone().with_status(status);
        assert!(matches!(
            guest_tokens.verify(
                token.expose(),
                "share.example.com",
                &revoked_state,
                &served,
                now
            ),
            Err(RuntimeError::Unauthorized(_))
        ));
    }
    let next_gen = GuestShareState::active("thread-42", "share-9", 3, "share.example.com");
    assert!(matches!(
        guest_tokens.verify(token.expose(), "share.example.com", &next_gen, &served, now),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Hostname validation refuses unserved hosts and empty allow-lists.
    assert!(matches!(
        validate_guest_hostname("share.example.com", &[]),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(matches!(
        validate_guest_hostname("evil.example.com", &served),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(matches!(
        guest_tokens.verify(token.expose(), "share.example.com", &active_state, &[], now),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Guest token is NEVER accepted as an environment RPC/WS session.
    assert!(matches!(
        service.authenticate(
            &AuthRequest::new("GET", "https://share.example.com/ws").with_bearer(token.expose()),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));
}

#[test]
fn reusable_dev_credential_precedence_and_desktop_readiness_proof() {
    let now = fixed_now();

    // Disabled in Desktop and Production modes, or when dev_url / token is missing or blank.
    assert!(
        ReusableDevCredential::from_config(
            ServerMode::Desktop,
            Some("http://localhost:5173"),
            Some("dev-secret"),
        )
        .is_none()
    );
    assert!(
        ReusableDevCredential::from_config(
            ServerMode::Production,
            Some("http://localhost:5173"),
            Some("dev-secret"),
        )
        .is_none()
    );
    assert!(
        ReusableDevCredential::from_config(ServerMode::Web, None, Some("dev-secret")).is_none()
    );
    assert!(
        ReusableDevCredential::from_config(ServerMode::Web, Some("   "), Some("dev-secret"))
            .is_none()
    );
    assert!(
        ReusableDevCredential::from_config(
            ServerMode::Web,
            Some("http://localhost:5173"),
            Some("   ")
        )
        .is_none()
    );

    let dev = ReusableDevCredential::from_config(
        ServerMode::Web,
        Some("http://localhost:5173"),
        Some("local-dev-token-abc"),
    )
    .expect("web dev mode resolves credential");
    assert!(!format!("{dev:?}").contains("local-dev-token-abc"));

    let (service, _dir) = new_auth_service(Some(dev.clone()));
    let dev_session = service
        .authenticate(
            &AuthRequest::new("GET", "http://127.0.0.1:3773/api/health")
                .with_bearer("local-dev-token-abc"),
            now,
        )
        .expect("dev token authenticates in web dev mode");
    assert_eq!(
        dev_session.credential,
        CredentialKind::ReusableDevCredential
    );
    assert_eq!(dev_session.session_id, dev.session_id());

    // Precedence: invalid normal bearer token MUST NOT fall back to a valid dev cookie.
    assert!(matches!(
        service.authenticate(
            &AuthRequest::new("GET", "http://127.0.0.1:3773/api/health")
                .with_bearer("not-a-valid-session")
                .with_session_cookie("local-dev-token-abc"),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Precedence: revoked normal bearer token MUST NOT fall back to a valid dev cookie.
    let normal = service
        .issue_local_session(
            "user",
            session_methods::LOCAL,
            ScopeSet::from([AuthEnvironmentScope::OrchestrationRead]),
            None,
            now,
        )
        .expect("issue normal session");
    service
        .revoke_session(&normal.session_id, now)
        .expect("revoke normal session");
    assert!(matches!(
        service.authenticate(
            &AuthRequest::new("GET", "http://127.0.0.1:3773/api/health")
                .with_bearer(&normal.session_id)
                .with_session_cookie("local-dev-token-abc"),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));

    // Desktop readiness challenge-response proof.
    let challenge = "boot-challenge-nonce-9876";
    let proof = service
        .desktop_readiness_proof(challenge)
        .expect("compute readiness proof");
    service
        .verify_desktop_readiness_proof(challenge, &proof)
        .expect("valid readiness proof must verify");
    assert!(matches!(
        service.verify_desktop_readiness_proof("different-challenge", &proof),
        Err(RuntimeError::Unauthorized(_))
    ));
    assert!(matches!(
        service.verify_desktop_readiness_proof(challenge, "0000badproof"),
        Err(RuntimeError::Unauthorized(_))
    ));
    let (other_service, _other_dir) = new_auth_service(None);
    assert!(matches!(
        other_service.verify_desktop_readiness_proof(challenge, &proof),
        Err(RuntimeError::Unauthorized(_))
    ));
}

// ================================================================================================
// Peer links, fencing, mode ceiling, idempotency namespacing, and PeerThreadRelay (wiremock)
// ================================================================================================

#[test]
fn peer_links_mode_ceiling_fencing_idempotency_and_client_pairing() {
    let now = fixed_now();

    // Mode ceiling always narrows.
    assert_eq!(
        intersect_mode_ceiling(AuthMcpClientAccess::FullAccess, AuthMcpClientAccess::Auto),
        AuthMcpClientAccess::Auto
    );
    assert_eq!(
        intersect_mode_ceiling(
            AuthMcpClientAccess::ReadOnly,
            AuthMcpClientAccess::FullAccess
        ),
        AuthMcpClientAccess::ReadOnly
    );
    let (header_name, header_val) = mode_limit_header(
        AuthMcpClientAccess::FullAccess,
        AuthMcpClientAccess::AutoAcceptEdits,
        InteractionMode::Plan,
    );
    assert_eq!(header_name, MODE_LIMIT_HEADER);
    assert_eq!(header_val, "auto-accept-edits/plan");

    // linkOrigin fencing: non-full-access vs full-access.
    let origin_a = LinkOrigin::new("env-a", "sess-1");
    let origin_b = LinkOrigin::new("env-b", "sess-2");
    assert_eq!(
        LinkOrigin::parse_header_value(&origin_a.header_value()).expect("roundtrip origin"),
        origin_a
    );
    assert_eq!(
        fencing_link_origin(AuthMcpClientAccess::FullAccess, &origin_a),
        None
    );
    assert_eq!(
        fencing_link_origin(AuthMcpClientAccess::Auto, &origin_a),
        Some(origin_a.clone())
    );

    assert_eq!(
        enforce_link_origin_fence(Some(&origin_a), None, false, FencedOperation::ReadThread)
            .expect("read allowed"),
        FenceDecision::Allow
    );
    assert_eq!(
        enforce_link_origin_fence(
            Some(&origin_a),
            Some(&origin_a),
            false,
            FencedOperation::MutateThread,
        )
        .expect("same-origin mutate allowed"),
        FenceDecision::Allow
    );
    assert!(matches!(
        enforce_link_origin_fence(
            Some(&origin_a),
            Some(&origin_b),
            false,
            FencedOperation::MutateThread,
        ),
        Err(RuntimeError::Forbidden(_))
    ));
    assert!(matches!(
        enforce_link_origin_fence(Some(&origin_a), None, false, FencedOperation::MutateThread),
        Err(RuntimeError::Forbidden(_))
    ));
    for forbidden_op in [
        FencedOperation::MutateProject,
        FencedOperation::MutateSettings,
        FencedOperation::MutateScheduledTask,
        FencedOperation::MutateLink,
    ] {
        assert!(matches!(
            enforce_link_origin_fence(Some(&origin_a), None, false, forbidden_op),
            Err(RuntimeError::Forbidden(_))
        ));
    }
    assert_eq!(
        enforce_link_origin_fence(
            Some(&origin_a),
            None,
            false,
            FencedOperation::RunSetupScript
        )
        .expect("setup script skipped"),
        FenceDecision::Skip
    );
    assert_eq!(
        enforce_link_origin_fence(
            Some(&origin_a),
            None,
            false,
            FencedOperation::RunWorktreeLayoutCommand,
        )
        .expect("layout command skipped"),
        FenceDecision::Skip
    );
    // Full-access links are not fenced.
    assert_eq!(
        enforce_link_origin_fence(Some(&origin_a), None, true, FencedOperation::MutateProject)
            .expect("full-access not fenced"),
        FenceDecision::Allow
    );

    // Namespaced idempotency keys avoid cross-caller collisions.
    let key_a = namespace_idempotency_key("agent-alpha", "req-1");
    let key_b = namespace_idempotency_key("agent-beta", "req-1");
    assert_ne!(key_a, key_b);
    assert_eq!(key_a, namespace_idempotency_key("agent-alpha", "req-1"));

    // URL validation accepts HTTPS and IPv4/IPv6 loopback HTTP, rejects non-loopback HTTP.
    assert!(validate_peer_url("https://peer.tailnet.ts.net").is_ok());
    assert!(validate_peer_url("http://127.0.0.1:3773").is_ok());
    assert!(validate_peer_url("http://[::1]:3773").is_ok());
    assert!(validate_peer_url("http://192.168.1.50:3773").is_err());

    // PeerLinkManager: secret isolated in SecretStore, full-access-only client pairing.
    let storage = StorageEngine::open_in_memory().expect("storage");
    let secrets = Arc::new(MemoryKeyringStore::new());
    let manager = PeerLinkManager::new(storage, secrets.clone());

    let auto_link = manager
        .upsert(
            &UpsertPeerLink::new(
                "peer-auto",
                "Build Box",
                AuthMcpClientAccess::Auto,
                vec!["https://build.tailnet.ts.net".to_owned()],
            )
            .with_credential(SecretValue::new("peer-secret-auto")),
            now,
        )
        .expect("upsert auto link");
    assert!(!format!("{auto_link:?}").contains("peer-secret-auto"));
    assert_eq!(
        secrets
            .get(&auto_link.secret_name)
            .expect("secret stored in keyring")
            .map(SecretValue::into_inner),
        Some("peer-secret-auto".to_owned())
    );
    assert!(matches!(
        manager.mint_peer_client_pairing("peer-auto", now),
        Err(RuntimeError::Forbidden(_))
    ));

    manager
        .upsert(
            &UpsertPeerLink::new(
                "peer-full",
                "Workstation",
                AuthMcpClientAccess::FullAccess,
                vec!["https://workstation.tailnet.ts.net".to_owned()],
            )
            .with_credential(SecretValue::new("peer-secret-full")),
            now,
        )
        .expect("upsert full link");
    let pairing = manager
        .mint_peer_client_pairing("peer-full", now)
        .expect("full-access link may mint client pairing");
    assert_eq!(
        manager
            .consume_peer_client_pairing(pairing.pairing_code.expose(), now)
            .expect("consume pairing once"),
        "peer-full"
    );
    assert!(matches!(
        manager.consume_peer_client_pairing(pairing.pairing_code.expose(), now),
        Err(RuntimeError::Unauthorized(_))
    ));
}

#[tokio::test]
async fn peer_thread_relay_verifies_identity_proxies_reads_and_rejects_downgrade() {
    let now = fixed_now();
    assert_eq!(
        thread_query("thread-1", &[("cursor", "c/2")]),
        "thread=thread-1&cursor=c%2F2"
    );

    let mock_server = MockServer::start().await;
    let bearer_secret = "peer-link-secret-token";

    // Health probe MUST be unauthenticated.
    Mock::given(method("GET"))
        .and(path(HEALTH_ROUTE))
        .and(|req: &Request| !req.headers.contains_key("authorization"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "environmentId": "peer-env-1"
        })))
        .mount(&mock_server)
        .await;

    Mock::given(method("GET"))
        .and(path(PEER_LINK_THREAD_HISTORY_ROUTE))
        .and(query_param("thread", "thr-9"))
        .and(query_param("cursor", "cur-1"))
        .and(header("authorization", format!("Bearer {bearer_secret}")))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("t3-link-expires-at", "2027-01-01T00:00:00.000Z")
                .set_body_json(json!({ "items": [{ "id": "turn-1" }], "nextCursor": null })),
        )
        .mount(&mock_server)
        .await;

    Mock::given(method("GET"))
        .and(path(PEER_LINK_THREAD_ITEM_ROUTE))
        .and(query_param("thread", "thr-9"))
        .and(query_param("item", "item-5"))
        .and(header("authorization", format!("Bearer {bearer_secret}")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "itemId": "item-5" })))
        .mount(&mock_server)
        .await;

    Mock::given(method("GET"))
        .and(path(PEER_LINK_THREAD_STREAM_ROUTE))
        .and(query_param("thread", "thr-9"))
        .and(header("authorization", format!("Bearer {bearer_secret}")))
        .respond_with(ResponseTemplate::new(200).set_body_raw(
            ": heartbeat\n\ndata: {\"kind\":\"snapshot\"}\n\ndata: {\"kind\":\"delta\"}\n\n",
            "text/event-stream",
        ))
        .mount(&mock_server)
        .await;

    let storage = StorageEngine::open_in_memory().expect("storage");
    let secrets = Arc::new(MemoryKeyringStore::new());
    let manager = Arc::new(PeerLinkManager::new(storage, secrets));
    manager
        .upsert(
            &UpsertPeerLink::new(
                "peer-env-1",
                "Peer One",
                AuthMcpClientAccess::ReadOnly,
                vec![mock_server.uri()],
            )
            .with_credential(SecretValue::new(bearer_secret)),
            now,
        )
        .expect("upsert peer");

    let relay = PeerThreadRelay::new(Arc::clone(&manager)).expect("relay");
    let history = relay
        .fetch_history("peer-env-1", "thr-9", "cur-1", now)
        .await
        .expect("fetch history");
    assert_eq!(history.status, 200);
    assert!(history.renewed_expires_at.is_some());
    let history_json: Value = history.json().expect("history json");
    assert_eq!(history_json["items"][0]["id"], "turn-1");

    let item = relay
        .fetch_item("peer-env-1", "thr-9", "item-5", now)
        .await
        .expect("fetch item");
    assert_eq!(item.json::<Value>().expect("item json")["itemId"], "item-5");

    let stream = relay
        .fetch_stream("peer-env-1", "thr-9", now)
        .await
        .expect("fetch stream");
    assert!(stream.is_event_stream());
    assert_eq!(
        stream.sse_data_frames().expect("sse frames"),
        vec![
            "{\"kind\":\"snapshot\"}".to_owned(),
            "{\"kind\":\"delta\"}".to_owned(),
        ]
    );

    // Disallowed non-relay route is refused locally.
    assert!(matches!(
        relay
            .fetch_route(
                "peer-env-1",
                "/api/settings",
                "",
                "application/json",
                None,
                now
            )
            .await,
        Err(RuntimeError::Forbidden(_))
    ));

    // Wrong environment identity: health check fails and bearer token is NEVER sent.
    let impostor_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(HEALTH_ROUTE))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "environmentId": "impostor-env"
        })))
        .mount(&impostor_server)
        .await;
    Mock::given(method("GET"))
        .and(path(PEER_LINK_THREAD_HISTORY_ROUTE))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&impostor_server)
        .await;

    manager
        .upsert(
            &UpsertPeerLink::new(
                "expected-peer-env",
                "Expected Peer",
                AuthMcpClientAccess::ReadOnly,
                vec![impostor_server.uri()],
            )
            .with_credential(SecretValue::new("must-never-leak")),
            now,
        )
        .expect("upsert expected peer");
    assert!(matches!(
        relay
            .fetch_history("expected-peer-env", "thr-1", "cur-0", now)
            .await,
        Err(RuntimeError::Unauthorized(_))
    ));

    // HTTPS -> HTTP downgrade MUST be rejected BEFORE any request leaves the process.
    let downgrade_server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(HEALTH_ROUTE))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&downgrade_server)
        .await;
    manager
        .upsert(
            &UpsertPeerLink::new(
                "https-paired-env",
                "HTTPS Peer",
                AuthMcpClientAccess::ReadOnly,
                vec![downgrade_server.uri()],
            )
            .with_credential(SecretValue::new("https-only-secret")),
            now,
        )
        .expect("upsert https-paired peer");
    let https_only_relay = PeerThreadRelay::new(Arc::clone(&manager))
        .expect("https relay")
        .with_required_transport(CredentialTransport::Https);
    assert!(matches!(
        https_only_relay
            .fetch_history("https-paired-env", "thr-1", "cur-0", now)
            .await,
        Err(RuntimeError::Unauthorized(_))
    ));
}

// ================================================================================================
// Remote: LAN discovery, Tailscale, route trust, PR route-set hash, SSH ownership
// ================================================================================================

#[test]
fn remote_lan_discovery_and_tailscale_status_parser() {
    let interfaces = vec![
        make_interface(
            "lo",
            if_addrs::IfAddr::V4(if_addrs::Ifv4Addr {
                ip: Ipv4Addr::LOCALHOST,
                netmask: Ipv4Addr::new(255, 0, 0, 0),
                prefixlen: 8,
                broadcast: None,
            }),
        ),
        make_interface(
            "en0",
            if_addrs::IfAddr::V4(if_addrs::Ifv4Addr {
                ip: Ipv4Addr::new(169, 254, 10, 5),
                netmask: Ipv4Addr::new(255, 255, 0, 0),
                prefixlen: 16,
                broadcast: None,
            }),
        ),
        make_interface(
            "en0",
            if_addrs::IfAddr::V4(if_addrs::Ifv4Addr {
                ip: Ipv4Addr::new(192, 168, 1, 20),
                netmask: Ipv4Addr::new(255, 255, 255, 0),
                prefixlen: 24,
                broadcast: None,
            }),
        ),
        make_interface(
            "tailscale0",
            if_addrs::IfAddr::V4(if_addrs::Ifv4Addr {
                ip: Ipv4Addr::new(100, 101, 42, 7),
                netmask: Ipv4Addr::new(255, 192, 0, 0),
                prefixlen: 10,
                broadcast: None,
            }),
        ),
        make_interface(
            "eth0",
            if_addrs::IfAddr::V6(if_addrs::Ifv6Addr {
                ip: "fe80::1".parse::<Ipv6Addr>().expect("link-local v6"),
                netmask: Ipv6Addr::UNSPECIFIED,
                prefixlen: 64,
                broadcast: None,
            }),
        ),
        make_interface(
            "eth0",
            if_addrs::IfAddr::V6(if_addrs::Ifv6Addr {
                ip: "fd12:3456::1".parse::<Ipv6Addr>().expect("ula v6"),
                netmask: Ipv6Addr::UNSPECIFIED,
                prefixlen: 64,
                broadcast: None,
            }),
        ),
        make_interface(
            "eth0",
            if_addrs::IfAddr::V6(if_addrs::Ifv6Addr {
                ip: "2606:4700::1111".parse::<Ipv6Addr>().expect("global v6"),
                netmask: Ipv6Addr::UNSPECIFIED,
                prefixlen: 64,
                broadcast: None,
            }),
        ),
    ];

    let discovered = lan_addresses_from(interfaces);
    assert_eq!(discovered.len(), 4);
    assert!(discovered.iter().any(|entry| {
        entry.address == IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))
            && entry.scope == AddressScope::Private
    }));
    assert!(discovered.iter().any(|entry| {
        entry.address == IpAddr::V6("fd12:3456::1".parse().expect("v6"))
            && entry.scope == AddressScope::Private
    }));
    assert!(discovered.iter().any(|entry| {
        entry.address == IpAddr::V6("2606:4700::1111".parse().expect("v6"))
            && entry.scope == AddressScope::Global
    }));
    assert_eq!(
        classify_address(IpAddr::V6("2001:db8::1".parse().expect("doc v6"))),
        None
    );

    // Tailscale CGNAT 100.64.0.0/10 & ULA fd7a:115c:a1e0::/48 detection.
    assert!(is_tailscale_ipv4(Ipv4Addr::new(100, 64, 0, 1)));
    assert!(is_tailscale_ipv4(Ipv4Addr::new(100, 127, 255, 254)));
    assert!(!is_tailscale_ipv4(Ipv4Addr::new(100, 63, 255, 255)));
    assert!(!is_tailscale_ipv4(Ipv4Addr::new(100, 128, 0, 1)));
    assert!(is_tailscale_ipv4_str("100.100.100.100"));
    assert!(!is_tailscale_ipv4_str("192.168.1.1"));
    assert!(is_tailscale_ipv6(
        "fd7a:115c:a1e0::abc".parse().expect("ts v6")
    ));
    assert!(!is_tailscale_ipv6("fd00::1".parse().expect("non-ts v6")));
    assert!(is_tailscale_ip(IpAddr::V4(Ipv4Addr::new(100, 101, 42, 7))));

    let ts_only = filter_tailscale_lan_addresses(&discovered);
    assert_eq!(ts_only.len(), 1);
    assert_eq!(ts_only[0].interface, "tailscale0");

    // Pure `tailscale status --json` parsing.
    let running_json = r#"{
        "BackendState": "Running",
        "Self": {
            "DNSName": "devbox.tail1234.ts.net.",
            "TailscaleIPs": ["100.64.12.34", "fd7a:115c:a1e0::1", "192.168.0.5"],
            "CapMap": { "https": [] }
        }
    }"#;
    let status = parse_tailscale_status(running_json).expect("parse running status");
    assert!(status.is_running());
    assert_eq!(
        status.magic_dns_name.as_deref(),
        Some("devbox.tail1234.ts.net")
    );
    assert_eq!(
        status.tailnet_ipv4_addresses,
        vec![Ipv4Addr::new(100, 64, 12, 34)]
    );
    assert_eq!(
        status.tailnet_ipv6_addresses,
        vec!["fd7a:115c:a1e0::1".parse::<Ipv6Addr>().expect("ts v6")]
    );
    assert_eq!(status.https_serve_enabled, Some(true));
    let endpoint = status
        .https_endpoint(None)
        .expect("build endpoint")
        .expect("running node has endpoint");
    assert_eq!(endpoint.origin(), "https://devbox.tail1234.ts.net");
    assert_eq!(endpoint.scheme, EndpointScheme::Https);

    // Stopped Tailscale with cached DNSName must NOT report an active endpoint.
    let stopped_json = r#"{
        "BackendState": "Stopped",
        "Self": { "DNSName": "devbox.tail1234.ts.net." }
    }"#;
    let stopped = parse_tailscale_status(stopped_json).expect("parse stopped status");
    assert!(!stopped.is_running());
    assert_eq!(
        stopped.https_endpoint(None).expect("stopped endpoint"),
        None
    );
    assert!(parse_tailscale_status("[]").is_err());

    let custom_port =
        build_tailscale_https_endpoint("devbox.tail1234.ts.net.", Some(8443)).expect("custom port");
    assert_eq!(custom_port.origin(), "https://devbox.tail1234.ts.net:8443");
    let ipv6_lan =
        ShareableEndpoint::for_lan_address(IpAddr::V6("fd12::5".parse().expect("ula")), 3773)
            .expect("ipv6 lan endpoint");
    assert_eq!(ipv6_lan.origin(), "https://[fd12::5]:3773");
}

#[tokio::test]
async fn remote_route_trust_pr_route_set_hash_and_ssh_ownership_policy() {
    // 1. Route identity verification (no loopback fallback, HTTPS downgrade rejected).
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(HEALTH_ROUTE))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "environment_id": "env-remote-7"
        })))
        .mount(&server)
        .await;

    let client = reqwest::Client::new();
    let verified = verify_route_identity(
        &client,
        &RouteTarget::loopback(server.uri(), "env-remote-7"),
    )
    .await
    .expect("matching route identity must verify");
    assert_eq!(verified.environment_id, "env-remote-7");

    // Wrong environment id fails.
    assert!(matches!(
        verify_route_identity(&client, &RouteTarget::loopback(server.uri(), "env-other")).await,
        Err(RuntimeError::Unauthorized(_))
    ));

    // HTTPS-paired credential refuses downgrade to plain HTTP (even on loopback).
    assert!(matches!(
        verify_route_identity(&client, &RouteTarget::https(server.uri(), "env-remote-7")).await,
        Err(RuntimeError::Unauthorized(_))
    ));

    // Non-loopback plaintext HTTP is rejected without any loopback fallback.
    assert!(matches!(
        verify_route_identity(
            &client,
            &RouteTarget::loopback("http://192.168.1.99:3773", "env-remote-7"),
        )
        .await,
        Err(RuntimeError::InvalidInput(_))
    ));

    // 2. Order-independent PR route-set trust hash.
    let routes_a = vec![
        "https://alpha.tailnet.ts.net/".to_owned(),
        "https://beta.example.com:8443".to_owned(),
    ];
    let routes_reordered = vec![
        "https://BETA.EXAMPLE.COM:8443/".to_owned(),
        "https://alpha.tailnet.ts.net".to_owned(),
        "https://alpha.tailnet.ts.net/".to_owned(),
    ];
    let hash_a = route_set_trust_hash(&routes_a).expect("hash a");
    let hash_reordered = route_set_trust_hash(&routes_reordered).expect("hash reordered");
    assert_eq!(hash_a, hash_reordered);
    assert!(!route_set_revoked(&hash_a, &hash_reordered));

    let routes_added = vec![
        "https://alpha.tailnet.ts.net".to_owned(),
        "https://beta.example.com:8443".to_owned(),
        "https://gamma.example.com".to_owned(),
    ];
    let hash_added = route_set_trust_hash(&routes_added).expect("hash added");
    assert!(route_set_revoked(&hash_a, &hash_added));

    // 3. SSH tunnel ownership & disconnect cleanup policy.
    let managed = SshTunnelDescriptor::new("dev.example.com", 43773, 3773, true)
        .expect("managed tunnel")
        .with_user("alice")
        .expect("ssh user")
        .with_remote_pid(4242)
        .with_launcher_id("desktop-a");
    assert_eq!(
        managed.ownership(),
        RemoteServerOwnership::StartedByLauncher
    );
    assert!(managed.should_stop_remote_server());
    let managed_cleanup = managed.cleanup_plan();
    assert!(managed_cleanup.close_local_tunnel);
    assert!(managed_cleanup.stop_remote_server);
    assert_eq!(managed_cleanup.remote_pid, Some(4242));
    assert!(!managed_cleanup.leaves_remote_server_running());

    // Another launcher disconnecting must NOT stop desktop-a's server.
    let foreign_cleanup = managed.cleanup_plan_for_launcher(Some("desktop-b"));
    assert!(foreign_cleanup.close_local_tunnel);
    assert!(!foreign_cleanup.stop_remote_server);
    assert_eq!(foreign_cleanup.remote_pid, None);
    assert!(foreign_cleanup.leaves_remote_server_running());

    // Same launcher disconnecting MAY stop its own server.
    let same_cleanup = managed.cleanup_plan_for_launcher(Some("desktop-a"));
    assert!(same_cleanup.stop_remote_server);
    assert_eq!(same_cleanup.remote_pid, Some(4242));

    // Discovered already-running server must NEVER be stopped on disconnect.
    let discovered = SshTunnelDescriptor::new("dev.example.com", 43774, 3773, false)
        .expect("discovered tunnel")
        .with_remote_pid(9001);
    assert_eq!(
        discovered.ownership(),
        RemoteServerOwnership::DiscoveredExisting
    );
    assert!(!discovered.should_stop_remote_server());
    let discovered_cleanup = discovered.cleanup_plan();
    assert!(discovered_cleanup.close_local_tunnel);
    assert!(!discovered_cleanup.stop_remote_server);
    assert_eq!(discovered_cleanup.remote_pid, None);
    assert!(discovered_cleanup.leaves_remote_server_running());

    let args = managed.ssh_forward_args();
    assert!(
        args.windows(2)
            .any(|pair| pair == ["--", "alice@dev.example.com"])
    );
    assert!(SshTunnelDescriptor::new("-oProxyCommand=evil", 43775, 3773, false).is_err());
}

// ================================================================================================
// Phase 3E Security Audit Regression Tests (C-3, C-4, H-1, H-3, H-5, M-2, L-2)
// ================================================================================================

#[test]
fn security_audit_public_session_ids_redacted_debug_and_revocation() {
    let now = fixed_now();
    let (service, _dir) = new_auth_service(None);

    let first = service
        .issue_local_session(
            "alice",
            session_methods::LOCAL,
            all_grantable_scopes(),
            None,
            now,
        )
        .expect("issue first session");
    let second = service
        .issue_local_session(
            "bob",
            session_methods::LOCAL,
            BTreeSet::from([AuthEnvironmentScope::OrchestrationRead]),
            None,
            now,
        )
        .expect("issue second session");

    let expected_first_pub = public_session_id(&first.session_id);
    assert!(expected_first_pub.starts_with("sess_"));
    assert_ne!(expected_first_pub, first.session_id);

    let sessions = service.list_sessions(now).expect("list sessions");
    let first_summary = sessions
        .iter()
        .find(|s| s.session_id == first.session_id)
        .expect("first session summary");
    assert_eq!(first_summary.public_id, expected_first_pub);

    // M-2: Debug formatting must redact raw bearer tokens, cookies, and pairing credentials.
    let issued_dbg = format!("{first:?}");
    assert!(!issued_dbg.contains(&first.session_id));
    assert!(issued_dbg.contains("[REDACTED]"));

    let summary_dbg = format!("{first_summary:?}");
    assert!(!summary_dbg.contains(&first.session_id));
    assert!(summary_dbg.contains(&first_summary.public_id));
    assert!(summary_dbg.contains("[REDACTED]"));

    let req_with_secrets = AuthRequest::new("GET", "https://rom.local/api/auth/session")
        .with_bearer(&first.session_id)
        .with_session_cookie("secret-cookie-val")
        .with_dpop_proof("eyJ.secret.proof");
    let req_dbg = format!("{req_with_secrets:?}");
    assert!(!req_dbg.contains(&first.session_id));
    assert!(!req_dbg.contains("secret-cookie-val"));
    assert!(!req_dbg.contains("eyJ.secret.proof"));

    let authed = service
        .authenticate(
            &AuthRequest::new("GET", "https://rom.local/api/auth/session")
                .with_bearer(&first.session_id),
            now,
        )
        .expect("authenticate first");
    let authed_dbg = format!("{authed:?}");
    assert!(!authed_dbg.contains(&first.session_id));
    assert!(authed_dbg.contains("[REDACTED]"));

    let exchange = ExchangePairingCredential::new("super-secret-pairing-code");
    let exchange_dbg = format!("{exchange:?}");
    assert!(!exchange_dbg.contains("super-secret-pairing-code"));
    assert!(exchange_dbg.contains("[REDACTED]"));

    let db_session = rom_storage::stores::auth::AuthSession {
        session_id: "raw-db-session-secret".to_owned(),
        ..Default::default()
    };
    assert!(!format!("{db_session:?}").contains("raw-db-session-secret"));
    assert!(format!("{db_session:?}").contains("[REDACTED]"));

    let db_pairing = rom_storage::stores::auth::PairingLink {
        credential: "raw-db-pairing-secret".to_owned(),
        ..Default::default()
    };
    assert!(!format!("{db_pairing:?}").contains("raw-db-pairing-secret"));
    assert!(format!("{db_pairing:?}").contains("[REDACTED]"));

    let db_task = rom_storage::stores::scheduled_tasks::ScheduledTask {
        webhook_token: Some("raw-webhook-token-secret".to_owned()),
        webhook_secret: Some("raw-webhook-hmac-secret".to_owned()),
        ..Default::default()
    };
    let db_task_dbg = format!("{db_task:?}");
    assert!(!db_task_dbg.contains("raw-webhook-token-secret"));
    assert!(!db_task_dbg.contains("raw-webhook-hmac-secret"));
    assert!(db_task_dbg.contains("[REDACTED]"));

    // C-3: Revoking by public session ID invalidates the live session cleanly.
    let second_pub = public_session_id(&second.session_id);
    service
        .revoke_session(&second_pub, now)
        .expect("revoke by public_id");
    assert!(matches!(
        service.authenticate(
            &AuthRequest::new("GET", "https://rom.local/api/auth/session")
                .with_bearer(&second.session_id),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));
}

#[test]
fn security_audit_structured_secret_refs_oauth_revocation_dpop_and_guest_errors() {
    let now = fixed_now();

    // H-1: Structured Milestone 1 SecretReference objects require providers:manage.
    let structured_secret = json!({
        "providers": {
            "openai": {
                "apiKey": {
                    "provider": "1password",
                    "reference": "op://vault/openai/api-key"
                }
            }
        }
    });
    assert!(contains_secret_reference(&structured_secret));
    assert!(requires_providers_manage(&structured_secret));

    let empty_structured = json!({
        "provider": "",
        "reference": "op://vault/openai/api-key"
    });
    assert!(!contains_secret_reference(&empty_structured));

    let (service, _dir) = new_auth_service(None);
    let mut settings_only = admin_caller(&service, now);
    settings_only.scopes = BTreeSet::from([AuthEnvironmentScope::SettingsWrite]);
    assert!(matches!(
        service.authorize_rpc(
            &settings_only,
            "server.checkOtlpEndpoint",
            Some(&structured_secret),
            false,
            false,
        ),
        Err(RuntimeError::Forbidden(_))
    ));

    // C-4 & H-3: Peer-link client flag and stateless MCP OAuth token revocation.
    let oauth = McpOAuthService::new(AuthSigningKey::random());
    let verifier = "romulus-audit-pkce-verifier-0123456789abcdefghijklmnopqrstuvwxyz";
    let challenge = pkce_challenge_s256(verifier);

    let regular_client = oauth
        .register_client(&ClientMetadata {
            client_name: Some("Third-Party MCP".to_owned()),
            redirect_uris: vec!["http://127.0.0.1:4101/callback".to_owned()],
            software_id: None,
        })
        .expect("register regular client");
    let regular_auth = oauth
        .validate_authorization(
            &AuthorizationRequest {
                client_id: regular_client.client_id.expose().to_owned(),
                redirect_uri: "http://127.0.0.1:4101/callback".to_owned(),
                code_challenge: challenge.clone(),
                code_challenge_method: Some("S256".to_owned()),
                state: None,
                scope: None,
                resource: None,
            },
            None,
        )
        .expect("validate regular auth");
    let regular_code = oauth
        .approve(&regular_auth, AuthMcpClientAccess::FullAccess, now)
        .expect("approve regular");
    let regular_grant = oauth
        .exchange_code(
            &TokenRequest::new(
                regular_code.code.expose(),
                "http://127.0.0.1:4101/callback",
                regular_client.client_id.expose(),
                verifier,
            ),
            now,
        )
        .expect("exchange regular");
    let regular_claims = oauth
        .verify_access_token(regular_grant.access_token.expose(), now)
        .expect("verify regular token");
    assert!(!regular_claims.peer_link);

    // Revoking an invalid token returns false; revoking a real token invalidates it immediately.
    assert!(!oauth.revoke_token("forged.token", now));
    assert!(oauth.revoke_token(regular_grant.access_token.expose(), now));
    assert!(matches!(
        oauth.verify_access_token(regular_grant.access_token.expose(), now),
        Err(RuntimeError::Unauthorized(_))
    ));

    let peer_client = oauth
        .register_client(&ClientMetadata {
            client_name: Some(PEER_LINK_SOFTWARE_ID.to_owned()),
            redirect_uris: vec!["http://127.0.0.1:4102/callback".to_owned()],
            software_id: Some(PEER_LINK_SOFTWARE_ID.to_owned()),
        })
        .expect("register peer client");
    let peer_auth = oauth
        .validate_authorization(
            &AuthorizationRequest {
                client_id: peer_client.client_id.expose().to_owned(),
                redirect_uri: "http://127.0.0.1:4102/callback".to_owned(),
                code_challenge: challenge,
                code_challenge_method: Some("S256".to_owned()),
                state: None,
                scope: None,
                resource: None,
            },
            None,
        )
        .expect("validate peer auth");
    let peer_code = oauth
        .approve(&peer_auth, AuthMcpClientAccess::FullAccess, now)
        .expect("approve peer");
    let peer_grant = oauth
        .exchange_code(
            &TokenRequest::new(
                peer_code.code.expose(),
                "http://127.0.0.1:4102/callback",
                peer_client.client_id.expose(),
                verifier,
            ),
            now,
        )
        .expect("exchange peer");
    let peer_claims = oauth
        .verify_access_token(peer_grant.access_token.expose(), now)
        .expect("verify peer token");
    assert!(peer_claims.peer_link);
    assert_eq!(
        peer_claims.client_name.as_deref(),
        Some(PEER_LINK_SOFTWARE_ID)
    );

    // H-5: ReusableDevCredential must verify DPoP proof when one is supplied (never silently skip).
    let dev_raw_token = "dev-secret-token-for-dpop";
    let dev_cred = ReusableDevCredential::from_config(
        ServerMode::Web,
        Some("http://localhost:5173"),
        Some(dev_raw_token),
    )
    .expect("web dev mode resolves credential");
    let (dev_service, _dev_dir) = new_auth_service(Some(dev_cred));
    let dev_url = "https://rom.local/api/auth/session";
    assert!(
        dev_service
            .authenticate(
                &AuthRequest::new("GET", dev_url).with_bearer(dev_raw_token),
                now,
            )
            .is_ok()
    );
    assert!(matches!(
        dev_service.authenticate(
            &AuthRequest::new("GET", dev_url)
                .with_bearer(dev_raw_token)
                .with_dpop_proof("not-a-valid-dpop-jwt"),
            now,
        ),
        Err(RuntimeError::Unauthorized(_))
    ));
    let (dpop_key, dpop_jwk, _thumbprint) = p256_keypair(23);
    let dev_ath = compute_access_token_hash(dev_raw_token);
    let valid_dev_proof = mint_dpop_proof(
        &dpop_key,
        &dpop_jwk,
        "GET",
        dev_url,
        "jti-dev-1",
        now.timestamp(),
        Some(&dev_ath),
    );
    assert!(
        dev_service
            .authenticate(
                &AuthRequest::new("GET", dev_url)
                    .with_bearer(dev_raw_token)
                    .with_dpop_proof(&valid_dev_proof),
                now,
            )
            .is_ok()
    );

    // L-2: Closed, replaced, archived, and generation-bumped guest shares return one uniform message.
    let guest_tokens = GuestShareTokens::new(service.signing_key().clone());
    let claim = GuestShareClaim {
        thread_id: "thread-uniform".to_owned(),
        share_id: "share-uniform".to_owned(),
        generation: 1,
        hostname: "share.example.com".to_owned(),
    };
    let guest_token = guest_tokens.issue(&claim, now).expect("issue guest token");
    let served = vec!["share.example.com".to_owned()];
    let active = GuestShareState::active("thread-uniform", "share-uniform", 1, "share.example.com");

    let mut inactive_messages = Vec::new();
    for status in [
        GuestShareStatus::Closed,
        GuestShareStatus::Replaced,
        GuestShareStatus::Archived,
    ] {
        let Err(RuntimeError::Unauthorized(msg)) = guest_tokens.verify(
            guest_token.expose(),
            "share.example.com",
            &active.clone().with_status(status),
            &served,
            now,
        ) else {
            panic!("expected Unauthorized for status {status:?}");
        };
        inactive_messages.push(msg);
    }
    let bumped = GuestShareState::active("thread-uniform", "share-uniform", 2, "share.example.com");
    let Err(RuntimeError::Unauthorized(gen_msg)) = guest_tokens.verify(
        guest_token.expose(),
        "share.example.com",
        &bumped,
        &served,
        now,
    ) else {
        panic!("expected Unauthorized for generation mismatch");
    };
    inactive_messages.push(gen_msg);
    for msg in &inactive_messages {
        assert_eq!(msg, "the guest share is no longer active");
    }
}
