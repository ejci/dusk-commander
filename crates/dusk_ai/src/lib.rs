//! AI-era workflows (SPEC §2.6): the token counter, Copy as LLM Context (packer and secret
//! guard).

pub mod inspector;
pub mod pack;
pub mod prefs;
pub mod recipes;
pub mod secrets;
pub mod tokens;

pub use tokens::{Target, TokenEstimate, TokenLimits, count_tokens, estimate};
