//! A list in chunks of `CHUNK_LEN` items: a long list grows a chunk at a
//! time instead of copying itself into one larger allocation.

use std::ops::Index;

const SHIFT: u32 = 16;
const CHUNK_LEN: usize = 1 << SHIFT;
const MASK: usize = CHUNK_LEN - 1;

/// Chunk 0 grows as a `Vec` does, so a short list holds about what it
/// stores; every later chunk is allocated whole.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SegVec<T> {
    chunks: Vec<Vec<T>>,
}

impl<T> Default for SegVec<T> {
    fn default() -> Self {
        Self { chunks: Vec::new() }
    }
}

impl<T> SegVec<T> {
    pub(crate) fn len(&self) -> usize {
        self.chunks
            .last()
            .map_or(0, |last| (self.chunks.len() - 1) * CHUNK_LEN + last.len())
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub(crate) fn push(&mut self, value: T) {
        match self.chunks.last_mut() {
            Some(last) if last.len() < CHUNK_LEN => last.push(value),
            full => {
                let mut chunk = match full {
                    Some(_) => Vec::with_capacity(CHUNK_LEN),
                    None => Vec::new(),
                };
                chunk.push(value);
                self.chunks.push(chunk);
            }
        }
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = &T> {
        self.chunks.iter().flatten()
    }

    pub(crate) fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.chunks.iter_mut().flatten()
    }
}

impl<T> Index<usize> for SegVec<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        &self.chunks[i >> SHIFT][i & MASK]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_about_a_chunk_boundary_index_every_item() {
        for n in [0, 1, CHUNK_LEN - 1, CHUNK_LEN, CHUNK_LEN + 1] {
            let mut v = SegVec::default();
            for i in 0..n {
                v.push(i as u32);
            }
            assert_eq!((v.len(), v.is_empty()), (n, n == 0));
            assert_eq!(v.chunks.len(), n.div_ceil(CHUNK_LEN));
            // Only chunk 0 grows; a later one is allocated whole.
            assert!(v.chunks.iter().skip(1).all(|c| c.capacity() == CHUNK_LEN));
            assert!(v.iter().copied().eq(0..n as u32));
            if let Some(last) = n.checked_sub(1) {
                assert_eq!((v[0], v[last]), (0, last as u32));
            }
            for x in v.iter_mut() {
                *x += 1;
            }
            assert!(v.iter().copied().eq(1..=n as u32), "{n} items");
        }
    }
}
