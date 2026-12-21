//! A small application that hosts the admin, for the browser tests. It has users, a session
//! guard and one page of its own, and no frontend.

mod admin;
mod app;
mod console;
pub mod models;

pub use app::configure;
