//! What the host sends: replies, events and capabilities (SDK.md §3.9).
//!
//! Their bodies are msgpack maps (SPEC §3.3), each read whole as its type:
//! one that does not decode leaves absent what it would fill, and the
//! message stands (SDK.md §2.7).

use std::collections::BTreeMap;
use std::fmt;

use crate::control::Control;
use crate::msgpack::Value;

/// One hotty message, decoded (SDK.md §3.9): a reply or an event from the
/// host, or a command from a program (what a host, a relay or a test
/// decodes). Its control has no `m` or `o`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    /// The control, without `m` and `o`.
    pub control: Control,
    /// The payload, base64 and zlib undone.
    pub payload: Vec<u8>,
}

impl Message {
    /// A message from its control and payload.
    pub fn new(control: Control, payload: impl Into<Vec<u8>>) -> Message {
        Message {
            control,
            payload: payload.into(),
        }
    }

    /// A control key's value, or `None` when the message lacks it.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.control.get(key)
    }

    /// The action, `a`: `ok`, `err`, `ev`, or a program's command.
    pub fn action(&self) -> &str {
        self.control.action()
    }

    /// The payload as UTF-8 text, a character that is not UTF-8 replaced:
    /// a document's markup.
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(&self.payload)
    }

    /// The message as a reply (`a=ok` or `a=err`), or `None` when it is not one.
    pub fn reply(&self) -> Option<Reply> {
        let ok = match self.action() {
            "ok" => true,
            "err" => false,
            _ => return None,
        };
        let re = self.get("re").unwrap_or_default().to_owned();
        let mut r = Reply {
            ok,
            n: number(self.get("n")),
            surface: self.get("s").map(str::to_owned),
            cols: number(self.get("c")),
            rows: number(self.get("r")),
            op: number(self.get("i")),
            message: self.clone(),
            ..Reply::default()
        };
        if ok {
            if re == "q" {
                r.caps = body::read(&self.payload, &body::CAPS).map(|b| body::caps(&b, false));
            } else if re == "hit" {
                r.hit = body::read(&self.payload, &body::HIT).map(|b| HitCell {
                    t: body::str(&b, "t").unwrap_or_default(),
                    tx: b.get("tx").and_then(Value::as_int),
                    ty: b.get("ty").and_then(Value::as_int),
                });
            }
        } else if let Some(b) = body::read(&self.payload, &body::ERROR) {
            r.code = body::str(&b, "code");
            r.detail = body::str(&b, "detail");
        }
        r.re = re;
        Some(r)
    }

    /// The message as an event (`a=ev`), or `None` when it is not one. Its
    /// detail is read by its kind (SDK.md §3.9): a field named `value` in a
    /// form's `submit` is in `fields`, and nowhere else.
    pub fn event(&self) -> Option<Event> {
        if self.action() != "ev" {
            return None;
        }
        let kind = self.get("e").unwrap_or_default().to_owned();
        let d = body::detail(&kind).and_then(|t| body::read(&self.payload, t));
        let d = d.as_ref();
        let k = kind.as_str();
        let str_of = |key| d.and_then(|d| body::str(d, key));
        let int_of = |key| d.and_then(|d| d.get(key)).and_then(Value::as_int);
        let mut e = Event {
            surface: self.get("s").map(str::to_owned),
            target: self.get("t").unwrap_or_default().to_owned(),
            message: self.clone(),
            ..Event::default()
        };
        if matches!(k, "click" | "auxclick" | "change" | "input") {
            e.value = str_of("value");
        }
        if k == "change" {
            e.checked = d.and_then(|d| d.get("checked")).and_then(Value::as_bool);
        }
        if matches!(
            k,
            "change" | "input" | "caret" | "motion" | "camera" | "landed"
        ) {
            e.rev = int_of("rev");
        }
        if matches!(k, "input" | "caret") {
            e.sel = d.and_then(|d| body::sel(d.get("sel")?));
        }
        if k == "submit" {
            e.fields = d.and_then(|d| body::fields(d.get("fields")?));
        }
        let float_of = |key| d.and_then(|d| d.get(key)).and_then(Value::as_float);
        let bool_of = |key| d.and_then(|d| d.get(key)).and_then(Value::as_bool);
        let pair = |key| match d.and_then(|d| d.get(key))?.as_array()? {
            [x, y] => Some(Vec2 {
                x: x.as_float()?,
                y: y.as_float()?,
            }),
            _ => None,
        };
        if matches!(k, "motion" | "camera") {
            e.camera = d.and_then(|body| {
                let [x, y, scale] = body.get("camera")?.as_array()? else {
                    return None;
                };
                Some([x.as_float()?, y.as_float()?, scale.as_float()?])
            });
        }
        if k == "camera" {
            e.phase = str_of("phase");
        }
        if k == "motion" {
            e.travel = pair("travel");
            e.drop = str_of("drop");
        }
        if matches!(
            k,
            "click"
                | "press"
                | "contextmenu"
                | "auxclick"
                | "dragstart"
                | "drag"
                | "dragend"
                | "gesturestart"
                | "wheel"
                | "move"
        ) {
            e.mods = int_of("mods")
                .and_then(|m| u32::try_from(m).ok())
                .unwrap_or(0);
        }
        if matches!(
            k,
            "click"
                | "press"
                | "contextmenu"
                | "dragstart"
                | "gesturestart"
                | "wheel"
                | "move"
                | "swipestart"
                | "swipe"
                | "swipeend"
                | "pointer"
        ) {
            e.pointer = str_of("pointer").unwrap_or_default();
        }
        if matches!(k, "dragstart" | "drag" | "dragend") {
            e.finger = int_of("finger").and_then(|f| u32::try_from(f).ok());
        }
        e.cut = matches!(k, "dragend" | "swipeend" | "gestureend" | "camera")
            && bool_of("cut") == Some(true);
        if matches!(k, "press" | "auxclick" | "dragstart") {
            e.button = int_of("button").and_then(|b| u32::try_from(b).ok());
            if k == "dragstart" && e.button.is_none() {
                e.button = Some(crate::BUTTON_PRIMARY);
            }
        }
        if matches!(
            k,
            "press" | "contextmenu" | "auxclick" | "swipestart" | "swipe" | "swipeend"
        ) {
            e.c = int_of("c");
            e.r = int_of("r");
        }
        if matches!(k, "click" | "press" | "contextmenu" | "auxclick") {
            e.area = d.and_then(|d| body::area(d.get("area")?));
            let (x, y) = (int_of("x"), int_of("y"));
            e.step = (x.is_some() || y.is_some()).then_some(Step { x, y });
        }
        if matches!(k, "click" | "auxclick") {
            e.link = str_of("href").map(|href| Link {
                href,
                url: str_of("url"),
            });
        }
        if matches!(
            k,
            crate::kind::DRAG_END
                | crate::kind::GESTURE_END
                | crate::kind::WHEEL_END
                | crate::kind::SWIPE_START
                | crate::kind::SWIPE
                | crate::kind::SWIPE_END
                | crate::kind::COAST_CANCEL
        ) {
            e.translation = pair("translation");
        }
        if matches!(
            k,
            crate::kind::DRAG_END
                | crate::kind::GESTURE_END
                | crate::kind::WHEEL_END
                | crate::kind::AIM
        ) {
            e.to = str_of("to").unwrap_or_default();
        }
        match k {
            crate::kind::DRAG_END | crate::kind::SWIPE_END => e.velocity = pair("velocity"),
            crate::kind::GESTURE_END => e.origin = pair("origin"),
            crate::kind::WHEEL => e.offset = pair("offset"),
            _ => {}
        }
        match k {
            "click" => {
                e.count = Some(
                    int_of("count")
                        .filter(|&n| n > 1)
                        .and_then(|n| u32::try_from(n).ok())
                        .unwrap_or(1),
                );
            }
            "fit" => {
                e.fit_rows = int_of("r")
                    .filter(|&r| r >= 1)
                    .and_then(|r| u32::try_from(r).ok())
            }
            "dragstart" | "drag" | "dragend" => {
                if let (Some(c), Some(r)) = (int_of("c"), int_of("r")) {
                    e.drag = Some(Drag {
                        c,
                        r,
                        x: int_of("x"),
                        y: int_of("y"),
                        tx: int_of("tx"),
                        ty: int_of("ty"),
                        points: d
                            .and_then(|d| body::points(d.get("pts")?))
                            .unwrap_or_default(),
                        pressure: d
                            .and_then(|d| d.get("pressure")?.as_array())
                            .map(|a| a.iter().filter_map(Value::as_float).collect())
                            .unwrap_or_default(),
                    });
                }
            }
            "gesturestart" | "gesture" | "gestureend" => {
                if let (Some(c), Some(r)) = (int_of("c"), int_of("r")) {
                    e.gesture = Some(Gesture {
                        c,
                        r,
                        x: int_of("x"),
                        y: int_of("y"),
                        scale: float_of("scale").unwrap_or(1.0),
                        // `angle` is what a session before 0.12 calls it.
                        rotation: float_of("rotation")
                            .or_else(|| float_of("angle"))
                            .unwrap_or(0.0),
                        fingers: int_of("fingers")
                            .and_then(|f| u32::try_from(f).ok())
                            .unwrap_or(0),
                    });
                }
            }
            "wheel" => {
                if let (Some(c), Some(r)) = (int_of("c"), int_of("r")) {
                    e.wheel = Some(Wheel {
                        dx: float_of("dx").unwrap_or(0.0),
                        dy: float_of("dy").unwrap_or(0.0),
                        c,
                        r,
                        x: int_of("x"),
                        y: int_of("y"),
                        precise: bool_of("precise") == Some(true),
                    });
                }
            }
            "hover" => {
                let out = d.and_then(|d| d.get("out")).and_then(Value::as_bool) == Some(true);
                e.hover = if out {
                    Some(Hover {
                        c: None,
                        r: None,
                        out: true,
                    })
                } else if let (Some(c), Some(r)) = (int_of("c"), int_of("r")) {
                    Some(Hover {
                        c: Some(c),
                        r: Some(r),
                        out: false,
                    })
                } else {
                    None
                };
            }
            "move" => {
                e.move_ = if bool_of("out") == Some(true) {
                    Some(Move {
                        out: true,
                        ..Move::default()
                    })
                } else if let (Some(c), Some(r)) = (int_of("c"), int_of("r")) {
                    Some(Move {
                        c: Some(c),
                        r: Some(r),
                        x: int_of("x"),
                        y: int_of("y"),
                        out: false,
                    })
                } else {
                    None
                };
            }
            "view" => e.view = d.map(body::view),
            "command" => {
                e.command = str_of("name").map(|name| {
                    let text = str_of("text");
                    Command {
                        name,
                        key: str_of("key").unwrap_or_default(),
                        has_text: text.is_some(),
                        text: text.unwrap_or_default(),
                        times: int_of("times")
                            .filter(|&n| n > 1)
                            .map_or(1, |n| u32::try_from(n).unwrap_or(u32::MAX)),
                    }
                })
            }
            "caps" => e.changed = d.map(|d| body::caps(d, true)),
            _ => {}
        }
        e.kind = kind;
        Some(e)
    }
}

