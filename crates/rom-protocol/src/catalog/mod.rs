//! Structured catalog of `WsRpcGroup` methods and `EnvironmentHttpApi` routes.
//!
//! Three modules, each the Rust-side authority for one contract surface:
//!
//! - [`ws_methods`] — all 268 `/ws` methods with their wire tag, stream shape, owning domain, and
//!   static client-guarded scope.
//! - [`http_endpoints`] — all 60 `EnvironmentHttpApi` endpoints with their group, name, method, and
//!   route pattern, plus the route matcher `crates/rom-server` dispatches through.
//! - [`domains`] — wire-accurate DTOs for the high-traffic domains those two surfaces carry.
//!
//! The counts here are not maintained by hand. `crates/rom-protocol/fixtures/rpc-golden/` is the
//! ground truth exported from `packages/contracts`, and each module's tests assert the catalog
//! matches its fixture entry for entry, with no missing and no extra rows.

pub mod domains;
pub mod http_endpoints;
pub mod ws_methods;

pub use domains::*;
pub use http_endpoints::{
    ALL_HTTP_ENDPOINTS, HttpEndpointId, HttpEndpointSpec, HttpMethod, find_http_endpoint,
    find_http_endpoint_id, match_http_route, match_http_route_params,
};
pub use ws_methods::{
    ALL_WS_RPC_METHODS, RpcDomain, UnknownWsRpcMethod, WsRpcMethod, WsRpcMethodSpec,
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn catalog_covers_both_wire_surfaces() {
        assert_eq!(ALL_WS_RPC_METHODS.len(), 268);
        assert_eq!(ALL_HTTP_ENDPOINTS.len(), 60);
        assert_eq!(
            ALL_WS_RPC_METHODS
                .iter()
                .map(|spec| spec.tag)
                .collect::<BTreeSet<_>>()
                .len(),
            ALL_WS_RPC_METHODS.len(),
            "method tags must be unique"
        );
        assert_eq!(
            ALL_HTTP_ENDPOINTS
                .iter()
                .map(|spec| (spec.group, spec.name))
                .collect::<BTreeSet<_>>()
                .len(),
            ALL_HTTP_ENDPOINTS.len(),
            "endpoint declarations must be unique"
        );
    }

    #[test]
    fn catalog_re_exports_resolve() {
        assert_eq!(
            WsRpcMethod::from_tag("orchestration.dispatchCommand").map(WsRpcMethod::domain),
            Some(RpcDomain::Orchestration)
        );
        assert_eq!(
            find_http_endpoint_id("orchestration", "threadSnapshot"),
            Some(HttpEndpointId::OrchestrationThreadSnapshot)
        );
        for spec in ALL_WS_RPC_METHODS {
            assert!(RpcDomain::ALL.contains(&spec.domain), "{}", spec.tag);
        }
    }
}
