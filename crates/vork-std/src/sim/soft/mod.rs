//! Rest geometry and material assembly for deformable particles.
mod binding;
mod build;
pub mod cook;
pub mod material;
pub mod rest;
mod sampling;
mod source;
pub(super) use build::expand;
