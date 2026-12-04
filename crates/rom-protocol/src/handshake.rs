//! The `/ws` handshake: orchestration protocol version and client capabilities.
//!
//! Mirrors `packages/contracts/src/environment.ts` and the server's
//! `hasCompatibleOrchestrationProtocol` / `readSettingsClient` readers.

use std::borrow::Cow;

use crate::error::{ProtocolError, ProtocolResult};

/// The orchestration protocol generation this server speaks.
pub const ORCHESTRATION_PROTOCOL_VERSION: u32 = 2;

/// The same version as the wire writes it, in the query string and the header.
pub const ORCHESTRATION_PROTOCOL_VERSION_TEXT: &str = "2";

/// Query parameter a client names its protocol version in.
pub const ORCHESTRATION_PROTOCOL_QUERY_PARAM: &str = "orchestrationProtocol";

/// Header the HTTP orchestration routes require instead of the query parameter.
pub const ORCHESTRATION_PROTOCOL_HEADER: &str = "x-t3-orchestration-protocol";

/// Query parameter holding a client's comma-separated capabilities.
pub const CLIENT_CAPABILITIES_QUERY_PARAM: &str = "clientCapabilities";

/// Secret fields may hold a secret provider reference instead of a string.
pub const SETTINGS_SECRET_REFERENCES_CAPABILITY: &str = "settingsSecretReferences";

/// Usage limit sources may be of kind `http`, not only `cliproxy`.
pub const HTTP_USAGE_LIMIT_SOURCES_CAPABILITY: &str = "httpUsageLimitSources";

/// The capabilities a client advertised in its handshake.
///
/// Unknown values are kept verbatim so a newer client is not rejected, and so a
/// server can log what it did not understand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientCapabilities {
    advertised: Vec<String>,
}

impl ClientCapabilities {
    /// Reads a `clientCapabilities` query value.
    ///
    /// The split is exact: as in `readSettingsClient`, a value is `"a, b"` two
    /// entries, `"b"` among them having a leading space and matching nothing.
    pub fn parse(raw: &str) -> Self {
        Self::from_advertised(raw.split(','))
    }

    /// Reads capabilities a client advertised some other way.
    pub fn from_advertised<I, S>(advertised: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            advertised: advertised.into_iter().map(Into::into).collect(),
        }
    }

    /// Whether the client advertises `capability`.
    pub fn contains(&self, capability: &str) -> bool {
        self.advertised.iter().any(|value| value == capability)
    }

    /// Whether secret settings fields may hold a provider reference.
    pub fn settings_secret_references(&self) -> bool {
        self.contains(SETTINGS_SECRET_REFERENCES_CAPABILITY)
    }

    /// Whether usage limits may name an `http` source.
    pub fn http_usage_limit_sources(&self) -> bool {
        self.contains(HTTP_USAGE_LIMIT_SOURCES_CAPABILITY)
    }

    /// Every value the client advertised, in wire order.
    pub fn advertised(&self) -> &[String] {
        &self.advertised
    }

    /// Whether the client advertised nothing at all.
    pub fn is_empty(&self) -> bool {
        self.advertised.is_empty()
    }
}

/// The `/ws` query string, parsed and validated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WsHandshakeQuery {
    protocol_version: Option<String>,
    client_capabilities: ClientCapabilities,
}

impl WsHandshakeQuery {
    /// Parses a raw query string, with or without its leading `?`.
    ///
    /// A parameter that appears more than once resolves to its first value, as
    /// `URLSearchParams.get` does.
    pub fn parse(raw_query: &str) -> ProtocolResult<Self> {
        let raw_query = raw_query.strip_prefix('?').unwrap_or(raw_query);
        let mut protocol_version = None;
        let mut client_capabilities = ClientCapabilities::default();

        for pair in raw_query.split('&').filter(|pair| !pair.is_empty()) {
            let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
            let key = percent_decode(raw_key, raw_key)?.into_owned();
            if key == ORCHESTRATION_PROTOCOL_QUERY_PARAM {
                if protocol_version.is_none() {
                    protocol_version = Some(percent_decode(raw_value, key.as_str())?.into_owned());
                }
            } else if key == CLIENT_CAPABILITIES_QUERY_PARAM && client_capabilities.is_empty() {
                client_capabilities = ClientCapabilities::parse(&percent_decode(raw_value, &key)?);
            }
        }

        Ok(Self {
            protocol_version,
            client_capabilities,
        })
    }

    /// Builds the query from already-decoded pairs, as an HTTP layer hands them over.
    pub fn from_pairs<I, K, V>(pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: Into<String>,
    {
        let mut protocol_version = None;
        let mut client_capabilities = ClientCapabilities::default();

        for (key, value) in pairs {
            let key = key.as_ref();
            let value = value.into();
            if key == ORCHESTRATION_PROTOCOL_QUERY_PARAM {
                if protocol_version.is_none() {
                    protocol_version = Some(value);
                }
            } else if key == CLIENT_CAPABILITIES_QUERY_PARAM && client_capabilities.is_empty() {
                client_capabilities = ClientCapabilities::parse(&value);
            }
        }

        Self {
            protocol_version,
            client_capabilities,
        }
    }

    /// The version the client named, as it wrote it.
    pub fn protocol_version(&self) -> Option<&str> {
        self.protocol_version.as_deref()
    }

    /// What the client said it understands.
    pub fn client_capabilities(&self) -> &ClientCapabilities {
        &self.client_capabilities
    }

    /// Whether the client speaks this server's protocol generation.
    ///
    /// A client that omits the parameter is not compatible: the server cannot
    /// tell which generation it speaks, and older clients predate the field.
    pub fn is_compatible_protocol(&self) -> bool {
        self.protocol_version.as_deref() == Some(ORCHESTRATION_PROTOCOL_VERSION_TEXT)
    }

    /// Accepts the handshake, or reports which version was not supported.
    pub fn validate(&self) -> ProtocolResult<()> {
        validate_protocol_version(self.protocol_version.as_deref())
    }
}

/// Accepts `version` when it is this server's protocol generation.
pub fn validate_protocol_version(version: Option<&str>) -> ProtocolResult<()> {
    if version == Some(ORCHESTRATION_PROTOCOL_VERSION_TEXT) {
        return Ok(());
    }
    Err(ProtocolError::UnsupportedOrchestrationProtocol {
        found: version.map_or_else(|| "<missing>".to_owned(), ToOwned::to_owned),
        expected: ORCHESTRATION_PROTOCOL_VERSION_TEXT.to_owned(),
    })
}

/// Accepts the `x-t3-orchestration-protocol` header the HTTP orchestration routes require.
pub fn validate_protocol_header(header: Option<&str>) -> ProtocolResult<()> {
    validate_protocol_version(header.map(str::trim))
}

/// Decodes `%XX` escapes and `+`, leaving malformed escapes as written.
///
/// A value that is not UTF-8 once decoded is rejected rather than repaired: a
/// corrupted capability list must not silently select capabilities.
fn percent_decode<'a>(raw: &'a str, param: &str) -> ProtocolResult<Cow<'a, str>> {
    if !raw.contains('%') && !raw.contains('+') {
        return Ok(Cow::Borrowed(raw));
    }

    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                decoded.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                match (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        decoded.push(high << 4 | low);
                        index += 3;
                    }
                    _ => {
                        decoded.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                decoded.push(byte);
                index += 1;
            }
        }
    }

    String::from_utf8(decoded).map_or_else(
        |_| {
            Err(ProtocolError::InvalidQueryEncoding {
                param: param.to_owned(),
            })
        },
        |decoded| Ok(Cow::Owned(decoded)),
    )
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
