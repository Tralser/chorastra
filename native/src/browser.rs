//! The browser beside a chat. The system draws the page, in a window of its own over the place that this one leaves for it, and
//! what the pages keep stays in the data folder, apart from the browser of the user.

use std::path::Path;

use eframe::egui::{self, Align, Key, Label, Layout, Order, Rect, RichText, Sense, TextEdit, Ui, Vec2, WidgetInfo, WidgetType, vec2};

use crate::icons::{self, Icon};
use crate::look::{self, Sky};
use crate::messages::Texts;

/// Elsewhere the links are opened in the browser of the user.
pub const HAS_BROWSER: bool = cfg!(windows);

/// Where the words that are not an address are looked for.
const SEARCH: &str = "https://duckduckgo.com/?q=";

/// What is known of the page.
#[derive(Clone, Default, PartialEq, Debug)]
struct Seen {
    address: String,
    title: String,
    can_go_back: bool,
    can_go_forward: bool,
    is_loading: bool,
    trouble: Option<Trouble>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Trouble {
    /// The system has nothing to show pages with.
    Missing,
    /// The page did not come.
    Failed,
}

#[derive(Clone, Copy)]
enum Move {
    Back,
    Forward,
    Reload,
    Stop,
}

#[derive(Default)]
pub struct Browser {
    /// What is written in the address, while it is not the one of the page.
    written: Option<String>,
    page: page::Page,
    /// The place left for the page in this frame.
    place: Option<Rect>,
}

impl Browser {
    /// Open an address, or look for some words.
    pub fn go(&mut self, home: &Path, words: &str) {
        if let Some(address) = address(words) {
            self.written = None;
            self.page.go(&home.join("browser"), &address);
        }
    }

    /// The address, what there is to press, and the place of the page.
    pub fn show(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts, home: &Path) {
        let seen = self.page.seen(ui.ctx());
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.add_space(12.0);
            let press = |ui: &mut Ui, can: bool, icon: Icon, name: &str, to: Move| {
                if sign(ui, sky, can, icon, texts.get(name)) {
                    self.page.move_to(to);
                }
            };
            press(ui, seen.can_go_back, Icon::Back, "web_back", Move::Back);
            press(ui, seen.can_go_forward, Icon::Forward, "web_forward", Move::Forward);
            if seen.is_loading {
                press(ui, true, Icon::Close, "stop", Move::Stop);
            } else {
                press(ui, !seen.address.is_empty(), Icon::Reload, "web_reload", Move::Reload);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                if sign(ui, sky, is_web(&seen.address), Icon::Outside, texts.get("web_outside")) {
                    crate::commands::app::open(&seen.address);
                }
                ui.add_space(6.0);
                self.field(ui, sky, texts, home, &seen);
            });
        });
        ui.add_space(8.0);
        let room = ui.available_rect_before_wrap();
        let said = match seen.trouble {
            Some(Trouble::Missing) => texts.get("web_missing"),
            Some(Trouble::Failed) if seen.address.is_empty() => texts.get("web_failed"),
            _ if seen.address.is_empty() && !seen.is_loading => texts.get("web_empty"),
            _ => {
                // The edge of the panel stays free, to change its width.
                self.place = Some(room.with_min_x(room.left() + 6.0));
                return;
            }
        };
        ui.allocate_ui_with_layout(vec2(room.width(), 200.0), Layout::top_down(Align::Center), |ui| {
            ui.add_space(48.0);
            ui.set_max_width((room.width() - 60.0).min(420.0));
            ui.add(Label::new(RichText::new(said).font(look::text(16.0)).color(sky.muted)).wrap());
        });
    }

    fn field(&mut self, ui: &mut Ui, sky: &Sky, texts: &Texts, home: &Path, seen: &Seen) {
        let id = Self::address_field();
        let mut text = self.written.clone().unwrap_or_else(|| seen.address.clone());
        let hint = RichText::new(texts.get("web_address")).color(sky.muted);
        let field = TextEdit::singleline(&mut text).id(id).font(look::text(14.5)).hint_text(hint).desired_width(ui.available_width() - 4.0);
        let field = ui.add(field.margin(vec2(12.0, 6.0)));
        field.widget_info(|| WidgetInfo { label: Some(texts.get("web_address").to_owned()), ..WidgetInfo::text_edit(true, "", &text) });
        if field.changed() {
            self.written = Some(text.clone());
        }
        if field.gained_focus() {
            select_all(ui.ctx(), id, text.chars().count());
        }
        if field.lost_focus() {
            if ui.input(|input| input.key_pressed(Key::Enter)) {
                self.go(home, &text);
            } else if ui.input(|input| input.key_pressed(Key::Escape)) {
                self.written = None;
            }
        }
        if !seen.title.is_empty() && !field.has_focus() {
            field.on_hover_text(&seen.title);
        }
    }

    pub fn address_field() -> egui::Id {
        egui::Id::new("web address")
    }

    /// Put the page in its place once everything is drawn. It is over this window, so it leaves when something else has to be seen.
    pub fn settle(&mut self, ctx: &egui::Context, sky: &Sky) {
        let place = self.place.take().filter(|place| !is_covered(ctx, *place));
        self.page.settle(ctx, sky, place);
    }
}

