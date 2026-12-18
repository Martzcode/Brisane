//! Servo implementation of [`WebEngine`]. This is the only place that uses Servo types.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    DeviceIntRect, DeviceIntSize, LoadStatus, RenderingContext, Servo, ServoBuilder,
    SoftwareRenderingContext, WebView, WebViewBuilder, WebViewDelegate,
};

use super::{EngineError, Frame, PageState, WebEngine, validate_url};

const INITIAL_SIZE: PhysicalSize<u32> = PhysicalSize::new(1280, 800);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Delegate {
    new_frame_ready: Cell<bool>,
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, _webview: WebView) {
        self.new_frame_ready.set(true);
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
