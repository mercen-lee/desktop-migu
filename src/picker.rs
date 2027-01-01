//! The wardrobe is the only pet command that opens a window. Its preview
//! borrows the pet's renderer, so selecting a skin requires no second model.
use crate::{Desktop, Language, Menu, MenuAction, Pane, PaneTarget, Stage, guide::menu::Page};
use anyhow::Result;
use glam::Vec2;
use std::sync::Arc;
use winit::{
    dpi::LogicalSize,
    event::{MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::ActiveEventLoop,
    window::{Window, WindowLevel},
};

impl Stage {
    fn picker_pane(&self, el: &ActiveEventLoop, initial: Vec2) -> Result<Pane> {
        // A layer surface or Wayland toplevel has no reliable global window
        // coordinates. Use the existing draggable in-place wardrobe there.
        let Some((parent, corner)) = self
            .pane
            .winit_window()
            .and_then(|w| Some((w, w.inner_position().ok()?)))
        else {
            anyhow::bail!("No shared window coordinates");
        };
        let position = self.menu_position.unwrap_or(initial);
        let size = Menu::window_size();
        let attrs = Window::default_attributes()
            .with_title(Language::system().strings().outfit)
            .with_visible(false);
        #[cfg(target_os = "linux")]
        let attrs = {
            use winit::platform::x11::WindowAttributesExtX11;
            attrs.with_name(crate::strings::APP_ID, "migu")
        };
        let attrs = if let Some(desktop) = &self.desktop {
            desktop
                .panel(attrs, size, Some(position))
                .with_window_level(WindowLevel::AlwaysOnTop)
        } else {
            let dpi = parent.scale_factor();
            let bounds = parent.inner_size().to_logical::<f32>(dpi);
            let room = Vec2::new(bounds.width, bounds.height) - size;
            let at = position.clamp(Vec2::ZERO, room.max(Vec2::ZERO)) + room.min(Vec2::ZERO) * 0.5;
            Desktop::panel_frame(
                attrs
                    .with_inner_size(LogicalSize::new(size.x, size.y))
                    .with_position(crate::desktop::panel_position(corner, dpi, at)),
            )
        };
        let target = PaneTarget::Window(Arc::new(el.create_window(attrs)?));
        let surface = target.create_surface(&self.instance)?;
        let pane = Pane::new(target, surface, &self.adapter, &self.renderer.d, true)?;
        anyhow::ensure!(
            pane.config.format == self.pane.config.format,
            "Incompatible wardrobe surface"
        );
        Ok(pane)
    }

    pub(super) fn picker_position(&self, pane: &Pane) -> Option<Vec2> {
        let window = pane.winit_window()?;
        if let Some(desktop) = &self.desktop {
            return Some(desktop.locate(window, Vec2::ZERO)? / self.pane.dpi());
        }
        crate::desktop::panel_offset(self.pane.winit_window()?, window)
    }

    pub(super) fn locate_picker(&mut self) {
        let Some(pane) = &self.menu_pane else { return };
        if let Some(at) = self.picker_position(pane)
            && let Some(menu) = &mut self.menu
        {
            let dpi = self.pane.dpi();
            // AppKit shares logical points. Windows and X11 share physical pixels.
            let scale = if cfg!(target_os = "macos") {
                dpi / pane.dpi()
            } else {
                1.
            };
            menu.place_window(at * dpi, scale);
        }
    }

    pub(super) fn open_picker(&mut self, el: &ActiveEventLoop) {
        if self.menu.is_none() {
            let bounds = self.pet.drawing.bounds();
            self.open_panel(self.view.screen((bounds.0 + bounds.1) * 0.5));
        }
        let menu = self.menu.as_mut().unwrap();
        menu.show(Page::Wardrobe);
        let initial = menu.window_origin();
        self.redraw = true;
        // A compositor without a compatible second surface can still display
        // the very same wardrobe on the pet's existing surface.
        let pane = match self.picker_pane(el, initial) {
            Ok(pane) => pane,
            Err(e) => {
                eprintln!("Opening the wardrobe in place: {e:#}");
                self.focus_menu();
                return;
            }
        };
        let menu = self.menu.as_mut().unwrap();
        menu.fit_window(pane.size(), pane.dpi());
        if self.desktop.is_some() {
            pane.show_on_desktop();
        } else {
            pane.set_visible(true);
        }
        pane.request_redraw();
        self.menu_pane = Some(pane);
        self.locate_picker();
        self.focus_menu();
    }

    pub(super) fn picker_event(&mut self, event: WindowEvent) -> Result<Option<MenuAction>> {
        let (Some(pane), Some(menu)) = (&mut self.menu_pane, &mut self.menu) else {
            return Ok(None);
        };
        let window = pane.winit_window().unwrap();
        let mut action = None;
        match event {
            WindowEvent::CloseRequested => return Ok(Some(MenuAction::Close)),
            WindowEvent::Moved(_) => {
                self.locate_picker();
                return Ok(None);
            }
            WindowEvent::Destroyed => {
                self.close_menu();
                return Ok(None);
            }
            WindowEvent::Focused(focused) => return Ok(menu.focus_changed(focused)),
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {
                if pane.resize(&self.renderer.d) {
                    menu.fit_window(pane.size(), pane.dpi());
                    pane.request_redraw();
                    self.locate_picker();
                }
                return Ok(None);
            }
            WindowEvent::CursorMoved { position, .. } => {
                if !menu.moved(Vec2::new(position.x as f32, position.y as f32)) {
                    return Ok(None);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                if !menu.captures_pointer() {
                    menu.moved(Vec2::splat(-1.));
                }
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } => {
                if state.is_pressed() && menu.drag_area() {
                    let _ = window.drag_window();
                    return Ok(None);
                }
                action = menu.click(state.is_pressed());
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let pixels = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => -lines * 40.,
                    MouseScrollDelta::PixelDelta(p) => -p.y as f32 / pane.dpi(),
                };
                menu.scroll(pixels);
            }
            WindowEvent::KeyboardInput { event, .. } if event.state.is_pressed() => {
                action = menu.key(&event.logical_key, event.repeat);
            }
            WindowEvent::RedrawRequested => {
                let frame = match pane.surface.get_current_texture() {
                    Ok(frame) => frame,
                    Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                        if pane.resize(&self.renderer.d) {
                            menu.fit_window(pane.size(), pane.dpi());
                            pane.request_redraw();
                            self.locate_picker();
                        }
                        return Ok(None);
                    }
                    Err(wgpu::SurfaceError::Timeout) => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                let target = frame.texture.create_view(&Default::default());
                let mut enc = self.renderer.d.create_command_encoder(&Default::default());
                let comics = std::mem::replace(&mut self.pet.drawing.comics, false);
                menu.paint(
                    &mut self.renderer,
                    &mut enc,
                    &target,
                    &self.view,
                    &self.appearance,
                    &self.pet.drawing,
                );
                self.pet.drawing.comics = comics;
                self.renderer.submit(enc);
                frame.present();
                return Ok(None);
            }
            _ => return Ok(None),
        }
        menu.sync_cursor(window);
        pane.request_redraw();
        Ok(action)
    }
}
