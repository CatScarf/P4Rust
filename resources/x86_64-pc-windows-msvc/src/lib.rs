//! Precompiled Perforce C ABI resources for x86_64-pc-windows-msvc.

/// The version of the supplied C ABI.
pub const ABI_VERSION: u32 = 7;

#[cfg(all(target_os = "windows", target_env = "msvc", target_arch = "x86_64"))]
include!("../native/bundle.rs");
