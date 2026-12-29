use std::{ops::Deref, sync::Arc};

use actix_web::{
    dev::Payload,
    http::{header::CONTENT_TYPE, StatusCode},
    web, Error, FromRequest, HttpRequest, HttpResponse, ResponseError,
};
use eserde::{DeserializationErrors, EDeserialize};
use futures_util::{future::LocalBoxFuture, FutureExt};
use serde::de::DeserializeOwned;

use crate::rejection::{pointer, problem, Source, ValidationError, ValidationErrors};

type ErrorHandler = Arc<dyn Fn(FormRejection, &HttpRequest) -> Error + Send + Sync>;

/// Exhaustive `application/x-www-form-urlencoded` request extractor.
#[derive(Debug)]
pub struct Form<T>(pub T);
impl<T> Form<T> {
    /// Consume this wrapper and return its inner value.
    pub fn into_inner(self) -> T {
        self.0
    }
}
impl<T> Deref for Form<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

/// URL-encoded form extraction configuration.
#[derive(Clone)]
pub struct FormConfig {
    limit: usize,
    error_handler: Option<ErrorHandler>,
}
impl FormConfig {
    /// Set the maximum buffered request size. The default is 16 KiB.
    pub fn limit(mut self, limit: usize) -> Self {
        self.limit = limit;
        self
    }
    /// Replace the default RFC 9457 rejection response.
    pub fn error_handler<F>(mut self, handler: F) -> Self
    where
        F: Fn(FormRejection, &HttpRequest) -> Error + Send + Sync + 'static,
    {
        self.error_handler = Some(Arc::new(handler));
        self
    }
    fn from_request(req: &HttpRequest) -> Self {
        req.app_data::<Self>().cloned().unwrap_or_default()
    }
}
impl Default for FormConfig {
    fn default() -> Self {
        Self {
            limit: 16 * 1024,
            error_handler: None,
        }
    }
}

/// A collection of URL-encoded form deserialization failures.
#[derive(Debug)]
pub struct FormError(DeserializationErrors);
impl FormError {
    /// Borrow the errors collected by `eserde`.
    pub fn errors(&self) -> &DeserializationErrors {
        &self.0
    }
    /// Consume this rejection and return its collected errors.
    pub fn into_errors(self) -> DeserializationErrors {
        self.0
    }
}
impl std::fmt::Display for FormError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Failed to deserialize the request form body into the target schema:\n{}",
            self.0
        )
    }
}
impl std::error::Error for FormError {}

/// Reasons form extraction can fail.
#[derive(Debug)]
#[non_exhaustive]
pub enum FormRejection {
    /// The request body did not match the target schema.
    FormError(FormError),
    /// The request content type was not `application/x-www-form-urlencoded`.
    ContentTypeMismatch {
        /// The supplied content type, if it was valid header text.
        actual: Option<String>,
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
impl FormRejection {
    fn response(&self) -> HttpResponse {
        match self {
            Self::FormError(error) => problem(StatusCode::BAD_REQUEST, "invalid_request", "The request is invalid", "The request body does not match the expected schema", Some(ValidationErrors { errors: error.errors().iter().map(|error| ValidationError { detail: error.message().to_owned(), source: Source::Body { pointer: pointer(error.path()) } }).collect() })),
            Self::ContentTypeMismatch { actual } => problem(StatusCode::BAD_REQUEST, "invalid_request", "The request is invalid", format!("Expected request with Content-Type: application/x-www-form-urlencoded, found {}", actual.as_deref().unwrap_or("no Content-Type")), Some(ValidationErrors { errors: vec![ValidationError { detail: "Expected URL-encoded form content type".to_owned(), source: Source::Header { name: "content-type" } }] })),
            Self::PayloadTooLarge { limit } => problem(StatusCode::PAYLOAD_TOO_LARGE, "content_too_large", "The content is too large", format!("The request body exceeds the {limit}-byte limit"), Option::<ValidationErrors>::None),
            Self::Payload { message } => problem(StatusCode::BAD_REQUEST, "body_buffering_error", "Failed to buffer the body", message, Option::<ValidationErrors>::None),
        }
    }
}
impl std::fmt::Display for FormRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FormError(error) => write!(f, "{error}"),
            Self::ContentTypeMismatch { actual } => write!(
                f,
                "Expected URL-encoded form content type, found {}",
                actual.as_deref().unwrap_or("no Content-Type")
            ),
            Self::PayloadTooLarge { limit } => {
                write!(f, "Form payload exceeded the {limit}-byte limit")
            }
            Self::Payload { message } => write!(f, "Failed to buffer request body: {message}"),
        }
    }
}
impl std::error::Error for FormRejection {}
impl ResponseError for FormRejection {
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

impl<T> Form<T>
where
    T: DeserializeOwned + for<'de> EDeserialize<'de>,
{
    /// Deserialize a form payload that has already been buffered.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, FormRejection> {
        eserde::urlencoded::from_bytes(bytes)
            .map(Self)
            .map_err(|errors| FormRejection::FormError(FormError(errors)))
    }
}

impl<T> FromRequest for Form<T>
where
    T: DeserializeOwned + for<'de> EDeserialize<'de> + 'static,
{
    type Error = Error;
    type Future = LocalBoxFuture<'static, Result<Self, Error>>;
    fn from_request(req: &HttpRequest, payload: &mut Payload) -> Self::Future {
        let req = req.clone();
        let config = FormConfig::from_request(&req);
        let actual = req
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let raw = web::Payload::from_request(&req, payload)
            .into_inner()
            .expect("payload extraction is infallible");
        async move {
            let result = match actual.as_deref() {
                Some(value)
                    if value.split(';').next().is_some_and(|value| {
                        value
                            .trim()
                            .eq_ignore_ascii_case("application/x-www-form-urlencoded")
                    }) =>
                {
                    match raw.to_bytes_limited(config.limit).await {
                        Ok(Ok(bytes)) => Self::from_bytes(&bytes),
                        Ok(Err(error)) => Err(FormRejection::Payload {
                            message: error.to_string(),
                        }),
                        Err(_) => Err(FormRejection::PayloadTooLarge {
                            limit: config.limit,
                        }),
                    }
                }
                _ => Err(FormRejection::ContentTypeMismatch { actual }),
            };
            result.map_err(|rejection| match config.error_handler.as_ref() {
                Some(handler) => handler(rejection, &req),
                None => rejection.into(),
            })
        }
        .boxed_local()
    }
}
