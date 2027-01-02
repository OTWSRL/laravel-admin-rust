//! A small application that hosts the admin, for the browser tests. It has users, a session
//! guard and one page of its own, and no frontend.

mod admin;
mod app;
mod bookmarks;
mod console;
mod cupboard;
mod files;
mod floor_plan;
mod genres;
mod keys;
mod letterhead;
pub mod models;
mod notes;
mod outbox;
mod phone;
pub mod printing;
mod receipts;
mod reminders;
mod sharing;
mod shelves;
mod signatures;
mod signs;
mod sources;
mod tasks;
mod watchword;
mod weather;

pub use app::configure;
