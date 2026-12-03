//! Copies of code: whole definitions or blocks that are written out in more than one place,
//! token for token. Comments and layout are not compared.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use crate::syntax::Node;

/// The fewest tokens of a copy. A shorter stretch, such as a call with a few arguments, repeats
/// by chance.
const TOKENS: usize = 60;
/// The fewest lines of a copy.
const LINES: usize = 5;

/// A stretch of one file that is long enough to be a copy.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct TokenBlock {
    /// The same for two stretches with the same tokens.
    pub(super) hash: u64,
    /// The hash of the nearest stretch around this one.
    parent: Option<u64>,
    pub(super) tokens: usize,
    /// The first and the last line, counted from 1.
    pub(super) lines: (usize, usize),
}

/// The stretches of the tree below `root` that are long enough to be a copy.
pub(crate) fn blocks(root: &Node<'_>) -> Vec<TokenBlock> {
    let mut blocks = Vec::new();
    let mut nearest = Vec::new();
    visit(root, &mut blocks, &mut nearest);
    blocks
}

/// The token count and the hash of `node`. Adds each stretch below it to `blocks`, pushing
/// the indexes of the nearest ones onto `nearest` so that the caller can name itself as their
/// parent without allocating a vector per AST node.
fn visit(node: &Node<'_>, blocks: &mut Vec<TokenBlock>, nearest: &mut Vec<usize>) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    let children = node.children();
    if children.len() == 0 {
        if node.kind().contains("comment") {
            return (0, 0);
        }
        node.kind_id().hash(&mut hasher);
        node.text().hash(&mut hasher);
        return (1, hasher.finish());
    }
    let mark = nearest.len();
    let mut tokens = 0;
    for child in children {
        let (count, hash) = visit(&child, blocks, nearest);
        if count > 0 {
            tokens += count;
            hash.hash(&mut hasher);
        }
    }
    node.kind_id().hash(&mut hasher);
    let hash = hasher.finish();
    let lines = (node.start_pos().line() + 1, node.end_pos().line() + 1);
    if tokens < TOKENS || lines.1 - lines.0 + 1 < LINES {
        return (tokens, hash);
    }
    for inner in nearest.drain(mark..) {
        blocks[inner].parent = Some(hash);
    }
    blocks.push(TokenBlock {
        hash,
        parent: None,
        tokens,
        lines,
    });
    nearest.push(blocks.len() - 1);
    (tokens, hash)
}

/// The groups of equal stretches among `blocks`, each stretch with the file it is in. A stretch
/// inside a larger copy is left out, so each copy is named once, at its full size.
pub(super) fn exact_copy_groups<'f>(
    blocks: &'f [(&'f str, TokenBlock)],
) -> Vec<Vec<(&'f str, &'f TokenBlock)>> {
    let mut by_hash: HashMap<u64, Vec<(&str, &TokenBlock)>> = HashMap::new();
    for (file, block) in blocks {
        by_hash.entry(block.hash).or_default().push((file, block));
    }
    let copied = |hash: u64| by_hash.get(&hash).is_some_and(|group| group.len() > 1);
    let mut groups: Vec<Vec<(&str, &TokenBlock)>> = (by_hash.values())
        .filter(|group| group.len() > 1)
        .filter(|group| (group.iter()).any(|(_, block)| !block.parent.is_some_and(copied)))
        .cloned()
        .collect();
    for group in &mut groups {
        group.sort_by_key(|(file, block)| (*file, block.lines));
    }
    groups.sort_by_key(|group| {
        let (file, block) = group[0];
        (
            std::cmp::Reverse(block.tokens * group.len()),
            file,
            block.lines,
        )
    });
    groups
}
