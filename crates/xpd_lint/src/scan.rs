//! The pass over a file.

use std::ops::Range;
use std::sync::OnceLock;

use bit_set::BitSet;
use regex_automata::meta::Regex;
use rustc_hash::FxHashMap;
use xpd_python::{SynKind, SyntaxView};
use xpd_rule_ir::{
    AtomId, CaptureId, DocumentId, KindId, MemoId, PackId, RegexId, RuleProgram, Run, TextPattern,
};

use crate::env::{Env, Value};
use crate::eval::Eval;
use crate::native::{NativeMatch, NativeRule};

/// How many bytes the lazy automaton of a regular expression may keep. The default is 2 MB, and a
/// program has hundreds of expressions that each read only short texts.
const REGEX_CACHE: usize = 1 << 16;

/// A kind in the numbering of compiled programs.
pub(crate) fn kind_of(kind: SynKind) -> KindId {
    KindId(u8::try_from(kind.id()).unwrap_or(u8::MAX))
}

/// What a metavariable held when its document matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub capture: CaptureId,
    /// Whether the metavariable is written `$$$NAME`.
    pub multiple: bool,
    /// The bytes from the first to the last node. `None` when `$$$NAME` holds no node.
    pub range: Option<Range<u32>>,
}

/// A place where a document matches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub document: DocumentId,
    pub node: u32,
    pub kind: SynKind,
    pub start: u32,
    pub end: u32,
    /// In the order of [`CaptureId`].
    pub captures: Vec<Captured>,
}

/// How much work a scan took.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub nodes_visited: u64,
    /// How often a document ran on a node.
    pub candidates_tried: u64,
    /// How often an operation ran.
    pub evals: u64,
}

impl std::ops::AddAssign for ScanStats {
    fn add_assign(&mut self, other: Self) {
        self.nodes_visited += other.nodes_visited;
        self.candidates_tried += other.candidates_tried;
        self.evals += other.evals;
    }
}

/// The results of the operations that depend on nothing but the node, two bits for each.
#[derive(Default)]
pub(crate) struct Memo {
    words: Vec<u64>,
    /// Where the results of each [`MemoId`] start in `words`, or [`Memo::UNUSED`].
    starts: Vec<u32>,
    used: Vec<MemoId>,
    words_each: usize,
}

impl Memo {
    const UNUSED: u32 = u32::MAX;

    fn reset(&mut self, nodes: usize, operations: usize) {
        for memo in self.used.drain(..) {
            if let Some(start) = self.starts.get_mut(memo.index()) {
                *start = Self::UNUSED;
            }
        }
        self.starts.resize(operations, Self::UNUSED);
        self.words.clear();
        self.words_each = nodes.div_ceil(32);
    }

    fn place(&self, memo: MemoId, node: u32) -> Option<(usize, u32)> {
        let start = self.starts[memo.index()];
        (start != Self::UNUSED).then(|| ((start + node / 32) as usize, node % 32 * 2))
    }

    pub(crate) fn get(&self, memo: MemoId, node: u32) -> Option<bool> {
        let (word, shift) = self.place(memo, node)?;
        match self.words[word] >> shift & 3 {
            0 => None,
            known => Some(known == 2),
        }
    }

    pub(crate) fn set(&mut self, memo: MemoId, node: u32, result: bool) {
        if self.starts[memo.index()] == Self::UNUSED {
            self.starts[memo.index()] = u32::try_from(self.words.len()).unwrap_or(Self::UNUSED);
            self.used.push(memo);
            self.words.resize(self.words.len() + self.words_each, 0);
        }
        if let Some((word, shift)) = self.place(memo, node) {
            self.words[word] |= (1 + u64::from(result)) << shift;
        }
    }
}

/// Buffers that a thread can use for one file after the other.
#[derive(Default)]
pub struct Scratch {
    pub(crate) atoms: Vec<AtomId>,
    pub(crate) env: Env,
    pub(crate) memo: Memo,
    pub(crate) stats: ScanStats,
    /// The atoms that the file holds.
    present: BitSet,
    checked: BitSet,
    active: BitSet,
}

