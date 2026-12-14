//! `file:` addresses, which is how an editor, an MCP client and a Python install name a
//! document or a folder.

use std::path::{Path, PathBuf};

use lsp_types::Uri;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

/// The bytes of a path that a `file:` address writes as they are: the unreserved characters of
/// RFC 3986 and the `/` between folders.
const PLAIN: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'/');
/// [`PLAIN`] and the `:` after a Windows drive letter.
const PLAIN_WINDOWS: &AsciiSet = &PLAIN.remove(b':');

/// The local path that the `file:` address `text` names. `None` for another scheme, a text
/// that is no address, or a file on another host.
pub(crate) fn parse_path(text: &str) -> Option<PathBuf> {
    to_path(&text.parse().ok()?)
}

/// The path a `file:` address names, or `None` for another scheme, such as `untitled:`, or a
/// host other than this one outside Windows, where only a UNC path names another host.
pub(crate) fn to_path(uri: &Uri) -> Option<PathBuf> {
    if !uri.scheme()?.eq_lowercase("file") {
        return None;
    }
    let path = uri.path().as_estr().decode().into_string().ok()?;
    let host = uri
        .authority()
        .map(|authority| authority.host().as_str())
        .filter(|host| !host.is_empty() && !host.eq_ignore_ascii_case("localhost"));
    if !cfg!(windows) {
        return host.is_none().then(|| PathBuf::from(path.into_owned()));
    }
    let path = match host {
        Some(host) => format!("//{host}{path}"),
        None => match path.strip_prefix('/') {
            Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
            _ => path.into_owned(),
        },
    };
    Some(PathBuf::from(path.replace('/', "\\")))
}

/// The `file:` address of an absolute path, or `None` when the path is not Unicode.
pub(crate) fn from_path(path: &Path) -> Option<Uri> {
    let path = path.to_str()?;
    let (path, plain) = if cfg!(windows) {
        (path.replace('\\', "/"), PLAIN_WINDOWS)
    } else {
        (path.to_owned(), PLAIN)
    };
    let scheme = match path.strip_prefix("//") {
        Some(_) if cfg!(windows) => "file:",
        _ if path.starts_with('/') => "file://",
        _ => "file:///",
    };
    format!("{scheme}{}", utf8_percent_encode(&path, plain))
        .parse()
        .ok()
}
