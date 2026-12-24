//! L15 loopback HTTP transport for session activity precheck and `/steer` delivery.
//!
//! All production calls go through `lh_core::api::api_http` with explicit short socket
//! timeouts and loopback-only host checks; tests may inject any `L15Transport`.

use lh_core::api::{ServerInstance, api_http};
use serde_json::Value;

pub use lh_core::steer_common::{
    SteerTransport as L15Transport, TransportResult, envelope_code_ok, is_steer_success_response,
    is_turn_activity_response, session_api_path, steer_api_path,
};

pub fn is_allowed_loopback_host(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

pub struct LhCoreApiTransport {
    instance: ServerInstance,
    token: String,
}

impl LhCoreApiTransport {
    pub fn new(instance: ServerInstance, token: String) -> Option<Self> {
        if !is_allowed_loopback_host(&instance.host) || token.trim().is_empty() {
            return None;
        }
        Some(Self { instance, token })
    }

    pub fn instance(&self) -> &ServerInstance {
        &self.instance
    }

    fn send(
        &self,
        method: &str,
        api_path: &str,
        body: Option<&Value>,
        timeout_ms: u64,
    ) -> TransportResult {
        if !is_allowed_loopback_host(&self.instance.host) {
            return TransportResult::Failed("rejected non-loopback host".to_string());
        }
        match api_http(
            &self.instance,
            &self.token,
            method,
            api_path,
            body,
            timeout_ms,
        ) {
            Ok(resp) => TransportResult::Ok {
                status: resp.status,
                json: resp.json,
            },
            Err(err) => {
                if err.message().contains("请求超时") {
                    TransportResult::Timeout
                } else {
                    TransportResult::Failed(err.message().to_string())
                }
            }
        }
    }
}

impl L15Transport for LhCoreApiTransport {
    fn get(&self, api_path: &str, timeout_ms: u64) -> TransportResult {
        self.send("GET", api_path, None, timeout_ms)
    }

    fn post_json(&self, api_path: &str, body: &Value, timeout_ms: u64) -> TransportResult {
        self.send("POST", api_path, Some(body), timeout_ms)
    }
}
