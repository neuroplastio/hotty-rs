//! hotty, HTML over the TTY (<https://github.com/neuroplastio/hotty>), from
//! a Rust program.
//!
//! A hotty host is a terminal that shows **surfaces**: small HTML documents
//! placed on rectangles of cells. A program sends documents, placements and
//! deltas as escape sequences in its ordinary output, and hears replies and
//! the user's events on its input. This crate follows the hotty
//! repository's SDK.md: the same two layers, names and defaults as the
//! other SDKs, and every SDK section of the conformance vectors.
//!
//! # The wire layer
//!
//! Pure: no I/O, no threads, no clock (SDK.md §3).
//!
//! - The builders ([`doc`], [`place`], [`set_text`], [`delta`], …) return
//!   commands that format as escape sequences, to write like any other
//!   output.
//! - A [`Scanner`] cuts hotty sequences out of the bytes a program reads, a
//!   [`Decoder`] turns them into [`Message`]s, and [`Reply`], [`Event`] and
//!   [`Caps`] read them.
//! - A [`Detector`] decides whether the terminal is a host, with the time
//!   passed in.
//! - [`parse_key`], [`decode_keys`] and [`Keymap`] say what a text field
//!   does with a key (SPEC §10.2, §10.4); [`TERMINAL_KEYS`] is the SDK's
//!   keymap, and a [`Field`] edits a value as a host does.
//! - [`Acks`] keeps the counts a program answers its paced surfaces with
//!   (SPEC §9.10, SDK.md §4.9): what it has read, stamped on what it sends.
//!
//! # The SDK layer
//!
//! - [`link::Link`] is the program's side of the conversation, sans I/O: it is
//!   handed what the terminal sends and the time, and routes replies to
//!   what waits for them (SDK.md §4.1, §4.2).
//! - [`Terminal`] is a [`link::Link`] on the process's terminal, for a program
//!   that prints documents and exits, asks a question, or streams a chart
//!   (SDK.md §4.1). Feature `term`, Unix.
//! - [`Session`] keeps a full-screen program's surfaces on screen as its
//!   frames change, for a UI framework's adapter (SDK.md §4.3). The
//!   `hotty-ratatui` crate is one.
//!
//! # The host's side
//!
//! [`host`] is what a host or a relay reads of a program's output and
//! writes back: the output split, a program's commands read and checked,
//! and replies and events written.
//!
//! # Names
//!
//! The canonical names of SDK.md, in Rust's case. Where a name is a Rust
//! keyword or clashes with the prelude, this crate picks the nearest word:
//! - `Mod` (the capabilities' and a Platform's) is `modifier`;
//! - `Do` and `Type` of a [`Field`] are [`Field::do_action`] and
//!   [`Field::type_text`];
//! - the builders' result is a [`Cmd`], since [`Command`] is a `command`
//!   event's detail;
//! - [`Link`] is a clicked link, as in hotty-go, and the SDK layer's link
//!   is [`link::Link`];
//! - an event's `Move` is [`Event::move_`].
#![cfg_attr(docsrs, feature(doc_cfg))]

mod acks;
mod base64;
mod commands;
mod control;
mod decoder;
mod detector;
mod encode;
pub mod field;
pub mod host;
pub mod keys;
pub mod link;
mod messages;
mod msgpack;
mod names;
mod scanner;
pub mod session;
#[cfg(all(unix, feature = "term"))]
pub mod term;

pub use acks::{Acks, ack_of, with_ack};
pub use commands::*;
pub use control::Control;
pub use decoder::{Decoder, Fed};
pub use detector::{DETECT_AFTER_DA1, DETECT_AFTER_REPLY, DETECT_TIMEOUT, Detector, State};
pub use encode::{PREFIX, ST, clean_value, encode, encode_plain};
pub use field::Field;
pub use keys::{
    INSERT, Keymap, Mod, Platform, Reader, TERMINAL_KEYS, decode_keys, default_edit, key_text,
    parse_key, parse_keymap, platform_of, read_key, resolve,
};
pub use messages::*;
pub use names::{surface_name, valid_name};
pub use scanner::{SCAN_MAX, Scanner, Segment};
pub use session::Session;
#[cfg(all(unix, feature = "term"))]
pub use term::Terminal;

