//! Auth persistence: `auth_sessions`, `auth_pairing_links`, and `auth_connect_devices`.
//!
//! The tables store credentials as opaque strings; hashing, signing, and scope evaluation live in
//! the runtime. What matters here is that a session can be revoked, a pairing link can be consumed
//! exactly once, and a connect device is remembered after approval.

use std::fmt;

use rusqlite::{Connection, OptionalExtension};

use crate::error::{SqlResultExt, StorageResult};

/// One auth session row (`auth_sessions`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct AuthSession {
    /// Opaque session id presented by the client.
    pub session_id: String,
    /// Authenticated subject (user or device).
    pub subject: String,
    /// Granted scopes, as stored.
    pub scopes: String,
    /// How the session was created (`pairing`, `local`, ...).
    pub method: String,
    /// Human label for the client.
    pub client_label: Option<String>,
    /// Client IP address, when known.
    pub client_ip_address: Option<String>,
    /// Client user agent, when known.
    pub client_user_agent: Option<String>,
    /// `desktop`, `mobile`, `web`, `cli`, or `unknown`.
    pub client_device_type: String,
    /// Client OS, when known.
    pub client_os: Option<String>,
    /// Client browser, when known.
    pub client_browser: Option<String>,
    /// ISO-8601 issue time.
    pub issued_at: String,
    /// ISO-8601 expiry time.
    pub expires_at: String,
    /// ISO-8601 time of the last request made with the session.
    pub last_connected_at: Option<String>,
    /// ISO-8601 revocation time.
    pub revoked_at: Option<String>,
    /// Client surface (`desktop`, `web`, `mobile`), when known.
    pub client_surface: Option<String>,
    /// Client app version, when known.
    pub client_app_version: Option<String>,
    /// Thumbprint of the client's proof key, when it presented one.
    pub proof_key_thumbprint: Option<String>,
}

impl fmt::Debug for AuthSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthSession")
            .field("session_id", &"[REDACTED]")
            .field("subject", &self.subject)
            .field("scopes", &self.scopes)
            .field("method", &self.method)
            .field("client_label", &self.client_label)
            .field("client_ip_address", &self.client_ip_address)
            .field("client_user_agent", &self.client_user_agent)
            .field("client_device_type", &self.client_device_type)
            .field("client_os", &self.client_os)
            .field("client_browser", &self.client_browser)
            .field("issued_at", &self.issued_at)
            .field("expires_at", &self.expires_at)
            .field("last_connected_at", &self.last_connected_at)
            .field("revoked_at", &self.revoked_at)
            .field("client_surface", &self.client_surface)
            .field("client_app_version", &self.client_app_version)
            .field("proof_key_thumbprint", &self.proof_key_thumbprint)
            .finish()
    }
}

/// One pairing link row (`auth_pairing_links`).
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PairingLink {
    /// Stable pairing link id.
    pub id: String,
    /// Single-use credential handed to the client.
    pub credential: String,
    /// How the link was produced (`qr`, `url`, ...).
    pub method: String,
    /// Scopes the link will grant.
    pub scopes: String,
    /// Subject the link will bind to.
    pub subject: String,
    /// Human label for the device that pairs.
    pub label: Option<String>,
    /// ISO-8601 creation time.
    pub created_at: String,
    /// ISO-8601 expiry time.
    pub expires_at: String,
    /// ISO-8601 consumption time.
    pub consumed_at: Option<String>,
    /// ISO-8601 revocation time.
    pub revoked_at: Option<String>,
    /// Thumbprint of the pairing proof key.
    pub proof_key_thumbprint: Option<String>,
    /// Whether a connect request must be approved by the user.
    pub requires_connect_approval: bool,
    /// Client metadata the pairing request carried, as JSON.
    pub requested_client_json: Option<String>,
    /// Whether the connect request was denied.
    pub connect_denied: bool,
}

impl fmt::Debug for PairingLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PairingLink")
            .field("id", &self.id)
            .field("credential", &"[REDACTED]")
            .field("method", &self.method)
            .field("scopes", &self.scopes)
            .field("subject", &self.subject)
            .field("label", &self.label)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .field("consumed_at", &self.consumed_at)
            .field("revoked_at", &self.revoked_at)
            .field("proof_key_thumbprint", &self.proof_key_thumbprint)
            .field("requires_connect_approval", &self.requires_connect_approval)
            .field("requested_client_json", &self.requested_client_json)
            .field("connect_denied", &self.connect_denied)
            .finish()
    }
}

