//! The vectors made so far, in memory and in a file. The file has no text: a
//! vector is found by the hash of its text.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

/// The numbers of one vector.
pub const SIZE: usize = 1024;
const KEY: usize = 16;
const RECORD: usize = KEY + SIZE;
/// A larger file loses its older half when it is read: about 60 000 texts.
const MOST: usize = 60_000;

pub type Key = u128;

/// FNV-1a: the same in every build, unlike the standard library's.
pub fn key(text: &str) -> Key {
    text.bytes().fold(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d, |h, b| {
        (h ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b)
    })
}

/// A vector in 8 bits a number. Its length is lost, but only its direction
/// counts.
pub struct Vector {
    numbers: Box<[i8]>,
    length: f32,
}

impl Vector {
    pub fn new(of: &[f32]) -> Vector {
        let most = of.iter().fold(0.0_f32, |m, x| m.max(x.abs())).max(f32::MIN_POSITIVE);
        #[expect(clippy::cast_possible_truncation, reason = "from -127 to 127")]
        Vector::read(of.iter().map(|x| (x / most * 127.0).round() as i8).collect())
    }

    fn read(numbers: Box<[i8]>) -> Vector {
        let length = numbers.iter().map(|x| f32::from(*x).powi(2)).sum::<f32>().sqrt();
        Vector { numbers, length }
    }

    pub fn cosine(&self, other: &Vector) -> f32 {
        let dot: f32 = self
            .numbers
            .iter()
            .zip(&other.numbers)
            .map(|(a, b)| f32::from(*a) * f32::from(*b))
            .sum();
        dot / (self.length * other.length).max(f32::MIN_POSITIVE)
    }
}

#[derive(Default)]
pub struct Vectors {
    of: HashMap<Key, Vector>,
    /// None: they are only kept in memory.
    file: Option<File>,
}

impl Vectors {
    /// Reads the file, and keeps it open to add to it. Only one process may
    /// have it. One that cannot be used is done without.
    pub fn open(path: &Path) -> Vectors {
        let mut bytes = Vec::new();
        if let Ok(mut f) = File::open(path) {
            let _ = f.read_to_end(&mut bytes);
        }
        // A last one that was not written whole goes too.
        let whole = bytes.len() / RECORD;
        let from = if whole > MOST { whole - MOST / 2 } else { 0 };
        let kept = &bytes[from * RECORD..whole * RECORD];
        if kept.len() < bytes.len() {
            let new = path.with_extension("new");
            let _ = std::fs::write(&new, kept).and_then(|()| std::fs::rename(&new, path));
        }
        let of = kept
            .as_chunks::<RECORD>()
            .0
            .iter()
            .filter_map(|r| {
                let (k, v) = r.split_first_chunk::<KEY>()?;
                let numbers = v.iter().map(|b| b.cast_signed()).collect();
                Some((Key::from_le_bytes(*k), Vector::read(numbers)))
            })
            .collect();
        let file = OpenOptions::new().create(true).append(true).open(path).ok();
        Vectors { of, file }
    }

    pub fn get(&self, key: Key) -> Option<&Vector> {
        self.of.get(&key)
    }

    pub fn add(&mut self, key: Key, made: &[f32]) {
        let v = Vector::new(made);
        if made.len() == SIZE
            && let Some(f) = &mut self.file
        {
            let mut record = key.to_le_bytes().to_vec();
            record.extend(v.numbers.iter().map(|x| x.cast_unsigned()));
            let _ = f.write_all(&record);
        }
        self.of.insert(key, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(step: f32) -> Vec<f32> {
        (0..1024_u16).map(|i| (f32::from(i) * step).sin() / 30.0).collect()
    }

    #[test]
    fn eight_bits_keep_the_cosine() {
        let (a, b) = (wave(0.1), wave(0.1003));
        let exact = crate::domain::classify::cosine(&a, &b);
        let near = Vector::new(&a).cosine(&Vector::new(&b));
        assert!(exact > 0.5 && (exact - near).abs() < 0.005, "{exact} {near}");
        assert_eq!(Vector::new(&[0.0; 4]).cosine(&Vector::new(&[1.0; 4])), 0.0);
    }

    #[test]
    fn a_file_keeps_them_and_a_torn_end_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v");
        let mut v = Vectors::open(&path);
        v.add(key("a"), &wave(0.1));
        v.add(key("b"), &wave(0.2));
        drop(v);
        let mut bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 2 * RECORD);
        bytes.extend([1, 2, 3]);
        std::fs::write(&path, bytes).unwrap();
        let mut v = Vectors::open(&path);
        v.add(key("c"), &wave(0.3));
        drop(v);
        let v = Vectors::open(&path);
        let same = v.get(key("a")).unwrap().cosine(&Vector::new(&wave(0.1)));
        assert!(same > 0.999, "{same}");
        assert!(v.get(key("c")).is_some() && v.get(key("d")).is_none());
    }

    #[test]
    fn the_hash_is_the_published_one() {
        assert_eq!(key(""), 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d);
        assert_eq!(key("a"), 0xd228_cb69_6f1a_8caf_7891_2b70_4e4a_8964);
    }
}
