//! What a host writes to a program: replies and events (SPEC §3.6, §9).
//!
//! Each body is one msgpack map, each field of the type the spec's tables
//! give it: an int as an int, a float as a float even when it is whole
//! (`scale: 2.0`), and a field the host has nothing for left out, never
//! sent as nil. Nothing is written that a body may not hold (SPEC §3.3): an
//! int is held within 2^53 − 1 of zero. Never compressed.

use crate::acks::version_at_least;
use crate::control::Control;
use crate::encode::encode_plain;
use crate::messages::{Area, Caps, Error, Event, HitCell, Message, Point, Vec2};
use crate::msgpack::Writer;
use crate::{VERSION, VERSIONS, code, kind};

use super::read::answer_in;

const MAX_INT: i64 = (1 << 53) - 1;

fn int(w: &mut Writer, v: i64) {
    w.int(v.clamp(-MAX_INT, MAX_INT));
}

// A reply's control: the action, the command's `n` and `s`, `re` naming
// the action answered, then what the reply adds.
fn reply_control(a: &str, cmd: &Message, extra: &[(&str, &str)]) -> Control {
    let mut c = Control::from([("a", a)]);
    for key in ["n", "s"] {
        if let Some(v) = cmd.get(key) {
            c.set(key, v);
        }
    }
    c.set("re", cmd.action());
    for (k, v) in extra {
        c.set(*k, *v);
    }
    c
}

/// A host's ok to `cmd` (SPEC §3.6): its `n` and `s` echoed, `re` naming its
/// action, the keys `extra` adds (a placement's `c` and `r`), and `body`, if
/// any.
pub fn reply_ok(cmd: &Message, extra: &[(&str, &str)], body: &[u8]) -> String {
    encode_plain(&reply_control("ok", cmd, extra), body)
}

/// A host's error reply to `cmd` (SPEC §3.6): its code and detail as the
/// body, and `i`, the index of the op at fault, when [`Error::op`] has one
/// (SPEC §6.1).
pub fn reply_err(cmd: &Message, err: &Error) -> String {
    let i = err.op.map(|i| i.to_string());
    let extra: Vec<(&str, &str)> = i.iter().map(|i| ("i", i.as_str())).collect();
    encode_plain(
        &reply_control("err", cmd, &extra),
        &error_body(&err.code, &err.detail),
    )
}

/// The body of an error reply: `{"code": …, "detail": …}`.
pub fn error_body(code: &str, detail: &str) -> Vec<u8> {
    let mut w = Writer::new();
    w.map(2);
    w.kv_str("code", code);
    w.kv_str("detail", detail);
    w.finish()
}

/// A host's answer to a query (SPEC §4), for a host that speaks
/// [`VERSIONS`]: its capabilities when the query lists one, with `v` set to
/// the version it answers in ([`answer_in`], the highest the query shares),
/// and `EVERSION` otherwise, its detail the versions spoken, comma-separated
/// and lowest first, as a query lists them. The caps' own `v` is replaced; the host speaks the
/// answered version to the program from then on.
pub fn reply_query(query: &Message, caps: &Caps) -> String {
    let Some(v) = answer_in(query) else {
        return reply_err(
            query,
            &Error {
                code: code::EVERSION.to_string(),
                detail: VERSIONS.join(","),
                ..Error::default()
            },
        );
    };
    let caps = Caps {
        v: Some(v.to_string()),
        ..caps.clone()
    };
    reply_caps(query, &caps)
}

/// The capabilities, as the body of the ok to a query.
pub fn reply_caps(query: &Message, caps: &Caps) -> String {
    reply_ok(query, &[], &caps_body(caps))
}

/// A host's answer to a hit query (SPEC §9.7): the element a drag would
/// name at that cell and its steps, each absent where it has none.
pub fn reply_hit(query: &Message, hit: &HitCell) -> String {
    reply_ok(query, &[], &hit_body(hit))
}

/// What a cell holds as a body (SPEC §9.7), leaving out an empty target
/// and absent steps. With none it is an empty msgpack map.
pub fn hit_body(hit: &HitCell) -> Vec<u8> {
    let mut w = Writer::new();
    w.map(
        usize::from(!hit.t.is_empty())
            + usize::from(hit.tx.is_some())
            + usize::from(hit.ty.is_some()),
    );
    if !hit.t.is_empty() {
        w.kv_str("t", &hit.t);
    }
    for (key, value) in [("tx", hit.tx), ("ty", hit.ty)] {
        if let Some(value) = value {
            w.str(key);
            int(&mut w, value);
        }
    }
    w.finish()
}