/// One approved connect device (`auth_connect_devices`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectDevice {
    /// Thumbprint of the device's proof key; the primary key.
    pub proof_key_thumbprint: String,
    /// Client metadata captured at approval, as JSON.
    pub client_json: Option<String>,
    /// ISO-8601 approval time.
    pub approved_at: String,
}

/// Inserts or replaces an auth session.
pub fn upsert_session(connection: &Connection, session: &AuthSession) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO auth_sessions (session_id, subject, scopes, method, client_label,
                 client_ip_address, client_user_agent, client_device_type, client_os,
                 client_browser, issued_at, expires_at, last_connected_at, revoked_at,
                 client_surface, client_app_version, proof_key_thumbprint)
             VALUES (:session_id, :subject, :scopes, :method, :client_label, :client_ip_address,
                 :client_user_agent, :client_device_type, :client_os, :client_browser, :issued_at,
                 :expires_at, :last_connected_at, :revoked_at, :client_surface,
                 :client_app_version, :proof_key_thumbprint)
             ON CONFLICT (session_id) DO UPDATE SET
                 subject = excluded.subject,
                 scopes = excluded.scopes,
                 method = excluded.method,
                 client_label = excluded.client_label,
                 client_ip_address = excluded.client_ip_address,
                 client_user_agent = excluded.client_user_agent,
                 client_device_type = excluded.client_device_type,
                 client_os = excluded.client_os,
                 client_browser = excluded.client_browser,
                 expires_at = excluded.expires_at,
                 last_connected_at = excluded.last_connected_at,
                 revoked_at = excluded.revoked_at,
                 client_surface = excluded.client_surface,
                 client_app_version = excluded.client_app_version,
                 proof_key_thumbprint = excluded.proof_key_thumbprint",
            rusqlite::named_params! {
                ":session_id": session.session_id,
                ":subject": session.subject,
                ":scopes": session.scopes,
                ":method": session.method,
                ":client_label": session.client_label,
                ":client_ip_address": session.client_ip_address,
                ":client_user_agent": session.client_user_agent,
                ":client_device_type": session.client_device_type,
                ":client_os": session.client_os,
                ":client_browser": session.client_browser,
                ":issued_at": session.issued_at,
                ":expires_at": session.expires_at,
                ":last_connected_at": session.last_connected_at,
                ":revoked_at": session.revoked_at,
                ":client_surface": session.client_surface,
                ":client_app_version": session.client_app_version,
                ":proof_key_thumbprint": session.proof_key_thumbprint,
            },
        )
        .sql("upsert auth session")?;
    Ok(())
}

/// Reads one auth session.
pub fn find_session(
    connection: &Connection,
    session_id: &str,
) -> StorageResult<Option<AuthSession>> {
    connection
        .query_row(
            "SELECT session_id, subject, scopes, method, client_label, client_ip_address,
                    client_user_agent, client_device_type, client_os, client_browser, issued_at,
                    expires_at, last_connected_at, revoked_at, client_surface, client_app_version,
                    proof_key_thumbprint
             FROM auth_sessions WHERE session_id = ?1",
            [session_id],
            |row| {
                Ok(AuthSession {
                    session_id: row.get("session_id")?,
                    subject: row.get("subject")?,
                    scopes: row.get("scopes")?,
                    method: row.get("method")?,
                    client_label: row.get("client_label")?,
                    client_ip_address: row.get("client_ip_address")?,
                    client_user_agent: row.get("client_user_agent")?,
                    client_device_type: row.get("client_device_type")?,
                    client_os: row.get("client_os")?,
                    client_browser: row.get("client_browser")?,
                    issued_at: row.get("issued_at")?,
                    expires_at: row.get("expires_at")?,
                    last_connected_at: row.get("last_connected_at")?,
                    revoked_at: row.get("revoked_at")?,
                    client_surface: row.get("client_surface")?,
                    client_app_version: row.get("client_app_version")?,
                    proof_key_thumbprint: row.get("proof_key_thumbprint")?,
                })
            },
        )
        .optional()
        .sql("read auth session")
}

