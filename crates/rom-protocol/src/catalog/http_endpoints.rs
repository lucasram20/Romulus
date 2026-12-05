//! Catalog of every `EnvironmentHttpApi` endpoint served beside the WebSocket.
//!
//! Ground truth: `crates/rom-protocol/fixtures/rpc-golden/environment-http-catalog.json`, exported
//! from `packages/contracts/src/environmentHttp.ts`. Route matching here is the Rust server's
//! authority for which declaration owns a request, so a route cannot exist in `crates/rom-server`
//! without also existing in the shared contract.

use std::fmt;

/// An HTTP method an `EnvironmentHttpApi` endpoint can declare.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HttpMethod {
    /// `GET`.
    Get,
    /// `POST`.
    Post,
    /// `PUT`.
    Put,
    /// `PATCH`.
    Patch,
    /// `DELETE`.
    Delete,
    /// `HEAD`.
    Head,
    /// `OPTIONS`.
    Options,
}

impl HttpMethod {
    /// Every method, in declaration order.
    pub const ALL: &'static [HttpMethod] = &[
        HttpMethod::Get,
        HttpMethod::Post,
        HttpMethod::Put,
        HttpMethod::Patch,
        HttpMethod::Delete,
        HttpMethod::Head,
        HttpMethod::Options,
    ];

    /// The upper-case wire token, such as `POST`.
    pub const fn as_str(self) -> &'static str {
        match self {
            HttpMethod::Get => "GET",
            HttpMethod::Post => "POST",
            HttpMethod::Put => "PUT",
            HttpMethod::Patch => "PATCH",
            HttpMethod::Delete => "DELETE",
            HttpMethod::Head => "HEAD",
            HttpMethod::Options => "OPTIONS",
        }
    }

    /// Parses a wire token, ignoring case.
    pub fn from_token(token: &str) -> Option<Self> {
        match token.to_ascii_uppercase().as_str() {
            "GET" => Some(HttpMethod::Get),
            "POST" => Some(HttpMethod::Post),
            "PUT" => Some(HttpMethod::Put),
            "PATCH" => Some(HttpMethod::Patch),
            "DELETE" => Some(HttpMethod::Delete),
            "HEAD" => Some(HttpMethod::Head),
            "OPTIONS" => Some(HttpMethod::Options),
            _ => None,
        }
    }
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A strongly typed `EnvironmentHttpApi` endpoint.
///
/// Variants are declared in the same order as [`ALL_HTTP_ENDPOINTS`]: a variant's own discriminant
/// indexes its row, and the fixture parity tests reject any drift between the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum HttpEndpointId {
    /// `auth.approveConnectDevice` served as `POST /api/auth/connect-devices/approve`.
    AuthApproveConnectDevice,
    /// `auth.browserSession` served as `POST /api/auth/browser-session`.
    AuthBrowserSession,
    /// `auth.pairingCredential` served as `POST /api/auth/pairing-token`.
    AuthPairingCredential,
    /// `auth.revokeClient` served as `POST /api/auth/clients/revoke`.
    AuthRevokeClient,
    /// `auth.revokeConnectDevice` served as `POST /api/auth/connect-devices/revoke`.
    AuthRevokeConnectDevice,
    /// `auth.revokeOtherClients` served as `POST /api/auth/clients/revoke-others`.
    AuthRevokeOtherClients,
    /// `auth.revokePairingLink` served as `POST /api/auth/pairing-links/revoke`.
    AuthRevokePairingLink,
    /// `auth.session` served as `GET /api/auth/session`.
    AuthSession,
    /// `auth.token` served as `POST /oauth/token`.
    AuthToken,
    /// `auth.webSocketTicket` served as `POST /api/auth/websocket-ticket`.
    AuthWebSocketTicket,
    /// `auth.webSocketTicketFor` served as `POST /api/auth/websocket-ticket/:use`.
    AuthWebSocketTicketFor,
    /// `connect.checkReachability` served as `POST /api/connect/reachability`.
    ConnectCheckReachability,
    /// `connect.health` served as `POST /api/t3-connect/health`.
    ConnectHealth,
    /// `connect.linkProof` served as `POST /api/connect/link-proof`.
    ConnectLinkProof,
    /// `connect.linkState` served as `GET /api/connect/link-state`.
    ConnectLinkState,
    /// `connect.liveActivityPreference` served as `POST /api/connect/live-activity-preference`.
    ConnectLiveActivityPreference,
    /// `connect.preferences` served as `POST /api/connect/preferences`.
    ConnectPreferences,
    /// `connect.relayConfig` served as `POST /api/connect/relay-config`.
    ConnectRelayConfig,
    /// `connect.t3MintCredential` served as `POST /api/t3-connect/mint-credential`.
    ConnectT3MintCredential,
    /// `connect.unlink` served as `POST /api/connect/unlink`.
    ConnectUnlink,
    /// `mcpOAuth.approval` served as `POST /oauth/mcp/approval`.
    McpOAuthApproval,
    /// `mcpOAuth.authorizationServer` served as `GET /.well-known/oauth-authorization-server`.
    McpOAuthAuthorizationServer,
    /// `mcpOAuth.authorize` served as `GET /oauth/mcp/authorize`.
    McpOAuthAuthorize,
    /// `mcpOAuth.decision` served as `POST /oauth/mcp/decision`.
    McpOAuthDecision,
    /// `mcpOAuth.mcpProtectedResource` served as `GET /.well-known/oauth-protected-resource/mcp`.
    McpOAuthMcpProtectedResource,
    /// `mcpOAuth.protectedResource` served as `GET /.well-known/oauth-protected-resource`.
    McpOAuthProtectedResource,
    /// `mcpOAuth.register` served as `POST /oauth/mcp/register`.
    McpOAuthRegister,
    /// `mcpOAuth.revoke` served as `POST /oauth/mcp/revoke`.
    McpOAuthRevoke,
    /// `mcpOAuth.token` served as `POST /oauth/mcp/token`.
    McpOAuthToken,
    /// `metadata.descriptor` served as `GET /.well-known/t3/environment`.
    MetadataDescriptor,
    /// `orchestration.shellSnapshot` served as `GET /api/orchestration/shell`.
    OrchestrationShellSnapshot,
    /// `orchestration.threadBoundedSnapshot` served as `GET /api/orchestration/threads/:threadId/bounded`.
    OrchestrationThreadBoundedSnapshot,
    /// `orchestration.threadHistoryPage` served as `GET /api/orchestration/threads/:threadId/history`.
    OrchestrationThreadHistoryPage,
    /// `orchestration.threadSnapshot` served as `GET /api/orchestration/threads/:threadId`.
    OrchestrationThreadSnapshot,
    /// `orchestration.threadTranscript` served as `GET /api/orchestration/threads/:threadId/transcript`.
    OrchestrationThreadTranscript,
    /// `peerLink.clientPairing` served as `POST /api/peer-link/client-pairing`.
    PeerLinkClientPairing,
    /// `projects.mutate` served as `POST /api/projects/mutate`.
    ProjectsMutate,
    /// `projects.snapshot` served as `GET /api/projects`.
    ProjectsSnapshot,
    /// `pullRequests.diff` served as `POST /api/pull-requests/diff`.
    PullRequestsDiff,
    /// `voice.cancelModelDownload` served as `POST /api/voice/models/cancel`.
    VoiceCancelModelDownload,
    /// `voice.cloudKeys` served as `GET /api/voice/cloud/keys`.
    VoiceCloudKeys,
    /// `voice.cloudModels` served as `GET /api/voice/cloud/openrouter/models`.
    VoiceCloudModels,
    /// `voice.downloadModel` served as `POST /api/voice/models/download`.
    VoiceDownloadModel,
    /// `voice.linkModels` served as `POST /api/voice/models/link`.
    VoiceLinkModels,
    /// `voice.models` served as `GET /api/voice/models`.
    VoiceModels,
    /// `voice.postProcess` served as `POST /api/voice/post-process`.
    VoicePostProcess,
    /// `voice.prepareModel` served as `POST /api/voice/models/prepare`.
    VoicePrepareModel,
    /// `voice.removeModel` served as `POST /api/voice/models/remove`.
    VoiceRemoveModel,
    /// `voice.selectModel` served as `POST /api/voice/models/select`.
    VoiceSelectModel,
    /// `voice.setCloudKey` served as `POST /api/voice/cloud/:provider/key`.
    VoiceSetCloudKey,
    /// `voice.status` served as `GET /api/voice/status`.
    VoiceStatus,
    /// `voice.transcribe` served as `POST /api/voice/transcribe`.
    VoiceTranscribe,
    /// `voice.transcribeCloud` served as `POST /api/voice/cloud/:provider/transcribe`.
    VoiceTranscribeCloud,
    /// `voice.unloadModel` served as `POST /api/voice/models/unload`.
    VoiceUnloadModel,
    /// `voice.updateAcceleration` served as `POST /api/voice/acceleration`.
    VoiceUpdateAcceleration,
    /// `voice.updateModelUnloadTimeout` served as `POST /api/voice/model-unload-timeout`.
    VoiceUpdateModelUnloadTimeout,
    /// `webhooks.webhookGet` served as `GET /api/hooks/:hookId/:token`.
    WebhooksWebhookGet,
    /// `webhooks.webhookPatch` served as `PATCH /api/hooks/:hookId/:token`.
    WebhooksWebhookPatch,
    /// `webhooks.webhookPost` served as `POST /api/hooks/:hookId/:token`.
    WebhooksWebhookPost,
    /// `webhooks.webhookPut` served as `PUT /api/hooks/:hookId/:token`.
    WebhooksWebhookPut,
}