/// The capabilities as a body (SPEC §4): each field they have, in the
/// spec's order. A `caps` event's capabilities that changed write a field
/// that became absent as its type's empty value (SPEC §9): an empty str or
/// list, and a `cell_css` of zero as `{}`.
pub fn caps_body(caps: &Caps) -> Vec<u8> {
    let mut w = Writer::new();
    write_caps(&mut w, caps);
    w.finish()
}

fn strs(w: &mut Writer, v: &[String]) {
    w.array(v.len());
    for s in v {
        w.str(s);
    }
}

fn write_caps(w: &mut Writer, c: &Caps) {
    let n = [
        c.v.is_some(),
        c.cell_css.is_some(),
        c.scale.is_some(),
        c.scheme.is_some(),
        c.modifier.is_some(),
        c.features.is_some(),
        c.limits.is_some(),
        c.net.is_some(),
        c.edit.is_some(),
        c.host.is_some(),
        c.version.is_some(),
    ]
    .iter()
    .filter(|b| **b)
    .count();
    w.map(n);
    if let Some(v) = &c.v {
        w.kv_str("v", v);
    }
    if let Some(cell) = c.cell_css {
        w.str("cellcss");
        if cell.w == 0.0 && cell.h == 0.0 {
            w.map(0);
        } else {
            w.map(2);
            w.str("w");
            w.float(cell.w);
            w.str("h");
            w.float(cell.h);
        }
    }
    if let Some(s) = c.scale {
        w.str("scale");
        w.float(s);
    }
    if let Some(s) = &c.scheme {
        w.kv_str("scheme", s);
    }
    if let Some(m) = &c.modifier {
        w.kv_str("mod", m);
    }
    if let Some(f) = &c.features {
        w.str("features");
        strs(w, f);
    }
    if let Some(l) = &c.limits {
        w.str("limits");
        w.map(l.len());
        for (k, v) in l {
            w.str(k);
            int(w, *v);
        }
    }
    if let Some(net) = &c.net {
        w.str("net");
        w.map(net.len());
        for (k, v) in net {
            w.str(k);
            strs(w, v);
        }
    }
    if let Some(edit) = &c.edit {
        w.str("edit");
        w.map(edit.len());
        for (k, v) in edit {
            w.str(k);
            strs(w, v);
        }
    }
    if let Some(h) = &c.host {
        w.kv_str("host", h);
    }
    if let Some(v) = &c.version {
        w.kv_str("version", v);
    }
}

fn area(w: &mut Writer, a: &Area) {
    w.map(4);
    for (k, v) in [("c", a.c), ("r", a.r), ("w", a.w), ("h", a.h)] {
        w.str(k);
        int(w, v);
    }
}

// A precise drag's points, each [x, y, ms] (SPEC §9.1).
fn points(w: &mut Writer, pts: &[Point]) {
    w.array(pts.len());
    for p in pts {
        w.array(3);
        int(w, p.x);
        int(w, p.y);
        int(w, p.ms);
    }
}

// Floats, each written as one even when it is whole (SPEC §3.3).
fn floats(w: &mut Writer, v: &[f64]) {
    w.array(v.len());
    for f in v {
        w.float(*f);
    }
}

fn sel(w: &mut Writer, (anchor, caret): (i64, i64)) {
    w.array(2);
    int(w, anchor);
    int(w, caret);
}

// A map of the fields that are there, each written by its function.
type Field<'a> = (&'static str, Box<dyn Fn(&mut Writer) + 'a>);

fn fields(w: &mut Writer, f: Vec<Option<Field<'_>>>) {
    let f: Vec<Field<'_>> = f.into_iter().flatten().collect();
    w.map(f.len());
    for (k, write) in f {
        w.str(k);
        write(w);
    }
}

fn some<'a>(k: &'static str, f: impl Fn(&mut Writer) + 'a) -> Option<Field<'a>> {
    Some((k, Box::new(f)))
}

fn pair_field<'a>(k: &'static str, v: Option<Vec2>) -> Option<Field<'a>> {
    v.and_then(|v| some(k, move |w| floats(w, &[v.x, v.y])))
}

