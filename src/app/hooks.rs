//! Load-time setup and the hooks:
//! - CApp::OnLoop runs the layer once a frame, and installs the crash report on the first;
//! - MouseControl::OnRender draws the overlay around the game's pointer;
//!   CSurface::GL_BlitPixelImage draws the plain pointer larger on a small screen, or not
//!   while touch or focus brackets mark its point, and MouseControl::RenderTooltip moves
//!   its tooltip below it;
//! - CEvent::GetShiftState adds the layer's Shift;
//! - CApp::OnTouchDown, OnTouchMove, OnTouchUp and OnTouchCancel queue touches, and the
//!   engine looks for a touchscreen among all input devices;
//! - GenericButton::MouseMove records the buttons the game hit-tests;
//! - ChoiceBox::OnRender, WindowFrame::Draw and ChoiceBox::MouseMove draw and hit-test
//!   event boxes scaled;
//! - MouseControl::MeasureTooltip and ResourceControl::GetFontData scale tooltip fonts;
//! - CSurface::GL_BlitFrameBuffer shows the zoomed view and averages a shrunk frame;
//! - CrewBox::CrewBox, ShipStatus::OnMouseMove and CrewControl::OnRender build the crew
//!   boxes, hit-test the status panel and print the crew message with the HUD's left shift;
//! - ResourceControl::GetImageId hands the game the iPad art of the sets switched on;
//! - the PLT calls to snd_pcm_open and snd_pcm_recover restart a failed sound stream.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use super::layer::with_layer;
use crate::config::layout::DEFAULT_LAYOUT;
use crate::config::settings::layout_path;
use crate::game::actions::shift_held;
use crate::game::api::{self, Api, FontData, GlColor, Point, Ptr, SYMBOLS, api};
use crate::game::mem::Obj;
use crate::game::offsets::{MOUSE_INVALID_POINTER, MOUSE_VALID_POINTER, build_by_id, install_layout};
use crate::game::patches::{accept_buttons_only_pads, query_all_touch_devices, redirect_step_cap};
use crate::game::string::GameString;
use crate::game::{hotkey_screen, sound, state};
use crate::input::touch::{self, TouchPhase};
use crate::input::zones::record_button;
use crate::sys::crash::{self, Phase};
use crate::sys::elf::Exe;
use crate::sys::patch::{Orig, OrigSlot, hook, mapped_executable};
use crate::sys::util::{line_buffer_stdout, log, now_s, open_log_file};
use crate::ui::{badge, hud, ipad_art, shrink, text, zoom};

const DEBUG_ENV: &str = "FTLHELM_DEBUG";
const LOG_ENV: &str = "FTLHELM_LOG";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Git revision of the build.
const REV: &str = env!("FTLHELM_REV");

