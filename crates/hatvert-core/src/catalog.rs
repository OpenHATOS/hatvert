//! The list of operating systems hatvert can install.

use serde::{Deserialize, Serialize};

use crate::model::Arch;

/// Where an installer image and its checksum file live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageSource {
    pub iso_url: String,
    pub checksum_url: String,
    pub filename: String,
}

/// One installable operating system.
#[derive(Debug, Clone, Copy)]
pub struct OsImage {
    pub id: &'static str,
    pub name: &'static str,
    pub version: &'static str,
    pub arch: Arch,
    pub filename: &'static str,
    base_url: &'static str,
    checksum_filename: &'static str,
}

impl OsImage {
    pub fn source(&self) -> ImageSource {
        ImageSource {
            iso_url: format!("{}{}", self.base_url, self.filename),
            checksum_url: format!("{}{}", self.base_url, self.checksum_filename),
            filename: self.filename.to_owned(),
        }
    }
}

/// Wire form of an [`OsImage`], sent to clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageInfo {
    pub id: String,
    pub name: String,
    pub version: String,
}

impl std::fmt::Display for ImageInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.name, self.version)
    }
}

impl From<&OsImage> for ImageInfo {
    fn from(image: &OsImage) -> Self {
        Self {
            id: image.id.to_owned(),
            name: image.name.to_owned(),
            version: image.version.to_owned(),
        }
    }
}

// The release is pinned; moving to a newer Fedora is an edit here.
const CATALOG: &[OsImage] = &[OsImage {
    id: "fedora-workstation",
    name: "Fedora Workstation",
    version: "45",
    arch: Arch::Aarch64,
    filename: "Fedora-Workstation-Live-45-1.4.aarch64.iso",
    base_url: "https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Workstation/aarch64/iso/",
    checksum_filename: "Fedora-Workstation-45-1.4-aarch64-CHECKSUM",
}];

pub fn all() -> &'static [OsImage] {
    CATALOG
}

pub fn find(id: &str) -> Option<&'static OsImage> {
    CATALOG.iter().find(|image| image.id == id)
}

/// Pull the SHA-256 for `filename` out of a CHECKSUM file. Reads the BSD-style
/// line `SHA256 (<file>) = <hex>` and ignores any PGP armor around it.
pub fn parse_checksum(text: &str, filename: &str) -> Option<String> {
    let prefix = format!("SHA256 ({filename}) = ");
    text.lines().find_map(|line| {
        let hex = line.trim().strip_prefix(&prefix)?;
        (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hex.to_ascii_lowercase())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIGNED: &str = "\
-----BEGIN PGP SIGNED MESSAGE-----
Hash: SHA256

# Fedora-Workstation-Live-45-1.4.aarch64.iso: 2987100160 bytes
SHA256 (Fedora-Workstation-Live-45-1.4.aarch64.iso) = ad73a977709d417f5b7dda4147fc071396b9d8d2bdcca2df615aa3aab7673710
-----BEGIN PGP SIGNATURE-----

iQIzBAEBCAAdFiEET1CmEUzVxpdqfxF5ZVpLAvV3hh4FAmrllN4ACgkQZVpLAvV3
-----END PGP SIGNATURE-----
";

    #[test]
    fn finds_fedora() {
        assert!(find("fedora-workstation").is_some());
        assert!(find("nope").is_none());
        assert_eq!(all().len(), 1);
    }

    #[test]
    fn fedora_source_urls() {
        let src = find("fedora-workstation").unwrap().source();
        assert_eq!(
            src.iso_url,
            "https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Workstation/aarch64/iso/Fedora-Workstation-Live-45-1.4.aarch64.iso"
        );
        assert!(
            src.checksum_url
                .ends_with("/iso/Fedora-Workstation-45-1.4-aarch64-CHECKSUM")
        );
        assert_eq!(src.filename, "Fedora-Workstation-Live-45-1.4.aarch64.iso");
    }

    #[test]
    fn parses_clear_signed_checksum() {
        assert_eq!(
            parse_checksum(SIGNED, "Fedora-Workstation-Live-45-1.4.aarch64.iso").as_deref(),
            Some("ad73a977709d417f5b7dda4147fc071396b9d8d2bdcca2df615aa3aab7673710")
        );
    }

    #[test]
    fn ignores_other_files_and_garbage() {
        assert_eq!(parse_checksum(SIGNED, "other.iso"), None);
        let bad = "SHA256 (a.iso) = nothex";
        assert_eq!(parse_checksum(bad, "a.iso"), None);
        let short = "SHA256 (a.iso) = abcd";
        assert_eq!(parse_checksum(short, "a.iso"), None);
    }

    #[test]
    fn image_info_from_catalog_entry() {
        let info = ImageInfo::from(find("fedora-workstation").unwrap());
        assert_eq!(info.id, "fedora-workstation");
        assert_eq!(info.name, "Fedora Workstation");
        assert_eq!(info.version, "45");
        assert_eq!(info.to_string(), "Fedora Workstation 45");
    }
}
