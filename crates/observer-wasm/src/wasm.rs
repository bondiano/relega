//! Thin `wasm-bindgen` + `ratzilla 0.3` browser mount for `relega-observer`.
//!
//! `wasm_bindgen` procedural macros expand with FFI `unsafe` code; we isolate
//! that strictly to this module while `world`, `scenarios`, and `evaluator`
//! enforce `#![forbid(unsafe_code)]`.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use ratatui::style::Color;
use ratatui::{Frame, Terminal};
use ratzilla::backend::canvas::CanvasBackendOptions;
use ratzilla::event as rz;
use ratzilla::{CanvasBackend, WebRenderer as _};
use relega_observer::event::{
    InputEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use relega_observer::input;
use relega_observer::model::Model;
use relega_observer::motion::Motion;
use relega_observer::mouse::MouseMap;
use relega_observer::update::update;
use relega_observer::view;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast as _, JsValue};
use web_sys::{WheelEvent, window};

use crate::evaluator;
use crate::world::SimWorld;

struct BrowserApp {
    world: SimWorld,
    model: Model,
    motion: Motion,
    mouse: MouseMap,
    last_frame_ms: f64,
    last_tick_ms: f64,
}

impl BrowserApp {
    fn new(case_id: &str) -> Self {
        let (mut world, mut model) = SimWorld::for_case(case_id);
        world.initial_sync(&mut model);
        let motion = Motion::new(model.motion_enabled);
        let now = perf_now_ms();
        Self {
            world,
            model,
            motion,
            mouse: MouseMap::default(),
            last_frame_ms: now,
            last_tick_ms: now,
        }
    }

    fn reload(&mut self, case_id: &str) {
        let color = self.model.color_enabled;
        let motion_on = self.model.motion_enabled;
        let (mut world, mut model) = SimWorld::for_case(case_id);
        model.color_enabled = color;
        model.motion_enabled = color && motion_on;
        world.initial_sync(&mut model);
        self.world = world;
        self.model = model;
        self.motion = Motion::new(self.model.motion_enabled);
        self.mouse = MouseMap::default();
        self.last_tick_ms = perf_now_ms();
    }

    fn handle_input(&mut self, ev: InputEvent) {
        if let Some(msg) = input::message(&ev, &self.model, &self.mouse) {
            self.motion.before(&self.model);
            let cmds = update(&mut self.model, msg);
            self.world.execute_commands(&mut self.model, cmds);
            self.world.observe_model(&self.model);
        }
    }

    fn draw_frame(&mut self, frame: &mut Frame<'_>) {
        let now = perf_now_ms();
        let elapsed_ms = (now - self.last_frame_ms).clamp(0.0, 250.0);
        self.last_frame_ms = now;

        if now - self.last_tick_ms >= 450.0 {
            self.last_tick_ms = now;
            self.motion.before(&self.model);
            self.world.tick(&mut self.model);
            self.world.observe_model(&self.model);
        }

        self.motion.sync_enabled(self.model.motion_enabled);
        let drawn = view::draw(frame, &mut self.model);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "elapsed_ms is clamped to [0.0, 250.0]"
        )]
        let elapsed = Duration::from_millis(elapsed_ms as u64);
        self.motion
            .render(frame, &self.model, &drawn.areas, elapsed);
        self.mouse = drawn.mouse;
    }
}

type WheelClosureSlot = RefCell<Option<Closure<dyn FnMut(WheelEvent)>>>;

thread_local! {
    static APP: RefCell<Option<Rc<RefCell<BrowserApp>>>> = const { RefCell::new(None) };
    static WHEEL_CLOSURE: WheelClosureSlot = const { RefCell::new(None) };
}

