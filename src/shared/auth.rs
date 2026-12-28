use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallerIdentity {
    pub service_id: String,
    pub scopes: Vec<String>,
}

impl CallerIdentity {
    pub fn new(service_id: &str, scopes: &[&str]) -> Self {
        Self {
            service_id: service_id.to_string(),
            scopes: scopes.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    pub fn has_scope(&self, required: &str) -> bool {
        self.scopes.iter().any(|scope| scope == required)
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
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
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
            if !cred.token.is_empty()
                && constant_time_eq(token.as_bytes(), cred.token.as_bytes())
            {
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
        assert_eq!(id.service_id, "entry-api");
        assert!(id.has_scope("product:read"));
        assert!(!id.has_scope("payment:charge"));
    }

    #[test]
    fn verify_rejects_wrong_or_empty_token() {
        let verifier = sample_verifier();
        assert_eq!(verifier.verify("wrong_token"), Err(AuthError::InvalidToken));
        assert_eq!(verifier.verify(""), Err(AuthError::MissingToken));
    }
}