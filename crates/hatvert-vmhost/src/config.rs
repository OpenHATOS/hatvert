//! Builds the Virtualization.framework configuration for a stored VM.

use std::path::Path;

use hatvert_core::store::StoredVm;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_foundation::{NSArray, NSData, NSError, NSString, NSURL};
use objc2_virtualization::{
    VZDiskImageStorageDeviceAttachment, VZEFIBootLoader, VZEFIVariableStore,
    VZEFIVariableStoreInitializationOptions, VZGenericMachineIdentifier,
    VZGenericPlatformConfiguration, VZNATNetworkDeviceAttachment, VZUSBKeyboardConfiguration,
    VZUSBMassStorageDeviceConfiguration, VZUSBScreenCoordinatePointingDeviceConfiguration,
    VZVirtioBlockDeviceConfiguration, VZVirtioEntropyDeviceConfiguration,
    VZVirtioGraphicsDeviceConfiguration, VZVirtioGraphicsScanoutConfiguration,
    VZVirtioNetworkDeviceConfiguration, VZVirtioTraditionalMemoryBalloonDeviceConfiguration,
    VZVirtualMachineConfiguration,
};

const DISPLAY_WIDTH: isize = 1920;
const DISPLAY_HEIGHT: isize = 1200;

/// Build (but don't validate) the configuration: EFI boot, the ISO as a
/// read-only USB drive, the disk as virtio block, a virtio GPU, USB keyboard
/// and pointer, NAT networking, entropy and a memory balloon. Creates
/// `machine-id` and `efi-vars` on first use and reuses them afterwards.
pub fn build(vm: &StoredVm) -> Result<Retained<VZVirtualMachineConfiguration>, String> {
    let spec = &vm.spec;
    let config = unsafe { VZVirtualMachineConfiguration::new() };
    unsafe {
        config.setCPUCount(spec.cpus as usize);
        config.setMemorySize(spec.memory_mib * 1024 * 1024);

        let platform = VZGenericPlatformConfiguration::new();
        let identifier = machine_identifier(&vm.machine_id_path())?;
        platform.setMachineIdentifier(&identifier);
        config.setPlatform(&platform);

        let boot = VZEFIBootLoader::new();
        let store = variable_store(&vm.efi_vars_path())?;
        boot.setVariableStore(Some(&store));
        config.setBootLoader(Some(&boot));

        let mut storage = Vec::new();
        if let Some(iso) = &spec.cdrom {
            if !Path::new(iso).exists() {
                return Err(format!("installer image not found: {iso}"));
            }
            let attachment = disk_attachment(Path::new(iso), true)?;
            storage.push(Retained::into_super(
                VZUSBMassStorageDeviceConfiguration::initWithAttachment(
                    VZUSBMassStorageDeviceConfiguration::alloc(),
                    &attachment,
                ),
            ));
        }
        let attachment = disk_attachment(Path::new(&spec.disk), false)?;
        storage.push(Retained::into_super(
            VZVirtioBlockDeviceConfiguration::initWithAttachment(
                VZVirtioBlockDeviceConfiguration::alloc(),
                &attachment,
            ),
        ));
        config.setStorageDevices(&NSArray::from_retained_slice(&storage));

        let scanout = VZVirtioGraphicsScanoutConfiguration::initWithWidthInPixels_heightInPixels(
            VZVirtioGraphicsScanoutConfiguration::alloc(),
            DISPLAY_WIDTH,
            DISPLAY_HEIGHT,
        );
        let gpu = VZVirtioGraphicsDeviceConfiguration::new();
        gpu.setScanouts(&NSArray::from_retained_slice(&[scanout]));
        config.setGraphicsDevices(&NSArray::from_retained_slice(&[Retained::into_super(gpu)]));
        config.setKeyboards(&NSArray::from_retained_slice(&[Retained::into_super(
            VZUSBKeyboardConfiguration::new(),
        )]));
        config.setPointingDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZUSBScreenCoordinatePointingDeviceConfiguration::new(),
        )]));

        let nic = VZVirtioNetworkDeviceConfiguration::new();
        nic.setAttachment(Some(&VZNATNetworkDeviceAttachment::new()));
        config.setNetworkDevices(&NSArray::from_retained_slice(&[Retained::into_super(nic)]));
        config.setEntropyDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZVirtioEntropyDeviceConfiguration::new(),
        )]));
        config.setMemoryBalloonDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZVirtioTraditionalMemoryBalloonDeviceConfiguration::new(),
        )]));
    }
    Ok(config)
}

fn file_url(path: &Path) -> Result<Retained<NSURL>, String> {
    let path = path.to_str().ok_or_else(|| format!("bad path: {}", path.display()))?;
    Ok(NSURL::fileURLWithPath(&NSString::from_str(path)))
}