/// A compiled program that is ready to run.
pub struct Linter {
    program: RuleProgram,
    by_anchor: FxHashMap<(KindId, AtomId), Run>,
    /// A regular expression is built when a file first needs it, without the two engines that take
    /// longest to build.
    regexes: Vec<OnceLock<Regex>>,
}

impl Linter {
    pub fn new(program: RuleProgram) -> Self {
        Self {
            by_anchor: program
                .by_anchor
                .iter()
                .map(|entry| ((entry.kind, entry.anchor), entry.documents))
                .collect(),
            regexes: program.regexes.iter().map(|_| OnceLock::new()).collect(),
            program,
        }
    }

    pub fn program(&self) -> &RuleProgram {
        &self.program
    }

    /// The set of the packs that `include` keeps, as [`Linter::scan`] takes it.
    pub fn packs(&self, mut include: impl FnMut(&str) -> bool) -> BitSet {
        let packs = self.program.packs.iter().enumerate();
        packs
            .filter(|(_, name)| include(name))
            .map(|(index, _)| index)
            .collect()
    }

    pub(crate) fn matches_regex(&self, id: RegexId, text: &str) -> bool {
        let TextPattern {
            pattern,
            literals,
            anchored,
        } = &self.program.regexes[id.index()];
        let may_match = literals.is_empty()
            || literals.iter().any(|literal| {
                if *anchored {
                    text.starts_with(literal)
                } else {
                    text.contains(literal)
                }
            });
        may_match
            && self.regexes[id.index()]
                .get_or_init(|| {
                    let config = Regex::config()
                        .dfa(false)
                        .onepass(false)
                        .hybrid_cache_capacity(REGEX_CACHE);
                    Regex::builder()
                        .configure(config)
                        .build(pattern)
                        .expect("the compiler built this expression once")
                })
                .is_match(text)
    }

    /// The matches of the documents of `packs`, in the order of their nodes. `view` must come from
    /// `source`.
    pub fn scan(
        &self,
        view: &SyntaxView,
        source: &str,
        packs: &BitSet,
        scratch: &mut Scratch,
    ) -> (Vec<Match>, ScanStats) {
        let (matches, _, stats) = self.scan_with(view, source, packs, &[], scratch);
        (matches, stats)
    }

    /// [`Linter::scan`] that also runs `natives`, in the same pass.
    pub fn scan_with(
        &self,
        view: &SyntaxView,
        source: &str,
        packs: &BitSet,
        natives: &[&dyn NativeRule],
        scratch: &mut Scratch,
    ) -> (Vec<Match>, Vec<NativeMatch>, ScanStats) {
        let mut matches = Vec::new();
        let mut native_matches = Vec::new();
        scratch.stats = ScanStats::default();
        if packs.is_empty() && natives.is_empty() {
            return (matches, native_matches, scratch.stats);
        }
        self.prepare(view, source, scratch);
        let program = &self.program;
        let mut eval = Eval {
            linter: self,
            program,
            view,
            source,
            scratch,
        };
        for (node, data) in (0..).zip(view.nodes()) {
            eval.scratch.stats.nodes_visited += 1;
            let kind = kind_of(data.kind);
            if let Some(documents) = program.by_kind.get(usize::from(kind.0)) {
                eval.documents(*documents, node, packs, &mut matches);
            }
            let anchor = eval.anchor(node);
            if anchor != AtomId::UNKNOWN
                && let Some(documents) = self.by_anchor.get(&(kind, anchor))
            {
                eval.documents(*documents, node, packs, &mut matches);
            }
            for (rule, native) in natives.iter().enumerate() {
                if native.kinds().contains(&data.kind) && native.check(node, view, source) {
                    native_matches.push(NativeMatch { rule, node });
                }
            }
        }
        (matches, native_matches, scratch.stats)
    }