fn to_field(to: &str) -> Option<Field<'_>> {
    (!to.is_empty())
        .then(|| some("to", move |w| w.str(to)))
        .flatten()
}

/// What `e` carries for its kind, as its detail (SPEC §9) in a session of
/// `version`; `None` for none.
fn detail_of(e: &Event, version: &str) -> Option<Vec<u8>> {
    // A gesture's turn was `angle` before 0.12, and a session then has none
    // of the fields 0.12 added.
    let v012 = version_at_least(version, (0, 12));
    let turn = if v012 { "rotation" } else { "angle" };
    let mut w = Writer::new();
    let mods = (e.mods != 0).then_some(i64::from(e.mods));
    let str_field = |k: &'static str, v: &Option<String>| {
        v.clone()
            .and_then(move |v| some(k, move |w: &mut Writer| w.str(&v)))
    };
    let int_field = |k: &'static str, v: Option<i64>| v.and_then(|v| some(k, move |w| int(w, v)));
    let button = e.button.map(i64::from);
    let area_field = || e.area.and_then(|a| some("area", move |w| area(w, &a)));
    let pointer = (!e.pointer.is_empty()).then_some(e.pointer.as_str());
    let pointer_field = || pointer.and_then(|p| some("pointer", move |w| w.str(p)));
    let float_field = |k: &'static str, v: f64| some(k, move |w| w.float(v));
    let finger = e.finger.map(i64::from);
    let step_x = e.step.and_then(|s| s.x);
    let step_y = e.step.and_then(|s| s.y);
    match e.kind.as_str() {
        kind::CLICK | kind::AUX_CLICK => {
            let strings = [
                ("href", e.link.as_ref().map(|l| l.href.as_str())),
                ("url", e.link.as_ref().and_then(|l| l.url.as_deref())),
                ("value", e.value.as_deref()),
                ("pointer", pointer.filter(|_| e.kind == kind::CLICK)),
            ];
            let count = [
                ("count", e.count.filter(|&n| n > 1).map(i64::from)),
                ("x", step_x),
                ("y", step_y),
            ];
            let aux = [
                ("button", button),
                ("c", e.c),
                ("r", e.r),
                ("x", step_x),
                ("y", step_y),
            ];
            let numbers = if e.kind == kind::CLICK {
                &count[..]
            } else {
                &aux
            };
            let len = usize::from(e.area.is_some())
                + usize::from(mods.is_some())
                + strings.iter().filter(|(_, value)| value.is_some()).count()
                + numbers.iter().filter(|(_, value)| value.is_some()).count();
            if len == 0 {
                return None;
            }
            w.map(len);
            if let Some(a) = &e.area {
                w.str("area");
                area(&mut w, a);
            }
            if let Some(value) = mods {
                w.str("mods");
                int(&mut w, value);
            }
            for (key, value) in strings {
                if let Some(value) = value {
                    w.kv_str(key, value);
                }
            }
            for &(key, value) in numbers {
                if let Some(value) = value {
                    w.str(key);
                    int(&mut w, value);
                }
            }
        }
        kind::PRESS | kind::CONTEXT_MENU => {
            let f = vec![
                area_field(),
                int_field("mods", mods),
                int_field("button", button.filter(|_| e.kind == kind::PRESS)),
                int_field("c", e.c),
                int_field("r", e.r),
                pointer_field(),
                int_field("x", step_x),
                int_field("y", step_y),
            ];
            if f.iter().all(Option::is_none) {
                return None;
            }
            fields(&mut w, f);
        }
        kind::CHANGE => fields(
            &mut w,
            vec![
                e.checked.and_then(|c| some("checked", move |w| w.bool(c))),
                str_field("value", &e.value),
                int_field("rev", e.rev),
            ],
        ),
        kind::INPUT => fields(
            &mut w,
            vec![
                str_field("value", &e.value),
                int_field("rev", e.rev),
                e.sel.and_then(|s| some("sel", move |w| sel(w, s))),
            ],
        ),
        kind::CARET => {
            let s = e.sel?;
            fields(
                &mut w,
                vec![some("sel", move |w| sel(w, s)), int_field("rev", e.rev)],
            );
        }
        kind::SUBMIT => {
            // A submit always has its fields, none included (SPEC §9).
            let pairs = e.fields.clone().unwrap_or_default();
            w.map(1);
            w.str("fields");
            w.array(pairs.len());
            for (name, value) in &pairs {
                w.array(2);
                w.str(name);
                w.str(value);
            }
        }
        kind::FIT => {
            let r = e.fit_rows?;
            fields(&mut w, vec![int_field("r", Some(i64::from(r)))]);
        }
        kind::DRAG_START | kind::DRAG | kind::DRAG_END => {
            let d = e.drag.as_ref()?;
            let precise = e.kind != kind::DRAG_START;
            let end = e.kind == kind::DRAG_END;
            fields(
                &mut w,
                vec![
                    int_field("c", Some(d.c)),
                    int_field("r", Some(d.r)),
                    int_field("mods", mods),
                    int_field("x", d.x),
                    int_field("y", d.y),
                    int_field("tx", d.tx),
                    int_field("ty", d.ty),
                    int_field("finger", finger),
                    int_field(
                        "button",
                        button.filter(|&b| e.kind == kind::DRAG_START && b != 0),
                    ),
                    pointer_field().filter(|_| e.kind == kind::DRAG_START),
                    (e.cut && e.kind == kind::DRAG_END)
                        .then(|| some("cut", |w| w.bool(true)))
                        .flatten(),
                    (precise && !d.points.is_empty())
                        .then(|| some("pts", move |w| points(w, &d.points)))
                        .flatten(),
                    (precise && !d.pressure.is_empty())
                        .then(|| some("pressure", move |w| floats(w, &d.pressure)))
                        .flatten(),
                    pair_field("translation", e.translation.filter(|_| end && v012)),
                    pair_field("velocity", e.velocity.filter(|_| end && v012)),
                    to_field(&e.to).filter(|_| end && v012),
                ],
            );
        }
        kind::SWIPE_START | kind::SWIPE | kind::SWIPE_END if version_at_least(version, (0, 13)) => {
            fields(
                &mut w,
                vec![
                    int_field("c", e.c),
                    int_field("r", e.r),
                    pointer_field(),
                    pair_field("translation", e.translation),
                    pair_field("velocity", e.velocity.filter(|_| e.kind == kind::SWIPE_END)),
                    (e.cut && e.kind == kind::SWIPE_END)
                        .then(|| some("cut", |w| w.bool(true)))
                        .flatten(),
                ],
            );
        }
        kind::GESTURE_START | kind::GESTURE | kind::GESTURE_END => {
            let g = e.gesture.as_ref()?;
            let start = e.kind == kind::GESTURE_START;
            let ended = v012 && e.kind == kind::GESTURE_END;
            fields(
                &mut w,
                vec![
                    (!start).then(|| float_field("scale", g.scale)).flatten(),
                    (!start).then(|| float_field(turn, g.rotation)).flatten(),
                    int_field("c", Some(g.c)),
                    int_field("r", Some(g.r)),
                    int_field("x", g.x),
                    int_field("y", g.y),
                    int_field("fingers", Some(i64::from(g.fingers))),
                    pair_field("translation", e.translation.filter(|_| ended)),
                    (e.cut && ended && e.surface.is_none() && version_at_least(version, (0, 13)))
                        .then(|| some("cut", |w| w.bool(true)))
                        .flatten(),
                    pair_field("origin", e.origin.filter(|_| ended)),
                    to_field(&e.to).filter(|_| ended),
                    int_field("mods", mods.filter(|_| start)),
                    pointer_field().filter(|_| start),
                ],
            );
        }
        kind::AIM => fields(&mut w, vec![Some(to_field(&e.to)?)]),
        kind::COAST_CANCEL => fields(
            &mut w,
            vec![Some(pair_field("translation", e.translation)?)],
        ),
        kind::LANDED if version_at_least(version, (0, 13)) => {
            fields(&mut w, vec![int_field("rev", e.rev)]);
        }
        kind::MOTION | kind::CAMERA if version_at_least(version, (0, 13)) => {
            let commit = e.kind == kind::MOTION;
            fields(
                &mut w,
                vec![
                    int_field("rev", e.rev),
                    e.camera
                        .and_then(|v| some("camera", move |w| floats(w, &v))),
                    if commit {
                        pair_field("travel", e.travel)
                    } else {
                        None
                    },
                    if commit {
                        str_field("drop", &e.drop)
                    } else {
                        str_field("phase", &e.phase)
                    },
                    (e.cut && !commit)
                        .then(|| some("cut", |w| w.bool(true)))
                        .flatten(),
                ],
            )
        }
        kind::WHEEL_END => fields(
            &mut w,
            vec![
                Some(pair_field("translation", e.translation)?),
                to_field(&e.to),
            ],
        ),
        kind::WHEEL => {
            let h = e.wheel?;
            fields(
                &mut w,
                vec![
                    float_field("dx", h.dx),
                    float_field("dy", h.dy),
                    int_field("c", Some(h.c)),
                    int_field("r", Some(h.r)),
                    int_field("x", h.x),
                    int_field("y", h.y),
                    pair_field("offset", e.offset.filter(|_| v012)),
                    int_field("mods", mods),
                    pointer_field(),
                    some("precise", move |w| w.bool(h.precise)),
                ],
            );
        }
        kind::POINTER => {
            pointer?;
            fields(&mut w, vec![pointer_field()]);
        }
        kind::HOVER => {
            let h = e.hover?;
            if h.out {
                fields(&mut w, vec![some("out", |w| w.bool(true))]);
            } else {
                fields(&mut w, vec![int_field("c", h.c), int_field("r", h.r)]);
            }
        }
        kind::MOVE => {
            let m = e.move_?;
            if m.out {
                fields(&mut w, vec![some("out", |w| w.bool(true))]);
            } else {
                fields(
                    &mut w,
                    vec![
                        int_field("c", Some(m.c?)),
                        int_field("r", Some(m.r?)),
                        int_field("mods", mods),
                        pointer_field(),
                        int_field("x", m.x),
                        int_field("y", m.y),
                    ],
                );
            }
        }
        kind::VIEW => {
            let v = e.view.as_ref()?;
            w.map(2);
            w.str("in");
            w.map(v.areas.len());
            for (id, a) in &v.areas {
                w.str(id);
                area(&mut w, a);
            }
            w.str("end");
            w.bool(v.at_end);
        }
        kind::COMMAND => {
            let c = e.command.as_ref()?;
            fields(
                &mut w,
                vec![
                    some("name", |w| w.str(&c.name)),
                    (!c.key.is_empty())
                        .then(|| some("key", |w| w.str(&c.key)))
                        .flatten(),
                    c.has_text
                        .then(|| some("text", |w| w.str(&c.text)))
                        .flatten(),
                    int_field("times", (c.times > 1).then_some(i64::from(c.times))),
                ],
            );
        }
        kind::CAPS => write_caps(&mut w, e.changed.as_ref()?),
        _ => return None,
    }
    Some(w.finish())
}

