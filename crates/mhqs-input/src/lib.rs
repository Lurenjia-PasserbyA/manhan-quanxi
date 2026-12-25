// SPDX-License-Identifier: Apache-2.0
//! Engine-agnostic keyboard/mouse input state, action mapping and edge detection.

use std::collections::{HashMap, HashSet};

use glam::Vec2;

/// Logical keys used by the game. The client maps windowing key codes into these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    W,
    A,
    S,
    D,
    E,
    R,
    Q,
    G,
    F,
    Tab,
    Digit1,
    Digit2,
    Digit3,
    Escape,
    Space,
    Shift,
    Up,
    Down,
    Left,
    Right,
}

/// Game actions decoupled from physical keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    MoveForward,
    MoveBackward,
    MoveLeft,
    MoveRight,
    Interact,
    NextIngredient,
    NextView,
    ViewFirstPerson,
    ViewThirdPerson,
    ViewTopDown,
    CycleQuality,
    ToggleDebug,
    Quit,
}

/// Key bindings per action.
#[derive(Debug, Clone)]
pub struct ActionMap {
    bindings: HashMap<Action, Vec<Key>>,
}

impl Default for ActionMap {
    fn default() -> Self {
        let mut map = Self {
            bindings: HashMap::new(),
        };
        let bindings: [(Action, &[Key]); 14] = [
            (Action::MoveForward, &[Key::W, Key::Up]),
            (Action::MoveBackward, &[Key::S, Key::Down]),
            (Action::MoveLeft, &[Key::A, Key::Left]),
            (Action::MoveRight, &[Key::D, Key::Right]),
            (Action::Interact, &[Key::E, Key::Space]),
            (Action::NextIngredient, &[Key::R]),
            (Action::NextView, &[Key::Tab]),
            (Action::ViewFirstPerson, &[Key::Digit1]),
            (Action::ViewThirdPerson, &[Key::Digit2]),
            (Action::ViewTopDown, &[Key::Digit3]),
            (Action::CycleQuality, &[Key::G]),
            (Action::ToggleDebug, &[Key::F]),
            (Action::Quit, &[Key::Escape]),
            (Action::NextIngredient, &[Key::Q]),
        ];
        for (action, keys) in bindings {
            map.bind(action, keys);
        }
        map
    }
}

impl ActionMap {
    pub fn bind(&mut self, action: Action, keys: &[Key]) {
        self.bindings
            .entry(action)
            .or_default()
            .extend_from_slice(keys);
    }