/// push %rbp; push %rbx; mov %rdi,%rbx
const ONLOOP_PROLOGUE: [u8; 5] = [0x55, 0x53, 0x48, 0x89, 0xfb];
/// push %r15; mov %rdi,%r15
const MOUSE_RENDER_PROLOGUE: [u8; 5] = [0x41, 0x57, 0x49, 0x89, 0xff];
/// push %r15; mov %rdi,%r15
const CHOICE_RENDER_PROLOGUE: [u8; 5] = [0x41, 0x57, 0x49, 0x89, 0xff];
/// push %r12; push %rbp; push %rbx; mov %rdi,%rbx
const RENDER_PAUSE_PROLOGUE: [u8; 7] = [0x41, 0x54, 0x55, 0x53, 0x48, 0x89, 0xfb];
/// push %r12; lea -0x6(%rsi),%eax
const FONT_DATA_PROLOGUE: [u8; 5] = [0x41, 0x54, 0x8d, 0x46, 0xfa];
/// push %r13; xorps %xmm1,%xmm1
const MEASURE_TOOLTIP_PROLOGUE: [u8; 5] = [0x41, 0x55, 0x0f, 0x57, 0xc9];
/// push %r13; mov %edx,%r13d
const CHOICE_MOUSE_MOVE_PROLOGUE: [u8; 5] = [0x41, 0x55, 0x41, 0x89, 0xd5];
/// push %r12; mov %edx,%r12d
const FRAME_DRAW_PROLOGUE: [u8; 5] = [0x41, 0x54, 0x41, 0x89, 0xd4];
/// push %r12; mov %esi,%r12d
const BLIT_FRAME_PROLOGUE: [u8; 5] = [0x41, 0x54, 0x41, 0x89, 0xf4];
/// sub $0x8,%rsp; mov $KEY_LEFTSHIFT,%edi
const GET_SHIFT_PROLOGUE: [u8; 9] = [0x48, 0x83, 0xec, 0x08, 0xbf, 0x4b, 0x00, 0x00, 0x00];
/// mov 0x10(%rdi),%eax; movzbl 0x49(%rdi),%r8d
const BUTTON_MOVE_PROLOGUE: [u8; 8] = [0x8b, 0x47, 0x10, 0x44, 0x0f, 0xb6, 0x47, 0x49];
/// push %r12; push %rbp; mov %rdi,%rbp
const BLIT_PIXEL_PROLOGUE: [u8; 6] = [0x41, 0x54, 0x55, 0x48, 0x89, 0xfd];
/// push %r15; mov %rsi,%r15
const RENDER_TOOLTIP_PROLOGUE: [u8; 5] = [0x41, 0x57, 0x49, 0x89, 0xf7];
/// push %r15; mov %rsi,%rax
const CREW_BOX_PROLOGUE: [u8; 5] = [0x41, 0x57, 0x48, 0x89, 0xf0];
/// lea -0x6(%rsi),%eax; push %rbx; mov %rdi,%rbx
const STATUS_MOUSE_PROLOGUE: [u8; 7] = [0x8d, 0x46, 0xfa, 0x53, 0x48, 0x89, 0xfb];
/// push %r15; push %r14; lea 0xf0(%rdi),%r14
const CREW_RENDER_PROLOGUE: [u8; 11] = [0x41, 0x57, 0x41, 0x56, 0x4c, 0x8d, 0xb7, 0xf0, 0x00, 0x00, 0x00];
/// push %r12; push %rbp; mov %rsi,%rbp
const IMAGE_ID_PROLOGUE: [u8; 6] = [0x41, 0x54, 0x55, 0x48, 0x89, 0xf5];
/// The game puts the pointer's tooltip this far below the pointer's tip.
const POINTER_TOOLTIP_DROP: i32 = 22;
/// repz ret, then the padding nop's first bytes: the empty handler is shorter than a jump.
/// The copy returns before the cut nop, and its entry is never called.
const TOUCH_STUB_PROLOGUE: [u8; 5] = [0xf3, 0xc3, 0x66, 0x66, 0x66];

/// Entries that run the hooked functions' original code.
static ONLOOP_ORIG: Orig<unsafe extern "C" fn(Ptr)> = Orig::new();
static MOUSE_RENDER_ORIG: Orig<unsafe extern "C" fn(Ptr)> = Orig::new();
static GET_SHIFT_ORIG: Orig<unsafe extern "C" fn() -> bool> = Orig::new();
static BUTTON_MOVE_ORIG: Orig<unsafe extern "C" fn(Ptr, i32, i32, bool)> = Orig::new();
static FONT_DATA_ORIG: Orig<unsafe extern "C" fn(Ptr, c_int, bool) -> *const FontData> = Orig::new();
static CHOICE_RENDER_ORIG: Orig<unsafe extern "C" fn(Ptr)> = Orig::new();
static RENDER_PAUSE_ORIG: Orig<unsafe extern "C" fn(Ptr)> = Orig::new();
static MEASURE_TOOLTIP_ORIG: Orig<unsafe extern "C" fn(Ptr, c_int) -> Point> = Orig::new();
static CHOICE_MOUSE_MOVE_ORIG: Orig<unsafe extern "C" fn(Ptr, c_int, c_int)> = Orig::new();
static FRAME_DRAW_ORIG: Orig<unsafe extern "C" fn(Ptr, c_int, c_int)> = Orig::new();
static BLIT_FRAME_ORIG: Orig<unsafe extern "C" fn(Ptr, f32, f32, bool)> = Orig::new();
static BLIT_PIXEL_ORIG: Orig<unsafe extern "C" fn(Ptr, f32, f32, f32, f32, f32, GlColor, bool)> = Orig::new();
static RENDER_TOOLTIP_ORIG: Orig<unsafe extern "C" fn(Ptr, Point, bool)> = Orig::new();
static CREW_BOX_ORIG: Orig<unsafe extern "C" fn(Ptr, Point, Ptr, c_int)> = Orig::new();
static STATUS_MOUSE_ORIG: Orig<unsafe extern "C" fn(Ptr, c_int, c_int)> = Orig::new();
static CREW_RENDER_ORIG: Orig<unsafe extern "C" fn(Ptr)> = Orig::new();
static IMAGE_ID_ORIG: Orig<unsafe extern "C" fn(Ptr, *const Ptr) -> Ptr> = Orig::new();
/// The plain pointer's textures while the game draws its pointer, else 0.
static POINTERS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static POINTER_HIDDEN: AtomicBool = AtomicBool::new(false);
/// How many times its size the plain pointer is drawn, as f32 bits.
static POINTER_SCALE: AtomicU32 = AtomicU32::new(0);
/// Whether MouseControl::RenderTooltip is hooked; the pointer grows only then.
static POINTER_TOOLTIP: AtomicBool = AtomicBool::new(false);