/// A control value as a number: `None` when it is not one, digits only.
fn number<T: std::str::FromStr>(v: Option<&str>) -> Option<T> {
    let v = v?;
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse().ok()
}

/// The host's answer to a command (SPEC §3.6).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    /// `a=ok`.
    pub ok: bool,
    /// The action answered (`re`): `doc`, `place`, `q`, …; empty when absent.
    pub re: String,
    /// The command's number (`n`), when it had one.
    pub n: Option<u64>,
    /// The surface the command named (`s`), when it named one.
    pub surface: Option<String>,
    /// A placement's columns (`c`), in a reply to `place`.
    pub cols: Option<u32>,
    /// A placement's rows (`r`), in a reply to `place`: with `r=auto`, the rows the host chose.
    pub rows: Option<u32>,
    /// The index of the op at fault (`i`), from 0, in an error answering a delta (SPEC §6.1).
    pub op: Option<u32>,
    /// What went wrong, when not ok: absent when the body has none, or does not decode.
    pub code: Option<String>,
    /// The error's detail, when its body has one.
    pub detail: Option<String>,
    /// The capabilities: the body of an ok reply to `q`, when it decodes.
    pub caps: Option<Caps>,
    /// What a cell holds: the body of an ok reply to `hit`, when it decodes
    /// (SPEC §9.7).
    pub hit: Option<HitCell>,
    /// The reply as it came.
    pub message: Message,
}

