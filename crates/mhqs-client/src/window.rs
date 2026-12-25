// SPDX-License-Identifier: Apache-2.0
//! Interactive winit 0.30 window loop: keyboard/mouse input mapping, three
//! camera modes, quality switching, HUD rendering and audio playback.

use std::sync::Arc;
use std::time::Instant;

use glam::Vec2;
use mhqs_input::{Action, ActionMap, InputState, Key};
use mhqs_render::Renderer;
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::session::{HeadlessSession, SessionConfig};
use crate::view::ViewMode;
use crate::ClientError;

struct WindowTarget(Arc<Window>);

impl HasWindowHandle for WindowTarget {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        self.0.window_handle()
    }
}

impl HasDisplayHandle for WindowTarget {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        self.0.display_handle()
    }
}

fn map_key(code: KeyCode) -> Option<Key> {
    Some(match code {
        KeyCode::KeyW => Key::W,
        KeyCode::KeyA => Key::A,
        KeyCode::KeyS => Key::S,
        KeyCode::KeyD => Key::D,
        KeyCode::KeyE => Key::E,
        KeyCode::KeyR => Key::R,
        KeyCode::KeyQ => Key::Q,
        KeyCode::KeyG => Key::G,
        KeyCode::KeyF => Key::F,
        KeyCode::Tab => Key::Tab,
        KeyCode::Digit1 => Key::Digit1,
        KeyCode::Digit2 => Key::Digit2,
        KeyCode::Digit3 => Key::Digit3,
        KeyCode::Escape => Key::Escape,
        KeyCode::Space => Key::Space,
        KeyCode::ShiftLeft | KeyCode::ShiftRight => Key::Shift,
        KeyCode::ArrowUp => Key::Up,
        KeyCode::ArrowDown => Key::Down,
        KeyCode::ArrowLeft => Key::Left,
        KeyCode::ArrowRight => Key::Right,
        _ => return None,
    })
}

struct WindowState {
    window: Arc<Window>,
    session: HeadlessSession,
    input: InputState,
    action_map: ActionMap,
    cursor: Option<Vec2>,
    dragging: bool,
    last_frame: Instant,
}

impl WindowState {
    /// Convert screen-space movement input into player-local input, respecting
    /// the camera basis in top-down mode.
    fn local_move_input(&self, axis: Vec2) -> Vec2 {
        if self.session.view != ViewMode::TopDown || axis.length_squared() < 1e-6 {
            return axis;
        }
        let (f, r) = self.session.rig.movement_basis(self.session.sim.player.yaw);
        let world = f * axis.y + r * axis.x;
        let yaw = self.session.sim.player.yaw;
        let player_f = Vec2::new(-yaw.sin(), -yaw.cos());
        let player_r = Vec2::new(yaw.cos(), -yaw.sin());
        Vec2::new(world.dot(player_r), world.dot(player_f))
    }

    fn handle_actions(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let mut keep_running = true;
        if self
            .input
            .action_just_pressed(&self.action_map, Action::Quit)
        {
            event_loop.exit();
            keep_running = false;
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::Interact)
        {
            let _ = self.session.interact();
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::NextIngredient)
        {
            self.session.cycle_ingredient(1);
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::NextView)
        {
            let next = self.session.view.next();
            self.session.set_view(next);
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::ViewFirstPerson)
        {
            self.session.set_view(ViewMode::FirstPerson);
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::ViewThirdPerson)
        {
            self.session.set_view(ViewMode::ThirdPerson);
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::ViewTopDown)
        {
            self.session.set_view(ViewMode::TopDown);
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::CycleQuality)
        {
            let next = match self.session.quality_name.as_str() {
                "low" => "medium",
                "medium" => "high",
                _ => "low",
            };
            let _ = self.session.set_quality(next);
        }
        if self
            .input
            .action_just_pressed(&self.action_map, Action::ToggleDebug)
        {
            let s = self.session.summary();
            self.session.message = format!(
                "调试：{} · tick {} · {}",
                s["adapter"].as_str().unwrap_or("?"),
                s["tick"],
                s["quality"].as_str().unwrap_or("?")
            );
        }
        keep_running
    }

    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().clamp(0.0, 0.1);
        self.last_frame = now;