extern "C" fn onloop_hook(app: Ptr) {
    state::set_app(app);
    let t = now_s();
    let fps_on = with_layer(|l| {
        let _phase = crash::enter(Phase::OnLoop);
        let frame = l.clock.tick(t);
        let fps_on = l.fps.frame(t, l.cfg.fps_log);
        if frame.count == 1 {
            log!("first OnLoop");
            sound::report();
            if l.touch.hooked {
                touch::report();
            }
            crash::install(api().onloop);
        }
        l.poll_files(t);
        l.update_hud();
        l.update_ipad_art();
        l.update_banner_art();
        if let Some(options) = state::open_options() {
            hotkey_screen::release_stray_waits(options);
        }
        text::keep_boxes_to(l.zoom.span);
        text::update(l.cfg.text_scale, state::app(), l.zoom.target);
        shrink::configure(l.cfg.frame_filter);
        l.run_queued_clicks();
        l.run_volley();
        l.sync_cursor();
        l.build_zones();
        if l.cfg.focus_first {
            l.focus_first_on_open();
            l.keep_focus();
        }
        l.update_beam();
        l.poll_commands();
        l.follow_text_input();
        l.apply_touch(t);
        let pad = l.poll_pad(frame.dt);
        l.apply_pad(pad, t, frame.dt);
        l.run_volley();
        l.update_zoom(frame.dt);
        if l.debug && frame.beat {
            log!(
                "{} frames, pad {}, cursor {},{}, depth {}",
                frame.count,
                l.pad.index.unwrap_or(-1),
                l.cursor.last_x,
                l.cursor.last_y,
                l.bind.depth()
            );
        }
        l.fps_count_layer(fps_on.then_some(t));
        fps_on
    })
    .unwrap_or(false);
    let game_t = fps_on.then(now_s);
    // SAFETY: the original CApp::OnLoop, called with the CApp it was given.
    unsafe { ONLOOP_ORIG.get()(app) };
    if let Some(t0) = game_t {
        with_layer(|l| l.fps.add_game(now_s() - t0));
    }
}

