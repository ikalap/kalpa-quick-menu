//! The launcher window and its hotkey-driven lifecycle.

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, Styled, Subscription, Window, WindowBounds, WindowKind,
    WindowOptions, div, px, size,
};

use kalpa_quick_menu::core::visibility::{LauncherVisibility, VisibilityAction};
use kalpa_quick_menu::platform::hotkey::HotkeyMessage;

const LAUNCHER_WIDTH: f32 = 680.;
const LAUNCHER_HEIGHT: f32 = 420.;

/// Owns the launcher window and decides whether a hotkey press opens or closes
/// it. The window itself is destroyed on close, so every activation starts from
/// a clean view.
pub struct LauncherController {
    visibility: LauncherVisibility,
    window: Option<AnyWindowHandle>,
}

impl LauncherController {
    fn new(_cx: &mut Context<Self>) -> Self {
        Self {
            visibility: LauncherVisibility::new(),
            window: None,
        }
    }

    fn handle_hotkey(&mut self, cx: &mut Context<Self>) {
        let was_open = self.visibility.is_open();
        let action = self.visibility.on_hotkey();
        log::debug!("hotkey toggled launcher (was_open={was_open}, action={action:?})");

        match action {
            VisibilityAction::Open => self.open(cx),
            VisibilityAction::Close => self.close(cx),
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let display_id = kalpa_quick_menu::platform::display::display_under_cursor(cx);
        let bounds = WindowBounds::centered(
            display_id,
            size(px(LAUNCHER_WIDTH), px(LAUNCHER_HEIGHT)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(bounds),
            // No titlebar and a pop-up kind: gpui maps this to a frameless,
            // topmost, tool-window HWND, which stays out of the taskbar and
            // Alt+Tab.
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            ..WindowOptions::default()
        };

        let controller = cx.entity();
        match gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| LauncherView::new(window, cx, controller.clone()))
        }) {
            Ok((handle, _view)) => {
                self.window = Some(handle);
                if handle
                    .update(cx, |_, window, _| window.activate_window())
                    .is_err()
                {
                    log::warn!("launcher window vanished immediately after creation");
                }
            }
            Err(error) => {
                log::error!("failed to open the launcher window: {error:#}");
                self.visibility.on_window_closed();
            }
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.visibility.on_window_closed();
        if let Some(handle) = self.window.take()
            && handle
                .update(cx, |_, window, _| window.remove_window())
                .is_err()
        {
            log::debug!("launcher window was already closed");
        }
    }

    fn on_window_closed(&mut self, _cx: &mut Context<Self>) {
        self.visibility.on_window_closed();
        self.window = None;
    }
}

struct LauncherView {
    query: Entity<InputState>,
    controller: Entity<LauncherController>,
    _activation_subscription: Subscription,
    /// Only close on deactivation after the window has actually been active,
    /// so a window that is still coming up cannot close itself immediately.
    was_active: bool,
}

impl LauncherView {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        controller: Entity<LauncherController>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用"));
        query.update(cx, |state, cx| state.focus(window, cx));

        let was_active = window.is_window_active();
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.was_active = true;
                // Activation can land after construction; make sure the
                // search field owns keyboard focus.
                this.query.update(cx, |state, cx| state.focus(window, cx));
            } else if this.was_active {
                this.close(window, cx);
            }
        });

        Self {
            query,
            controller,
            _activation_subscription: activation,
            was_active,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.on_window_closed(cx));
        window.remove_window();
    }
}

impl Render for LauncherView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(gpui_kit::white())
            .p(px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(Input::new(&self.query).cleanable(true))
    }
}

/// Start listening for hotkey messages on the gpui foreground executor.
pub fn install(cx: &mut App, mut hotkeys: UnboundedReceiver<HotkeyMessage>) {
    let controller = cx.new(LauncherController::new);

    cx.spawn(async move |cx| {
        while let Some(message) = hotkeys.next().await {
            let HotkeyMessage::Toggle = message;
            let _ = cx.update(|cx| {
                controller.update(cx, |controller, cx| controller.handle_hotkey(cx));
            });
        }
    })
    .detach();
}