impl Reply {
    /// The reply as an error, or `None` when it is ok (SDK.md §3.9's `Err`).
    pub fn err(&self) -> Option<Error> {
        if self.ok {
            return None;
        }
        Some(Error {
            code: self.code.clone().unwrap_or_default(),
            detail: self.detail.clone().unwrap_or_default(),
            re: self.re.clone(),
            surface: self.surface.clone(),
            op: self.op,
        })
    }
}

/// What a cell of a surface holds (SPEC §9.7): the element a drag would
/// name there, and its steps where it has them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HitCell {
    /// The element's id, empty when there is none.
    pub t: String,
    /// The horizontal step in the target, absent where it has none.
    pub tx: Option<i64>,
    /// The vertical step in the target, absent where it has none.
    pub ty: Option<i64>,
}

/// An error reply (SPEC §3.6) as an error: what was refused and why,
/// `hotty: delta card: ENOTARGET (go)`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Error {
    /// `EINVAL`, `ENOENT`, … ([`code`](crate::code)); empty when the host gave none.
    pub code: String,
    /// The detail; empty when the host gave none.
    pub detail: String,
    /// The action answered.
    pub re: String,
    /// The surface the command named.
    pub surface: Option<String>,
    /// The index of the op at fault, in an error answering a delta.
    pub op: Option<u32>,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "hotty: {}",
            if self.re.is_empty() { "?" } else { &self.re }
        )?;
        if let Some(s) = self.surface.as_deref().filter(|s| !s.is_empty()) {
            write!(f, " {s}")?;
        }
        write!(
            f,
            ": {}",
            if self.code.is_empty() {
                "error"
            } else {
                &self.code
            }
        )?;
        if let Some(i) = self.op {
            write!(f, " at op {i}")?;
        }
        if !self.detail.is_empty() {
            write!(f, " ({})", self.detail)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// What the user did in a surface (SPEC §9). Its detail is read by its kind
/// (SDK.md §3.9): each field is `None` where the event does not carry it,
/// or its detail does not decode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    /// The surface (`s`); `None` for `command`, `caps` and `pointer`, which belong to none.
    pub surface: Option<String>,
    /// The kind (`e`), one of [`kind`](crate::kind) or one this SDK does not know, as it came.
    pub kind: String,
    /// The id of the element that reported (`t`); empty when absent.
    pub target: String,
    /// `value`: a `click`'s, `auxclick`'s, `change`'s or `input`'s.
    pub value: Option<String>,
    /// `checked`: a `change`'s of a checkbox or radio button.
    pub checked: Option<bool>,
    /// `rev`: the control's revision (SPEC §6.4), a `change`'s, `input`'s
    /// or `caret`'s, which [`set_field`](crate::set_field) sends back.
    /// A stage event instead reports its plan revision (SPEC §9.12).
    pub rev: Option<i64>,
    /// Displacement in CSS pixels on a motion commit.
    pub travel: Option<Vec2>,
    /// Drop token on a motion commit, empty for an ordinary action.
    pub drop: Option<String>,
    /// Local stage camera as [x, y, scale] (SPEC §9.12).
    pub camera: Option<[f64; 3]>,
    /// `phase`: what has the stage's camera, a `camera`'s (SPEC §9.12):
    /// `held` while the user holds it, `coast` while it moves on by itself,
    /// `rest` otherwise, or a later value as it came. A plan that answers a
    /// `camera` is best sent at `rest`. None from a host from before it, and
    /// for a wheel whose stop the host can't tell.
    pub phase: Option<String>,
    /// `sel`: the selection, its anchor then its caret, in bytes of the
    /// value's UTF-8 (SPEC §6.4): an `input`'s with `data-on~=caret`, and
    /// a `caret`'s.
    pub sel: Option<(i64, i64)>,
    /// `fields`: a `submit`'s, the pairs of a name and a value, in order (SPEC §9).
    pub fields: Option<Vec<(String, String)>>,
    /// `mods`: the modifier bits ([`MOD_SHIFT`](crate::MOD_SHIFT), …), 0 when absent.
    pub mods: u32,
    /// `href` and `url`: a `click` or `auxclick` on a link.
    pub link: Option<Link>,
    /// `r`: a `fit`'s rows.
    pub fit_rows: Option<u32>,
    /// Where a drag's pointer is: `dragstart`, `drag`, `dragend`.
    pub drag: Option<Drag>,
    /// Where a `hover` says the pointer is.
    pub hover: Option<Hover>,
    /// Where a `move` says the pointer is over its element, or that it left
    /// (SPEC §9.4); its modifier keys are [`Event::mods`] and its kind of
    /// pointer [`Event::pointer`]. `Move` in SDK.md, `move` being a Rust
    /// keyword.
    pub move_: Option<Move>,
    /// `x` and `y`: the pointer's step in `t`, for a `t` with `data-steps`,
    /// on a pointer's `click`, `press`, `auxclick` and `contextmenu` (SPEC
    /// §9, *Steps*): where a tap or a right click landed. `None` where the
    /// detail has neither, as from the keyboard.
    pub step: Option<Step>,
    /// `area`: the element's cells on a `click`, `press`, `contextmenu` or
    /// `auxclick` (SPEC §9).
    pub area: Option<Area>,
    /// `button`: the DOM's button number on an `auxclick` or a `dragstart`,
    /// and on a `press` where present, as an 0.8 host sent it for its
    /// secondary press (SPEC §9). A `dragstart` whose detail has none uses
    /// [`BUTTON_PRIMARY`](crate::BUTTON_PRIMARY).
    pub button: Option<u32>,
    /// `c`: the pointer's column on a `contextmenu` and at an `auxclick`'s
    /// release, and on a `press` where present, as `button` is; from 0 at
    /// the surface's left. May be negative. A swipe keeps its original screen column.
    pub c: Option<i64>,
    /// `r`: the pointer's row on the same events as [`Event::c`].
    pub r: Option<i64>,
    /// `count`: a `click`'s place in its run of clicks (SPEC §9), 2 for the
    /// second click of a double click; 1 for a click whose detail has none;
    /// `None` for any other kind.
    pub count: Option<u32>,
    /// Which elements are in view: a `view`'s.
    pub view: Option<View>,
    /// A `command`'s detail (SPEC §10.6, §10.7), as [`Event::command`] reads it.
    pub command: Option<Command>,
    /// A `caps` event's capabilities that changed, as [`Event::changed`] reads them.
    pub changed: Option<Caps>,
    /// `pointer`: the kind of pointer that made a `click`, `press`,
    /// `contextmenu`, `dragstart`, `gesturestart`, `wheel` or `move`, and
    /// the kind a `pointer` event says the user moved to (SPEC §9):
    /// `"mouse"`, `"pen"`, `"touch"` ([`POINTER_MOUSE`](crate::POINTER_MOUSE),
    /// …) or a later kind, as it came, which a program takes as the mouse.
    /// Empty when absent: from the keyboard, and on what follows a
    /// `dragstart` or a `gesturestart`.
    pub pointer: String,
    /// `finger`: a touch's drag's finger, the lowest number no finger down
    /// held when it touched, 0 for the first (SPEC §9.1); `None` for a
    /// mouse's or a pen's drag. A program pairs a drag's events by
    /// `surface` and `finger`.
    pub finger: Option<u32>,
    /// `cut`: a `dragend` that something other than the release or the
    /// lift ended (§9.1), a cancelled zone swipe or gesture (§9.13), or a
    /// `camera` at rest because its input was cancelled, not let go (§9.12).
    /// False when absent.
    pub cut: bool,
    /// A `gesturestart`'s, `gesture`'s or `gestureend`'s centre and
    /// transform (SPEC §9.8); `None` when the detail has no `c` or `r`.
    pub gesture: Option<Gesture>,
    /// A `wheel`'s pixels and place (SPEC §9.9); `None` when the detail has
    /// no `c` or `r`.
    pub wheel: Option<Wheel>,
    /// `translation`: how far, across and down, in CSS pixels: on a
    /// `dragend` the pointer's from the press (SPEC §9.1), on a
    /// `gestureend` the centre's from the start (§9.8), on a `wheelend`
    /// the wheel's moves and on a `coastcancel` where the coast stopped
    /// (§9.11). A swipe gives the total from the start (§9.13).
    pub translation: Option<Vec2>,
    /// `velocity`: how fast the pointer moved when it was let go, in CSS
    /// pixels per millisecond; a `dragend`'s.
    pub velocity: Option<Vec2>,
    /// `origin`: a `gestureend`'s, where the centre was at
    /// `gesturestart`, in CSS pixels from the top left of the element's
    /// border box as the document lays it out (SPEC §9.8).
    pub origin: Option<Vec2>,
    /// `offset`: a `wheel`'s over an element with `data-wheel`,
    /// the pointer in CSS pixels from the top left of its border box
    /// (SPEC §9.11).
    pub offset: Option<Vec2>,
    /// `to`: where a release settles, on a `dragend`, a `gestureend` or a
    /// `wheelend`, or where a drag aims, on an `aim`, as the
    /// document wrote it (SPEC §9.11); empty when absent.
    pub to: String,
    /// The event as it came: an event of a kind this SDK does not know has its detail in the payload.
    pub message: Message,
}

