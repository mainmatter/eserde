use actix_web::{http::StatusCode, HttpResponse};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct ProblemDetails<T: Serialize> {
    #[serde(rename = "type")]
    pub(crate) type_: &'static str,
    pub(crate) status: u16,
    pub(crate) title: &'static str,
    pub(crate) detail: String,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub(crate) errors: Option<T>,
}

#[derive(Serialize)]
pub(crate) struct ValidationErrors {
    pub(crate) errors: Vec<ValidationError>,
}

#[derive(Serialize)]
pub(crate) struct ValidationError {
    pub(crate) detail: String,
    pub(crate) source: Source,
}

#[derive(Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub(crate) enum Source {
    Body { pointer: Option<String> },
    Header { name: &'static str },
}

pub(crate) fn problem<T: Serialize>(
    status: StatusCode,
    type_: &'static str,
    title: &'static str,
    detail: impl Into<String>,
    errors: Option<T>,
) -> HttpResponse {
    HttpResponse::build(status)
        .content_type("application/problem+json")
        .json(ProblemDetails {
            type_,
            status: status.as_u16(),
            title,
            detail: detail.into(),
            errors,
        })
}

pub(crate) fn pointer(path: Option<&eserde::Path>) -> Option<String> {
    path.map(|path| {
        path.iter().fold(String::new(), |mut pointer, segment| {
            pointer.push('/');
            let segment = segment.to_string().replace('~', "~0").replace('/', "~1");
            pointer.push_str(&segment);
            pointer
        })
    })
}