fn perf_now_ms() -> f64 {
    window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

fn with_app<R>(f: impl FnOnce(&mut BrowserApp) -> R) -> Option<R> {
    APP.with(|cell| {
        let rc = cell.borrow().as_ref().cloned()?;
        let mut guard = rc.borrow_mut();
        Some(f(&mut guard))
    })
}

/// Mount the live `relega-observer` `ratzilla` Canvas inside `container_id`.
#[wasm_bindgen]
pub fn mount_observer(
    container_id: &str,
    case_id: &str,
    width: u32,
    height: u32,
) -> Result<(), JsValue> {
    let app = Rc::new(RefCell::new(BrowserApp::new(case_id)));
    APP.with(|cell| {
        *cell.borrow_mut() = Some(Rc::clone(&app));
    });

    let options = CanvasBackendOptions::new()
        .grid_id(container_id)
        .size((width.max(360), height.max(360)));
    let mut backend =
        CanvasBackend::new_with_options(options).map_err(|e| JsValue::from_str(&e.to_string()))?;
    backend.set_background_color(Color::Rgb(16, 20, 29));

    let mut terminal = Terminal::new(backend).map_err(|e| JsValue::from_str(&e.to_string()))?;

    let app_keys = Rc::clone(&app);
    terminal
        .on_key_event(move |ev| {
            if let Some(key) = convert_key(&ev) {
                app_keys.borrow_mut().handle_input(InputEvent::Key(key));
            }
        })
        .map_err(|e| JsValue::from_str(&e.to_string()))?;

    let app_mouse = Rc::clone(&app);
    terminal
        .on_mouse_event(move |ev| {
            if let Some(mouse) = convert_mouse(&ev) {
                app_mouse
                    .borrow_mut()
                    .handle_input(InputEvent::Mouse(mouse));
            }
        })
        .map_err(|e| JsValue::from_str(&e.to_string()))?;

    // Forward mouse wheel scroll events onto the container element into `MouseMap`.
    if let Some(el) = window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(container_id))
    {
        let app_wheel = Rc::clone(&app);
        let el_rect = el.clone();
        let closure = Closure::<dyn FnMut(WheelEvent)>::new(move |ev: WheelEvent| {
            ev.prevent_default();
            let rect = el_rect.get_bounding_client_rect();
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped non-negative pixel coordinate divided by cell dimensions fits in u16"
            )]
            let col = ((f64::from(ev.client_x()) - rect.left() - 5.0).max(0.0) / 10.0) as u16;
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped non-negative pixel coordinate divided by cell dimensions fits in u16"
            )]
            let row = ((f64::from(ev.client_y()) - rect.top() - 5.0).max(0.0) / 19.0) as u16;
            let kind = if ev.delta_y() >= 0.0 {
                MouseEventKind::ScrollDown
            } else {
                MouseEventKind::ScrollUp
            };
            app_wheel
                .borrow_mut()
                .handle_input(InputEvent::Mouse(MouseEvent {
                    kind,
                    column: col,
                    row,
                    modifiers: KeyModifiers::NONE,
                }));
        });
        let _ = el.add_event_listener_with_callback("wheel", closure.as_ref().unchecked_ref());
        WHEEL_CLOSURE.with(|slot| {
            *slot.borrow_mut() = Some(closure);
        });
    }

    let app_draw = Rc::clone(&app);
    terminal.draw_web(move |frame| {
        app_draw.borrow_mut().draw_frame(frame);
    });

    Ok(())
}

/// Switch the running browser observer to another incident case or `"sandbox"`.
#[wasm_bindgen]
pub fn observer_load_case(case_id: &str) -> Result<(), JsValue> {
    with_app(|app| app.reload(case_id)).ok_or_else(|| JsValue::from_str("observer not mounted"))
}

/// Reset the active incident case back to its initial fault state.
#[wasm_bindgen]
pub fn observer_reset_case() -> Result<(), JsValue> {
    with_app(|app| {
        let id = app.world.case_id.clone();
        app.reload(&id);
    })
    .ok_or_else(|| JsValue::from_str("observer not mounted"))
}

/// Inject a virtual key press from the touch/on-screen keypad.
#[wasm_bindgen]
pub fn observer_send_key(code: &str, ctrl: bool, shift: bool) -> Result<(), JsValue> {
    let key_code = match code {
        "Enter" => KeyCode::Enter,
        "Escape" | "Esc" => KeyCode::Esc,
        "Backspace" => KeyCode::Backspace,
        "Delete" => KeyCode::Delete,
        "Tab" => {
            if shift {
                KeyCode::BackTab
            } else {
                KeyCode::Tab
            }
        }
        "ArrowUp" => KeyCode::Up,
        "ArrowDown" => KeyCode::Down,
        "ArrowLeft" => KeyCode::Left,
        "ArrowRight" => KeyCode::Right,
        "PageUp" => KeyCode::PageUp,
        "PageDown" => KeyCode::PageDown,
        "Home" => KeyCode::Home,
        "End" => KeyCode::End,
        other => {
            let mut chars = other.chars();
            let Some(ch) = chars.next() else {
                return Ok(());
            };
            KeyCode::Char(ch)
        }
    };
    let mut modifiers = KeyModifiers::NONE;
    if ctrl {
        modifiers = modifiers.union(KeyModifiers::CONTROL);
    }
    if shift {
        modifiers = modifiers.union(KeyModifiers::SHIFT);
    }
    let key = KeyEvent {
        code: key_code,
        modifiers,
        kind: KeyEventKind::Press,
    };
    with_app(|app| app.handle_input(InputEvent::Key(key)))
        .ok_or_else(|| JsValue::from_str("observer not mounted"))
}

