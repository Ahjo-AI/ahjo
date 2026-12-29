//! Why the Brain could not answer, as an HTTP status and a sentence.

use ahjo_brain_contract::{
    BAD_REQUEST, BASE_REQUIRED, BRAIN_ERROR, CHECK_REFUSED, CONFLICT, NOT_FOUND, UNAVAILABLE,
};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub status: StatusCode,
    pub message: String,
    /// The code, when the status alone does not say it.
    pub code: Option<&'static str>,
}

impl Refusal {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Refusal {
        Refusal {
            status,
            message: message.into(),
            code: None,
        }
    }

    /// A refusal whose code is not the one its status gives.
    pub fn coded(status: StatusCode, code: &'static str, message: impl Into<String>) -> Refusal {
        Refusal {
            code: Some(code),
            ..Refusal::new(status, message)
        }
    }

    /// Its stable error code.
    pub fn code(&self) -> &'static str {
        self.code.unwrap_or_else(|| code(self.status))
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let code = self.code();
        ahjo_node_kit::Failure(self.status, ahjo_core::Error::new(code, self.message))
            .into_response()
    }
}

pub fn code(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => BAD_REQUEST,
        404 => NOT_FOUND,
        409 => CONFLICT,
        422 => CHECK_REFUSED,
        428 => BASE_REQUIRED,
        503 => UNAVAILABLE,
        _ => BRAIN_ERROR,
    }
}
