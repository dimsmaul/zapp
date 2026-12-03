use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde_json::json;

#[derive(Clone, Copy, Debug)]
pub(crate) struct ApiError(pub StatusCode, pub &'static str, pub &'static str);

impl ApiError {
    pub(crate) const UNAUTHORIZED: Self = Self(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "Sign-in is required.");
    pub(crate) const FORBIDDEN: Self = Self(StatusCode::FORBIDDEN, "FORBIDDEN", "You do not have access.");
    pub(crate) const INTERNAL: Self = Self(StatusCode::INTERNAL_SERVER_ERROR, "INTERNAL_ERROR", "The operation could not be completed.");
    pub(crate) const NOT_FOUND: Self = Self(StatusCode::NOT_FOUND, "NOT_FOUND", "Resource not found.");

    pub(crate) fn invalid(message: &'static str) -> Self {
        Self(StatusCode::BAD_REQUEST, "BAD_REQUEST", message)
    }

    pub(crate) fn conflict(message: &'static str) -> Self {
        Self(StatusCode::CONFLICT, "CONFLICT", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let Self(status, code, message) = self;
        (status, Json(json!({ "code": code, "message": message }))).into_response()
    }
}

/// The server error code a write or command failed with, if it was one.
fn server_code(error: &mongodb::error::Error) -> Option<i32> {
    use mongodb::error::{ErrorKind, WriteFailure};
    match error.kind.as_ref() {
        ErrorKind::Write(WriteFailure::WriteError(write)) => Some(write.code),
        ErrorKind::Command(command) => Some(command.code),
        ErrorKind::InsertMany(insert) => insert.write_errors.as_ref()?.first().map(|write| write.code),
        _ => None,
    }
}

/// Only an unreachable or failing database is a 503. A document the schema rejects (121) is a bad request, and a
/// duplicate key (11000) a conflict, so clients do not retry what cannot succeed.
impl From<mongodb::error::Error> for ApiError {
    fn from(error: mongodb::error::Error) -> Self {
        eprintln!("MongoDB operation failed: {error}");
        match server_code(&error) {
            Some(121) => Self::invalid("The request has values the server cannot store."),
            Some(11000) => Self::conflict("That already exists."),
            _ => Self(StatusCode::SERVICE_UNAVAILABLE, "DATABASE_UNAVAILABLE", "Database operation failed."),
        }
    }
}