impl Event {
    /// A `command`'s detail (SPEC §10.6, §10.7); `None` when it has no `name`.
    pub fn command(&self) -> Option<&Command> {
        self.command.as_ref()
    }

    /// A `caps` event's capabilities that changed (SPEC §4): only the fields
    /// the detail has. [`Caps::merge`] folds them in.
    pub fn changed(&self) -> Option<&Caps> {
        self.changed.as_ref()
    }
}

/// The kind a program takes a `pointer` as (SPEC §9, SDK.md §4.8): one it
/// knows as itself, and any other, none included, as the mouse.
pub(crate) fn pointer_kind(kind: &str) -> &'static str {
    match kind {
        crate::POINTER_PEN => crate::POINTER_PEN,
        crate::POINTER_TOUCH => crate::POINTER_TOUCH,
        _ => crate::POINTER_MOUSE,
    }
}

/// A clicked link (SPEC §9).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    /// The href, as the document has it.
    pub href: String,
    /// The href resolved against the document's base URL; `None` when it
    /// resolves to nothing outside the document.
    pub url: Option<String>,
}

/// Where a drag's pointer is (SPEC §9.1); the modifier keys held are the
/// event's `mods`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drag {
    /// The surface's column under the pointer, from 0 at its top left (not
    /// its window's); it goes on past its edges.
    pub c: i64,
    /// The surface's row under the pointer.
    pub r: i64,
    /// The step along the dragged element's width, for an element with `data-steps`.
    pub x: Option<i64>,
    /// The step down the dragged element's height.
    pub y: Option<i64>,
    /// The step along `t`'s width, for a `t` with `drop` and `data-steps`.
    pub tx: Option<i64>,
    /// The step down `t`'s height.
    pub ty: Option<i64>,
    /// `pts`: a precise drag's points (an element with `path` beside
    /// `drag`, SPEC §9.1), every move the platform reported since the
    /// event before, oldest first, the last at `x` and `y`; none where the
    /// detail has none, as on a `dragstart`, and from a 0.10 host.
    pub points: Vec<Point>,
    /// `pressure`: a pen's pressure at each of [`Drag::points`], from 0 to
    /// 1; none for a mouse's or a touch's drag, or a host that cannot read
    /// it.
    pub pressure: Vec<f64>,
}

