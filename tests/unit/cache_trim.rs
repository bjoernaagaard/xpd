use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{mark_used, trim_cache};

fn add_file(base: &Path, relative: &str, len: usize, age_hours: u64) -> PathBuf {
    let path = base.join(relative);
    fs::create_dir_all(path.parent().expect("parent folder")).expect("cache folder");
    fs::write(&path, vec![b'x'; len]).expect("cache file");
    let used = SystemTime::now() - Duration::from_secs(age_hours * 3600);
    let file = fs::File::options()
        .append(true)
        .open(&path)
        .expect("open cache file");
    file.set_modified(used).expect("set age");
    path
}

#[test]
fn trim_removes_least_recently_used_files_of_every_version() {
    let base = tempfile::tempdir().expect("temporary folder");
    let old_version = add_file(base.path(), "workspace-facts-v1/a.facts.json", 40, 30);
    let old_project = add_file(base.path(), "workspace-facts-v2/b.facts.json", 40, 20);
    let check = add_file(base.path(), "check-v3/c.json", 40, 10);
    let current = add_file(base.path(), "workspace-facts-v2/d.facts.json", 40, 0);
    let model = add_file(base.path(), "models/model.gguf", 500, 90);

    trim_cache(base.path(), 100);

    assert!(!old_version.exists());
    assert!(!old_project.exists());
    assert!(check.exists());
    assert!(current.exists());
    assert!(model.exists(), "trimming must leave other xpd files alone");
}

#[test]
fn trim_keeps_a_used_file_and_a_newest_file_over_the_limit() {
    let base = tempfile::tempdir().expect("temporary folder");
    let used = add_file(base.path(), "workspace-facts-v2/a.facts.json", 60, 30);
    let unused = add_file(base.path(), "workspace-facts-v2/b.facts.json", 60, 20);
    mark_used(&used);

    trim_cache(base.path(), 50);

    assert!(used.exists());
    assert!(!unused.exists());
}

#[test]
fn trim_accepts_a_missing_cache_folder() {
    let base = tempfile::tempdir().expect("temporary folder");
    trim_cache(&base.path().join("absent"), 0);
}
