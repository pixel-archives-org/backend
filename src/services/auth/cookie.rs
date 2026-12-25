use axum::http::{HeaderName, HeaderValue};

use crate::{
    config::CookieSameSite,
    error::{AppError, Result},
    services::auth::TokenType,
};

/// Builds a `Set-Cookie` header for an auth token.
///
/// # Arguments
///
/// * `cookie_type` - Access or refresh cookie token type.
/// * `token` - Signed JWT payload.
/// * `max_age_secs` - Cookie lifetime in seconds.
/// * `is_secure` - Whether the backend serves over HTTPS.
/// * `same_site` - Configured `SameSite` policy (`None` emits `Partitioned` over HTTPS).
///
/// # Errors
///
/// Returns [`AppError::InternalServerError`] if the resulting header contains invalid bytes.
pub fn create_cookie(
    cookie_type: TokenType,
    token: &str,
    max_age_secs: i64,
    is_secure: bool,
    same_site: CookieSameSite,
) -> Result<(HeaderName, HeaderValue)> {
    let cookie_value = format_cookie_header(
        cookie_type.name(),
        token,
        max_age_secs,
        is_secure,
        same_site,
    );
    let header_value = HeaderValue::from_str(&cookie_value)
        .map_err(|header_error| AppError::InternalServerError(header_error.to_string()))?;

    Ok((HeaderName::from_static("set-cookie"), header_value))
}

/// Builds a `Set-Cookie` header that expires and clears an auth cookie.
///
/// # Errors
///
/// Returns [`AppError::InternalServerError`] if the resulting header contains invalid bytes.
pub fn clear_cookie(
    cookie_type: TokenType,
    is_secure: bool,
    same_site: CookieSameSite,
) -> Result<(HeaderName, HeaderValue)> {
    let cookie_value = format_cookie_header(cookie_type.name(), "", 0, is_secure, same_site);
    let header_value = HeaderValue::from_str(&cookie_value)
        .map_err(|header_error| AppError::InternalServerError(header_error.to_string()))?;

    Ok((HeaderName::from_static("set-cookie"), header_value))
}

fn format_cookie_header(
    cookie_name: &str,
    cookie_payload: &str,
    max_age_secs: i64,
    is_secure: bool,
    same_site: CookieSameSite,
) -> String {
    let secure_flag = if is_secure { "; Secure" } else { "" };
    let partitioned_flag = if is_secure && same_site == CookieSameSite::None {
        "; Partitioned"
    } else {
        ""
    };

    format!(
        "{cookie_name}={cookie_payload}; Path=/; Max-Age={max_age_secs}; HttpOnly; SameSite={}{secure_flag}{partitioned_flag}",
        same_site.as_header_token()
    )
}

#[cfg(test)]
mod tests {
    use super::{clear_cookie, create_cookie};
    use crate::{config::CookieSameSite, services::auth::TokenType};

    #[test]
    fn should_emit_partitioned_same_site_none_when_https_cross_site() {
        let (_, header_value) = create_cookie(
            TokenType::Access,
            "jwt-token",
            900,
            true,
            CookieSameSite::None,
        )
        .expect("valid https cookie should build");
        assert_eq!(
            header_value.to_str().expect("header should be ascii"),
            "access_token=jwt-token; Path=/; Max-Age=900; HttpOnly; SameSite=None; Secure; Partitioned"
        );
    }

    #[test]
    fn should_emit_lax_without_secure_when_http_local() {
        let (_, header_value) = create_cookie(
            TokenType::Refresh,
            "refresh-token",
            3600,
            false,
            CookieSameSite::Lax,
        )
        .expect("valid local cookie should build");
        assert_eq!(
            header_value.to_str().expect("header should be ascii"),
            "refresh_token=refresh-token; Path=/; Max-Age=3600; HttpOnly; SameSite=Lax"
        );
    }

    #[test]
    fn should_preserve_cross_site_attributes_when_clearing_cookie() {
        let (_, header_value) = clear_cookie(TokenType::Access, true, CookieSameSite::None)
            .expect("clear cookie should build");
        assert_eq!(
            header_value.to_str().expect("header should be ascii"),
            "access_token=; Path=/; Max-Age=0; HttpOnly; SameSite=None; Secure; Partitioned"
        );
    }
}
