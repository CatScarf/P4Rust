use crate::control::Control;
use crate::error::{Result, ResultExt, ensure};
use crate::ffi;
use crate::{Command, capture::Capture};
use std::ffi::{CString, c_char, c_void};

pub(crate) struct Native {
    session: Option<*mut c_void>,
    api: Option<&'static ffi::Api>,
}

impl Native {
    // Execute one command through the existing isolated native ABI.
    pub(crate) fn isolated() -> Self {
        Self {
            session: None,
            api: None,
        }
    }

    // Allocate persistent native state lazily on its owning command thread.
    pub(crate) fn reusable() -> Self {
        Self {
            session: Some(std::ptr::null_mut()),
            api: None,
        }
    }

    // Encode NUL-terminated strings while preserving contextual validation errors.
    fn string(value: &str) -> Result<CString> {
        CString::new(value).context("Failed to encode native argument: embedded NUL")
    }

    // Invoke the native ABI while delivering events directly to the bounded stream.
    pub(crate) fn execute(
        &mut self,
        command: &Command,
        control: &Control,
        capture: &Capture,
    ) -> Result<crate::CommandStatus> {
        let config = &command.config;
        let args: Vec<&str> = command.arguments.iter().map(String::as_str).collect();
        let reconcile = command.reconcile.as_ref();
        #[cfg(feature = "reconcile-trace")]
        let _trace_attachment =
            crate::ReconcileTrace::attach(reconcile.and_then(|handler| handler.trace()))
                .context("Failed to attach native command trace")?;
        reconcile_span!("command");
        let api = ffi::api().context("Failed to initialize native command bridge")?;
        self.api = Some(api);
        // This version query has no pointer arguments or runtime side effects.
        ensure!(
            unsafe { (api.p4rust_abi_version)() } == ffi::ABI_VERSION,
            "Failed to validate native ABI version"
        );
        let values: Vec<CString> = [
            &config.port[..],
            &config.user,
            &config.client,
            &config.cwd,
            &config.charset,
            &command.form,
            &config.password,
            &config.ignore_file,
        ]
        .into_iter()
        .map(Self::string)
        .collect::<Result<_>>()
        .context("Failed to encode native connection settings")?;
        let flags = u32::from(config.tagged) | (command.local_operation << 1);
        let options = Self::options(&values, flags);
        let command = Self::string(&command.name).context("Failed to encode native command")?;
        let runtime = reconcile
            .map(|handler| {
                crate::reconcile::runtime::Runtime::new(
                    std::sync::Arc::clone(handler),
                    control.clone(),
                    config,
                    &args,
                )
            })
            .transpose()
            .context("Failed to initialize reconcile scheduler")?;
        let moves = reconcile
            .map(|handler| handler.workers(crate::ReconcileKind::Move))
            .unwrap_or(1) as u32;
        let result = self.invoke(
            &options,
            &command,
            &args,
            control,
            capture,
            runtime.as_ref().map(|runtime| (runtime, moves)),
        );
        if let Some(runtime) = &runtime {
            runtime
                .finish()
                .context("Failed to finish reconcile scheduler")?;
        }
        {
            reconcile_span!("runtime_release");
            drop(runtime);
        }
        result.context("Failed to invoke native command")
    }

    // Build borrowed connection settings and command-local operation flags.
    fn options(values: &[CString], flags: u32) -> ffi::Options {
        ffi::Options {
            abi_version: ffi::ABI_VERSION,
            port: values[0].as_ptr(),
            user: values[1].as_ptr(),
            client: values[2].as_ptr(),
            cwd: values[3].as_ptr(),
            charset: values[4].as_ptr(),
            input: values[5].as_ptr(),
            password: values[6].as_ptr(),
            ignore_file: values[7].as_ptr(),
            flags,
        }
    }

    // Keep every borrowed buffer and callback context alive until all SDK workers finish.
    fn invoke(
        &mut self,
        options: &ffi::Options,
        command: &CString,
        args: &[&str],
        control: &Control,
        capture: &Capture,
        reconcile: Option<(&crate::reconcile::runtime::Runtime, u32)>,
    ) -> Result<crate::CommandStatus> {
        let strings: Vec<CString> = args
            .iter()
            .map(|arg| Self::string(arg))
            .collect::<Result<_>>()
            .context("Failed to encode native command arguments")?;
        let pointers: Vec<*const c_char> = strings.iter().map(|arg| arg.as_ptr()).collect();
        let count = i32::try_from(pointers.len()).context("Failed to encode argument count")?;
        let api = self
            .api
            .context("Failed to find initialized native command bridge")?;
        // The owned worker outlives the synchronous native call and every parallel callback.
        reconcile_span!("native_session");
        let status = unsafe {
            if let Some(session) = &mut self.session {
                let (callback, scheduler, moves) = match reconcile {
                    Some((runtime, moves)) => (
                        Some(crate::reconcile::runtime::Runtime::callback as ffi::Reconcile),
                        std::ptr::from_ref(runtime).cast_mut().cast::<c_void>(),
                        moves,
                    ),
                    None => (None, std::ptr::null_mut(), 1),
                };
                (api.p4rust_session_execute_v7)(
                    session,
                    options,
                    command.as_ptr(),
                    count,
                    pointers.as_ptr(),
                    Capture::callback,
                    std::ptr::from_ref(capture).cast_mut().cast::<c_void>(),
                    Some(Control::alive as ffi::Alive),
                    std::ptr::from_ref(control).cast_mut().cast::<c_void>(),
                    callback,
                    scheduler,
                    moves,
                )
            } else if let Some((runtime, moves)) = reconcile {
                (api.p4rust_execute_reconcile_v3)(
                    options,
                    command.as_ptr(),
                    count,
                    pointers.as_ptr(),
                    Capture::callback,
                    std::ptr::from_ref(capture).cast_mut().cast::<c_void>(),
                    Some(Control::alive as ffi::Alive),
                    std::ptr::from_ref(control).cast_mut().cast::<c_void>(),
                    crate::reconcile::runtime::Runtime::callback,
                    std::ptr::from_ref(runtime).cast_mut().cast::<c_void>(),
                    moves,
                )
            } else {
                (api.p4rust_execute_controlled_v1)(
                    options,
                    command.as_ptr(),
                    count,
                    pointers.as_ptr(),
                    Capture::callback,
                    std::ptr::from_ref(capture).cast_mut().cast::<c_void>(),
                    Some(Control::alive as ffi::Alive),
                    std::ptr::from_ref(control).cast_mut().cast::<c_void>(),
                )
            }
        };
        capture
            .finish(status)
            .context("Failed to collect native P4 output")
    }
}

impl Drop for Native {
    // Finalize persistent SDK state on the thread that created it.
    fn drop(&mut self) {
        if let (Some(session), Some(api)) = (self.session.take(), self.api) {
            // The handle never leaves its dedicated SDK owner thread.
            unsafe { (api.p4rust_session_close_v7)(session) };
        }
    }
}
