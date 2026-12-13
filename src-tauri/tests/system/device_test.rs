use super::*;

/// Folder removed at the end of the test
struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fream-device-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
    /// Helper Method: Path of the temp folder
    ///
    /// # Returns
    /// Path
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for TempDir {
    /// Deletes the temp folder
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Id is created once and kept
#[test]
fn id_is_created_once_and_kept() {
    let dir = TempDir::new("once");
    let first = load_or_create(dir.path());
    assert!(uuid::Uuid::parse_str(&first.id).is_ok());
    assert_eq!(first.custom_name, None);
    let again = load_or_create(dir.path());
    assert_eq!(first, again, "the stored ID is reused");
}

/// Broken file gets a new id
#[test]
fn broken_file_gets_a_new_id() {
    let dir = TempDir::new("broken");
    std::fs::write(dir.path().join(FILE), "{\"id\":\"not-a-uuid\"}").unwrap();
    let device = load_or_create(dir.path());
    assert!(uuid::Uuid::parse_str(&device.id).is_ok());
    std::fs::write(dir.path().join(FILE), "garbage").unwrap();
    assert!(uuid::Uuid::parse_str(&load_or_create(dir.path()).id).is_ok());
}

/// Custom name wins over host name
#[test]
fn custom_name_wins_over_host_name() {
    let device = StoredDevice { id: "a".into(), custom_name: Some(" Wohnzimmer ".into()) };
    let identity = identity_of(&device);
    assert_eq!(identity.name, "Wohnzimmer");
    assert!(identity.custom_name);
    let blank = StoredDevice { id: "a".into(), custom_name: Some("  ".into()) };
    assert!(!identity_of(&blank).custom_name);
    assert!(!identity_of(&blank).name.is_empty());
}