/// A pair of CSS pixels, across and down: what a `translation`, a
/// `velocity`, an `origin` and an `offset` hold (SDK.md §3.9).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec2 {
    /// Across, positive to the right.
    pub x: f64,
    /// Down, positive down.
    pub y: f64,
}

/// One move of a precise drag (SPEC §9.1): its steps in the element
/// dragged, 0 along an axis without steps, and when.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    /// The step along the element's width.
    pub x: i64,
    /// The step down the element's height.
    pub y: i64,
    /// The whole milliseconds since the drag's press, a touch's touch-down:
    /// counted from the start, never from the point before, so a brush whose
    /// width follows its speed reads it.
    pub ms: i64,
}

/// Where a `move` says the pointer is over an element with `move` in its
/// `data-on`, with no button held, or that it left (SPEC §9.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Move {
    /// The surface's column under the pointer, counted as a drag's is;
    /// `None` when out.
    pub c: Option<i64>,
    /// The surface's row under the pointer; `None` when out.
    pub r: Option<i64>,
    /// The pointer's step along the element's width, for an element with
    /// `data-steps`.
    pub x: Option<i64>,
    /// The pointer's step down the element's height.
    pub y: Option<i64>,
    /// The pointer left the element: onto another, the cells, another
    /// window, or a button was pressed.
    pub out: bool,
}

/// The pointer's step in the element of a `click`, a `press`, an
/// `auxclick` or a `contextmenu`, for an element with `data-steps` (SPEC
/// §9, *Steps*), measured as a drag's are: at the release for a click, a
/// tap's at its lift.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Step {
    /// The step along the element's width; `None` where the detail has none.
    pub x: Option<i64>,
    /// The step down the element's height.
    pub y: Option<i64>,
}

/// A gesture's centre and its transform since the start (SPEC §9.8): what
/// `gesturestart`, `gesture` and `gestureend` carry. Each `gesture` has the
/// whole transform, never a step.
#[derive(Clone, Debug, PartialEq)]
pub struct Gesture {
    /// The surface's column under the fingers' centre, counted as a drag's
    /// is (SPEC §9.1); in `gesturestart`, where they were when the second
    /// touched.
    pub c: i64,
    /// The surface's row under the centre.
    pub r: i64,
    /// The centre's step along the element's width, for an element with
    /// `data-steps`.
    pub x: Option<i64>,
    /// The centre's step down the element's height.
    pub y: Option<i64>,
    /// The fingers' spread over their spread at the start: 2 for twice as
    /// far apart; 1 when absent, as at the start.
    pub scale: f64,
    /// How far they turned since the start, in degrees, clockwise, counted
    /// on past a whole turn; 0 when absent.
    pub rotation: f64,
    /// How many fingers are down; `gestureend` counts the one that lifted.
    pub fingers: u32,
}

impl Default for Gesture {
    /// A gesture at its start: at cell 0, 0, scale 1, rotation 0, no fingers.
    fn default() -> Gesture {
        Gesture {
            c: 0,
            r: 0,
            x: None,
            y: None,
            scale: 1.0,
            rotation: 0.0,
            fingers: 0,
        }
    }
}

/// A wheel over an element that takes it (SPEC §9.9): what a `wheel`
/// carries.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wheel {
    /// The CSS pixels the wheel would have scrolled across, positive to the
    /// right, summed over a frame.
    pub dx: f64,
    /// The CSS pixels down, positive down.
    pub dy: f64,
    /// The surface's column under the pointer, counted as a drag's is.
    pub c: i64,
    /// The surface's row under the pointer.
    pub r: i64,
    /// The pointer's step along the element's width, for an element with
    /// `data-steps`.
    pub x: Option<i64>,
    /// The pointer's step down the element's height.
    pub y: Option<i64>,
    /// The device scrolls by pixels, a touchpad's or a free wheel's, not by
    /// a wheel's notches; false when absent. A canvas pans on a precise
    /// wheel and zooms on notches, or with Ctrl.
    pub precise: bool,
}

/// Where a `hover` event says the pointer is (SPEC §9.4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hover {
    /// The surface's column under the pointer; `None` when out.
    pub c: Option<i64>,
    /// The surface's row under the pointer; `None` when out.
    pub r: Option<i64>,
    /// The pointer left the window.
    pub out: bool,
}

/// The cells an element covers, as a click, a press or a view reports them
/// (SPEC §9): from 0 at the surface's top left cell. An element partly
/// clipped or scrolled away reports its whole area, so `c` and `r` may be
/// negative or past the surface.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Area {
    /// The first column.
    pub c: i64,
    /// The first row.
    pub r: i64,
    /// The columns.
    pub w: i64,
    /// The rows.
    pub h: i64,
}

/// Which elements are in view, and whether the document shows its end (SPEC §9.5).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// Each element with `data-on~=view` and an id that is in view, by its
    /// id, with its cells.
    pub areas: BTreeMap<String, Area>,
    /// The document's root is scrolled as far down as it goes.
    pub at_end: bool,
}