extern "C" fn mouse_render_hook(this: Ptr) {
    let (draw_pointer, hide_arrow, scale) = with_layer(|l| {
        let _phase = crash::enter(Phase::Overlay);
        let mark = l.fps_mark();
        let drawn = (l.draw_overlay(), l.pointer_hidden(), l.pointer_scale());
        l.fps_count_layer(mark);
        drawn
    })
    .unwrap_or((true, false, 1.0));
    if draw_pointer {
        // SAFETY: the game passes its MouseControl as `this`.
        let mouse = unsafe { Obj::from_ptr(this as *const c_void) };
        for (slot, off) in POINTERS.iter().zip([MOUSE_VALID_POINTER, MOUSE_INVALID_POINTER]) {
            slot.store(mouse.map_or(0, |m| m.get::<usize>(off)), Ordering::Relaxed);
        }
        POINTER_HIDDEN.store(hide_arrow, Ordering::Relaxed);
        let scale = if POINTER_TOOLTIP.load(Ordering::Relaxed) { scale } else { 1.0 };
        POINTER_SCALE.store(scale.to_bits(), Ordering::Relaxed);
        let _tooltip = text::TooltipScope::enter();
        // SAFETY: the original MouseControl::OnRender on its own object.
        unsafe { MOUSE_RENDER_ORIG.get()(this) };
        for slot in &POINTERS {
            slot.store(0, Ordering::Relaxed);
        }
    }
    with_layer(|l| {
        let _phase = crash::enter(Phase::Overlay);
        let mark = l.fps_mark();
        l.draw_overlay_top();
        l.fps_count_layer(mark);
    });
}

extern "C" fn font_data_hook(this: Ptr, id: c_int, flag: bool) -> *const FontData {
    // SAFETY: the original ResourceControl::GetFontData with its own arguments.
    let found = unsafe { FONT_DATA_ORIG.get()(this, id, flag) };
    text::font_for(id, found)
}

extern "C" fn render_pause_hook(this: Ptr) {
    if with_layer(|l| l.banner_hides_pause()).unwrap_or(false) {
        return;
    }
    // SAFETY: the original CommandGui::RenderPause on its own object.
    unsafe { RENDER_PAUSE_ORIG.get()(this) };
}

extern "C" fn choice_render_hook(this: Ptr) {
    let _event = text::BoxRender::enter(this as usize);
    // SAFETY: the original ChoiceBox::OnRender on its own object.
    unsafe { CHOICE_RENDER_ORIG.get()(this) };
}

extern "C" fn frame_draw_hook(this: Ptr, x: c_int, y: c_int) {
    text::frame_drawn(this as usize, x, y);
    // SAFETY: the original WindowFrame::Draw with its own arguments.
    unsafe { FRAME_DRAW_ORIG.get()(this, x, y) };
}

extern "C" fn choice_mouse_move_hook(this: Ptr, x: c_int, y: c_int) {
    let (x, y) = text::box_zoom(this as usize).map_or((x, y), |z| z.to_layout(x, y));
    // SAFETY: the original ChoiceBox::MouseMove on its own object, at a position in its layout.
    unsafe { CHOICE_MOUSE_MOVE_ORIG.get()(this, x, y) };
}

extern "C" fn measure_tooltip_hook(this: Ptr, width: c_int) -> Point {
    // SAFETY: the original MouseControl::MeasureTooltip with its own arguments.
    text::measure_tooltip(|| unsafe { MEASURE_TOOLTIP_ORIG.get()(this, width) })
}

extern "C" fn blit_pixel_hook(tex: Ptr, x: f32, y: f32, w: f32, h: f32, turn: f32, color: GlColor, mirror: bool) {
    let pointer = !tex.is_null() && POINTERS.iter().any(|p| p.load(Ordering::Relaxed) == tex as usize);
    if pointer && POINTER_HIDDEN.load(Ordering::Relaxed) {
        return;
    }
    // The plain pointer's tip is its image's corner, so it stays put as the image grows.
    let k = if pointer { f32::from_bits(POINTER_SCALE.load(Ordering::Relaxed)) } else { 1.0 };
    // SAFETY: the original CSurface::GL_BlitPixelImage with its own arguments.
    unsafe { BLIT_PIXEL_ORIG.get()(tex, x, y, w * k, h * k, turn, color, mirror) };
}

extern "C" fn render_tooltip_hook(this: Ptr, at: Point, fixed: bool) {
    let k = f32::from_bits(POINTER_SCALE.load(Ordering::Relaxed));
    let drawn = POINTERS[0].load(Ordering::Relaxed) != 0 && !POINTER_HIDDEN.load(Ordering::Relaxed);
    let tip = state::mouse_point();
    let below_tip = at == Point { x: tip.x, y: tip.y + POINTER_TOOLTIP_DROP };
    let at = if drawn && below_tip {
        Point { y: tip.y + (POINTER_TOOLTIP_DROP as f32 * k).round() as i32, ..at }
    } else {
        at
    };
    // SAFETY: the original MouseControl::RenderTooltip on its own object.
    unsafe { RENDER_TOOLTIP_ORIG.get()(this, at, fixed) };
}

