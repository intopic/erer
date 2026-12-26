//! Compares two captures of the same Solana blocks and names the first place
//! where the account state differs: slot, transaction, accounts, fields.
//!
//! See DESIGN.md for what counts as a difference.

pub mod bhd;
pub mod compare;
pub mod lthash;
pub mod model;
pub mod report;
pub mod solcap;

use model::{Capture, Error};
use std::path::Path;

/// Loads a capture: a directory of bank hash details files, one bank hash
/// details file, or one solcap file. The format is detected from the content.
pub fn load(path: &Path) -> Result<Capture, Error> {
    let context = |e: Error| Error::new(format!("{}: {e}", path.display()));
    let io = |e: std::io::Error| Error::new(format!("{}: {e}", path.display()));
    if path.is_dir() {
        return bhd::load_dir(path).map_err(context);
    }
    let bytes = std::fs::read(path).map_err(io)?;
    if solcap::is_solcap(&bytes) {
        solcap::parse(&bytes).map_err(context)
    } else {
        bhd::parse(&bytes).map_err(context)
    }
}
