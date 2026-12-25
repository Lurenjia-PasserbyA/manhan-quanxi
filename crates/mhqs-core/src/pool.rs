// SPDX-License-Identifier: Apache-2.0
//! Fixed-capacity object pool with deterministic slot reuse.

/// A pool of reusable objects addressed by stable slot indices.
pub struct ObjectPool<T> {
    slots: Vec<Option<T>>,
    in_use: Vec<bool>,
    free: Vec<usize>,
    factory: Box<dyn FnMut() -> T>,
    reset: Box<dyn FnMut(&mut T)>,
    capacity: usize,
    active: usize,
    reuse_hits: u64,
    allocations: u64,
}

impl<T> ObjectPool<T> {
    /// Create a pool that allocates lazily up to `capacity` objects.
    pub fn new(
        capacity: usize,
        factory: impl FnMut() -> T + 'static,
        reset: impl FnMut(&mut T) + 'static,
    ) -> Self {
        Self {
            slots: Vec::new(),
            in_use: Vec::new(),
            free: Vec::new(),
            factory: Box::new(factory),
            reset: Box::new(reset),
            capacity,
            active: 0,
            reuse_hits: 0,
            allocations: 0,
        }
    }

    /// Acquire a slot, reusing a released object when possible.
    pub fn acquire(&mut self) -> Option<usize> {
        if let Some(slot) = self.free.pop() {
            if let Some(item) = self.slots.get_mut(slot).and_then(|s| s.as_mut()) {
                (self.reset)(item);
            }
            self.in_use[slot] = true;
            self.active += 1;
            self.reuse_hits += 1;
            return Some(slot);
        }
        if self.slots.len() >= self.capacity {
            return None;
        }
        let slot = self.slots.len();
        self.slots.push(Some((self.factory)()));
        self.in_use.push(true);
        self.active += 1;
        self.allocations += 1;
        Some(slot)
    }

    /// Release a slot back to the pool and reset its object.
    pub fn release(&mut self, slot: usize) -> bool {
        let Some(in_use) = self.in_use.get_mut(slot) else {
            return false;
        };
        if !*in_use {
            return false;
        }
        *in_use = false;
        if let Some(item) = self.slots.get_mut(slot).and_then(|entry| entry.as_mut()) {
            (self.reset)(item);
        }
        self.free.push(slot);
        self.active -= 1;
        true
    }

    pub fn get(&self, slot: usize) -> Option<&T> {
        if !*self.in_use.get(slot)? {
            return None;
        }
        self.slots.get(slot).and_then(|entry| entry.as_ref())
    }

    pub fn get_mut(&mut self, slot: usize) -> Option<&mut T> {
        if !*self.in_use.get(slot)? {
            return None;
        }
        self.slots.get_mut(slot).and_then(|entry| entry.as_mut())
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn active(&self) -> usize {
        self.active
    }

    pub fn total_slots(&self) -> usize {
        self.slots.len()
    }

    pub fn reuse_hits(&self) -> u64 {
        self.reuse_hits
    }

    pub fn allocations(&self) -> u64 {
        self.allocations
    }

    pub fn available(&self) -> usize {
        self.capacity - self.active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default)]
    struct Bullet {
        id: u32,
        life: u32,
        dirty: bool,
    }

    #[test]
    fn reuse_released_slots_and_resets() {
        let mut next_id = 0u32;
        let mut pool = ObjectPool::new(
            2,
            move || {
                next_id += 1;
                Bullet {
                    id: next_id,
                    life: 10,
                    dirty: false,
                }
            },
            |b| {
                b.life = 0;
                b.dirty = true;
            },
        );

        let a = pool.acquire().unwrap();
        let b = pool.acquire().unwrap();
        assert_eq!(pool.acquire(), None, "capacity of 2 must be enforced");
        assert_eq!(pool.active(), 2);
        pool.get_mut(a).unwrap().life = 3;
        assert!(pool.release(a));
        assert!(!pool.release(a), "double release is rejected");
        assert_eq!(pool.active(), 1);

        let c = pool.acquire().unwrap();
        assert_eq!(c, a, "LIFO reuse of most recently released slot");
        let reused = pool.get(c).unwrap();
        assert_eq!(reused.id, 1, "same object reused, factory not called");
        assert_eq!(reused.life, 0);
        assert!(reused.dirty);
        assert_eq!(pool.reuse_hits(), 1);
        assert_eq!(pool.allocations(), 2);
        assert_eq!(pool.get(b).unwrap().id, 2);
    }

    #[test]
    fn release_unknown_slot_is_false() {
        let mut pool = ObjectPool::<u32>::new(1, || 0, |_| {});
        assert!(!pool.release(0));
        assert!(!pool.release(9));
    }
}
