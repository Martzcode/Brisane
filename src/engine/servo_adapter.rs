//! Servo implementation of [`WebEngine`]. Only this module and its `servo_*` siblings use Servo
//! types.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    Code, ContextMenuAction, ContextMenuElementInformationFlags, CookieSource,
    CreateNewWebViewRequest, DeviceIntRect, DeviceIntSize, DevicePoint, EmbedderControl,
    EmbedderControlId, FilePicker, JSValue, JavaScriptEvaluationError, KeyState, KeyboardEvent,
    LoadStatus, Location, MouseButtonAction, MouseButtonEvent, MouseLeftViewportEvent,
    MouseMoveEvent, NamedKey, NavigationRequest, Preferences, RenderingContext, SelectElement,
    SelectElementOption, SelectElementOptionOrOptgroup, Servo, ServoBuilder, SimpleDialog,
    SoftwareRenderingContext, StorageType, UserContentManager, UserScript, WebResourceLoad,
    WebView, WebViewBuilder, WebViewDelegate, WebViewId, WebViewPoint, WheelDelta, WheelEvent,
    WheelMode,
};
use url::{Host, Url};

use super::cookies::{CookieFile, CookieKey, Cookies, SavedCookie};
use super::http_cache::HttpCacheFiles;
use super::servo_downloads::{self, Asked, Incoming, PageFile, PageRead, Progress};
use super::servo_fetch::{self, Fetch, FetchKind, Fetched};
use super::servo_find::Finder;
use super::{
    Content, ContextAction, ContextMenu, ContextMenuItem, ContextTarget, Cursor, Dialog,
    DialogAnswer, DialogKind, EngineError, EngineRequest, FileRequest, FindResult, FindStep, Frame,
    InputEvent, Key, Modifiers, MouseButton, PageState, Point, Security, SelectItem, SelectMenu,
    SelectOption, Tab, TabId, Waker, WebEngine, validate_url,
};
use crate::{downloads, lifeline, sandbox, secret};

const INITIAL_SIZE: PhysicalSize<u32> = PhysicalSize::new(1280, 800);
/// Files are stored uncompressed: a single site can take tens of megabytes.
const HTTP_CACHE_SIZE: u64 = 200 * 1024 * 1024;
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);
/// A list closed sooner than this after opening was closed by Servo, not by the user.
const EARLY_CLOSE: Duration = Duration::from_millis(100);
/// How long after an action of the user a page may open a tab.
const POPUP_DELAY: Duration = Duration::from_secs(5);
/// How many files pages can save until the next action of the user.
const MAX_DOWNLOADS: u32 = 5;
/// Title of the page Servo shows instead of a site with an invalid certificate.
const CERTIFICATE_ERROR_TITLE: &str = "Certificate error";

/// Lets Servo threads wake up the interface, and `poll_until` sleep in the meantime.
#[derive(Default)]
struct WakeState {
    pending: Mutex<bool>,
    changed: Condvar,
    waker: Mutex<Option<Waker>>,
}

impl WakeState {
    fn wake(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        // Servo wakes for every message: once is enough until the next poll.
        if std::mem::replace(&mut *pending, true) {
            return;
        }
        drop(pending);
        self.changed.notify_one();
        let waker = self.waker.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(waker) = &*waker {
            waker();
        }
    }

    /// To be called before processing events, so that none is missed.
    fn clear(&self) {
        *self.pending.lock().unwrap_or_else(PoisonError::into_inner) = false;
    }

    fn wait(&self, timeout: Duration) {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = self
            .changed
            .wait_timeout_while(pending, timeout, |pending| !*pending);
    }
}

/// Hosts that may have set cookies, with the paths that were requested. Servo only gives the cookies
/// of a given address.
#[derive(Default)]
struct Contacted {
    hosts: HashMap<String, BTreeSet<String>>,
}

/// Most cookies are for the whole site: this is enough for the few others.
const PATHS_PER_HOST: usize = 32;

impl Contacted {
    fn add(&mut self, url: &Url) {
        let Some(host) = url.host_str() else { return };
        if !self.hosts.contains_key(host) {
            self.hosts.insert(host.to_owned(), BTreeSet::new());
        }
        if let Some(paths) = self.hosts.get_mut(host)
            && paths.len() < PATHS_PER_HOST
            && !paths.contains(url.path())
        {
            paths.insert(url.path().to_owned());
        }
    }
}

struct EventLoopWaker(Arc<WakeState>);

impl servo::EventLoopWaker for EventLoopWaker {
    fn clone_box(&self) -> Box<dyn servo::EventLoopWaker> {
        Box::new(Self(self.0.clone()))
    }

    fn wake(&self) {
        self.0.wake();
    }
}

struct ServoTab {
    id: TabId,
    webview: WebView,
    delegate: Rc<Delegate>,
    /// Servo loses a load requested before the initial blank page is ready.
    ready: bool,
    pending_load: Option<Url>,
    health: Rc<Health>,
    /// Address of the page that was here before it crashed.
    crashed: Option<Url>,
}

/// Whether the process of a page still answers.
#[derive(Default)]
struct Health {
    /// When the last question was asked, until it is answered.
    asked: Cell<Option<Instant>>,
    failures: Cell<u32>,
    /// Whether it ever answered.
    started: Cell<bool>,
}

impl Health {
    fn is_gone(&self) -> bool {
        let limit = if self.started.get() {
            CRASH_FAILURES
        } else {
            START_FAILURES
        };
        self.failures.get() >= limit
    }
}

/// How often to check that the processes of the pages are alive.
const CRASH_CHECK_INTERVAL: Duration = Duration::from_millis(500);
const CRASH_ANSWER_DELAY: Duration = Duration::from_secs(2);
const CRASH_FAILURES: u32 = 2;
/// A page that is just being created fails too, for a few seconds if the computer is busy.
const START_FAILURES: u32 = 20;
/// How long the menu waits for the selected text, in case the page is busy.
const SELECTION_DELAY: Duration = Duration::from_millis(300);
/// Passwords must not end up in a menu, nor in a search engine.
const READ_SELECTION: &str = r#"(() => {
    const field = document.activeElement;
    if (field && field.type === "password") return "";
    let text = String(getSelection());
    if (!text && field && typeof field.selectionStart === "number")
        text = field.value.slice(field.selectionStart, field.selectionEnd);
    return text.trim().slice(0, 500);
})()"#;

struct OpenMenu {
    menu: servo::ContextMenu,
    webview: WebView,
    since: Instant,
    /// Missing until the selected text is known.
    description: Option<Rc<ContextMenu>>,
}

impl OpenMenu {
    fn complete(&mut self, selection: Option<String>) {
        if self.description.is_none() {
            let selection = selection.filter(|text| !text.is_empty());
            let description = to_context_menu(&self.menu, &self.webview, selection);
            self.description = Some(Rc::new(description));
        }
    }
}

struct PageSource {
    url: Url,
    content_type: String,
    content: Vec<u8>,
}

/// What to do with a file once it is downloaded.
enum FetchPurpose {
    CopyImage,
    ViewSource,
}

struct OpenSelect {
    element: SelectElement,
    menu: Rc<SelectMenu>,
    since: Instant,
}

impl ServoTab {
    fn load(&mut self, url: Url) {
        if self.ready {
            self.webview.load(url);
        } else {
            self.pending_load = Some(url);
        }
    }

    fn displayed_url(&self) -> Option<String> {
        let url = self.crashed.clone().or_else(|| self.webview.url())?;
        let source = self.delegate.source.borrow();
        Some(match &*source {
            Some(source) if source.url == url => format!("view-source:{url}"),
            _ => url.to_string(),
        })
    }

    fn is_loading(&self) -> bool {
        self.pending_load.is_some()
            || !self.delegate.is_file.get()
                && !matches!(
                    self.webview.load_status(),
                    LoadStatus::Complete | LoadStatus::Stopped
                )
    }
}

/// State shared between the engine and the callbacks of every tab.
struct Shared {
    rendering_context: Rc<SoftwareRenderingContext>,
    /// Tabs opened by pages, waiting for the next poll to be added.
    opened: RefCell<Vec<(WebView, Rc<Delegate>)>>,
    /// Tabs that closed themselves.
    closed: RefCell<Vec<WebViewId>>,
    /// Last user action, until a page has used it to open a tab.
    last_action: Cell<Option<Instant>>,
    requests: RefCell<VecDeque<EngineRequest>>,
    /// Origins whose certificate was refused at least once since startup.
    bad_certificates: RefCell<HashSet<String>>,
    contacted: RefCell<Contacted>,
    /// How many files pages may still save.
    downloads_left: Cell<u32>,
    /// Files made by the pages, that they asked to save.
    page_files: RefCell<Vec<(WebView, PageFile)>>,
    file_picker: RefCell<Option<(FilePicker, Rc<FileRequest>)>>,
    page_scripts: Rc<UserContentManager>,
}

