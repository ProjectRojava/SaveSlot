//! Versioned binary form of a schema (ADR-019): the cache stores one blob per schema, so a refresh
//! rewrites only the schemas that changed. A blob of version 6 is still read, for the snapshots
//! people saved with it (ADR-098). One of any other version is discarded: the schema is
//! introspected again.

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::types::{Dependency, Grant, Level, MODEL_VERSION, Object, SchemaModel};

/// The version before `SchemaModel::below`, which SaveSlot 0.9 writes.
const WITHOUT_BELOW: u32 = 6;

/// A schema of version 6. The types in it have not changed since: whoever changes one has to keep
/// the old one here, or let version 6 go.
#[derive(Deserialize)]
struct SchemaV6 {
    name: String,
    owner: Option<String>,
    grants: Vec<Grant>,
    level: Level,
    introspected_at: u64,
    fingerprint: Option<String>,
    objects: Vec<Object>,
    dependencies: Vec<Dependency>,
}

impl From<SchemaV6> for SchemaModel {
    fn from(old: SchemaV6) -> Self {
        Self {
            name: old.name,
            owner: old.owner,
            grants: old.grants,
            level: old.level,
            introspected_at: old.introspected_at,
            fingerprint: old.fingerprint,
            objects: old.objects,
            dependencies: old.dependencies,
            below: None,
        }
    }
}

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

/// Whether a blob of this model version can be read.
pub fn is_readable(version: u32) -> bool {
    matches!(version, WITHOUT_BELOW | MODEL_VERSION)
}

/// The version and what follows it; `None` when the version is not one that is read, or the blob
/// is too short to say.
fn split(blob: &[u8]) -> Option<(u32, &[u8])> {
    let (head, rest) = blob.split_first_chunk::<4>()?;
    let version = u32::from_le_bytes(*head);
    is_readable(version).then_some((version, rest))
}

fn read<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, CodecError> {
    postcard::from_bytes(bytes).map_err(CodecError::Decode)
}

/// `[version: u32 LE][postcard(SchemaModel)]`
pub fn encode_schema(s: &SchemaModel) -> Result<Vec<u8>, CodecError> {
    encode(s)
}

/// `Ok(None)` for a model version that is not read: the caller introspects again.
pub fn decode_schema(blob: &[u8]) -> Result<Option<SchemaModel>, CodecError> {
    match split(blob) {
        None => Ok(None),
        Some((WITHOUT_BELOW, bytes)) => read::<SchemaV6>(bytes).map(|old| Some(old.into())),
        Some((_, bytes)) => read(bytes).map(Some),
    }
}

/// The database-level objects of one database, in the same versioned form.
pub fn encode_shared(objects: &[Object]) -> Result<Vec<u8>, CodecError> {
    encode(&objects)
}

pub fn decode_shared(blob: &[u8]) -> Result<Option<Vec<Object>>, CodecError> {
    // The same in both versions.
    split(blob).map(|(_, bytes)| read(bytes)).transpose()
}