/// The OSC number: ASCII `H` `O`, for hotty (SPEC §3.1).
pub const NUMBER: &str = "7279";
/// The most base64 bytes in one sequence (SPEC §3.4).
pub const CHUNK: usize = 4096;
/// The most columns or rows of a surface (SPEC §5.2).
pub const MAX_SIZE: u32 = 1000;
/// The longest surface name (SPEC §5).
pub const MAX_NAME: usize = 64;
/// The protocol version this SDK is of: the highest it speaks (SPEC §4).
pub const VERSION: &str = "0.13";
/// The versions this SDK speaks, lowest first: `0.11`, `0.12` and `0.13` (SPEC §15,
/// SDK.md §3.8). Its query lists them lowest first, comma-separated
/// (`0.11,0.12,0.13`), and it takes a host that answers in any of them. The
/// capabilities' `v` says which one it met. Versions compare as numbers,
/// the minor too: 0.10 is after 0.9 (SPEC §4).
pub const VERSIONS: &[&str] = &["0.11", "0.12", "0.13"];
/// The most bytes a [`Decoder`] decodes one message to unless its `max`
/// says otherwise (SDK.md §3.6): 16 MiB.
pub const DEFAULT_MAX: usize = 16 << 20;

/// Scroll the document vertically (SPEC §5.1): a bit of [`Doc::scroll`].
pub const SCROLL_VERTICAL: u32 = 1;
/// Scroll the document horizontally (SPEC §5.1): a bit of [`Doc::scroll`].
pub const SCROLL_HORIZONTAL: u32 = 2;

/// Shift was held: a bit of an event's `mods` (SPEC §9).
pub const MOD_SHIFT: u32 = 1;
/// Alt was held.
pub const MOD_ALT: u32 = 2;
/// Ctrl was held.
pub const MOD_CTRL: u32 = 4;
/// Super was held.
pub const MOD_SUPER: u32 = 8;

/// The primary pointer button (SPEC §9).
pub const BUTTON_PRIMARY: u32 = 0;
/// The middle pointer button (SPEC §9).
pub const BUTTON_MIDDLE: u32 = 1;
/// The secondary pointer button (SPEC §9).
pub const BUTTON_SECONDARY: u32 = 2;
/// The back pointer button (SPEC §9).
pub const BUTTON_BACK: u32 = 3;
/// The forward pointer button (SPEC §9).
pub const BUTTON_FORWARD: u32 = 4;

/// A mouse, a touchpad among them: an event's [`pointer`](Event::pointer)
/// as Pointer Events name the kind (SPEC §9). A program takes a kind it
/// does not know as this one.
pub const POINTER_MOUSE: &str = "mouse";
/// A pen (SPEC §9).
pub const POINTER_PEN: &str = "pen";
/// A finger on a touchscreen (SPEC §9).
pub const POINTER_TOUCH: &str = "touch";

