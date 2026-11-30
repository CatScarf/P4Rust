//! Precompiled Perforce C ABI resources for aarch64-pc-windows-msvc.

/// The version of the supplied C ABI.
pub const ABI_VERSION: u32 = 7;

#[cfg(all(target_os = "windows", target_env = "msvc", target_arch = "aarch64"))]
include!("../native/bundle.rs");
