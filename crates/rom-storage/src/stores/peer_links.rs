//! Peer environment links (`peer_environment_links`) and the waiting link requests that produce
//! them.
//!
//! A link is the local record of another Romulus environment this machine can reach. Incoming
//! requests are not their own table: they are `link_request` turn items, indexed by
//! `orchestration_v2_projection_turn_items_waiting_link_idx`, so this module reads both.

use rusqlite::{Connection, OptionalExtension};

use crate::error::{SqlResultExt, StorageResult};

/// One linked peer environment (`peer_environment_links`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PeerLink {
    /// Remote environment id; the primary key.
    pub environment_id: String,
    /// Keyring entry name holding the link's shared secret.
    pub secret_name: String,
    /// Human label shown in the UI.
    pub label: String,
    /// Candidate base URLs, as JSON.
    pub urls_json: String,
    /// Access level the peer granted (`read`, `write`, ...).
    pub access: String,
    /// ISO-8601 link time.
    pub linked_at: String,
    /// ISO-8601 link expiry.
    pub expires_at: String,
    /// ISO-8601 time the peer was last reached.
    pub last_reached_at: Option<String>,
    /// Last reachability failure.
    pub last_error: Option<String>,
    /// Whether the link is fenced off and must be re-established.
    pub fenced: bool,
}

/// One waiting `link_request` turn item.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkRequest {
    /// Thread the request arrived in.
    pub thread_id: String,
    /// Turn item carrying the request.
    pub turn_item_id: String,
    /// Turn the request belongs to.
    pub run_id: Option<String>,
    /// ISO-8601 last-update time.
    pub updated_at: String,
    /// Request payload, as JSON.
    pub payload_json: String,
}

const PEER_LINK_COLUMNS: &str = "environment_id, secret_name, label, urls_json, access, linked_at, \
     expires_at, last_reached_at, last_error, fenced";

/// Inserts or replaces a peer link.
pub fn upsert_link(connection: &Connection, link: &PeerLink) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO peer_environment_links (environment_id, secret_name, label, urls_json,
                 access, linked_at, expires_at, last_reached_at, last_error, fenced)
             VALUES (:environment_id, :secret_name, :label, :urls_json, :access, :linked_at,
                 :expires_at, :last_reached_at, :last_error, :fenced)
             ON CONFLICT (environment_id) DO UPDATE SET
                 secret_name = excluded.secret_name,
                 label = excluded.label,
                 urls_json = excluded.urls_json,
                 access = excluded.access,
                 linked_at = excluded.linked_at,
                 expires_at = excluded.expires_at,
                 last_reached_at = excluded.last_reached_at,
                 last_error = excluded.last_error,
                 fenced = excluded.fenced",
            rusqlite::named_params! {
                ":environment_id": link.environment_id,
                ":secret_name": link.secret_name,
                ":label": link.label,
                ":urls_json": link.urls_json,
                ":access": link.access,
                ":linked_at": link.linked_at,
                ":expires_at": link.expires_at,
                ":last_reached_at": link.last_reached_at,
                ":last_error": link.last_error,
                ":fenced": link.fenced,
            },
        )
        .sql("upsert peer link")?;
    Ok(())
}

fn map_peer_link(row: &rusqlite::Row<'_>) -> rusqlite::Result<PeerLink> {
    Ok(PeerLink {
        environment_id: row.get("environment_id")?,
        secret_name: row.get("secret_name")?,
        label: row.get("label")?,
        urls_json: row.get("urls_json")?,
        access: row.get("access")?,
        linked_at: row.get("linked_at")?,
        expires_at: row.get("expires_at")?,
        last_reached_at: row.get("last_reached_at")?,
        last_error: row.get("last_error")?,
        fenced: row.get("fenced")?,
    })
}

/// Reads one peer link.
pub fn find_link(connection: &Connection, environment_id: &str) -> StorageResult<Option<PeerLink>> {
    connection
        .query_row(
            &format!(
                "SELECT {PEER_LINK_COLUMNS} FROM peer_environment_links WHERE environment_id = ?1"
            ),
            [environment_id],
            map_peer_link,
        )
        .optional()
        .sql("read peer link")
}

/// Lists every peer link, newest first.
pub fn list_links(connection: &Connection) -> StorageResult<Vec<PeerLink>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {PEER_LINK_COLUMNS} FROM peer_environment_links
             ORDER BY linked_at DESC, environment_id ASC"
        ))
        .sql("prepare peer link listing")?;
    let rows = statement
        .query_map([], map_peer_link)
        .sql("list peer links")?;
    let mut links = Vec::new();
    for row in rows {
        links.push(row.sql("decode peer link")?);
    }
    Ok(links)
}

