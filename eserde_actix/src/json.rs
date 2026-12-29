use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

use actix_web::{
    dev::Payload, http::StatusCode, web, Error, FromRequest, HttpMessage, HttpRequest,
    HttpResponse, Responder, ResponseError,
};
use eserde::{DeserializationErrors, EDeserialize};
use futures_util::{future::LocalBoxFuture, FutureExt};
use serde::{de::DeserializeOwned, Serialize};

use crate::rejection::{pointer, problem, Source, ValidationError, ValidationErrors};

type ErrorHandler = Arc<dyn Fn(JsonRejection, &HttpRequest) -> Error + Send + Sync>;

/// Exhaustive JSON request extractor and JSON response wrapper.
#[derive(Debug)]
pub struct Json<T>(pub T);

impl<T> Json<T> {
    /// Consume this wrapper and return its inner value.
    pub fn into_inner(self) -> T {
        self.0
    }
}
impl<T> Deref for Json<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T> DerefMut for Json<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}
impl<T> From<T> for Json<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

/// JSON extraction configuration.
#[derive(Clone)]
pub struct JsonConfig {
    limit: usize,
    content_type_required: bool,
    content_type: Option<Arc<dyn Fn(mime::Mime) -> bool + Send + Sync>>,
    error_handler: Option<ErrorHandler>,
}
impl JsonConfig {
    /// Set the maximum buffered request size. The default is 2 MiB.
    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
    /// Require a JSON content type. This is enabled by default.
    pub fn content_type_required(mut self, required: bool) -> Self {
        self.content_type_required = required;
        self
    }
    /// Allow an additional request content type.
    pub fn content_type<F>(mut self, predicate: F) -> Self
    where
        F: Fn(mime::Mime) -> bool + Send + Sync + 'static,
    {
        self.content_type = Some(Arc::new(predicate));
        self
    }
    /// Replace the default RFC 9457 rejection response.
    pub fn error_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(JsonRejection, &HttpRequest) -> Error + Send + Sync + 'static,
    {
        self.error_handler = Some(Arc::new(handler));
        self
    }
    fn from_request(req: &HttpRequest) -> Self {
        req.app_data::<Self>().cloned().unwrap_or_default()
    }
}
impl Default for JsonConfig {
    fn default() -> Self {
        Self {
            limit: 2 * 1024 * 1024,
            content_type_required: true,
            content_type: None,
            error_handler: None,
        }
    }
}

/// A collection of JSON deserialization failures.
#[derive(Debug)]
pub struct JsonError(DeserializationErrors);
impl JsonError {
    /// Borrow the errors collected by `eserde`.
    pub fn errors(&self) -> &DeserializationErrors {
        &self.0
    }
    /// Consume this rejection and return its collected errors.
    pub fn into_errors(self) -> DeserializationErrors {
        self.0
    }
}
impl std::fmt::Display for JsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Failed to deserialize the request JSON body into the target schema:\n{}",
            self.0
        )
    }
}
impl std::error::Error for JsonError {}