/// One `EnvironmentHttpApi` endpoint and its wire shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpEndpointSpec {
    /// The strongly typed endpoint.
    pub id: HttpEndpointId,
    /// Effect-HTTP group the declaration lives in, such as `voice`.
    pub group: &'static str,
    /// Declaration name inside the group, such as `transcribe`.
    pub name: &'static str,
    /// HTTP method.
    pub method: HttpMethod,
    /// Route pattern; `:name` marks a path parameter.
    pub path: &'static str,
}

/// Every `EnvironmentHttpApi` endpoint, in declaration order.
pub static ALL_HTTP_ENDPOINTS: &[HttpEndpointSpec] = &[
    HttpEndpointSpec {
        id: HttpEndpointId::AuthApproveConnectDevice,
        group: "auth",
        name: "approveConnectDevice",
        method: HttpMethod::Post,
        path: "/api/auth/connect-devices/approve",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthBrowserSession,
        group: "auth",
        name: "browserSession",
        method: HttpMethod::Post,
        path: "/api/auth/browser-session",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthPairingCredential,
        group: "auth",
        name: "pairingCredential",
        method: HttpMethod::Post,
        path: "/api/auth/pairing-token",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthRevokeClient,
        group: "auth",
        name: "revokeClient",
        method: HttpMethod::Post,
        path: "/api/auth/clients/revoke",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthRevokeConnectDevice,
        group: "auth",
        name: "revokeConnectDevice",
        method: HttpMethod::Post,
        path: "/api/auth/connect-devices/revoke",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthRevokeOtherClients,
        group: "auth",
        name: "revokeOtherClients",
        method: HttpMethod::Post,
        path: "/api/auth/clients/revoke-others",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthRevokePairingLink,
        group: "auth",
        name: "revokePairingLink",
        method: HttpMethod::Post,
        path: "/api/auth/pairing-links/revoke",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthSession,
        group: "auth",
        name: "session",
        method: HttpMethod::Get,
        path: "/api/auth/session",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthToken,
        group: "auth",
        name: "token",
        method: HttpMethod::Post,
        path: "/oauth/token",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthWebSocketTicket,
        group: "auth",
        name: "webSocketTicket",
        method: HttpMethod::Post,
        path: "/api/auth/websocket-ticket",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::AuthWebSocketTicketFor,
        group: "auth",
        name: "webSocketTicketFor",
        method: HttpMethod::Post,
        path: "/api/auth/websocket-ticket/:use",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectCheckReachability,
        group: "connect",
        name: "checkReachability",
        method: HttpMethod::Post,
        path: "/api/connect/reachability",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectHealth,
        group: "connect",
        name: "health",
        method: HttpMethod::Post,
        path: "/api/t3-connect/health",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectLinkProof,
        group: "connect",
        name: "linkProof",
        method: HttpMethod::Post,
        path: "/api/connect/link-proof",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectLinkState,
        group: "connect",
        name: "linkState",
        method: HttpMethod::Get,
        path: "/api/connect/link-state",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectLiveActivityPreference,
        group: "connect",
        name: "liveActivityPreference",
        method: HttpMethod::Post,
        path: "/api/connect/live-activity-preference",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectPreferences,
        group: "connect",
        name: "preferences",
        method: HttpMethod::Post,
        path: "/api/connect/preferences",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectRelayConfig,
        group: "connect",
        name: "relayConfig",
        method: HttpMethod::Post,
        path: "/api/connect/relay-config",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectT3MintCredential,
        group: "connect",
        name: "t3MintCredential",
        method: HttpMethod::Post,
        path: "/api/t3-connect/mint-credential",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ConnectUnlink,
        group: "connect",
        name: "unlink",
        method: HttpMethod::Post,
        path: "/api/connect/unlink",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthApproval,
        group: "mcpOAuth",
        name: "approval",
        method: HttpMethod::Post,
        path: "/oauth/mcp/approval",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthAuthorizationServer,
        group: "mcpOAuth",
        name: "authorizationServer",
        method: HttpMethod::Get,
        path: "/.well-known/oauth-authorization-server",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthAuthorize,
        group: "mcpOAuth",
        name: "authorize",
        method: HttpMethod::Get,
        path: "/oauth/mcp/authorize",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthDecision,
        group: "mcpOAuth",
        name: "decision",
        method: HttpMethod::Post,
        path: "/oauth/mcp/decision",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthMcpProtectedResource,
        group: "mcpOAuth",
        name: "mcpProtectedResource",
        method: HttpMethod::Get,
        path: "/.well-known/oauth-protected-resource/mcp",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthProtectedResource,
        group: "mcpOAuth",
        name: "protectedResource",
        method: HttpMethod::Get,
        path: "/.well-known/oauth-protected-resource",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthRegister,
        group: "mcpOAuth",
        name: "register",
        method: HttpMethod::Post,
        path: "/oauth/mcp/register",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthRevoke,
        group: "mcpOAuth",
        name: "revoke",
        method: HttpMethod::Post,
        path: "/oauth/mcp/revoke",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::McpOAuthToken,
        group: "mcpOAuth",
        name: "token",
        method: HttpMethod::Post,
        path: "/oauth/mcp/token",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::MetadataDescriptor,
        group: "metadata",
        name: "descriptor",
        method: HttpMethod::Get,
        path: "/.well-known/t3/environment",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::OrchestrationShellSnapshot,
        group: "orchestration",
        name: "shellSnapshot",
        method: HttpMethod::Get,
        path: "/api/orchestration/shell",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::OrchestrationThreadBoundedSnapshot,
        group: "orchestration",
        name: "threadBoundedSnapshot",
        method: HttpMethod::Get,
        path: "/api/orchestration/threads/:threadId/bounded",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::OrchestrationThreadHistoryPage,
        group: "orchestration",
        name: "threadHistoryPage",
        method: HttpMethod::Get,
        path: "/api/orchestration/threads/:threadId/history",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::OrchestrationThreadSnapshot,
        group: "orchestration",
        name: "threadSnapshot",
        method: HttpMethod::Get,
        path: "/api/orchestration/threads/:threadId",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::OrchestrationThreadTranscript,
        group: "orchestration",
        name: "threadTranscript",
        method: HttpMethod::Get,
        path: "/api/orchestration/threads/:threadId/transcript",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::PeerLinkClientPairing,
        group: "peerLink",
        name: "clientPairing",
        method: HttpMethod::Post,
        path: "/api/peer-link/client-pairing",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ProjectsMutate,
        group: "projects",
        name: "mutate",
        method: HttpMethod::Post,
        path: "/api/projects/mutate",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::ProjectsSnapshot,
        group: "projects",
        name: "snapshot",
        method: HttpMethod::Get,
        path: "/api/projects",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::PullRequestsDiff,
        group: "pullRequests",
        name: "diff",
        method: HttpMethod::Post,
        path: "/api/pull-requests/diff",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceCancelModelDownload,
        group: "voice",
        name: "cancelModelDownload",
        method: HttpMethod::Post,
        path: "/api/voice/models/cancel",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceCloudKeys,
        group: "voice",
        name: "cloudKeys",
        method: HttpMethod::Get,
        path: "/api/voice/cloud/keys",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceCloudModels,
        group: "voice",
        name: "cloudModels",
        method: HttpMethod::Get,
        path: "/api/voice/cloud/openrouter/models",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceDownloadModel,
        group: "voice",
        name: "downloadModel",
        method: HttpMethod::Post,
        path: "/api/voice/models/download",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceLinkModels,
        group: "voice",
        name: "linkModels",
        method: HttpMethod::Post,
        path: "/api/voice/models/link",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceModels,
        group: "voice",
        name: "models",
        method: HttpMethod::Get,
        path: "/api/voice/models",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoicePostProcess,
        group: "voice",
        name: "postProcess",
        method: HttpMethod::Post,
        path: "/api/voice/post-process",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoicePrepareModel,
        group: "voice",
        name: "prepareModel",
        method: HttpMethod::Post,
        path: "/api/voice/models/prepare",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceRemoveModel,
        group: "voice",
        name: "removeModel",
        method: HttpMethod::Post,
        path: "/api/voice/models/remove",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceSelectModel,
        group: "voice",
        name: "selectModel",
        method: HttpMethod::Post,
        path: "/api/voice/models/select",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceSetCloudKey,
        group: "voice",
        name: "setCloudKey",
        method: HttpMethod::Post,
        path: "/api/voice/cloud/:provider/key",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceStatus,
        group: "voice",
        name: "status",
        method: HttpMethod::Get,
        path: "/api/voice/status",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceTranscribe,
        group: "voice",
        name: "transcribe",
        method: HttpMethod::Post,
        path: "/api/voice/transcribe",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceTranscribeCloud,
        group: "voice",
        name: "transcribeCloud",
        method: HttpMethod::Post,
        path: "/api/voice/cloud/:provider/transcribe",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceUnloadModel,
        group: "voice",
        name: "unloadModel",
        method: HttpMethod::Post,
        path: "/api/voice/models/unload",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceUpdateAcceleration,
        group: "voice",
        name: "updateAcceleration",
        method: HttpMethod::Post,
        path: "/api/voice/acceleration",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::VoiceUpdateModelUnloadTimeout,
        group: "voice",
        name: "updateModelUnloadTimeout",
        method: HttpMethod::Post,
        path: "/api/voice/model-unload-timeout",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::WebhooksWebhookGet,
        group: "webhooks",
        name: "webhookGet",
        method: HttpMethod::Get,
        path: "/api/hooks/:hookId/:token",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::WebhooksWebhookPatch,
        group: "webhooks",
        name: "webhookPatch",
        method: HttpMethod::Patch,
        path: "/api/hooks/:hookId/:token",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::WebhooksWebhookPost,
        group: "webhooks",
        name: "webhookPost",
        method: HttpMethod::Post,
        path: "/api/hooks/:hookId/:token",
    },
    HttpEndpointSpec {
        id: HttpEndpointId::WebhooksWebhookPut,
        group: "webhooks",
        name: "webhookPut",
        method: HttpMethod::Put,
        path: "/api/hooks/:hookId/:token",
    },
];