/// Lists the links that are neither fenced nor expired at `now`.
pub fn list_active_links(connection: &Connection, now: &str) -> StorageResult<Vec<PeerLink>> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT {PEER_LINK_COLUMNS} FROM peer_environment_links
             WHERE fenced = 0 AND expires_at > ?1
             ORDER BY linked_at DESC, environment_id ASC"
        ))
        .sql("prepare active peer link listing")?;
    let rows = statement
        .query_map([now], map_peer_link)
        .sql("list active peer links")?;
    let mut links = Vec::new();
    for row in rows {
        links.push(row.sql("decode peer link")?);
    }
    Ok(links)
}

/// Records a successful reach of a peer, clearing the previous failure.
pub fn record_reachable(
    connection: &Connection,
    environment_id: &str,
    last_reached_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE peer_environment_links
             SET last_reached_at = :last_reached_at, last_error = NULL
             WHERE environment_id = :environment_id",
            rusqlite::named_params! {
                ":environment_id": environment_id,
                ":last_reached_at": last_reached_at,
            },
        )
        .sql("record peer reachability")?;
    Ok(changed == 1)
}

/// Records a failed reach of a peer.
pub fn record_unreachable(
    connection: &Connection,
    environment_id: &str,
    last_error: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE peer_environment_links SET last_error = :last_error
             WHERE environment_id = :environment_id",
            rusqlite::named_params! {
                ":environment_id": environment_id,
                ":last_error": last_error,
            },
        )
        .sql("record peer reachability error")?;
    Ok(changed == 1)
}

/// Fences or unfences a peer link. A fenced link is skipped by every transport until the user
/// re-establishes it, which is what stops a rotated secret from being retried forever.
pub fn set_fenced(
    connection: &Connection,
    environment_id: &str,
    fenced: bool,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE peer_environment_links SET fenced = :fenced WHERE environment_id = :environment_id",
            rusqlite::named_params! {
                ":environment_id": environment_id,
                ":fenced": fenced,
            },
        )
        .sql("fence peer link")?;
    Ok(changed == 1)
}

/// Deletes a peer link, returning `false` when it did not exist.
pub fn delete_link(connection: &Connection, environment_id: &str) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "DELETE FROM peer_environment_links WHERE environment_id = ?1",
            [environment_id],
        )
        .sql("delete peer link")?;
    Ok(changed == 1)
}

/// Lists every waiting `link_request` item across threads, newest first.
pub fn list_waiting_link_requests(connection: &Connection) -> StorageResult<Vec<LinkRequest>> {
    let mut statement = connection
        .prepare(
            "SELECT thread_id, turn_item_id, run_id, updated_at, payload_json
             FROM orchestration_v2_projection_turn_items
             WHERE type = 'link_request' AND status = 'waiting'
             ORDER BY updated_at DESC, turn_item_id DESC",
        )
        .sql("prepare waiting link request listing")?;
    let rows = statement
        .query_map([], |row| {
            Ok(LinkRequest {
                thread_id: row.get("thread_id")?,
                turn_item_id: row.get("turn_item_id")?,
                run_id: row.get("run_id")?,
                updated_at: row.get("updated_at")?,
                payload_json: row.get("payload_json")?,
            })
        })
        .sql("list waiting link requests")?;
    let mut requests = Vec::new();
    for row in rows {
        requests.push(row.sql("decode link request")?);
    }
    Ok(requests)
}

/// Lists the waiting `link_request` items of one thread, newest first.
pub fn list_waiting_link_requests_for_thread(
    connection: &Connection,
    thread_id: &str,
) -> StorageResult<Vec<LinkRequest>> {
    let mut statement = connection
        .prepare(
            "SELECT thread_id, turn_item_id, run_id, updated_at, payload_json
             FROM orchestration_v2_projection_turn_items
             WHERE thread_id = ?1 AND type = 'link_request' AND status = 'waiting'
             ORDER BY updated_at DESC, turn_item_id DESC",
        )
        .sql("prepare waiting link request listing")?;
    let rows = statement
        .query_map([thread_id], |row| {
            Ok(LinkRequest {
                thread_id: row.get("thread_id")?,
                turn_item_id: row.get("turn_item_id")?,
                run_id: row.get("run_id")?,
                updated_at: row.get("updated_at")?,
                payload_json: row.get("payload_json")?,
            })
        })
        .sql("list waiting link requests for thread")?;
    let mut requests = Vec::new();
    for row in rows {
        requests.push(row.sql("decode link request")?);
    }
    Ok(requests)
}
