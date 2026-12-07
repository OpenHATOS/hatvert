//! `hatvert-vmhost`: owns one Virtualization.framework VM and its window.
//! (Task 1 spike: hardcoded VM, boots to the EFI boot manager.)

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("hatvert-vmhost only runs on macOS");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn main() {
    if let Err(message) = mac::run() {
        eprintln!("hatvert-vmhost: {message}");
        std::process::exit(1);
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::{AnyThread, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSArray, NSError, NSPoint, NSRect, NSSize, NSString, NSURL};
    use objc2_virtualization::{
        VZEFIBootLoader, VZEFIVariableStore, VZEFIVariableStoreInitializationOptions,
        VZUSBKeyboardConfiguration, VZUSBScreenCoordinatePointingDeviceConfiguration,
        VZVirtioGraphicsDeviceConfiguration, VZVirtioGraphicsScanoutConfiguration,
        VZVirtualMachine, VZVirtualMachineConfiguration, VZVirtualMachineView,
    };

    pub fn run() -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("must run on the main thread")?;
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);

        let dir = std::env::temp_dir().join(format!("hatvert-spike-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let vars = NSURL::fileURLWithPath(&NSString::from_str(
            dir.join("efi-vars").to_str().ok_or("bad temp path")?,
        ));

        let config = unsafe { VZVirtualMachineConfiguration::new() };
        unsafe {
            config.setCPUCount(2);
            config.setMemorySize(2 * 1024 * 1024 * 1024);

            let store = VZEFIVariableStore::initCreatingVariableStoreAtURL_options_error(
                VZEFIVariableStore::alloc(),
                &vars,
                VZEFIVariableStoreInitializationOptions::AllowOverwrite,
            )
            .map_err(describe)?;
            let boot = VZEFIBootLoader::new();
            boot.setVariableStore(Some(&store));
            config.setBootLoader(Some(&boot));

            let scanout = VZVirtioGraphicsScanoutConfiguration::initWithWidthInPixels_heightInPixels(
                VZVirtioGraphicsScanoutConfiguration::alloc(),
                1920,
                1200,
            );
            let gpu = VZVirtioGraphicsDeviceConfiguration::new();
            gpu.setScanouts(&NSArray::from_retained_slice(&[scanout]));
            config.setGraphicsDevices(&NSArray::from_retained_slice(&[
                Retained::into_super(gpu),
            ]));
            config.setKeyboards(&NSArray::from_retained_slice(&[Retained::into_super(
                VZUSBKeyboardConfiguration::new(),
            )]));
            config.setPointingDevices(&NSArray::from_retained_slice(&[Retained::into_super(
                VZUSBScreenCoordinatePointingDeviceConfiguration::new(),
            )]));

            config.validateWithError().map_err(describe)?;
        }

        let vm = unsafe {
            VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &config)
        };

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
        window.setTitle(&NSString::from_str("hatvert spike"));
        window.setContentView(Some(&view));
        window.makeKeyAndOrderFront(None);
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);

        let handler = RcBlock::new(|err: *mut NSError| {
            if err.is_null() {
                eprintln!("vm started");
            } else {
                eprintln!("vm failed to start: {}", describe(unsafe {
                    Retained::retain(err).expect("non-null")
                }));
                std::process::exit(1);
            }
        });
        unsafe { vm.startWithCompletionHandler(&handler) };

        app.run();
        Ok(())
    }

    fn describe(e: Retained<NSError>) -> String {
        e.localizedDescription().to_string()
    }
}