        let axis = self.input.move_axis(&self.action_map);
        let local = self.local_move_input(axis);
        // Keep walking at the fixed 30 Hz simulation rate: move in fixed sub-steps.
        let steps = ((dt * 30.0).round() as u32).clamp(1, 3);
        let sub_dt = dt.min(0.1) / steps as f32;
        for _ in 0..steps {
            if local.length_squared() > 1e-4 {
                self.session.apply_move_input(local, sub_dt);
            }
            self.session.step_frame(sub_dt);
        }
        self.input.end_frame();

        let _ = self.handle_actions(event_loop);
        if let Err(err) = self.session.render_frame() {
            tracing::error!("render error: {err}");
        }
        self.window.request_redraw();
    }
}

struct WindowedApp {
    config: SessionConfig,
    title: String,
    state: Option<WindowState>,
    startup_error: Option<ClientError>,
    started: Option<Instant>,
}

impl ApplicationHandler for WindowedApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.state.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(LogicalSize::new(self.config.width, self.config.height));
        let window = match event_loop.create_window(attrs) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                self.startup_error = Some(ClientError::Message(format!(
                    "failed to create window: {err}"
                )));
                event_loop.exit();
                return;
            }
        };
        let renderer = match Renderer::new_windowed(
            WindowTarget(window.clone()),
            HeadlessSession::renderer_config(&self.config),
        ) {
            Ok(renderer) => renderer,
            Err(err) => {
                self.startup_error = Some(ClientError::Render(err));
                event_loop.exit();
                return;
            }
        };
        match HeadlessSession::from_renderer(self.config.clone(), renderer) {
            Ok(session) => {
                self.state = Some(WindowState {
                    window,
                    session,
                    input: InputState::new(),
                    action_map: ActionMap::default(),
                    cursor: None,
                    dragging: false,
                    last_frame: Instant::now(),
                });
            }
            Err(err) => {
                self.startup_error = Some(err);
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    state.session.renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    if let Some(key) = map_key(code) {
                        if event.state == ElementState::Pressed {
                            if !event.repeat {
                                state.input.set_key(key, true);
                            }
                        } else {
                            state.input.set_key(key, false);
                        }
                    }
                }
            }
            WindowEvent::MouseInput {
                state: btn_state,
                button,
                ..
            } => {
                if button == MouseButton::Left {
                    state.dragging = btn_state == ElementState::Pressed;
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let current = Vec2::new(position.x as f32, position.y as f32);
                if let Some(last) = state.cursor {
                    if state.dragging && state.session.view == ViewMode::TopDown {
                        let delta = current - last;
                        state.session.orbit(-delta.x * 0.35);
                    }
                }
                state.cursor = Some(current);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let scroll = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(pos) => pos.y as f32 / 40.0,
                };
                if scroll.abs() > 0.0 {
                    state.session.zoom(if scroll > 0.0 { 0.92 } else { 1.08 });
                }
            }
            WindowEvent::RedrawRequested => {
                state.frame(event_loop);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::Poll);
        if let Some(limit) = self.config.exit_after_s {
            let started = *self.started.get_or_insert_with(Instant::now);
            if started.elapsed().as_secs_f32() >= limit {
                event_loop.exit();
                return;
            }
        }
        if let Some(state) = self.state.as_mut() {
            state.window.request_redraw();
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(state) = self.state.as_ref() {
            tracing::info!(
                frames = state.session.frames,
                tick = state.session.sim.tick,
                "window closed"
            );
            println!(
                "windowed run finished: frames={} ticks={} view={} quality={}",
                state.session.frames,
                state.session.sim.tick,
                state.session.view.as_str(),
                state.session.quality_name
            );
        }
    }
}

/// Run the interactive client until the user closes the window or presses Esc.
pub fn run_windowed(config: SessionConfig, title: impl Into<String>) -> Result<(), ClientError> {
    let event_loop = EventLoop::new()
        .map_err(|err| ClientError::Message(format!("failed to create event loop: {err}")))?;
    let mut app = WindowedApp {
        config,
        title: title.into(),
        state: None,
        startup_error: None,
        started: None,
    };
    event_loop
        .run_app(&mut app)
        .map_err(|err| ClientError::Message(format!("window loop failed: {err}")))?;
    if let Some(err) = app.startup_error {
        return Err(err);
    }
    Ok(())
}
