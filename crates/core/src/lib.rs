//! PawMD's document engine, free of any UI: the block model, DocxXML
//! reading and writing, the editing core with undo, the library on disk,
//! and Markdown / HTML import plus Markdown export.

// std calls that panic in a browser (clippy.toml); natively web_time is std, so only here.
#![cfg_attr(target_family = "wasm", deny(clippy::disallowed_methods))]

pub mod app_url;
pub mod attachment_text;
pub mod block_ref;
pub mod board;
pub mod changes;
pub mod clip_html;
pub mod data_images;
pub mod diff;
pub mod doc_stats;
pub mod drop_later;
pub mod docxml;
pub mod editor;
pub mod emoji;
pub mod file_ids;
pub mod find;
#[cfg(test)]
mod format_fuzz_tests;
pub mod guides;
pub mod html_embed;
pub mod journal;
pub mod portable;
pub mod lang;
pub mod markdown;
pub mod model;
pub mod natural;
pub mod palette;
pub mod paths;
pub mod pins;
pub mod paste;
pub mod shown;
pub mod siyuan;
pub mod slides;
pub mod spacing;
pub mod spell;
pub mod stickies;
pub mod store;
pub mod table;
pub mod tasks;
pub mod templates;
pub mod time;
pub mod versions;
pub mod vfs;
pub mod whiteboard;
pub mod top_folders;

pub mod tags;