    pub fn keys_for(&self, action: Action) -> &[Key] {
        self.bindings
            .get(&action)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

/// Snapshot of input for the current frame plus edge-triggered sets.
#[derive(Debug, Clone, Default)]
pub struct InputState {
    pressed: HashSet<Key>,
    just_pressed: HashSet<Key>,
    just_released: HashSet<Key>,
    mouse_delta: Vec2,
    scroll_delta: f32,
    text_input: Vec<char>,
}

impl InputState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Update a key's held state. Repeated down events do not re-trigger `just_pressed`.
    pub fn set_key(&mut self, key: Key, down: bool) {
        if down {
            if self.pressed.insert(key) {
                self.just_pressed.insert(key);
            }
        } else if self.pressed.remove(&key) {
            self.just_released.insert(key);
        }
    }

    pub fn is_pressed(&self, key: Key) -> bool {
        self.pressed.contains(&key)
    }

    pub fn just_pressed(&self, key: Key) -> bool {
        self.just_pressed.contains(&key)
    }

    pub fn just_released(&self, key: Key) -> bool {
        self.just_released.contains(&key)
    }

    pub fn add_mouse_delta(&mut self, dx: f32, dy: f32) {
        if dx.is_finite() && dy.is_finite() {
            self.mouse_delta += Vec2::new(dx, dy);
        }
    }

    pub fn mouse_delta(&self) -> Vec2 {
        self.mouse_delta
    }

    pub fn add_scroll(&mut self, delta: f32) {
        if delta.is_finite() {
            self.scroll_delta += delta;
        }
    }

    pub fn scroll_delta(&self) -> f32 {
        self.scroll_delta
    }

    pub fn push_text(&mut self, ch: char) {
        self.text_input.push(ch);
    }

    pub fn take_text(&mut self) -> String {
        self.text_input.drain(..).collect()
    }

    /// End-of-frame cleanup: transient edges and deltas reset, held keys persist.
    pub fn end_frame(&mut self) {
        self.just_pressed.clear();
        self.just_released.clear();
        self.mouse_delta = Vec2::ZERO;
        self.scroll_delta = 0.0;
    }

    pub fn release_all(&mut self) {
        self.pressed.clear();
        self.just_pressed.clear();
        self.just_released.clear();
    }

    /// Raw movement axis: x = right/left, y = forward/backward (not normalized).
    pub fn move_axis(&self, map: &ActionMap) -> Vec2 {
        let mut axis = Vec2::ZERO;
        if map
            .keys_for(Action::MoveForward)
            .iter()
            .any(|k| self.is_pressed(*k))
        {
            axis.y += 1.0;
        }
        if map
            .keys_for(Action::MoveBackward)
            .iter()
            .any(|k| self.is_pressed(*k))
        {
            axis.y -= 1.0;
        }
        if map
            .keys_for(Action::MoveRight)
            .iter()
            .any(|k| self.is_pressed(*k))
        {
            axis.x += 1.0;
        }
        if map
            .keys_for(Action::MoveLeft)
            .iter()
            .any(|k| self.is_pressed(*k))
        {
            axis.x -= 1.0;
        }
        axis.clamp_length_max(1.0)
    }

    pub fn action_pressed(&self, map: &ActionMap, action: Action) -> bool {
        map.keys_for(action).iter().any(|k| self.is_pressed(*k))
    }

    pub fn action_just_pressed(&self, map: &ActionMap, action: Action) -> bool {
        map.keys_for(action).iter().any(|k| self.just_pressed(*k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn press_release_edges_and_repeat_suppression() {
        let mut input = InputState::new();
        assert!(!input.is_pressed(Key::W));
        input.set_key(Key::W, true);
        assert!(input.is_pressed(Key::W));
        assert!(input.just_pressed(Key::W));
        input.set_key(Key::W, true);
        assert!(input.just_pressed(Key::W));
        input.end_frame();
        assert!(input.is_pressed(Key::W));
        assert!(!input.just_pressed(Key::W));
        input.set_key(Key::W, false);
        assert!(!input.is_pressed(Key::W));
        assert!(input.just_released(Key::W));
        input.end_frame();
        assert!(!input.just_released(Key::W));
    }

    #[test]
    fn default_bindings_and_move_axis() {
        let map = ActionMap::default();
        let mut input = InputState::new();
        input.set_key(Key::W, true);
        assert_eq!(input.move_axis(&map), Vec2::new(0.0, 1.0));
        input.set_key(Key::D, true);
        let axis = input.move_axis(&map);
        assert!(
            (axis.length() - 1.0).abs() < 1e-5,
            "diagonal must be normalized"
        );
        assert!(axis.x > 0.0 && axis.y > 0.0);
        input.set_key(Key::W, false);
        input.set_key(Key::D, false);
        assert_eq!(input.move_axis(&map), Vec2::ZERO);
        input.set_key(Key::Digit3, true);
        assert!(input.action_just_pressed(&map, Action::ViewTopDown));
        assert!(!input.action_pressed(&map, Action::Interact));
    }

    #[test]
    fn mouse_and_text_input_reset_per_frame() {
        let mut input = InputState::new();
        input.add_mouse_delta(3.0, -2.0);
        input.add_scroll(0.5);
        input.push_text('菜');
        assert_eq!(input.mouse_delta(), Vec2::new(3.0, -2.0));
        assert_eq!(input.scroll_delta(), 0.5);
        assert_eq!(input.take_text(), "菜".to_string());
        input.end_frame();
        assert_eq!(input.mouse_delta(), Vec2::ZERO);
        assert_eq!(input.scroll_delta(), 0.0);
    }
}
