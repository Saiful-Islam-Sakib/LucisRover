pub(crate) mod bookmarks;
pub(crate) mod config;
pub(crate) mod json;
pub(crate) mod session;
pub(crate) mod settings;
pub(crate) mod tags;

#[cfg(all(test, windows))]
mod tests;
