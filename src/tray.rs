//! The menu bar or notification area. It is the one control that stays
//! within reach once she has no window and no Dock or taskbar icon.
use crate::{
    settings::Settings,
    strings::{Language, PRODUCT},
    update::{self, Status},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Add,
    ToggleSound,
    ToggleMouseShake,
    ToggleStartup,
    Update,
    /// Lets a background update task refresh the native menu on the UI loop.
    UpdateReady,
    /// The Shell extension has come while she is in a window.
    #[cfg(target_os = "linux")]
    ToDesktop,
    Quit,
}

pub type Proxy = winit::event_loop::EventLoopProxy<Command>;

fn version_text(version: [u32; 3]) -> String {
    format!("{}.{}.{}", version[0], version[1], version[2])
}

fn update_item(language: Language, status: Status) -> (String, bool) {
    let text = language.strings();
    match status {
        Status::Checking => (text.update_checking.into(), false),
        Status::Current => (text.update_current.into(), true),
        Status::Available(version) => (
            text.update_available
                .replace("{version}", &version_text(version)),
            true,
        ),
        Status::Installing => (text.update_installing.into(), false),
        Status::CheckFailed => (text.update_failed.into(), true),
        Status::InstallFailed => (text.update_install_failed.into(), true),
        Status::Manual(version) => (
            text.update_manual
                .replace("{version}", &version_text(version)),
            true,
        ),
    }
}

pub const WEBSITE: &str = "https://migu.mercen.net";

pub(crate) fn open_url(url: &'static str) {
    use std::process::Command;

    // Some desktop launchers wait for the browser to close.
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        let mut opener = Command::new("/usr/bin/open");
        #[cfg(windows)]
        let mut opener = {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let mut cmd = Command::new("cmd.exe");
            cmd.creation_flags(CREATE_NO_WINDOW)
                .args(["/D", "/C", "start", ""]);
            cmd
        };
        #[cfg(not(any(target_os = "macos", windows)))]
        let mut opener = Command::new("xdg-open");

        match opener.arg(url).status() {
            Ok(status) if status.success() => {}
            Ok(status) => eprintln!("Could not open {PRODUCT} website: {status}"),
            Err(err) => eprintln!("Could not open {PRODUCT} website: {err}"),
        }
    });
}

// The menu bar tints this mask. Regenerate from assets/icons/tray-macos.svg with
// sips -s format png assets/icons/tray-macos.svg --out assets/icons/tray-macos@2x.png
#[cfg(any(target_os = "macos", test))]
const MENU_TEMPLATE: &[u8] = include_bytes!("../assets/icons/tray-macos@2x.png");

#[cfg(any(target_os = "macos", test))]
use crate::bitmap::read_rgba;

#[cfg(any(not(target_os = "macos"), test))]
fn portrait(size: usize) -> anyhow::Result<Vec<u8>> {
    crate::bitmap::square(include_bytes!("../assets/icons/icon.png"), size)
}

#[cfg(any(target_os = "macos", windows))]
mod native {
    use super::*;
    use crate::{
        guide::menu::{Action, Page},
        settings::SIZES,
    };
    use anyhow::Result;
    use std::sync::{Arc, OnceLock};
    use tray_icon::{
        Icon, TrayIcon, TrayIconBuilder,
        menu::{
            CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
        },
    };
    use winit::{
        raw_window_handle::{HasWindowHandle, RawWindowHandle},
        window::Window,
    };

