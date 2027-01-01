#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod acting;
#[cfg(target_os = "linux")]
mod appimage;
mod audio;
mod autostart;
mod bitmap;
mod brain;
mod company;
mod contact;
mod desktop;
mod doodles;
mod effects;
mod foley;
mod gesture;
mod guide;
mod habits;
mod instance;
mod ledges;
mod lesson;
mod new_year;
mod pet;
mod physics;
mod picker;
mod render;
#[cfg(target_os = "macos")]
mod reopen;
mod rig;
mod settings;
mod staging;
mod strings;
mod suspension;
mod tails;
#[cfg(test)]
mod tests;
mod text;
mod timing;
mod touch;
mod tray;
mod tutorial;
mod update;
mod voice;

use anyhow::{Context, Result};
use desktop::{Desktop, DisplayUse};
use glam::Vec2;
use guide::{
    Card, Guide,
    menu::{Action as MenuAction, Menu},
};
use lesson::Lesson;
use pet::Pet;
use render::{Renderer, View};
use rig::{Outfit, Rig};
use settings::{Appearance, Removal, Settings};
use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use strings::Language;
use tray::{Command, Proxy, Tray};
use tutorial::{Frame, Tutorial};
use winit::{
    application::ApplicationHandler,
    dpi::{LogicalSize, PhysicalSize},
    event::{ElementState, MouseButton, TouchPhase, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{Key, KeyCode, NamedKey},
    window::{Window, WindowId},
};

#[cfg(target_os = "linux")]
use std::cell::RefCell;

/// The native surface behind a pane: an ordinary winit window or the Wayland
/// layer-shell overlay that acts as the desktop window.
#[derive(Clone)]
enum PaneTarget {
    Window(Arc<Window>),
    #[cfg(target_os = "linux")]
    Layer(Rc<RefCell<desktop::wayland::Layer>>),
}
impl PaneTarget {
    fn size(&self) -> PhysicalSize<u32> {
        match self {
            Self::Window(window) => window.inner_size(),
            #[cfg(target_os = "linux")]
            Self::Layer(layer) => {
                let (width, height) = layer.borrow().physical_size();
                PhysicalSize::new(width, height)
            }
        }
    }
    fn scale_factor(&self) -> f64 {
        match self {
            Self::Window(window) => window.scale_factor(),
            #[cfg(target_os = "linux")]
            Self::Layer(layer) => layer.borrow().dpi(),
        }
    }
    fn create_surface(&self, instance: &wgpu::Instance) -> Result<wgpu::Surface<'static>> {
        match self {
            Self::Window(window) => Ok(instance.create_surface(window.clone())?),
            #[cfg(target_os = "linux")]
            Self::Layer(layer) => desktop::wayland::create_wgpu_surface(instance, layer),
        }
    }
    fn request_redraw(&self) {
        if let Some(window) = self.winit_window() {
            window.request_redraw();
        }
    }
    fn set_visible(&self, visible: bool) {
        if let Some(window) = self.winit_window() {
            window.set_visible(visible);
        }
    }
    fn set_cursor_hittest(&self, hit: bool) -> Result<()> {
        if let Some(window) = self.winit_window() {
            window.set_cursor_hittest(hit)?;
        }
        Ok(())
    }
    fn window_id(&self) -> Option<WindowId> {
        match self {
            Self::Window(window) => Some(window.id()),
            #[cfg(target_os = "linux")]
            Self::Layer(_) => None,
        }
    }
    fn winit_window(&self) -> Option<&Arc<Window>> {
        match self {
            Self::Window(window) => Some(window),
            #[cfg(target_os = "linux")]
            Self::Layer(_) => None,
        }
    }
    fn is_layer(&self) -> bool {
        match self {
            Self::Window(_) => false,
            #[cfg(target_os = "linux")]
            Self::Layer(_) => true,
        }
    }
}

fn surface_format(
    formats: &[wgpu::TextureFormat],
    transparent: bool,
) -> Option<wgpu::TextureFormat> {
    use wgpu::TextureFormat::*;

    // Mesa can list Rgba16Unorm before the 8-bit formats. Stick to blendable
    // formats supported by the default device, in the same order for both panes.
    [
        Bgra8Unorm,
        Rgba8Unorm,
        Bgra8UnormSrgb,
        Rgba8UnormSrgb,
        Rgba16Float,
        Rgb10a2Unorm, // Two alpha bits are only enough for an opaque window.
    ]
    .into_iter()
    .find(|&format| (!transparent || format != Rgb10a2Unorm) && formats.contains(&format))
}

// Only retry failures specific to the overlay. A broken model, device or
// ordinary window must still return the original error.
#[cfg(target_os = "linux")]
#[derive(Debug)]
struct OverlayUnavailable;

#[cfg(target_os = "linux")]
impl std::fmt::Display for OverlayUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Desktop overlay unavailable")
    }
}

#[cfg(target_os = "linux")]
fn with_window_fallback(result: Result<()>, windowed: impl FnOnce() -> Result<()>) -> Result<()> {
    match result {
        Err(error) if error.is::<OverlayUnavailable>() => {
            eprintln!("{error:#}. Opening in a window.");
            windowed().with_context(|| format!("Windowed startup also failed after {error:#}"))
        }
        other => other,
    }
}

#[cfg(target_os = "linux")]
fn isolated_surface_error(count: usize, error: &anyhow::Error) -> bool {
    // Outdated and lost surfaces are reconfigured by draw(). An output
    // disconnect (desktop::Lost) or an exhausted device affects the group.
    count > 1 && matches!(error.downcast_ref(), Some(wgpu::SurfaceError::Other))
}

/// A native surface and what it shows.
struct Pane {
    // The surface must drop before the Wayland layer it was created from.
    surface: wgpu::Surface<'static>,
    target: PaneTarget,
    config: wgpu::SurfaceConfiguration,
}
impl Pane {
    // wgpu reports configuration failures through the device error sink. Its
    // default handler panics, which turned a compositor/driver mismatch into
    // an application crash before we could choose another backend.
    fn configure(
        surface: &wgpu::Surface<'_>,
        device: &wgpu::Device,
        config: &wgpu::SurfaceConfiguration,
    ) -> Result<()> {
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        surface.configure(device, config);
        if let Some(error) = pollster::block_on(device.pop_error_scope()) {
            anyhow::bail!("Could not configure the graphics surface: {error}");
        }
        Ok(())
    }

    fn new(
        target: PaneTarget,
        surface: wgpu::Surface<'static>,
        adapter: &wgpu::Adapter,
        device: &wgpu::Device,
        transparent: bool,
    ) -> Result<Self> {
        let size = target.size();
        let mut config = surface
            .get_default_config(adapter, size.width.max(1), size.height.max(1))
            .context("No supported window format")?;
        let capabilities = surface.get_capabilities(adapter);
        if transparent {
            use wgpu::CompositeAlphaMode::{PostMultiplied, PreMultiplied};
            // On X11, Vulkan can inherit the alpha channel from the
            // transparent 32-bit visual selected by winit.
            let alpha = [
                PreMultiplied,
                PostMultiplied,
                #[cfg(target_os = "linux")]
                wgpu::CompositeAlphaMode::Inherit,
            ]
            .into_iter()
            .find(|a| capabilities.alpha_modes.contains(a));
            #[cfg(target_os = "linux")]
            let alpha =
                alpha.or_else(|| desktop::x11_opaque_alpha(target.winit_window()?, adapter));
            config.alpha_mode = alpha.context("Transparent window unavailable. Try --windowed")?;
        }
        config.format = surface_format(&capabilities.formats, transparent)
            .context("No compatible window format")?;
        config.present_mode = wgpu::PresentMode::Fifo;
        // The overlay only draws when something changed. Waiting in line for
        // the screen would leave her a frame further behind a moving window.
        if target.is_layer()
            && capabilities
                .present_modes
                .contains(&wgpu::PresentMode::Mailbox)
        {
            config.present_mode = wgpu::PresentMode::Mailbox;
        }
        config.desired_maximum_frame_latency = 1;
        Self::configure(&surface, device, &config)?;
        Ok(Self {
            surface,
            target,
            config,
        })
    }
    fn size(&self) -> [u32; 2] {
        [self.config.width, self.config.height]
    }
    fn dpi(&self) -> f32 {
        self.target.scale_factor() as f32
    }
    fn scale_factor(&self) -> f64 {
        self.target.scale_factor()
    }
    /// Returns false while there is nothing to draw on.
    fn resize(&mut self, device: &wgpu::Device) -> bool {
        let size = self.target.size();
        if size.width == 0 || size.height == 0 {
            return false;
        }
        let old = self.config.clone();
        self.config.width = size.width;
        self.config.height = size.height;
        if let Err(error) = Self::configure(&self.surface, device, &self.config) {
            self.config = old;
            eprintln!("{error:#}");
            return false;
        }
        true
    }
    fn request_redraw(&self) {
        self.target.request_redraw();
    }
    fn set_visible(&self, visible: bool) {
        self.target.set_visible(visible);
    }
    fn show_on_desktop(&self) {
        self.set_visible(true);
        // An X11 window manager ignores the level of a window it has not seen.
        #[cfg(target_os = "linux")]
        if let Some(window) = self.winit_window() {
            window.set_window_level(winit::window::WindowLevel::AlwaysOnTop);
        }
    }
    fn window_id(&self) -> Option<WindowId> {
        self.target.window_id()
    }
    fn winit_window(&self) -> Option<&Arc<Window>> {
        self.target.winit_window()
    }
    fn is_layer(&self) -> bool {
        self.target.is_layer()
    }
}

// The tutorial window, once she has been lifted out of it.
struct Leaving {
    pane: Pane,
    view: View,
    tutorial: Tutorial,
    age: f32,
    hidden: bool,
}
// Both windows show her at the same place for a moment, so she never blinks
// while the system puts the new one on screen.
const OVERLAP: f32 = 0.12;

/// The fitting-room turn and the midnight reveal both prepare a model
/// ahead of time, keeping the current pose until the first eligible frame.
#[derive(Default)]
struct Wardrobe {
    next: Option<Box<(Rc<Rig>, Renderer)>>,
}

impl Wardrobe {
    fn target(&self, wearing: Outfit) -> Outfit {
        self.next.as_ref().map_or(wearing, |next| next.0.outfit)
    }

