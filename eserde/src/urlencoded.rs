//! Deserialize `application/x-www-form-urlencoded` documents.
//!
//! This module uses the same two-pass strategy as [`crate::json`]: a normal
//! deserialization attempt first, followed by an error-collecting pass when
//! the input is invalid.

use crate::{
    path, reporter::ErrorReporter, DeserializationError, DeserializationErrors, EDeserialize,
};

/// Deserialize an instance of `T` from URL-encoded bytes.
pub fn from_bytes<'a, T>(input: &'a [u8]) -> Result<T, DeserializationErrors>
where
    T: EDeserialize<'a>,
{
    let error = match T::deserialize(serde_urlencoded::Deserializer::new(form_urlencoded::parse(
        input,
    ))) {
        Ok(value) => return Ok(value),
        Err(error) => error,
    };

    let _guard = ErrorReporter::start_deserialization();
    let deserializer = serde_urlencoded::Deserializer::new(form_urlencoded::parse(input));
    let deserializer = path::Deserializer::new(deserializer);
    let errors = match T::deserialize_for_errors(deserializer) {
        Ok(()) => vec![],
        Err(()) => ErrorReporter::take_errors(),
    };

    let errors = if errors.is_empty() {
        vec![DeserializationError {
            path: None,
            details: error.to_string(),
        }]
    } else {
        errors
    };
    Err(DeserializationErrors::from(errors))
}

/// Deserialize an instance of `T` from a URL-encoded string.
pub fn from_str<'a, T>(input: &'a str) -> Result<T, DeserializationErrors>
where
    T: EDeserialize<'a>,
{
    from_bytes(input.as_bytes())
}
