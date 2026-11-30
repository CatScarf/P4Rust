use super::{Api, resources};
use crate::{Result, ResultExt, error::ensure};
use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library,
};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::{Mutex, OnceLock},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, INVALID_HANDLE_VALUE},
    System::ApplicationInstallationAndServicing::{
        ACTCTXW, ActivateActCtx, CreateActCtxW, DeactivateActCtx, ReleaseActCtx,
    },
};

// Resolve the embedded bridge once, retrying extraction or loading failures.
pub(crate) fn api() -> Result<&'static Api> {
    static LOADED: OnceLock<(Library, Api)> = OnceLock::new();
    static INITIALIZE: Mutex<()> = Mutex::new(());
    if let Some((_, api)) = LOADED.get() {
        return Ok(api);
    }
    let _initializing = INITIALIZE.lock().map_err(|error| {
        crate::Error::new(format!("Failed to lock native initialization: {error}"))
    })?;
    if LOADED.get().is_none() {
        let library = Bundle::load().context("Failed to initialize embedded native bundle")?;
        let api = Api::load(&library).context("Failed to resolve native bridge exports")?;
        ensure!(
            LOADED.set((library, api)).is_ok(),
            "Failed to store native bridge"
        );
    }
    LOADED
        .get()
        .map(|(_, api)| api)
        .context("Failed to find the loaded native bridge")
}

struct Bundle;

impl Bundle {
    // Install verified bundle files in a versioned per-user cache and load by absolute path.
    fn load() -> Result<Library> {
        let directory =
            std::env::var_os("LOCALAPPDATA").context("Failed to locate local application data")?;
        let directory = Path::new(&directory)
            .join("P4Rust")
            .join(resources::BUNDLE_ID);
        ensure!(
            directory.is_absolute(),
            "Failed to locate an absolute native cache path"
        );
        fs::create_dir_all(&directory).context("Failed to create native cache directory")?;
        for (name, bytes) in resources::BUNDLE_FILES {
            Self::install(&directory, name, bytes)
                .with_context(|| format!("Failed to prepare native bundle file {name}"))?;
        }
        Activation::load(&directory).context("Failed to load the embedded native bridge")
    }

    // Publish a complete file atomically and verify bytes even when another process wins.
    fn install(directory: &Path, name: &str, bytes: &[u8]) -> Result<()> {
        let path = directory.join(name);
        if !path
            .try_exists()
            .context("Failed to check for cached DLL")?
        {
            let mut temporary =
                tempfile::NamedTempFile::new_in(directory).context("Failed to stage cached DLL")?;
            temporary
                .write_all(bytes)
                .context("Failed to write cached DLL")?;
            match temporary.persist_noclobber(&path) {
                Ok(_) => (),
                Err(error) if error.error.kind() == ErrorKind::AlreadyExists => (),
                Err(error) => return Err(error).context("Failed to publish cached DLL"),
            }
        }
        ensure!(
            fs::read(&path).context("Failed to read cached DLL")? == bytes,
            "Failed to verify cached DLL contents at {}",
            path.display()
        );
        Ok(())
    }
}

struct Activation(HANDLE);

impl Activation {
    // Redirect VC imports only while the current thread loads the private bridge.
    fn load(directory: &Path) -> Result<Library> {
        let manifest: Vec<u16> = directory
            .join("bridge.manifest")
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        let settings = ACTCTXW {
            cbSize: size_of::<ACTCTXW>() as u32,
            lpSource: manifest.as_ptr(),
            ..ACTCTXW::default()
        };
        // Windows reads the settings and the manifest path synchronously.
        let handle = unsafe { CreateActCtxW(&settings) };
        if handle == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error())
                .context("Failed to create native activation context");
        }
        let context = Self(handle);
        let mut cookie = 0;
        if unsafe { ActivateActCtx(context.0, &mut cookie) } == 0 {
            return Err(std::io::Error::last_os_error())
                .context("Failed to activate private VC assembly");
        }
        // Windows resolves the bridge's imports while the private assembly is active.
        let library = unsafe {
            Library::load_with_flags(
                directory.join("p4rust-bridge.dll"),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if unsafe { DeactivateActCtx(0, cookie) } == 0 {
            return Err(std::io::Error::last_os_error())
                .context("Failed to deactivate private VC assembly");
        }
        library.context("Failed to load bridge through private VC assembly")
    }
}

impl Drop for Activation {
    // Release the activation context after the loader has resolved the bridge imports.
    fn drop(&mut self) {
        // This is the reference returned by CreateActCtxW.
        unsafe { ReleaseActCtx(self.0) };
    }
}
