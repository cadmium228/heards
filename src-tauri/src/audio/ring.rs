//! Кольцевой буфер на одного писателя и одного читателя без блокировок.
//! Пишет поток захвата звука, читает поток слушателя.

use std::{
    cell::UnsafeCell,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
};

struct Inner {
    buffer: UnsafeCell<Box<[f32]>>,
    mask: usize,
    capacity: usize,
    write: AtomicUsize,
    read: AtomicUsize,
}

// Указатели записи и чтения принадлежат разным потокам, области не пересекаются.
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

#[derive(Clone)]
pub struct SharedRing {
    inner: Arc<Inner>,
}

impl SharedRing {
    /// Ёмкость округляется вверх до степени двойки.
    pub fn new(min_capacity: usize) -> Self {
        let capacity = min_capacity.max(2).next_power_of_two();
        SharedRing {
            inner: Arc::new(Inner {
                buffer: UnsafeCell::new(vec![0.0; capacity].into_boxed_slice()),
                mask: capacity - 1,
                capacity,
                write: AtomicUsize::new(0),
                read: AtomicUsize::new(0),
            }),
        }
    }

    /// Записывает отсчёты; то, что не поместилось, теряется. Возвращает число записанных.
    pub fn write(&self, samples: &[f32]) -> usize {
        let inner = &self.inner;
        let read = inner.read.load(Ordering::Acquire);
        let write = inner.write.load(Ordering::Relaxed);
        let free = inner.capacity - (write - read);
        let count = samples.len().min(free);
        let buffer = unsafe { &mut *inner.buffer.get() };
        for (index, sample) in samples[..count].iter().enumerate() {
            buffer[(write + index) & inner.mask] = *sample;
        }
        inner.write.store(write + count, Ordering::Release);
        count
    }

    /// Переносит всё накопленное в `out` и возвращает число отсчётов.
    pub fn drain(&self, out: &mut Vec<f32>) -> usize {
        let inner = &self.inner;
        let read = inner.read.load(Ordering::Relaxed);
        let write = inner.write.load(Ordering::Acquire);
        let count = write - read;
        let buffer = unsafe { &*inner.buffer.get() };
        out.reserve(count);
        for index in 0..count {
            out.push(buffer[(read + index) & inner.mask]);
        }
        inner.read.store(write, Ordering::Release);
        count
    }

    pub fn clear(&self) {
        let write = self.inner.write.load(Ordering::Acquire);
        self.inner.read.store(write, Ordering::Release);
    }

    pub fn available(&self) -> usize {
        self.inner.write.load(Ordering::Acquire) - self.inner.read.load(Ordering::Acquire)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_preserves_order() {
        let ring = SharedRing::new(1000);
        assert_eq!(
            ring.write(&(0..300).map(|n| n as f32).collect::<Vec<_>>()),
            300
        );
        let mut out = Vec::new();
        assert_eq!(ring.drain(&mut out), 300);
        assert_eq!(out[299], 299.0);
        assert_eq!(ring.available(), 0);
        assert_eq!(ring.drain(&mut out), 0);
    }

    #[test]
    fn overflow_is_dropped_not_overwritten() {
        let ring = SharedRing::new(8);
        assert_eq!(ring.write(&vec![1.0; 6]), 6);
        assert_eq!(ring.write(&vec![2.0; 6]), 2);
        let mut out = Vec::new();
        ring.drain(&mut out);
        assert_eq!(out, vec![1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 2.0, 2.0]);
        assert_eq!(ring.write(&vec![3.0; 3]), 3);
    }
}
