// SPDX-License-Identifier: Apache-2.0
//! Simple typed event queue used for frame/tick scoped message passing.

/// A FIFO queue of events of type `T`.
///
/// Producers call [`EventQueue::send`]; consumers drain with
/// [`EventQueue::drain`] once per tick or frame. Ordering is FIFO and fully
/// deterministic.
#[derive(Debug, Clone)]
pub struct EventQueue<T> {
    pending: Vec<T>,
}

impl<T> Default for EventQueue<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> EventQueue<T> {
    pub fn new() -> Self {
        Self {
            pending: Vec::new(),
        }
    }

    pub fn send(&mut self, event: T) {
        self.pending.push(event);
    }

    pub fn extend<I: IntoIterator<Item = T>>(&mut self, events: I) {
        self.pending.extend(events);
    }

    /// Read the queued events without removing them.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.pending.iter()
    }

    /// Remove and return all queued events in FIFO order.
    pub fn drain(&mut self) -> impl Iterator<Item = T> + '_ {
        self.pending.drain(..)
    }

    /// Take all queued events into a vector.
    pub fn take(&mut self) -> Vec<T> {
        std::mem::take(&mut self.pending)
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn clear(&mut self) {
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_order_and_drain() {
        let mut queue: EventQueue<u32> = EventQueue::new();
        queue.send(3);
        queue.send(1);
        queue.send(2);
        assert_eq!(queue.len(), 3);
        assert_eq!(queue.iter().copied().collect::<Vec<_>>(), vec![3, 1, 2]);
        assert_eq!(queue.drain().collect::<Vec<_>>(), vec![3, 1, 2]);
        assert!(queue.is_empty());
        queue.extend([7, 8]);
        assert_eq!(queue.take(), vec![7, 8]);
        assert!(queue.is_empty());
    }
}
