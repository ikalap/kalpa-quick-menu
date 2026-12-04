//! The launcher window: hotkey lifecycle, event translation, and rendering.
//!
//! All navigation and launch decisions live in [`MenuState`]; this module only
//! turns keystrokes, hovers and clicks into [`Event`]s, renders the state, and
//! executes the returned [`Effect`].

use std::ops::Range;
use std::sync::Arc;

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle,
    InteractiveElement, IntoElement, ParentElement, Render, ScrollStrategy,
    StatefulInteractiveElement, Styled, Subscription, UniformListScrollHandle, Window,
    WindowBounds, WindowKind, WindowOptions, div, px, size, uniform_list,
};

use kalpa_quick_menu::core::app_index::AppEntry;
use kalpa_quick_menu::core::menu::{Effect, Event, MenuState, Mode};
use kalpa_quick_menu::core::shortcuts::ReferenceSection;
use kalpa_quick_menu::core::visibility::{LauncherVisibility, VisibilityAction};
use kalpa_quick_menu::platform::{hotkey::HotkeyMessage, launch};

const LAUNCHER_WIDTH: f32 = 680.;
const LAUNCHER_HEIGHT: f32 = 420.;
const ROW_HEIGHT: f32 = 36.;
const REFERENCE_WIDTH: f32 = 520.;
const REFERENCE_HEIGHT: f32 = 560.;
const REFERENCE_ROW_HEIGHT: f32 = 30.;

/// Owns the launcher window and decides whether a hotkey press opens or closes
/// it. The window itself is destroyed on close, so every activation starts from
/// a clean view.
pub struct LauncherController {
    visibility: LauncherVisibility,
    apps: Arc<[AppEntry]>,
    window: Option<AnyWindowHandle>,
}

impl LauncherController {
    fn new(_cx: &mut Context<Self>, apps: Arc<[AppEntry]>) -> Self {
        Self {
            visibility: LauncherVisibility::new(),
            apps,
            window: None,
        }
    }

    fn handle_hotkey(&mut self, cx: &mut Context<Self>) {
        // The window can be destroyed without our listener running (for
        // example if the platform drops it while closing). Reconcile with the
        // handle we actually hold before toggling: a stale "open" flag would
        // otherwise make this press try to close a window that is gone, so the
        // next press after Alt+F4 would appear to do nothing.
        let window_alive = self
            .window
            .is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok());
        if !window_alive && self.window.take().is_some() {
            log::warn!(
                "launcher window disappeared without a close notification; resetting for the next summon"
            );
        }