impl Shared {
    /// To be called when the user does something in the page, or opens one.
    fn note_action(&self) {
        self.last_action.set(Some(Instant::now()));
        self.downloads_left.set(MAX_DOWNLOADS);
    }

    /// Whether the user did something recently. True only once for each action.
    fn use_action(&self) -> bool {
        let recent = |action: Instant| action.elapsed() < POPUP_DELAY;
        self.last_action.take().is_some_and(recent)
    }
}

struct Delegate {
    shared: Rc<Shared>,
    new_frame_ready: Cell<bool>,
    select: RefCell<Option<OpenSelect>>,
    select_closed_early: Cell<bool>,
    menu: Rc<RefCell<Option<OpenMenu>>>,
    crashed: Cell<bool>,
    /// Set when the tab shows the source of a page.
    source: RefCell<Option<PageSource>>,
    dialog: RefCell<Option<(SimpleDialog, Rc<Dialog>)>>,
    /// Message boxes opened by the page since it was loaded.
    dialog_count: Cell<u32>,
    dialogs_blocked: Cell<bool>,
    /// The last address was the one of a file: the page did not change.
    is_file: Cell<bool>,
    fullscreen: Cell<bool>,
    opened_by_page: bool,
}

impl Delegate {
    fn new(shared: Rc<Shared>) -> Self {
        Self {
            shared,
            new_frame_ready: Cell::default(),
            select: RefCell::default(),
            select_closed_early: Cell::default(),
            menu: Rc::default(),
            crashed: Cell::default(),
            source: RefCell::default(),
            dialog: RefCell::default(),
            dialog_count: Cell::default(),
            dialogs_blocked: Cell::default(),
            is_file: Cell::default(),
            fullscreen: Cell::default(),
            opened_by_page: false,
        }
    }
}

impl Delegate {
    fn show_menu(&self, webview: WebView, menu: servo::ContextMenu) {
        let id = menu.id();
        let flags = menu.element_info().flags;
        let mut open = OpenMenu {
            menu,
            webview: webview.clone(),
            since: Instant::now(),
            description: None,
        };
        if !flags.contains(ContextMenuElementInformationFlags::Selection) {
            open.complete(None);
            self.menu.replace(Some(open));
            return;
        }
        self.menu.replace(Some(open));
        let slot = self.menu.clone();
        webview.evaluate_javascript(READ_SELECTION, move |result| {
            // Another menu may have been opened in the meantime.
            if let Some(open) = &mut *slot.borrow_mut()
                && open.menu.id() == id
            {
                open.complete(match result {
                    Ok(JSValue::String(text)) => Some(text),
                    _ => None,
                });
            }
        });
    }

    fn show_file_picker(&self, picker: FilePicker) {
        // Dropping the picker answers that nothing was chosen.
        if self.shared.file_picker.borrow().is_some() || !self.shared.use_action() {
            return;
        }
        if picker.select_directory() {
            let message = "Sending a whole folder is not possible yet".to_owned();
            let mut requests = self.shared.requests.borrow_mut();
            return requests.push_back(EngineRequest::Report(message));
        }
        let is_extension =
            |text: &str| text.len() <= 16 && text.chars().all(|c| c.is_ascii_alphanumeric());
        let request = Rc::new(FileRequest {
            extensions: picker
                .filter_patterns()
                .iter()
                .map(|pattern| pattern.0.to_ascii_lowercase())
                .filter(|extension| !extension.is_empty() && is_extension(extension))
                .take(100)
                .collect(),
            multiple: picker.allow_select_multiple(),
        });
        self.shared.file_picker.replace(Some((picker, request)));
    }

    /// To be called when a page is loaded: each one starts with a clean record.
    fn allow_dialogs(&self) {
        self.dialog_count.set(0);
        self.dialogs_blocked.set(false);
    }

    fn show_dialog(&self, webview: &WebView, dialog: SimpleDialog) {
        // Dropping the dialog answers as if the user had cancelled it.
        if self.dialogs_blocked.get() {
            return;
        }
        let (message, kind) = match &dialog {
            SimpleDialog::Alert(alert) => (alert.message(), DialogKind::Alert),
            SimpleDialog::Confirm(confirm) => (confirm.message(), DialogKind::Confirm),
            SimpleDialog::Prompt(prompt) => (
                prompt.message(),
                DialogKind::Prompt {
                    default: prompt.current_value().to_owned(),
                },
            ),
        };
        let description = Rc::new(Dialog {
            site: dialog_site(webview),
            message: message.to_owned(),
            kind,
            repeated: self.dialog_count.get() > 0,
        });
        self.dialog_count.set(self.dialog_count.get() + 1);
        self.dialog.replace(Some((dialog, description)));
    }
}

impl WebViewDelegate for Delegate {
    fn notify_load_status_changed(&self, _webview: WebView, status: LoadStatus) {
        self.is_file.set(false);
        // Servo does not report the start of a reload, only what follows.
        if matches!(status, LoadStatus::Started | LoadStatus::HeadParsed) {
            self.allow_dialogs();
            self.fullscreen.set(false);
        }
    }

    /// Servo already asks for an action of the user, but in the process of the page, which could
    /// be lying. Checked again here: a page alone on the screen can imitate anything.
    fn notify_fullscreen_state_changed(&self, webview: WebView, is_fullscreen: bool) {
        if !is_fullscreen || self.fullscreen.get() || self.shared.use_action() {
            self.fullscreen.set(is_fullscreen);
        } else {
            webview.exit_fullscreen();
        }
    }

    /// Servo does not block popups: allow one tab for each action of the user, and only if the
    /// page asks soon enough. Dropping the request denies it.
    fn request_create_new(&self, parent: WebView, request: CreateNewWebViewRequest) {
        if !self.shared.use_action() {
            return;
        }
        let delegate = Rc::new(Delegate {
            opened_by_page: true,
            ..Delegate::new(self.shared.clone())
        });
        let webview = request
            .builder(self.shared.rendering_context.clone())
            .hidpi_scale_factor(parent.hidpi_scale_factor())
            .user_content_manager(self.shared.page_scripts.clone())
            .delegate(delegate.clone())
            .build();
        self.shared.opened.borrow_mut().push((webview, delegate));
    }

    /// Servo does not report certificate errors, but shows its own page from which the user can
    /// accept the certificate. The site then looks like any other, so remember it. A site using
    /// the same title could only get itself flagged.
    fn notify_page_title_changed(&self, webview: WebView, title: Option<String>) {
        if title.as_deref() == Some(CERTIFICATE_ERROR_TITLE)
            && let Some(url) = webview.url()
            && url.scheme() == "https"
        {
            let origin = url.origin().ascii_serialization();
            self.shared.bad_certificates.borrow_mut().insert(origin);
        }
    }

    fn load_web_resource(&self, _webview: WebView, load: WebResourceLoad) {
        let url = load.request().url.as_url();
        self.shared.contacted.borrow_mut().add(url);
        let source = self.source.borrow();
        if let Some(source) = &*source
            && load.request().is_for_main_frame
            && *load.request().url.as_url() == source.url
        {
            servo_fetch::respond(load, &source.content_type, source.content.clone());
        }
    }

    fn notify_crashed(&self, _webview: WebView, reason: String, _backtrace: Option<String>) {
        eprintln!("brisane: a page crashed: {reason}");
        self.crashed.set(true);
    }