extern "C" fn crew_box_hook(this: Ptr, at: Point, crew: Ptr, number: c_int) {
    let at = Point { x: at.x + hud::left_shift(), ..at };
    // SAFETY: the original CrewBox constructor on its own object.
    unsafe { CREW_BOX_ORIG.get()(this, at, crew, number) };
}

extern "C" fn status_mouse_hook(this: Ptr, x: c_int, y: c_int) {
    // SAFETY: the original ShipStatus::OnMouseMove on its own object, at a position in its layout.
    unsafe { STATUS_MOUSE_ORIG.get()(this, x - hud::left_shift(), y) };
}

extern "C" fn crew_render_hook(this: Ptr) {
    // SAFETY: the original CrewControl::OnRender on its own object.
    let render = || unsafe { CREW_RENDER_ORIG.get()(this) };
    // SAFETY: the game passes its CrewControl as `this`.
    match unsafe { Obj::from_ptr(this as *const c_void) } {
        Some(crew) => hud::render_crew_control(crew, render),
        None => render(),
    }
}

extern "C" fn image_id_hook(resources: Ptr, name: *const Ptr) -> Ptr {
    // SAFETY: the original ResourceControl::GetImageId on its own object and a std::string.
    let lookup = |name: *const Ptr| unsafe { IMAGE_ID_ORIG.get()(resources, name) };
    // SAFETY: the game passes a constructed std::string, whose characters end with a NUL.
    let swap = ipad_art::swapped(unsafe { CStr::from_ptr(*name as *const c_char) });
    let texture = swap.map_or(std::ptr::null_mut(), |ipad| lookup(GameString::new(&ipad).as_ptr()));
    if texture.is_null() { lookup(name) } else { texture }
}

extern "C" fn blit_frame_hook(fb: Ptr, w: f32, h: f32, smooth: bool) {
    zoom::blit_frame(w, h, smooth, |smooth| {
        // SAFETY: the original CSurface::GL_BlitFrameBuffer with its own frame buffer and size.
        unsafe { BLIT_FRAME_ORIG.get()(fb, w, h, smooth) }
    });
}

extern "C" fn get_shift_hook() -> bool {
    // SAFETY: the original CEvent::GetShiftState.
    shift_held() || unsafe { GET_SHIFT_ORIG.get()() }
}

extern "C" fn touch_down_hook(_app: Ptr, id: c_int, x: c_int, y: c_int) {
    with_layer(|l| l.queue_touch(TouchPhase::Down, id, x, y));
}

extern "C" fn touch_move_hook(_app: Ptr, id: c_int, x: c_int, y: c_int, _x0: c_int, _y0: c_int) {
    with_layer(|l| l.queue_touch(TouchPhase::Move, id, x, y));
}

extern "C" fn touch_up_hook(_app: Ptr, id: c_int, x: c_int, y: c_int, _x0: c_int, _y0: c_int) {
    with_layer(|l| l.queue_touch(TouchPhase::Up, id, x, y));
}

extern "C" fn touch_cancel_hook(_app: Ptr, id: c_int, x: c_int, y: c_int, _x0: c_int, _y0: c_int) {
    with_layer(|l| l.queue_touch(TouchPhase::Cancel, id, x, y));
}

extern "C" fn button_move_hook(this: Ptr, x: i32, y: i32, silent: bool) {
    // SAFETY: the game passes its GenericButton as `this`.
    if let Some(button) = unsafe { Obj::from_ptr(this as *const c_void) } {
        let _phase = crash::enter(Phase::ButtonMove);
        record_button(button);
    }
    // SAFETY: the original GenericButton::MouseMove with its own arguments.
    unsafe { BUTTON_MOVE_ORIG.get()(this, x, y, silent) };
}

/// What a run of hooks gives the layer; a feature works only with all of its hooks in.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Feature {
    Overlay,
    Shift,
    Buttons,
    Touch,
    Pointer,
    PointerTooltip,
    EventText,
    TooltipText,
    Zoom,
    HudLeft,
    PauseBanner,
    IpadArt,
}