    fn prepare(&self, view: &SyntaxView, source: &str, scratch: &mut Scratch) {
        let program = &self.program;
        scratch
            .memo
            .reset(view.nodes().len(), program.memo_count as usize);
        for set in [
            &mut scratch.present,
            &mut scratch.checked,
            &mut scratch.active,
        ] {
            set.make_empty();
        }
        scratch.present.reserve_len(program.atoms.len());
        scratch.atoms.clear();
        for (index, node) in (0..).zip(view.nodes()) {
            let atom = if node.child_count > 0 {
                AtomId::UNKNOWN
            } else if node.is_named() {
                program.atoms.get(view.text(index, source))
            } else {
                let token = program.token_atoms.get(usize::from(node.kind.id()));
                token.copied().unwrap_or(AtomId::UNKNOWN)
            };
            scratch.present.insert(atom.index());
            scratch.atoms.push(atom);
        }
    }
}

impl Eval<'_> {
    /// The anchor of a node, as [`AnchorEntry`](xpd_rule_ir::AnchorEntry) describes it.
    fn anchor(&self, node: u32) -> AtomId {
        let data = self.view.node(node);
        match data.kind {
            SynKind::Identifier => self.atom(node),
            SynKind::Attribute
            | SynKind::DottedName
            | SynKind::KeywordArgument
            | SynKind::Call
            | SynKind::Subscript
                if data.child_count == 0 =>
            {
                AtomId::NO_ANCHOR
            }
            SynKind::Attribute | SynKind::DottedName => self.atom(data.after - 1),
            SynKind::KeywordArgument => self.atom(node + 1),
            SynKind::Call | SynKind::Subscript => match self.view.node(node + 1).kind {
                SynKind::Identifier | SynKind::Attribute => self.anchor(node + 1),
                _ => AtomId::NO_ANCHOR,
            },
            _ => AtomId::UNKNOWN,
        }
    }

    fn is_active(&mut self, id: DocumentId, packs: &BitSet) -> bool {
        if self.scratch.checked.insert(id.index()) {
            let document = self.program.document(id);
            let PackId(pack) = document.pack;
            let present = &self.scratch.present;
            let active = packs.contains(usize::from(pack))
                && document.required.iter().all(|atoms| {
                    let atoms = atoms.of(&self.program.required);
                    atoms.iter().any(|atom| present.contains(atom.index()))
                });
            if active {
                self.scratch.active.insert(id.index());
            }
        }
        self.scratch.active.contains(id.index())
    }

    fn documents(&mut self, documents: Run, node: u32, packs: &BitSet, matches: &mut Vec<Match>) {
        for id in documents.of(&self.program.dispatch) {
            if !self.is_active(*id, packs) {
                continue;
            }
            self.scratch.stats.candidates_tried += 1;
            self.scratch.env.reset();
            if self.passes(self.program.document(*id).matcher, node) {
                let data = self.view.node(node);
                matches.push(Match {
                    document: *id,
                    node,
                    kind: data.kind,
                    start: data.start,
                    end: data.end,
                    captures: self.captures(),
                });
            }
        }
    }

    fn captures(&self) -> Vec<Captured> {
        let mut captures: Vec<Captured> = Vec::new();
        for binding in self.scratch.env.outermost() {
            let (multiple, range) = match binding.value {
                Value::One(node) => {
                    let node = self.view.node(node);
                    (false, Some(node.start..node.end))
                }
                Value::Many { first, count } => (true, self.siblings(first, count)),
            };
            let known = captures
                .iter()
                .any(|known| known.capture == binding.capture && known.multiple == multiple);
            if !known {
                captures.push(Captured {
                    capture: binding.capture,
                    multiple,
                    range,
                });
            }
        }
        captures.sort_by_key(|captured| (captured.capture, captured.multiple));
        captures
    }

    fn siblings(&self, first: u32, count: u32) -> Option<Range<u32>> {
        let last = (1..count).fold(first, |node, _| self.view.node(node).after);
        (count > 0).then(|| self.view.node(first).start..self.view.node(last).end)
    }
}
