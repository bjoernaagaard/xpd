//! Interned texts.

use std::hash::Hasher;

use rustc_hash::FxHasher;

/// A text in an [`AtomTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AtomId(pub u32);

impl AtomId {
    /// A text that no rule asks for. No table holds it.
    pub const UNKNOWN: Self = Self(0);
    /// The anchor of a node that has none, such as a call of a call. No table holds it.
    pub const NO_ANCHOR: Self = Self(1);
    const FIRST: u32 = 2;

    pub fn index(self) -> usize {
        self.0 as usize
    }
}

/// A set of texts with a number for each. The texts lie in one string, so that reading a table
/// takes no allocation per text.
#[derive(Debug, Clone, Default)]
pub struct AtomTable {
    text: String,
    /// Where each text ends.
    ends: Vec<u32>,
    longest: usize,
    /// An open hash table of atoms. Its length is a power of two.
    slots: Vec<AtomId>,
}

impl PartialEq for AtomTable {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.ends == other.ends
    }
}

impl Eq for AtomTable {}

fn hash(text: &str) -> usize {
    let mut hasher = FxHasher::default();
    hasher.write(text.as_bytes());
    usize::try_from(hasher.finish() & u64::from(u32::MAX)).unwrap_or(0)
}

impl AtomTable {
    /// The table of `text` cut at `ends`, as [`AtomTable::parts`] gave them.
    pub(crate) fn from_parts(text: String, ends: Vec<u32>) -> Option<Self> {
        let mut start = 0;
        for end in &ends {
            text.get(start..*end as usize)?;
            start = *end as usize;
        }
        let mut table = Self {
            text,
            ends,
            ..Self::default()
        };
        table.rehash();
        Some(table)
    }

    pub(crate) fn parts(&self) -> (&str, &[u32]) {
        (&self.text, &self.ends)
    }

    /// The number of atoms, with the two that stand for no text.
    pub fn len(&self) -> usize {
        self.ends.len() + AtomId::FIRST as usize
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// The length of the longest text. Longer texts need no lookup.
    pub fn longest(&self) -> usize {
        self.longest
    }

    /// The text of an atom, or nothing for the two that stand for no text.
    pub fn text(&self, atom: AtomId) -> &str {
        let Some(at) = atom.0.checked_sub(AtomId::FIRST) else {
            return "";
        };
        let at = at as usize;
        let start = at.checked_sub(1).map_or(0, |before| self.ends[before]);
        &self.text[start as usize..self.ends[at] as usize]
    }

    /// The slot that holds `text`, or the empty one where it belongs.
    fn slot(&self, text: &str) -> usize {
        let mask = self.slots.len() - 1;
        let mut slot = hash(text) & mask;
        while self.slots[slot] != AtomId::UNKNOWN && self.text(self.slots[slot]) != text {
            slot = (slot + 1) & mask;
        }
        slot
    }

    /// The atom of `text`, or [`AtomId::UNKNOWN`].
    pub fn get(&self, text: &str) -> AtomId {
        if self.slots.is_empty() || text.len() > self.longest {
            return AtomId::UNKNOWN;
        }
        self.slots[self.slot(text)]
    }

    /// The atom of `text`, which gets one when it has none.
    pub fn intern(&mut self, text: &str) -> AtomId {
        let known = self.get(text);
        if known != AtomId::UNKNOWN {
            return known;
        }
        self.text.push_str(text);
        self.ends.push(number(self.text.len()));
        self.longest = self.longest.max(text.len());
        if (self.ends.len() + 1) * 2 > self.slots.len() {
            self.rehash();
        } else {
            let slot = self.slot(text);
            self.slots[slot] = self.last();
        }
        self.last()
    }

    fn last(&self) -> AtomId {
        AtomId(number(self.ends.len()) + AtomId::FIRST - 1)
    }

    fn rehash(&mut self) {
        let size = ((self.ends.len() + 1) * 4).next_power_of_two();
        self.slots = vec![AtomId::UNKNOWN; size];
        let last = self.last().0;
        for atom in (AtomId::FIRST..=last).map(AtomId) {
            let length = self.text(atom).len();
            self.longest = self.longest.max(length);
            let slot = self.slot(self.text(atom));
            self.slots[slot] = atom;
        }
    }
}

fn number(length: usize) -> u32 {
    u32::try_from(length).expect("the rules hold less than 4 GiB of text")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_keeps_its_atom() {
        let mut table = AtomTable::default();
        assert_eq!(table.get(""), AtomId::UNKNOWN);
        let words: Vec<String> = (0..500).map(|n| format!("name{n}")).collect();
        let atoms: Vec<AtomId> = words.iter().map(|word| table.intern(word)).collect();
        assert_eq!(table.intern("name7"), atoms[7]);
        assert_eq!(table.len(), 502);
        for (word, atom) in words.iter().zip(&atoms) {
            assert_eq!((table.get(word), table.text(*atom)), (*atom, &**word));
        }
        assert_eq!(table.get("name500"), AtomId::UNKNOWN);
        let empty = table.intern("");
        assert_eq!((table.get(""), table.text(empty)), (empty, ""));
        let (text, ends) = table.parts();
        let read = AtomTable::from_parts(text.to_owned(), ends.to_vec()).unwrap();
        assert_eq!(read, table);
        assert_eq!(read.get("name499"), atoms[499]);
    }
}
