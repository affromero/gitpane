use std::fmt;
use std::str::FromStr;

/// Crate-owned Git object identifier supporting both SHA-1 (20 bytes) and
/// SHA-256 (32 bytes), isolating callers from the underlying Git backend.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum ObjectId {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

/// Error returned when parsing or converting an [`ObjectId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObjectIdError {
    message: &'static str,
}

impl ObjectIdError {
    const fn new(message: &'static str) -> Self {
        Self { message }
    }
}

impl fmt::Display for ObjectIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for ObjectIdError {}

impl ObjectId {
    /// Construct an [`ObjectId`] from raw digest bytes (20 for SHA-1, 32 for SHA-256).
    #[cfg(test)]
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, ObjectIdError> {
        match bytes.len() {
            20 => {
                let mut out = [0u8; 20];
                out.copy_from_slice(bytes);
                Ok(Self::Sha1(out))
            }
            32 => {
                let mut out = [0u8; 32];
                out.copy_from_slice(bytes);
                Ok(Self::Sha256(out))
            }
            _ => Err(ObjectIdError::new(
                "invalid Git object ID byte length (expected 20 or 32)",
            )),
        }
    }

    /// Return the raw digest bytes (20 bytes for SHA-1, 32 bytes for SHA-256).
    pub(crate) fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Sha1(bytes) => bytes,
            Self::Sha256(bytes) => bytes,
        }
    }

    /// Whether every digest byte is zero (the null Git object ID).
    pub(crate) fn is_zero(self) -> bool {
        self.as_bytes().iter().all(|&byte| byte == 0)
    }

    /// Convert to a `gix::ObjectId` losslessly (supports both SHA-1 and SHA-256).
    pub(crate) fn to_gix(self) -> gix::ObjectId {
        match self {
            Self::Sha1(bytes) => gix::ObjectId::Sha1(bytes),
            Self::Sha256(bytes) => gix::ObjectId::Sha256(bytes),
        }
    }

    /// Convert a SHA-1 [`ObjectId`] into a `git2::Oid` for transitional libgit2 calls.
    pub(crate) fn to_git2(self) -> Result<git2::Oid, ObjectIdError> {
        match self {
            Self::Sha1(bytes) => git2::Oid::from_bytes(&bytes)
                .map_err(|_| ObjectIdError::new("failed to build git2::Oid from SHA-1 bytes")),
            Self::Sha256(_) => Err(ObjectIdError::new(
                "SHA-256 object IDs are not supported by libgit2",
            )),
        }
    }
}

impl From<gix::ObjectId> for ObjectId {
    fn from(oid: gix::ObjectId) -> Self {
        match oid {
            gix::ObjectId::Sha1(bytes) => Self::Sha1(bytes),
            gix::ObjectId::Sha256(bytes) => Self::Sha256(bytes),
            _ => unreachable!("unsupported Git object hash variant"),
        }
    }
}

impl From<ObjectId> for gix::ObjectId {
    fn from(oid: ObjectId) -> Self {
        oid.to_gix()
    }
}

impl From<git2::Oid> for ObjectId {
    fn from(oid: git2::Oid) -> Self {
        let mut bytes = [0u8; 20];
        bytes.copy_from_slice(oid.as_bytes());
        Self::Sha1(bytes)
    }
}

impl TryFrom<ObjectId> for git2::Oid {
    type Error = ObjectIdError;

    fn try_from(oid: ObjectId) -> Result<Self, Self::Error> {
        oid.to_git2()
    }
}

impl FromStr for ObjectId {
    type Err = ObjectIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let bytes = value.as_bytes();
        match bytes.len() {
            40 => {
                let mut out = [0u8; 20];
                decode_hex(bytes, &mut out)?;
                Ok(Self::Sha1(out))
            }
            64 => {
                let mut out = [0u8; 32];
                decode_hex(bytes, &mut out)?;
                Ok(Self::Sha256(out))
            }
            _ => Err(ObjectIdError::new(
                "invalid Git object ID hex length (expected 40 or 64)",
            )),
        }
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::hash::hex(self.as_bytes()))
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

