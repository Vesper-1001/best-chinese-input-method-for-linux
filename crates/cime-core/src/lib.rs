//! CIME core: a small, fast, dependency-free Pinyin engine.
//!
//! The core is UI-agnostic. [`Engine`] turns a normalized Pinyin buffer into
//! ranked Chinese candidates. Frontends (the CLI, the IBus engine, and future
//! Fcitx5 / Wayland adapters) own the actual UI.

mod dict;
mod double_pinyin;
mod engine;
mod fuzzy;
mod paths;
mod pinyin;
mod user;

pub use dict::{DictError, Dictionary, Entry};
pub use double_pinyin::DoublePinyinScheme;
pub use engine::{Candidate, DEFAULT_PAGE_SIZE, Engine, MAX_CANDIDATES, Selection};
pub use paths::{default_dict_candidates, default_user_path};
pub use pinyin::normalize_input;
pub use user::UserModel;
