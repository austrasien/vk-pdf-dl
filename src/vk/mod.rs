mod client;
mod embedded_api;
mod parse_search;
mod parse_topic;
mod web_search;

pub use client::{
    fetch_search, fetch_topic, BoardScanResume, SearchEngine, SearchOutcome, SearchProgress,
};
pub use parse_search::parse_search;
pub use parse_topic::parse_topic;