        let was_open = self.visibility.is_open();
        let action = self.visibility.on_hotkey_with_window(window_alive);
        log::debug!(
            "hotkey toggled launcher (was_open={was_open}, window_alive={window_alive}, action={action:?})"
        );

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
        let apps = self.apps.clone();
        match gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| LauncherView::new(window, cx, controller.clone(), apps.clone()))
        }) {
            Ok((handle, _view)) => {
                self.window = Some(handle);
                if handle
                    .update(cx, |_, window, _| window.activate_window())
                    .is_err()
                {
                    // The handle is already dead; drop it and reset the toggle
                    // so the next hotkey press opens a fresh window.
                    log::warn!("launcher window vanished immediately after creation");
                    self.window = None;
                    self.visibility.on_window_closed();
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
    menu: MenuState,
    scroll_handle: UniformListScrollHandle,
    _activation_subscription: Subscription,
    _keystroke_subscription: Subscription,
    _query_subscription: Subscription,
    /// Only close on deactivation after the window has actually been active,
    /// so a window that is still coming up cannot close itself immediately.
    was_active: bool,
}

impl LauncherView {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        controller: Entity<LauncherController>,
        apps: Arc<[AppEntry]>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用"));
        query.update(cx, |state, cx| state.focus(window, cx));

        // The input owns the arrow keys through its own key bindings, so a
        // root `on_key_down` never sees them. Interceptors run first and can
        // consume the launcher's navigation keys without affecting typing.
        let weak_view = cx.entity().downgrade();
        let keystroke_subscription = cx.intercept_keystrokes(move |event, window, cx| {
            let menu_event = match event.keystroke.key.as_str() {
                "up" => Event::Move(-1),
                "down" => Event::Move(1),
                "enter" => Event::Confirm,
                "escape" => Event::Cancel,
                _ => return,
            };
            cx.stop_propagation();
            if let Some(view) = weak_view.upgrade() {
                view.update(cx, |view, cx| view.dispatch(menu_event, window, cx));
            }
        });

        // Typing, deleting, or clearing the field drives the search state.
        let query_subscription = cx.subscribe_in(
            &query,
            window,
            |view, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = input.read(cx).value().to_string();
                    view.dispatch(Event::QueryChanged(query), window, cx);
                }
            },
        );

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

        // Alt+F4 and other system close paths destroy the window without going
        // through `close`. Reset the controller before the window is gone so
        // the tracked visibility can never outlive it.
        let close_controller = controller.clone();
        window.on_window_should_close(&*cx, move |_window, cx| {
            close_controller.update(cx, |controller, cx| controller.on_window_closed(cx));
            true
        });

        Self {
            query,
            controller,
            menu: MenuState::new(apps),
            scroll_handle: UniformListScrollHandle::new(),
            _activation_subscription: activation,
            _keystroke_subscription: keystroke_subscription,
            _query_subscription: query_subscription,
            was_active,
        }
    }

    fn dispatch(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        let was_search = self.menu.mode() == Mode::Search;
        let is_cancel = matches!(&event, Event::Cancel);
        let query_changed = matches!(&event, Event::QueryChanged(_));
        let previous_mode = self.menu.mode();
        let previous_selected = self.menu.selected();

        let effect = self.menu.apply(event);

        // The input field owns the query; the state machine never keeps a
        // second copy. Esc from search returns to the root menu, so the field
        // is cleared here to match. Typing works in the other direction: every
        // `InputEvent::Change` carries the text into `Event::QueryChanged`.
        if was_search && is_cancel && self.menu.mode() == Mode::Root {
            self.query
                .update(cx, |state, cx| state.set_value(String::new(), window, cx));
        }

        let changed = query_changed
            || previous_mode != self.menu.mode()
            || previous_selected != self.menu.selected();
        if changed {
            if matches!(self.menu.mode(), Mode::AllApps | Mode::Search) {
                self.scroll_handle
                    .scroll_to_item(self.menu.selected(), ScrollStrategy::Nearest);
            }
            cx.notify();
        }

        match effect {
            Effect::None => {}
            Effect::Launch(entry) => match launch::launch(&entry) {
                Ok(()) => self.close(window, cx),
                Err(error) => {
                    // Keep the launcher usable so the user can pick another
                    // entry; the failure is only recorded.
                    log::error!("failed to launch {}: {error}", entry.display_name);
                    cx.notify();
                }
            },
            Effect::Close => self.close(window, cx),
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.on_window_closed(cx));
        window.remove_window();
    }

    fn render_root(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .id("root-app-entry")
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(12.))
            .rounded(px(6.))
            .bg(gpui_kit::rgb(0xeef3fb))
            .text_size(px(14.))
            .text_color(gpui_kit::rgb(0x1f2937))
            .child("应用")
            .on_click(move |_, window, cx| {
                view.update(cx, |this, cx| this.dispatch(Event::Click(0), window, cx));
            })
    }

    fn render_apps(
        &self,
        cx: &mut Context<Self>,
        list_id: &'static str,
        empty_text: &'static str,
    ) -> AnyElement {
        if self.menu.row_count() == 0 {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(13.))
                .text_color(gpui_kit::rgb(0x6b7280))
                .child(empty_text)
                .into_any_element();
        }

        let view = cx.entity();
        uniform_list(
            list_id,
            self.menu.row_count(),
            cx.processor(move |this, range: Range<usize>, _window, _cx| {
                range
                    .map(|index| {
                        let selected = this.menu.selected() == index;
                        let name = this
                            .menu
                            .visible_app(index)
                            .expect("visible row has an application")
                            .display_name
                            .clone();
                        let hover_view = view.clone();
                        let click_view = view.clone();
                        div()
                            .id(("app-entry", index))
                            .flex()
                            .items_center()
                            .h(px(ROW_HEIGHT))
                            .px(px(12.))
                            .rounded(px(6.))
                            .when(selected, |row| row.bg(gpui_kit::rgb(0xeef3fb)))
                            .text_size(px(14.))
                            .text_color(gpui_kit::rgb(0x1f2937))
                            .child(name)
                            .on_hover(move |hovered, window, cx| {
                                if *hovered {
                                    hover_view.update(cx, |this, cx| {
                                        this.dispatch(Event::HoverSelect(index), window, cx)
                                    });
                                }
                            })
                            .on_click(move |_, window, cx| {
                                click_view.update(cx, |this, cx| {
                                    this.dispatch(Event::Click(index), window, cx)
                                });
                            })
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll_handle)
        .h_full()
        .w_full()
        .into_any_element()
    }
}

impl Render for LauncherView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.menu.mode() {
            Mode::Root => self.render_root(cx).into_any_element(),
            Mode::AllApps => self.render_apps(cx, "all-apps", "没有找到可启动的应用"),
            Mode::Search => self.render_apps(cx, "search-results", "没有匹配的应用"),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(gpui_kit::white())
            .p(px(16.))
            .child(Input::new(&self.query).cleanable(true))
            .child(div().flex_1().min_h(px(0.)).mt(px(8.)).child(body))
    }
}

/// Owns the read-only reference panel window and decides whether an `Alt+K`
/// press opens or closes it.
///
/// The panel is deliberately independent of [`LauncherController`]: it has its
/// own visibility state, window handle, and lifecycle, so opening or closing
/// one never changes the other.
pub struct ReferenceController {
    visibility: LauncherVisibility,
    sections: Arc<[ReferenceSection]>,
    window: Option<AnyWindowHandle>,
}

impl ReferenceController {
    fn new(_cx: &mut Context<Self>, sections: Arc<[ReferenceSection]>) -> Self {
        Self {
            visibility: LauncherVisibility::new(),
            sections,
            window: None,
        }
    }

    /// Replace the panel content after a configuration reload. An open panel
    /// observes this entity, so it repaints with the new sections immediately.
    fn set_sections(&mut self, sections: Vec<ReferenceSection>, cx: &mut Context<Self>) {
        self.sections = Arc::from(sections.into_boxed_slice());
        cx.notify();
    }

    fn handle_hotkey(&mut self, cx: &mut Context<Self>) {
        // Same reconciliation as the launcher: the platform can destroy the
        // window without notifying this controller, so trust the live handle
        // rather than a possibly stale "open" flag.
        let window_alive = self
            .window
            .is_some_and(|handle| handle.update(cx, |_, _, _| ()).is_ok());
        if !window_alive && self.window.take().is_some() {
            log::warn!(
                "reference panel window disappeared without a close notification; resetting for the next summon"
            );
        }

        let action = self.visibility.on_hotkey_with_window(window_alive);
        match action {
            VisibilityAction::Open => self.open(cx),
            VisibilityAction::Close => self.close(cx),
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let display_id = kalpa_quick_menu::platform::display::display_under_cursor(cx);
        let bounds = WindowBounds::centered(
            display_id,
            size(px(REFERENCE_WIDTH), px(REFERENCE_HEIGHT)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(bounds),
            // Same frameless, topmost pop-up treatment as the launcher, but a
            // separate window with read-only content.
            titlebar: None,
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            ..WindowOptions::default()
        };

        let controller = cx.entity();
        let sections = self.sections.clone();
        match gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| ReferenceView::new(window, cx, controller.clone(), sections.clone()))
        }) {
            Ok((handle, _view)) => {
                self.window = Some(handle);
                if handle
                    .update(cx, |_, window, _| window.activate_window())
                    .is_err()
                {
                    log::warn!("reference panel window vanished immediately after creation");
                    self.window = None;
                    self.visibility.on_window_closed();
                }
            }
            Err(error) => {
                log::error!("failed to open the reference panel window: {error:#}");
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
            log::debug!("reference panel window was already closed");
        }
    }

    fn on_window_closed(&mut self, _cx: &mut Context<Self>) {
        self.visibility.on_window_closed();
        self.window = None;
    }
}

struct ReferenceView {
    focus: FocusHandle,
    controller: Entity<ReferenceController>,
    sections: Arc<[ReferenceSection]>,
    _activation_subscription: Subscription,
    _sections_subscription: Subscription,
    /// Close on deactivation only after the window has been active at least
    /// once, so it cannot dismiss itself while it is still coming up.
    was_active: bool,
}

impl ReferenceView {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        controller: Entity<ReferenceController>,
        sections: Arc<[ReferenceSection]>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        let was_active = window.is_window_active();
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                this.was_active = true;
                // The panel has no input field; the root element owns keyboard
                // focus so Esc reaches its handler.
                this.focus.focus(window, cx);
            } else if this.was_active {
                this.close(window, cx);
            }
        });

        let close_controller = controller.clone();
        window.on_window_should_close(&*cx, move |_window, cx| {
            close_controller.update(cx, |controller, cx| controller.on_window_closed(cx));
            true
        });

        // A hot reload can land while the panel is open; repaint from the
        // controller's latest sections instead of the snapshot taken at open.
        let sections_subscription = cx.observe(&controller, |this, controller, cx| {
            this.sections = controller.read(cx).sections.clone();
            cx.notify();
        });

        Self {
            focus,
            controller,
            sections,
            _activation_subscription: activation,
            _sections_subscription: sections_subscription,
            was_active,
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.controller
            .update(cx, |controller, cx| controller.on_window_closed(cx));
        window.remove_window();
    }

    fn render_sections(&self) -> Vec<AnyElement> {
        let mut children = Vec::new();
        for (section_index, section) in self.sections.iter().enumerate() {
            if let Some(title) = &section.title {
                children.push(
                    div()
                        .mt(px(if section_index == 0 { 0. } else { 16. }))
                        .mb(px(4.))
                        .text_size(px(12.))
                        .text_color(gpui_kit::rgb(0x6b7280))
                        .child(title.clone())
                        .into_any_element(),
                );
            }

            for row in &section.rows {
                children.push(
                    div()
                        .flex()
                        .items_center()
                        .h(px(REFERENCE_ROW_HEIGHT))
                        .child(
                            div()
                                .flex_none()
                                .w(px(170.))
                                .text_size(px(13.))
                                .text_color(gpui_kit::rgb(0x2563eb))
                                .child(row.hotkey.to_string()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(13.))
                                .text_color(gpui_kit::rgb(0x1f2937))
                                .whitespace_nowrap()
                                .child(row.description.clone()),
                        )
                        .into_any_element(),
                );
            }
        }
        children
    }
}