/// Lists unrevoked, unexpired sessions, newest first.
pub fn list_active_sessions(connection: &Connection, now: &str) -> StorageResult<Vec<AuthSession>> {
    let mut statement = connection
        .prepare(
            "SELECT session_id, subject, scopes, method, client_label, client_ip_address,
                    client_user_agent, client_device_type, client_os, client_browser, issued_at,
                    expires_at, last_connected_at, revoked_at, client_surface, client_app_version,
                    proof_key_thumbprint
             FROM auth_sessions
             WHERE revoked_at IS NULL AND expires_at > ?1
             ORDER BY issued_at DESC, session_id ASC",
        )
        .sql("prepare active session listing")?;
    let rows = statement
        .query_map([now], |row| {
            Ok(AuthSession {
                session_id: row.get("session_id")?,
                subject: row.get("subject")?,
                scopes: row.get("scopes")?,
                method: row.get("method")?,
                client_label: row.get("client_label")?,
                client_ip_address: row.get("client_ip_address")?,
                client_user_agent: row.get("client_user_agent")?,
                client_device_type: row.get("client_device_type")?,
                client_os: row.get("client_os")?,
                client_browser: row.get("client_browser")?,
                issued_at: row.get("issued_at")?,
                expires_at: row.get("expires_at")?,
                last_connected_at: row.get("last_connected_at")?,
                revoked_at: row.get("revoked_at")?,
                client_surface: row.get("client_surface")?,
                client_app_version: row.get("client_app_version")?,
                proof_key_thumbprint: row.get("proof_key_thumbprint")?,
            })
        })
        .sql("list active sessions")?;
    let mut sessions = Vec::new();
    for row in rows {
        sessions.push(row.sql("decode auth session")?);
    }
    Ok(sessions)
}

/// Records that a session was used at `last_connected_at`, returning `false` when it was gone.
pub fn touch_session(
    connection: &Connection,
    session_id: &str,
    last_connected_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE auth_sessions SET last_connected_at = :last_connected_at
             WHERE session_id = :session_id",
            rusqlite::named_params! {
                ":session_id": session_id,
                ":last_connected_at": last_connected_at,
            },
        )
        .sql("touch auth session")?;
    Ok(changed == 1)
}

/// Revokes a session, returning `false` when it was already revoked or unknown.
pub fn revoke_session(
    connection: &Connection,
    session_id: &str,
    revoked_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE auth_sessions SET revoked_at = :revoked_at
             WHERE session_id = :session_id AND revoked_at IS NULL",
            rusqlite::named_params! { ":session_id": session_id, ":revoked_at": revoked_at },
        )
        .sql("revoke auth session")?;
    Ok(changed == 1)
}

/// Inserts a pairing link, returning `false` when its id or credential already exists.
pub fn insert_pairing_link(connection: &Connection, link: &PairingLink) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "INSERT OR IGNORE INTO auth_pairing_links (id, credential, method, scopes, subject,
                 label, created_at, expires_at, consumed_at, revoked_at, proof_key_thumbprint,
                 requires_connect_approval, requested_client_json, connect_denied)
             VALUES (:id, :credential, :method, :scopes, :subject, :label, :created_at,
                 :expires_at, :consumed_at, :revoked_at, :proof_key_thumbprint,
                 :requires_connect_approval, :requested_client_json, :connect_denied)",
            rusqlite::named_params! {
                ":id": link.id,
                ":credential": link.credential,
                ":method": link.method,
                ":scopes": link.scopes,
                ":subject": link.subject,
                ":label": link.label,
                ":created_at": link.created_at,
                ":expires_at": link.expires_at,
                ":consumed_at": link.consumed_at,
                ":revoked_at": link.revoked_at,
                ":proof_key_thumbprint": link.proof_key_thumbprint,
                ":requires_connect_approval": link.requires_connect_approval,
                ":requested_client_json": link.requested_client_json,
                ":connect_denied": link.connect_denied,
            },
        )
        .sql("insert pairing link")?;
    Ok(changed == 1)
}

fn map_pairing_link(row: &rusqlite::Row<'_>) -> rusqlite::Result<PairingLink> {
    Ok(PairingLink {
        id: row.get("id")?,
        credential: row.get("credential")?,
        method: row.get("method")?,
        scopes: row.get("scopes")?,
        subject: row.get("subject")?,
        label: row.get("label")?,
        created_at: row.get("created_at")?,
        expires_at: row.get("expires_at")?,
        consumed_at: row.get("consumed_at")?,
        revoked_at: row.get("revoked_at")?,
        proof_key_thumbprint: row.get("proof_key_thumbprint")?,
        requires_connect_approval: row.get("requires_connect_approval")?,
        requested_client_json: row.get("requested_client_json")?,
        connect_denied: row.get("connect_denied")?,
    })
}