    pub fn pet_menu(window: &Window, language: Language, size: u16) -> Result<Option<Action>> {
        let handle = window.window_handle()?;
        let text = language.strings();
        let outfit = MenuItem::new(text.outfit, true, None);
        let sizes = Submenu::new(text.size, true);
        let home = MenuItem::new(text.remove, true, None);
        let mut actions = vec![
            (outfit.id().clone(), Action::Open(Page::Wardrobe)),
            (home.id().clone(), Action::SendHome),
        ];
        for percent in SIZES {
            let item = CheckMenuItem::new(format!("{percent}%"), true, percent == size, None);
            sizes.append(&item)?;
            actions.push((item.id().clone(), Action::Size(percent)));
        }
        let menu = Menu::with_items(&[&outfit, &sizes, &home])?;

        // AppKit and Win32 deliver the selection before tracking returns. The
        // handler is process-wide, so keep forwarding unrelated tray events.
        let selected = Arc::new(OnceLock::new());
        let choice = selected.clone();
        let previous = MenuEvent::set_event_handler(None);
        let tray = previous.clone();
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if let Some((_, action)) = actions.iter().find(|(id, _)| *id == event.id) {
                let _ = choice.set(*action);
            } else if let Some(tray) = &tray {
                tray(event);
            }
        })));
        // SAFETY: the event-loop thread borrows this live window for the
        // entire synchronous popup. None anchors it at the system pointer.
        match handle.as_raw() {
            #[cfg(target_os = "macos")]
            RawWindowHandle::AppKit(view) => unsafe {
                menu.show_context_menu_for_nsview(view.ns_view.as_ptr(), None)
            },
            #[cfg(windows)]
            RawWindowHandle::Win32(win) => unsafe {
                menu.show_context_menu_for_hwnd(win.hwnd.get(), None)
            },
            _ => false,
        };
        MenuEvent::set_event_handler(previous);
        Ok(selected.get().copied())
    }

    pub struct Tray {
        _icon: TrayIcon,
        language: Language,
        update: MenuItem,
        sound: CheckMenuItem,
        mouse_shake_calls: CheckMenuItem,
        startup: CheckMenuItem,
    }

    impl Tray {
        pub fn new(
            language: Language,
            settings: Settings,
            start_on_login: bool,
            proxy: Proxy,
        ) -> Result<Self> {
            let text = language.strings();
            let sound = CheckMenuItem::new(text.sound, true, settings.sound, None);
            let mouse_shake_calls = CheckMenuItem::new(
                text.mouse_shake_calls,
                true,
                settings.mouse_shake_calls,
                None,
            );
            let startup = CheckMenuItem::new(text.start_on_login, true, start_on_login, None);
            let preferences = Submenu::new(text.settings, true);
            preferences.append_items(&[&sound, &mouse_shake_calls, &startup])?;
            let version = MenuItem::new(format!("{PRODUCT} v{}", update::VERSION), false, None);
            let (update_text, update_enabled) = update_item(language, Status::Checking);
            let update = MenuItem::new(update_text, update_enabled, None);
            let website = MenuItem::new(text.website, true, None);
            let quit = MenuItem::new(text.quit, true, None);
            let menu = Menu::new();
            menu.append_items(&[
                &version,
                &update,
                &PredefinedMenuItem::separator(),
                &preferences,
                &website,
                &PredefinedMenuItem::separator(),
                &quit,
            ])?;
            let update_id = update.id().clone();
            let login = startup.id().clone();
            let mouse_shake_toggle = mouse_shake_calls.id().clone();
            let website = website.id().clone();
            let (toggle, quit) = (sound.id().clone(), quit.id().clone());
            MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
                let command = if event.id == update_id {
                    Command::Update
                } else if event.id == toggle {
                    Command::ToggleSound
                } else if event.id == mouse_shake_toggle {
                    Command::ToggleMouseShake
                } else if event.id == login {
                    Command::ToggleStartup
                } else if event.id == website {
                    return open_url(WEBSITE);
                } else if event.id == quit {
                    Command::Quit
                } else {
                    return;
                };
                let _ = proxy.send_event(command);
            })));
            // Menu commands have a separate handler. Leaving raw icon events
            // unhandled queues every mouse movement for the life of the app.
            tray_icon::TrayIconEvent::set_event_handler(Some(|_| {}));
            let builder = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(PRODUCT);
            #[cfg(target_os = "macos")]
            let builder = {
                let (info, pixels) = read_rgba(MENU_TEMPLATE)?;
                let icon = Icon::from_rgba_with_scale(pixels, info.width, info.height, 2.0)?;
                builder.with_icon_templated(icon)
            };
            #[cfg(windows)]
            let builder = builder.with_icon(Icon::from_rgba(portrait(32)?, 32, 32)?);
            let icon = builder.build()?;
            Ok(Self {
                _icon: icon,
                language,
                update,
                sound,
                mouse_shake_calls,
                startup,
            })
        }

        pub fn set_state(&self, settings: Settings, start_on_login: bool, status: Status) {
            let (text, enabled) = update_item(self.language, status);
            self.update.set_text(text);
            self.update.set_enabled(enabled);
            self.sound.set_checked(settings.sound);
            self.mouse_shake_calls
                .set_checked(settings.mouse_shake_calls);
            self.startup.set_checked(start_on_login);
        }
    }
}

