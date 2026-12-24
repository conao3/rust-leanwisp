//! The Lean version pinned by the project of an input.

use crate::error::{Error, supported_toolchain};
use crate::policy;
use std::path::Path;

/// Reject a project whose nearest `lean-toolchain` pins another Lean version.
/// Setting `LEAN_SYSROOT` selects the toolchain explicitly and skips the check.
pub(crate) fn check(project: Option<&Path>) -> Result<(), Error> {
    let overridden = std::env::var_os("LEAN_SYSROOT").is_some_and(|root| !root.is_empty());
    check_with(project, overridden)
}

pub(crate) fn check_with(project: Option<&Path>, overridden: bool) -> Result<(), Error> {
    let Some(project) = project.and_then(|dir| std::path::absolute(dir).ok()) else {
        return Ok(());
    };
    let Some((file, text)) = project.ancestors().find_map(|dir| {
        let file = dir.join("lean-toolchain");
        let text = std::fs::read_to_string(&file).ok()?;
        Some((file, text))
    }) else {
        return Ok(());
    };
    if policy::toolchain_accepted(&text, supported_toolchain(), overridden) {
        return Ok(());
    }
    Err(Error::Toolchain {
        file,
        pinned: text.trim().to_owned(),
    })
}