const PAIRING_LINK_COLUMNS: &str = "id, credential, method, scopes, subject, label, created_at, \
     expires_at, consumed_at, revoked_at, proof_key_thumbprint, requires_connect_approval, \
     requested_client_json, connect_denied";

/// Reads a pairing link by id.
pub fn find_pairing_link(connection: &Connection, id: &str) -> StorageResult<Option<PairingLink>> {
    connection
        .query_row(
            &format!("SELECT {PAIRING_LINK_COLUMNS} FROM auth_pairing_links WHERE id = ?1"),
            [id],
            map_pairing_link,
        )
        .optional()
        .sql("read pairing link")
}

/// Reads a pairing link by its single-use credential.
pub fn find_pairing_link_by_credential(
    connection: &Connection,
    credential: &str,
) -> StorageResult<Option<PairingLink>> {
    connection
        .query_row(
            &format!("SELECT {PAIRING_LINK_COLUMNS} FROM auth_pairing_links WHERE credential = ?1"),
            [credential],
            map_pairing_link,
        )
        .optional()
        .sql("read pairing link by credential")
}

/// Consumes a pairing link exactly once, returning `false` when it was already used or revoked.
pub fn consume_pairing_link(
    connection: &Connection,
    id: &str,
    consumed_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE auth_pairing_links SET consumed_at = :consumed_at
             WHERE id = :id AND consumed_at IS NULL AND revoked_at IS NULL",
            rusqlite::named_params! { ":id": id, ":consumed_at": consumed_at },
        )
        .sql("consume pairing link")?;
    Ok(changed == 1)
}

/// Revokes an unused pairing link, returning `false` when it was already spent or revoked.
pub fn revoke_pairing_link(
    connection: &Connection,
    id: &str,
    revoked_at: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "UPDATE auth_pairing_links SET revoked_at = :revoked_at
             WHERE id = :id AND consumed_at IS NULL AND revoked_at IS NULL",
            rusqlite::named_params! { ":id": id, ":revoked_at": revoked_at },
        )
        .sql("revoke pairing link")?;
    Ok(changed == 1)
}

/// Inserts or replaces an approved connect device.
pub fn upsert_connect_device(connection: &Connection, device: &ConnectDevice) -> StorageResult<()> {
    connection
        .execute(
            "INSERT INTO auth_connect_devices (proof_key_thumbprint, client_json, approved_at)
             VALUES (:proof_key_thumbprint, :client_json, :approved_at)
             ON CONFLICT (proof_key_thumbprint) DO UPDATE SET
                 client_json = excluded.client_json,
                 approved_at = excluded.approved_at",
            rusqlite::named_params! {
                ":proof_key_thumbprint": device.proof_key_thumbprint,
                ":client_json": device.client_json,
                ":approved_at": device.approved_at,
            },
        )
        .sql("upsert connect device")?;
    Ok(())
}

/// Reads an approved connect device by proof-key thumbprint.
pub fn find_connect_device(
    connection: &Connection,
    proof_key_thumbprint: &str,
) -> StorageResult<Option<ConnectDevice>> {
    connection
        .query_row(
            "SELECT proof_key_thumbprint, client_json, approved_at
             FROM auth_connect_devices WHERE proof_key_thumbprint = ?1",
            [proof_key_thumbprint],
            |row| {
                Ok(ConnectDevice {
                    proof_key_thumbprint: row.get("proof_key_thumbprint")?,
                    client_json: row.get("client_json")?,
                    approved_at: row.get("approved_at")?,
                })
            },
        )
        .optional()
        .sql("read connect device")
}

/// Forgets an approved connect device, returning `false` when it was not remembered.
pub fn delete_connect_device(
    connection: &Connection,
    proof_key_thumbprint: &str,
) -> StorageResult<bool> {
    let changed = connection
        .execute(
            "DELETE FROM auth_connect_devices WHERE proof_key_thumbprint = ?1",
            [proof_key_thumbprint],
        )
        .sql("delete connect device")?;
    Ok(changed == 1)
}
