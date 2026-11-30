/// Header names that should never be rendered or exported with their raw value by
/// default. The list mirrors Bruno's report masking categories.
pub fn is_sensitive_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "proxy-authorization"
            | "x-api-key"
            | "x-auth-token"
            | "x-csrf-token"
            | "x-xsrf-token"
            | "cookie"
            | "set-cookie"
            | "api-key"
            | "x-access-token"
            | "session-token"
            | "x-session-token"
            | "x-refresh-token"
            | "x-id-token"
            | "x-jwt-assertion"
            | "client-secret"
            | "secret-key"
            | "x-wsse"
            | "www-authenticate"
    )
}

pub fn redact_header_value(name: &str, value: &str) -> String {
    if !is_sensitive_header(name) {
        return value.to_string();
    }
    if (name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization"))
        && let Some((scheme, _)) = value.split_once(' ')
    {
        return format!("{scheme} ********");
    }
    "********".to_string()
}

pub fn redact_values(value: &str, secrets: &[String]) -> String {
    secrets
        .iter()
        .filter(|secret| !secret.is_empty())
        .fold(value.to_string(), |redacted, secret| {
            redacted.replace(secret, "********")
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_authorization_scheme() {
        assert_eq!(
            redact_header_value("Authorization", "Bearer token"),
            "Bearer ********"
        );
        assert_eq!(redact_header_value("Set-Cookie", "sid=1"), "********");
        assert_eq!(
            redact_header_value("Content-Type", "text/plain"),
            "text/plain"
        );
    }
}
