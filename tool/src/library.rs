//! What `archive.rs` returns, as in Trophy Loader.

use std::sync::Arc;

use crate::manifest::Manifest;

#[allow(dead_code)]
pub struct ModInfo {
    pub name: String,
    pub size: u64,
    pub files: Vec<String>,
    pub file_count: usize,
    pub digest: u32,
    pub manifest: Option<Arc<Manifest>>,
}