/// Reasons JSON extraction can fail.
#[derive(Debug)]
#[non_exhaustive]
pub enum JsonRejection {
    /// The request body did not match the target schema.
    JsonError(JsonError),
    /// The content type header was missing or invalid.
    MissingJsonContentType,
    /// The request content type was not JSON.
    JsonContentTypeMismatch {
        /// The supplied content type.
        actual: String,
    },
    /// The body exceeded the configured limit.
    PayloadTooLarge {
        /// The configured maximum body size.
        limit: usize,
    },
    /// The body could not be buffered.
    Payload {
        /// The buffering failure details.
        message: String,
    },
}
impl JsonRejection {
    fn response(&self) -> HttpResponse {
        match self {
            Self::JsonError(error) => problem(StatusCode::BAD_REQUEST, "invalid_request", "The request is invalid", "The request body does not match the expected schema", Some(ValidationErrors { errors: error.errors().iter().map(|error| ValidationError { detail: error.message().to_owned(), source: Source::Body { pointer: pointer(error.path()) } }).collect() })),
            Self::MissingJsonContentType => problem(StatusCode::BAD_REQUEST, "invalid_request", "The request is invalid", "Expected request with Content-Type: application/json", Some(ValidationErrors { errors: vec![ValidationError { detail: "Expected request with Content-Type: application/json".to_owned(), source: Source::Header { name: "content-type" } }] })),
            Self::JsonContentTypeMismatch { actual } => problem(StatusCode::BAD_REQUEST, "invalid_request", "The request is invalid", format!("Expected request with Content-Type: application/json or application/*+json, found {actual}"), Some(ValidationErrors { errors: vec![ValidationError { detail: "Expected JSON content type".to_owned(), source: Source::Header { name: "content-type" } }] })),
            Self::PayloadTooLarge { limit } => problem(StatusCode::PAYLOAD_TOO_LARGE, "content_too_large", "The content is too large", format!("The request body exceeds the {limit}-byte limit"), Option::<ValidationErrors>::None),
            Self::Payload { message } => problem(StatusCode::BAD_REQUEST, "body_buffering_error", "Failed to buffer the body", message, Option::<ValidationErrors>::None),
        }
    }
}
impl std::fmt::Display for JsonRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::JsonError(error) => write!(f, "{error}"),
            Self::MissingJsonContentType => {
                write!(f, "Expected request with Content-Type: application/json")
            }
            Self::JsonContentTypeMismatch { actual } => {
                write!(f, "Expected JSON content type, found {actual}")
            }
            Self::PayloadTooLarge { limit } => {
                write!(f, "JSON payload exceeded the {limit}-byte limit")
            }
            Self::Payload { message } => write!(f, "Failed to buffer request body: {message}"),
        }
    }
}
impl std::error::Error for JsonRejection {}
impl ResponseError for JsonRejection {
    fn status_code(&self) -> StatusCode {
        match self {
            Self::PayloadTooLarge { .. } => StatusCode::PAYLOAD_TOO_LARGE,
            _ => StatusCode::BAD_REQUEST,
        }
    }
    fn error_response(&self) -> HttpResponse {
        self.response()
    }
}

impl<T> Json<T>
where
    T: DeserializeOwned + for<'de> EDeserialize<'de>,
{
    /// Deserialize a JSON payload that has already been buffered.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, JsonRejection> {
        eserde::json::from_slice(bytes)
            .map(Self)
            .map_err(|errors| JsonRejection::JsonError(JsonError(errors)))
    }
}

impl<T> FromRequest for Json<T>
where
    T: DeserializeOwned + for<'de> EDeserialize<'de> + 'static,
{
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self, Error>>;
    fn from_request(req: &HttpRequest, payload: &mut Payload) -> Self::Future {
        let req = req.clone();
        let config = JsonConfig::from_request(&req);
        let raw = web::Payload::from_request(&req, payload)
            .into_inner()
            .expect("payload extraction is infallible");
        async move {
            let rejection = if config.content_type_required {
                match req.mime_type() {
                    Ok(Some(mime))
                        if mime.subtype() == mime::JSON
                            || mime.suffix() == Some(mime::JSON)
                            || config
                                .content_type
                                .as_ref()
                                .is_some_and(|predicate| predicate(mime.clone())) =>
                    {
                        None
                    }
                    Ok(Some(mime)) => Some(JsonRejection::JsonContentTypeMismatch {
                        actual: mime.to_string(),
                    }),
                    _ => Some(JsonRejection::MissingJsonContentType),
                }
            } else {
                None
            };
            let result = match rejection {
                Some(rejection) => Err(rejection),
                None => match raw.to_bytes_limited(config.limit).await {
                    Ok(Ok(bytes)) => Self::from_bytes(&bytes),
                    Ok(Err(error)) => Err(JsonRejection::Payload {
                        message: error.to_string(),
                    }),
                    Err(_) => Err(JsonRejection::PayloadTooLarge {
                        limit: config.limit,
                    }),
                },
            };
            result.map_err(|rejection| match config.error_handler.as_ref() {
                Some(handler) => handler(rejection, &req),
                None => rejection.into(),
            })
        }
        .boxed_local()
    }
}

impl<T: Serialize> Responder for Json<T> {
    type Body = actix_web::body::BoxBody;
    fn respond_to(self, _: &HttpRequest) -> HttpResponse<Self::Body> {
        HttpResponse::Ok()
            .content_type("application/json")
            .json(self.0)
            .map_into_boxed_body()
    }
}
