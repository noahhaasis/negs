//! Windows' read-only attribute on a folder (issue #61). Here rather than in
//! negs-library because CI runs this crate's tests on Windows.
#![cfg(windows)]

use negs_library::sidecar::sidecar_path;
use negs_library::{Config, FolderBin, Item, Library};
use std::path::Path;

fn set_readonly(folder: &Path, readonly: bool) {
    let mut permissions = std::fs::metadata(folder).unwrap().permissions();
    permissions.set_readonly(readonly);
    std::fs::set_permissions(folder, permissions).unwrap();
}

/// Windows marks folders such as Downloads read-only to say they are
/// customised; photographs in them are rated and deleted as anywhere else.
#[test]
fn a_folder_with_the_readonly_attribute_is_writable() {
    let root = std::env::temp_dir().join(format!("negs-readonly-folder-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let photos = root.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    let photo = photos.join("a.jpg");
    std::fs::write(&photo, b"a").unwrap();
    set_readonly(&photos, true);
    assert!(std::fs::metadata(&photos).unwrap().permissions().readonly());

    let mut library = Library::new(
        photos.clone(),
        Config {
            data: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"),
            app: "test".into(),
            bin: Box::new(FolderBin::new(root.join("bin"))),
            pairing: true,
            jpeg_until_edited: true,
            sidecars: true,
            id_seed: Some(7),
        },
    )
    .unwrap();
    assert!(!library.read_only());

    let item = Item::photo(photo.clone());
    let outcome = library.set_rating(&[item.clone()], 4);
    assert_eq!(outcome.error, None);
    assert!(sidecar_path(&photo).exists());

    let plan = library.delete_plan(&[item]);
    let outcome = library.delete(&plan);
    assert_eq!(outcome.error, None);
    assert!(!photo.exists());

    set_readonly(&photos, false);
    let _ = std::fs::remove_dir_all(&root);
}