/// An event, as a host writes it to a program (SPEC §9), or a relay to the
/// program behind it, its surface named as that program knows it: `s`,
/// `e` and `t` (left out when empty), and its detail. The detail is the
/// event's payload when it has one, as it came, so a relay passes on what
/// it does not read; otherwise what the event carries for its kind, each
/// field as its type, and only on the kinds that carry it: what 0.11 added
/// (a `move`, a click's [`step`](Event::step), a drag's
/// [`points`](crate::Drag::points) and [`pressure`](crate::Drag::pressure),
/// a command's [`times`](crate::Command::times) above 1) is written where
/// it is set, so a host leaves it unset in a 0.10 session (HOST.md §5).
/// Pressure is written as floats, whole ones too (SPEC §3.3). A `command`,
/// a `caps` or a `pointer` event is the terminal's, and names neither a
/// surface nor an element (SPEC §9).
pub fn encode_event(e: &Event) -> String {
    encode_event_in(e, VERSION)
}

/// [`encode_event`] in a session of `version`, the capabilities' `v`: a
/// gesture's turn is `angle` before 0.12 and `rotation` from it. What else a
/// version added, the host leaves unset in the ones before.
pub fn encode_event_in(e: &Event, version: &str) -> String {
    let mut c = Control::from([("a", "ev")]);
    let terminal = matches!(e.kind.as_str(), kind::COMMAND | kind::CAPS | kind::POINTER);
    if !terminal && let Some(s) = &e.surface {
        c.set("s", s.as_str());
    }
    c.set("e", e.kind.as_str());
    if !terminal && !e.target.is_empty() {
        c.set("t", e.target.as_str());
    }
    if !e.message.payload.is_empty() {
        return encode_plain(&c, &e.message.payload);
    }
    encode_plain(&c, &detail_of(e, version).unwrap_or_default())
}
