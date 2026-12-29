//! Paths in the JSON report: written as people write them, and never a reason to fail when a name is not valid text.
use crate::disk::plain;
use serde::Serializer;
use std::{borrow::Borrow, path::{Path, PathBuf}};

fn text(p: &Path) -> String {
    plain(p).to_string_lossy().into_owned()
}
pub fn path<S: Serializer>(p: &Path, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&text(p))
}
pub fn paths<S: Serializer>(all: &[PathBuf], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(all.iter().map(|p| text(p)))
}
pub fn named<S: Serializer>(all: &[(PathBuf, &'static str)], s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(all.iter().map(|x| (text(x.0.borrow()), x.1)))
}
