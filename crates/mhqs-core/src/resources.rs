// SPDX-License-Identifier: Apache-2.0
//! Type-indexed resource container shared by systems.

use std::any::{Any, TypeId};
use std::collections::HashMap;

/// A type-erased map of long-lived engine resources.
#[derive(Default)]
pub struct Resources {
    map: HashMap<TypeId, Box<dyn Any>>,
}

impl Resources {
    pub fn new() -> Self {
        Self::default()
    }

    /// Insert a resource, returning the previous value if it existed.
    pub fn insert<T: 'static>(&mut self, value: T) -> Option<T> {
        self.map
            .insert(TypeId::of::<T>(), Box::new(value))
            .and_then(|old| old.downcast::<T>().ok())
            .map(|boxed| *boxed)
    }

    /// Insert a resource only if it is not present yet.
    pub fn insert_if_absent<T: 'static>(&mut self, value: T) {
        self.map
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(value));
    }

    pub fn get<T: 'static>(&self) -> Option<&T> {
        self.map
            .get(&TypeId::of::<T>())
            .and_then(|boxed| boxed.downcast_ref::<T>())
    }

    pub fn get_mut<T: 'static>(&mut self) -> Option<&mut T> {
        self.map
            .get_mut(&TypeId::of::<T>())
            .and_then(|boxed| boxed.downcast_mut::<T>())
    }

    pub fn remove<T: 'static>(&mut self) -> Option<T> {
        self.map
            .remove(&TypeId::of::<T>())
            .and_then(|boxed| boxed.downcast::<T>().ok())
            .map(|boxed| *boxed)
    }

    pub fn contains<T: 'static>(&self) -> bool {
        self.map.contains_key(&TypeId::of::<T>())
    }

    /// Fetch a resource, inserting `T::default()` when missing.
    pub fn get_or_default<T: 'static + Default>(&mut self) -> &mut T {
        if !self.contains::<T>() {
            self.insert(T::default());
        }
        self.get_mut::<T>().expect("resource was just inserted")
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    struct Counter(u32);

    #[test]
    fn insert_get_replace_remove() {
        let mut res = Resources::new();
        assert!(res.is_empty());
        assert_eq!(res.insert(Counter(1)), None);
        assert_eq!(res.get::<Counter>(), Some(&Counter(1)));
        assert_eq!(res.insert(Counter(2)), Some(Counter(1)));
        res.get_mut::<Counter>().unwrap().0 += 5;
        assert_eq!(res.get::<Counter>(), Some(&Counter(7)));
        assert!(res.contains::<Counter>());
        assert_eq!(res.remove::<Counter>(), Some(Counter(7)));
        assert_eq!(res.get::<Counter>(), None);
    }

    #[test]
    fn insert_if_absent_and_default() {
        let mut res = Resources::new();
        res.insert_if_absent(3u32);
        res.insert_if_absent(9u32);
        assert_eq!(res.get::<u32>(), Some(&3));
        let v = res.get_or_default::<Vec<String>>();
        v.push("a".into());
        assert_eq!(res.get::<Vec<String>>().unwrap().len(), 1);
    }
}