/// A sign to press. When it has nothing to do it is faint, and it keeps its place.
fn sign(ui: &mut Ui, sky: &Sky, can: bool, icon: Icon, name: &str) -> bool {
    if can {
        return icons::button(ui, sky, icon, name).clicked();
    }
    let (place, sign) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    sign.widget_info(|| WidgetInfo::labeled(WidgetType::Button, false, name));
    icons::draw(ui.painter(), icon, place.center(), 16.0, sky.line(0.3));
    false
}

/// Whether a menu or a dialog of the window is over a place. A notice goes away by itself.
fn is_covered(ctx: &egui::Context, place: Rect) -> bool {
    let news = egui::Id::new("news");
    ctx.memory(|memory| {
        let over = memory.areas().visible_layer_ids();
        over.into_iter()
            .filter(|layer| matches!(layer.order, Order::Middle | Order::Foreground) && layer.id != news)
            .any(|layer| memory.area_rect(layer.id).is_some_and(|area| area.intersects(place)))
    })
}

fn select_all(ctx: &egui::Context, id: egui::Id, count: usize) {
    use egui::text::{CCursor, CCursorRange};
    if let Some(mut state) = egui::text_edit::TextEditState::load(ctx, id) {
        state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(count))));
        state.store(ctx, id);
    }
}

/// Only pages of the web are opened: nothing of the disk, and no other program.
pub fn is_web(address: &str) -> bool {
    let starts = |scheme: &str| address.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
    (starts("https://") && address.len() > 8) || (starts("http://") && address.len() > 7)
}

/// The address that somebody means with what they write. What does not look like one is searched.
fn address(words: &str) -> Option<String> {
    let words = words.trim();
    if words.is_empty() {
        return None;
    }
    let has_space = words.contains(char::is_whitespace);
    if !has_space && is_web(words) {
        return Some(words.to_owned());
    }
    let (host, rest) = words.split_at(words.find(['/', '?', '#']).unwrap_or(words.len()));
    let (name, port) = host.split_once(':').unwrap_or((host, "80"));
    if !has_space && !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()) {
        if name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::Ipv4Addr>().is_ok_and(|address| address.is_loopback()) {
            return Some(format!("http://{host}{rest}"));
        }
        let parts: Vec<&str> = name.split('.').collect();
        let is_part = |part: &&str| !part.is_empty() && part.chars().all(|letter| letter.is_alphanumeric() || letter == '-');
        let ends_well = parts.last().is_some_and(|last| last.chars().count() > 1 && !last.chars().any(|letter| letter.is_ascii_digit()));
        if name.parse::<std::net::Ipv4Addr>().is_ok() || parts.len() > 1 && ends_well && parts.iter().all(is_part) {
            return Some(format!("https://{host}{rest}"));
        }
    }
    Some(searched(words))
}

/// The page that looks for some words.
pub fn searched(words: &str) -> String {
    let mut search = SEARCH.to_owned();
    for byte in words.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => search.push(byte.into()),
            b' ' => search.push('+'),
            _ => search.push_str(&format!("%{byte:02X}")),
        }
    }
    search
}

/// Without a browser of its own, the window leaves the pages to the one of the user.
#[cfg(not(windows))]
mod page {
    use super::{Move, Rect, Seen, Sky, egui};
    use std::path::Path;

    #[derive(Default)]
    pub struct Page;

    impl Page {
        pub fn go(&mut self, _: &Path, address: &str) {
            crate::commands::app::open(address);
        }

        pub fn seen(&self, _: &egui::Context) -> Seen {
            Seen::default()
        }

        pub fn move_to(&self, _: Move) {}

