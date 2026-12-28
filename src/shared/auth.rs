use std::collections::HashSet;
use std::hint::black_box;
use std::sync::Arc;
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerIdentity {
    service_id: Arc<str>,
    scopes: Arc<HashSet<String>>,
}

impl CallerIdentity {
    pub fn new(service_id: &str, scopes: &[&str]) -> Self {
        Self {
            service_id: Arc::from(service_id),
            scopes: Arc::new(scopes.iter().map(|s| (*s).to_string()).collect()),
        }
    }

    pub fn service_id(&self) -> &str {
        &self.service_id
    }

    pub fn has_scope(&self, required: &str) -> bool {
        self.scopes.contains(required)
    }
}

#[derive(Error, Debug, PartialEq, Eq)]
pub enum AuthError {
    #[error("Thiếu token xác thực")]
    MissingToken,

    #[error("Sai định dạng authorization header (cần 'Bearer <token>')")]
    InvalidFormat,

    #[error("Token nội bộ không hợp lệ hoặc đã hết hạn")]
    InvalidToken,
}
pub trait TokenVerifier: Send + Sync {
    fn verify(&self, token: &str) -> Result<CallerIdentity, AuthError>;
}

pub fn extract_bearer_token(raw_header: Option<&str>) -> Result<&str, AuthError> {
    let raw = raw_header.ok_or(AuthError::MissingToken)?;
    let token = raw
        .strip_prefix("Bearer ")
        .ok_or(AuthError::InvalidFormat)?
        .trim();

    if token.is_empty() {
        return Err(AuthError::MissingToken);
    }

    Ok(token)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let max_len = a.len().max(b.len());
    let mut diff = u8::from(a.len() != b.len());
    for i in 0..max_len {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        diff |= black_box(x ^ y);
    }
    black_box(diff) == 0
}

pub struct ServiceCredential {
    token: String,
    identity: CallerIdentity,
}

impl ServiceCredential {
    pub fn new(token: String, identity: CallerIdentity) -> Self {
        Self { token, identity }
    }
}

pub struct StaticTokenVerifier {
    credentials: Vec<ServiceCredential>,
}

impl StaticTokenVerifier {
    pub fn new(credentials: Vec<ServiceCredential>) -> Self {
        Self { credentials }
    }
}

impl TokenVerifier for StaticTokenVerifier {
    fn verify(&self, token: &str) -> Result<CallerIdentity, AuthError> {
        if token.trim().is_empty() {
            return Err(AuthError::MissingToken);
        }

        let mut matched: Option<CallerIdentity> = None;
        for cred in &self.credentials {
            if !cred.token.is_empty() && constant_time_eq(token.as_bytes(), cred.token.as_bytes()) {
                matched = Some(cred.identity.clone());
            }
        }

        matched.ok_or(AuthError::InvalidToken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_verifier() -> StaticTokenVerifier {
        StaticTokenVerifier::new(vec![
            ServiceCredential::new(
                String::from("tok_entry_secret"),
                CallerIdentity::new("entry-api", &["product:read", "order:create"]),
            ),
            ServiceCredential::new(
                String::from("tok_notify_secret"),
                CallerIdentity::new("notification-service", &["email:send"]),
            ),
        ])
    }

    #[test]
    fn extract_bearer_valid_and_invalid_headers() {
        assert_eq!(extract_bearer_token(Some("Bearer abc123")), Ok("abc123"));
        assert_eq!(extract_bearer_token(None), Err(AuthError::MissingToken));
        assert_eq!(
            extract_bearer_token(Some("Bearer   ")),
            Err(AuthError::MissingToken)
        );
        assert_eq!(
            extract_bearer_token(Some("Basic abc123")),
            Err(AuthError::InvalidFormat)
        );
    }

    #[test]
    fn verify_returns_matching_identity_and_scopes() {
        let verifier = sample_verifier();
        let id = verifier.verify("tok_entry_secret").unwrap();
        assert_eq!(id.service_id(), "entry-api");
        assert!(id.has_scope("product:read"));
        assert!(!id.has_scope("payment:charge"));
    }

    #[test]
    fn verify_rejects_wrong_or_empty_token() {
        let verifier = sample_verifier();
        assert_eq!(verifier.verify("wrong_token"), Err(AuthError::InvalidToken));
        assert_eq!(verifier.verify(""), Err(AuthError::MissingToken));
    }

    #[test]
    fn constant_time_eq_handles_equal_and_different_lengths() {
        assert!(constant_time_eq(b"secret_123", b"secret_123"));
        assert!(!constant_time_eq(b"secret_123", b"secret_124"));
        assert!(!constant_time_eq(b"secret", b"secret_123"));
    }
}