/// An edit command, or a pick from the program's menu (SPEC §10.6, §10.7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    /// `copy`, `cut`, `paste`, `undo`, `redo` or `select-all`, or a menu item's name.
    pub name: String,
    /// The key that sent it, as SPEC §10.4 names it; empty from a menu.
    pub key: String,
    /// A paste's text; empty when it has none ([`Command::has_text`]).
    pub text: String,
    /// Whether `text` is there.
    pub has_text: bool,
    /// `times`: the key presses a held key's repeats merged into this one
    /// stand for (SPEC §10.6), on a paced stream ([`Edit::pace`](crate::Edit::pace));
    /// 1 where the detail has none, never 0. A program does the command
    /// `times` times, or what that many would do.
    pub times: u32,
}

impl Default for Command {
    /// A command of no name, typed once.
    fn default() -> Command {
        Command {
            name: String::new(),
            key: String::new(),
            text: String::new(),
            has_text: false,
            times: 1,
        }
    }
}

/// A cell's size in CSS pixels (SPEC §5.3).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CellCss {
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

/// What a host says about itself in its reply to a query (SPEC §4), and,
/// with only the fields that changed, in a `caps` event
/// ([`Event::changed`]). Each field is `None` when the host did not send it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caps {
    /// The protocol version the host answers in: one
    /// of [`VERSIONS`](crate::VERSIONS), which the host speaks from then on.
    pub v: Option<String>,
    /// A cell's size in CSS pixels (`cellcss`).
    pub cell_css: Option<CellCss>,
    /// Device pixels per CSS pixel: a hint for the resolution of images.
    pub scale: Option<f64>,
    /// The terminal's colour scheme: `"dark"` or `"light"`.
    pub scheme: Option<String>,
    /// The modifier `mod` stands for in bindings, `"ctrl"` or `"super"`
    /// (SPEC §10.4): the capabilities' `mod`, a Rust keyword.
    pub modifier: Option<String>,
    /// The optional features the host has ([`feature`](crate::feature)).
    pub features: Option<Vec<String>>,
    /// The host's limits, such as `surfaces` (a count), `resources` and
    /// `message` (bytes) (SPEC §13).
    pub limits: Option<BTreeMap<String, i64>>,
    /// The host's network policy, from directive to the sources it allows (SPEC §7.2).
    pub net: Option<BTreeMap<String, Vec<String>>>,
    /// The host's edit shortcuts, from each action to its keys, in the
    /// order it sent them (SPEC §10.2); a host that reports them takes edit
    /// commands (SPEC §10.6).
    pub edit: Option<Vec<(String, Vec<String>)>>,
    /// A name for the implementation, when it gives one.
    pub host: Option<String>,
    /// The implementation's version, with `host`.
    pub version: Option<String>,
}

impl Caps {
    /// Whether the host has an optional feature (SPEC §4), one of
    /// [`feature`](crate::feature)'s names. Everything else a host of the
    /// session's version does.
    pub fn has(&self, feature: &str) -> bool {
        self.features
            .as_deref()
            .is_some_and(|f| f.iter().any(|x| x == feature))
    }

    /// Whether the terminal's colour scheme is light.
    pub fn light(&self) -> bool {
        self.scheme.as_deref() == Some("light")
    }

    /// A limit the host reported, such as `surfaces` (SPEC §13).
    pub fn limit(&self, name: &str) -> Option<i64> {
        self.limits.as_ref()?.get(name).copied()
    }

    /// These capabilities with the fields a `caps` event changed in place of
    /// their own, and without those it empties: a field that became absent
    /// comes as `{}`, `[]` or `""` (SPEC §9).
    ///
    /// In a `caps` event's [`changed`](Event::changed) capabilities, a
    /// `cellcss` the host emptied, or sent without its `w` or `h`, is a
    /// zero [`CellCss`], which merging makes absent.
    #[must_use]
    pub fn merge(&self, changed: &Caps) -> Caps {
        fn put<T: Clone>(to: &mut Option<T>, from: &Option<T>, empty: impl Fn(&T) -> bool) {
            if let Some(v) = from {
                *to = (!empty(v)).then(|| v.clone());
            }
        }
        let mut c = self.clone();
        put(&mut c.v, &changed.v, String::is_empty);
        put(&mut c.cell_css, &changed.cell_css, |x| {
            *x == CellCss::default()
        });
        put(&mut c.scale, &changed.scale, |_| false);
        put(&mut c.scheme, &changed.scheme, String::is_empty);
        put(&mut c.modifier, &changed.modifier, String::is_empty);
        put(&mut c.features, &changed.features, Vec::is_empty);
        put(&mut c.limits, &changed.limits, BTreeMap::is_empty);
        put(&mut c.net, &changed.net, BTreeMap::is_empty);
        put(&mut c.edit, &changed.edit, Vec::is_empty);
        put(&mut c.host, &changed.host, String::is_empty);
        put(&mut c.version, &changed.version, String::is_empty);
        c
    }

    /// The names of the fields these capabilities have, as a host's body
    /// names them (`cellcss`, `mod`): for a `caps` event's
    /// [`changed`](Event::changed) capabilities, what changed.
    pub fn fields(&self) -> Vec<&'static str> {
        [
            ("v", self.v.is_some()),
            ("cellcss", self.cell_css.is_some()),
            ("scale", self.scale.is_some()),
            ("scheme", self.scheme.is_some()),
            ("mod", self.modifier.is_some()),
            ("features", self.features.is_some()),
            ("limits", self.limits.is_some()),
            ("net", self.net.is_some()),
            ("edit", self.edit.is_some()),
            ("host", self.host.is_some()),
            ("version", self.version.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, has)| has.then_some(name))
        .collect()
    }
}

/// The types of a host's bodies (SPEC §3.3): an error's (§3.6), the
/// capabilities (§4), and each event kind's detail (§9). A body is read
/// whole as its type (SDK.md §3.9): one msgpack map that [`msgpack::read`]
/// takes, each field its type names of that type, and any other field of
/// any type.
mod body {
    use std::collections::BTreeMap;