const FEATURES: usize = Feature::IpadArt as usize + 1;
/// Each feature's name in the log, in Feature order.
const FEATURE_NAMES: [&str; FEATURES] = [
    "overlay",
    "shift",
    "buttons",
    "touch",
    "pointer",
    "pointer tooltip",
    "event text",
    "tooltip text",
    "zoom",
    "hud left",
    "pause banner",
    "ipad art",
];
/// Features that work only on top of another: each one, then the one it needs.
const NEEDS: [(Feature, Feature); 3] = [
    (Feature::TooltipText, Feature::Overlay),
    (Feature::PointerTooltip, Feature::Pointer),
    (Feature::PauseBanner, Feature::Overlay),
];

/// A function the layer hooks: its feature and name, its address in the API, the prologue it
/// must start with, and its replacement.
struct Hook {
    feature: Feature,
    name: &'static str,
    func: fn(&Api) -> usize,
    prologue: &'static [u8],
    repl: Repl,
}

/// A replacement, and the slot for the entry that runs the original; none for a stub whose
/// original never runs.
struct Repl {
    at: *const (),
    orig: Option<OrigSlot>,
}

/// The Repl `repl` makes with its original kept in `orig`, whose type `repl` must have.
macro_rules! typed {
    ($orig:ident, $repl:ident) => {
        Repl { at: $orig.typed_repl($repl) as *const (), orig: Some($orig.slot()) }
    };
}