    fn prepare<'a>(
        outfit: Outfit,
        renderer: &Renderer,
        format: wgpu::TextureFormat,
        peers: impl IntoIterator<Item = (&'a Rc<Rig>, &'a Renderer)>,
    ) -> Result<Self> {
        let (rig, mut next) = Renderer::for_window(
            renderer.d.clone(),
            renderer.q.clone(),
            outfit,
            format,
            peers,
        )?;
        next.frugal = renderer.frugal;
        Ok(Self {
            next: Some(Box::new((rig, next))),
        })
    }

    // A second window can use the prepared outfit even before the turn or
    // countdown finishes. Keep each model paired with its own renderer.
    fn outfits<'a>(
        &'a self,
        rig: &'a Rc<Rig>,
        renderer: &'a Renderer,
    ) -> impl Iterator<Item = (&'a Rc<Rig>, &'a Renderer)> {
        std::iter::once((rig, renderer)).chain(self.next.as_deref().map(|(r, next)| (r, next)))
    }

    fn dress(
        &mut self,
        selected: Outfit,
        pet: &mut Pet,
        rig: &mut Rc<Rig>,
        renderer: &mut Renderer,
    ) -> bool {
        if pet.can_change_outfit()
            && let Some(next) = self.next.take_if(|next| next.0.outfit == selected)
        {
            (*rig, *renderer) = *next;
            pet.change_outfit(rig);
            return true;
        }
        false
    }
}

struct Stage {
    pane: Pane,
    desktop: Option<Desktop>,
    // Her transparent desktop window, hidden while the tutorial is open.
    waiting: Option<(Pane, Desktop)>,
    leaving: Option<Leaving>,
    renderer: Renderer,
    view: View,
    // Each window needs its own drawing cache. The device and model are shared.
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    rig: Rc<Rig>,
    wardrobe: Wardrobe,
    pet: Pet,
    habits_seed: u64,
    touch: touch::TouchInput,
    // When the mouse was last heard of.
    seen: f32,
    start: Instant,
    last: Instant,
    next: Instant,
    hidden: bool,
    settings: Settings,
    appearance: Appearance,
    menu: Option<Menu>,
    menu_pane: Option<Pane>,
    menu_position: Option<Vec2>,
    new_year: new_year::NewYear,
    menu_action: Option<MenuAction>,
    // Her own close button was clicked, as if the system's had been.
    closed: bool,
    lesson_cursor: Option<Vec2>,
    // Opened since the last look, so any other pet's panel makes way.
    menu_opened: bool,
    #[cfg(target_os = "macos")]
    borrowed_focus: Option<desktop::BorrowedFocus>,
    redraw: bool,
    tutorial: Option<Tutorial>,
    output: Option<audio::Output>,
    retry_audio: Instant,
    // She last moved with a window or the hand between two drawings.
    slid: Option<Instant>,
    shown: [Vec2; 4],
    // Fields drop in order. The graphics driver still talks to the overlay's
    // Wayland connection while it shuts down, so that has to go last.
    #[cfg(target_os = "linux")]
    layer: Option<Rc<RefCell<desktop::wayland::Layer>>>,
    // A Wayland button release is delivered to the surface of the press.
    #[cfg(target_os = "linux")]
    grab: Option<Pane>,
    #[cfg(target_os = "linux")]
    failed_output: Option<String>,
}
impl Stage {
    fn outfits(&self) -> impl Iterator<Item = (&Rc<Rig>, &Renderer)> {
        self.wardrobe.outfits(&self.rig, &self.renderer)
    }

