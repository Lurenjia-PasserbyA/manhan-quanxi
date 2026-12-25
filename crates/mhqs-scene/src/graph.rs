// SPDX-License-Identifier: Apache-2.0
//! ECS-backed scene graph with parent/child transforms and visibility.

use glam::Mat4;
use mhqs_core::{Entity, World};
use thiserror::Error;

use crate::transform::Transform;

/// Scene graph node stored as an ECS component.
#[derive(Debug, Clone)]
pub struct SceneNode {
    pub parent: Option<Entity>,
    pub children: Vec<Entity>,
    pub local: Transform,
    pub visible: bool,
}

/// Computed world-space transform and effective visibility.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlobalTransform {
    pub matrix: Mat4,
    pub visible: bool,
}

impl Default for GlobalTransform {
    fn default() -> Self {
        Self {
            matrix: Mat4::IDENTITY,
            visible: true,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SceneError {
    #[error("entity {0:?} is not alive")]
    DeadEntity(Entity),
    #[error("setting parent {parent:?} for {child:?} would create a cycle")]
    Cycle { child: Entity, parent: Entity },
    #[error("entity {0:?} has no SceneNode component")]
    MissingNode(Entity),
}

/// Register scene graph components in the ECS world. Idempotent.
pub fn register(world: &mut World) {
    world.register::<SceneNode>();
    world.register::<GlobalTransform>();
}

/// Spawn a scene node, optionally parented to an existing node.
pub fn spawn_node(world: &mut World, local: Transform, parent: Option<Entity>) -> Entity {
    let entity = world.create_entity();
    world.insert(
        entity,
        SceneNode {
            parent: None,
            children: Vec::new(),
            local,
            visible: true,
        },
    );
    world.insert(entity, GlobalTransform::default());
    if let Some(parent) = parent {
        if set_parent(world, entity, Some(parent)).is_err() {
            world.despawn(entity);
            panic!("failed to attach {entity:?} to parent {parent:?}");
        }
    }
    entity
}

/// Re-parent a node while rejecting cycles and dead handles.
pub fn set_parent(
    world: &World,
    child: Entity,
    new_parent: Option<Entity>,
) -> Result<(), SceneError> {
    if !world.is_alive(child) {
        return Err(SceneError::DeadEntity(child));
    }
    let old_parent = {
        let nodes = world.components::<SceneNode>();
        let node = nodes.get(child).ok_or(SceneError::MissingNode(child))?;
        node.parent
    };
    if old_parent == new_parent {
        return Ok(());
    }
    if let Some(parent) = new_parent {
        if !world.is_alive(parent) {
            return Err(SceneError::DeadEntity(parent));
        }
        if parent == child {
            return Err(SceneError::Cycle { child, parent });
        }
        {
            let nodes = world.components::<SceneNode>();
            let mut cursor = Some(parent);
            while let Some(current) = cursor {
                if current == child {
                    return Err(SceneError::Cycle { child, parent });
                }
                cursor = nodes.get(current).and_then(|node| node.parent);
            }
        }
    }
    {
        let mut nodes = world.components_mut::<SceneNode>();
        if let Some(old) = old_parent {
            if let Some(old_node) = nodes.get_mut(old) {
                old_node.children.retain(|c| *c != child);
            }
        }
        if let Some(parent) = new_parent {
            if let Some(parent_node) = nodes.get_mut(parent) {
                if !parent_node.children.contains(&child) {
                    parent_node.children.push(child);
                }
            }
        }
        if let Some(node) = nodes.get_mut(child) {
            node.parent = new_parent;
        }
    }
    Ok(())
}

/// Remove a node from its parent's child list and despawn it.
pub fn despawn_node(world: &mut World, entity: Entity) -> bool {
    if !world.is_alive(entity) {
        return false;
    }
    let (parent, children) = {
        let nodes = world.components::<SceneNode>();
        match nodes.get(entity) {
            Some(node) => (node.parent, node.children.clone()),
            None => (None, Vec::new()),
        }
    };
    if let Some(parent) = parent {
        let mut nodes = world.components_mut::<SceneNode>();
        if let Some(parent_node) = nodes.get_mut(parent) {
            parent_node.children.retain(|c| *c != entity);
        }
    }
    // Detach remaining children to root so they stay valid.
    {
        let mut nodes = world.components_mut::<SceneNode>();
        for child in children {
            if let Some(child_node) = nodes.get_mut(child) {
                child_node.parent = None;
            }
        }
    }
    world.despawn(entity)
}

fn compute_node(world: &World, entity: Entity, parent_matrix: Mat4, parent_visible: bool) {
    let Some((children, world_matrix, visible)) = ({
        let nodes = world.components::<SceneNode>();
        nodes.get(entity).map(|node| {
            let matrix = parent_matrix * node.local.matrix();
            let visible = parent_visible && node.visible;
            (node.children.clone(), matrix, visible)
        })
    }) else {
        return;
    };

    {
        let mut globals = world.components_mut::<GlobalTransform>();
        if let Some(global) = globals.get_mut(entity) {
            global.matrix = world_matrix;
            global.visible = visible;
        }
    }

    for child in children {
        compute_node(world, child, world_matrix, visible);
    }
}

/// Recompute [`GlobalTransform`] for every node, parent before child.
pub fn update_transforms(world: &World) {
    let roots: Vec<Entity> = {
        let nodes = world.components::<SceneNode>();
        nodes
            .iter()
            .filter(|(_, node)| node.parent.is_none())
            .map(|(entity, _)| entity)
            .collect()
    };
    for root in roots {
        compute_node(world, root, Mat4::IDENTITY, true);
    }
}

/// Read the computed world transform for an entity.
pub fn global_transform(world: &World, entity: Entity) -> Option<GlobalTransform> {
    world.components::<GlobalTransform>().get(entity).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::Transform;
    use glam::{Quat, Vec3};
    use std::f32::consts::FRAC_PI_2;

    fn world() -> World {
        let mut w = World::new();
        register(&mut w);
        w
    }

    #[test]
    fn child_world_transform_composes_parent() {
        let mut w = world();
        let parent = spawn_node(
            &mut w,
            Transform::from_trs(
                Vec3::new(10.0, 0.0, 0.0),
                Quat::from_rotation_y(FRAC_PI_2),
                Vec3::ONE,
            ),
            None,
        );
        let child = spawn_node(&mut w, Transform::from_xyz(0.0, 2.0, -3.0), Some(parent));
        update_transforms(&w);
        let pg = global_transform(&w, parent).unwrap();
        let cg = global_transform(&w, child).unwrap();
        // Rotate (0,2,-3) by 90° around Y: x' = z? For Quat::from_rotation_y(+90°):
        // (x, z) -> (z, -x) => (0,2,-3) -> (-3,2,0); plus parent (10,0,0) => (7,2,0)
        let p = cg.matrix.transform_point3(Vec3::ZERO);
        assert!((p - Vec3::new(7.0, 2.0, 0.0)).length() < 1e-4, "got {p:?}");
        assert!(pg.visible);
        assert!(cg.visible);
        let parent_local = pg.matrix * Transform::from_xyz(0.0, 2.0, -3.0).matrix();
        assert!((cg.matrix - parent_local)
            .to_cols_array()
            .iter()
            .all(|v| v.abs() < 1e-4));
    }

    #[test]
    fn visibility_propagates_to_descendants() {
        let mut w = world();
        let root = spawn_node(&mut w, Transform::IDENTITY, None);
        let mid = spawn_node(&mut w, Transform::IDENTITY, Some(root));
        let leaf = spawn_node(&mut w, Transform::IDENTITY, Some(mid));
        update_transforms(&w);
        assert!(global_transform(&w, leaf).unwrap().visible);
        w.components_mut::<SceneNode>()
            .get_mut(mid)
            .unwrap()
            .visible = false;
        update_transforms(&w);
        assert!(!global_transform(&w, mid).unwrap().visible);
        assert!(!global_transform(&w, leaf).unwrap().visible);
        w.components_mut::<SceneNode>()
            .get_mut(mid)
            .unwrap()
            .visible = true;
        update_transforms(&w);
        assert!(global_transform(&w, leaf).unwrap().visible);
    }

    #[test]
    fn reparent_updates_children_lists() {
        let mut w = world();
        let a = spawn_node(&mut w, Transform::IDENTITY, None);
        let b = spawn_node(&mut w, Transform::IDENTITY, None);
        let child = spawn_node(&mut w, Transform::IDENTITY, Some(a));
        set_parent(&w, child, Some(b)).unwrap();
        let nodes = w.components::<SceneNode>();
        assert!(nodes.get(a).unwrap().children.is_empty());
        assert_eq!(nodes.get(b).unwrap().children, vec![child]);
        assert_eq!(nodes.get(child).unwrap().parent, Some(b));
        drop(nodes);
        set_parent(&w, child, None).unwrap();
        let nodes = w.components::<SceneNode>();
        assert!(nodes.get(b).unwrap().children.is_empty());
        assert_eq!(nodes.get(child).unwrap().parent, None);
    }

    #[test]
    fn cycle_is_rejected() {
        let mut w = world();
        let a = spawn_node(&mut w, Transform::IDENTITY, None);
        let b = spawn_node(&mut w, Transform::IDENTITY, Some(a));
        let err = set_parent(&w, a, Some(b)).unwrap_err();
        assert_eq!(
            err,
            SceneError::Cycle {
                child: a,
                parent: b
            }
        );
        let err = set_parent(&w, a, Some(a)).unwrap_err();
        assert_eq!(
            err,
            SceneError::Cycle {
                child: a,
                parent: a
            }
        );
        update_transforms(&w);
    }

    #[test]
    fn despawn_detaches_children() {
        let mut w = world();
        let parent = spawn_node(&mut w, Transform::IDENTITY, None);
        let child = spawn_node(&mut w, Transform::from_xyz(1.0, 0.0, 0.0), Some(parent));
        assert!(despawn_node(&mut w, parent));
        assert!(!w.is_alive(parent));
        assert!(w.is_alive(child));
        assert_eq!(w.components::<SceneNode>().get(child).unwrap().parent, None);
        update_transforms(&w);
        let g = global_transform(&w, child).unwrap();
        assert_eq!(
            g.matrix.transform_point3(Vec3::ZERO),
            Vec3::new(1.0, 0.0, 0.0)
        );
    }
}