    fn notify_closed(&self, webview: WebView) {
        self.shared.closed.borrow_mut().push(webview.id());
    }

    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.new_frame_ready.set(true);
    }

    /// Dropping an unsupported control makes Servo carry on as if the user had dismissed it.
    fn show_embedder_control(&self, webview: WebView, control: EmbedderControl) {
        if let EmbedderControl::SimpleDialog(dialog) = control {
            self.show_dialog(&webview, dialog);
        } else if let EmbedderControl::ContextMenu(menu) = control {
            self.show_menu(webview, menu);
        } else if let EmbedderControl::FilePicker(picker) = control {
            self.show_file_picker(picker);
        } else if let EmbedderControl::SelectElement(element) = control {
            let menu = Rc::new(to_select_menu(&element));
            self.select.replace(Some(OpenSelect {
                element,
                menu,
                since: Instant::now(),
            }));
        }
    }

    fn hide_embedder_control(&self, _webview: WebView, id: EmbedderControlId) {
        let picker = &self.shared.file_picker;
        let is_picker = matches!(&*picker.borrow(), Some((picker, _)) if picker.id() == id);
        if is_picker {
            picker.take();
        }
        let is_menu = matches!(&*self.menu.borrow(), Some(open) if open.menu.id() == id);
        if is_menu {
            self.menu.take();
        }
        let is_shown = matches!(&*self.select.borrow(), Some(open) if open.element.id() == id);
        if is_shown && let Some(open) = self.select.take() {
            self.select_closed_early
                .set(open.since.elapsed() < EARLY_CLOSE);
        }
    }

    /// Servo allows every navigation by default. Links and scripts are untrusted, so they get
    /// the same restrictions as the address bar. This also covers iframes.
    fn request_navigation(&self, webview: WebView, request: NavigationRequest) {
        if let Some(listed) = PageFile::from_address(&request.url) {
            request.deny();
            let mut files = self.shared.page_files.borrow_mut();
            files.extend(listed.into_iter().map(|file| (webview.clone(), file)));
            return;
        }
        if is_navigation_allowed(request.url.as_str()) {
            request.allow();
        } else {
            request.deny();
        }
    }
}

