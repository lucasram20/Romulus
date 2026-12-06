//! Peer links, `linkOrigin` fencing, and the read-only thread relay.
//!
//! A [peer link](links) is this environment's record of another one it can reach: the peer's OAuth
//! bearer token lives in a [`crate::keyring::SecretStore`], the row holds only its name, and no read
//! model ever carries the value. A link's approved access level is a ceiling on everything forwarded
//! through it, so a call can only ever narrow.
//!
//! Non-full-access links are fenced by [`LinkOrigin`]: work they start carries a stamp, and below
//! full access that work can only mutate threads with the same stamp. Full-access links are not
//! fenced, because their agents already run as this machine's OS user.
//!
//! [`PeerThreadRelay`] reads a linked environment's threads in the same stream format clients
//! already consume, so there is no second transcript schema to maintain.

pub mod fence;
pub mod links;
pub mod relay;

pub use fence::{
    FenceDecision, FencedOperation, LINK_ORIGIN_HEADER, LinkOrigin, enforce_link_origin_fence,
    fencing_link_origin, is_full_access,
};
pub use links::{
    InteractionMode, MODE_LIMIT_HEADER, PEER_CLIENT_PAIRING_TTL_SECONDS, PEER_LINK_SECRET_PREFIX,
    PeerClientPairing, PeerLinkManager, PeerLinkPolicy, PeerLinkRecord, UpsertPeerLink,
    intersect_mode_ceiling, mode_limit_header, namespace_idempotency_key, validate_peer_url,
};
pub use relay::{
    PEER_LINK_THREAD_HISTORY_ROUTE, PEER_LINK_THREAD_ITEM_ROUTE, PEER_LINK_THREAD_STREAM_ROUTE,
    PeerThreadRelay, RelayResponse, thread_query,
};