impl HttpEndpointId {
    /// Every endpoint, in declaration order.
    pub fn all() -> impl Iterator<Item = &'static HttpEndpointSpec> {
        ALL_HTTP_ENDPOINTS.iter()
    }

    /// This endpoint's catalog row.
    pub fn spec(self) -> &'static HttpEndpointSpec {
        &ALL_HTTP_ENDPOINTS[usize::from(self as u8)]
    }

    /// Effect-HTTP group the declaration lives in.
    pub fn group(self) -> &'static str {
        self.spec().group
    }

    /// Declaration name inside the group.
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    /// HTTP method.
    pub fn method(self) -> HttpMethod {
        self.spec().method
    }

    /// Route pattern, with `:name` path parameters.
    pub fn path(self) -> &'static str {
        self.spec().path
    }

    /// The Effect-HTTP tag, `group.name`.
    pub fn tag(self) -> String {
        format!("{}.{}", self.group(), self.name())
    }
}

impl fmt::Display for HttpEndpointId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.group())?;
        f.write_str(".")?;
        f.write_str(self.name())
    }
}

/// Finds an endpoint by its Effect-HTTP group and declaration name.
pub fn find_http_endpoint(group: &str, name: &str) -> Option<&'static HttpEndpointSpec> {
    ALL_HTTP_ENDPOINTS
        .iter()
        .find(|spec| spec.group == group && spec.name == name)
}

