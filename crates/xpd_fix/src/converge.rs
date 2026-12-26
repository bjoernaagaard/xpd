//! Passes of fixes over one text until nothing is left to fix.

/// How many passes a text gets. Each pass applies at least one fix, so a text that needs more has
/// fixes that undo each other.
pub const MAX_FIX_PASSES: usize = 100;

/// What the passes made of a text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settled {
    pub text: String,
    /// The passes that changed the text.
    pub passes: usize,
    /// Whether the last pass found nothing to do. `false` after [`MAX_FIX_PASSES`] passes.
    pub complete: bool,
}

/// Runs `pass` on `text`, and then on what it returns, until it returns `None`.
pub fn converge<E>(
    text: String,
    mut pass: impl FnMut(&str) -> Result<Option<String>, E>,
) -> Result<Settled, E> {
    let mut settled = Settled {
        text,
        passes: 0,
        complete: false,
    };
    while settled.passes < MAX_FIX_PASSES {
        let Some(next) = pass(&settled.text)? else {
            settled.complete = true;
            break;
        };
        settled.text = next;
        settled.passes += 1;
    }
    Ok(settled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::replace;
    use crate::{Batch, Consent, Draft, FileFix, FileSource};
    use std::convert::Infallible;
    use xpd_wire::Applicability;

    /// Replaces each `a` with `b`. The fixes are in one group when `isolated`.
    fn run(source: &str, isolated: bool) -> Settled {
        let settled = converge(source.to_owned(), |text| {
            let fixes: Vec<FileFix> = (text.match_indices('a'))
                .map(|(at, _)| {
                    let draft = Draft::new(Applicability::Safe, [replace(at..at + 1, "b")]);
                    let draft = if isolated { draft.in_group(1) } else { draft };
                    FileFix::new(&FileSource::text(text), draft, Consent::None).unwrap()
                })
                .collect();
            let mut batch = Batch::default();
            for fix in &fixes {
                if batch.fits(fix) {
                    batch.push(fix);
                }
            }
            Ok::<_, Infallible>((!batch.is_empty()).then(|| batch.apply(text)))
        });
        settled.unwrap()
    }

    #[test]
    fn a_group_takes_one_pass_for_each_fix() {
        let settled = |passes| Settled {
            text: "x(b, b, b)".to_owned(),
            passes,
            complete: true,
        };
        assert_eq!(run("x(a, a, a)", false), settled(1));
        assert_eq!(run("x(a, a, a)", true), settled(3));
        assert_eq!(run("x(b, b, b)", true), settled(0));
    }

    #[test]
    fn fixes_that_undo_each_other_stop() {
        let swap =
            |text: &str| Ok::<_, Infallible>(Some(if text == "a" { "b" } else { "a" }.into()));
        let settled = converge("a".to_owned(), swap).unwrap();
        assert_eq!((settled.passes, settled.complete), (MAX_FIX_PASSES, false));
    }

    #[test]
    fn many_isolated_fixes_reach_the_limit() {
        assert!(run(&"a ".repeat(MAX_FIX_PASSES - 1), true).complete);
        assert!(!run(&"a ".repeat(MAX_FIX_PASSES + 1), true).complete);
    }
}
