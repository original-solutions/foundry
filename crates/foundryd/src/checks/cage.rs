use std::ffi::OsString;
use std::path::Path;

pub(super) const FOLDER: &str = "/check";
pub(super) const CHECKOUT: &str = "/checkout";
pub(super) const DIFF: &str = "/diff";

pub(super) struct Cage<'a> {
    pub folder: &'a Path,
    pub checkout: &'a Path,
    pub diff: &'a Path,
    pub starter: &'a Path,
    pub proxy: Option<&'a Path>,
    pub run: &'a [String],
}

pub(super) fn arguments(_cage: &Cage<'_>, _root: &Path) -> Vec<OsString> {
    Vec::new()
}
