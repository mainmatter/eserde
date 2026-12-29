//! Actix Web extractors powered by [`eserde`].
//!
//! They accumulate compatible deserialization errors instead of stopping at
//! the first invalid request field.
#![deny(missing_docs)]
#![cfg_attr(docsrs, feature(doc_cfg))]

#[cfg(feature = "json")]
#[cfg_attr(docsrs, doc(cfg(feature = "json")))]
mod json;
#[cfg(feature = "json")]
pub use json::{Json, JsonConfig, JsonError, JsonRejection};

#[cfg(feature = "urlencoded")]
#[cfg_attr(docsrs, doc(cfg(feature = "urlencoded")))]
mod form;
#[cfg(feature = "urlencoded")]
pub use form::{Form, FormConfig, FormError, FormRejection};

mod rejection;