/// The event kinds (SPEC §9). An event of a kind not listed is an event all
/// the same, its kind as it came (SDK.md §2.7).
pub mod kind {
    /// A button, link, summary or `data-on~=click` element was activated.
    pub const CLICK: &str = "click";
    /// A control's value was committed, or a box toggled.
    pub const CHANGE: &str = "change";
    /// An edit of a control with `data-on~=input`.
    pub const INPUT: &str = "input";
    /// The user moved the selection of a text field with `data-on~=caret`,
    /// and no `input` says so (SPEC §9).
    pub const CARET: &str = "caret";
    /// A form was submitted; the detail is its fields.
    pub const SUBMIT: &str = "submit";
    /// The primary button pressed, a tap, or a touch that drags, in a
    /// placement made with `press` (SPEC §9).
    pub const PRESS: &str = "press";
    /// The context-menu gesture on an element with `data-on~=contextmenu`.
    pub const CONTEXT_MENU: &str = "contextmenu";
    /// Another button was pressed and released on an element that takes it
    /// with `aux` or `rightbutton` in its `data-on` (SPEC §9).
    pub const AUX_CLICK: &str = "auxclick";
    /// The user focused an element; the target names it (SPEC §10.1).
    pub const FOCUS: &str = "focus";
    /// The surface gave the keyboard back.
    pub const BLUR: &str = "blur";
    /// The rows the document needs changed, on a placement made with `fit`.
    pub const FIT: &str = "fit";
    /// The element under the pointer changed, or the pointer left (SPEC §9.4).
    pub const HOVER: &str = "hover";
    /// The pointer moved over an element with `data-on~=move` with no
    /// button held, or the modifier keys held there changed, or it left
    /// the element (SPEC §9.4).
    pub const MOVE: &str = "move";
    /// Which elements with `data-on~=view` are in view changed (SPEC §9.5).
    pub const VIEW: &str = "view";
    /// A button pressed on a draggable element (SPEC §9.1).
    pub const DRAG_START: &str = "dragstart";
    /// The element under the pointer changed during a drag.
    pub const DRAG: &str = "drag";
    /// The button released, or the drag cut short.
    pub const DRAG_END: &str = "dragend";
    /// Two fingers on an element with `data-on~=gesture`, or a touchpad's
    /// pinch over it, began a gesture (SPEC §9.8).
    pub const GESTURE_START: &str = "gesturestart";
    /// The gesture's transform changed, at most once a frame (SPEC §9.8).
    pub const GESTURE: &str = "gesture";
    /// Fewer than two fingers are left, the touchpad's pinch ended, or the
    /// gesture was cut short (SPEC §9.8).
    pub const GESTURE_END: &str = "gestureend";
    /// The wheel or a touchpad's scroll over an element with
    /// `data-on~=wheel`, in CSS pixels, summed over a frame (SPEC §9.9).
    pub const WHEEL: &str = "wheel";
    /// While an element with a `data-release` is dragged, where a release
    /// would settle it changed (SPEC §9.11).
    pub const AIM: &str = "aim";
    /// A coast cut short (SPEC §9.11).
    pub const COAST_CANCEL: &str = "coastcancel";
    /// The wheel moving an element with `data-wheel="move"` came to rest
    /// and the host settled it (SPEC §9.11).
    pub const WHEEL_END: &str = "wheelend";
    /// An edit command, by its key or a menu, or a pick from the program's
    /// menu (SPEC §10.6, §10.7). It belongs to no surface.
    pub const COMMAND: &str = "command";
    /// A capability changed (SPEC §4). It belongs to no surface.
    pub const CAPS: &str = "caps";
    /// The user pressed, touched or scrolled with another kind of pointer
    /// than the program last heard of, or for the first time (SPEC §9). It
    /// belongs to no surface.
    pub const POINTER: &str = "pointer";
    /// A committed local route or action (SPEC §9.12).
    pub const MOTION: &str = "motion";
    /// A coalesced stage camera change (SPEC §9.12).
    pub const CAMERA: &str = "camera";
    /// A stage's move is over: the plan's or a scrub's (§9.14).
    pub const LANDED: &str = "landed";
    /// A direct swipe began in a cell zone (§9.13).
    pub const SWIPE_START: &str = "swipestart";
    /// Signed displacement from the start cell.
    pub const SWIPE: &str = "swipe";
    /// A direct swipe ended or was cancelled.
    pub const SWIPE_END: &str = "swipeend";
    /// All current kinds, including the optional input zone events.
    pub fn all() -> impl Iterator<Item = &'static str> {
        ALL.into_iter()
            .chain([SWIPE_START, SWIPE, SWIPE_END, LANDED])
    }
    /// Kinds in 0.13.0. Use [`all`] to include additions to 0.13.
    pub const ALL: [&str; 29] = [
        CLICK,
        CHANGE,
        INPUT,
        CARET,
        SUBMIT,
        PRESS,
        CONTEXT_MENU,
        AUX_CLICK,
        FOCUS,
        BLUR,
        FIT,
        HOVER,
        MOVE,
        VIEW,
        DRAG_START,
        DRAG,
        DRAG_END,
        GESTURE_START,
        GESTURE,
        GESTURE_END,
        WHEEL,
        AIM,
        COAST_CANCEL,
        WHEEL_END,
        MOTION,
        CAMERA,
        COMMAND,
        CAPS,
        POINTER,
    ];
}

