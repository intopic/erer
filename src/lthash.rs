//! The accounts lattice hash of SIMD-0215, used to check that a capture is
//! complete: parent hash, minus old states, plus new states, must give the
//! checksum that the client recorded.

use crate::model::{Key, State};

pub const BYTES: usize = 2048;

#[derive(Clone, PartialEq, Eq)]
pub struct LtHash([u16; BYTES / 2]);

impl Default for LtHash {
    fn default() -> Self {
        Self([0; BYTES / 2])
    }
}

impl LtHash {
    pub fn from_bytes(bytes: &[u8; BYTES]) -> Self {
        Self(std::array::from_fn(|i| {
            u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]])
        }))
    }

    pub fn of(key: &Key, state: &State) -> Self {
        let Some(account) = state else {
            return Self::default();
        };
        let mut out = [0; BYTES];
        blake3::Hasher::new()
            .update(&account.lamports.to_le_bytes())
            .update(&account.data)
            .update(&[u8::from(account.executable)])
            .update(&account.owner)
            .update(key)
            .finalize_xof()
            .fill(&mut out);
        Self::from_bytes(&out)
    }

    /// Replaces an account's old state by its new one.
    pub fn update(&mut self, key: &Key, old: &State, new: &State) {
        let (old, new) = (Self::of(key, old), Self::of(key, new));
        for (sum, (old, new)) in self.0.iter_mut().zip(old.0.iter().zip(new.0)) {
            *sum = sum.wrapping_sub(*old).wrapping_add(new);
        }
    }

    pub fn checksum(&self) -> Key {
        let mut hasher = blake3::Hasher::new();
        for word in self.0 {
            hasher.update(&word.to_le_bytes());
        }
        *hasher.finalize().as_bytes()
    }
}