/// Trigger a Chaos Lab fault action and return a short status message.
#[wasm_bindgen]
pub fn observer_trigger_chaos(action: &str) -> Result<String, JsValue> {
    with_app(|app| {
        let msg = app.world.trigger_chaos(action, &mut app.model);
        app.world.observe_model(&app.model);
        msg
    })
    .ok_or_else(|| JsValue::from_str("observer not mounted"))
}

/// Toggle color and `tachyonfx` motion preferences live.
#[wasm_bindgen]
pub fn observer_set_options(color: bool, motion: bool) {
    let _ = with_app(|app| {
        app.model.color_enabled = color;
        app.model.motion_enabled = color && motion;
    });
}

/// Return serialized [`crate::evaluator::WorkstationState`] JSON for the DOM sidebar.
#[wasm_bindgen]
pub fn observer_state_json() -> String {
    with_app(|app| {
        let st = evaluator::evaluate(&app.world, &app.model);
        serde_json::to_string(&st).unwrap_or_else(|_| String::from("{}"))
    })
    .unwrap_or_else(|| String::from("{}"))
}

/// Best-effort browser clipboard helper called by `SimWorld` on `Command::CopyClipboard`.
pub(crate) fn copy_browser_clipboard(text: &str) {
    if let Some(win) = window() {
        let clip = win.navigator().clipboard();
        let _ = clip.write_text(text);
    }
}

fn convert_key(ev: &rz::KeyEvent) -> Option<KeyEvent> {
    let mut modifiers = KeyModifiers::NONE;
    if ev.ctrl {
        modifiers = modifiers.union(KeyModifiers::CONTROL);
    }
    if ev.shift {
        modifiers = modifiers.union(KeyModifiers::SHIFT);
    }
    if ev.alt {
        modifiers = modifiers.union(KeyModifiers::ALT);
    }
    let code = match ev.code {
        rz::KeyCode::Char(c) => KeyCode::Char(c),
        rz::KeyCode::Enter => KeyCode::Enter,
        rz::KeyCode::Esc => KeyCode::Esc,
        rz::KeyCode::Backspace => KeyCode::Backspace,
        rz::KeyCode::Delete => KeyCode::Delete,
        rz::KeyCode::Tab => {
            if ev.shift {
                KeyCode::BackTab
            } else {
                KeyCode::Tab
            }
        }
        rz::KeyCode::Up => KeyCode::Up,
        rz::KeyCode::Down => KeyCode::Down,
        rz::KeyCode::Left => KeyCode::Left,
        rz::KeyCode::Right => KeyCode::Right,
        rz::KeyCode::PageUp => KeyCode::PageUp,
        rz::KeyCode::PageDown => KeyCode::PageDown,
        rz::KeyCode::Home => KeyCode::Home,
        rz::KeyCode::End => KeyCode::End,
        rz::KeyCode::F(_) | rz::KeyCode::Unidentified => return None,
    };
    Some(KeyEvent {
        code,
        modifiers,
        kind: KeyEventKind::Press,
    })
}

fn convert_mouse(ev: &rz::MouseEvent) -> Option<MouseEvent> {
    let kind = match ev.kind {
        rz::MouseEventKind::ButtonDown(btn) => MouseEventKind::Down(convert_button(btn)?),
        rz::MouseEventKind::ButtonUp(btn) => MouseEventKind::Up(convert_button(btn)?),
        rz::MouseEventKind::Moved => MouseEventKind::Moved,
        _ => return None,
    };
    let mut modifiers = KeyModifiers::NONE;
    if ev.ctrl {
        modifiers = modifiers.union(KeyModifiers::CONTROL);
    }
    if ev.shift {
        modifiers = modifiers.union(KeyModifiers::SHIFT);
    }
    if ev.alt {
        modifiers = modifiers.union(KeyModifiers::ALT);
    }
    Some(MouseEvent {
        kind,
        column: ev.col,
        row: ev.row,
        modifiers,
    })
}

fn convert_button(btn: rz::MouseButton) -> Option<MouseButton> {
    match btn {
        rz::MouseButton::Left => Some(MouseButton::Left),
        rz::MouseButton::Right => Some(MouseButton::Right),
        rz::MouseButton::Middle => Some(MouseButton::Middle),
        _ => None,
    }
}
