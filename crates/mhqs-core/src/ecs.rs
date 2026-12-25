// SPDX-License-Identifier: Apache-2.0
//! Minimal sparse-slot ECS with generational entity handles.
//!
//! Components are stored in per-type [`ComponentStore`]s. Borrowing is checked
//! at runtime via `RefCell`, so systems join stores explicitly:
//!
//! ```ignore
//! let positions = world.components::<Position>();
//! let velocities = world.components::<Velocity>();
//! for (entity, position) in positions.iter() {
//!     if let Some(velocity) = velocities.get(entity) { /* ... */ }
//! }
//! ```

use std::any::{Any, TypeId};
use std::cell::{Ref, RefCell, RefMut};
use std::collections::HashMap;

/// A generational handle to an entity. Handles remain unique across slot reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Entity {
    index: u32,
    generation: u32,
}

impl Entity {
    pub const fn from_parts(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    pub fn index(self) -> u32 {
        self.index
    }

    pub fn generation(self) -> u32 {
        self.generation
    }

    pub fn to_bits(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }

    pub fn from_bits(bits: u64) -> Self {
        Self {
            index: bits as u32,
            generation: (bits >> 32) as u32,
        }
    }
}

struct EntityMeta {
    generation: u32,
    alive: bool,
}

trait ErasedStorage: Any {
    fn remove_entity(&mut self, index: u32) -> bool;
    fn entity_count(&self) -> usize;
    fn clear(&mut self);
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

/// Dense-array component storage keyed by entity slot index.
pub struct ComponentStore<T> {
    slots: Vec<Option<(Entity, T)>>,
    count: usize,
}

impl<T> Default for ComponentStore<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> ComponentStore<T> {
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            count: 0,
        }
    }

    pub fn insert(&mut self, entity: Entity, value: T) -> Option<T> {
        let index = entity.index() as usize;
        if index >= self.slots.len() {
            self.slots.resize_with(index + 1, || None);
        }
        let previous = self.slots[index].take().map(|(_, old)| old);
        if previous.is_none() {
            self.count += 1;
        }
        self.slots[index] = Some((entity, value));
        previous
    }

    pub fn get(&self, entity: Entity) -> Option<&T> {
        let slot = self.slots.get(entity.index() as usize)?;
        match slot {
            Some((owner, value)) if *owner == entity => Some(value),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, entity: Entity) -> Option<&mut T> {
        let slot = self.slots.get_mut(entity.index() as usize)?;
        match slot {
            Some((owner, value)) if *owner == entity => Some(value),
            _ => None,
        }
    }

    pub fn remove(&mut self, entity: Entity) -> Option<T> {
        let slot = self.slots.get_mut(entity.index() as usize)?;
        let matches = matches!(slot, Some((owner, _)) if *owner == entity);
        if matches {
            let removed = slot.take();
            self.count -= 1;
            removed.map(|(_, value)| value)
        } else {
            None
        }
    }

    pub fn contains(&self, entity: Entity) -> bool {
        self.get(entity).is_some()
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn iter(&self) -> impl Iterator<Item = (Entity, &T)> {
        self.slots
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(entity, value)| (*entity, value)))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Entity, &mut T)> {
        self.slots
            .iter_mut()
            .filter_map(|slot| slot.as_mut().map(|(entity, value)| (*entity, value)))
    }

    pub fn entities(&self) -> impl Iterator<Item = Entity> + '_ {
        self.iter().map(|(entity, _)| entity)
    }
}