/// The optional features a host may have (SPEC §4), which [`Caps::has`]
/// asks about.
pub mod feature {
    /// The pointer passes through the parts of a surface that take none (SPEC §9.3).
    pub const PASSTHROUGH: &str = "passthrough";
    /// It says where the pointer is, with hover events (SPEC §9.4).
    pub const HOVER: &str = "hover";
    /// It says that a click repeats one before it (SPEC §9).
    pub const COUNT: &str = "count";
    /// It keeps a program's menu, shows its levels and lets the user pick from it (SPEC §10.7).
    pub const MENU: &str = "menu";
    /// It draws a placement with `b=1` under the cells, a backdrop (SPEC §5.2).
    pub const BACKDROP: &str = "backdrop";
    /// It shows a drag, a gesture and a wheel locally while the program
    /// answers, and settles a release by the element's `data-release` (SPEC
    /// §9.11).
    pub const FEEDBACK: &str = "feedback";
    /// Retained sources and local stage transitions (SPEC §5.6).
    pub const MOTION: &str = "motion";
    /// Native cell surfaces in a stage (SPEC §5.6).
    pub const CELLS: &str = "cells";
    /// Rectangles of cells can take selected input (§9.13).
    pub const ZONES: &str = "zones";
    /// Input zones can take direct touchpad swipes (§9.13).
    pub const PAD_SWIPE: &str = "padswipe";
    /// A stage moves parts of the live cells and of placed surfaces, with
    /// [`CELLS`] (§9.14).
    pub const PARTS: &str = "parts";
    /// A placement with `keep=1` holds the keyboard through a finger's or
    /// a pen's press elsewhere, not a mouse's
    /// ([`Placement::keep_keyboard`](crate::Placement), SPEC §5.2, §10.1).
    pub const KEEP: &str = "keep";
    /// All current features, including optional input zones.
    pub fn all() -> impl Iterator<Item = &'static str> {
        ALL.into_iter().chain([ZONES, PAD_SWIPE, PARTS, KEEP])
    }
    /// Features in 0.13.0. Use [`all`] to include additions to 0.13.
    pub const ALL: [&str; 8] = [
        PASSTHROUGH,
        HOVER,
        COUNT,
        MENU,
        BACKDROP,
        FEEDBACK,
        MOTION,
        CELLS,
    ];
}

/// The error codes a host replies (SPEC §3.6).
pub mod code {
    /// An unknown action or op, a bad name, a missing key, a value out of range.
    pub const EINVAL: &str = "EINVAL";
    /// No surface of that name.
    pub const ENOENT: &str = "ENOENT";
    /// No element with that id; the detail is the id, or ids comma-separated.
    pub const ENOTARGET: &str = "ENOTARGET";
    /// The surface is detached (SPEC §5.5).
    pub const EDETACHED: &str = "EDETACHED";
    /// Over one of the host's limits (SPEC §13).
    pub const EQUOTA: &str = "EQUOTA";
    /// The host gave up on work over its time budget.
    pub const EBUDGET: &str = "EBUDGET";
    /// No terminal attached to check the command or lay its document out:
    /// a multiplexer kept it unchecked (SPEC §3.6, §5.2).
    pub const ENOTERM: &str = "ENOTERM";
    /// An `a=field` made against a revision the control has passed, or
    /// while an input method composes in it; the detail is the control's
    /// revision, in decimal (SPEC §6.4).
    pub const ESTALE: &str = "ESTALE";
    /// A query lists no version the host speaks; the detail is those it speaks (SPEC §4).
    pub const EVERSION: &str = "EVERSION";
    /// Every code this SDK knows.
    pub const ALL: [&str; 9] = [
        EINVAL, ENOENT, ENOTARGET, EDETACHED, EQUOTA, EBUDGET, ENOTERM, ESTALE, EVERSION,
    ];
}

/// The delta ops (SPEC §6.1), which [`Op::op`] names.
pub const OPS: [&str; 14] = [
    "morph", "inner", "replace", "append", "prepend", "before", "after", "remove", "attr",
    "unattr", "text", "var", "reveal", "scroll",
];