    use super::{Area, Caps, CellCss, Point, View};
    use crate::msgpack::{self, Value};

    /// A field's type: one of SPEC §3.3's four, an array of a type, an
    /// array of so many values of their types, a map by its fields' types,
    /// or a map of any names to a type.
    pub(super) enum Ty {
        Int,
        Float,
        Str,
        Bool,
        Array(&'static Ty),
        Tuple(&'static [Ty]),
        Map(&'static [(&'static str, Ty)]),
        Each(&'static Ty),
    }

    use Ty::{Array, Bool, Each, Float, Int, Map, Str, Tuple};

    pub(super) const ERROR: Ty = Map(&[("code", Str), ("detail", Str)]);
    pub(super) const HIT: Ty = Map(&[("t", Str), ("tx", Int), ("ty", Int)]);

    const STRS: Ty = Array(&Str);

    pub(super) const CAPS: Ty = Map(&[
        ("v", Str),
        ("cellcss", Map(&[("w", Float), ("h", Float)])),
        ("scale", Float),
        ("scheme", Str),
        ("mod", Str),
        ("features", STRS),
        ("limits", Each(&Int)),
        ("net", Each(&STRS)),
        ("edit", Each(&STRS)),
        ("host", Str),
        ("version", Str),
    ]);

    const AREA: Ty = Map(&[("c", Int), ("r", Int), ("w", Int), ("h", Int)]);

    /// A precise drag's points, each `[x, y, ms]` (SPEC §9.1).
    const PTS: Ty = Array(&Tuple(&[Int, Int, Int]));
    const PRESSURE: Ty = Array(&Float);
    /// A `Vec2`: two floats (SDK.md §3.9).
    const PAIR: Ty = Tuple(&[Float, Float]);

    const DRAG: Ty = Map(&[
        ("c", Int),
        ("r", Int),
        ("mods", Int),
        ("x", Int),
        ("y", Int),
        ("tx", Int),
        ("ty", Int),
        ("finger", Int),
        ("pts", PTS),
        ("pressure", PRESSURE),
    ]);

    const GESTURE: Ty = Map(&[
        ("c", Int),
        ("r", Int),
        ("x", Int),
        ("y", Int),
        ("fingers", Int),
        ("scale", Float),
        ("rotation", Float),
        ("angle", Float),
        ("translation", PAIR),
        ("cut", Bool),
        ("origin", PAIR),
        ("to", Str),
    ]);

    /// The type of a kind's detail; `None` for a kind whose detail this SDK
    /// does not read.
    pub(super) fn detail(kind: &str) -> Option<&'static Ty> {
        Some(match kind {
            "click" => &Map(&[
                ("value", Str),
                ("href", Str),
                ("url", Str),
                ("area", AREA),
                ("mods", Int),
                ("count", Int),
                ("pointer", Str),
                ("x", Int),
                ("y", Int),
            ]),
            "press" => &Map(&[
                ("area", AREA),
                ("mods", Int),
                ("button", Int),
                ("c", Int),
                ("r", Int),
                ("pointer", Str),
                ("x", Int),
                ("y", Int),
            ]),
            "contextmenu" => &Map(&[
                ("area", AREA),
                ("mods", Int),
                ("c", Int),
                ("r", Int),
                ("pointer", Str),
                ("x", Int),
                ("y", Int),
            ]),
            "auxclick" => &Map(&[
                ("value", Str),
                ("href", Str),
                ("url", Str),
                ("area", AREA),
                ("mods", Int),
                ("button", Int),
                ("c", Int),
                ("r", Int),
                ("x", Int),
                ("y", Int),
            ]),
            "motion" => &Map(&[
                ("rev", Int),
                ("travel", PAIR),
                ("drop", Str),
                ("camera", Tuple(&[Float, Float, Float])),
            ]),
            "camera" => &Map(&[
                ("rev", Int),
                ("camera", Tuple(&[Float, Float, Float])),
                ("phase", Str),
                ("cut", Bool),
            ]),
            "landed" => &Map(&[("rev", Int)]),
            "change" => &Map(&[("checked", Bool), ("value", Str), ("rev", Int)]),
            "input" => &Map(&[("value", Str), ("rev", Int), ("sel", Array(&Int))]),
            "caret" => &Map(&[("sel", Array(&Int)), ("rev", Int)]),
            "submit" => &Map(&[("fields", Array(&STRS))]),
            "fit" => &Map(&[("r", Int)]),
            "dragstart" => &Map(&[
                ("c", Int),
                ("r", Int),
                ("mods", Int),
                ("x", Int),
                ("y", Int),
                ("tx", Int),
                ("ty", Int),
                ("finger", Int),
                ("button", Int),
                ("pointer", Str),
            ]),
            "drag" => &DRAG,
            "dragend" => &Map(&[
                ("c", Int),
                ("r", Int),
                ("mods", Int),
                ("x", Int),
                ("y", Int),
                ("tx", Int),
                ("ty", Int),
                ("finger", Int),
                ("cut", Bool),
                ("pts", PTS),
                ("pressure", PRESSURE),
                ("translation", PAIR),
                ("velocity", PAIR),
                ("to", Str),
            ]),
            "gesturestart" => &Map(&[
                ("c", Int),
                ("r", Int),
                ("x", Int),
                ("y", Int),
                ("fingers", Int),
                ("scale", Float),
                ("rotation", Float),
                ("angle", Float),
                ("mods", Int),
                ("pointer", Str),
            ]),
            "swipestart" | "swipe" | "swipeend" => &Map(&[
                ("c", Int),
                ("r", Int),
                ("pointer", Str),
                ("translation", PAIR),
                ("velocity", PAIR),
                ("cut", Bool),
            ]),
            "gesture" | "gestureend" => &GESTURE,
            crate::kind::AIM => &Map(&[("to", Str)]),
            crate::kind::COAST_CANCEL => &Map(&[("translation", PAIR)]),
            "wheelend" => &Map(&[("translation", PAIR), ("to", Str)]),
            "wheel" => &Map(&[
                ("dx", Float),
                ("dy", Float),
                ("c", Int),
                ("r", Int),
                ("x", Int),
                ("y", Int),
                ("offset", PAIR),
                ("mods", Int),
                ("pointer", Str),
                ("precise", Bool),
            ]),
            "pointer" => &Map(&[("pointer", Str)]),
            "hover" => &Map(&[("c", Int), ("r", Int), ("out", Bool)]),
            "move" => &Map(&[
                ("c", Int),
                ("r", Int),
                ("x", Int),
                ("y", Int),
                ("mods", Int),
                ("pointer", Str),
                ("out", Bool),
            ]),
            "view" => &Map(&[("in", Each(&AREA)), ("end", Bool)]),
            "command" => &Map(&[("name", Str), ("key", Str), ("text", Str), ("times", Int)]),
            "caps" => &CAPS,
            _ => return None,
        })
    }

