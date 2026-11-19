fn main() {
    // Windows: WinFsp is delay-loaded so FlowDrive starts even where it is not
    // installed (connecting then reports it). Without this the exe dies with
    // STATUS_DLL_NOT_FOUND at launch.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winfsp::build::winfsp_link_delayload();
    }
    tauri_build::build()
}
