use std::net::{IpAddr, SocketAddr};

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
    routing::post,
};
use serde_json::Value;

use crate::{
    AppState,
    api::{
        dispatcher::dispatch_method,
        methods::extract_cookie,
        types::{JsonRpcRequest, JsonRpcResponse},
    },
    config::CookieSameSite,
    error::{AppError, JsonRpcErrorResponse},
    services::auth::{
        JwtService, TokenType,
        cookie::{clear_cookie, create_cookie},
    },
};

pub fn router() -> Router<AppState> {
    Router::new().route("/", post(rpc_handler))
}

async fn rpc_handler(
    State(state): State<AppState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Request<Body>,
) -> Response {
    let (parts, body) = request.into_parts();
    let headers = parts.headers;

    let access_token = extract_cookie(&headers, "access_token");
    let refresh_token = extract_cookie(&headers, "refresh_token");

    const MAX_BODY_SIZE: usize = 1024 * 1024;

    let body_bytes = match axum::body::to_bytes(body, MAX_BODY_SIZE).await {
        Ok(b) => b,
        Err(e) => {
            let msg = if e.to_string().contains("length limit") {
                "Request body too large (max 1MB)"
            } else {
                "Parse error"
            };
            return build_json_response(
                JsonRpcErrorResponse::from_error(&AppError::InvalidParams(msg.into()), None),
                vec![],
            );
        }
    };

    let request: JsonRpcRequest = match serde_json::from_slice(&body_bytes) {
        Ok(req) => req,
        Err(_) => {
            return build_json_response(
                JsonRpcErrorResponse::from_error(
                    &AppError::InvalidParams("Parse error".into()),
                    None,
                ),
                vec![],
            );
        }
    };

    if request.jsonrpc != "2.0" {
        return build_json_response(
            JsonRpcErrorResponse::from_error(
                &AppError::InvalidParams("Invalid JSON-RPC version".into()),
                request.id,
            ),
            vec![],
        );
    }

    let mut params = request.params;
    let method = request.method.clone();
    let client_key =
        resolve_client_key(&headers, addr, access_token.as_deref(), &state.jwt_service);

    // Inject tokens into params based on method
    if let Value::Object(map) = &mut params {
        if let Some(token) = &access_token {
            map.insert("access_token".to_string(), Value::String(token.clone()));
        }
        if (method == "auth.refresh" || method == "auth.logout")
            && let Some(token) = &refresh_token
        {
            map.insert("refresh_token".to_string(), Value::String(token.clone()));
        }
    }

    let result = dispatch_method(&method, params, state.clone(), &client_key).await;

    let is_secure = state
        .config
        .server
        .server_public_url
        .starts_with("https://");
    let same_site = state.config.server.cookie_same_site;

    let cookies = build_auth_cookies(
        &method,
        &result,
        state.config.jwt.access_token_ttl.as_secs() as i64,
        state.config.jwt.refresh_token_ttl.as_secs() as i64,
        is_secure,
        same_site,
    );

    match result {
        Ok(value) => {
            let response_value = match method.as_str() {
                "auth.login" | "auth.register" | "auth.refresh" => {
                    let user_value = value.get("user").cloned().unwrap_or(Value::Null);
                    serde_json::to_value(JsonRpcResponse::new(
                        serde_json::json!({ "user": user_value }),
                        request.id,
                    ))
                    .expect("JsonRpcResponse serialization failed")
                }
                _ => serde_json::to_value(JsonRpcResponse::new(value, request.id))
                    .expect("JsonRpcResponse serialization failed"),
            };
            build_json_response(response_value, cookies)
        }
        Err(err) => build_json_response(JsonRpcErrorResponse::from_error(&err, request.id), vec![]),
    }
}

fn build_auth_cookies(
    method: &str,
    rpc_result: &Result<Value, AppError>,
    access_ttl_secs: i64,
    refresh_ttl_secs: i64,
    is_secure: bool,
    same_site: CookieSameSite,
) -> Vec<(header::HeaderName, header::HeaderValue)> {
    match method {
        "auth.login" | "auth.register" | "auth.refresh" => {
            let Ok(payload) = rpc_result else {
                return Vec::new();
            };
            let mut cookies = Vec::new();
            if let Some(token) = payload.get("access_token").and_then(Value::as_str)
                && let Ok(header_pair) = create_cookie(
                    TokenType::Access,
                    token,
                    access_ttl_secs,
                    is_secure,
                    same_site,
                )
            {
                cookies.push(header_pair);
            }
            if let Some(token) = payload.get("refresh_token").and_then(Value::as_str)
                && let Ok(header_pair) = create_cookie(
                    TokenType::Refresh,
                    token,
                    refresh_ttl_secs,
                    is_secure,
                    same_site,
                )
            {
                cookies.push(header_pair);
            }
            cookies
        }
        "auth.logout" => [TokenType::Access, TokenType::Refresh]
            .into_iter()
            .filter_map(|cookie_type| clear_cookie(cookie_type, is_secure, same_site).ok())
            .collect(),
        _ => Vec::new(),
    }
}

fn resolve_client_key(
    headers: &HeaderMap,
    peer_addr: SocketAddr,
    access_token: Option<&str>,
    jwt_service: &JwtService,
) -> String {
    if let Some(token) = access_token
        && let Ok(claims) = jwt_service.validate_token(token, TokenType::Access)
    {
        return format!("user:{}", claims.sub);
    }

    let client_ip = extract_client_ip(headers, peer_addr);
    format!("ip:{client_ip}")
}

fn extract_client_ip(headers: &HeaderMap, peer_addr: SocketAddr) -> IpAddr {
    let forwarded_ip = headers
        .get("x-forwarded-for")
        .and_then(|header_value| header_value.to_str().ok())
        .and_then(|raw_header| raw_header.split(',').next())
        .map(str::trim)
        .and_then(|candidate| candidate.parse::<IpAddr>().ok());

    forwarded_ip.unwrap_or_else(|| peer_addr.ip())
}

fn build_json_response(
    value: Value,
    cookies: Vec<(header::HeaderName, header::HeaderValue)>,
) -> Response {
    let body = serde_json::to_string(&value).expect("JSON serialization failed");
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json");

    for (name, header_value) in cookies {
        response = response.header(name, header_value);
    }

    response.body(Body::from(body)).unwrap()
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    use axum::http::{HeaderMap, HeaderValue};

    use super::extract_client_ip;

    #[test]
    fn should_extract_first_forwarded_ip_when_behind_cloud_run_proxy() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.10, 10.0.0.1"),
        );
        let peer_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8080);

        assert_eq!(
            extract_client_ip(&headers, peer_addr),
            IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10))
        );
    }

    #[test]
    fn should_fallback_to_peer_ip_when_forwarded_header_absent() {
        let headers = HeaderMap::new();
        let peer_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7)), 443);

        assert_eq!(
            extract_client_ip(&headers, peer_addr),
            IpAddr::V4(Ipv4Addr::new(198, 51, 100, 7))
        );
    }
}
