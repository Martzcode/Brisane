//! Servo implementation of [`WebEngine`]. This is the only place that uses Servo types.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    Code, DeviceIntRect, DeviceIntSize, DevicePoint, EmbedderControl, EmbedderControlId, KeyState,
    KeyboardEvent, LoadStatus, Location, MouseButtonAction, MouseButtonEvent,
    MouseLeftViewportEvent, MouseMoveEvent, NamedKey, NavigationRequest, RenderingContext,
    SelectElement, SelectElementOption, SelectElementOptionOrOptgroup, Servo, ServoBuilder,
    SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta,
    WheelEvent, WheelMode,
};

use super::{
    Cursor, EngineError, Frame, InputEvent, Key, Modifiers, MouseButton, PageState, Point,
    SelectItem, SelectMenu, SelectOption, WebEngine, validate_url,
};

const INITIAL_SIZE: PhysicalSize<u32> = PhysicalSize::new(1280, 800);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Delegate {
    new_frame_ready: Cell<bool>,
    select: RefCell<Option<(SelectElement, Rc<SelectMenu>)>>,
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.new_frame_ready.set(true);
    }

    /// Only drop-down lists are supported. Dropping any other control makes Servo carry on as if
    /// the user had dismissed it.
    fn show_embedder_control(&self, _webview: WebView, control: EmbedderControl) {
        if let EmbedderControl::SelectElement(element) = control {
            let menu = Rc::new(to_select_menu(&element));
            self.select.replace(Some((element, menu)));
        }
    }

    fn hide_embedder_control(&self, _webview: WebView, id: EmbedderControlId) {
        let is_shown = matches!(&*self.select.borrow(), Some((element, _)) if element.id() == id);
        if is_shown {
            self.select.take();
        }
    }

    /// Servo allows every navigation by default. Links and scripts are untrusted, so they get
    /// the same restrictions as the address bar. This also covers iframes.
    fn request_navigation(&self, _webview: WebView, request: NavigationRequest) {
        if is_navigation_allowed(request.url.as_str()) {
            request.allow();
        } else {
            request.deny();
        }
    }
}

fn is_navigation_allowed(url: &str) -> bool {
    // Blank and inline (`srcdoc`) documents carry no external content of their own.
    let without_fragment = url.split('#').next().unwrap_or_default();
    matches!(without_fragment, "about:blank" | "about:srcdoc") || validate_url(url).is_ok()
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

/// [`WebEngine`] backed by Servo, rendering offscreen with the software renderer.
pub struct ServoEngine {
    servo: Servo,
    webview: WebView,
    delegate: Rc<Delegate>,
    rendering_context: Rc<SoftwareRenderingContext>,
    frame: Option<Frame>,
}

impl ServoEngine {
    pub fn new() -> Result<Self, EngineError> {
        // Installing the provider fails if one is already installed, which is fine.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let rendering_context = Rc::new(
            SoftwareRenderingContext::new(INITIAL_SIZE)
                .map_err(|e| EngineError::Backend(format!("{e:?}")))?,
        );
        rendering_context
            .make_current()
            .map_err(|e| EngineError::Backend(format!("{e:?}")))?;

        let servo = ServoBuilder::default().build();
        let delegate = Rc::new(Delegate::default());
        let webview = WebViewBuilder::new(&servo, rendering_context.clone())
            .delegate(delegate.clone())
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
            webview,
            delegate,
            rendering_context,
            frame: None,
        })
    }
}

impl WebEngine for ServoEngine {
    fn load_url(&mut self, url: &str) -> Result<(), EngineError> {
        self.webview.load(validate_url(url)?);
        Ok(())
    }

    fn reload(&mut self) {
        self.webview.reload();
    }

    fn go_back(&mut self) {
        if self.webview.can_go_back() {
            self.webview.go_back(1);
        }
    }

    fn go_forward(&mut self) {
        if self.webview.can_go_forward() {
            self.webview.go_forward(1);
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.webview.resize(PhysicalSize::new(width, height));
    }

    fn set_scale_factor(&mut self, scale: f32) {
        if scale.is_finite() && scale > 0.0 {
            let mut factor = self.webview.hidpi_scale_factor();
            factor.0 = scale;
            self.webview.set_hidpi_scale_factor(factor);
        }
    }

    fn set_focused(&mut self, focused: bool) {
        self.webview.set_focused(focused);
    }

    fn send_input(&mut self, event: InputEvent) {
        self.webview.notify_input_event(to_servo_event(event));
    }

    fn poll(&mut self) {
        self.servo.spin_event_loop();
    }

    fn state(&self) -> PageState {
        PageState {
            url: self.webview.url().map(|u| u.to_string()),
            title: self.webview.page_title(),
            loading: !matches!(
                self.webview.load_status(),
                LoadStatus::Complete | LoadStatus::Stopped
            ),
            can_go_back: self.webview.can_go_back(),
            can_go_forward: self.webview.can_go_forward(),
        }
    }

    fn cursor(&self) -> Cursor {
        from_servo_cursor(self.webview.cursor())
    }

    fn select_menu(&self) -> Option<Rc<SelectMenu>> {
        let select = self.delegate.select.borrow();
        select.as_ref().map(|(_, menu)| menu.clone())
    }

    fn close_select_menu(&mut self, chosen: Option<Vec<usize>>) {
        let select = self.delegate.select.take();
        if let Some((mut element, _)) = select {
            if let Some(chosen) = chosen {
                element.select(chosen);
            }
            element.submit();
        }
    }

    fn request_frame(&mut self) {
        if !self.delegate.new_frame_ready.replace(false) {
            return;
        }
        self.webview.paint();
        // Read the pixels straight from the rendering context. `WebView::take_screenshot`
        // would wait until the page is fully settled (images, fonts, no pending reflow),
        // which delays or even prevents display of complex pages.
        let size = self.rendering_context.size();
        let rect =
            DeviceIntRect::from_size(DeviceIntSize::new(size.width as i32, size.height as i32));
        if let Some(image) = self.rendering_context.read_to_image(rect) {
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