/// The hooks placed after CApp::OnLoop, in order; a feature's are tried until one fails.
const HOOKS: &[Hook] = &[
    Hook {
        feature: Feature::Overlay,
        name: "MouseControl::OnRender",
        func: |a| a.mouse_render,
        prologue: &MOUSE_RENDER_PROLOGUE,
        repl: typed!(MOUSE_RENDER_ORIG, mouse_render_hook),
    },
    Hook {
        feature: Feature::Shift,
        name: "GetShiftState",
        func: |a| a.get_shift,
        prologue: &GET_SHIFT_PROLOGUE,
        repl: typed!(GET_SHIFT_ORIG, get_shift_hook),
    },
    Hook {
        feature: Feature::Buttons,
        name: "GenericButton::MouseMove",
        func: |a| a.button_move,
        prologue: &BUTTON_MOVE_PROLOGUE,
        repl: typed!(BUTTON_MOVE_ORIG, button_move_hook),
    },
    Hook {
        feature: Feature::Touch,
        name: "CApp::OnTouchDown",
        func: |a| a.touch_down,
        prologue: &TOUCH_STUB_PROLOGUE,
        repl: Repl { at: touch_down_hook as *const (), orig: None },
    },
    Hook {
        feature: Feature::Touch,
        name: "CApp::OnTouchMove",
        func: |a| a.touch_move,
        prologue: &TOUCH_STUB_PROLOGUE,
        repl: Repl { at: touch_move_hook as *const (), orig: None },
    },
    Hook {
        feature: Feature::Touch,
        name: "CApp::OnTouchUp",
        func: |a| a.touch_up,
        prologue: &TOUCH_STUB_PROLOGUE,
        repl: Repl { at: touch_up_hook as *const (), orig: None },
    },
    Hook {
        feature: Feature::Touch,
        name: "CApp::OnTouchCancel",
        func: |a| a.touch_cancel,
        prologue: &TOUCH_STUB_PROLOGUE,
        repl: Repl { at: touch_cancel_hook as *const (), orig: None },
    },
    // The pointer hook goes in first: a box drawn scaled must also hit-test scaled.
    Hook {
        feature: Feature::EventText,
        name: "ChoiceBox::MouseMove",
        func: |a| a.choice_mouse_move,
        prologue: &CHOICE_MOUSE_MOVE_PROLOGUE,
        repl: typed!(CHOICE_MOUSE_MOVE_ORIG, choice_mouse_move_hook),
    },
    Hook {
        feature: Feature::EventText,
        name: "ChoiceBox::OnRender",
        func: |a| a.choice_render,
        prologue: &CHOICE_RENDER_PROLOGUE,
        repl: typed!(CHOICE_RENDER_ORIG, choice_render_hook),
    },
    Hook {
        feature: Feature::EventText,
        name: "WindowFrame::Draw",
        func: |a| a.frame_draw,
        prologue: &FRAME_DRAW_PROLOGUE,
        repl: typed!(FRAME_DRAW_ORIG, frame_draw_hook),
    },
    // The measure hook goes in first: a tooltip drawn scaled must be measured scaled.
    Hook {
        feature: Feature::TooltipText,
        name: "MouseControl::MeasureTooltip",
        func: |a| a.measure_tooltip,
        prologue: &MEASURE_TOOLTIP_PROLOGUE,
        repl: typed!(MEASURE_TOOLTIP_ORIG, measure_tooltip_hook),
    },
    Hook {
        feature: Feature::TooltipText,
        name: "GetFontData",
        func: |a| a.font_data,
        prologue: &FONT_DATA_PROLOGUE,
        repl: typed!(FONT_DATA_ORIG, font_data_hook),
    },
    Hook {
        feature: Feature::Zoom,
        name: "CSurface::GL_BlitFrameBuffer",
        func: |a| a.blit_frame,
        prologue: &BLIT_FRAME_PROLOGUE,
        repl: typed!(BLIT_FRAME_ORIG, blit_frame_hook),
    },
    Hook {
        feature: Feature::Pointer,
        name: "CSurface::GL_BlitPixelImage",
        func: |a| a.blit_pixel,
        prologue: &BLIT_PIXEL_PROLOGUE,
        repl: typed!(BLIT_PIXEL_ORIG, blit_pixel_hook),
    },
    Hook {
        feature: Feature::PointerTooltip,
        name: "MouseControl::RenderTooltip",
        func: |a| a.render_tooltip,
        prologue: &RENDER_TOOLTIP_PROLOGUE,
        repl: typed!(RENDER_TOOLTIP_ORIG, render_tooltip_hook),
    },
    Hook {
        feature: Feature::HudLeft,
        name: "CrewBox::CrewBox",
        func: |a| a.crew_box_ctor,
        prologue: &CREW_BOX_PROLOGUE,
        repl: typed!(CREW_BOX_ORIG, crew_box_hook),
    },
    Hook {
        feature: Feature::HudLeft,
        name: "ShipStatus::OnMouseMove",
        func: |a| a.status_mouse_move,
        prologue: &STATUS_MOUSE_PROLOGUE,
        repl: typed!(STATUS_MOUSE_ORIG, status_mouse_hook),
    },
    Hook {
        feature: Feature::HudLeft,
        name: "CrewControl::OnRender",
        func: |a| a.crew_render,
        prologue: &CREW_RENDER_PROLOGUE,
        repl: typed!(CREW_RENDER_ORIG, crew_render_hook),
    },
    Hook {
        feature: Feature::PauseBanner,
        name: "CommandGui::RenderPause",
        func: |a| a.render_pause,
        prologue: &RENDER_PAUSE_PROLOGUE,
        repl: typed!(RENDER_PAUSE_ORIG, render_pause_hook),
    },
    Hook {
        feature: Feature::IpadArt,
        name: "ResourceControl::GetImageId",
        func: |a| a.image_id as usize,
        prologue: &IMAGE_ID_PROLOGUE,
        repl: typed!(IMAGE_ID_ORIG, image_id_hook),
    },
];

/// Places `h` on the game; false when it cannot be.
fn place(h: &Hook, a: &Api) -> bool {
    // SAFETY: the API resolved the game's function, which no thread runs during load, and the
    // table pairs it with a replacement and an Orig of its type.
    unsafe { hook(h.name, (h.func)(a), h.repl.at as usize, h.prologue, h.repl.orig) }
}

/// Places HOOKS on the game; returns which features are in, in Feature order.
fn place_hooks(a: &Api) -> [bool; FEATURES] {
    let mut on = [true; FEATURES];
    for h in HOOKS {
        let f = h.feature as usize;
        let base_in = NEEDS.iter().all(|&(top, base)| top != h.feature || on[base as usize]);
        on[f] = on[f] && base_in && place(h, a);
    }
    on
}

