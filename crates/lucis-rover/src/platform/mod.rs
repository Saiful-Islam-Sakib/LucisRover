pub(crate) mod dirs;
pub(crate) mod everything;
pub(crate) mod keyhook;
pub(crate) mod media;
pub(crate) mod network;
pub(crate) mod process;
pub(crate) mod props;
pub(crate) mod recycle;
pub(crate) mod shellmenu;
pub(crate) mod system_info;
pub(crate) mod win;
pub(crate) mod winhelper;
pub(crate) mod winops;
pub(crate) mod winsearch;
pub(crate) mod winstorage;

#[cfg(test)]
pub(crate) fn require_live_test(variable: &str) {
    assert!(
        std::env::var_os(variable).as_deref() == Some(std::ffi::OsStr::new("1")),
        "This test changes shared Windows state. Explicitly authorize it with {variable}=1 \
         and select only the intended test with --exact --ignored."
    );
}
