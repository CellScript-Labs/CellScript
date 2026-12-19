//! Location of the independent NovaSeal checkout used by integration evidence.
use std::path::{Path, PathBuf};

use anyhow::Result;

pub(crate) const EVIDENCE_PREFIX: &str = "proposals/novaseal/";

pub(crate) fn root(cellscript_root: &Path) -> PathBuf {
    if let Some(path) = std::env::var_os("CELLSCRIPT_NOVASEAL_ROOT").filter(|path| !path.is_empty()) {
        return PathBuf::from(path);
    }
    // The release tools read the original evidence layout in their isolated checkout.
    let release_checkout = cellscript_root.join("proposals/novaseal");
    if release_checkout.join(".git").exists() {
        return release_checkout;
    }
    cellscript_root.join("../NovaSeal")
}

/// Resolves the checkout and confirms that it is the clean revision pinned by
/// `scripts/novaseal_pin.json`.
pub(crate) fn verified_root(cellscript_root: &Path) -> Result<PathBuf> {
    let checkout = root(cellscript_root);
    crate::novaseal_pin::verify(cellscript_root, &checkout)?;
    Ok(checkout)
}
