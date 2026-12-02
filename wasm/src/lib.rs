//! WebAssembly bindings for the Toloo protocol core.
//!
//! Everything protocol-level lives in `toloo-core`, which is the same crate
//! the native runtime uses. This crate exposes a JSON contract plus byte-array
//! blob helpers to JavaScript through a thin `wasm-bindgen` layer.

pub mod contract;

#[cfg(target_arch = "wasm32")]
mod bindings;

#[cfg(target_arch = "wasm32")]
pub use bindings::*;
