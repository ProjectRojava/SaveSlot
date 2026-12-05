//! Versioned binary form of a schema (ADR-019): the cache stores one blob per schema, so a refresh
//! rewrites only the schemas that changed. A blob of another model version is discarded, never
//! migrated: the schema is introspected again.

use serde::{Serialize, de::DeserializeOwned};

use crate::types::{MODEL_VERSION, Object, SchemaModel};

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("could not encode the schema: {0}")]
    Encode(postcard::Error),
    #[error("could not decode the stored schema: {0}")]
    Decode(postcard::Error),
}

fn encode<T: Serialize>(v: &T) -> Result<Vec<u8>, CodecError> {
    let mut out = MODEL_VERSION.to_le_bytes().to_vec();
    out.extend(postcard::to_stdvec(v).map_err(CodecError::Encode)?);
    Ok(out)
}

/// `Ok(None)` when the blob was written by another model version (or is too short to say).
fn decode<T: DeserializeOwned>(blob: &[u8]) -> Result<Option<T>, CodecError> {
    let Some((head, rest)) = blob.split_first_chunk::<4>() else {
        return Ok(None);
    };
    if u32::from_le_bytes(*head) != MODEL_VERSION {
        return Ok(None);
    }
    postcard::from_bytes(rest)
        .map(Some)
        .map_err(CodecError::Decode)
}

/// `[version: u32 LE][postcard(SchemaModel)]`
pub fn encode_schema(s: &SchemaModel) -> Result<Vec<u8>, CodecError> {
    encode(s)
}

/// `Ok(None)` for another model version: the caller introspects again.
pub fn decode_schema(blob: &[u8]) -> Result<Option<SchemaModel>, CodecError> {
    decode(blob)
}

/// The database-level objects of one database, in the same versioned form.
pub fn encode_shared(objects: &[Object]) -> Result<Vec<u8>, CodecError> {
    encode(&objects)
}

pub fn decode_shared(blob: &[u8]) -> Result<Option<Vec<Object>>, CodecError> {
    decode(blob)
}
