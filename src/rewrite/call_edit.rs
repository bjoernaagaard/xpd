//! Legacy ast-grep keyword removal helper retained for `untangle_fixes` until Phase 5.

use std::ops::Range;

use crate::syntax::Node;
use crate::text_edit::Replacement;

/// Takes every keyword in `names` out of `call`. `None` when it passes none of them, or when that
/// would lose a comment.
pub(crate) fn remove_kwargs(
    call: &Node<'_>,
    source: &str,
    names: &[&str],
) -> Option<Vec<Replacement>> {
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|n| n.kind() != "comment")
        .collect();
    let removed: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            item.kind() == "keyword_argument"
                && item
                    .field("name")
                    .is_some_and(|name| names.contains(&name.text().as_ref()))
        })
        .map(|(index, _)| index)
        .collect();
    let edits: Option<Vec<Replacement>> = removed
        .chunk_by(|left, right| left + 1 == *right)
        .map(|run| delete_argument_span(&args, &items, run[0], run[run.len() - 1], source))
        .collect();
    edits.filter(|edits| !edits.is_empty())
}

fn delete_argument_span(
    args: &Node<'_>,
    items: &[Node<'_>],
    first: usize,
    last: usize,
    source: &str,
) -> Option<Replacement> {
    let first_range = items[first].range();
    let last_range = items[last].range();
    let args_range = args.range();
    let close = args_range.end.checked_sub(1)?;
    if first == 0 && last + 1 == items.len() {
        let open = args_range.start.checked_add(1)?;
        if source[open..close].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: open..close,
            text: String::new(),
        });
    }
    if last + 1 < items.len() {
        let next_start = items[last + 1].range().start;
        if source[first_range.start..next_start].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: first_range.start..next_start,
            text: String::new(),
        });
    }
    let prev_end = items[first - 1].range().end;
    let between = &source[prev_end..first_range.start];
    if between.contains('#') || source[first_range.start..last_range.end].contains('#') {
        return None;
    }
    let comma = between.find(',')?;
    let tail = &source[last_range.end..close];
    let end = if let Some(trailing_comma) = tail.find(',')
        && !tail[..trailing_comma].contains('#')
    {
        last_range.end + trailing_comma + 1
    } else {
        last_range.end
    };
    let start = if source[args_range].contains('\n') && tail.contains(',') {
        prev_end + comma + 1
    } else {
        prev_end + comma
    };
    let delete_range: Range<usize> = start..end;
    Some(Replacement {
        range: delete_range,
        text: String::new(),
    })
}
