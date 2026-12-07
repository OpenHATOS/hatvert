//! The "New VM" form: what the user types, and turning it into a request.

use hatvert_core::catalog::ImageInfo;
use hatvert_core::protocol::CreateVmRequest;
use hatvert_core::store::validate_name;

/// Text fields stay strings while editing; they are parsed on submit.
#[derive(Debug, Clone)]
pub struct Form {
    pub images: Vec<ImageInfo>,
    pub image: Option<ImageInfo>,
    pub name: String,
    pub disk_gib: String,
    pub cpus: String,
    pub memory_mib: String,
    pub error: Option<String>,
}

impl Form {
    /// Defaults: the first image, name `fedora`, 64 GiB, 4 CPUs, 8192 MiB.
    pub fn new(images: Vec<ImageInfo>) -> Self {
        Self {
            image: images.first().cloned(),
            images,
            name: "fedora".to_owned(),
            disk_gib: "64".to_owned(),
            cpus: "4".to_owned(),
            memory_mib: "8192".to_owned(),
            error: None,
        }
    }

    pub fn to_request(&self) -> Result<CreateVmRequest, String> {
        let image = self.image.as_ref().ok_or("Pick an operating system")?;
        validate_name(&self.name).map_err(|e| e.to_string())?;
        Ok(CreateVmRequest {
            image_id: image.id.clone(),
            name: self.name.clone(),
            disk_gib: number(&self.disk_gib, "Disk size")?,
            cpus: number(&self.cpus, "CPUs")?,
            memory_mib: number(&self.memory_mib, "Memory")?,
        })
    }
}

fn number<T: std::str::FromStr>(text: &str, what: &str) -> Result<T, String> {
    text.trim().parse().map_err(|_| format!("{what} must be a whole number"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn images() -> Vec<ImageInfo> {
        vec![ImageInfo {
            id: "fedora-workstation".into(),
            name: "Fedora Workstation".into(),
            version: "45".into(),
        }]
    }

    #[test]
    fn defaults_match_spec() {
        let form = Form::new(images());
        assert_eq!(form.image.as_ref().unwrap().id, "fedora-workstation");
        assert_eq!(
            (form.name.as_str(), form.disk_gib.as_str(), form.cpus.as_str(), form.memory_mib.as_str()),
            ("fedora", "64", "4", "8192")
        );
        assert!(form.error.is_none());
    }

    #[test]
    fn to_request_ok_for_defaults() {
        let req = Form::new(images()).to_request().unwrap();
        assert_eq!(
            req,
            CreateVmRequest {
                image_id: "fedora-workstation".into(),
                name: "fedora".into(),
                disk_gib: 64,
                cpus: 4,
                memory_mib: 8192,
            }
        );
    }

    #[test]
    fn to_request_rejects_bad_numbers_and_names() {
        let with = |edit: fn(&mut Form)| {
            let mut form = Form::new(images());
            edit(&mut form);
            form.to_request()
        };
        assert!(with(|f| f.disk_gib = "lots".into()).is_err());
        assert!(with(|f| f.cpus = "".into()).is_err());
        assert!(with(|f| f.memory_mib = "-1".into()).is_err());
        assert!(with(|f| f.name = "".into()).is_err());
        assert!(with(|f| f.name = "a/b".into()).is_err());
        assert!(with(|f| f.image = None).is_err());
    }
}
