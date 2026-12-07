//! `hatvert-vmhost --vm-dir <dir>`: owns one Virtualization.framework VM and
//! its window. Reports progress to `<dir>/status.json` and its pid to
//! `<dir>/vm.pid`; exits when the VM stops or the user powers it off.

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("hatvert-vmhost only runs on macOS");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
mod config;

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = match args.as_slice() {
        [flag, dir] if flag == "--vm-dir" => std::path::PathBuf::from(dir),
        _ => {
            eprintln!("usage: hatvert-vmhost --vm-dir <dir>");
            std::process::exit(2);
        }
    };
    if let Err(message) = mac::run(&dir) {
        eprintln!("hatvert-vmhost: {message}");
        let _ = hatvert_core::store::write_status(
            &dir,
            &hatvert_core::store::HelperStatus::Failed { message },
        );
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::path::{Path, PathBuf};

    use block2::RcBlock;
    use hatvert_core::store::{self, HelperStatus};
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSAlert, NSAlertFirstButtonReturn, NSApplication, NSApplicationActivationPolicy,
        NSBackingStoreType, NSWindow, NSWindowDelegate, NSWindowStyleMask,
    };
    use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
    use objc2_virtualization::{
        VZVirtualMachine, VZVirtualMachineDelegate, VZVirtualMachineState, VZVirtualMachineView,
    };

    use crate::config;

    struct Ivars {
        dir: PathBuf,
        vm: Retained<VZVirtualMachine>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[name = "HatvertHostDelegate"]
        #[ivars = Ivars]
        struct HostDelegate;

        unsafe impl NSObjectProtocol for HostDelegate {}

        unsafe impl VZVirtualMachineDelegate for HostDelegate {
            #[unsafe(method(guestDidStopVirtualMachine:))]
            fn guest_did_stop(&self, _vm: &VZVirtualMachine) {
                std::process::exit(0);
            }

            #[unsafe(method(virtualMachine:didStopWithError:))]
            fn did_stop_with_error(&self, _vm: &VZVirtualMachine, error: &NSError) {
                let message = config::describe(error);
                let _ = store::write_status(&self.ivars().dir, &HelperStatus::Failed { message });
                std::process::exit(1);
            }
        }

        unsafe impl NSWindowDelegate for HostDelegate {
            // Closing the window powers the VM off, after asking.
            #[unsafe(method(windowShouldClose:))]
            fn window_should_close(&self, _window: &NSWindow) -> bool {
                let vm = &self.ivars().vm;
                if unsafe { vm.state() } != VZVirtualMachineState::Running {
                    std::process::exit(0);
                }
                let mtm = self.mtm();
                let alert = NSAlert::new(mtm);
                alert.setMessageText(&NSString::from_str("Power off this VM?"));
                alert.setInformativeText(&NSString::from_str(
                    "Anything not saved inside the VM will be lost.",
                ));
                alert.addButtonWithTitle(&NSString::from_str("Power Off"));
                alert.addButtonWithTitle(&NSString::from_str("Cancel"));
                if alert.runModal() == NSAlertFirstButtonReturn {
                    let done = RcBlock::new(|_err: *mut NSError| std::process::exit(0));
                    unsafe { vm.stopWithCompletionHandler(&done) };
                }
                false // the process exits once the VM is off
            }
        }
    );

    impl HostDelegate {
        fn new(mtm: MainThreadMarker, ivars: Ivars) -> Retained<Self> {
            let this = Self::alloc(mtm).set_ivars(ivars);
            unsafe { msg_send![super(this), init] }
        }
    }

    pub fn run(dir: &Path) -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("must run on the main thread")?;
        let stored = store::load(dir).map_err(|e| format!("can't load {}: {e}", dir.display()))?;
        store::write_pid(dir, std::process::id()).map_err(|e| e.to_string())?;
        store::write_status(dir, &HelperStatus::Starting).map_err(|e| e.to_string())?;

        let configuration = config::build(&stored)?;
        unsafe { configuration.validateWithError() }
            .map_err(|e| config::with_signing_hint(&config::describe(&e)))?;
        let vm = unsafe {
            VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &configuration)
        };

        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

        let delegate = HostDelegate::new(mtm, Ivars { dir: dir.to_owned(), vm: vm.clone() });
        unsafe { vm.setDelegate(Some(ProtocolObject::from_ref(&*delegate))) };

        let view = unsafe { VZVirtualMachineView::new(mtm) };
        unsafe {
            view.setVirtualMachine(Some(&vm));
            view.setCapturesSystemKeys(true);
        }
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(1280.0, 800.0)),
                NSWindowStyleMask::Titled
                    | NSWindowStyleMask::Closable
                    | NSWindowStyleMask::Miniaturizable
                    | NSWindowStyleMask::Resizable,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        window.setTitle(&NSString::from_str(&stored.spec.name));
        window.setContentView(Some(&view));
        window.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);

        let status_dir = dir.to_owned();
        let started = RcBlock::new(move |err: *mut NSError| {
            let status = match unsafe { err.as_ref() } {
                None => HelperStatus::Running,
                Some(e) => HelperStatus::Failed { message: config::describe(e) },
            };
            let failed = matches!(status, HelperStatus::Failed { .. });
            let _ = store::write_status(&status_dir, &status);
            if failed {
                std::process::exit(1);
            }
        });
        unsafe { vm.startWithCompletionHandler(&started) };

        app.run();
        drop(delegate); // keep the delegate alive for the life of the run loop
        Ok(())
    }
}
