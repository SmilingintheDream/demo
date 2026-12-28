use std::sync::Arc;
use tonic::{
    Request, Status,
    metadata::{Ascii, MetadataValue},
    service::Interceptor,
};

use crate::shared::auth::{AuthError, CallerIdentity, TokenVerifier, extract_bearer_token};

pub const AUTHORIZATION_HEADER: &str = "authorization";
pub const USER_ID_HEADER: &str = "x-user-id";

impl From<AuthError> for Status {
    fn from(err: AuthError) -> Self {
        Status::unauthenticated(err.to_string())
    }
}

#[derive(Clone)]
pub struct AuthInterceptor {
    verifier: Arc<dyn TokenVerifier>,
}

impl AuthInterceptor {
    pub fn new(verifier: Arc<dyn TokenVerifier>) -> Self {
        Self { verifier }
    }
}

impl Interceptor for AuthInterceptor {
    fn call(&mut self, mut req: Request<()>) -> Result<Request<()>, Status> {
        let raw_header = req
            .metadata()
            .get(AUTHORIZATION_HEADER)
            .map(|v| v.to_str())
            .transpose()
            .map_err(|_| Status::unauthenticated("Header authorization không phải ASCII hợp lệ"))?;

        let token = extract_bearer_token(raw_header)?;
        let identity = self.verifier.verify(token)?;

        req.extensions_mut().insert(identity);
        Ok(req)
    }
}

pub fn require_scope<'a, T>(
    req: &'a Request<T>,
    required_scope: &str,
) -> Result<&'a CallerIdentity, Status> {
    let caller = req
        .extensions()
        .get::<CallerIdentity>()
        .ok_or_else(|| Status::unauthenticated("Thiếu danh tính caller đã xác thực"))?;

    if !caller.has_scope(required_scope) {
        return Err(Status::permission_denied(format!(
            "Service '{}' không có quyền '{}'",
            caller.service_id(),
            required_scope
        )));
    }

    Ok(caller)
}

pub fn extract_user_id<T>(req: &Request<T>) -> Result<String, Status> {
    let user_id = req
        .metadata()
        .get(USER_ID_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Status::invalid_argument("Thiếu hoặc rỗng metadata x-user-id"))?;

    Ok(user_id.to_string())
}

#[derive(Clone)]
pub struct BearerTokenInterceptor {
    header_value: MetadataValue<Ascii>,
}

impl BearerTokenInterceptor {
    pub fn try_new(token: &str) -> Result<Self, Status> {
        let clean = token.trim();
        if clean.is_empty() {
            return Err(Status::invalid_argument("Service token không được rỗng"));
        }
        let header_value: MetadataValue<Ascii> = format!("Bearer {clean}")
            .parse()
            .map_err(|_| Status::invalid_argument("Service token chứa ký tự không phải ASCII"))?;
        Ok(Self { header_value })
    }
}

impl Interceptor for BearerTokenInterceptor {
    fn call(&mut self, mut req: Request<()>) -> Result<Request<()>, Status> {
        req.metadata_mut()
            .insert(AUTHORIZATION_HEADER, self.header_value.clone());
        Ok(req)
    }
}

pub fn attach_user_id<T>(req: &mut Request<T>, user_id: &str) -> Result<(), Status> {
    let clean = user_id.trim();
    if clean.is_empty() {
        return Err(Status::invalid_argument("user_id không được rỗng"));
    }
    let value: MetadataValue<Ascii> = clean
        .parse()
        .map_err(|_| Status::invalid_argument("user_id chứa ký tự không hợp lệ"))?;
    req.metadata_mut().insert(USER_ID_HEADER, value);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::auth::{ServiceCredential, StaticTokenVerifier};
    use tonic::Code;

    fn demo_interceptor() -> AuthInterceptor {
        let verifier = Arc::new(StaticTokenVerifier::new(vec![
            ServiceCredential::new(
                String::from("tok_entry"),
                CallerIdentity::new("entry-api", &["order:create", "order:read"]),
            ),
            ServiceCredential::new(
                String::from("tok_notify"),
                CallerIdentity::new("notification-service", &["email:send"]),
            ),
        ]));
        AuthInterceptor::new(verifier)
    }

    #[test]
    fn server_interceptor_accepts_valid_token_and_attaches_identity() {
        let mut interceptor = demo_interceptor();
        let mut req = Request::new(());
        req.metadata_mut()
            .insert(AUTHORIZATION_HEADER, "Bearer tok_entry".parse().unwrap());

        let verified = interceptor.call(req).unwrap();
        let caller = require_scope(&verified, "order:create").unwrap();
        assert_eq!(caller.service_id(), "entry-api");
    }

    #[test]
    fn server_interceptor_rejects_missing_and_invalid_tokens() {
        let mut interceptor = demo_interceptor();

        let err_missing = interceptor.call(Request::new(())).unwrap_err();
        assert_eq!(err_missing.code(), Code::Unauthenticated);

        let mut bad_req = Request::new(());
        bad_req
            .metadata_mut()
            .insert(AUTHORIZATION_HEADER, "Bearer fake".parse().unwrap());
        let err_bad = interceptor.call(bad_req).unwrap_err();
        assert_eq!(err_bad.code(), Code::Unauthenticated);
    }

    #[test]
    fn require_scope_denies_caller_without_permission() {
        let mut interceptor = demo_interceptor();
        let mut req = Request::new(());
        req.metadata_mut()
            .insert(AUTHORIZATION_HEADER, "Bearer tok_notify".parse().unwrap());

        let verified = interceptor.call(req).unwrap();
        let err = require_scope(&verified, "payment:charge").unwrap_err();
        assert_eq!(err.code(), Code::PermissionDenied);
    }

    #[test]
    fn client_interceptor_and_user_id_roundtrip() {
        let mut client_interceptor = BearerTokenInterceptor::try_new("tok_entry").unwrap();
        let mut req = client_interceptor.call(Request::new(())).unwrap();
        attach_user_id(&mut req, "U01").unwrap();

        let mut server_interceptor = demo_interceptor();
        let verified = server_interceptor.call(req).unwrap();
        assert_eq!(extract_user_id(&verified).unwrap(), "U01");
    }

    #[test]
    fn client_interceptor_rejects_empty_or_non_ascii_token() {
        assert_eq!(
            BearerTokenInterceptor::try_new("   ").err().unwrap().code(),
            Code::InvalidArgument
        );
        assert_eq!(
            BearerTokenInterceptor::try_new("tok\ninvalid")
                .err()
                .unwrap()
                .code(),
            Code::InvalidArgument
        );
    }
}