/// Finds an endpoint id by its Effect-HTTP group and declaration name.
pub fn find_http_endpoint_id(group: &str, name: &str) -> Option<HttpEndpointId> {
    find_http_endpoint(group, name).map(|spec| spec.id)
}

/// Matches a concrete request against the catalog, ignoring path parameters.
pub fn match_http_route(method: HttpMethod, path: &str) -> Option<&'static HttpEndpointSpec> {
    match_http_route_params(method, path).map(|(spec, _)| spec)
}

/// Matches a concrete request against the catalog and reports its path parameters.
///
/// A literal route wins over a parameterized one. Query strings and fragments are ignored and empty
/// segments are skipped, so `/api/projects/` matches `/api/projects`. Percent-decoding is left to
/// the router: this only answers which declaration owns a request.
pub fn match_http_route_params(
    method: HttpMethod,
    path: &str,
) -> Option<(&'static HttpEndpointSpec, Vec<(&'static str, String)>)> {
    let request = path_segments(path);
    let mut parameterized = None;

    for spec in ALL_HTTP_ENDPOINTS {
        if spec.method != method {
            continue;
        }
        let pattern = path_segments(spec.path);
        if pattern.len() != request.len() {
            continue;
        }

        let mut params = Vec::new();
        let mut matched = true;
        for (expected, actual) in pattern.iter().zip(request.iter()) {
            match expected.strip_prefix(':') {
                Some(name) => params.push((name, (*actual).to_owned())),
                None if expected == actual => {}
                None => {
                    matched = false;
                    break;
                }
            }
        }
        if !matched {
            continue;
        }
        if params.is_empty() {
            return Some((spec, params));
        }
        if parameterized.is_none() {
            parameterized = Some((spec, params));
        }
    }

    parameterized
}

