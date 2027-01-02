use crate::handlers::{ApiError, ServerState};
use axum::body::Body;
use axum::extract::State;
use axum::http::header::AUTHORIZATION;
use axum::http::{Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use marketfeed_cache::protocol::ServerErrorCode;
use subtle::ConstantTimeEq;

/// Fail-closed bearer token verifier guarding mutating server endpoints.
#[derive(Debug, Clone)]
pub(crate) struct WriteAuth {
    expected_token: Option<String>,
}

impl WriteAuth {
    pub(crate) const fn new(expected_token: Option<String>) -> Self {
        Self { expected_token }
    }

    pub(crate) const fn writes_enabled(&self) -> bool {
        self.expected_token.is_some()
    }

    pub(crate) fn authorize(&self, authorization_header: Option<&str>) -> Result<(), ApiError> {
        let Some(expected) = self.expected_token.as_deref() else {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                ServerErrorCode::Forbidden,
                "write endpoints are disabled on this server",
            ));
        };

        let Some(header) = authorization_header else {
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                ServerErrorCode::Unauthorized,
                "missing Authorization bearer token",
            ));
        };

        let Some(provided) = header.strip_prefix("Bearer ") else {
            return Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                ServerErrorCode::Unauthorized,
                "Authorization header must use Bearer scheme",
            ));
        };

        if bool::from(provided.as_bytes().ct_eq(expected.as_bytes())) {
            Ok(())
        } else {
            Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                ServerErrorCode::Unauthorized,
                "invalid write bearer token",
            ))
        }
    }
}

/// Axum middleware enforcing fail-closed bearer-token authentication on write routes.
pub(crate) async fn require_write_auth(
    State(state): State<ServerState>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let header = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok());
    match state.auth.authorize(header) {
        Ok(()) => next.run(req).await,
        Err(api_err) => {
            tracing::warn!(
                status = api_err.status.as_u16(),
                reason = %api_err.body.message,
                "write authentication rejected"
            );
            api_err.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;
    use marketfeed_cache::protocol::ServerErrorResponse;

    #[googletest::test]
    fn authorize_enforces_fail_closed_and_bearer_matching() {
        let disabled = WriteAuth::new(None);
        assert_that!(disabled.writes_enabled(), is_false());
        assert_that!(
            disabled.authorize(Some("Bearer any")),
            err(pat!(ApiError {
                status: eq(&StatusCode::FORBIDDEN),
                body: pat!(ServerErrorResponse {
                    code: eq(&ServerErrorCode::Forbidden),
                    ..
                }),
            }))
        );

        let enabled = WriteAuth::new(Some("secret-token".to_string()));
        assert_that!(enabled.writes_enabled(), is_true());
        assert_that!(
            enabled.authorize(Some("Bearer secret-token")),
            ok(anything())
        );
        assert_that!(
            enabled.authorize(None),
            err(pat!(ApiError {
                status: eq(&StatusCode::UNAUTHORIZED),
                ..
            }))
        );
        assert_that!(
            enabled.authorize(Some("Basic abc")),
            err(pat!(ApiError {
                status: eq(&StatusCode::UNAUTHORIZED),
                ..
            }))
        );
        assert_that!(
            enabled.authorize(Some("Bearer wrong")),
            err(pat!(ApiError {
                status: eq(&StatusCode::UNAUTHORIZED),
                ..
            }))
        );
    }
}
