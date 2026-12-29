//! Saved chat data shared by the GTK client and the private worker.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: i64,
    pub last: i64,
    pub matched: Option<i64>,
    pub excerpt: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Source {
    pub path: String,
    pub stamp: String,
    pub image: bool,
    pub part: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub excerpt: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Turn {
    #[serde(default)]
    pub has_older: bool,
    pub id: i64,
    pub question: String,
    pub answer: String,
    pub sources: Vec<Source>,
}
pub const PAGE: usize = 20;
pub const CHATS: usize = 30;
pub fn title(text: &str) -> String {
    text.trim_start_matches(crate::visual::PREFIX)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(72)
        .collect()
}
