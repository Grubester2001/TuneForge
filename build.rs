//! Build script: runs at compile time, before `src/main.rs` is compiled.
//!
//! Its only job is to embed Windows *resources* into the `.exe`:
//!
//! * the **icon** (`assets/icon.ico`) that Explorer, the taskbar, Alt+Tab
//!   and desktop shortcuts show for the file;
//! * **version info** (the "Details" tab of the file's Properties dialog).
//!
//! This is separate from the window icon set in src/window.rs. That one is
//! applied at runtime to the open window; this one belongs to the file itself.
//!
//! `assets/icon.ico` holds the original app's artwork (from
//! `app.asar.unpacked/assets/generated/icons/png/`) at 16, 24, 32, 48, 64, 128
//! and 256 px, so Windows always has a sharp image for each size instead of
//! shrinking one large image.
//!
//! `winresource` compiles the resources with `rc.exe` from the Windows SDK
//! (installed with Visual Studio Build Tools), which the MSVC Rust toolchain
//! already requires.

fn main() {
    // Rebuild when the icon changes (by default build scripts re-run on any file change).
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    // Check the *target* OS, not the OS we compile on, so cross-compiling
    // to Linux does not try to embed Windows resources.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        // Shown in the file's Properties > Details tab and in Task Manager.
        .set("FileDescription", "YouTube Music")
        .set("ProductName", "perry")
        .set("OriginalFilename", "perry.exe");
    // A broken resource should fail the build loudly rather than silently
    // produce an exe without an icon.
    res.compile()
        .expect("failed to embed Windows resources (icon / version info)");
}