impl<T: 'static> ErasedStorage for ComponentStore<T> {
    fn remove_entity(&mut self, index: u32) -> bool {
        let slot = match self.slots.get_mut(index as usize) {
            Some(slot) => slot,
            None => return false,
        };
        if slot.take().is_some() {
            self.count -= 1;
            true
        } else {
            false
        }
    }

    fn entity_count(&self) -> usize {
        self.count
    }

    fn clear(&mut self) {
        self.slots.clear();
        self.count = 0;
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// The ECS world: entity registry plus per-type component stores.
#[derive(Default)]
pub struct World {
    meta: Vec<EntityMeta>,
    free_indices: Vec<u32>,
    alive_count: u32,
    stores: HashMap<TypeId, RefCell<Box<dyn ErasedStorage>>>,
    next_generation: u32,
}

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a component type before use. Idempotent.
    pub fn register<T: 'static>(&mut self) {
        self.stores
            .entry(TypeId::of::<T>())
            .or_insert_with(|| RefCell::new(Box::new(ComponentStore::<T>::new())));
    }

    pub fn create_entity(&mut self) -> Entity {
        if let Some(index) = self.free_indices.pop() {
            let meta = &mut self.meta[index as usize];
            meta.alive = true;
            self.alive_count += 1;
            Entity {
                index,
                generation: meta.generation,
            }
        } else {
            let index = self.meta.len() as u32;
            assert!(index < u32::MAX, "entity index overflow");
            self.meta.push(EntityMeta {
                generation: 1,
                alive: true,
            });
            self.alive_count += 1;
            Entity {
                index,
                generation: 1,
            }
        }
    }

    pub fn despawn(&mut self, entity: Entity) -> bool {
        if !self.is_alive(entity) {
            return false;
        }
        let index = entity.index() as usize;
        for store in self.stores.values() {
            store.borrow_mut().remove_entity(entity.index());
        }
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let meta = &mut self.meta[index];
        meta.alive = false;
        meta.generation = meta.generation.wrapping_add(1).max(1);
        self.free_indices.push(entity.index());
        self.alive_count -= 1;
        true
    }

    pub fn is_alive(&self, entity: Entity) -> bool {
        self.meta
            .get(entity.index() as usize)
            .map(|meta| meta.alive && meta.generation == entity.generation)
            .unwrap_or(false)
    }

    pub fn entity_count(&self) -> u32 {
        self.alive_count
    }

    pub fn entities(&self) -> Vec<Entity> {
        self.meta
            .iter()
            .enumerate()
            .filter(|(_, meta)| meta.alive)
            .map(|(index, meta)| Entity {
                index: index as u32,
                generation: meta.generation,
            })
            .collect()
    }

    fn store_cell<T: 'static>(&self) -> &RefCell<Box<dyn ErasedStorage>> {
        self.stores.get(&TypeId::of::<T>()).unwrap_or_else(|| {
            panic!(
                "component type `{}` is not registered; call World::register first",
                std::any::type_name::<T>()
            )
        })
    }

    pub fn insert<T: 'static>(&mut self, entity: Entity, value: T) -> Option<T> {
        assert!(
            self.is_alive(entity),
            "cannot insert component on dead entity {entity:?}"
        );
        let mut store = self.store_cell::<T>().borrow_mut();
        store
            .as_any_mut()
            .downcast_mut::<ComponentStore<T>>()
            .expect("component store type mismatch")
            .insert(entity, value)
    }

    pub fn remove<T: 'static>(&mut self, entity: Entity) -> Option<T> {
        let mut store = self.store_cell::<T>().borrow_mut();
        store
            .as_any_mut()
            .downcast_mut::<ComponentStore<T>>()
            .expect("component store type mismatch")
            .remove(entity)
    }

    pub fn has<T: 'static>(&self, entity: Entity) -> bool {
        self.components::<T>().contains(entity)
    }

    /// Shared borrow of a component store.
    pub fn components<T: 'static>(&self) -> Ref<'_, ComponentStore<T>> {
        Ref::map(self.store_cell::<T>().borrow(), |store| {
            store
                .as_any()
                .downcast_ref::<ComponentStore<T>>()
                .expect("component store type mismatch")
        })
    }

    /// Mutable borrow of a component store.
    pub fn components_mut<T: 'static>(&self) -> RefMut<'_, ComponentStore<T>> {
        RefMut::map(self.store_cell::<T>().borrow_mut(), |store| {
            store
                .as_any_mut()
                .downcast_mut::<ComponentStore<T>>()
                .expect("component store type mismatch")
        })
    }

    /// Entity count in a component store (0 if type is unregistered).
    pub fn component_count<T: 'static>(&self) -> usize {
        self.stores
            .get(&TypeId::of::<T>())
            .map(|cell| cell.borrow().entity_count())
            .unwrap_or(0)
    }

    /// Remove all entities and components, keeping registered stores.
    pub fn clear(&mut self) {
        for store in self.stores.values() {
            store.borrow_mut().clear();
        }
        self.meta.clear();
        self.free_indices.clear();
        self.alive_count = 0;
        self.next_generation = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Position(f32, f32);
    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Velocity(f32, f32);
    #[derive(Debug, Clone, PartialEq)]
    struct Name(&'static str);

    #[test]
    fn create_insert_query_join() {
        let mut world = World::new();
        world.register::<Position>();
        world.register::<Velocity>();
        let a = world.create_entity();
        let b = world.create_entity();
        world.insert(a, Position(1.0, 2.0));
        world.insert(a, Velocity(0.5, 0.0));
        world.insert(b, Position(3.0, 4.0));

        let positions = world.components::<Position>();
        let velocities = world.components::<Velocity>();
        let mut moved = 0;
        for (entity, pos) in positions.iter() {
            if let Some(vel) = velocities.get(entity) {
                assert_eq!(entity, a);
                assert_eq!((pos.0 + vel.0, pos.1 + vel.1), (1.5, 2.0));
                moved += 1;
            }
        }
        assert_eq!(moved, 1);
        assert_eq!(positions.len(), 2);
        assert_eq!(velocities.len(), 1);
    }

    #[test]
    fn despawn_invalidates_and_cleans_components() {
        let mut world = World::new();
        world.register::<Position>();
        world.register::<Name>();
        let e = world.create_entity();
        world.insert(e, Position(7.0, 8.0));
        world.insert(e, Name("chef"));
        assert!(world.despawn(e));
        assert!(!world.is_alive(e));
        assert!(world.components::<Position>().get(e).is_none());
        assert_eq!(world.component_count::<Position>(), 0);
        assert_eq!(world.component_count::<Name>(), 0);
        assert!(!world.despawn(e));
        // Inserting on a stale handle must panic (debug assertion via #[should_panic] in separate test).
        assert!(world.entities().is_empty());
    }

    #[test]
    #[should_panic(expected = "dead entity")]
    fn insert_on_dead_entity_panics() {
        let mut world = World::new();
        world.register::<Position>();
        let e = world.create_entity();
        world.despawn(e);
        world.insert(e, Position(0.0, 0.0));
    }

    #[test]
    fn slot_reuse_bumps_generation() {
        let mut world = World::new();
        world.register::<Position>();
        let first = world.create_entity();
        world.insert(first, Position(1.0, 1.0));
        world.despawn(first);
        let second = world.create_entity();
        assert_eq!(second.index(), first.index());
        assert_ne!(second.generation(), first.generation());
        assert!(!world.is_alive(first));
        assert!(world.is_alive(second));
        assert!(world.components::<Position>().get(first).is_none());
        world.insert(second, Position(2.0, 2.0));
        assert_eq!(world.component_count::<Position>(), 1);
    }

    #[test]
    fn mutable_iteration_updates_components() {
        let mut world = World::new();
        world.register::<Position>();
        for i in 0..4 {
            let e = world.create_entity();
            world.insert(e, Position(i as f32, 0.0));
        }
        for (_, pos) in world.components_mut::<Position>().iter_mut() {
            pos.0 *= 10.0;
        }
        let positions = world.components::<Position>();
        let values: Vec<f32> = positions.iter().map(|(_, p)| p.0).collect();
        assert_eq!(values, vec![0.0, 10.0, 20.0, 30.0]);
    }

    #[test]
    fn replacing_component_keeps_count() {
        let mut world = World::new();
        world.register::<Position>();
        let e = world.create_entity();
        assert_eq!(world.insert(e, Position(1.0, 1.0)), None);
        assert_eq!(
            world.insert(e, Position(2.0, 2.0)),
            Some(Position(1.0, 1.0))
        );
        assert_eq!(world.component_count::<Position>(), 1);
    }
}