impl Render for ReferenceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        div()
            .id("reference-panel")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .bg(gpui_kit::white())
            .p(px(20.))
            .on_key_down(move |event, window, cx| {
                if event.keystroke.key == "escape" {
                    view.update(cx, |this, cx| this.close(window, cx));
                }
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(16.))
                            .text_color(gpui_kit::rgb(0x111827))
                            .child("速查面板"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(gpui_kit::rgb(0x9ca3af))
                            .child("Esc 关闭"),
                    ),
            )
            .child(
                div()
                    .id("reference-sections")
                    .flex_1()
                    .min_h(px(0.))
                    .mt(px(12.))
                    .overflow_y_scroll()
                    .children(self.render_sections()),
            )
    }
}

/// Start listening for hotkey messages on the gpui foreground executor.
pub fn install(
    cx: &mut App,
    mut hotkeys: UnboundedReceiver<HotkeyMessage>,
    apps: Vec<AppEntry>,
    reference_sections: Vec<ReferenceSection>,
) {
    let controller = cx.new(|cx| LauncherController::new(cx, Arc::from(apps)));
    let reference_controller =
        cx.new(|cx| ReferenceController::new(cx, Arc::from(reference_sections.into_boxed_slice())));

    cx.spawn(async move |cx| {
        while let Some(message) = hotkeys.next().await {
            cx.update(|cx| match message {
                HotkeyMessage::Toggle => {
                    controller.update(cx, |controller, cx| controller.handle_hotkey(cx));
                }
                HotkeyMessage::ToggleReference => {
                    reference_controller.update(cx, |controller, cx| controller.handle_hotkey(cx));
                }
                HotkeyMessage::Reloaded(sections) => {
                    reference_controller
                        .update(cx, |controller, cx| controller.set_sections(sections, cx));
                }
                HotkeyMessage::Run(action) => {
                    if let Err(error) = launch::run(&action) {
                        log::error!("shortcut {} failed: {error}", action.hotkey);
                    }
                }
            });
        }
    })
    .detach();
}
