//! Names hashed folded to ASCII lowercase and keyed with a seed random
//! to the process (2026-12-08): what `:has()` invalidation asks of a
//! subtree put in or taken out, against what a search looks for. The
//! names are the page's, its classes, ids and attributes, so the hash is
//! keyed: a page cannot choose names whose hashes collide, as it could
//! with a fixed function, to make each lookup a walk of all the others.
//! Folding the case answers a superset of what the selectors match (a
//! type in an XML document, or an SVG element's, in its own case): the
//! check this serves may say a subtree can change a search's answer when
//! it cannot, a restyle more, never the other way.

use std::collections::HashSet;
use std::hash::{BuildHasher, Hasher};
use std::sync::OnceLock;

use dom::{Document, NodeId};

/// What a name names: an element's type, an id, a class or an
/// attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Tag = 1,
    Id = 2,
    Class = 3,
    Attribute = 4,
}

/// The process's key, from the standard library's own random seeds.
fn key() -> [u64; 2] {
    static KEY: OnceLock<[u64; 2]> = OnceLock::new();
    *KEY.get_or_init(|| {
        let random = std::collections::hash_map::RandomState::new();
        [random.hash_one(0x5eed_u64), random.hash_one(0xf01d_u64)]
    })
}

/// The 128-bit product's halves, exclusive-ored.
fn folded_multiply(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    (product as u64) ^ ((product >> 64) as u64)
}

/// `name` of `kind`, folded to ASCII lowercase, hashed under `key`.
pub(crate) fn hash_with(key: [u64; 2], kind: Kind, name: &str) -> u64 {
    let mut state = key[0] ^ (kind as u64) ^ ((name.len() as u64) << 8);
    for chunk in name.as_bytes().chunks(8) {
        let mut word = 0u64;
        for (i, byte) in chunk.iter().enumerate() {
            word |= u64::from(byte.to_ascii_lowercase()) << (8 * i);
        }
        state = folded_multiply(state ^ word, key[1]);
    }
    folded_multiply(state ^ key[1], key[0] | 1)
}

/// `name` of `kind`, folded and hashed under the process's key.
pub(crate) fn hash(kind: Kind, name: &str) -> u64 {
    hash_with(key(), kind, name)
}

/// A set's own hashing of values hashed already, keyed: passed through.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Passed;

/// [`Passed`]'s hasher.
#[derive(Default)]
pub(crate) struct PassHasher(u64);

impl Hasher for PassHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(byte);
        }
    }

    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }

    fn finish(&self) -> u64 {
        self.0
    }
}

impl BuildHasher for Passed {
    type Hasher = PassHasher;
    fn build_hasher(&self) -> PassHasher {
        PassHasher::default()
    }
}

/// Folded, keyed hashes of names.
pub(crate) type Hashes = HashSet<u64, Passed>;

/// The names `child`'s subtree's elements hold: their types, ids,
/// classes and attributes' local names, each hashed once.
pub(crate) fn of_subtree(document: &Document, child: NodeId) -> Hashes {
    let mut out = Hashes::default();
    for node in document.subtree(child) {
        if !document.is_element(node) {
            continue;
        }
        if let Some(tag) = document.local_name(node) {
            out.insert(hash(Kind::Tag, tag));
        }
        if let Some(attrs) = document.attrs(node) {
            for (name, value) in attrs {
                let local = dom::local_part(name);
                out.insert(hash(Kind::Attribute, local));
                if local.eq_ignore_ascii_case("id") {
                    out.insert(hash(Kind::Id, value));
                } else if local.eq_ignore_ascii_case("class") {
                    for class in value.split_ascii_whitespace() {
                        out.insert(hash(Kind::Class, class));
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_hash_alike_in_any_case_and_apart_by_kind() {
        assert_eq!(
            hash(Kind::Tag, "foreignObject"),
            hash(Kind::Tag, "FOREIGNOBJECT")
        );
        assert_ne!(hash(Kind::Tag, "a"), hash(Kind::Class, "a"));
        assert_ne!(hash(Kind::Class, "a"), hash(Kind::Class, "ab"));
        assert_ne!(
            hash(Kind::Class, "abcdefgh"),
            hash(Kind::Class, "abcdefgh\0")
        );
    }

    #[test]
    fn names_that_collide_under_a_fixed_key_do_not_under_the_process_key() {
        // Under a key of zeros every name hashes alike: a set of them
        // made each lookup a walk of all. Under the process's key the
        // same few thousand names hash apart, each set operation one
        // probe, the whole linear.
        let names: Vec<String> = (0..4096).map(|i| format!("tw-{i:05}x")).collect();
        let fixed: HashSet<u64> = names
            .iter()
            .map(|n| hash_with([0, 0], Kind::Class, n))
            .collect();
        assert_eq!(fixed.len(), 1, "all collide under the fixed key");
        let keyed: Hashes = names.iter().map(|n| hash(Kind::Class, n)).collect();
        assert_eq!(
            keyed.len(),
            names.len(),
            "none collide under the process key"
        );
        // And as a set's keys, passed through, each is found at once.
        for name in &names {
            assert!(keyed.contains(&hash(Kind::Class, name)));
        }
    }

    #[test]
    fn the_key_is_the_process_s_and_changes_the_hashes() {
        assert_eq!(key(), key());
        assert_ne!(
            hash_with([1, 2], Kind::Id, "app"),
            hash_with([3, 4], Kind::Id, "app")
        );
    }
}
