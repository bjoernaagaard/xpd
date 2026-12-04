use std::process::ExitCode;
use std::sync::LazyLock;

use clap::ValueEnum;
use regex::Regex;

/// Prints `text` as it is, for a command that cannot fail.
pub(crate) fn print_out(text: &str) -> ExitCode {
    print!("{text}");
    ExitCode::SUCCESS
}

/// The shell exit code for a child command that could not be started.
pub(crate) const NOT_STARTED: u8 = 127;

/// Translates a child process `status()` result into an [`ExitCode`], reporting `what` on error.
pub(crate) fn child_exit_code(
    status: std::io::Result<std::process::ExitStatus>,
    what: &str,
) -> ExitCode {
    match status {
        Ok(status) => status
            .code()
            .and_then(|code| u8::try_from(code).ok())
            .map_or(ExitCode::FAILURE, ExitCode::from),
        Err(error) => {
            eprintln!("xpd: {what}: {error}");
            ExitCode::from(NOT_STARTED)
        }
    }
}

/// `text` cut to at most `max` characters, appending `ellipsis` when truncated.
pub(crate) fn truncate_chars(text: &str, max: usize, ellipsis: &str) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let cut: String = text.chars().take(max).collect();
    format!("{cut}{ellipsis}")
}

/// `text` collapsed onto one line and cut to at most `max` characters with `…`.
pub(crate) fn quote_one_line(text: &str, max: usize) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_chars(&one_line, max, "…")
}

/// How `graph`, `rules`, `find`, `api`, `rules new` and `rules test` print what they found.
#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum Format {
    Text,
    Json,
}

/// A URL: its scheme and the rest up to a space, a double quote, a backtick, a backslash or an
/// angle bracket. An apostrophe is a character of a URL, so a password that holds one stays
/// inside the match.
static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b([a-z][a-z0-9+.-]*://)([^\s"\\<>`]*)"#).expect("the URL pattern parses")
});

/// The part of a matched URL after its scheme, and the apostrophes that end the match. Those
/// close a string in single quotes, as in a TOML literal string, and are printed as they are.
fn without_closing_quotes(rest: &str) -> (&str, &str) {
    let url = rest.trim_end_matches('\'');
    (url, &rest[url.len()..])
}

/// `text` with the parts of every URL that carry credentials replaced by `****`: the user and
/// password before the host, the query and the fragment.
pub(crate) fn redact(text: &str) -> String {
    URL.replace_all(text, |captures: &regex::Captures<'_>| {
        let scheme = &captures[1];
        let (rest, closing) = without_closing_quotes(&captures[2]);
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(end);
        let host = authority
            .rsplit_once('@')
            .map_or_else(|| authority.to_owned(), |(_, host)| format!("****@{host}"));
        let (tail, fragment) = match tail.split_once('#') {
            Some((tail, _)) => (tail, "#****"),
            None => (tail, ""),
        };
        let tail = match tail.split_once('?') {
            Some((path, _)) => format!("{path}?****"),
            None => tail.to_owned(),
        };
        format!("{scheme}{host}{tail}{fragment}{closing}")
    })
    .into_owned()
}