fn security_of(url: &Url, bad_certificates: &HashSet<String>) -> Security {
    let is_loopback = match url.host() {
        Some(Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    };
    match url.scheme() {
        "https" if bad_certificates.contains(&url.origin().ascii_serialization()) => {
            Security::InvalidCertificate
        }
        "https" => Security::Encrypted,
        "about" => Security::Local,
        "http" if is_loopback => Security::Local,
        _ => Security::NotEncrypted,
    }
}

/// Servo does not report that a process ended, but fails to send it anything.
fn check_health(tab: &ServoTab) {
    // A page that is busy can take its time. One that ended after getting the question will never
    // answer, so ask again after a while.
    let asked = tab.health.asked.get();
    if asked.is_some_and(|asked| asked.elapsed() < CRASH_ANSWER_DELAY) {
        return;
    }
    tab.health.asked.set(Some(Instant::now()));
    let health = tab.health.clone();
    tab.webview.evaluate_javascript("0", move |result| {
        health.asked.set(None);
        let is_gone = matches!(result, Err(JavaScriptEvaluationError::InternalError));
        let failures = if is_gone {
            health.failures.get() + 1
        } else {
            health.started.set(true);
            0
        };
        health.failures.set(failures);
    });
}

/// Returns the exit code of the page, once it is over.
#[cfg(windows)]
fn run_page(token: &str) -> io::Result<i32> {
    if let Some(lifeline) = lifeline::open() {
        lifeline.follow();
    }
    sandbox::run(token).map(|code| code as i32)
}

/// Returns the exit code of the page, once it is over. The order matters: the protection only
/// covers the threads started after it, and prevents from opening files.
#[cfg(not(windows))]
fn run_page(token: &str) -> io::Result<i32> {
    sandbox::close_inherited_files()?;
    let lifeline = lifeline::open();
    let connection = sandbox::enter(token)?;
    if let Some(lifeline) = lifeline {
        lifeline.follow();
    }
    servo::run_content_process(connection);
    Ok(0)
}

/// Servo runs this same program again for each isolated site, with these arguments. Has to be
/// called first thing, before starting any thread: does not return in such a process.
pub fn run_content_process_if_asked() {
    let mut arguments = std::env::args().skip(1);
    match arguments.next().as_deref() {
        Some("--content-process") => {
            let token = arguments.next().unwrap_or_default();
            match run_page(&token) {
                Ok(code) => std::process::exit(code),
                Err(error) => {
                    // Without its protection, the page does not run at all.
                    eprintln!("brisane: cannot run a page in its sandbox: {error}");
                    std::process::exit(1);
                }
            }
        }
        Some(sandbox::ARGUMENT) => {
            #[cfg(windows)]
            {
                let connection = arguments.next().unwrap_or_default();
                if connection != sandbox::CHECK {
                    servo::run_content_process(connection);
                }
            }
            // The other systems only use it for the check.
            #[cfg(not(windows))]
            if let Err(error) = sandbox::enter(sandbox::CHECK) {
                eprintln!("brisane: the sandbox of the pages does not work: {error}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        _ => {}
    }
    if let Err(error) = sandbox::prepare() {
        eprintln!("brisane: cannot prepare the sandbox of the pages: {error}");
    }
    if let Err(error) = lifeline::hold() {
        eprintln!("brisane: pages may keep running after the program ends: {error}");
    }
}

/// Servo only exposes the encoder through files.
fn encode_png(image: &servo::RgbaImage) -> Option<Vec<u8>> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let number = COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = format!("brisane-{}-{number}.png", std::process::id());
    let path = std::env::temp_dir().join(name);
    let content = image
        .save(&path)
        .ok()
        .and_then(|()| std::fs::read(&path).ok());
    let _ = std::fs::remove_file(&path);
    content
}

fn is_web_url(url: &Url) -> bool {
    validate_url(url.as_str()).is_ok()
}

fn is_navigation_allowed(url: &str) -> bool {
    // Blank and inline (`srcdoc`) documents carry no external content of their own.
    let without_fragment = url.split('#').next().unwrap_or_default();
    matches!(without_fragment, "about:blank" | "about:srcdoc") || validate_url(url).is_ok()
}

fn to_context_menu(
    menu: &servo::ContextMenu,
    webview: &WebView,
    selection: Option<String>,
) -> ContextMenu {
    let position = menu.position();
    let info = menu.element_info();
    let flags = info.flags;
    let target = ContextTarget {
        link: flags.contains(ContextMenuElementInformationFlags::Link),
        image: flags.contains(ContextMenuElementInformationFlags::Image),
        editable: flags.contains(ContextMenuElementInformationFlags::EditableText),
        selection: flags.contains(ContextMenuElementInformationFlags::Selection),
        searchable: selection.is_some(),
    };
    let is_web = |url: Option<&Url>| url.is_some_and(is_web_url);
    let is_enabled = |action| match action {
        // Servo always enables these.
        ContextAction::Back => webview.can_go_back(),
        ContextAction::Forward => webview.can_go_forward(),
        ContextAction::OpenLinkInWindow
        | ContextAction::OpenLinkInPrivateWindow
        | ContextAction::SaveLink => is_web(info.link_url.as_ref()),
        ContextAction::SaveImage => is_web(info.image_url.as_ref()),
        // The interface has no access to the clipboard of Linux yet.
        ContextAction::CopyImage => is_web(info.image_url.as_ref()) && !cfg!(target_os = "linux"),
        ContextAction::SavePage | ContextAction::ViewSource => is_web(webview.url().as_ref()),
        ContextAction::Screenshot | ContextAction::Search => true,
        _ => menu.items().iter().any(|item| {
            matches!(item, servo::ContextMenuItem::Item { action: candidate, enabled: true, .. }
                if Some(*candidate) == to_servo_action(action))
        }),
    };
    let to_item = |action| ContextMenuItem {
        action,
        enabled: is_enabled(action),
    };
    ContextMenu {
        x: position.min.x,
        y: position.min.y,
        groups: target
            .actions()
            .into_iter()
            .map(|group| group.into_iter().map(to_item).collect())
            .collect(),
        selection,
    }
}

/// `None` for the actions Servo does not have.
fn to_servo_action(action: ContextAction) -> Option<ContextMenuAction> {
    Some(match action {
        ContextAction::OpenLink => ContextMenuAction::OpenLinkInNewWebView,
        ContextAction::CopyLink => ContextMenuAction::CopyLink,
        ContextAction::OpenImage => ContextMenuAction::OpenImageInNewView,
        ContextAction::CopyImageLink => ContextMenuAction::CopyImageLink,
        ContextAction::Cut => ContextMenuAction::Cut,
        ContextAction::Copy => ContextMenuAction::Copy,
        ContextAction::Paste => ContextMenuAction::Paste,
        ContextAction::SelectAll => ContextMenuAction::SelectAll,
        ContextAction::Back => ContextMenuAction::GoBack,
        ContextAction::Forward => ContextMenuAction::GoForward,
        ContextAction::Reload => ContextMenuAction::Reload,
        _ => return None,
    })
}

fn to_select_menu(element: &SelectElement) -> SelectMenu {
    let to_option = |option: &SelectElementOption| SelectOption {
        id: option.id,
        label: option.label.clone(),
        disabled: option.is_disabled,
    };
    let area = element.position();
    SelectMenu {
        x: area.min.x,
        y: area.min.y,
        width: area.width(),
        height: area.height(),
        items: element
            .options()
            .iter()
            .map(|item| match item {
                SelectElementOptionOrOptgroup::Option(option) => {
                    SelectItem::Option(to_option(option))
                }
                SelectElementOptionOrOptgroup::Optgroup { label, options } => SelectItem::Group {
                    label: label.clone(),
                    options: options.iter().map(to_option).collect(),
                },
            })
            .collect(),
        selected: element.selected_options(),
        multiple: element.allow_select_multiple(),
    }
}

fn to_servo_point(point: Point) -> WebViewPoint {
    WebViewPoint::Device(DevicePoint::new(point.x, point.y))
}

fn to_servo_button(button: MouseButton) -> servo::MouseButton {
    match button {
        MouseButton::Left => servo::MouseButton::Primary,
        MouseButton::Middle => servo::MouseButton::Auxiliary,
        MouseButton::Right => servo::MouseButton::Secondary,
        MouseButton::Back => servo::MouseButton::Back,
        MouseButton::Forward => servo::MouseButton::Forward,
    }
}

fn to_servo_modifiers(modifiers: Modifiers) -> servo::Modifiers {
    let mut result = servo::Modifiers::empty();
    result.set(servo::Modifiers::SHIFT, modifiers.shift);
    result.set(servo::Modifiers::CONTROL, modifiers.ctrl);
    result.set(servo::Modifiers::ALT, modifiers.alt);
    result.set(servo::Modifiers::META, modifiers.meta);
    result
}

fn to_servo_key(key: Key) -> servo::Key {
    let named = match key {
        Key::Character(text) => return servo::Key::Character(text),
        Key::Enter => NamedKey::Enter,
        Key::Tab => NamedKey::Tab,
        Key::Backspace => NamedKey::Backspace,
        Key::Delete => NamedKey::Delete,
        Key::Insert => NamedKey::Insert,
        Key::Escape => NamedKey::Escape,
        Key::ArrowLeft => NamedKey::ArrowLeft,
        Key::ArrowRight => NamedKey::ArrowRight,
        Key::ArrowUp => NamedKey::ArrowUp,
        Key::ArrowDown => NamedKey::ArrowDown,
        Key::Home => NamedKey::Home,
        Key::End => NamedKey::End,
        Key::PageUp => NamedKey::PageUp,
        Key::PageDown => NamedKey::PageDown,
        Key::Function(number) => format!("F{number}")
            .parse()
            .unwrap_or(NamedKey::Unidentified),
        Key::Shift => NamedKey::Shift,
        Key::Control => NamedKey::Control,
        Key::Alt => NamedKey::Alt,
        Key::Meta => NamedKey::Meta,
    };
    servo::Key::Named(named)
}

fn from_servo_cursor(cursor: servo::Cursor) -> Cursor {
    match cursor {
        servo::Cursor::None => Cursor::None,
        servo::Cursor::Default => Cursor::Default,
        servo::Cursor::Pointer => Cursor::Pointer,
        servo::Cursor::ContextMenu => Cursor::ContextMenu,
        servo::Cursor::Help => Cursor::Help,
        servo::Cursor::Progress => Cursor::Progress,
        servo::Cursor::Wait => Cursor::Wait,
        servo::Cursor::Cell => Cursor::Cell,
        servo::Cursor::Crosshair => Cursor::Crosshair,
        servo::Cursor::Text => Cursor::Text,
        servo::Cursor::VerticalText => Cursor::VerticalText,
        servo::Cursor::Alias => Cursor::Alias,
        servo::Cursor::Copy => Cursor::Copy,
        servo::Cursor::Move => Cursor::Move,
        servo::Cursor::NoDrop => Cursor::NoDrop,
        servo::Cursor::NotAllowed => Cursor::NotAllowed,
        servo::Cursor::Grab => Cursor::Grab,
        servo::Cursor::Grabbing => Cursor::Grabbing,
        servo::Cursor::EResize => Cursor::EResize,
        servo::Cursor::NResize => Cursor::NResize,
        servo::Cursor::NeResize => Cursor::NeResize,
        servo::Cursor::NwResize => Cursor::NwResize,
        servo::Cursor::SResize => Cursor::SResize,
        servo::Cursor::SeResize => Cursor::SeResize,
        servo::Cursor::SwResize => Cursor::SwResize,
        servo::Cursor::WResize => Cursor::WResize,
        servo::Cursor::EwResize => Cursor::EwResize,
        servo::Cursor::NsResize => Cursor::NsResize,
        servo::Cursor::NeswResize => Cursor::NeswResize,
        servo::Cursor::NwseResize => Cursor::NwseResize,
        servo::Cursor::ColResize => Cursor::ColResize,
        servo::Cursor::RowResize => Cursor::RowResize,
        servo::Cursor::AllScroll => Cursor::AllScroll,
        servo::Cursor::ZoomIn => Cursor::ZoomIn,
        servo::Cursor::ZoomOut => Cursor::ZoomOut,
    }
}

fn to_servo_event(event: InputEvent) -> servo::InputEvent {
    match event {
        InputEvent::MouseMoved(position) => {
            servo::InputEvent::MouseMove(MouseMoveEvent::new(to_servo_point(position)))
        }
        InputEvent::MouseButton {
            button,
            pressed,
            position,
        } => servo::InputEvent::MouseButton(MouseButtonEvent::new(
            if pressed {
                MouseButtonAction::Down
            } else {
                MouseButtonAction::Up
            },
            to_servo_button(button),
            to_servo_point(position),
        )),
        InputEvent::MouseLeft => {
            servo::InputEvent::MouseLeftViewport(MouseLeftViewportEvent::default())
        }
        InputEvent::Wheel {
            delta_x,
            delta_y,
            position,
            modifiers,
        } => servo::InputEvent::Wheel(WheelEvent::new(
            WheelDelta {
                x: delta_x.into(),
                y: delta_y.into(),
                z: 0.0,
                mode: WheelMode::DeltaPixel,
            },
            to_servo_point(position),
            to_servo_modifiers(modifiers),
        )),
        InputEvent::Key {
            key,
            pressed,
            repeat,
            modifiers,
        } => servo::InputEvent::Keyboard(KeyboardEvent::new_without_event(
            if pressed {
                KeyState::Down
            } else {
                KeyState::Up
            },
            to_servo_key(key),
            Code::Unidentified,
            Location::Standard,
            to_servo_modifiers(modifiers),
            repeat,
            false,
        )),
    }
}

/// Name of the site to display with its dialogs.
fn dialog_site(webview: &WebView) -> String {
    webview
        .url()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| "This page".to_owned())
}

/// Secure address, as it gets every cookie.
fn cookie_url(host: &str, path: &str) -> Option<Url> {
    let mut url = Url::parse(&format!("https://{host}/")).ok()?;
    url.set_path(path);
    Some(url)
}

/// [`WebEngine`] backed by Servo, rendering offscreen with the software renderer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ServoOptions {
    /// Keeps downloaded files in this directory, so that sites load faster the next time Brisane is
    /// started. Works without it if it cannot be used, for example by a second instance.
    pub cache: Option<PathBuf>,
    /// Keeps the cookies in this directory, encrypted. Ignored on systems where they cannot be.
    pub cookies: Option<PathBuf>,
    /// Runs each site in its own process, so that a crash only takes down its pages. The program
    /// has to call [`run_content_process_if_asked`] first thing.
    pub isolated: bool,
}

pub struct ServoEngine {
    servo: Servo,
    /// Each site runs in its own process.
    isolated: bool,
    last_check: Instant,
    default_zoom: f32,
    theme: servo::Theme,
    http_cache: Option<HttpCacheFiles>,
    cookies: Option<CookieFile>,
    wake: Arc<WakeState>,
    shared: Rc<Shared>,
    /// Never empty.
    tabs: Vec<ServoTab>,
    active: usize,
    next_id: u64,
    fetches: Vec<(Fetch, FetchPurpose)>,
    incoming: Arc<Incoming>,
    asked_files: Vec<Asked>,
    page_reads: Vec<PageRead>,
    finder: Option<Finder>,
    frame: Option<Frame>,
    /// Where the left button was last pressed, until that press has been replayed.
    last_press: Option<Point>,
    left_button_down: bool,
}

impl ServoEngine {
    fn active(&self) -> &ServoTab {
        &self.tabs[self.active]
    }

    /// A page waiting for an answer cannot be replaced: cancel its message box, and the ones it
    /// would open next.
    fn leave_dialog(&mut self) {
        if self.dialog().is_some() {
            self.answer_dialog(DialogAnswer::Cancelled, true);
        }
    }

    /// Servo cannot load anything else in the place of a page that crashed: start over with a blank
    /// one in the same tab.
    fn replace_crashed_tabs(&mut self) {
        if self.isolated && self.last_check.elapsed() > CRASH_CHECK_INTERVAL {
            self.last_check = Instant::now();
            self.tabs.iter().for_each(check_health);
        }
        for index in 0..self.tabs.len() {
            let tab = &self.tabs[index];
            if !tab.delegate.crashed.get() && !tab.health.is_gone() {
                continue;
            }
            let delegate = Rc::new(Delegate::new(self.shared.clone()));
            let context = self.shared.rendering_context.clone();
            let webview = WebViewBuilder::new(&self.servo, context)
                .hidpi_scale_factor(tab.webview.hidpi_scale_factor())
                .user_content_manager(self.shared.page_scripts.clone())
                .delegate(delegate.clone())
                .build();
            self.prepare(&webview);
            if index == self.active {
                webview.show();
                self.frame = None;
            } else {
                webview.hide();
                webview.set_focused(false);
            }
            let tab = &mut self.tabs[index];
            tab.crashed = tab.webview.url();
            tab.webview = webview;
            tab.delegate = delegate;
            tab.health = Rc::default();
            tab.ready = false;
            tab.pending_load = None;
        }
    }

    fn request(&self, request: EngineRequest) {
        self.shared.requests.borrow_mut().push_back(request);
    }

    fn fetch(&mut self, url: Url, kind: FetchKind, purpose: FetchPurpose) {
        let context = self.shared.rendering_context.clone();
        let fetch = Fetch::new(&self.servo, context, url, kind);
        self.fetches.push((fetch, purpose));
    }

    /// Saves the file at `url`, whatever it is.
    fn save(&mut self, url: Url, name: Option<String>, title: Option<String>) {
        let context = self.shared.rendering_context.clone();
        let asked = Asked::new(&self.servo, context, &self.incoming, url, name, title);
        self.asked_files.push(asked);
    }

    /// Pages can start downloads by themselves, but not fill the disk with them.
    fn may_download(&self, webview: &WebView) -> bool {
        let left = self.shared.downloads_left.get();
        self.shared.downloads_left.set(left.saturating_sub(1));
        if left == 0 {
            let site = dialog_site(webview);
            let message = format!("{site} was not allowed to save more files");
            self.request(EngineRequest::Report(message));
        }
        left > 0
    }

    fn update_downloads(&mut self) {
        for download in self.incoming.take() {
            let is_asked = |asked: &Asked| asked.is_for(&download);
            if let Some(index) = self.asked_files.iter().position(is_asked) {
                let asked = self.asked_files.swap_remove(index);
                self.request(servo_downloads::to_request(download, Some(&asked)));
                continue;
            }
            let is_from = |tab: &ServoTab| download.webview == Some(tab.webview.id());
            let Some(index) = self.tabs.iter().position(is_from) else {
                continue;
            };
            let tab = &self.tabs[index];
            tab.delegate.is_file.set(true);
            let is_allowed = self.may_download(&tab.webview);
            // The tab was only there for the file.
            let is_blank = tab.webview.url().is_none_or(|url| url.scheme() == "about");
            if tab.delegate.opened_by_page && is_blank && self.tabs.len() > 1 {
                self.remove_tab(index);
            }
            if is_allowed {
                self.request(servo_downloads::to_request(download, None));
            }
        }
        for mut asked in std::mem::take(&mut self.asked_files) {
            if asked.poll() {
                self.asked_files.push(asked);
            } else {
                let reason = "the server cannot be reached";
                self.request(servo_downloads::could_not_save(asked.url(), reason));
            }
        }
        self.update_page_files();
    }

    /// Saves the files made by the pages.
    fn update_page_files(&mut self) {
        for (webview, file) in self.shared.page_files.take() {
            if !self.may_download(&webview) {
                continue;
            }
            match file.url.scheme() {
                "blob" => self.page_reads.push(PageRead::new(webview, file)),
                "data" => self.request(match downloads::decode_data_url(file.url.as_str()) {
                    Some((kind, content)) => EngineRequest::Save {
                        name: file
                            .name
                            .unwrap_or_else(|| downloads::name_from_type("download", &kind)),
                        size: Some(content.len() as u64),
                        content: Content(Box::new(io::Cursor::new(content))),
                    },
                    None => servo_downloads::could_not_save(&file.url, "invalid content"),
                }),
                // A page has no say on the name of the files of the other sites.
                _ if is_web_url(&file.url) => {
                    let is_same_site = webview
                        .url()
                        .is_some_and(|url| url.origin() == file.url.origin());
                    self.save(file.url, file.name.filter(|_| is_same_site), None);
                }
                _ => {}
            }
        }
        for mut read in std::mem::take(&mut self.page_reads) {
            match read.poll() {
                Progress::Waiting => self.page_reads.push(read),
                Progress::Started(request, is_over) => {
                    self.request(request);
                    if !is_over {
                        self.page_reads.push(read);
                    }
                }
                Progress::Over => {}
                Progress::Failed => {
                    let reason = "the page did not give its content";
                    self.request(servo_downloads::could_not_save(read.url(), reason));
                }
            }
        }
    }

    fn update_fetches(&mut self) {
        for (mut fetch, purpose) in std::mem::take(&mut self.fetches) {
            match fetch.poll() {
                None => self.fetches.push((fetch, purpose)),
                Some(Some(file)) => self.use_file(fetch.url(), file, purpose),
                Some(None) => {
                    let action = match purpose {
                        FetchPurpose::CopyImage => "copy",
                        FetchPurpose::ViewSource => "read",
                    };
                    let message = format!("Could not {action} {}", fetch.url());
                    self.request(EngineRequest::Report(message));
                }
            }
        }
    }

    fn use_file(&mut self, url: &Url, file: Fetched, purpose: FetchPurpose) {
        match purpose {
            FetchPurpose::CopyImage => self.request(EngineRequest::CopyImage(Frame {
                width: file.width,
                height: file.height,
                rgba: file.content,
            })),
            FetchPurpose::ViewSource => {
                let charset = file
                    .content_type
                    .split(';')
                    .find_map(|part| part.trim().strip_prefix("charset="))
                    .unwrap_or("utf-8");
                let source = PageSource {
                    url: url.clone(),
                    content_type: format!("text/plain; charset={charset}"),
                    content: file.content,
                };
                self.open_tab();
                let tab = &mut self.tabs[self.active];
                tab.delegate.source.replace(Some(source));
                tab.pending_load = Some(url.clone());
            }
        }
    }

    /// Shows the menu without the selected text if the page takes too long to give it.
    fn update_menu(&mut self) {
        if let Some(open) = &mut *self.active().delegate.menu.borrow_mut()
            && open.since.elapsed() > SELECTION_DELAY
        {
            open.complete(None);
        }
    }

    /// Runs the actions Servo does not provide.
    fn run_action(
        &mut self,
        action: ContextAction,
        link: Option<Url>,
        image: Option<Url>,
        selection: Option<&str>,
    ) {
        let web = |url: Option<Url>| url.filter(is_web_url);
        let page = web(self.active().webview.url());
        let open_window = |url: Option<Url>, private| {
            let url = web(url)?.to_string();
            Some(EngineRequest::OpenWindow { url, private })
        };
        let (url, kind, purpose) = match action {
            ContextAction::OpenLinkInWindow | ContextAction::OpenLinkInPrivateWindow => {
                let private = action == ContextAction::OpenLinkInPrivateWindow;
                if let Some(request) = open_window(link, private) {
                    self.request(request);
                }
                return;
            }
            ContextAction::Screenshot => return self.take_screenshot(),
            ContextAction::Search => {
                if let Some(text) = selection {
                    self.request(EngineRequest::Search(text.to_owned()));
                }
                return;
            }
            ContextAction::SaveLink | ContextAction::SaveImage | ContextAction::SavePage => {
                let (url, title) = match action {
                    ContextAction::SaveLink => (web(link), None),
                    ContextAction::SaveImage => (web(image), None),
                    _ => (page, self.active().webview.page_title()),
                };
                if let Some(url) = url {
                    self.save(url, None, title);
                }
                return;
            }
            ContextAction::CopyImage => (web(image), FetchKind::Pixels, FetchPurpose::CopyImage),
            ContextAction::ViewSource => (page, FetchKind::File, FetchPurpose::ViewSource),
            _ => return,
        };
        if let Some(url) = url {
            self.fetch(url, kind, purpose);
        }
    }

    fn take_screenshot(&self) {
        let webview = &self.active().webview;
        let site = webview
            .url()
            .and_then(|url| url.host_str().map(str::to_owned))
            .unwrap_or_default();
        let shared = self.shared.clone();
        webview.take_screenshot(None, move |result| {
            let content = result.ok().and_then(|image| encode_png(&image));
            let request = match content {
                Some(content) => EngineRequest::Save {
                    name: format!("Screenshot {site}.png"),
                    size: Some(content.len() as u64),
                    content: Content(Box::new(io::Cursor::new(content))),
                },
                None => EngineRequest::Report("Could not take a screenshot".to_owned()),
            };
            shared.requests.borrow_mut().push_back(request);
        });
    }

    fn next_id(&mut self) -> TabId {
        self.next_id += 1;
        TabId(self.next_id)
    }

    fn position(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// A page can open a dialog before Servo tells that its address changed: the dialog must not
    /// keep the name of the previous site.
    fn update_dialog(&self) {
        let tab = self.active();
        if let Some((_, description)) = &mut *tab.delegate.dialog.borrow_mut() {
            let site = dialog_site(&tab.webview);
            if description.site != site {
                let dialog = Dialog::clone(description);
                *description = Rc::new(Dialog { site, ..dialog });
            }
        }
    }

    /// Gives a new page the preferences of the user.
    fn prepare(&self, webview: &WebView) {
        webview.set_page_zoom(self.default_zoom);
        webview.notify_theme_change(self.theme);
    }

    /// Adds a tab next to the active one and switches to it.
    fn insert_tab(&mut self, webview: WebView, delegate: Rc<Delegate>, ready: bool) {
        self.prepare(&webview);
        let tab = ServoTab {
            id: self.next_id(),
            webview,
            delegate,
            ready,
            pending_load: None,
            health: Rc::default(),
            crashed: None,
        };
        let index = self.active + 1;
        self.tabs.insert(index, tab);
        self.activate(index);
    }

    /// Shows a tab and puts the previous one to sleep.
    fn activate(&mut self, index: usize) {
        // Neither the tab being left nor the next one, which may have asked in the background.
        self.exit_fullscreen();
        if index != self.active {
            let previous = self.active();
            previous.webview.set_focused(false);
            previous.webview.hide();
        }
        self.active = index;
        self.frame = None;
        self.last_press = None;
        self.active().webview.show();
        self.exit_fullscreen();
    }

    fn remove_tab(&mut self, index: usize) {
        if self.tabs.len() == 1 {
            self.open_tab();
        }
        if index == self.active {
            let neighbour = if index + 1 < self.tabs.len() {
                index + 1
            } else {
                index - 1
            };
            self.activate(neighbour);
        }
        self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        }
    }

    /// Applies what pages asked for during the last event loop turn.
    fn update_tabs(&mut self) {
        for tab in &mut self.tabs {
            if !tab.ready && tab.webview.load_status() == LoadStatus::Complete {
                tab.ready = true;
                if let Some(url) = tab.pending_load.take() {
                    tab.webview.load(url);
                }
            }
        }
        self.replace_crashed_tabs();
        for (webview, delegate) in self.shared.opened.take() {
            self.insert_tab(webview, delegate, true);
        }
        for id in self.shared.closed.take() {
            if let Some(index) = self.tabs.iter().position(|tab| tab.webview.id() == id) {
                self.remove_tab(index);
            }
        }
    }

    /// Works around a Servo bug: a `<select>` opens its list on press, then closes it when the
    /// same press gives it the focus. Now that it has the focus, pressing again is enough.
    fn reopen_select(&mut self) {
        if !self.active().delegate.select_closed_early.take() {
            return;
        }
        // Taking the position limits this to one attempt for each press of the user.
        let Some(position) = self.last_press.take() else {
            return;
        };
        let steps: &[bool] = if self.left_button_down {
            &[false, true]
        } else {
            &[true, false]
        };
        for &pressed in steps {
            self.active()
                .webview
                .notify_input_event(to_servo_event(InputEvent::MouseButton {
                    button: MouseButton::Left,
                    pressed,
                    position,
                }));
        }
    }

    /// Keeps nothing on disk, and runs everything in this process.
    pub fn new() -> Result<Self, EngineError> {
        Self::with_options(&ServoOptions::default())
    }

    pub fn with_options(options: &ServoOptions) -> Result<Self, EngineError> {
        if options.isolated {
            sandbox::check().map_err(|error| {
                EngineError::Backend(format!("pages cannot run in their sandbox: {error}"))
            })?;
        }
        let cache = options.cache.as_deref().and_then(|directory| {
            HttpCacheFiles::open(directory).unwrap_or_else(|error| {
                eprintln!("brisane: cannot use the disk cache: {error}");
                None
            })
        });
        let mut engine = Self::start(cache, options.isolated)?;
        if let Some(directory) = options.cookies.as_deref().filter(|_| secret::AVAILABLE) {
            match CookieFile::open(directory) {
                Ok(file) => {
                    engine.restore_cookies(file.known());
                    engine.cookies = Some(file);
                }
                Err(error) => eprintln!("brisane: cannot keep the cookies: {error}"),
            }
        }
        Ok(engine)
    }

    fn restore_cookies(&self, cookies: &Cookies) {
        let site_data = self.servo.site_data_manager();
        for (key, saved) in cookies {
            let Some(url) = cookie_url(&key.domain, &key.path) else {
                continue;
            };
            // Servo checks them again, as if the site had just sent them.
            if let Ok(cookie) = saved.text.parse() {
                site_data.set_cookie_for_url(url, cookie, None);
            }
        }
    }

    /// Cookies to keep, which are the ones with an expiry date: sites expect the others to
    /// disappear when the browser is closed.
    fn lasting_cookies(&self) -> Cookies {
        let site_data = self.servo.site_data_manager();
        let sites: HashSet<String> = site_data
            .site_data(StorageType::Cookies)
            .iter()
            .map(|site| site.name())
            .collect();
        let has_cookies = |host: &str| {
            let mut parents = std::iter::successors(Some(host), |host| {
                host.split_once('.').map(|(_, parent)| parent)
            });
            parents.any(|parent| sites.contains(parent))
        };

        let contacted = self.shared.contacted.borrow();
        let mut addresses: BTreeSet<(&str, &str)> = BTreeSet::new();
        for (host, paths) in &contacted.hosts {
            addresses.insert((host, "/"));
            addresses.extend(paths.iter().map(|path| (host.as_str(), path.as_str())));
        }
        if let Some(file) = &self.cookies {
            let known = file.known().keys();
            addresses.extend(known.map(|key| (key.domain.as_str(), key.path.as_str())));
        }

        let mut cookies = Cookies::new();
        for (host, path) in addresses {
            let Some(url) = cookie_url(host, path).filter(|_| has_cookies(host)) else {
                continue;
            };
            for mut cookie in site_data.cookies_for_url(url, CookieSource::HTTP) {
                let (Some(domain), Some(path)) = (cookie.domain(), cookie.path()) else {
                    continue;
                };
                let key = CookieKey {
                    domain: domain.to_owned(),
                    path: path.to_owned(),
                    name: cookie.name().to_owned(),
                };
                if cookie.expires_datetime().is_none() || cookies.contains_key(&key) {
                    continue;
                }
                // Servo does not tell whether the site allowed its subdomains to have this cookie.
                // They must not get it later if they do not have it now.
                let host_only =
                    !cookie_url(&format!("brisane-check.{domain}"), path).is_some_and(|url| {
                        let others = site_data.cookies_for_url(url, CookieSource::HTTP);
                        others.iter().any(|other| {
                            other.name() == key.name
                                && other.domain() == Some(&key.domain)
                                && other.path() == Some(&key.path)
                        })
                    });
                if host_only {
                    cookie.unset_domain();
                }
                // Relative to the time it was received: only the date still makes sense.
                cookie.set_max_age(None);
                let text = cookie.to_string();
                cookies.insert(key, SavedCookie { host_only, text });
            }
        }
        cookies
    }

    fn start(http_cache: Option<HttpCacheFiles>, isolated: bool) -> Result<Self, EngineError> {
        // Installing the provider fails if one is already installed, which is fine.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let rendering_context = Rc::new(
            SoftwareRenderingContext::new(INITIAL_SIZE)
                .map_err(|e| EngineError::Backend(format!("{e:?}")))?,
        );
        rendering_context
            .make_current()
            .map_err(|e| EngineError::Backend(format!("{e:?}")))?;

        let wake = Arc::new(WakeState::default());
        let mut preferences = Preferences {
            // Sites wait for `document.fonts.load()` before drawing text or codes in a canvas, such
            // as the login QR code of Facebook. Servo has it, but does not enable it yet.
            dom_fontface_enabled: true,
            ..Preferences::default()
        };
        if let Some(path) = http_cache
            .as_ref()
            .and_then(|cache| cache.database.to_str())
        {
            preferences.network_http_disk_cache = path.to_owned();
            preferences.network_http_disk_cache_size = HTTP_CACHE_SIZE;
        }
        let options = servo::Opts {
            multiprocess: isolated,
            // Servo would otherwise end the program when a page crashes.
            hard_fail: false,
            ..servo::Opts::default()
        };
        let servo = ServoBuilder::default()
            .opts(options)
            .preferences(preferences)
            .event_loop_waker(Box::new(EventLoopWaker(wake.clone())))
            .build();
        let page_scripts = Rc::new(UserContentManager::new(&servo));
        page_scripts.add_script(Rc::new(UserScript::new(
            servo_downloads::page_script(),
            None,
        )));
        let incoming = Incoming::new({
            let wake = wake.clone();
            move || wake.wake()
        });
        let shared = Rc::new(Shared {
            rendering_context: rendering_context.clone(),
            opened: RefCell::default(),
            closed: RefCell::default(),
            last_action: Cell::default(),
            requests: RefCell::default(),
            bad_certificates: RefCell::default(),
            contacted: RefCell::default(),
            downloads_left: Cell::new(MAX_DOWNLOADS),
            page_files: RefCell::default(),
            file_picker: RefCell::default(),
            page_scripts: page_scripts.clone(),
        });
        let delegate = Rc::new(Delegate::new(shared.clone()));
        let webview = WebViewBuilder::new(&servo, rendering_context.clone())
            .delegate(delegate.clone())
            .user_content_manager(page_scripts)
            .build();

        // A load requested before the initial blank page is ready is lost, so wait for it.
        let start = Instant::now();
        while webview.load_status() != LoadStatus::Complete {
            if start.elapsed() > STARTUP_TIMEOUT {
                return Err(EngineError::Backend("timed out while starting".into()));
            }
            servo.spin_event_loop();
            std::thread::sleep(Duration::from_millis(1));
        }

        Ok(Self {
            servo,
            isolated,
            last_check: Instant::now(),
            default_zoom: 1.0,
            theme: servo::Theme::Light,
            http_cache,
            cookies: None,
            wake,
            shared,
            tabs: vec![ServoTab {
                id: TabId(0),
                webview,
                delegate,
                ready: true,
                pending_load: None,
                health: Rc::default(),
                crashed: None,
            }],
            active: 0,
            next_id: 0,
            fetches: Vec::new(),
            incoming,
            asked_files: Vec::new(),
            page_reads: Vec::new(),
            finder: None,
            frame: None,
            last_press: None,
            left_button_down: false,
        })
    }
}