/// Splits a request path into segments, dropping the query string, fragment, and empty segments.
fn path_segments(path: &str) -> Vec<&str> {
    let end = path.find(['?', '#']).unwrap_or(path.len());
    path.get(..end)
        .unwrap_or_default()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use pretty_assertions::assert_eq;
    use serde_json::Value;

    use super::*;

    const FIXTURE: &str = include_str!("../../fixtures/rpc-golden/environment-http-catalog.json");

    struct FixtureRow {
        method: String,
        path: String,
    }

    fn fixture() -> (u64, BTreeMap<(String, String), FixtureRow>) {
        let root: Value = serde_json::from_str(FIXTURE).unwrap();
        let mut rows = BTreeMap::new();
        for endpoint in root["endpoints"].as_array().unwrap() {
            let key = (
                endpoint["group"].as_str().unwrap().to_owned(),
                endpoint["name"].as_str().unwrap().to_owned(),
            );
            let row = FixtureRow {
                method: endpoint["method"].as_str().unwrap().to_owned(),
                path: endpoint["path"].as_str().unwrap().to_owned(),
            };
            assert!(
                rows.insert(key, row).is_none(),
                "duplicate fixture endpoint"
            );
        }
        (root["count"].as_u64().unwrap(), rows)
    }

    #[test]
    fn catalog_count_matches_fixture() {
        let (count, rows) = fixture();
        assert_eq!(ALL_HTTP_ENDPOINTS.len(), 60);
        assert_eq!(u64::try_from(ALL_HTTP_ENDPOINTS.len()).unwrap(), count);
        assert_eq!(u64::try_from(rows.len()).unwrap(), count);
    }

    #[test]
    fn catalog_matches_fixture_without_drift() {
        let (_, rows) = fixture();
        let catalog: BTreeSet<(String, String)> = ALL_HTTP_ENDPOINTS
            .iter()
            .map(|spec| (spec.group.to_owned(), spec.name.to_owned()))
            .collect();
        let expected: BTreeSet<(String, String)> = rows.keys().cloned().collect();
        assert_eq!(catalog, expected, "endpoint sets differ");

        for spec in ALL_HTTP_ENDPOINTS {
            let key = (spec.group.to_owned(), spec.name.to_owned());
            let row = rows
                .get(&key)
                .expect("fixture is missing a catalog endpoint");
            assert_eq!(
                spec.method.as_str(),
                row.method,
                "method drift for {}",
                spec.name
            );
            assert_eq!(spec.path, row.path, "path drift for {}", spec.name);
            assert_eq!(spec.id.group(), spec.group, "group drift");
            assert_eq!(spec.id.name(), spec.name, "name drift");
            assert_eq!(spec.id.method(), spec.method, "method drift");
            assert_eq!(spec.id.path(), spec.path, "path drift");
        }
    }

    #[test]
    fn lookups_resolve_every_endpoint() {
        for spec in ALL_HTTP_ENDPOINTS {
            assert_eq!(find_http_endpoint(spec.group, spec.name), Some(spec));
            assert_eq!(find_http_endpoint_id(spec.group, spec.name), Some(spec.id));
            assert_eq!(spec.id.tag(), format!("{}.{}", spec.group, spec.name));
        }
        assert_eq!(find_http_endpoint("voice", "nope"), None);
        assert_eq!(find_http_endpoint("nope", "transcribe"), None);
        assert_eq!(
            find_http_endpoint_id("auth", "session"),
            Some(HttpEndpointId::AuthSession)
        );
    }

    #[test]
    fn routes_match_by_method_and_path() {
        assert_eq!(
            match_http_route(HttpMethod::Get, "/api/auth/session").map(|spec| spec.id),
            Some(HttpEndpointId::AuthSession)
        );
        assert_eq!(
            match_http_route(HttpMethod::Post, "/api/auth/session"),
            None
        );
        assert_eq!(
            match_http_route(HttpMethod::Post, "/oauth/token").map(|spec| spec.id),
            Some(HttpEndpointId::AuthToken)
        );
        assert_eq!(
            match_http_route(HttpMethod::Get, "/api/orchestration/threads/abc/history")
                .map(|spec| spec.id),
            Some(HttpEndpointId::OrchestrationThreadHistoryPage)
        );
        assert_eq!(
            match_http_route(HttpMethod::Get, "/api/orchestration/threads/abc").map(|spec| spec.id),
            Some(HttpEndpointId::OrchestrationThreadSnapshot)
        );
        assert_eq!(
            match_http_route(HttpMethod::Post, "/api/hooks/hook1/tok").map(|spec| spec.id),
            Some(HttpEndpointId::WebhooksWebhookPost)
        );
        assert_eq!(
            match_http_route(HttpMethod::Get, "/api/projects/?cursor=1").map(|spec| spec.id),
            Some(HttpEndpointId::ProjectsSnapshot)
        );
        assert_eq!(
            match_http_route(HttpMethod::Get, "/api/projects/one/two"),
            None
        );
        assert_eq!(match_http_route(HttpMethod::Delete, "/api/projects"), None);
    }

    #[test]
    fn every_route_matches_its_own_pattern() {
        for endpoint in ALL_HTTP_ENDPOINTS {
            let mut concrete = endpoint.path.to_owned();
            for parameter in [":use", ":threadId", ":provider", ":hookId", ":token"] {
                concrete = concrete.replace(parameter, "value");
            }
            let matched = match_http_route(endpoint.method, &concrete).map(|spec| spec.id);
            if endpoint.path.contains(':') {
                assert!(matched.is_some(), "{} did not route", endpoint.path);
            } else {
                assert_eq!(
                    matched,
                    Some(endpoint.id),
                    "{} did not route",
                    endpoint.path
                );
            }
        }
    }

    #[test]
    fn route_matching_reports_path_parameters() {
        let (spec, params) =
            match_http_route_params(HttpMethod::Get, "/api/orchestration/threads/t-1/transcript")
                .expect("transcript route");
        assert_eq!(spec.id, HttpEndpointId::OrchestrationThreadTranscript);
        assert_eq!(params, vec![("threadId", "t-1".to_owned())]);

        let (_, params) =
            match_http_route_params(HttpMethod::Post, "/api/auth/websocket-ticket/browser")
                .expect("ticket-for route");
        assert_eq!(params, vec![("use", "browser".to_owned())]);
    }

    #[test]
    fn http_method_tokens_roundtrip() {
        for method in HttpMethod::ALL {
            assert_eq!(HttpMethod::from_token(method.as_str()), Some(*method));
            assert_eq!(method.to_string(), method.as_str());
        }
        assert_eq!(HttpMethod::from_token("post"), Some(HttpMethod::Post));
        assert_eq!(HttpMethod::from_token("TRACE"), None);
        assert_eq!(HttpMethod::ALL.len(), 7);
    }
}