// Linux desktops that show tray icons speak StatusNotifierItem over D-Bus.
#[cfg(target_os = "linux")]
mod native {
    use super::*;
    use crate::desktop::shell;
    use anyhow::Result;
    use ksni::{
        Icon, MenuItem,
        blocking::{Handle, TrayMethods},
        menu::{CheckmarkItem, StandardItem, SubMenu},
    };
    use std::sync::Mutex;

    pub struct Item {
        language: Language,
        settings: Settings,
        start_on_login: bool,
        status: Status,
        icon: Vec<Icon>,
        proxy: Mutex<Proxy>,
    }

    impl Item {
        fn send(&self, command: Command) {
            if let Ok(proxy) = self.proxy.lock() {
                let _ = proxy.send_event(command);
            }
        }
    }

    impl ksni::Tray for Item {
        const MENU_ON_ACTIVATE: bool = true;

        fn id(&self) -> String {
            crate::strings::APP_ID.into()
        }
        fn title(&self) -> String {
            PRODUCT.into()
        }
        fn icon_pixmap(&self) -> Vec<Icon> {
            self.icon.clone()
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let text = self.language.strings();
            let (update_text, update_enabled) = update_item(self.language, self.status);
            let preferences = vec![
                CheckmarkItem {
                    label: text.sound.into(),
                    checked: self.settings.sound,
                    activate: Box::new(|item: &mut Self| item.send(Command::ToggleSound)),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: text.mouse_shake_calls.into(),
                    checked: self.settings.mouse_shake_calls,
                    activate: Box::new(|item: &mut Self| item.send(Command::ToggleMouseShake)),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: text.start_on_login.into(),
                    checked: self.start_on_login,
                    activate: Box::new(|item: &mut Self| item.send(Command::ToggleStartup)),
                    ..Default::default()
                }
                .into(),
            ];
            let mut menu = vec![
                StandardItem {
                    label: format!("{PRODUCT} v{}", update::VERSION),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: update_text,
                    enabled: update_enabled,
                    activate: Box::new(|item: &mut Self| item.send(Command::Update)),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                SubMenu {
                    label: text.settings.into(),
                    submenu: preferences,
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: text.website.into(),
                    activate: Box::new(|_| open_url(WEBSITE)),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
            ];
            menu.push(
                StandardItem {
                    label: text.quit.into(),
                    activate: Box::new(|item: &mut Self| item.send(Command::Quit)),
                    ..Default::default()
                }
                .into(),
            );
            menu
        }
    }

    pub enum Tray {
        Item(Handle<Item>),
        /// GNOME shows no tray icons by itself, so the extension has a menu.
        Panel(&'static std::sync::Arc<shell::Shell>, Language),
    }

    fn panel(
        language: Language,
        settings: Settings,
        start_on_login: bool,
        status: Status,
    ) -> Vec<shell::Entry> {
        let text = language.strings();
        let item = |id: &str, label: &str, state| (id.into(), label.into(), String::new(), state);
        let (update_text, update_enabled) = update_item(language, status);
        let version = format!("{PRODUCT} v{}", update::VERSION);
        let mut menu = vec![
            item("version", &version, -2),
            item("update", &update_text, if update_enabled { -1 } else { -2 }),
            item("", "", -1),
        ];
        menu.extend([
            item("sound", text.sound, i32::from(settings.sound)),
            item(
                "mouse-shake",
                text.mouse_shake_calls,
                i32::from(settings.mouse_shake_calls),
            ),
            item("startup", text.start_on_login, i32::from(start_on_login)),
        ]);
        menu.extend([item("website", text.website, -1), item("", "", -1)]);
        menu.push(item("quit", text.quit, -1));
        menu
    }

    impl Tray {
        pub fn new(
            language: Language,
            settings: Settings,
            start_on_login: bool,
            proxy: Proxy,
        ) -> Result<Self> {
            // Keep the menu available even if a separate tray extension goes
            // away. Explicit --windowed sessions stay independent of the Shell.
            if crate::desktop::requested()
                && let Some(shell) = shell::get()
            {
                shell.listen(proxy)?;
                shell.show_menu(panel(language, settings, start_on_login, Status::Checking));
                return Ok(Self::Panel(shell, language));
            }
            let icon = [24, 48]
                .into_iter()
                .map(|size| {
                    let mut data = portrait(size)?;
                    for p in data.as_chunks_mut::<4>().0 {
                        p.rotate_right(1); // RGBA to ARGB
                    }
                    let size = size as i32;
                    Ok(Icon {
                        width: size,
                        height: size,
                        data,
                    })
                })
                .collect::<Result<_>>()?;
            let item = Item {
                language,
                settings,
                start_on_login,
                icon,
                status: Status::Checking,
                proxy: Mutex::new(proxy),
            };
            Ok(Self::Item(item.spawn()?))
        }

        pub fn set_state(&self, settings: Settings, start_on_login: bool, status: Status) {
            match self {
                Self::Item(item) => {
                    item.update(|item| {
                        item.settings = settings;
                        item.start_on_login = start_on_login;
                        item.status = status;
                    });
                }
                Self::Panel(shell, language) => {
                    shell.show_menu(panel(*language, settings, start_on_login, status));
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_panel_follows_the_tray_menu() {
            let menu =
                |startup, status| panel(Language::English, Settings::default(), startup, status);
            let state = |menu: &[shell::Entry], id: &str| {
                menu.iter().find(|entry| entry.0 == id).map(|entry| entry.3)
            };
            let one = menu(false, Status::Current);
            assert_eq!(one[0].1, format!("{PRODUCT} v{}", update::VERSION));
            assert_eq!(state(&one, "version"), Some(-2));
            assert_eq!(state(&one, "startup"), Some(0));
            assert_eq!(state(&one, "mouse-shake"), Some(1));
            assert_eq!(state(&one, "remove"), None);
            assert_eq!(state(&one, "santa"), None);
            assert!(one.iter().all(|entry| !entry.0.starts_with("size:")));
            let changed = menu(true, Status::Current);
            assert_eq!(state(&changed, "startup"), Some(1));
            for (status, expected) in [
                (Status::Checking, -2),
                (Status::Installing, -2),
                (Status::Current, -1),
                (Status::Available([1, 2, 3]), -1),
            ] {
                assert_eq!(state(&menu(false, status), "update"), Some(expected));
            }
        }
    }
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod native {
    use super::*;
    pub struct Tray;
    impl Tray {
        pub fn new(_: Language, _: Settings, _: bool, _: Proxy) -> anyhow::Result<Self> {
            let _ = (PRODUCT, portrait);
            anyhow::bail!("No tray on this platform")
        }
        pub fn set_state(&self, _: Settings, _: bool, _: Status) {}
    }
}

pub use native::Tray;
#[cfg(any(target_os = "macos", windows))]
pub use native::pet_menu;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_rows_explain_the_state_and_only_enable_actions() {
        let newest = [2, 4, 6];
        for language in Language::ALL {
            let checking = update_item(language, Status::Checking);
            let current = update_item(language, Status::Current);
            let available = update_item(language, Status::Available(newest));
            let installing = update_item(language, Status::Installing);
            let check_failed = update_item(language, Status::CheckFailed);
            let install_failed = update_item(language, Status::InstallFailed);
            let manual = update_item(language, Status::Manual(newest));

            assert!(!checking.1 && !installing.1);
            assert!(current.1 && available.1 && check_failed.1 && install_failed.1 && manual.1);
            assert_ne!(checking.0, current.0);
            assert!(available.0.contains("2.4.6") && manual.0.contains("2.4.6"));
            assert_ne!(check_failed.0, install_failed.0);
        }
    }

    #[test]
    fn menu_template_keeps_the_oval_eyes_smile_and_separate_tails() {
        let (info, image) = read_rgba(MENU_TEMPLATE).unwrap();
        assert_eq!((info.width, info.height), (40, 36));
        let alpha = |x: usize, y: usize| image[(y * 40 + x) * 4 + 3];
        for (x, y) in [(2, 19), (37, 19), (20, 9), (20, 24)] {
            assert!(alpha(x, y) > 200, "{x} {y}");
        }
        for x in [14, 25] {
            assert!((19..=22).all(|y| alpha(x, y) > 200));
        }
        for (x, y) in [(0, 0), (5, 19), (34, 19), (20, 21), (20, 26)] {
            assert!(alpha(x, y) < 40, "{x} {y}");
        }
        assert!(image.chunks(4).all(|p| p[..3] == [0; 3]));
    }

    #[test]
    fn color_tray_preserves_the_mint_hair() {
        let color = portrait(32).unwrap();
        let hair = &color[(7 * 32 + 15) * 4..][..4];
        assert!(hair[1] > 180 && hair[0] < 90 && hair[3] == 255);
    }
}