impl Drop for ServoEngine {
    fn drop(&mut self) {
        // Servo only writes its cache when asked to.
        if self.http_cache.is_some() {
            self.servo.network_manager().store_http_cache_to_disk();
        }
        // Servo waits for every process to end, forever if one of them crashed or is busy. They
        // end by themselves when the main one does.
        if self.isolated {
            std::mem::forget(self.servo.clone());
        }
    }
}

impl WebEngine for ServoEngine {
    fn tabs(&self) -> Vec<Tab> {
        self.tabs
            .iter()
            .map(|tab| Tab {
                id: tab.id,
                url: tab.displayed_url(),
                title: tab.webview.page_title(),
                loading: tab.is_loading(),
            })
            .collect()
    }

    fn active_tab(&self) -> TabId {
        self.active().id
    }

    fn open_tab(&mut self) {
        let delegate = Rc::new(Delegate::new(self.shared.clone()));
        let webview = WebViewBuilder::new(&self.servo, self.shared.rendering_context.clone())
            .hidpi_scale_factor(self.active().webview.hidpi_scale_factor())
            .user_content_manager(self.shared.page_scripts.clone())
            .delegate(delegate.clone())
            .build();
        self.insert_tab(webview, delegate, false);
    }

    fn select_tab(&mut self, id: TabId) {
        if let Some(index) = self.position(id)
            && index != self.active
        {
            self.activate(index);
        }
    }

