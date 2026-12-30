//! The proof that a person turned the `DESK` switch on.
//!
//! The switch is saved in a file that a model may be able to edit. The app saves a
//! proof with it: a keyed hash of a random number, under a key derived from the
//! key of this installation. The number is kept in the database and deleted when
//! the switch is turned off, so an old proof put back into the file is worth
//! nothing.
//!
//! The limit: a program that runs as the user without restrictions can read both
//! the key and the database.
//!
//! Dependencies: `blake3` (key derivation and keyed hash).

use std::path::Path;

use super::{Storage, credential_key_dir, fill_random, load_or_create_credential_key_in};
use anyhow::Result;

/// The setting with the random number.
const NONCE: &str = "desk.nonce";

/// Keeps the derived key apart from every other use of the installation's key.
const PURPOSE: &str = "codemason 2026-12-30 DESK switch turned on by a person";

/// The proof for `nonce`, or `None` without a key on disk: one of this process
/// only would make a proof that is worth nothing after a restart.
fn proof_of(key_dir: &Path, nonce: &str) -> Option<blake3::Hash> {
    let key = blake3::derive_key(PURPOSE, &load_or_create_credential_key_in(key_dir)?);
    Some(blake3::keyed_hash(&key, nonce.as_bytes()))
}

impl Storage {
    /// Make a proof, for a person's click only. Earlier ones become invalid.
    ///
    /// # Returns
    ///
    /// The proof, or `None` when this installation has no key on disk.
    ///
    /// # Errors
    ///
    /// The random number cannot be stored.
    pub fn new_desk_proof(&self) -> Result<Option<String>> {
        match credential_key_dir() {
            Some(dir) => self.new_desk_proof_in(&dir),
            None => Ok(None),
        }
    }

    /// [`Self::new_desk_proof`] with the folder of the key, for tests.
    #[doc(hidden)]
    pub fn new_desk_proof_in(&self, key_dir: &Path) -> Result<Option<String>> {
        let nonce = blake3::Hash::from_bytes(fill_random()).to_hex();
        let Some(proof) = proof_of(key_dir, &nonce) else {
            return Ok(None);
        };
        self.set_setting(NONCE, &nonce)?;
        Ok(Some(proof.to_hex().to_string()))
    }

    /// Whether `proof` is the one that was made last, and still counts.
    #[must_use]
    pub fn is_desk_proof(&self, proof: &str) -> bool {
        credential_key_dir().is_some_and(|dir| self.is_desk_proof_in(&dir, proof))
    }

    /// [`Self::is_desk_proof`] with the folder of the key, for tests.
    #[doc(hidden)]
    #[must_use]
    pub fn is_desk_proof_in(&self, key_dir: &Path, proof: &str) -> bool {
        // Two `blake3::Hash` are compared in constant time.
        let Ok(given) = blake3::Hash::from_hex(proof) else {
            return false;
        };
        match self.get_setting(NONCE) {
            Ok(Some(nonce)) => proof_of(key_dir, &nonce) == Some(given),
            Ok(None) => false,
            Err(error) => {
                tracing::warn!(%error, "the DESK switch cannot be checked and counts as off");
                false
            }
        }
    }

    /// Make every proof invalid, when the switch is turned off.
    ///
    /// # Errors
    ///
    /// The random number cannot be deleted.
    pub fn forget_desk_proof(&self) -> Result<()> {
        self.delete_setting(NONCE)
    }
}