/// Runs at load: resolves the game, places the hooks and reads the files. Stays inactive in
/// a process that is not the game.
pub extern "C" fn init() {
    let debug = std::env::var_os(DEBUG_ENV).is_some();
    let Some(exe) = Exe::open() else {
        log!("cannot open the executable");
        return;
    };
    // One pass over the symbol table for the game's API and the sound recovery.
    let wanted: Vec<&str> = SYMBOLS.iter().chain(sound::SYMBOLS).copied().collect();
    let found = exe.symbols(&wanted);
    let (addrs, sound_addrs) = found.split_at(SYMBOLS.len());
    if addrs.iter().all(|&a| a == 0) {
        // Not the game but a launcher or a tool it runs: stay silent.
        if debug {
            log!("not FTL, inactive");
        }
        return;
    }
    if let Some(path) = std::env::var_os(LOG_ENV) {
        open_log_file(Path::new(&path));
    }
    log!("ftlhelm {VERSION} ({REV})");
    let missing: Vec<_> = SYMBOLS.iter().zip(addrs).filter(|&(_, &a)| a == 0).map(|(n, _)| *n).collect();
    if !missing.is_empty() {
        for name in missing {
            log!("symbol missing: {name}");
        }
        log!("unknown build, inactive");
        return;
    }
    let id = exe.build_id().unwrap_or_default();
    let Some(build) = build_by_id(&id) else {
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        log!("build id {hex}: unknown build, inactive");
        return;
    };
    crash::log_panics();
    install_layout(&build.layout);
    // SAFETY: every symbol resolved in this FTL build, in SYMBOLS order.
    api::install(unsafe { Api::from_addresses(addrs) });
    let a = api();
    if !mapped_executable(a.onloop) {
        log!("game not mapped in this process, inactive");
        return;
    }
    line_buffer_stdout();
    // The engine drops joystick events while the X window lacks focus.
    // SAFETY: the engine's joystick switch.
    unsafe { (a.joy_enable_unfocused)(1) };
    let onloop = typed!(ONLOOP_ORIG, onloop_hook);
    // SAFETY: as in `place`.
    if !unsafe { hook("OnLoop", a.onloop, onloop.at as usize, &ONLOOP_PROLOGUE, onloop.orig) } {
        log!("inactive");
        return;
    }
    let on = place_hooks(a);
    let feature = |f: Feature| on[f as usize];
    let touch = feature(Feature::Touch);
    let touch_scan = touch && query_all_touch_devices(a.graphics_init, a.xi_query_device);
    POINTER_TOOLTIP.store(feature(Feature::PointerTooltip), Ordering::Relaxed);
    hud::set_left_hooked(feature(Feature::HudLeft));
    badge::set_pause_hooked(feature(Feature::PauseBanner));
    ipad_art::set_hooked(feature(Feature::IpadArt));
    let step_cap = redirect_step_cap(a.fps_loop);
    let pad_scan = accept_buttons_only_pads(a.scan_joystick);
    let sound_recovery = sound::install(&exe, sound_addrs);
    let mut parts: Vec<(&str, bool)> = FEATURE_NAMES.into_iter().zip(on).collect();
    parts.insert(Feature::Touch as usize + 1, ("touch scan", touch_scan));
    parts.extend([("step cap", step_cap.is_some()), ("pad scan", pad_scan), ("sound recovery", sound_recovery)]);
    let parts: Vec<String> =
        parts.iter().map(|(name, on)| format!("{name} {}", if *on { "on" } else { "off" })).collect();
    log!("active on {}: {}", build.name, parts.join(", "));
    with_layer(|l| {
        l.debug = debug;
        l.touch.hooked = touch;
        l.actions.step_cap = step_cap;
        // SAFETY: the float redirect_step_cap placed, holding the game's cap.
        l.actions.step_cap_normal = step_cap.map_or(0.0, |c| unsafe { (c as *const f32).read() });
        l.files.path = layout_path();
        l.load_layout(DEFAULT_LAYOUT, "built-in default");
        l.poll_files(now_s());
        l.pad.load_sdl_map();
        l.cmd = crate::debug::commands::Commands::open();
    });
}
