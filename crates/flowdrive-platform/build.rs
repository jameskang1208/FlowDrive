fn main() {
    // Tests and examples of this crate link WinFsp too: delay-load it so they
    // start on machines without WinFsp (the mount then reports a clear error).
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winfsp::build::winfsp_link_delayload();
    }
}