    fn is(v: &Value, t: &Ty) -> bool {
        match (t, v) {
            (Int, Value::Int(_)) | (Float, Value::Float(_)) | (Str, Value::Str(_)) => true,
            (Bool, Value::Bool(_)) => true,
            (Array(t), Value::Array(a)) => a.iter().all(|v| is(v, t)),
            (Tuple(ts), Value::Array(a)) => {
                a.len() == ts.len() && a.iter().zip(ts.iter()).all(|(v, t)| is(v, t))
            }
            (Each(t), Value::Map(m)) => m.iter().all(|(_, v)| is(v, t)),
            (Map(fields), Value::Map(m)) => m.iter().all(|(k, v)| {
                fields
                    .iter()
                    .find(|(name, _)| name == k)
                    .is_none_or(|(_, t)| is(v, t))
            }),
            _ => false,
        }
    }

    /// The body read as its type: `None` when it does not decode.
    pub(super) fn read(payload: &[u8], t: &Ty) -> Option<Value> {
        let v = msgpack::read(payload)?;
        (matches!(v, Value::Map(_)) && is(&v, t)).then_some(v)
    }

    pub(super) fn str(v: &Value, key: &str) -> Option<String> {
        v.get(key)?.as_str().map(str::to_owned)
    }

    fn strs(v: &Value) -> Option<Vec<String>> {
        v.as_array()?
            .iter()
            .map(|x| x.as_str().map(str::to_owned))
            .collect()
    }

    /// A submit's fields: each a pair of a name and a value, or none.
    pub(super) fn fields(v: &Value) -> Option<Vec<(String, String)>> {
        v.as_array()?
            .iter()
            .map(|p| match strs(p)?.as_slice() {
                [name, value] => Some((name.clone(), value.clone())),
                _ => None,
            })
            .collect()
    }

    /// A selection, its anchor then its caret: absent unless it is two ints.
    pub(super) fn sel(v: &Value) -> Option<(i64, i64)> {
        match v.as_array()? {
            [anchor, caret] => Some((anchor.as_int()?, caret.as_int()?)),
            _ => None,
        }
    }

    /// A precise drag's points, of a body read as [`PTS`].
    pub(super) fn points(v: &Value) -> Option<Vec<Point>> {
        v.as_array()?
            .iter()
            .map(|p| match p.as_array()? {
                [x, y, ms] => Some(Point {
                    x: x.as_int()?,
                    y: y.as_int()?,
                    ms: ms.as_int()?,
                }),
                _ => None,
            })
            .collect()
    }

    /// An element's cells: absent unless the map has all of c, r, w and h.
    pub(super) fn area(v: &Value) -> Option<Area> {
        let n = |k| v.get(k)?.as_int();
        Some(Area {
            c: n("c")?,
            r: n("r")?,
            w: n("w")?,
            h: n("h")?,
        })
    }

    /// A view's elements in view, leaving out one whose area lacks a field.
    pub(super) fn view(d: &Value) -> View {
        let areas = d
            .get("in")
            .and_then(Value::as_map)
            .unwrap_or_default()
            .iter()
            .filter_map(|(id, a)| Some((id.clone(), area(a)?)))
            .collect();
        View {
            areas,
            at_end: d.get("end").and_then(Value::as_bool) == Some(true),
        }
    }

    /// The capabilities of a body read as [`CAPS`]. A `caps` event's
    /// (`changed`) keep a `cellcss` that lacks `w` or `h` as a zero one,
    /// so that merging empties it.
    pub(super) fn caps(b: &Value, changed: bool) -> Caps {
        let cell_css = b.get("cellcss").and_then(|c| {
            let f = |k| c.get(k)?.as_float();
            match (f("w"), f("h")) {
                (Some(w), Some(h)) => Some(CellCss { w, h }),
                _ if changed => Some(CellCss::default()),
                _ => None,
            }
        });
        let each = |k| -> Option<Vec<(String, Value)>> { Some(b.get(k)?.as_map()?.to_vec()) };
        Caps {
            v: str(b, "v"),
            cell_css,
            scale: b.get("scale").and_then(Value::as_float),
            scheme: str(b, "scheme"),
            modifier: str(b, "mod"),
            features: b.get("features").and_then(strs),
            limits: each("limits").map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), v.as_int()?)))
                    .collect::<BTreeMap<_, _>>()
            }),
            net: each("net").map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), strs(v)?)))
                    .collect::<BTreeMap<_, _>>()
            }),
            edit: each("edit").map(|m| {
                m.iter()
                    .filter_map(|(k, v)| Some((k.clone(), strs(v)?)))
                    .collect()
            }),
            host: str(b, "host"),
            version: str(b, "version"),
        }
    }
}