fn decode_hex(input: &[u8], out: &mut [u8]) -> Result<(), ObjectIdError> {
    let (pairs, _) = input.as_chunks::<2>();
    for (pair, slot) in pairs.iter().zip(out.iter_mut()) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(())
}

fn hex_nibble(byte: u8) -> Result<u8, ObjectIdError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(ObjectIdError::new("invalid hex character in Git object ID")),
    }
}

#[cfg(test)]
mod tests {
    use super::ObjectId;
    use std::str::FromStr;

    #[test]
    fn parses_sha1_and_sha256_case_insensitively_and_formats_lowercase() {
        let sha1_hex = "0123456789ABCDEFabcdef0123456789abcdef01";
        let sha1 = ObjectId::from_str(sha1_hex).unwrap();
        assert_eq!(sha1.as_bytes().len(), 20);
        assert_eq!(sha1.to_string(), sha1_hex.to_ascii_lowercase());
        assert_eq!(format!("{sha1:?}"), sha1_hex.to_ascii_lowercase());

        let sha256_hex = "0123456789ABCDEF".repeat(4);
        let sha256 = ObjectId::from_str(&sha256_hex).unwrap();
        assert_eq!(sha256.as_bytes().len(), 32);
        assert_eq!(sha256.to_string(), sha256_hex.to_ascii_lowercase());
    }

    #[test]
    fn rejects_invalid_hex_lengths_and_characters() {
        for invalid in [
            "",
            &"d".repeat(38),
            &"d".repeat(39),
            &"d".repeat(41),
            &"d".repeat(63),
            &"d".repeat(65),
            &format!("{}g", "a".repeat(39)),
            &format!("{}g", "a".repeat(63)),
        ] {
            assert!(
                ObjectId::from_str(invalid).is_err(),
                "expected error for {invalid:?}"
            );
        }
    }

    #[test]
    fn from_bytes_validates_lengths_and_round_trips_git2_oid() {
        assert!(ObjectId::from_bytes(&[0u8; 19]).is_err());
        assert!(ObjectId::from_bytes(&[0u8; 21]).is_err());
        assert!(ObjectId::from_bytes(&[0u8; 31]).is_err());
        assert!(ObjectId::from_bytes(&[0u8; 33]).is_err());

        let bytes = [0xab; 20];
        let oid = ObjectId::from_bytes(&bytes).unwrap();
        let g2 = oid.to_git2().unwrap();
        assert_eq!(g2.as_bytes(), &bytes);
        assert_eq!(ObjectId::from(g2), oid);

        let sha256 = ObjectId::from_bytes(&[0xcd; 32]).unwrap();
        assert!(sha256.to_git2().is_err());
        assert!(git2::Oid::try_from(sha256).is_err());

        let gix_sha1 = oid.to_gix();
        assert_eq!(ObjectId::from(gix_sha1), oid);
        let gix_sha256 = sha256.to_gix();
        assert_eq!(ObjectId::from(gix_sha256), sha256);
        assert!(ObjectId::from_bytes(&[0u8; 20]).unwrap().is_zero());
        assert!(ObjectId::from_bytes(&[0u8; 32]).unwrap().is_zero());
        assert!(!oid.is_zero());
        assert!(!sha256.is_zero());
    }

    #[test]
    fn ordering_matches_git2_oid_for_sha1() {
        let a_g2 = git2::Oid::from_str("0000000000000000000000000000000000000001").unwrap();
        let b_g2 = git2::Oid::from_str("0000000000000000000000000000000000000002").unwrap();
        let c_g2 = git2::Oid::from_str("ff00000000000000000000000000000000000000").unwrap();
        let a = ObjectId::from(a_g2);
        let b = ObjectId::from(b_g2);
        let c = ObjectId::from(c_g2);
        assert_eq!(a.cmp(&b), a_g2.cmp(&b_g2));
        assert_eq!(b.cmp(&c), b_g2.cmp(&c_g2));
        assert_eq!(a.cmp(&c), a_g2.cmp(&c_g2));
    }
}