    /// On the desktop, `lesson` is the tutorial's own window.
    /// Without a desktop, everything happens in `window`.
    async fn new(
        window: Option<Arc<Window>>,
        mut desktop: Option<Desktop>,
        lesson: Option<Arc<Window>>,
        settings: Settings,
        mut appearance: Appearance,
        language: Option<Language>,
        others: &[Stage],
    ) -> Result<Self> {
        #[cfg(target_os = "linux")]
        let layer = desktop.as_ref().and_then(Desktop::layer);
        let transparent = desktop.is_some();
        let instance = others.first().map_or_else(
            || desktop::instance(transparent),
            |first| first.instance.clone(),
        );
        let home = if let Some(window) = window {
            PaneTarget::Window(window)
        } else {
            #[cfg(target_os = "linux")]
            {
                let layer = desktop
                    .as_ref()
                    .and_then(Desktop::layer)
                    .context("Wayland desktop layer missing")?;
                PaneTarget::Layer(layer)
            }
            #[cfg(not(target_os = "linux"))]
            {
                anyhow::bail!("desktop window missing")
            }
        };
        if transparent {
            home.set_cursor_hittest(false)?;
        }
        let surface = home.create_surface(&instance)?;
        // A second launch may target a different output. Check presentation
        // support before sharing the first window's GPU with the new surface.
        #[cfg(windows)]
        let display = desktop.as_ref().and_then(desktop::DisplayGpu::for_desktop);
        #[cfg(windows)]
        let shared = others.iter().find(|s| {
            display.as_ref().is_none_or(|gpu| gpu.matches(&s.adapter))
                && s.adapter.is_surface_supported(&surface)
        });
        #[cfg(not(windows))]
        let shared = others.first();
        #[cfg(target_os = "linux")]
        let shared = shared.filter(|stage| stage.adapter.is_surface_supported(&surface));
        let (adapter, device, queue) = if let Some(first) = shared {
            (
                first.adapter.clone(),
                first.renderer.d.clone(),
                first.renderer.q.clone(),
            )
        } else {
            #[cfg(windows)]
            let adapter = desktop::display_adapter(&instance, &surface, display.as_ref()).await?;
            #[cfg(not(windows))]
            let adapter = render::adapter(&instance, Some(&surface)).await?;
            #[cfg(target_os = "linux")]
            let adapter = if transparent && !home.is_layer() {
                desktop::x11_adapter(&instance, &surface, adapter).context(OverlayUnavailable)?
            } else {
                adapter
            };
            let (device, queue) = adapter
                .request_device(&render::device_descriptor(&adapter))
                .await?;
            (adapter, device, queue)
        };
        appearance.update_new_year(new_year::calendar());
        // Both panes must work on the same device. In particular the lesson
        // can use an ordinary Wayland window while the desktop uses a layer.
        let open = |surface, adapter: &wgpu::Adapter, device: &wgpu::Device| -> Result<_> {
            let pane = Pane::new(home.clone(), surface, adapter, device, transparent)?;
            let Some(window) = &lesson else {
                return Ok((pane, None));
            };
            let target = PaneTarget::Window(window.clone());
            let surface = target.create_surface(&instance)?;
            let front = Pane::new(target, surface, adapter, device, true)?;
            anyhow::ensure!(
                front.config.format == pane.config.format,
                "The two windows need different formats"
            );
            Ok((front, Some(pane)))
        };
        let panes = open(surface, &adapter, &device);
        #[cfg(target_os = "linux")]
        let setup = match panes {
            // A driver can advertise Vulkan presentation support but reject
            // the queue when we configure the swapchain. Try EGL once.
            Err(error)
                if !home.is_layer() && adapter.get_info().backend == wgpu::Backend::Vulkan =>
            {
                let retry = async {
                    let surface = home.create_surface(&instance)?;
                    let gl = render::gl_adapter(&instance, &surface)
                        .context("No compatible OpenGL adapter")?;
                    let (device, queue) = gl.request_device(&Default::default()).await?;
                    let panes = open(surface, &gl, &device)?;
                    eprintln!("Vulkan could not configure the window ({error:#}). Using OpenGL.");
                    Ok::<_, anyhow::Error>((gl, device, queue, panes))
                };
                retry
                    .await
                    .with_context(|| format!("OpenGL fallback failed after {error:#}"))
            }
            other => other.map(|panes| (adapter, device, queue, panes)),
        };
        #[cfg(target_os = "linux")]
        let (adapter, device, queue, (pane, waiting)) = if transparent {
            setup.context(OverlayUnavailable)?
        } else {
            setup?
        };
        #[cfg(not(target_os = "linux"))]
        let (pane, waiting) = panes?;
        let waiting = waiting.and_then(|home| desktop.take().map(|desktop| (home, desktop)));
        #[cfg(target_os = "linux")]
        if std::env::var_os("MIGU_TRACE").is_some() {
            let info = adapter.get_info();
            eprintln!(
                "[migu] {} ({:?}, {}), overlay: {transparent}, alpha: {:?}",
                info.name,
                info.backend,
                info.driver,
                pane.surface.get_capabilities(&adapter).alpha_modes
            );
        }
        let card = language.map(|_| Card::new(pane.size(), pane.dpi(), waiting.is_some()));
        let zoom = if language.is_some() {
            1.
        } else {
            appearance.zoom()
        };
        let (view, limits) = stage(&pane, desktop.as_ref(), waiting.as_ref(), zoom);
        let (rig, mut renderer) = Renderer::for_window(
            device,
            queue,
            appearance.outfit,
            pane.config.format,
            others.iter().flat_map(Stage::outfits),
        )?;
        let seed = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64;
        let mut pet = Pet::new(&rig, seed, limits);
        pet.set_mouse_shake_calls(settings.mouse_shake_calls);
        if let Some(home) = &desktop {
            let neighbors = others.iter().filter_map(|peer| {
                home.same_screen(peer.desktop.as_ref()?)
                    .then_some(peer.pet.brain.x * peer.view.scale / view.scale)
            });
            pet.brain.x = company::arrival(pet.brain.edge(), neighbors);
            pet.pose(&rig);
        }
        renderer.frugal = adapter.get_info().device_type == wgpu::DeviceType::Cpu;
        #[cfg(windows)]
        if renderer.frugal {
            desktop::give_way();
        }
        let tutorial = language.zip(card).map(|(language, card)| {
            let guide = Guide::new(&renderer.d, pane.config.format, language);
            Tutorial::new(Lesson::new(&mut pet), guide, card)
        });
        let start = Instant::now();
        Ok(Self {
            pane,
            desktop,
            waiting,
            leaving: None,
            renderer,
            view,
            instance,
            adapter,
            rig,
            wardrobe: Wardrobe::default(),
            pet,
            // Bring a varying time bit into the low bit on coarse clocks.
            habits_seed: seed.rotate_right(8),
            touch: Default::default(),
            seen: 0.,
            start,
            last: start,
            next: start,
            hidden: false,
            settings,
            appearance,
            menu: None,
            menu_pane: None,
            menu_position: None,
            new_year: Default::default(),
            menu_action: None,
            closed: false,
            lesson_cursor: None,
            menu_opened: false,
            #[cfg(target_os = "macos")]
            borrowed_focus: None,
            redraw: false,
            tutorial,
            output: None,
            retry_audio: start,
            slid: None,
            shown: [Vec2::ZERO; 4],
            #[cfg(target_os = "linux")]
            layer,
            #[cfg(target_os = "linux")]
            grab: None,
            #[cfg(target_os = "linux")]
            failed_output: None,
        })
    }
    fn start_habits(&mut self, solo: bool) {
        // A contact begun in the lesson can stay down through the handover.
        if self.pet.brain.habits.is_none()
            && !self.hidden
            && self.tutorial.is_none()
            && self.leaving.is_none()
            && !self.pet.pointer.is_down()
            && self.touch.accepts_mouse(self.start.elapsed().as_secs_f32())
        {
            let mut habits = habits::Habits::new(self.habits_seed);
            habits.set_solo(solo, self.start.elapsed().as_secs_f32());
            self.pet.brain.habits = Some(Box::new(habits));
        }
    }
    fn resize(&mut self) {
        self.close_menu();
        if !self.pane.resize(&self.renderer.d) {
            return;
        }
        // The desktop uses its monitor's work area as soon as we switch.
        // Native resize notifications can arrive a frame later.
        if self.desktop.is_none() {
            if let Some(tutorial) = &mut self.tutorial {
                let framed = self.waiting.is_some();
                tutorial.card = Card::new(self.pane.size(), self.pane.dpi(), framed);
            }
            self.reframe(1., None);
        } else if self.pane.is_layer() {
            self.reframe(1., None);
        }
        self.pane.request_redraw();
    }
    fn reframe(&mut self, units: f32, hand: Option<Vec2>) {
        // Keep the lesson's demonstration under the instructions even at 200%.
        let zoom = if self.tutorial.is_some() {
            1.
        } else {
            self.appearance.zoom()
        };
        let (view, limits) = stage(
            &self.pane,
            self.desktop.as_ref(),
            self.waiting.as_ref(),
            zoom,
        );
        let ratio = self.view.scale * units / view.scale;
        self.pet.brain.limits = limits;
        reposition(&mut self.pet, &self.view, &view, ratio, hand);
        self.view = view;
        if let Some(desktop) = &self.desktop {
            desktop.update_surfaces(&mut self.pet.brain, &self.view, ratio);
        }
        self.pet.pose(&self.rig);
        self.seen = self.start.elapsed().as_secs_f32();
        self.pane.request_redraw();
    }
    fn apply_settings(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings);
        if settings.sound != old.sound {
            self.sync_audio();
        }
        if settings.mouse_shake_calls != old.mouse_shake_calls {
            self.pet.set_mouse_shake_calls(settings.mouse_shake_calls);
        }
    }
    fn fullscreen(&self) -> bool {
        self.desktop.as_ref().is_some_and(|d| d.fullscreen)
    }
    // Swap the windows around her. Only the origin of her world changes, so
    // the hand keeps its grip while the tutorial disappears.
    fn graduate(&mut self) {
        self.settings.tutorial_done = true;
        let Some((home, mut desktop)) = self.waiting.take() else {
            // Without a desktop she stays in the window, and the words fade.
            if let Some(tutorial) = &mut self.tutorial {
                tutorial.dismiss();
            }
            return;
        };
        let now = Instant::now();
        let window = home.winit_window().map(AsRef::as_ref);
        desktop.refresh(window, now);
        let hand = self.pet.brain.pointer.unwrap_or_default();
        let at = self
            .pane
            .winit_window()
            .and_then(|lesson| desktop.locate(lesson, self.view.screen(hand)))
            .or_else(|| desktop.cursor_position());
        let at = at.map(|p| desktop.follow(window, now, p, true).unwrap_or(p));
        home.show_on_desktop();
        let pane = std::mem::replace(&mut self.pane, home);
        self.pane.resize(&self.renderer.d);
        let (view, limits) = stage(&self.pane, Some(&desktop), None, self.appearance.zoom());
        let at = at.unwrap_or(view.origin);
        let (by, old) = desktop::hand_over(&self.view, &view, hand, at);
        self.pet.relocate(by);
        self.view = view;
        self.pet.brain.limits = limits;
        desktop.scan(now, false);
        desktop.update_surfaces(&mut self.pet.brain, &self.view, 1.);
        (desktop.pressed, desktop.carried) = (true, true);
        desktop.begin_handover();
        self.desktop = Some(desktop);
        self.hidden = false;
        self.leaving = self.tutorial.take().map(|tutorial| Leaving {
            pane,
            view: old,
            tutorial,
            age: 0.,
            hidden: false,
        });
    }
    fn teach(&mut self, dt: f32) {
        // On Wayland the tutorial surface owns the pointer grab until the
        // mouse button is released. Unmapping it early would lose that
        // release, so keep it around until the hand lets go.
        let held_grab = self
            .desktop
            .as_ref()
            .is_some_and(|d| d.carried && !d.uses_window());
        let mut hide = false;
        let mut done = false;
        if let Some(leaving) = &mut self.leaving {
            leaving.age += dt;
            hide = !leaving.hidden && leaving.age >= OVERLAP && !held_grab;
            done = leaving.age >= OVERLAP && !self.desktop.as_ref().is_some_and(|d| d.pressed);
        }
        if hide && let Some(leaving) = &mut self.leaving {
            leaving.pane.set_visible(false);
            leaving.hidden = true;
        }
        if done {
            // Leaving the Dock can take the focus with it. Wait until she
            // is put down, so the first lift is never cut short.
            if let Some(desktop) = &self.desktop {
                desktop.become_pet();
            }
            self.leaving = None;
        }
        let Some(tutorial) = &mut self.tutorial else {
            return;
        };
        if tutorial.open() {
            if tutorial.lesson.advance(&mut self.pet, dt) {
                self.graduate();
            }
        } else if tutorial.faded(dt) {
            self.tutorial = None;
            self.reframe(1., None);
        }
    }
    // Keep following the hand after the overlay changes windows or displays.
    fn carry(&mut self) {
        let Some(desktop) = self.desktop.as_mut().filter(|d| d.carried) else {
            return;
        };
        let t = self.start.elapsed().as_secs_f32();
        let (hand, held) = desktop.hand();
        if !held {
            (desktop.pressed, desktop.carried) = (false, false);
        }
        if let Some(pos) = hand {
            self.move_pointer(pos, t);
        }
        if !held {
            self.pet.button(&self.rig, false, t);
            // A finger stays with the window it touched, so it ends here.
            if !self.touch.accepts_mouse(t) {
                self.touch.cancel(&mut self.pet, t);
            }
        }
    }
    fn sync_audio(&self) {
        if let Some(output) = &self.output {
            output.set(audio::Mix::for_output(
                &self.pet,
                !self.settings.sound,
                self.hidden || self.fullscreen() || self.menu.is_some(),
            ));
        }
    }
    fn close_menu(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(focus) = self.borrowed_focus.take() {
            focus.give_back();
        }
        if let Some(menu) = self.menu.take() {
            if let Some(pane) = self.menu_pane.take() {
                self.menu_position = self.picker_position(&pane).or(self.menu_position);
            } else if let Some(pos) = menu.position() {
                self.menu_position = Some(pos);
            }
            if let Some(window) = self.pane.winit_window() {
                window.set_cursor(winit::window::CursorIcon::Default);
            }
            self.redraw = true;
            self.sync_audio();
        }
    }

    fn dismiss_menu(&mut self) {
        self.locate_picker();
        if let Some(menu) = &mut self.menu {
            menu.dismiss();
            self.redraw = true;
        }
    }

    fn context_menu(&mut self) {
        if self.menu.is_some() {
            self.dismiss_menu();
            return;
        }
        if self.hidden
            || self.fullscreen()
            || self.tutorial.is_some()
            || self.leaving.is_some()
            || self.pet.pointer.is_down()
            || self
                .desktop
                .as_ref()
                .is_some_and(|d| d.carried || d.pressed)
        {
            return;
        }
        let Some(cursor) = self
            .desktop
            .as_ref()
            .and_then(Desktop::cursor)
            .or_else(|| self.pet.brain.pointer.map(|p| self.view.screen(p)))
        else {
            return;
        };
        if !desktop::on_pet(&self.pet.drawing, &self.rig, self.view.world(cursor)) {
            return;
        }
        self.pet.cancel();
        #[cfg(any(target_os = "macos", windows))]
        if let Some(window) = self.pane.winit_window() {
            match tray::pet_menu(window, Language::system(), self.appearance.size_percent) {
                Ok(action) => {
                    self.menu_action = action;
                    // Menu tracking runs its own event loop. Don't advance
                    // physics by all the time the user spent choosing.
                    self.last = Instant::now();
                    return;
                }
                Err(e) => eprintln!("Could not open the system menu: {e:#}"),
            }
        }
        self.open_panel(cursor);
        self.focus_menu();
    }

    // Linux layer surfaces don't have a native window menu. Keep an in-app
    // fallback there and when the platform can't create a popup.
    fn open_panel(&mut self, cursor: Vec2) {
        let mut menu = Menu::new(
            &self.renderer,
            self.pane.config.format,
            &self.view,
            self.pane.dpi(),
            cursor,
            Language::system(),
            self.appearance.outfit,
        );
        if let Some(position) = self.menu_position {
            menu.restore_position(position);
        }
        self.menu = Some(menu);
        self.menu_opened = true;
        self.redraw = true;
        self.sync_audio();
    }

    fn focus_menu(&mut self) {
        let Some(window) = self.menu_pane.as_ref().unwrap_or(&self.pane).winit_window() else {
            return;
        };
        #[cfg(target_os = "macos")]
        if self.desktop.is_some() && self.borrowed_focus.is_none() {
            self.borrowed_focus = Some(desktop::BorrowedFocus::new(window));
            return;
        }
        if self.menu_pane.is_some() {
            window.focus_window();
        }
    }

    /// Whether the tutorial's own frame took this press or release.
    fn frame_click(&mut self, pos: Option<Vec2>, down: bool) -> bool {
        let Some(pos) = pos.or(self.lesson_cursor) else {
            return false;
        };
        let Some(tutorial) = self.tutorial.as_mut().filter(|t| t.open()) else {
            return false;
        };
        match tutorial.button(pos, down) {
            Frame::Pass => return false,
            Frame::Taken => {}
            Frame::Close => self.closed = true,
            Frame::Drag => {
                if let Some(window) = self.pane.winit_window() {
                    let _ = window.drag_window();
                }
            }
        }
        self.redraw = true;
        true
    }

    // Keep presses on the controls out of the pet's gesture recognizer.
    fn menu_click(&mut self, down: bool) -> bool {
        let Some(menu) = &mut self.menu else {
            return false;
        };
        if let Some(action) = menu.click(down) {
            self.menu_action = Some(action);
        }
        self.redraw = true;
        true
    }

    fn point_at_frame(&mut self, pos: Option<Vec2>) {
        if let Some(tutorial) = &mut self.tutorial {
            self.lesson_cursor = pos;
            tutorial.moved(pos);
        }
    }

    fn move_pointer(&mut self, pos: Vec2, t: f32) {
        if let Some(menu) = &mut self.menu {
            self.redraw |= menu.moved(pos);
            return;
        }
        self.point_at_frame(Some(pos));
        let gap = t - std::mem::replace(&mut self.seen, t);
        if gap > 0.025
            && let Some(window) = self.pane.winit_window()
        {
            for (pos, age) in desktop::between(window, pos, gap) {
                let q = self.view.world(pos);
                self.pet.moved(&self.rig, q, t - age);
            }
        }
        let q = self.view.world(pos);
        if self.pet.brain.pointer != Some(q) {
            self.pet.moved(&self.rig, q, t);
        }
    }
    // Systems may report the mouse only to the focused window. The tutorial
    // has to notice the first wave even if it opened behind another app.
    fn watch_lesson(&mut self) {
        let Some((_, desktop)) = self.waiting.as_ref() else {
            return;
        };
        if !desktop.watches_lesson() {
            return;
        }
        let Some(window) = self.pane.winit_window() else {
            return;
        };
        if window.has_focus() {
            return;
        }
        let t = self.start.elapsed().as_secs_f32();
        if !self.touch.accepts_mouse(t) {
            return;
        }
        let [w, h] = self.pane.size();
        match desktop.cursor_in(window) {
            Some(pos) if pos.cmpge(Vec2::ZERO).all() && pos.x < w as f32 && pos.y < h as f32 => {
                self.move_pointer(pos, t);
            }
            _ if self.pet.brain.pointer.is_some() => {
                self.point_at_frame(None);
                self.touch.cancel(&mut self.pet, t);
            }
            _ => {}
        }
    }
    // Native mouse events stop as soon as the surface passes clicks through.
    // Sample position only, so a wave in empty space can still summon Migu.
    fn poll_desktop(&mut self) -> Result<()> {
        let waiting = self.waiting.as_ref().map(|(_, desktop)| desktop);
        if let Some(desktop) = self.desktop.as_ref().or(waiting) {
            desktop.watch();
        }
        self.carry();
        self.watch_lesson();
        let t = self.start.elapsed().as_secs_f32();
        let Some(desktop) = &mut self.desktop else {
            return Ok(());
        };
        if self.menu_pane.is_some() {
            // Only the separate wardrobe window owns input while it is open.
            if self.pane.is_layer() {
                desktop.set_pointer_region(None);
            }
            desktop.route(self.pane.winit_window().map(AsRef::as_ref), false)?;
            return Ok(());
        }
        if let Some(menu) = &mut self.menu {
            // A layer surface has no way to observe an outside click otherwise.
            if self.pane.is_layer() {
                let [w, h] = self.pane.size();
                desktop.set_pointer_region(Some(&[(0., 0., w as f32, h as f32)]));
            } else {
                let (position, down) = desktop.hand();
                if let Some(pos) = position {
                    self.redraw |= menu.moved(pos);
                }
                // A release outside this screen can miss the window event.
                if !down && menu.captures_pointer() {
                    self.redraw |= menu.end_drag();
                }
                let inside = menu.captures_pointer() || position.is_some_and(|p| menu.contains(p));
                desktop.route(self.pane.winit_window().map(AsRef::as_ref), inside)?;
                if down && !inside {
                    self.dismiss_menu();
                }
            }
            return Ok(());
        }
        let tracking = self.touch.accepts_mouse(t) && !desktop.pressed;
        let cursor = if !tracking {
            None
        } else if self.pet.brain.act == brain::Action::Hang {
            desktop.cursor_position()
        } else {
            desktop.cursor()
        };
        let hit = cursor
            .is_some_and(|pos| desktop::on_pet(&self.pet.drawing, &self.rig, self.view.world(pos)));
        // Only layer-shell needs an input region. When we have a global
        // cursor, keep the overlay click-through until it reaches the pet.
        if self.pane.is_layer() {
            let click_through = tracking && !desktop.carried && desktop.has_global_cursor() && !hit;
            let regions = if click_through || desktop.fullscreen {
                None
            } else {
                pet_regions(&self.pet, &self.rig, &self.view, self.pane.dpi())
            };
            desktop.set_pointer_region(regions.as_deref());
        }
        if !tracking {
            return Ok(());
        }
        desktop.route(self.pane.winit_window().map(|w| w.as_ref()), hit)?;
        if let Some(pos) = cursor {
            self.move_pointer(pos, t);
        } else if let Some((target, delta)) = desktop.remote_motion() {
            if delta != Vec2::ZERO {
                self.pet
                    .moved_remote(&self.rig, self.view.world(target), delta, t);
            }
        } else if self.pet.brain.pointer.is_some() {
            self.touch.cancel(&mut self.pet, t);
        }
        Ok(())
    }
    // Wayland delivers pointer buttons through the compositor surface rather
    // than a winit window on the desktop overlay.
    fn pump_platform(&mut self, now: Instant) -> Result<()> {
        // Keep asynchronous cursor and window samples current before the
        // tutorial hands the pet over to the overlay.
        if let Some((_, desktop)) = &mut self.waiting
            && !desktop.uses_window()
        {
            if desktop
                .poll()
                .iter()
                .any(|e| matches!(e, desktop::Event::Closed))
            {
                return Err(desktop::Lost.into());
            }
            desktop.scan(now, false);
            return Ok(());
        }
        #[cfg(target_os = "linux")]
        if let Some(Pane {
            target: PaneTarget::Layer(layer),
            ..
        }) = &self.grab
        {
            let released = layer
                .borrow_mut()
                .poll()
                .iter()
                .any(|e| matches!(e, desktop::Event::Button(false) | desktop::Event::Closed));
            if released || self.fullscreen() {
                self.grab = None;
                if let Some(desktop) = &mut self.desktop {
                    desktop.end_handover();
                }
            }
        }
        let events = self.desktop.as_mut().map(Desktop::poll).unwrap_or_default();
        for event in events {
            match event {
                desktop::Event::Resized => self.resize(),
                desktop::Event::PointerMoved(pos) => {
                    let t = self.start.elapsed().as_secs_f32();
                    if self.fullscreen() || !self.touch.accepts_mouse(t) {
                        continue;
                    }
                    if self.desktop.as_ref().is_some_and(|d| d.carried) {
                        continue;
                    }
                    self.move_pointer(pos, t);
                }
                desktop::Event::PointerLeft => {
                    let t = self.start.elapsed().as_secs_f32();
                    if !self
                        .desktop
                        .as_ref()
                        .is_some_and(|d| d.pressed || d.carried)
                    {
                        self.touch.cancel(&mut self.pet, t);
                    }
                }
                desktop::Event::ContextMenu => self.context_menu(),
                desktop::Event::Scroll(pixels) => {
                    if let Some(menu) = &mut self.menu {
                        self.redraw |= menu.scroll(pixels);
                    }
                }
                desktop::Event::Button(pressed) => {
                    if self.menu_click(pressed) {
                        continue;
                    }
                    #[cfg(target_os = "linux")]
                    if !pressed && self.desktop.as_ref().is_some_and(|d| !d.carried) {
                        self.follow_layer(now);
                        // This release may have arrived in the same batch as
                        // the motion that crossed the output boundary.
                        if self.grab.take().is_some()
                            && let Some(desktop) = &mut self.desktop
                        {
                            desktop.end_handover();
                        }
                    }
                    let t = self.start.elapsed().as_secs_f32();
                    self.overlay_button(pressed, t);
                }
                desktop::Event::Closed => return Err(desktop::Lost.into()),
            }
        }
        Ok(())
    }
    fn overlay_button(&mut self, pressed: bool, t: f32) {
        if self.fullscreen() || !self.touch.accepts_mouse(t) {
            return;
        }
        if self.desktop.as_ref().is_none_or(|d| d.carried) {
            return;
        }
        if pressed && let Some(pos) = self.desktop.as_ref().and_then(Desktop::cursor) {
            self.move_pointer(pos, t);
        }
        if let Some(desktop) = &mut self.desktop {
            desktop.pressed = pressed;
        }
        self.pet.button(&self.rig, pressed, t);
    }
    // Layer-shell binds an overlay to one output. Prepare the new surface
    // before changing the active desktop so a failed move leaves it usable.
    #[cfg(target_os = "linux")]
    fn move_layer(&mut self, name: &str, now: Instant) -> Result<()> {
        let next = desktop::wayland::Layer::on_output(name)?;
        let hand = next.cursor().context("KWin lost the pointer")?;
        let next = Rc::new(RefCell::new(next));
        let target = PaneTarget::Layer(next.clone());
        let surface = target.create_surface(&self.instance)?;
        let pane = Pane::new(target, surface, &self.adapter, &self.renderer.d, true)?;
        anyhow::ensure!(
            pane.config.format == self.pane.config.format,
            "Different output format"
        );
        let desktop = self.desktop.as_mut().context("Missing desktop")?;
        let ratio = pane.dpi() / self.pane.dpi();
        if desktop.pressed && !desktop.carried {
            // Keep the implicit grab mapped, but remove all paint and input
            // on the old screen. Additional crossings keep the same grab.
            let frame = self.pane.surface.get_current_texture()?;
            let target = frame.texture.create_view(&Default::default());
            let mut enc = self.renderer.d.create_command_encoder(&Default::default());
            render::pass(
                &mut enc,
                &target,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            self.renderer.submit(enc);
            frame.present();
            desktop.set_pointer_region(None);
            self.grab = Some(std::mem::replace(&mut self.pane, pane));
        } else {
            self.pane = pane;
        }
        desktop.switch_layer(next.clone(), now);
        self.layer = Some(next);
        // update_windows scans the new output and handles fullscreen changes.
        self.reframe(ratio, Some(hand));
        self.next = self.last;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn follow_layer(&mut self, now: Instant) {
        let Some(target) = self
            .layer
            .as_ref()
            .filter(|_| {
                self.desktop.is_some()
                    && !self.fullscreen()
                    && matches!(
                        self.pet.brain.act,
                        brain::Action::Hold | brain::Action::Hang
                    )
            })
            .and_then(|layer| layer.borrow().crossing())
        else {
            self.failed_output = None;
            return;
        };
        if self.failed_output.as_ref() != Some(&target)
            && let Err(error) = self.move_layer(&target, now)
        {
            eprintln!("Could not move to {target}: {error:#}");
            self.failed_output = Some(target);
        }
    }

    /// How far the window under her has moved her.
    fn update_windows(&mut self, now: Instant) -> Result<Vec2> {
        let mut moved = Vec2::ZERO;
        let Some(desktop) = &mut self.desktop else {
            return Ok(moved);
        };
        let window = self.pane.winit_window().map(AsRef::as_ref);
        let fullscreen = desktop.fullscreen;
        let old_density = desktop.pixels_per_unit();
        let mut switched = desktop.refresh(window, now);
        let mut hand = None;
        if matches!(
            self.pet.brain.act,
            brain::Action::Hold | brain::Action::Hang
        ) && self.touch.accepts_mouse(self.start.elapsed().as_secs_f32())
            && let Some(pos) = desktop.cursor_position()
        {
            hand = desktop.follow(window, now, pos, self.pet.brain.act == brain::Action::Hold);
            switched |= hand.is_some();
            if switched {
                desktop.carried = desktop.pressed;
                hand = Some(hand.unwrap_or(pos));
            }
        }
        let changed = desktop.scan(now, self.pet.brain.tracking_window());
        if changed
            && !switched
            && !desktop.fullscreen
            && let Some(pos) = desktop.contact(&self.pet.brain, &self.view)
            && desktop.follow(window, now, pos, false).is_some()
        {
            desktop.scan(now, true);
            switched = true;
        }
        if fullscreen != desktop.fullscreen {
            (desktop.pressed, desktop.carried) = (false, false);
            desktop.route(window, false)?;
            desktop.set_pointer_region(None);
            self.touch
                .cancel(&mut self.pet, self.start.elapsed().as_secs_f32());
            self.last = now;
            self.pane.request_redraw();
        }
        if switched {
            let ratio = desktop.pixels_per_unit() / old_density;
            self.pane.resize(&self.renderer.d);
            self.reframe(ratio, hand);
        } else if changed && !desktop.fullscreen {
            let before = self.pet.brain.seat();
            desktop.update_surfaces(&mut self.pet.brain, &self.view, 1.);
            if let (Some((old, from)), Some((new, to))) = (before, self.pet.brain.seat())
                && old == new
            {
                moved = to - from;
                self.pet.ride(moved);
            }
        }
        if switched || self.fullscreen() {
            self.close_menu();
        }
        if fullscreen != self.fullscreen() {
            self.sync_audio();
        }
        Ok(moved)
    }

    // The rig can wake at 120 Hz. Reuse the drawing between exposures,
    // including when it slides or spins under the hand.
    fn update(
        &mut self,
        now: Instant,
        draw_inline: bool,
        midnight: Option<i32>,
        sounds: &mut new_year::Sounds,
    ) -> Result<()> {
        self.pump_platform(now)?;
        #[cfg(target_os = "linux")]
        self.follow_layer(now);
        let mut slide = self.update_windows(now)?;
        if self.fullscreen() {
            if let Some(h) = &mut self.pet.brain.habits {
                h.cancel();
            }
            if self.pane.is_layer() {
                self.draw()?;
            }
            self.next = now + Duration::from_millis(300);
            return Ok(());
        }
        let previous = self.pet.frame;
        let first = self.next == self.last;
        let elapsed = now.duration_since(self.last).as_secs_f32();
        self.last = now;
        if let Some(menu) = &mut self.menu {
            let jumping = menu.jumping();
            if menu.advance(elapsed, &self.rig, &self.pet, self.appearance.zoom()) {
                if let Some(pane) = &self.menu_pane {
                    // Include the landing frame so the desktop is cleared once.
                    self.redraw |= jumping || menu.jumping();
                    pane.request_redraw();
                } else {
                    self.redraw = true;
                }
            }
            if menu.finished() {
                self.close_menu();
            }
        }
        // Keep the original desktop pose for the return trip. A recent
        // press can still be using a triangle in the previous outfit.
        if self.menu.is_none() || !self.pet.can_change_outfit() {
            self.pet
                .advance(&self.rig, elapsed, self.start.elapsed().as_secs_f32());
        }
        if self.menu.as_ref().is_none_or(Menu::ready_to_dress)
            && self.wardrobe.dress(
                self.appearance.outfit,
                &mut self.pet,
                &mut self.rig,
                &mut self.renderer,
            )
        {
            if let Some(menu) = &mut self.menu {
                menu.change_outfit(&self.rig);
            }
            self.redraw = true;
        }
        self.teach(elapsed.min(0.21));
        let event = midnight.filter(|_| self.menu.is_none() && self.tutorial.is_none());
        self.redraw |= self.new_year.advance(event, &mut self.pet, sounds);
        if self.output.as_ref().is_some_and(audio::Output::failed) {
            self.output = None;
        }
        if self.output.is_none() && now >= self.retry_audio {
            self.retry_audio = now + Duration::from_secs(5);
            self.output = audio::Output::open().ok();
            self.last = Instant::now();
        }
        self.sync_audio();
        self.poll_desktop()?;
        slide += self.pet.stick();
        if slide.length() * self.view.scale > 0.25 {
            self.slid = Some(now);
        }
        // Stay close behind a moving window, and rest when it does.
        let chasing = self
            .slid
            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(250));
        let interval = if self.menu.is_some() {
            1. / 60.
        } else if self.desktop.is_some() || self.tutorial.is_some() {
            self.pet
                .until_next()
                .min(if chasing { 1. / 120. } else { 1. / 60. })
        } else {
            self.pet.until_next()
        };
        self.next = now + Duration::from_secs_f32(interval);
        if let Some(ms) = event {
            // Wake on the next whole second even between animation frames.
            let beat = 1000 - ms.rem_euclid(1000);
            self.next = self
                .next
                .min(now + Duration::from_millis(beat.min(16) as u64));
        }
        if std::mem::take(&mut self.redraw)
            || first
            || previous != self.pet.frame
            || self.tutorial.is_some()
            || self.leaving.is_some()
            || self.pet.drawing.moved_since(self.shown, self.view.scale)
        {
            if self.pane.is_layer() || draw_inline {
                self.draw()?;
            } else {
                self.pane.request_redraw();
            }
        }
        Ok(())
    }
    fn draw(&mut self) -> Result<()> {
        if self.hidden {
            return Ok(());
        }
        let frame = match self.pane.surface.get_current_texture() {
            Ok(tex) => tex,
            Err(wgpu::SurfaceError::Outdated | wgpu::SurfaceError::Lost) => {
                self.resize();
                return Ok(());
            }
            Err(wgpu::SurfaceError::Timeout) => {
                // The landing can be the last change until the wardrobe closes.
                self.redraw = true;
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        let target = frame.texture.create_view(&Default::default());
        let mut enc = self.renderer.d.create_command_encoder(&Default::default());
        // Clear the overlay once and keep its event loop alive. Hiding the
        // native window can suppress the wake-up when fullscreen ends.
        if self.fullscreen() {
            render::pass(
                &mut enc,
                &target,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            );
            self.renderer.submit(enc);
            frame.present();
            return Ok(());
        }
        if let Some(tutorial) = &mut self.tutorial {
            let (guide, scene) = tutorial.scene(&self.pet);
            self.renderer.paint_lesson(
                &mut enc,
                &target,
                &self.view,
                &self.pet.drawing,
                guide,
                &scene,
            );
        } else {
            // Keep the scissor inside the surface during asynchronous X11 resizes.
            let view = View {
                size: self.pane.size(),
                ..self.view
            };
            if let Some(menu) = &mut self.menu {
                // Motion lines and speech bubbles can extend beyond the preview.
                let comics = std::mem::replace(&mut self.pet.drawing.comics, false);
                if self.menu_pane.is_some() {
                    menu.paint_jump(
                        &mut self.renderer,
                        &mut enc,
                        &target,
                        &view,
                        &self.appearance,
                        &self.pet.drawing,
                    );
                } else {
                    menu.paint(
                        &mut self.renderer,
                        &mut enc,
                        &target,
                        &view,
                        &self.appearance,
                        &self.pet.drawing,
                    );
                    if let Some(window) = self.pane.winit_window() {
                        menu.sync_cursor(window);
                    }
                }
                self.pet.drawing.comics = comics;
            } else {
                self.renderer
                    .paint(&mut enc, &target, &view, &self.pet.drawing);
            }
            if self.menu.is_none()
                && let Some(show) = &mut self.new_year.show
            {
                show.paint(&self.renderer, &mut enc, &target, &view, &self.pet.drawing);
            }
        }
        self.renderer.submit(enc);
        frame.present();
        self.shown = self.pet.drawing.placement();
        // The old window is behind the new one by now. Skip a frame rather
        // than wait if the system has already put it away.
        if let Some(old) = self.leaving.as_mut().filter(|l| !l.hidden)
            && let Ok(frame) = old.pane.surface.get_current_texture()
        {
            let target = frame.texture.create_view(&Default::default());
            let mut enc = self.renderer.d.create_command_encoder(&Default::default());
            let (guide, scene) = old.tutorial.scene(&self.pet);
            self.renderer.paint_lesson(
                &mut enc,
                &target,
                &old.view,
                &self.pet.drawing,
                guide,
                &scene,
            );
            self.renderer.submit(enc);
            frame.present();
        }
        Ok(())
    }
    fn handle(&mut self, event: WindowEvent) -> Result<()> {
        let now = self.start.elapsed().as_secs_f32();
        if self.fullscreen()
            && matches!(
                event,
                WindowEvent::MouseInput { .. }
                    | WindowEvent::CursorMoved { .. }
                    | WindowEvent::Touch(_)
                    | WindowEvent::KeyboardInput { .. }
            )
        {
            return Ok(());
        }
        if !self.touch.accepts_mouse(now)
            && matches!(
                event,
                WindowEvent::CursorMoved { .. }
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::CursorLeft { .. }
            )
        {
            return Ok(());
        }
        if self.menu_pane.is_some()
            && matches!(
                event,
                WindowEvent::Focused(_)
                    | WindowEvent::CursorLeft { .. }
                    | WindowEvent::CursorMoved { .. }
                    | WindowEvent::MouseInput { .. }
                    | WindowEvent::KeyboardInput { .. }
                    | WindowEvent::MouseWheel { .. }
                    | WindowEvent::Touch(_)
            )
        {
            return Ok(());
        }
        match &event {
            WindowEvent::MouseInput {
                button: MouseButton::Right,
                state: ElementState::Pressed,
                ..
            } => {
                self.context_menu();
                return Ok(());
            }
            WindowEvent::MouseInput {
                button: MouseButton::Left,
                state,
                ..
            } if self.menu_click(state.is_pressed())
                || self.frame_click(None, state.is_pressed()) =>
            {
                return Ok(());
            }
            WindowEvent::Touch(finger)
                if self.tutorial.is_some()
                    && matches!(finger.phase, TouchPhase::Started | TouchPhase::Ended) =>
            {
                let at = Vec2::new(finger.location.x as f32, finger.location.y as f32);
                if self.frame_click(Some(at), finger.phase == TouchPhase::Started) {
                    return Ok(());
                }
            }
            WindowEvent::CursorLeft { .. } => self.point_at_frame(None),
            WindowEvent::MouseWheel { delta, .. } if self.menu.is_some() => {
                use winit::event::MouseScrollDelta;
                let pixels = match delta {
                    MouseScrollDelta::LineDelta(_, lines) => -lines * 40.,
                    MouseScrollDelta::PixelDelta(p) => -p.y as f32 / self.pane.dpi(),
                };
                self.redraw |= self.menu.as_mut().unwrap().scroll(pixels);
                return Ok(());
            }
            WindowEvent::Focused(false) => self.dismiss_menu(),
            WindowEvent::Occluded(true) => self.close_menu(),
            WindowEvent::KeyboardInput { event, .. } if self.menu.is_some() => {
                if event.state.is_pressed() {
                    self.menu_action = self
                        .menu
                        .as_mut()
                        .unwrap()
                        .key(&event.logical_key, event.repeat);
                    self.redraw = true;
                }
                return Ok(());
            }
            WindowEvent::Touch(_) if self.menu.is_some() => return Ok(()),
            _ => {}
        }
        // A quick drag can cross a seam and end between two animation ticks.
        // Move the hand into the new view before giving gravity the release.
        if self.pet.brain.act == brain::Action::Hold
            && matches!(
                event,
                WindowEvent::MouseInput {
                    button: MouseButton::Left,
                    state: ElementState::Released,
                    ..
                }
            )
        {
            self.update_windows(Instant::now())?;
        }
        if let Some(desktop) = &mut self.desktop {
            // The hand is followed directly until it lets go of her.
            if desktop.carried
                && matches!(
                    event,
                    WindowEvent::CursorMoved { .. }
                        | WindowEvent::MouseInput { .. }
                        | WindowEvent::Focused(_)
                        | WindowEvent::Occluded(true)
                        | WindowEvent::Touch(_)
                )
            {
                return Ok(());
            }
            match &event {
                WindowEvent::MouseInput {
                    state,
                    button: MouseButton::Left,
                    ..
                } => {
                    desktop.pressed = state.is_pressed();
                }
                WindowEvent::Focused(false) | WindowEvent::Occluded(true) => {
                    desktop.pressed = false
                }
                // Changing native click-through can itself deliver CursorLeft.
                WindowEvent::CursorLeft { .. } => return Ok(()),
                _ => {}
            }
        }
        match event {
            WindowEvent::ScaleFactorChanged {
                mut inner_size_writer,
                ..
            } => {
                if let Some(desktop) = &self.desktop {
                    let _ = inner_size_writer.request_inner_size(desktop.size());
                }
                self.resize();
            }
            WindowEvent::Resized(_) => self.resize(),
            WindowEvent::Occluded(hide) => {
                let changed = self.hidden != hide;
                self.hidden = hide;
                self.sync_audio();
                self.last = Instant::now();
                self.next = self.last;
                if changed && let Some(habits) = &mut self.pet.brain.habits {
                    habits.set_occluded(hide, now);
                }
                if hide {
                    self.touch.cancel(&mut self.pet, now);
                }
            }
            WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => {
                self.touch.cancel(&mut self.pet, now);
            }
            WindowEvent::Touch(finger) if !self.hidden => {
                self.touch.event(
                    finger,
                    now,
                    &self.view,
                    self.pane.scale_factor(),
                    &self.rig,
                    &mut self.pet,
                );
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.move_pointer(Vec2::new(position.x as f32, position.y as f32), now);
            }
            WindowEvent::MouseInput {
                state,
                button: MouseButton::Left,
                ..
            } => {
                self.pet
                    .button(&self.rig, state == ElementState::Pressed, now);
            }
            WindowEvent::KeyboardInput { event, .. }
                if event.state.is_pressed() && !event.repeat =>
            {
                match event.logical_key {
                    Key::Named(NamedKey::Space)
                        if !self.pet.brain.act.direct() && self.pet.brain.tail_grip.is_none() =>
                    {
                        self.pet.voice.requested_hop = true;
                        self.pet.brain.enter(brain::Action::Hop)
                    }
                    _ => {}
                }
            }
            WindowEvent::RedrawRequested => self.draw()?,
            _ => {}
        }
        Ok(())
    }
    // The tutorial window still owns the pointer grab while the lifted hand
    // is held down, so its release and motion arrive there rather than on the
    // new desktop surface.
    fn handle_leaving(&mut self, event: WindowEvent) {
        let Some(leaving) = &self.leaving else {
            return;
        };
        match event {
            WindowEvent::MouseInput {
                state: ElementState::Released,
                button: MouseButton::Left,
                ..
            } => {
                if let Some(desktop) = &mut self.desktop {
                    desktop.end_handover();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                let Some(window) = leaving.pane.winit_window().cloned() else {
                    return;
                };
                let Some(desktop) = &mut self.desktop else {
                    return;
                };
                if let Some(pos) =
                    desktop.locate(&window, Vec2::new(position.x as f32, position.y as f32))
                {
                    desktop.set_cursor_override(pos);
                }
            }
            _ => {}
        }
    }
}

/// The pet's clickable rectangles in overlay pixels. One box per mesh part
/// keeps clicks beside her hands, tails and feet going to the window below.
fn pet_regions(pet: &Pet, rig: &Rig, view: &View, dpi: f32) -> Option<Vec<(f32, f32, f32, f32)>> {
    let pad = 2. * dpi;
    let mut rects = Vec::new();
    for part in &rig.parts {
        let mut lo = Vec2::splat(f32::INFINITY);
        let mut hi = Vec2::splat(f32::NEG_INFINITY);
        for index in part.vertices.clone() {
            let Some(point) = pet.drawing.points.get(index) else {
                continue;
            };
            let screen = view.screen(pet.drawing.screen_point(point.truncate()));
            lo = lo.min(screen);
            hi = hi.max(screen);
        }
        if !lo.is_finite() || !hi.is_finite() {
            continue;
        }
        rects.push((lo.x - pad, lo.y - pad, hi.x + pad, hi.y + pad));
    }
    if rects.is_empty() {
        let (lo, hi) = pet.drawing.bounds();
        let a = view.screen(lo);
        let b = view.screen(hi);
        if !a.is_finite() || !b.is_finite() {
            return None;
        }
        rects.push((
            a.x.min(b.x) - pad,
            a.y.min(b.y) - pad,
            a.x.max(b.x) + pad,
            a.y.max(b.y) + pad,
        ));
    }
    Some(rects)
}
// Resizing around the pointer preserves a grip, including gesture history.
// Otherwise preserve the feet. A window contact is updated by set_ledges.
fn reposition(pet: &mut Pet, old: &View, new: &View, ratio: f32, hand: Option<Vec2>) {
    if matches!(pet.brain.act, brain::Action::Hold | brain::Action::Hang)
        && let Some(q) = pet.brain.pointer
    {
        let at = hand.unwrap_or_else(|| old.screen(q));
        pet.relocate(new.world(at) - q);
    } else {
        pet.brain.resize_floor(ratio);
    }
}

/// Her view of a window and how far she can go in it. Beside a waiting
/// desktop, the window is the tutorial's and shows her at her desktop size.
fn stage(
    pane: &Pane,
    desktop: Option<&Desktop>,
    waiting: Option<&(Pane, Desktop)>,
    zoom: f32,
) -> (View, Vec2) {
    let ([w, h], dpi) = (pane.size(), pane.dpi());
    if let Some((home, _)) = waiting {
        let card = Card::new([w, h], dpi, true);
        let [w, h] = home.size();
        let view = card.view(&desktop::view(w, h, dpi, 1.));
        let limits = card.limits(&view);
        return (view, limits);
    }
    let view = desktop.map_or_else(|| View::new(w, h, zoom), |d| d.view(zoom));
    let limits = view.limits();
    (view, limits)
}

fn ignore_window_event(event: &WindowEvent, exiting: bool) -> bool {
    // winit can tear down each window before App::exiting. On macOS a
    // system quit can even send Destroyed before the exit flag is set.
    // Clicking an individual close button goes through CloseRequested.
    exiting || (cfg!(target_os = "macos") && matches!(event, WindowEvent::Destroyed))
}

struct App {
    stages: Vec<Stage>,
    play_habits: bool,
    // Previously saved companions are restored in the order they are called.
    waiting_appearances: std::collections::VecDeque<Appearance>,
    // Also carry the group across a Wayland restart after losing an output.
    launch_count: usize,
    company: company::Company,
    new_year_sounds: new_year::Sounds,
    tray: Option<Tray>,
    updates: update::Updates,
    start_on_login: bool,
    settings: Settings,
    // Shared launch preference, independent of each pet's current screen.
    display: Option<String>,
    proxy: Proxy,
    error: Option<anyhow::Error>,
}
impl App {
    fn prepare_outfit(&mut self, index: usize, outfit: Outfit) -> Result<()> {
        let stage = &self.stages[index];
        if stage.wardrobe.target(stage.rig.outfit) == outfit {
            return Ok(());
        }
        // Picking the original card again before the reveal cancels the swap.
        if outfit == stage.rig.outfit {
            self.stages[index].wardrobe.next = None;
            return Ok(());
        }
        self.stages[index].wardrobe = Wardrobe::prepare(
            outfit,
            &stage.renderer,
            stage.pane.config.format,
            self.stages.iter().flat_map(Stage::outfits),
        )?;
        Ok(())
    }

    fn sync_tray(&self) {
        if let Some(tray) = &self.tray {
            tray.set_state(self.settings, self.start_on_login, self.updates.status());
        }
    }

    fn save(&self) {
        let appearances: Vec<_> = self
            .stages
            .iter()
            .map(|stage| stage.appearance.clone())
            .chain(self.waiting_appearances.iter().cloned())
            .collect();
        self.settings.save(self.display.as_deref(), &appearances);
    }

    fn save_settings(&mut self) {
        self.save();
        for stage in &mut self.stages {
            stage.apply_settings(self.settings);
        }
    }

    fn menu_action(&mut self, el: &ActiveEventLoop, index: usize, action: MenuAction) {
        let stage = &mut self.stages[index];
        match action {
            MenuAction::Close => return stage.dismiss_menu(),
            MenuAction::Open(guide::menu::Page::Wardrobe) => {
                stage.open_picker(el);
                return;
            }
            MenuAction::Open(page) => {
                if let Some(menu) = &mut stage.menu {
                    menu.show(page);
                    stage.redraw = true;
                }
                return;
            }
            MenuAction::SendHome => {
                if self.stages.len() == 1 {
                    el.exit();
                } else {
                    self.stages[index].close_menu();
                    self.remove(index, Removal::Dismiss);
                }
                return;
            }
            MenuAction::Size(percent) => {
                if stage.menu.as_ref().is_some_and(Menu::choosing_size) {
                    stage.close_menu();
                }
                if stage.appearance.size_percent == percent {
                    return;
                }
                stage.appearance.size_percent = percent;
                if stage.tutorial.is_none() {
                    stage.reframe(1., None);
                }
            }
            MenuAction::Outfit(outfit) => {
                let calendar = new_year::calendar();
                if !calendar.allows(outfit) || stage.appearance.outfit == outfit {
                    return;
                }
                if let Err(e) = self.prepare_outfit(index, outfit) {
                    eprintln!("Could not change Migu's outfit: {e:#}");
                    return;
                }
                let stage = &mut self.stages[index];
                stage.appearance.select_outfit(outfit, calendar.day);
                if stage.wardrobe.next.is_some()
                    && let Some(menu) = &mut stage.menu
                {
                    menu.start_turn();
                }
            }
        }
        self.stages[index].redraw = true;
        self.save();
    }

    fn carried_to(&mut self, el: &ActiveEventLoop, usage: DisplayUse) -> Option<String> {
        let desktops = self.stages.iter_mut().filter_map(|s| s.desktop.as_mut());
        desktop::carried_to(el, desktops, usage)
    }

    fn remember_display(&mut self, el: &ActiveEventLoop, usage: DisplayUse) {
        if let Some(display) = self.carried_to(el, usage)
            && self.display.as_ref() != Some(&display)
        {
            self.display = Some(display);
            self.save();
        }
    }

    fn add(&mut self, el: &ActiveEventLoop) -> Result<()> {
        // Keep later launches in the same windowed session. A tutorial with
        // a hidden desktop pane is still an overlay session.
        #[cfg(target_os = "linux")]
        if self
            .stages
            .first()
            .is_some_and(|s| s.desktop.is_none() && s.waiting.is_none())
        {
            return self.add_stage(el, None);
        }
        let pending = self.carried_to(el, DisplayUse::Add);
        let desktop = Desktop::new(el, pending.as_deref().or(self.display.as_deref()));
        // A stage isn't registered until initialization succeeds. Drop the
        // failed surface and its Wayland connection before creating another.
        let result = self.add_stage(el, desktop);
        #[cfg(target_os = "linux")]
        let result = with_window_fallback(result, || self.add_stage(el, None));
        result
    }

    fn add_stage(&mut self, el: &ActiveEventLoop, desktop: Option<Desktop>) -> Result<()> {
        let first = self.stages.is_empty();
        let tutorial = first && !self.settings.tutorial_done;
        let attributes = Window::default_attributes().with_title(strings::PRODUCT);
        #[cfg(target_os = "linux")]
        let attributes = {
            use winit::platform::x11::WindowAttributesExtX11;
            // Wayland reads the same name as its application ID.
            attributes.with_name(strings::APP_ID, "migu")
        };
        #[cfg(windows)]
        let attributes = {
            use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
            use winit::window::Icon;
            attributes
                .with_window_icon(Icon::from_resource(1, Some((32, 32).into())).ok())
                .with_taskbar_icon(Icon::from_resource(1, Some((64, 64).into())).ok())
        };
        let (window, lesson) = if let Some(d) = &desktop {
            let home = if d.uses_window() {
                let home = d.attributes(attributes.clone()).with_visible(!tutorial);
                let home = el.create_window(home)?;
                #[cfg(target_os = "macos")]
                desktop::join_all_spaces(&home);
                #[cfg(windows)]
                desktop::brand(&home);
                Some(home)
            } else {
                None
            };
            let lesson = d.panel(attributes, guide::SIZE, None);
            let lesson = tutorial.then(|| el.create_window(lesson)).transpose()?;
            (home, lesson)
        } else {
            let attributes = attributes
                .with_inner_size(LogicalSize::new(1024., 704.))
                .with_min_inner_size(LogicalSize::new(512., 400.));
            (Some(el.create_window(attributes)?), None)
        };
        // Use the same portrait for a running Dock tile and the bundle,
        // even for cargo run or when the Dock cached an earlier build.
        // The icon export test must also work before the first PNG exists.
        #[cfg(all(target_os = "macos", not(test)))]
        if first {
            use objc2::ClassType;
            use objc2_app_kit::{NSApplication, NSImage};
            use objc2_foundation::{MainThreadMarker, NSData};

            let data = NSData::with_bytes(include_bytes!("../assets/icons/icon.png"));
            if let Some(mtm) = MainThreadMarker::new()
                && let Some(icon) = NSImage::initWithData(NSImage::alloc(), &data)
            {
                let app = NSApplication::sharedApplication(mtm);
                // SAFETY: winit has initialized AppKit on this main thread.
                // The application retains the decoded image.
                unsafe { app.setApplicationIconImage(Some(&icon)) };
            }
        }
        let mut stage = pollster::block_on(Stage::new(
            window.map(Arc::new),
            desktop,
            lesson.map(Arc::new),
            self.settings,
            self.waiting_appearances
                .front()
                .cloned()
                .unwrap_or_default(),
            tutorial.then(Language::system),
            &self.stages,
        ))?;
        self.waiting_appearances.pop_front();
        if self.play_habits
            && let [other] = self.stages.as_slice()
        {
            // The low bit gives a lone pet's new companion the opposite taste.
            stage.habits_seed = (stage.habits_seed & !1) | ((other.habits_seed ^ 1) & 1);
        }
        self.stages.push(stage);
        self.stage_count_changed();
        Ok(())
    }

    fn stage_failed(&mut self, el: &ActiveEventLoop, index: usize, error: anyhow::Error) {
        #[cfg(target_os = "linux")]
        if isolated_surface_error(self.stages.len(), &error) {
            eprintln!(
                "Closing Migu {} after a presentation error: {error:#}",
                index + 1
            );
            self.remove(index, Removal::SurfaceFailure);
            self.sync_tray();
            return;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = index;
        self.error = Some(error);
        el.exit();
    }

    fn close(&mut self, el: &ActiveEventLoop, index: usize) {
        if self.stages.len() == 1 {
            el.exit();
        } else {
            self.remove(index, Removal::Dismiss);
            self.sync_tray();
        }
    }

    fn remove(&mut self, index: usize, reason: Removal) {
        let closed_lesson = self.stages[index].waiting.is_some();
        let appearance = self.stages.remove(index).appearance;
        reason.apply(appearance, &mut self.waiting_appearances);
        self.save();
        if closed_lesson && let Some(desktop) = self.stages.iter().find_map(|s| s.desktop.as_ref())
        {
            desktop.become_pet();
        }
        self.stage_count_changed();
    }

    fn stage_count_changed(&mut self) {
        let count = self.stages.len();
        self.company.changed(count, Instant::now());
        if self.play_habits {
            let solo = count == 1;
            for stage in &mut self.stages {
                if let Some(habits) = &mut stage.pet.brain.habits {
                    habits.set_solo(solo, stage.start.elapsed().as_secs_f32());
                } else {
                    stage.start_habits(solo);
                }
            }
        }
    }
}
impl ApplicationHandler<Command> for App {
    fn user_event(&mut self, el: &ActiveEventLoop, command: Command) {
        if el.exiting() {
            return;
        }
        match command {
            Command::Add if self.stages.is_empty() => {
                // winit may deliver queued launches before the first resume.
                self.launch_count += 1;
                return;
            }
            Command::Add => {
                if let Err(e) = self.add(el) {
                    eprintln!("Could not add Migu: {e:#}");
                }
            }
            Command::ToggleSound => {
                self.settings.sound = !self.settings.sound;
                self.save_settings();
            }
            Command::ToggleMouseShake => {
                self.settings.mouse_shake_calls = !self.settings.mouse_shake_calls;
                self.save_settings();
            }
            Command::ToggleStartup => {
                if let Err(e) = autostart::set_enabled(!self.start_on_login) {
                    eprintln!("Could not update startup setting: {e:#}");
                }
                match autostart::enabled() {
                    Ok(enabled) => self.start_on_login = enabled,
                    Err(e) => eprintln!("Could not read startup setting: {e:#}"),
                }
            }
            Command::Update => self.updates.click(&self.proxy),
            Command::UpdateReady => {
                if self.updates.finish(self.stages.len()) {
                    return el.exit();
                }
            }
            // Only a new process can move from Wayland to Xwayland.
            #[cfg(target_os = "linux")]
            Command::ToDesktop => {
                self.error = Some(desktop::Lost.into());
                return el.exit();
            }
            Command::Quit => return el.exit(),
        }
        // Native checkboxes can uncheck themselves when clicked again.
        self.sync_tray();
    }
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if !self.stages.is_empty() {
            return;
        }
        for _ in 0..self.launch_count {
            if let Err(e) = self.add(el) {
                if self.stages.is_empty() {
                    self.error = Some(e);
                    el.exit();
                    return;
                }
                eprintln!("Could not add Migu: {e:#}");
                break;
            }
        }
        // She can still play without a tray, such as on a bare X11 session.
        match Tray::new(
            Language::system(),
            self.settings,
            self.start_on_login,
            self.proxy.clone(),
        ) {
            Ok(tray) => {
                self.tray = Some(tray);
                self.updates.check(&self.proxy);
                self.sync_tray();
            }
            Err(e) => eprintln!("No tray icon: {e}"),
        }
    }
    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if ignore_window_event(&event, el.exiting()) {
            return;
        }
        if let Some(index) = self
            .stages
            .iter()
            .position(|s| s.menu_pane.as_ref().and_then(Pane::window_id) == Some(id))
        {
            match self.stages[index].picker_event(event) {
                Ok(Some(action)) => self.menu_action(el, index, action),
                Ok(None) => {}
                Err(e) => {
                    eprintln!("Could not draw the wardrobe: {e:#}");
                    self.stages[index].close_menu();
                }
            }
            return;
        }
        let Some(index) = self
            .stages
            .iter()
            .position(|s| s.pane.window_id() == Some(id))
        else {
            // A desktop window still waiting, or a tutorial already over.
            if let Some(s) = self.stages.iter_mut().find(|s| {
                s.leaving
                    .as_ref()
                    .is_some_and(|l| l.pane.window_id() == Some(id))
            }) {
                s.handle_leaving(event);
            }
            return;
        };
        if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
            return self.close(el, index);
        }
        // Windowed sessions may have no system tray.
        if let WindowEvent::KeyboardInput { event, .. } = &event
            && event.state.is_pressed()
            && !event.repeat
        {
            if event.physical_key == KeyCode::KeyS
                || matches!(&event.logical_key, Key::Character(key) if key.eq_ignore_ascii_case("s"))
            {
                let size = self.stages[index].appearance.next_size();
                return self.menu_action(el, index, MenuAction::Size(size));
            }
            if matches!(&event.logical_key, Key::Character(key) if key.eq_ignore_ascii_case("m")) {
                return self.user_event(el, Command::ToggleSound);
            }
        }
        if let Err(e) = self.stages[index].handle(event) {
            self.stage_failed(el, index, e);
        } else if std::mem::take(&mut self.stages[index].closed) {
            self.close(el, index);
        } else if let Some(action) = self.stages[index].menu_action.take() {
            self.menu_action(el, index, action);
        }
    }
    fn exiting(&mut self, el: &ActiveEventLoop) {
        self.remember_display(el, DisplayUse::Quit(Instant::now()));
        // Drop the GPU surfaces before winit tears down the Wayland connection.
        if !self.stages.is_empty() {
            self.launch_count = self.stages.len();
        }
        self.stages.clear();
    }
    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if el.exiting() {
            return;
        }
        let now = Instant::now();
        if self.updates.due(now) {
            self.updates.check(&self.proxy);
            self.sync_tray();
        }
        let mut wake = self
            .updates
            .next_check()
            .unwrap_or(now + Duration::from_secs(60));
        // On Windows, winit returns here after a single WM_PAINT. A moving
        // window can request another paint before its neighbors get theirs.
        // Draw each changed stage on its own tick when sharing the loop.
        let draw_inline = cfg!(windows) && self.stages.len() > 1;
        // Don't make the hand wait for every other pose and presentation.
        let first = if draw_inline {
            self.stages
                .iter()
                .position(|s| s.pet.brain.act == brain::Action::Hold)
                .unwrap_or(0)
        } else {
            0
        };
        let solo = self.stages.len() == 1;
        // All companions count together, with one set of sounds per desktop.
        let calendar = new_year::calendar();
        let midnight = calendar.event;
        for index in (first..self.stages.len()).chain(0..first) {
            let s = &mut self.stages[index];
            let target = calendar.prepare(&mut s.appearance, s.rig.outfit);
            if let Err(e) = self.prepare_outfit(index, target) {
                eprintln!("Could not prepare Migu's outfit: {e:#}");
            }
            let s = &mut self.stages[index];
            if let Some(menu) = &mut s.menu {
                s.redraw |= menu.set_calendar(calendar);
            }
            if now >= s.next {
                let result = if s.hidden {
                    // An unplugged display may leave its overlay occluded.
                    s.next = now + Duration::from_secs(1);
                    s.update_windows(now).map(|_| ())
                } else {
                    s.update(now, draw_inline, midnight, &mut self.new_year_sounds)
                };
                if let Err(e) = result {
                    self.stage_failed(el, index, e);
                    if !el.exiting() {
                        el.set_control_flow(ControlFlow::Poll);
                    }
                    return;
                }
            }
            if self.play_habits {
                s.start_habits(solo);
            }
            if !s.hidden || s.desktop.is_some() {
                wake = wake.min(s.next);
            }
        }
        // One panel at a time. They would cover each other's pets.
        if let Some(opened) = self
            .stages
            .iter_mut()
            .position(|s| std::mem::take(&mut s.menu_opened))
        {
            for index in (0..self.stages.len()).filter(|&index| index != opened) {
                let stage = &mut self.stages[index];
                stage.menu_opened = false;
                stage.dismiss_menu();
                // The new panel now owes the focus to the same app.
                #[cfg(target_os = "macos")]
                if let Some(focus) = stage.borrowed_focus.take() {
                    self.stages[opened].borrowed_focus = Some(focus);
                }
            }
        }
        // Wayland button events are polled inside Stage::update. Remove
        // stages only after that loop, from the end to keep indices valid.
        for index in (0..self.stages.len()).rev() {
            if let Some(action) = self.stages[index].menu_action.take() {
                self.menu_action(el, index, action);
                if el.exiting() {
                    return;
                }
            }
        }
        if !self.settings.tutorial_done && self.stages.iter().any(|s| s.settings.tutorial_done) {
            self.settings.tutorial_done = true;
            self.save_settings();
        }
        self.remember_display(el, DisplayUse::Save(now));
        self.company.update(&mut self.stages, now);
        el.set_control_flow(ControlFlow::WaitUntil(wake));
    }
}
fn main() -> Result<()> {
    if std::env::args_os().any(|s| s == "--version") {
        println!("{} v{}", strings::PRODUCT, update::VERSION);
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if std::env::args_os().any(|s| s == "--check-input") {
        println!("{}", desktop::wayland::input::diagnose());
        return Ok(());
    }
    let Some(mut instance) = instance::acquire()? else {
        return Ok(());
    };
    #[cfg(windows)]
    desktop::identify();
    let (mut settings, display, companions) = Settings::load();
    if std::env::args_os().any(|s| s == "--tutorial") {
        settings.tutorial_done = false;
    }
    let mut builder = EventLoop::<Command>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        // The bundle starts as a menu bar app. Only a real window, or the
        // tutorial that looks like one, gets a Dock icon.
        let pet = desktop::requested() && settings.tutorial_done;
        builder
            .with_activate_ignoring_other_apps(!pet)
            .with_activation_policy(if pet {
                ActivationPolicy::Accessory
            } else {
                ActivationPolicy::Regular
            });
    }
    #[cfg(target_os = "linux")]
    if desktop::requested() && desktop::shell::get().is_some() {
        use winit::platform::x11::EventLoopBuilderExtX11;
        // Wayland has no way to place her or keep her on top. Xwayland does.
        builder.with_x11();
    }
    let event_loop = builder.build()?;
    #[cfg(target_os = "macos")]
    reopen::install(event_loop.create_proxy());
    instance.listen(event_loop.create_proxy());
    #[cfg(target_os = "linux")]
    if desktop::requested() {
        desktop::shell::wait_for_extension(event_loop.create_proxy());
    }
    let mut app = App {
        stages: Vec::new(),
        play_habits: std::env::args_os().any(|s| s == "--play-habits"),
        waiting_appearances: companions.into(),
        launch_count: update::launch_count(),
        company: company::Company::default(),
        new_year_sounds: new_year::Sounds::default(),
        tray: None,
        updates: update::Updates::default(),
        start_on_login: autostart::enabled().unwrap_or_else(|e| {
            eprintln!("Could not read startup setting: {e:#}");
            false
        }),
        settings,
        display,
        proxy: event_loop.create_proxy(),
        error: None,
    };
    event_loop.run_app(&mut app)?;
    let error = app.error.take();
    #[cfg(target_os = "linux")]
    let count = app.launch_count;
    let restart = app.updates.restart.take();
    // Leave the desktop tidy before anything else happens.
    drop(app);
    drop(instance);
    // A replacement launched before the instance lock is released would
    // just ask this process for one more pet.
    if let Some(restart) = restart {
        return restart.launch();
    }
    match error {
        #[cfg(target_os = "linux")]
        Some(error) if error.is::<desktop::Lost>() => Err(desktop::start_over(count)),
        Some(error) => Err(error),
        None => Ok(()),
    }
}
