//! What some pages say, for a model of this computer that has to look something up. It is a process of its own, without a window
//! and with an empty browser that forgets everything when it ends: the pages never meet the sessions of the user.

use std::process::ExitCode;

/// Read what is asked in the input, and say what the pages have in the output.
#[cfg(not(windows))]
pub fn run() -> ExitCode {
    ExitCode::FAILURE
}

#[cfg(windows)]
pub fn run() -> ExitCode {
    let mut asked = String::new();
    let read = std::io::Read::read_to_string(&mut std::io::stdin(), &mut asked).ok();
    let found = read.and_then(|_| serde_json::from_str(&asked).ok()).and_then(|asked| reader::answer(&asked).ok());
    match found {
        Some(found) => {
            println!("{found}");
            ExitCode::SUCCESS
        }
        None => ExitCode::FAILURE,
    }
}

#[cfg(windows)]
mod reader {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use serde_json::{Value, json};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PERMISSION_STATE_DENY, CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2_4, ICoreWebView2_8,
        ICoreWebView2Controller, ICoreWebView2Environment, ICoreWebView2Environment10,
    };
    use webview2_com::{
        CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler, DownloadStartingEventHandler,
        ExecuteScriptCompletedHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler, NewWindowRequestedEventHandler,
        PermissionRequestedEventHandler, take_pwstr,
    };
    use windows::Win32::Foundation::{E_FAIL, HWND, RECT};
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, TranslateMessage,
        WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, Result, w};

    use crate::browser::searched;
    use crate::send::web::is_public;

    /// How long a page can take to come, and what it writes after coming.
    const COMES: Duration = Duration::from_secs(9);
    const SETTLES: Duration = Duration::from_secs(4);
    const STARTS: Duration = Duration::from_secs(12);
    /// How many of the pages that a search finds are opened.
    const OPENED: usize = 3;

    const RESULTS: &str = r#"(() => [...document.querySelectorAll('article[data-testid="result"]')].slice(0, 8).map(one => {
        const link = one.querySelector('a[data-testid="result-title-a"]');
        const text = one.querySelector('[data-result="snippet"]');
        return { title: link?.innerText ?? '', address: link?.href ?? '', text: (text ?? one).innerText };
    }))()"#;
    const PAGE: &str = r#"(() => {
        const around = 'nav, footer, aside, [role="navigation"], [role="dialog"], [aria-modal="true"]';
        document.querySelectorAll(around).forEach(one => one.remove());
        const parts = [...document.querySelectorAll('article, main, [role="main"]')].map(one => one.innerText);
        const longest = parts.sort((a, b) => b.length - a.length)[0] ?? '';
        const text = longest.length > 400 ? longest : document.body?.innerText ?? '';
        return { title: document.title, address: location.href, text: text.slice(0, 200000) };
    })()"#;

    struct Tab {
        controller: ICoreWebView2Controller,
        web: ICoreWebView2,
        /// Whether the page came, once that is known.
        came: Rc<Cell<Option<bool>>>,
    }

    impl Drop for Tab {
        fn drop(&mut self) {
            // SAFETY: the page is of this thread, and it is not used after this.
            let _ = unsafe { self.controller.Close() };
        }
    }

    /// Let the pages work until something happens, or until it is late.
    fn wait(patience: Duration, mut has_happened: impl FnMut() -> bool) -> bool {
        let until = Instant::now() + patience;
        loop {
            let mut message = MSG::default();
            // SAFETY: the message lives in this frame, and it goes to the windows of this thread.
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            if has_happened() {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            // SAFETY: it only waits, for a moment or for the next message.
            unsafe { MsgWaitForMultipleObjects(None, false, 40, QS_ALLINPUT) };
        }
    }

    type Slot<T> = Rc<RefCell<Option<Result<T>>>>;

    fn taken<T>(slot: &Slot<T>, patience: Duration) -> Result<T> {
        wait(patience, || slot.borrow().is_some());
        slot.borrow_mut().take().unwrap_or_else(|| Err(E_FAIL.into()))
    }

    fn environment(folder: &str) -> Result<ICoreWebView2Environment> {
        let (slot, folder) = (Slot::default(), HSTRING::from(folder));
        let made = Rc::clone(&slot);
        let on_made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |trouble, environment| {
            *made.borrow_mut() = Some(trouble.and_then(|()| environment.ok_or_else(|| E_FAIL.into())));
            Ok(())
        }));
        // SAFETY: the texts live until the call returns, and COM was started in this thread.
        unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, None, &on_made)? };
        taken(&slot, STARTS)
    }

    fn address_of(read: impl FnOnce(*mut PWSTR) -> Result<()>) -> String {
        let mut text = PWSTR::null();
        read(&mut text).map(|()| take_pwstr(text)).unwrap_or_default()
    }

    impl Tab {
        /// A page that can only read public addresses: it keeps nothing, saves nothing and asks for nothing.
        fn new(environment: &ICoreWebView2Environment, window: HWND) -> Result<Self> {
            let slot = Slot::default();
            let made = Rc::clone(&slot);
            let on_made = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |trouble, controller| {
                *made.borrow_mut() = Some(trouble.and_then(|()| controller.ok_or_else(|| E_FAIL.into())));
                Ok(())
            }));
            // SAFETY: every call is made in the thread that made the page, with pointers that live until it returns.
            unsafe {
                let environment = environment.cast::<ICoreWebView2Environment10>()?;
                let options = environment.CreateCoreWebView2ControllerOptions()?;
                options.SetIsInPrivateModeEnabled(true)?;
                environment.CreateCoreWebView2ControllerWithOptions(window, &options, &on_made)?;
                let controller: ICoreWebView2Controller = taken(&slot, STARTS)?;
                controller.SetBounds(RECT { left: 0, top: 0, right: 1200, bottom: 1600 })?;
                let web = controller.CoreWebView2()?;
                let settings = web.Settings()?;
                settings.SetAreHostObjectsAllowed(false)?;
                settings.SetIsWebMessageEnabled(false)?;
                settings.SetAreDefaultScriptDialogsEnabled(false)?;
                web.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
                let mut token = 0;
                let only_public = || {
                    NavigationStartingEventHandler::create(Box::new(|_, going| {
                        let Some(going) = going else { return Ok(()) };
                        let address = address_of(|place| going.Uri(place));
                        let is_empty = address.starts_with("about:") || address.starts_with("blob:") || address.starts_with("data:");
                        if is_empty || is_public(&address) { Ok(()) } else { going.SetCancel(true) }
                    }))
                };
                web.add_NavigationStarting(&only_public(), &mut token)?;
                web.add_FrameNavigationStarting(&only_public(), &mut token)?;
                web.add_NewWindowRequested(
                    &NewWindowRequestedEventHandler::create(Box::new(|_, asked| asked.map_or(Ok(()), |asked| asked.SetHandled(true)))),
                    &mut token,
                )?;
                web.add_PermissionRequested(
                    &PermissionRequestedEventHandler::create(Box::new(|_, asked| {
                        asked.map_or(Ok(()), |asked| asked.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))
                    })),
                    &mut token,
                )?;
                web.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(|_, saved| saved.map_or(Ok(()), |saved| saved.SetCancel(true)))),
                    &mut token,
                )?;
                let came = Rc::new(Cell::new(None));
                let heard = Rc::clone(&came);
                web.add_NavigationCompleted(
                    &NavigationCompletedEventHandler::create(Box::new(move |_, done| {
                        let mut is_success = windows::core::BOOL::default();
                        let is_done = done.is_some_and(|done| done.IsSuccess(&mut is_success).is_ok());
                        heard.set(Some(is_done && is_success.as_bool()));
                        Ok(())
                    })),
                    &mut token,
                )?;
                Ok(Self { controller, web, came })
            }
        }

        fn go(&self, address: &str) {
            self.came.set(None);
            // SAFETY: the page is of this thread, and the text lives until the call returns.
            if unsafe { self.web.Navigate(&HSTRING::from(address)) }.is_err() {
                self.came.set(Some(false));
            }
        }

        fn run(&self, script: &str) -> Value {
            let slot = Slot::default();
            let told = Rc::clone(&slot);
            let on_told = ExecuteScriptCompletedHandler::create(Box::new(move |trouble, answer| {
                *told.borrow_mut() = Some(trouble.map(|()| answer));
                Ok(())
            }));
            // SAFETY: the page is of this thread, and the text lives until the call returns.
            let is_asked = unsafe { self.web.ExecuteScript(&HSTRING::from(script), &on_told) }.is_ok();
            let answer = if is_asked { taken(&slot, SETTLES).ok() } else { None };
            answer.and_then(|answer| serde_json::from_str(&answer).ok()).unwrap_or_default()
        }

        /// What it finds in the page once it is there, which some pages write after coming.
        fn read(&self, script: &str, is_enough: impl Fn(&Value) -> bool) -> Value {
            let until = Instant::now() + SETTLES;
            loop {
                let found = self.run(script);
                if is_enough(&found) || Instant::now() >= until {
                    return found;
                }
                wait(Duration::from_millis(250), || false);
            }
        }
    }

    /// The results of a search with what the first ones say, or what some addresses say.
    pub fn answer(asked: &Value) -> Result<Value> {
        // SAFETY: this thread starts here and has no other use.
        let window = unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let (style, name) = (WINDOW_EX_STYLE::default(), w!("Static"));
            CreateWindowExW(style, name, None, WS_OVERLAPPEDWINDOW, 0, 0, 1200, 1600, None, None, None, None)?
        };
        let environment = environment(asked["folder"].as_str().unwrap_or_default())?;
        let list = |value: &Value| -> Vec<String> {
            value.as_array().into_iter().flatten().filter_map(|one| one.as_str().filter(|one| is_public(one)).map(str::to_owned)).collect()
        };
        let (mut results, mut addresses) = (json!([]), list(&asked["addresses"]));
        if let Some(words) = asked["search"].as_str() {
            let tab = Tab::new(&environment, window)?;
            tab.go(&searched(words));
            wait(COMES, || tab.came.get().is_some());
            results = tab.read(RESULTS, |found| found.as_array().is_some_and(|found| !found.is_empty()));
            let found = results.as_array().into_iter().flatten().filter_map(|one| one["address"].as_str());
            addresses.extend(found.filter(|one| is_public(one)).map(str::to_owned));
        }
        addresses.truncate(OPENED);
        let tabs: Vec<Tab> = addresses
            .iter()
            .filter_map(|address| {
                let tab = Tab::new(&environment, window).ok()?;
                tab.go(address);
                Some(tab)
            })
            .collect();
        wait(COMES, || tabs.iter().all(|tab| tab.came.get().is_some()));
        // One that is still coming has already written something, and one that failed says nothing of its address.
        let has_text = |found: &Value| found["text"].as_str().is_some_and(|text| text.len() > 200);
        let read = tabs.iter().filter(|tab| tab.came.get() != Some(false)).map(|tab| tab.read(PAGE, has_text));
        Ok(json!({"results": results, "pages": read.filter(|page| page.is_object()).collect::<Vec<_>>()}))
    }
}