fn disk_attachment(
    path: &Path,
    read_only: bool,
) -> Result<Retained<VZDiskImageStorageDeviceAttachment>, String> {
    let url = file_url(path)?;
    unsafe {
        VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &url,
            read_only,
        )
    }
    .map_err(|e| format!("can't attach {}: {}", path.display(), describe(&e)))
}

/// The machine identifier is generated once and saved, so the guest keeps its
/// identity across boots.
fn machine_identifier(path: &Path) -> Result<Retained<VZGenericMachineIdentifier>, String> {
    if let Ok(bytes) = std::fs::read(path) {
        let data = NSData::with_bytes(&bytes);
        return unsafe {
            VZGenericMachineIdentifier::initWithDataRepresentation(
                VZGenericMachineIdentifier::alloc(),
                &data,
            )
        }
        .ok_or_else(|| format!("{} is not a valid machine identifier", path.display()));
    }
    let id = unsafe { VZGenericMachineIdentifier::new() };
    let data = unsafe { id.dataRepresentation() };
    std::fs::write(path, data.to_vec()).map_err(|e| format!("can't write {}: {e}", path.display()))?;
    Ok(id)
}

fn variable_store(path: &Path) -> Result<Retained<VZEFIVariableStore>, String> {
    let url = file_url(path)?;
    if path.exists() {
        return Ok(unsafe { VZEFIVariableStore::initWithURL(VZEFIVariableStore::alloc(), &url) });
    }
    unsafe {
        VZEFIVariableStore::initCreatingVariableStoreAtURL_options_error(
            VZEFIVariableStore::alloc(),
            &url,
            VZEFIVariableStoreInitializationOptions::empty(),
        )
    }
    .map_err(|e| format!("can't create {}: {}", path.display(), describe(&e)))
}

pub fn describe(e: &NSError) -> String {
    e.localizedDescription().to_string()
}

/// Validation fails for an unsigned helper with only Apple's wording, which
/// doesn't say what to do. Point at the signing step.
pub fn with_signing_hint(message: &str) -> String {
    format!(
        "{message}. If the helper isn't signed with the com.apple.security.virtualization \
         entitlement, run contrib/macos/sign.sh on it (see docs/mac.md)"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use hatvert_core::store;

    /// A stored VM backed by a temp dir, with a 1 MiB stand-in for the ISO.
    fn stored() -> (tempfile::TempDir, store::StoredVm) {
        let root = tempfile::tempdir().unwrap();
        let iso = root.path().join("dummy.iso");
        std::fs::write(&iso, vec![0u8; 1 << 20]).unwrap();
        let vm = store::create(root.path(), "fedora", 1, 4, 8192, &iso).unwrap();
        (root, vm)
    }

    #[test]
    fn validation_failure_points_at_the_signing_step() {
        let msg = with_signing_hint("The virtual machine configuration is invalid");
        assert!(msg.starts_with("The virtual machine configuration is invalid"));
        assert!(msg.contains("contrib/macos/sign.sh"), "{msg}");
    }

    // Validation (`validateWithError`) needs the virtualization entitlement, so
    // it is checked by running the signed helper; here we check what we built.
    #[test]
    fn configuration_matches_the_spec() {
        let (_root, vm) = stored();
        let config = build(&vm).unwrap();
        unsafe {
            assert_eq!(config.CPUCount(), 4);
            assert_eq!(config.memorySize(), 8192 * 1024 * 1024);
            assert!(config.bootLoader().is_some());
            assert_eq!(config.storageDevices().count(), 2, "ISO + disk");
            assert_eq!(config.graphicsDevices().count(), 1);
            assert_eq!(config.keyboards().count(), 1);
            assert_eq!(config.pointingDevices().count(), 1);
            assert_eq!(config.networkDevices().count(), 1);
            assert_eq!(config.entropyDevices().count(), 1);
        }
    }

    #[test]
    fn machine_id_and_efi_vars_are_created_once_and_reused() {
        let (_root, vm) = stored();
        build(&vm).unwrap();
        let id = std::fs::read(vm.machine_id_path()).unwrap();
        assert!(!id.is_empty());
        assert!(vm.efi_vars_path().exists());
        let vars = std::fs::metadata(vm.efi_vars_path()).unwrap().len();

        build(&vm).unwrap();
        assert_eq!(std::fs::read(vm.machine_id_path()).unwrap(), id);
        assert_eq!(std::fs::metadata(vm.efi_vars_path()).unwrap().len(), vars);
    }

    #[test]
    fn missing_iso_is_an_error_naming_the_file() {
        let (_root, mut vm) = stored();
        vm.spec.cdrom = Some("/no/such/installer.iso".to_owned());
        let err = build(&vm).unwrap_err();
        assert!(err.contains("installer.iso"), "{err}");
    }
}