        pub fn settle(&mut self, _: &egui::Context, _: &Sky, _: Option<Rect>) {}
    }
}

/// The page is drawn by WebView2, the part of Edge that Windows lends to the programs.
#[cfg(windows)]
mod page {
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK, COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT, COREWEBVIEW2_WEB_ERROR_STATUS,
        COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED, CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2_13,
        ICoreWebView2Controller, ICoreWebView2Settings4,
    };
    use webview2_com::{
        CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler, DocumentTitleChangedEventHandler,
        FocusChangedEventHandler, HistoryChangedEventHandler, MoveFocusRequestedEventHandler, NavigationCompletedEventHandler,
        NavigationStartingEventHandler, NewWindowRequestedEventHandler, SourceChangedEventHandler, take_pwstr,
    };
    use windows::Win32::Foundation::{E_POINTER, HWND, RECT};
    use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, Result};

    use super::{Move, Rect, Seen, Sky, Trouble, egui, is_web};
    use crate::system;

    /// What the page tells between one frame and the next.
    #[derive(Default)]
    struct State {
        seen: Seen,
        /// Where to go once there is a page.
        wanted: Option<String>,
        /// A page was asked for, and it may not be here yet.
        is_started: bool,
        view: Option<View>,
        has_focus: bool,
        ctx: Option<egui::Context>,
    }

    impl State {
        /// There is nothing to show pages with. The next address asks again.
        fn give_up(&mut self) {
            self.is_started = false;
            (self.seen.trouble, self.seen.is_loading) = (Some(Trouble::Missing), false);
        }
    }

    #[derive(Clone)]
    struct View {
        controller: ICoreWebView2Controller,
        web: ICoreWebView2,
    }

    type Shared = Rc<RefCell<State>>;

    #[derive(Default)]
    pub struct Page {
        state: Shared,
        /// Where it was left, to move it only when that changes.
        placed: Option<RECT>,
        /// The colors that it was given, and where this window was.
        sky: Option<&'static str>,
        corner: Option<egui::Pos2>,
    }

    /// Change what is known, and draw it.
    fn tell(state: &Shared, change: impl FnOnce(&mut State)) {
        let mut state = state.borrow_mut();
        change(&mut state);
        if let Some(ctx) = &state.ctx {
            ctx.request_repaint();
        }
    }

    fn text(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> Option<String> {
        let mut text = PWSTR::null();
        read(&mut text).ok()?;
        Some(take_pwstr(text))
    }

    fn is_so(read: impl FnOnce(*mut BOOL) -> Result<()>) -> bool {
        let mut answer = BOOL::default();
        read(&mut answer).is_ok() && answer.as_bool()
    }

    /// Ask for the page. It comes later, in this same thread.
    fn start(state: &Shared, window: HWND, folder: &Path) -> Result<()> {
        let (made, folder) = (Rc::clone(state), HSTRING::from(folder));
        let on_environment = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |trouble, environment| {
            let Some(environment) = environment.filter(|_| trouble.is_ok()) else {
                tell(&made, State::give_up);
                return Ok(());
            };
            let ready = Rc::clone(&made);
            let on_controller = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |trouble, controller| {
                let made = trouble.and_then(|()| dress(&ready, window, controller.ok_or(E_POINTER)?));
                if made.is_err() {
                    tell(&ready, State::give_up);
                }
                Ok(())
            }));
            // SAFETY: the window is the one of this program, and the handler counts its own references.
            unsafe { environment.CreateCoreWebView2Controller(window, &on_controller) }
        }));
        // SAFETY: the texts live until the call returns, and COM was started by the window in this thread.
        unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, None, &on_environment) }
    }

    /// Give the page its limits, and hear what happens in it.
    fn dress(state: &Shared, window: HWND, controller: ICoreWebView2Controller) -> Result<()> {
        // SAFETY: every call is made in the thread that made the page, with pointers that live until it returns.
        unsafe {
            controller.SetIsVisible(false)?;
            let web = controller.CoreWebView2()?;
            let settings = web.Settings()?;
            // A page has nothing to say to this program, nor a way to call it.
            settings.SetAreHostObjectsAllowed(false)?;
            settings.SetIsWebMessageEnabled(false)?;
            if let Ok(settings) = settings.cast::<ICoreWebView2Settings4>() {
                settings.SetIsGeneralAutofillEnabled(false)?;
                settings.SetIsPasswordAutosaveEnabled(false)?;
            }
            let mut token = 0;
            let heard = Rc::clone(state);
            web.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, going| {
                    let Some(going) = going else { return Ok(()) };
                    let address = text(|place| going.Uri(place)).unwrap_or_default();
                    if is_web(&address) || address == "about:blank" {
                        tell(&heard, |state| (state.seen.is_loading, state.seen.trouble) = (true, None));
                        return Ok(());
                    }
                    going.SetCancel(true)
                })),
                &mut token,
            )?;
            let heard = Rc::clone(state);
            web.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, done| {
                    let mut why = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    let is_done = done.is_none_or(|done| {
                        is_so(|place| done.IsSuccess(place))
                            || done.WebErrorStatus(&mut why).is_ok() && why == COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED
                    });
                    tell(&heard, |state| {
                        (state.seen.is_loading, state.seen.trouble) = (false, (!is_done).then_some(Trouble::Failed));
                    });
                    Ok(())
                })),
                &mut token,
            )?;
            let heard = Rc::clone(state);
            web.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |web, _| {
                    let address = web.and_then(|web| text(|place| web.Source(place))).filter(|address| is_web(address));
                    tell(&heard, |state| state.seen.address = address.unwrap_or_default());
                    Ok(())
                })),
                &mut token,
            )?;
            let heard = Rc::clone(state);
            web.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |web, _| {
                    let Some(web) = web else { return Ok(()) };
                    let ways = (is_so(|place| web.CanGoBack(place)), is_so(|place| web.CanGoForward(place)));
                    tell(&heard, |state| (state.seen.can_go_back, state.seen.can_go_forward) = ways);
                    Ok(())
                })),
                &mut token,
            )?;
            let heard = Rc::clone(state);
            web.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |web, _| {
                    let title = web.and_then(|web| text(|place| web.DocumentTitle(place))).unwrap_or_default();
                    tell(&heard, |state| state.seen.title = title);
                    Ok(())
                })),
                &mut token,
            )?;
            // There is one page, so what asks for another window takes its place.
            web.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |web, asked| {
                    let (Some(web), Some(asked)) = (web, asked) else { return Ok(()) };
                    asked.SetHandled(true)?;
                    match text(|place| asked.Uri(place)).filter(|address| is_web(address)) {
                        Some(address) => web.Navigate(&HSTRING::from(address)),
                        None => Ok(()),
                    }
                })),
                &mut token,
            )?;
            for has_focus in [true, false] {
                let heard = Rc::clone(state);
                let on_focus = FocusChangedEventHandler::create(Box::new(move |_, _| {
                    tell(&heard, |state| state.has_focus = has_focus);
                    Ok(())
                }));
                if has_focus {
                    controller.add_GotFocus(&on_focus, &mut token)?;
                } else {
                    controller.add_LostFocus(&on_focus, &mut token)?;
                }
            }
            // After its last part, the key that goes on to the next one leaves the page.
            controller.add_MoveFocusRequested(
                &MoveFocusRequestedEventHandler::create(Box::new(move |_, asked| {
                    let _ = SetFocus(Some(window));
                    asked.map_or(Ok(()), |asked| asked.SetHandled(true))
                })),
                &mut token,
            )?;
            let wanted = state.borrow_mut().wanted.take();
            if let Some(address) = wanted {
                web.Navigate(&HSTRING::from(address))?;
            }
            tell(state, |state| state.view = Some(View { controller, web }));
        }
        Ok(())
    }

    impl Page {
        /// What the page can be asked. Nothing is borrowed meanwhile, because it may answer at once.
        fn view(&self) -> Option<View> {
            self.state.borrow().view.clone()
        }

        pub fn go(&mut self, folder: &Path, address: &str) {
            {
                let mut state = self.state.borrow_mut();
                (state.seen.is_loading, state.seen.trouble) = (true, None);
                if state.view.is_none() {
                    state.wanted = Some(address.to_owned());
                }
            }
            if let Some(view) = self.view() {
                // SAFETY: the page is of this thread, and the text lives until the call returns.
                if unsafe { view.web.Navigate(&HSTRING::from(address)) }.is_err() {
                    let mut state = self.state.borrow_mut();
                    (state.seen.is_loading, state.seen.trouble) = (false, Some(Trouble::Failed));
                }
                return;
            }
            if std::mem::replace(&mut self.state.borrow_mut().is_started, true) {
                return;
            }
            let is_coming = system::window().is_some_and(|window| start(&self.state, HWND(window as *mut _), folder).is_ok());
            if !is_coming {
                self.state.borrow_mut().give_up();
            }
        }

        pub fn seen(&self, ctx: &egui::Context) -> Seen {
            let mut state = self.state.borrow_mut();
            state.ctx.get_or_insert_with(|| ctx.clone());
            state.seen.clone()
        }

        pub fn move_to(&self, to: Move) {
            let Some(View { web, .. }) = self.view() else { return };
            // SAFETY: the page is of this thread. One that cannot move stays where it is.
            let _ = unsafe {
                match to {
                    Move::Back => web.GoBack(),
                    Move::Forward => web.GoForward(),
                    Move::Reload => web.Reload(),
                    Move::Stop => web.Stop(),
                }
            };
        }

        pub fn settle(&mut self, ctx: &egui::Context, sky: &Sky, place: Option<Rect>) {
            let Some(view) = self.view() else { return };
            let _ = self.arrange(&view, ctx, sky, place);
        }

        fn arrange(&mut self, view: &View, ctx: &egui::Context, sky: &Sky, place: Option<Rect>) -> Result<()> {
            let View { controller, web } = view;
            let has_focus = self.state.borrow().has_focus;
            // SAFETY: the page and the window are of this thread, and nothing is kept of what is passed.
            unsafe {
                // The keyboard goes back to this window when something of it is pressed.
                if has_focus && (place.is_none() || ctx.input(|input| input.pointer.any_pressed())) {
                    let _ = SetFocus(system::window().map(|window| HWND(window as *mut _)));
                }
                if self.sky != Some(sky.name) {
                    self.sky = Some(sky.name);
                    let [red, green, blue, _] = sky.ground.to_array();
                    let is_light = u32::from(red) + u32::from(green) + u32::from(blue) > 384;
                    let scheme =
                        if is_light { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT } else { COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK };
                    if let Ok(web) = web.cast::<ICoreWebView2_13>() {
                        web.Profile()?.SetPreferredColorScheme(scheme)?;
                    }
                }
                let corner = ctx.input(|input| input.viewport().outer_rect).map(|window| window.min);
                if self.corner != corner {
                    self.corner = corner;
                    controller.NotifyParentWindowPositionChanged()?;
                }
                let scale = ctx.pixels_per_point();
                let at = |points: f32| (points * scale).round() as i32;
                let place = place.map(|place| RECT {
                    left: at(place.left()),
                    top: at(place.top()),
                    right: at(place.right()),
                    bottom: at(place.bottom()),
                });
                if place != self.placed {
                    if let Some(place) = place {
                        controller.SetBounds(place)?;
                    }
                    if place.is_some() != self.placed.is_some() {
                        controller.SetIsVisible(place.is_some())?;
                    }
                    self.placed = place;
                }
            }
            Ok(())
        }
    }

    impl Drop for Page {
        fn drop(&mut self) {
            let view = self.state.borrow_mut().view.take();
            if let Some(view) = view {
                // SAFETY: the page is of this thread, and it is not used after this.
                let _ = unsafe { view.controller.Close() };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_an_address_or_something_to_look_for() {
        let of = |words: &str| address(words).unwrap_or_default();
        assert_eq!(of(" https://example.com/a?b "), "https://example.com/a?b");
        assert_eq!(of("example.com/a b"), format!("{SEARCH}example.com%2Fa+b"));
        assert_eq!(of("docs.rs/egui"), "https://docs.rs/egui");
        assert_eq!(of("example.com:8443/x"), "https://example.com:8443/x");
        assert_eq!(of("localhost:3000"), "http://localhost:3000");
        assert_eq!(of("127.0.0.1:18800/?a"), "http://127.0.0.1:18800/?a");
        assert_eq!(of("3.14"), format!("{SEARCH}3.14"));
        assert_eq!(of("año & sol"), format!("{SEARCH}a%C3%B1o+%26+sol"));
        assert_eq!(address("  "), None);
    }

    #[test]
    fn only_the_web_is_opened() {
        for other in ["file:///C:/a.txt", "javascript:alert(1)", "data:text/html,a", "mailto:a@example.com", "C:\\a.txt", "ms-settings:"] {
            assert!(!is_web(other));
            assert!(address(other).unwrap().starts_with(SEARCH), "{other}");
        }
        assert!(is_web("HTTPS://example.com") && !is_web("https://") && !is_web("httpſ://a"));
    }
}
