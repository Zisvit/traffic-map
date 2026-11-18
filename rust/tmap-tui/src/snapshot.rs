//! Render a recording without a terminal and write the last frame.

use std::path::Path;

use tmap_core::Config;

/// Write the last frame of `frames` to `path`.
pub fn snapshot(cfg: &Config, path: &Path, frames: usize) -> Result<(), String> {
    todo!()
}
