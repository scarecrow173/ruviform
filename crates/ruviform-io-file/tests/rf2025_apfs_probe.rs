#![cfg(target_os = "macos")]
use ruviform_io_file::{FileErrorKind, FileSyncPublishParent, PublishParent};
use ruviform_io_file::rooted::{RelativePath, RootedDir};
use std::{fs, path::PathBuf};

#[test]
fn existing_apfs_directory_is_not_a_publish_capability() {
    let dir = PathBuf::from(std::env::var_os("RF2025_EMPTY_DIR").expect("new APFS fixture"));
    assert!(dir.is_dir());
    let child = dir.join("child");
    fs::create_dir(&child).unwrap();
    let marker = child.join("kept");
    fs::write(&marker, b"rf2025 sentinel").unwrap();
    let expected = RootedDir::open(&dir).expect("existing root");
    let relative = RelativePath::new("child").unwrap();
    let outcomes = [
        PublishParent::open_selected(&dir).unwrap_err().kind(),
        PublishParent::open_selected_with_leaf_read(&dir).unwrap_err().kind(),
        FileSyncPublishParent::open_selected_with_leaf_read(&dir).unwrap_err().kind(),
        PublishParent::open_selected_child_with_leaf_read(&dir, &expected, &relative)
            .unwrap_err().kind(),
        FileSyncPublishParent::open_selected_child_with_leaf_read(&dir, &expected, &relative)
            .unwrap_err().kind(),
    ];
    assert_eq!(outcomes, [FileErrorKind::Unsupported; 5]);
    assert_eq!(fs::read(&marker).unwrap(), b"rf2025 sentinel");
    assert_eq!(fs::read_dir(&child).unwrap().count(), 1);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    println!("5 independent product acquisition paths: Unsupported; existing leaf unchanged; no new entries");
}