    fn close_tab(&mut self, id: TabId) {
        if let Some(index) = self.position(id) {
            self.remove_tab(index);
        }
    }

    fn load_url(&mut self, url: &str) -> Result<(), EngineError> {
        let url = validate_url(url)?;
        self.leave_dialog();
        self.active().delegate.source.take();
        self.shared.note_action();
        let tab = &mut self.tabs[self.active];
        tab.crashed = None;
        tab.load(url);
        Ok(())
    }

    fn reload(&mut self) {
        let tab = &mut self.tabs[self.active];
        if let Some(url) = tab.crashed.take() {
            tab.load(url);
            return;
        }
        // The page being left must stay silent if it was waiting for an answer.
        if self.dialog().is_some() {
            self.leave_dialog();
        } else {
            self.active().delegate.allow_dialogs();
        }
        self.active().webview.reload();
    }

    fn go_back(&mut self) {
        self.leave_dialog();
        if self.active().webview.can_go_back() {
            self.active().webview.go_back(1);
        }
    }

    fn go_forward(&mut self) {
        self.leave_dialog();
        if self.active().webview.can_go_forward() {
            self.active().webview.go_forward(1);
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.active()
            .webview
            .resize(PhysicalSize::new(width, height));
    }

    fn set_scale_factor(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 {
            let mut factor = self.active().webview.hidpi_scale_factor();
            factor.0 = scale;
            self.active().webview.set_hidpi_scale_factor(factor);
        }
    }

    fn zoom(&self) -> f32 {
        self.active().webview.page_zoom()
    }

    fn set_zoom(&mut self, zoom: f32) {
        self.active().webview.set_page_zoom(zoom);
    }

    fn set_default_zoom(&mut self, zoom: f32) {
        self.default_zoom = zoom;
        for tab in &self.tabs {
            tab.webview.set_page_zoom(zoom);
        }
    }

    fn set_dark(&mut self, dark: bool) {
        self.theme = if dark {
            servo::Theme::Dark
        } else {
            servo::Theme::Light
        };
        for tab in &self.tabs {
            tab.webview.notify_theme_change(self.theme);
        }
    }

    fn clear_cache(&mut self) {
        self.servo.network_manager().clear_cache();
        let cache = self.http_cache.as_ref();
        if let Some(Err(error)) = cache.map(HttpCacheFiles::clear_next_time) {
            let message = format!("The cache was not fully cleared: {error}");
            self.request(EngineRequest::Report(message));
        }
    }

    fn can_keep_cookies(&self) -> bool {
        self.cookies.is_some()
    }

    fn keep_cookies(&mut self, keep: bool) -> Result<(), EngineError> {
        if self.cookies.is_none() {
            return Ok(());
        }
        let current = keep.then(|| self.lasting_cookies());
        let Some(file) = &mut self.cookies else {
            return Ok(());
        };
        let result = match current {
            Some(current) => file.save(current),
            None => file.remove(),
        };
        result.map_err(|error| EngineError::Backend(error.to_string()))
    }

    fn clear_cookies(&mut self) -> Result<(), EngineError> {
        self.servo.site_data_manager().clear_cookies(None);
        self.keep_cookies(false)
    }

    fn set_focused(&mut self, focused: bool) {
        self.active().webview.set_focused(focused);
    }

    fn send_input(&mut self, event: InputEvent) {
        if matches!(
            event,
            InputEvent::MouseButton { pressed: true, .. } | InputEvent::Key { pressed: true, .. }
        ) {
            self.shared.note_action();
        }
        if let InputEvent::MouseButton {
            button: MouseButton::Left,
            pressed,
            position,
        } = event
        {
            self.left_button_down = pressed;
            if pressed {
                self.last_press = Some(position);
            }
        }
        self.active()
            .webview
            .notify_input_event(to_servo_event(event));
    }

    fn poll_until(&mut self, deadline: Instant) {
        loop {
            self.poll();
            let now = Instant::now();
            if now >= deadline || self.active().delegate.new_frame_ready.get() {
                return;
            }
            self.wake.wait(deadline - now);
        }
    }

    fn set_waker(&mut self, waker: Waker) {
        let mut slot = self
            .wake
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *slot = Some(waker);
    }

    fn poll(&mut self) {
        self.wake.clear();
        self.servo.spin_event_loop();
        self.update_tabs();
        self.update_fetches();
        self.update_downloads();
        if let Some(finder) = &mut self.finder {
            finder.poll();
        }
        self.update_menu();
        self.update_dialog();
        self.reopen_select();
    }

    fn state(&self) -> PageState {
        PageState {
            url: self.active().displayed_url(),
            title: self.active().webview.page_title(),
            loading: self.active().is_loading(),
            can_go_back: self.active().webview.can_go_back(),
            can_go_forward: self.active().webview.can_go_forward(),
            crashed: self.active().crashed.is_some(),
            security: self
                .active()
                .webview
                .url()
                .map(|url| security_of(&url, &self.shared.bad_certificates.borrow()))
                .unwrap_or_default(),
        }
    }

    fn cursor(&self) -> Cursor {
        from_servo_cursor(self.active().webview.cursor())
    }

    fn select_menu(&self) -> Option<Rc<SelectMenu>> {
        let select = self.active().delegate.select.borrow();
        select.as_ref().map(|open| open.menu.clone())
    }

    fn close_select_menu(&mut self, chosen: Option<Vec<usize>>) {
        let select = self.active().delegate.select.take();
        if let Some(OpenSelect { mut element, .. }) = select {
            if let Some(chosen) = chosen {
                element.select(chosen);
            }
            element.submit();
        }
    }

    fn context_menu(&self) -> Option<Rc<ContextMenu>> {
        let menu = self.active().delegate.menu.borrow();
        menu.as_ref().and_then(|open| open.description.clone())
    }

    fn close_context_menu(&mut self, chosen: Option<ContextAction>) {
        let Some(open) = self.active().delegate.menu.take() else {
            return;
        };
        let Some(action) = chosen else {
            open.menu.dismiss();
            return;
        };
        if let Some(action) = to_servo_action(action) {
            // Some actions open a tab, which takes a recent action of the user.
            self.shared.note_action();
            open.menu.select(action);
            return;
        }
        let info = open.menu.element_info().clone();
        open.menu.dismiss();
        let selection = open.description.and_then(|menu| menu.selection.clone());
        self.run_action(action, info.link_url, info.image_url, selection.as_deref());
    }

    fn run_page_action(&mut self, action: ContextAction) {
        self.run_action(action, None, None, None);
    }

    fn take_request(&mut self) -> Option<EngineRequest> {
        self.shared.requests.borrow_mut().pop_front()
    }

    fn dialog(&self) -> Option<Rc<Dialog>> {
        let dialog = self.active().delegate.dialog.borrow();
        dialog.as_ref().map(|(_, description)| description.clone())
    }

    fn answer_dialog(&mut self, answer: DialogAnswer, block_next: bool) {
        let delegate = &self.active().delegate;
        delegate.dialogs_blocked.set(block_next);
        let dialog = delegate.dialog.take();
        match (dialog, answer) {
            (None, _) => {}
            (Some((SimpleDialog::Prompt(mut prompt), _)), DialogAnswer::Accepted(text)) => {
                prompt.set_current_value(&text);
                prompt.confirm();
            }
            (Some((SimpleDialog::Alert(alert), _)), _) => alert.confirm(),
            (Some((SimpleDialog::Confirm(confirm), _)), DialogAnswer::Accepted(_)) => {
                confirm.confirm();
            }
            (Some((SimpleDialog::Confirm(confirm), _)), DialogAnswer::Cancelled) => {
                confirm.dismiss();
            }
            (Some((SimpleDialog::Prompt(prompt), _)), DialogAnswer::Cancelled) => prompt.dismiss(),
        }
    }

    fn file_request(&self) -> Option<Rc<FileRequest>> {
        let picker = self.shared.file_picker.borrow();
        picker.as_ref().map(|(_, request)| request.clone())
    }

    fn answer_file_request(&mut self, files: Option<Vec<PathBuf>>) {
        let Some((mut picker, _)) = self.shared.file_picker.take() else {
            return;
        };
        match files {
            Some(files) => {
                picker.select(&files);
                picker.submit();
            }
            None => picker.dismiss(),
        }
    }

    fn find(&mut self, text: &str, step: FindStep) {
        let webview = self.active().webview.clone();
        let finder = match self.finder.take() {
            Some(finder) if finder.webview.id() == webview.id() => finder,
            _ => Finder::new(webview),
        };
        self.finder.insert(finder).find(text, step);
    }

    fn find_result(&self) -> Option<FindResult> {
        self.finder.as_ref().and_then(Finder::result)
    }

    fn stop_finding(&mut self) {
        self.finder = None;
    }

    fn is_fullscreen(&self) -> bool {
        self.active().delegate.fullscreen.get()
    }

    fn exit_fullscreen(&mut self) {
        let tab = self.active();
        if tab.delegate.fullscreen.replace(false) {
            tab.webview.exit_fullscreen();
        }
    }

    fn request_frame(&mut self) {
        if !self.active().delegate.new_frame_ready.replace(false) {
            return;
        }
        self.active().webview.paint();
        // Read the pixels straight from the rendering context. `WebView::take_screenshot`
        // would wait until the page is fully settled (images, fonts, no pending reflow),
        // which delays or even prevents display of complex pages.
        let size = self.shared.rendering_context.size();
        let rect =
            DeviceIntRect::from_size(DeviceIntSize::new(size.width as i32, size.height as i32));
        if let Some(image) = self.shared.rendering_context.read_to_image(rect) {
            self.frame = Some(Frame {
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw(),
            });
        }
    }

    fn take_frame(&mut self) -> Option<Frame> {
        self.frame.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_can_only_navigate_to_web_urls() {
        for url in [
            "https://example.com/",
            "http://example.com/a#b",
            "about:blank",
            "about:blank#top",
            "about:srcdoc",
        ] {
            assert!(is_navigation_allowed(url), "{url}");
        }
        for url in [
            "file:///etc/passwd",
            "data:text/html,hi",
            "javascript:alert(1)",
            "about:config",
            "ftp://example.com/",
        ] {
            assert!(!is_navigation_allowed(url), "{url}");
        }
    }

    #[test]
    fn security_depends_on_the_scheme_the_host_and_the_certificate() {
        let bad = HashSet::from(["https://expired.example".to_owned()]);
        for (url, expected) in [
            ("https://example.com/", Security::Encrypted),
            ("https://expired.example/page", Security::InvalidCertificate),
            ("https://expired.example:8443/", Security::Encrypted),
            ("http://example.com/", Security::NotEncrypted),
            ("http://localhost.example.com/", Security::NotEncrypted),
            ("http://localhost:8080/", Security::Local),
            ("http://127.0.0.1/", Security::Local),
            ("http://[::1]/", Security::Local),
            ("about:blank", Security::Local),
        ] {
            let parsed = Url::parse(url).expect("url");
            assert_eq!(security_of(&parsed, &bad), expected, "{url}");
        }
    }

    #[test]
    fn function_keys_are_translated() {
        assert_eq!(
            to_servo_key(Key::Function(5)),
            servo::Key::Named(NamedKey::F5)
        );
        assert_eq!(
            to_servo_key(Key::Function(200)),
            servo::Key::Named(NamedKey::Unidentified)
        );
    }
}
