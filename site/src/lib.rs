//! The presentation website of FERRO, the Rust-native package manager, written in Rust
//! only with Paquets: the texts, routes and islands shared by the server and the
//! browser, the server (native) and the browser bundle (wasm32, the animations).

pub mod data;
pub mod i18n;
pub mod islands;
pub mod routes;

#[cfg(not(target_arch = "wasm32"))]
pub mod brand;
#[cfg(not(target_arch = "wasm32"))]
pub mod server;
#[cfg(not(target_arch = "wasm32"))]
pub mod style;
#[cfg(not(target_arch = "wasm32"))]
pub mod views;

#[cfg(target_arch = "wasm32")]
mod client;
