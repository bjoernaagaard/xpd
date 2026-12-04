//! Folders and files that only the user can read, for private temporary files and rollback journals.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

/// Options that create a new file only the user can read and write, mode 0600 on Unix.
pub(crate) fn options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// Writes `text` to the new file `path`, mode 0600, and fails when it exists.
pub(crate) fn write_new(path: &Path, text: &str) -> io::Result<()> {
    use io::Write;
    let mut file: File = options().create_new(true).open(path)?;
    file.write_all(text.as_bytes())
}

/// Makes the folder `path`, mode 0700, and fails when it exists.
pub(crate) fn create_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}
