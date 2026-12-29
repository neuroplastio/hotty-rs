//! The host's side: a program's commands read as a host reads them, a
//! host's replies and events written, and a program's output split. Each
//! round trip goes through the other side, which the conformance vectors
//! check.

mod wire;

use std::collections::BTreeMap;

use hotty::host::{
    ControlKind, Output, Seq, Splitter, control_kind, cursor_below, delta_of, encode_event,
    field_fits, field_of, hit_of, menu_of, menu_show_of, placement_of, quiet_of, reply_caps,
    reply_err, reply_hit, reply_ok, reply_query, speaks, touch_of,
};
use hotty::keys::{KeyParts, Kind, Mod, Platform, SHIFT, char_key, parse_keymap};
use hotty::*;
use wire::Out;

// The one command a builder's output holds.
fn command(out: impl std::fmt::Display) -> Message {
    let got = wire::read(out.to_string().as_bytes());
    let cmds: Vec<Message> = got
        .into_iter()
        .filter_map(|o| match o {
            Out::Cmd(m) => Some(m),
            Out::Raw(_) => None,
        })
        .collect();
    assert_eq!(cmds.len(), 1, "one command in {out}");
    cmds.into_iter().next().unwrap()
}

fn msg(pairs: &[(&str, &str)], payload: &[u8]) -> Message {
    Message::new(pairs.iter().copied().collect(), payload)
}

#[test]
fn a_hit_reads_a_signed_cell_and_answers_with_optional_steps() {
    let query = command(hit("card", -3, 4).n(9));
    assert_eq!(hit_of(&query).unwrap(), hotty::host::Hit { c: -3, r: 4 });
    assert_eq!(quiet_of(&command(hit("card", 0, 0))), Quiet::ReplyAlways);
    assert_eq!(
        quiet_of(&command(hit("card", 0, 0).q(Quiet::NoReply))),
        Quiet::NoReply
    );
    for h in [
        HitCell::default(),
        HitCell {
            t: "row".into(),
            tx: None,
            ty: Some(0),
        },
        HitCell {
            t: "row".into(),
            tx: Some(2),
            ty: Some(1),
        },
    ] {
        let reply = command(reply_hit(&query, &h)).reply().unwrap();
        assert_eq!(reply.hit, Some(h));
        assert_eq!(reply.n, Some(9));
        assert_eq!(reply.surface.as_deref(), Some("card"));
    }
}

#[test]
fn a_hit_refuses_missing_or_non_decimal_cells() {
    for key in ["c", "r"] {
        for bad in [
            None,
            Some(""),
            Some("-"),
            Some("+1"),
            Some("1.0"),
            Some(" 1"),
            Some("1e2"),
            Some("9223372036854775808"),
        ] {
            let mut query = command(hit("card", 0, 0));
            query.control.remove(key);
            if let Some(bad) = bad {
                query.control.set(key, bad);
            }
            let err = hit_of(&query).unwrap_err();
            assert_eq!(err.code, code::EINVAL);
            assert_eq!(err.re, "hit");
            assert_eq!(err.surface.as_deref(), Some("card"));
        }
    }
}

// --- a program's commands --------------------------------------------------

#[test]
fn a_delta_reads_back_as_its_ops() {
    let ops = vec![
        text("a", "hi"),
        var("bar", "w", "40%"),
        attr("ok", "title", "Save"),
        unattr("ok", "disabled"),
        remove("old"),
        reveal_op("s3", "end"),
        reveal_op("s4", ""),
        scroll_op("", "scroll-down"),
        scroll_op("s3", "scroll-end"),
        morph("", "<p id=a>1</p>"),
        text("empty", ""),
    ];
    assert_eq!(delta_of(&command(delta("x", &ops))).unwrap(), ops);
}

#[test]
fn a_delta_a_host_refuses_names_the_op_at_fault() {
    let refused = |ops: &[Op]| delta_of(&command(delta("x", ops))).unwrap_err();
    let e = refused(&[]);
    assert_eq!((e.code.as_str(), e.op), ("EINVAL", None));
    let bad = |op: &str, target: &str, key: &str, value: Option<&str>| Op {
        op: op.into(),
        target: target.into(),
        key: key.into(),
        value: value.map(Into::into),
    };
    for (op, at) in [
        (bad("shout", "a", "", Some("x")), 1),
        (bad("text", "", "", Some("x")), 1),
        (bad("attr", "a", "", Some("x")), 1),
        (bad("scroll", "", "", Some("line-next")), 1),
        (bad("scroll", "a", "", Some("")), 1),
        (bad("scroll", "", "", None), 1),
    ] {
        let e = refused(&[text("a", "ok"), op.clone()]);
        assert_eq!((e.code.as_str(), e.op), ("EINVAL", Some(at)), "{op:?}");
        assert_eq!(e.re, "delta");
        assert_eq!(e.surface.as_deref(), Some("x"));
    }
    // An op's field of another type: a body no builder writes.
    let body = [
        0x81, 0xa3, b'o', b'p', b's', 0x91, 0x82, 0xa2, b'o', b'p', 0xa4, b't', b'e', b'x', b't',
        0xa1, b't', 0x05,
    ];
    let e = delta_of(&msg(&[("a", "delta"), ("s", "x")], &body)).unwrap_err();
    assert_eq!(e.op, Some(0));
    // {"ops": [{"op": "reveal", "t": "a", "v": "middle"}]}: a reveal's
    // value the builder never writes.
    let mut body = vec![0x81, 0xa3, b'o', b'p', b's', 0x91, 0x83];
    for (k, v) in [("op", "reveal"), ("t", "a"), ("v", "middle")] {
        body.push(0xa0 | k.len() as u8);
        body.extend_from_slice(k.as_bytes());
        body.push(0xa0 | v.len() as u8);
        body.extend_from_slice(v.as_bytes());
    }
    let e = delta_of(&msg(&[("a", "delta"), ("s", "x")], &body)).unwrap_err();
    assert_eq!(e.op, Some(0));
    let e = delta_of(&msg(&[("a", "delta"), ("s", "x")], b"\xc0")).unwrap_err();
    assert_eq!(e.op, None, "a body that does not decode");
}

#[test]
fn a_value_an_op_does_not_take_is_dropped() {
    let op = Op {
        op: "remove".into(),
        target: "a".into(),
        key: String::new(),
        value: Some("ignored".into()),
    };
    let ops = delta_of(&command(delta("x", &[op]))).unwrap();
    assert_eq!(ops[0].value, None);
}

#[test]
fn a_menu_reads_back_as_its_tree() {
    let tree = MenuTree {
        label: "Files".into(),
        items: vec![
            MenuItem {
                key: "space".into(),
                label: "Leader".into(),
                items: vec![MenuItem {
                    key: "q".into(),
                    label: "Quit".into(),
                    name: "quit".into(),
                    ..MenuItem::default()
                }],
                ..MenuItem::default()
            },
            MenuItem {
                name: "sort".into(),
                enabled: false,
                ..MenuItem::default()
            },
        ],
    };
    assert_eq!(menu_of(&command(menu(Some(&tree)))).unwrap(), Some(tree));
    assert_eq!(menu_of(&command(menu(None))).unwrap(), None);
    assert_eq!(
        menu_show_of(&command(menu_show(["space", "f"]))).unwrap(),
        ["space", "f"]
    );
    assert!(
        menu_show_of(&command(menu_show::<&str>([])))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_menu_nested_too_deep_is_refused() {
    let mut item = MenuItem {
        key: "a".into(),
        ..MenuItem::default()
    };
    for _ in 0..MENU_DEPTH {
        item = MenuItem {
            key: "a".into(),
            items: vec![item],
            ..MenuItem::default()
        };
    }
    let tree = MenuTree {
        label: String::new(),
        items: vec![item],
    };
    assert!(menu_of(&command(menu(Some(&tree)))).is_err());
}

#[test]
fn touch_areas_read_back() {
    let areas = vec![
        TouchArea {
            c: 2,
            r: 3,
            w: 10,
            h: 1,
            drag: TouchDrag::X,
        },
        TouchArea {
            c: 0,
            r: 5,
            w: 1,
            h: 4,
            drag: TouchDrag::Xy,
        },
    ];
    assert_eq!(touch_of(&command(touch(&areas))).unwrap(), areas);
    assert!(touch_of(&command(touch(&[]))).unwrap().is_empty());
    let zero = TouchArea { w: 0, ..areas[0] };
    assert!(touch_of(&command(touch(&[zero]))).is_err());
}

#[test]
fn zone_lists_validate_ids_dimensions_masks_and_limits() {
    use hotty::host::zones_of;
    let read = |areas: &[Zone]| zones_of(&command(zones(areas)));
    let zone = Zone {
        id: "work".into(),
        c: 1 << 40,
        w: (1 << 53) - 1,
        h: 2,
        gesture: true,
        wheel: vec![4, 8],
        ..Default::default()
    };
    let one = std::slice::from_ref(&zone);
    assert_eq!(read(one).unwrap(), one);
    assert!(read(&[]).unwrap().is_empty());
    assert!(read(&[zone.clone(), zone.clone()]).is_err());
    for bad in [
        Zone {
            id: "!".into(),
            ..zone.clone()
        },
        Zone {
            h: 0,
            ..zone.clone()
        },
        Zone {
            wheel: vec![0],
            ..zone.clone()
        },
        Zone {
            wheel: vec![8, 8],
            ..zone.clone()
        },
        Zone {
            wheel: vec![16],
            ..zone.clone()
        },
        Zone {
            gesture: false,
            wheel: vec![],
            ..zone.clone()
        },
    ] {
        assert_eq!(read(&[bad]).unwrap_err().code, code::EINVAL);
    }
    let many: Vec<_> = (0..=ZONES_MAX)
        .map(|i| Zone {
            id: i.to_string(),
            ..zone.clone()
        })
        .collect();
    assert!(read(&many[..ZONES_MAX]).is_ok());
    assert!(read(&many).is_err());
}

#[test]
fn events_over_cells_have_a_target_without_a_surface() {
    for k in [kind::SWIPE_START, kind::SWIPE, kind::SWIPE_END] {
        let e = Event {
            c: Some(0),
            r: Some(7),
            pointer: POINTER_TOUCH.into(),
            translation: Some(Vec2 {
                x: if k == kind::SWIPE_START { 0.0 } else { -2.25 },
                y: 0.0,
            }),
            cut: k == kind::SWIPE_END,
            ..ev(k, None, "head")
        };
        let got = event_of(encode_event(&e));
        assert_eq!((got.surface, got.target.as_str()), (None, "head"));
        assert_eq!(
            (got.c, got.r, got.pointer, got.translation, got.cut),
            (e.c, e.r, e.pointer, e.translation, e.cut)
        );
    }
    let g = Event {
        gesture: Some(Gesture {
            fingers: 2,
            ..Default::default()
        }),
        cut: true,
        ..ev(kind::GESTURE_END, None, "work")
    };
    assert!(event_of(encode_event(&g)).cut);
    assert!(!event_of(hotty::host::encode_event_in(&g, "0.12")).cut);
}

#[test]
fn a_field_change_reads_back() {
    let changes = [
        FieldChange {
            rev: 2,
            from: Some(0),
            to: Some(2),
            text: Some("src/".into()),
            ..FieldChange::default()
        },
        FieldChange {
            rev: 0,
            value: Some(String::new()),
            sel: Some((3, 0)),
            ..FieldChange::default()
        },
        FieldChange {
            rev: 7,
            checked: Some(false),
            ..FieldChange::default()
        },
        // A negative position is the host's to refuse, after rev (SPEC
        // §6.4): a stale command is ESTALE whatever its positions.
        FieldChange {
            rev: 3,
            from: Some(-1),
            to: Some(0),
            text: Some("x".into()),
            ..FieldChange::default()
        },
        FieldChange {
            rev: 0,
            sel: Some((0, -1)),
            ..FieldChange::default()
        },
    ];
    for c in changes {
        assert_eq!(field_of(&command(set_field("find", "q", &c))).unwrap(), c);
    }
}

#[test]
fn a_field_change_that_needs_no_document_to_refuse_is_einval() {
    let field = |payload: &[u8]| msg(&[("a", "field"), ("s", "x"), ("t", "q")], payload);
    let bodies: [&[u8]; 6] = [
        b"",
        b"\x91\x00",                                               // [0]
        b"\x81\xa5value\xa1x",                                     // {"value": "x"}
        b"\x82\xa3rev\xa10\xa5value\xa1x",                         // {"rev": "0", "value": "x"}
        b"\x82\xa3rev\x00\xa3sel\x91\x01",                         // {"rev": 0, "sel": [1]}
        b"\x82\xa3rev\x00\xa3sel\x92\x00\xcb\x3f\xf0\0\0\0\0\0\0", // {"rev": 0, "sel": [0, 1.0]}
    ];
    for b in bodies {
        let e = field_of(&field(b)).unwrap_err();
        assert_eq!(
            (e.code.as_str(), e.re.as_str()),
            (code::EINVAL, "field"),
            "{b:?}"
        );
    }
    let text = |t: &str| Some(t.to_string());
    let changes = [
        FieldChange::default(),
        FieldChange {
            value: text("x"),
            text: text("y"),
            ..FieldChange::default()
        },
        FieldChange {
            value: text("x"),
            from: Some(0),
            to: Some(0),
            ..FieldChange::default()
        },
        FieldChange {
            from: Some(0),
            text: text("y"),
            ..FieldChange::default()
        },
        FieldChange {
            from: Some(0),
            to: Some(1),
            ..FieldChange::default()
        },
        FieldChange {
            from: Some(2),
            to: Some(1),
            text: text("y"),
            ..FieldChange::default()
        },
    ];
    for c in changes {
        assert!(
            field_of(&command(set_field("x", "q", &c))).is_err(),
            "{c:?}"
        );
    }
    let no_t = msg(
        &[("a", "field"), ("s", "x")],
        b"\x82\xa3rev\x00\xa5value\xa1x",
    );
    assert_eq!(field_of(&no_t).unwrap_err().code, code::EINVAL);
}

#[test]
fn a_field_fits_its_control_or_is_einval() {
    assert_eq!(control_kind("input", None), Some(ControlKind::Text));
    assert_eq!(
        control_kind("INPUT", Some("Email")),
        Some(ControlKind::Text)
    );
    assert_eq!(
        control_kind("input", Some("whatever")),
        Some(ControlKind::Text)
    );
    assert_eq!(control_kind("textarea", None), Some(ControlKind::Text));
    assert_eq!(
        control_kind("input", Some("radio")),
        Some(ControlKind::Check)
    );
    assert_eq!(control_kind("select", None), Some(ControlKind::Select));
    assert_eq!(
        control_kind("input", Some("range")),
        Some(ControlKind::Other)
    );
    assert_eq!(control_kind("input", Some("submit")), None);
    assert_eq!(control_kind("p", None), None);
    let m = msg(&[("a", "field"), ("s", "x"), ("t", "q")], b"");
    let value = FieldChange {
        value: Some("x".into()),
        ..FieldChange::default()
    };
    let sel = FieldChange {
        sel: Some((0, 0)),
        ..FieldChange::default()
    };
    let checked = FieldChange {
        checked: Some(true),
        ..FieldChange::default()
    };
    let text = FieldChange {
        text: Some("a".into()),
        ..FieldChange::default()
    };
    use ControlKind::*;
    for (c, kind, fits) in [
        (&value, Text, true),
        (&sel, Text, true),
        (&text, Text, true),
        (&checked, Text, false),
        (&checked, Check, true),
        (&value, Check, false),
        (&sel, Check, false),
        (&value, Select, true),
        (&text, Select, false),
        (&value, Other, true),
        (&sel, Other, false),
    ] {
        assert_eq!(field_fits(&m, c, kind).is_ok(), fits, "{c:?} {kind:?}");
    }
}

#[test]
fn a_placement_reads_back() {
    for p in [
        Placement::new(40, 0),
        Placement {
            cols: 40,
            rows: 10,
            window: Some(Window {
                x: 0,
                y: 2,
                w: 40,
                h: 5,
            }),
            z: -3,
            press: Some(true),
            fit: Some(false),
            hover: None,
            keep_cursor: true,
            backdrop: true,
            pace: Some(true),
            keep_keyboard: true,
        },
    ] {
        // So a relay that places it again passes it on as it came.
        assert_eq!(placement_of(&command(place("s", &p))).unwrap(), p);
    }
    // Only b=1 makes a backdrop.
    for (b, backdrop) in [
        (None, false),
        (Some("1"), true),
        (Some("0"), false),
        (Some("2"), false),
    ] {
        let mut pairs = vec![("a", "place"), ("s", "s"), ("c", "40")];
        pairs.extend(b.map(|b| ("b", b)));
        assert_eq!(
            placement_of(&msg(&pairs, b"")).unwrap().backdrop,
            backdrop,
            "{b:?}"
        );
    }
    // Defaults fill the window in; with auto rows, h is the host's to find.
    let m = msg(
        &[
            ("a", "place"),
            ("s", "s"),
            ("c", "40"),
            ("r", "10"),
            ("y", "2"),
        ],
        b"",
    );
    assert_eq!(
        placement_of(&m).unwrap().window,
        Some(Window {
            x: 0,
            y: 2,
            w: 40,
            h: 8
        })
    );
    let m = msg(&[("a", "place"), ("s", "s"), ("c", "40"), ("x", "4")], b"");
    assert_eq!(
        placement_of(&m).unwrap().window,
        Some(Window {
            x: 4,
            y: 0,
            w: 36,
            h: 0
        })
    );
    for bad in [
        &[("a", "place"), ("s", "s")][..],
        &[("a", "place"), ("s", "s"), ("c", "0")],
        &[("a", "place"), ("s", "s"), ("c", "1001")],
        &[("a", "place"), ("s", "s"), ("c", "4"), ("r", "x")],
        &[("a", "place"), ("s", "s"), ("c", "4"), ("w", "5")],
        &[
            ("a", "place"),
            ("s", "s"),
            ("c", "4"),
            ("r", "2"),
            ("y", "2"),
        ],
        &[("a", "place"), ("s", "s"), ("c", "4"), ("z", "1001")],
    ] {
        let e = placement_of(&msg(bad, b"")).unwrap_err();
        assert_eq!(e.code, "EINVAL", "{bad:?}");
    }
    assert_eq!(cursor_below(2), "\x1bD\x1bD\r");
}

#[test]
fn the_quiet_level_is_the_wires() {
    let q = |pairs: &[(&str, &str)]| quiet_of(&msg(pairs, b""));
    assert_eq!(q(&[("a", "doc")]), Quiet::ReplyOnError);
    assert_eq!(q(&[("a", "doc"), ("n", "3")]), Quiet::ReplyAlways);
    assert_eq!(q(&[("a", "q")]), Quiet::ReplyAlways);
    assert_eq!(q(&[("a", "doc"), ("n", "3"), ("q", "2")]), Quiet::NoReply);
    assert_eq!(q(&[("a", "doc"), ("q", "7")]), Quiet::ReplyOnError);
    assert!(speaks(&command(query(1))));
    assert!(speaks(&msg(&[("a", "q"), ("v", "0.5,0.11")], b"")));
    assert!(!speaks(&msg(&[("a", "q"), ("v", "0.5")], b"")));
}

// --- a host's replies and events ---------------------------------------------

fn reply_of(s: String) -> Reply {
    command(s).reply().expect("a reply")
}

fn event_of(s: String) -> Event {
    command(s).event().expect("an event")
}

#[test]
fn replies_read_back() {
    let cmd = command(place("card", &Placement::new(40, 0)).n(7));
    let r = reply_of(reply_ok(&cmd, &[("c", "40"), ("r", "3")], b""));
    assert_eq!(
        (
            r.ok,
            r.re.as_str(),
            r.n,
            r.surface.as_deref(),
            r.cols,
            r.rows
        ),
        (true, "place", Some(7), Some("card"), Some(40), Some(3))
    );

    let cmd = command(delta("card", &[text("a", "1"), text("b", "2")]));
    let err = Error {
        code: code::ENOTARGET.into(),
        detail: "b".into(),
        op: Some(1),
        ..Error::default()
    };
    let r = reply_of(reply_err(&cmd, &err));
    assert_eq!(
        (r.ok, r.code.as_deref(), r.detail.as_deref(), r.op),
        (false, Some("ENOTARGET"), Some("b"), Some(1))
    );
}

fn full_caps() -> Caps {
    Caps {
        v: Some(VERSION.into()),
        cell_css: Some(CellCss { w: 8.0, h: 16.0 }),
        scale: Some(2.0),
        scheme: Some("light".into()),
        modifier: Some("super".into()),
        features: Some(vec!["hover".into(), "menu".into()]),
        limits: Some(BTreeMap::from([
            ("surfaces".into(), 64),
            ("resources".into(), i64::MAX),
        ])),
        net: Some(BTreeMap::from([(
            "img-src".into(),
            vec!["https://example.com".into()],
        )])),
        edit: Some(vec![("copy".into(), vec!["super+c".into()])]),
        host: Some("test".into()),
        version: Some("1.2.3".into()),
    }
}

#[test]
fn the_capabilities_read_back() {
    let caps = full_caps();
    let r = reply_of(reply_query(&command(query(1)), &caps));
    let mut want = caps.clone();
    want.limits
        .as_mut()
        .unwrap()
        .insert("resources".into(), (1 << 53) - 1);
    assert_eq!(r.caps, Some(want), "an int is held within 2^53 - 1");
    assert_eq!(r.n, Some(1));

    assert_eq!(r.caps.as_ref().and_then(|c| c.v.as_deref()), Some("0.13"));
    let old = msg(&[("a", "q"), ("n", "1"), ("v", "0.3")], b"");
    let r = reply_of(reply_query(&old, &caps));
    assert_eq!(
        (r.ok, r.code.as_deref(), r.detail.as_deref()),
        (false, Some("EVERSION"), Some("0.11,0.12,0.13"))
    );
    assert_eq!(
        hotty::host::caps_body(&Caps::default()),
        [0x80],
        "none: an empty map"
    );
    let r = reply_of(reply_caps(&command(query(1)), &Caps::default()));
    assert_eq!(r.caps, Some(Caps::default()));
}

fn ev(kind: &str, surface: Option<&str>, target: &str) -> Event {
    Event {
        kind: kind.into(),
        surface: surface.map(Into::into),
        target: target.into(),
        ..Event::default()
    }
}

#[test]
fn events_read_back() {
    let cells = Area {
        c: -1,
        r: 2,
        w: 3,
        h: 4,
    };
    let area = Some(cells);
    let events = vec![
        Event {
            area,
            mods: MOD_SHIFT | MOD_CTRL,
            value: Some("v".into()),
            count: Some(2),
            link: Some(Link {
                href: "#a".into(),
                url: Some("https://x/#a".into()),
            }),
            ..ev("click", Some("s"), "ok")
        },
        Event {
            count: Some(1),
            ..ev("click", Some("s"), "ok")
        },
        Event {
            area,
            ..ev("press", Some("s"), "")
        },
        Event {
            area,
            button: Some(hotty::BUTTON_SECONDARY),
            c: Some(5),
            r: Some(-1),
            mods: MOD_SHIFT,
            ..ev("press", Some("s"), "row")
        },
        Event {
            area,
            mods: MOD_SHIFT,
            ..ev(hotty::kind::CONTEXT_MENU, Some("s"), "row")
        },
        Event {
            area,
            button: Some(hotty::BUTTON_SECONDARY),
            c: Some(5),
            r: Some(1),
            mods: MOD_ALT,
            value: Some("open".into()),
            link: Some(Link {
                href: "#a".into(),
                url: Some("https://x/#a".into()),
            }),
            ..ev(hotty::kind::AUX_CLICK, Some("s"), "row")
        },
        Event {
            button: Some(hotty::BUTTON_MIDDLE),
            drag: Some(Drag {
                c: 5,
                r: 1,
                ..Drag::default()
            }),
            ..ev(hotty::kind::DRAG_START, Some("s"), "row")
        },
        Event {
            checked: Some(true),
            value: Some("on".into()),
            ..ev("change", Some("s"), "box")
        },
        Event {
            value: Some("typed".into()),
            ..ev("input", Some("s"), "f")
        },
        Event {
            fields: Some(vec![("a".into(), "1".into()), ("a".into(), "2".into())]),
            ..ev("submit", Some("s"), "form")
        },
        Event {
            fields: Some(vec![]),
            ..ev("submit", Some("s"), "form")
        },
        Event {
            fit_rows: Some(7),
            ..ev("fit", Some("s"), "")
        },
        Event {
            drag: Some(Drag {
                c: -2,
                r: 300,
                x: Some(0),
                y: None,
                tx: Some(4),
                ty: None,
                ..Drag::default()
            }),
            mods: MOD_ALT,
            ..ev("drag", Some("s"), "knob")
        },
        Event {
            hover: Some(Hover {
                c: Some(3),
                r: Some(1),
                out: false,
            }),
            ..ev("hover", Some("s"), "row")
        },
        Event {
            hover: Some(Hover {
                c: None,
                r: None,
                out: true,
            }),
            ..ev("hover", Some("s"), "")
        },
        Event {
            view: Some(View {
                areas: BTreeMap::from([("a".into(), cells)]),
                at_end: true,
            }),
            ..ev("view", Some("s"), "")
        },
        Event {
            command: Some(Command {
                name: "paste".into(),
                key: "ctrl+v".into(),
                text: "hi".into(),
                has_text: true,
                times: 1,
            }),
            ..ev("command", None, "")
        },
        Event {
            command: Some(Command {
                name: "copy".into(),
                ..Command::default()
            }),
            ..ev("command", None, "")
        },
        Event {
            changed: Some(Caps {
                scheme: Some("dark".into()),
                features: Some(vec![]),
                ..Caps::default()
            }),
            ..ev("caps", None, "")
        },
        ev("focus", Some("s"), "name"),
        ev("blur", Some("s"), ""),
    ];
    for want in events {
        let s = encode_event(&want);
        let mut got = event_of(s.clone());
        got.message = Message::default();
        assert_eq!(got, want, "{s:?}");
    }
}

#[test]
fn what_0_10_adds_reads_back() {
    let drag = Some(Drag {
        c: 1,
        r: 0,
        x: Some(2),
        ..Drag::default()
    });
    let events = vec![
        Event {
            pointer: POINTER_TOUCH.into(),
            count: Some(1),
            ..ev(kind::CLICK, Some("s"), "ok")
        },
        Event {
            pointer: POINTER_MOUSE.into(),
            ..ev(kind::PRESS, Some("s"), "")
        },
        Event {
            pointer: POINTER_PEN.into(),
            c: Some(3),
            r: Some(2),
            ..ev(kind::CONTEXT_MENU, Some("s"), "row")
        },
        Event {
            pointer: POINTER_TOUCH.into(),
            finger: Some(1),
            button: Some(BUTTON_PRIMARY),
            drag: drag.clone(),
            ..ev(kind::DRAG_START, Some("s"), "fa")
        },
        Event {
            finger: Some(0),
            drag: drag.clone(),
            ..ev(kind::DRAG, Some("s"), "fb")
        },
        Event {
            finger: Some(1),
            cut: true,
            drag,
            ..ev(kind::DRAG_END, Some("s"), "")
        },
        Event {
            pointer: POINTER_TOUCH.into(),
            mods: MOD_CTRL,
            gesture: Some(Gesture {
                c: 5,
                r: 1,
                x: Some(3),
                y: Some(1),
                fingers: 2,
                ..Gesture::default()
            }),
            ..ev(kind::GESTURE_START, Some("s"), "map")
        },
        Event {
            gesture: Some(Gesture {
                c: 6,
                r: -1,
                scale: 1.5,
                rotation: -22.5,
                fingers: 3,
                ..Gesture::default()
            }),
            ..ev(kind::GESTURE, Some("s"), "map")
        },
        Event {
            gesture: Some(Gesture {
                c: 6,
                r: 1,
                scale: 2.0,
                rotation: 540.0,
                fingers: 2,
                ..Gesture::default()
            }),
            ..ev(kind::GESTURE_END, Some("s"), "map")
        },
        Event {
            pointer: POINTER_MOUSE.into(),
            mods: MOD_CTRL,
            wheel: Some(Wheel {
                dx: 0.0,
                dy: -40.5,
                c: 3,
                r: 0,
                x: None,
                y: Some(1),
                precise: true,
            }),
            ..ev(kind::WHEEL, Some("s"), "cv")
        },
        Event {
            pointer: POINTER_MOUSE.into(),
            wheel: Some(Wheel {
                dx: 8.0,
                c: 1,
                r: 1,
                ..Wheel::default()
            }),
            ..ev(kind::WHEEL, Some("s"), "cv")
        },
        Event {
            pointer: POINTER_TOUCH.into(),
            ..ev(kind::POINTER, None, "")
        },
    ];
    for want in events {
        let s = encode_event(&want);
        let mut got = event_of(s.clone());
        got.message = Message::default();
        assert_eq!(got, want, "{s:?}");
    }
}

#[test]
fn what_0_10_adds_is_written_only_where_set_and_on_its_kinds() {
    // Unset: a press on nothing with an id has no detail, and a drag's
    // events no finger, pointer or cut.
    let press = event_of(encode_event(&ev(kind::PRESS, Some("s"), "")));
    assert!(press.message.payload.is_empty());
    let drag = Some(Drag::default());
    let end = event_of(encode_event(&Event {
        drag: drag.clone(),
        ..ev(kind::DRAG_END, Some("s"), "")
    }));
    assert_eq!(
        (end.finger, end.cut, end.pointer.as_str()),
        (None, false, "")
    );
    // A pointer on a drag's drag and a cut on its dragstart are not theirs.
    let e = event_of(encode_event(&Event {
        pointer: POINTER_TOUCH.into(),
        cut: true,
        drag,
        ..ev(kind::DRAG, Some("s"), "")
    }));
    assert!(!e.message.payload.windows(3).any(|w| w == b"cut"));
    assert!(!e.message.payload.windows(7).any(|w| w == b"pointer"));
    // A gesturestart has no scale or rotation; a gesture no mods or pointer.
    let g = Some(Gesture {
        fingers: 2,
        ..Gesture::default()
    });
    let start = encode_event(&Event {
        gesture: g.clone(),
        ..ev(kind::GESTURE_START, Some("s"), "map")
    });
    let start = event_of(start);
    assert!(!start.message.payload.windows(5).any(|w| w == b"scale"));
    let moved = event_of(encode_event(&Event {
        gesture: g,
        mods: MOD_CTRL,
        pointer: POINTER_TOUCH.into(),
        ..ev(kind::GESTURE, Some("s"), "map")
    }));
    assert_eq!((moved.mods, moved.pointer.as_str()), (0, ""));
    // The terminal's events name no surface and no element (SPEC §9),
    // and a wheel's pixels are floats.
    let p = command(encode_event(&Event {
        pointer: POINTER_PEN.into(),
        ..ev(kind::POINTER, Some("s"), "x")
    }));
    assert_eq!((p.get("s"), p.get("t")), (None, None));
    for k in [kind::COMMAND, kind::CAPS] {
        let c = command(encode_event(&ev(k, Some("s"), "x")));
        assert_eq!((c.get("s"), c.get("t")), (None, None), "{k}");
    }
    let w = event_of(encode_event(&Event {
        wheel: Some(Wheel {
            dy: 2.0,
            ..Wheel::default()
        }),
        ..ev(kind::WHEEL, Some("s"), "cv")
    }));
    assert_eq!(w.wheel.map(|w| w.dy), Some(2.0));
}

#[test]
fn what_0_11_adds_reads_back() {
    let step = |x, y| Some(Step { x, y });
    let events = vec![
        Event {
            pointer: POINTER_TOUCH.into(),
            count: Some(1),
            step: step(Some(5), Some(1)),
            ..ev(kind::CLICK, Some("s"), "cv")
        },
        Event {
            pointer: POINTER_TOUCH.into(),
            step: step(Some(3), None),
            ..ev(kind::PRESS, Some("s"), "cv")
        },
        Event {
            button: Some(BUTTON_MIDDLE),
            c: Some(8),
            r: Some(0),
            step: step(None, Some(2)),
            ..ev(kind::AUX_CLICK, Some("s"), "cv")
        },
        Event {
            pointer: POINTER_MOUSE.into(),
            c: Some(6),
            r: Some(0),
            step: step(Some(0), Some(0)),
            ..ev(kind::CONTEXT_MENU, Some("s"), "cv")
        },
        Event {
            pointer: POINTER_PEN.into(),
            mods: MOD_CTRL,
            move_: Some(Move {
                c: Some(3),
                r: Some(1),
                x: Some(30),
                y: None,
                out: false,
            }),
            ..ev(kind::MOVE, Some("s"), "cv")
        },
        Event {
            move_: Some(Move {
                out: true,
                ..Move::default()
            }),
            ..ev(kind::MOVE, Some("s"), "cv")
        },
        Event {
            drag: Some(Drag {
                c: 9,
                r: 0,
                x: Some(300),
                y: Some(4000),
                points: vec![
                    Point {
                        x: 200,
                        y: 3999,
                        ms: 255,
                    },
                    Point {
                        x: 300,
                        y: 4000,
                        ms: 70000,
                    },
                ],
                pressure: vec![1.0, 0.5],
                ..Drag::default()
            }),
            ..ev(kind::DRAG, Some("s"), "br")
        },
        Event {
            cut: true,
            drag: Some(Drag {
                c: 3,
                r: 0,
                x: Some(2),
                points: vec![Point { x: 2, y: 0, ms: 33 }],
                ..Drag::default()
            }),
            ..ev(kind::DRAG_END, Some("s"), "br")
        },
        Event {
            command: Some(Command {
                name: "undo".into(),
                key: "ctrl+z".into(),
                times: 3,
                ..Command::default()
            }),
            ..ev(kind::COMMAND, None, "")
        },
    ];
    for want in events {
        let s = encode_event(&want);
        let mut got = event_of(s.clone());
        got.message = Message::default();
        assert_eq!(got, want, "{s:?}");
    }
}

#[test]
fn what_0_11_adds_is_written_only_where_set_and_typed() {
    // A whole pressure goes as a float, which a reader takes (SPEC §3.3).
    let d = event_of(encode_event(&Event {
        drag: Some(Drag {
            points: vec![Point::default()],
            pressure: vec![1.0],
            ..Drag::default()
        }),
        ..ev(kind::DRAG, Some("s"), "br")
    }));
    assert_eq!(d.drag.map(|d| d.pressure), Some(vec![1.0]));
    assert!(d.message.payload.windows(1).any(|w| w == [0xcb]));
    // A dragstart carries no points: they start after it.
    let start = event_of(encode_event(&Event {
        drag: Some(Drag {
            points: vec![Point::default()],
            ..Drag::default()
        }),
        ..ev(kind::DRAG_START, Some("s"), "br")
    }));
    assert!(!start.message.payload.windows(3).any(|w| w == b"pts"));
    // Unset, as in a 0.10 session: no steps, no points, no times.
    let click = event_of(encode_event(&ev(kind::CLICK, Some("s"), "b")));
    assert_eq!(click.step, None);
    let once = event_of(encode_event(&Event {
        command: Some(Command {
            name: "undo".into(),
            ..Command::default()
        }),
        ..ev(kind::COMMAND, None, "")
    }));
    assert_eq!(once.command().map(|c| c.times), Some(1));
    assert!(!once.message.payload.windows(5).any(|w| w == b"times"));
    // A move with no cell and not out has no detail.
    let m = event_of(encode_event(&Event {
        move_: Some(Move::default()),
        ..ev(kind::MOVE, Some("s"), "cv")
    }));
    assert_eq!(m.move_, None);
}

#[test]
fn pace_ack_and_ready_read_as_a_host_reads_them() {
    use hotty::host::{Answer, EditTake, answer_of, edit_of};
    let p = placement_of(&command(place(
        "card",
        &Placement {
            pace: Some(false),
            ..Placement::new(40, 2)
        },
    )))
    .unwrap();
    assert_eq!(p.pace, Some(false));
    assert_eq!(
        placement_of(&command(place("card", &Placement::new(40, 2))))
            .unwrap()
            .pace,
        None
    );

    assert_eq!(
        edit_of(&command(edit(["copy", "undo"]).pace())),
        EditTake {
            names: vec!["copy".into(), "undo".into()],
            pace: true,
        }
    );
    assert_eq!(edit_of(&command(edit([""; 0]))), EditTake::default());

    assert_eq!(
        answer_of(&command(ready("x").ack(4))).unwrap(),
        Some(Answer {
            surface: Some("x".into()),
            ack: 4,
        })
    );
    assert_eq!(
        answer_of(&command(ready("").ack(0))).unwrap(),
        Some(Answer {
            surface: None,
            ack: 0,
        })
    );
    assert_eq!(answer_of(&command(set_text("x", "t", "1"))).unwrap(), None);
    for bad in ["", "-1", "1.0", "x", "9007199254740992"] {
        let m = msg(&[("a", "ready"), ("s", "x"), ("ack", bad)], b"");
        let e = answer_of(&m).unwrap_err();
        assert_eq!(
            (e.code.as_str(), e.re.as_str()),
            ("EINVAL", "ready"),
            "{bad}"
        );
    }
    assert_eq!(
        ack_of(&msg(&[("a", "ready"), ("ack", "9007199254740991")], b"")),
        Some((1 << 53) - 1)
    );
}

#[test]
fn a_relay_sets_its_own_ack() {
    let m = command(set_text("inner", "t", "1").n(3).ack(9));
    let c = with_ack(&m.control, 2);
    assert_eq!(c.to_string(), "a=delta:s=inner:n=3:ack=2");
    let again = command(encode(&c, &m.payload));
    assert_eq!(ack_of(&again), Some(2));
}

#[test]
fn a_primary_press_is_written_with_no_button_c_or_r() {
    let s = encode_event(&Event {
        area: Some(Area {
            c: 1,
            r: 2,
            w: 3,
            h: 4,
        }),
        ..ev("press", Some("s"), "row")
    });
    let e = event_of(s);
    assert_eq!((e.button, e.c, e.r), (None, None, None));
    // A map of the area alone: one entry, and no key `button`.
    assert_eq!(e.message.payload[0], 0x81);
    assert!(!e.message.payload.windows(6).any(|w| w == b"button"));
}

#[test]
fn a_relay_passes_a_detail_on_as_it_came() {
    let mut e = event_of(encode_event(&Event {
        value: Some("x".into()),
        ..ev("input", Some("inner"), "f")
    }));
    e.surface = Some("outer-inner".into());
    let again = event_of(encode_event(&e));
    assert_eq!(again.surface.as_deref(), Some("outer-inner"));
    assert_eq!(again.value.as_deref(), Some("x"));
    assert_eq!(again.message.payload, e.message.payload);
}

// --- a program's output, split ---------------------------------------------

// What a splitter hands on, as owned pieces, adjacent bytes joined.
#[derive(Debug, PartialEq)]
enum Piece {
    Bytes(Vec<u8>),
    Seq(Seq, Vec<u8>),
    Command(Message),
    Invalid(&'static str),
}

fn split(pieces: &[&[u8]]) -> Vec<Piece> {
    let mut s = Splitter::new();
    let mut out: Vec<Piece> = Vec::new();
    for p in pieces {
        s.feed(p, &mut |o| match o {
            Output::Bytes(b) => match out.last_mut() {
                Some(Piece::Bytes(last)) => last.extend_from_slice(b),
                _ => out.push(Piece::Bytes(b.to_vec())),
            },
            Output::Seq(q, b) => out.push(Piece::Seq(q, b.to_vec())),
            Output::Command(m) => out.push(Piece::Command(m)),
            Output::Invalid(w) => out.push(Piece::Invalid(w)),
        });
    }
    out
}

fn split_every_way(stream: &[u8]) -> Vec<Piece> {
    let whole = split(&[stream]);
    for at in 0..=stream.len() {
        assert_eq!(split(&[&stream[..at], &stream[at..]]), whole, "cut at {at}");
    }
    let bytes: Vec<&[u8]> = stream.chunks(1).collect();
    assert_eq!(split(&bytes), whole, "byte by byte");
    whole
}

#[test]
fn output_splits_into_bytes_sequences_and_commands() {
    let doc_cmd = doc("card", "<p>hi</p>").to_string();
    let stream = [
        b"a\x1b[31m".as_slice(),
        b"\x1b[?1049h",
        doc_cmd.as_bytes(),
        b"\x1b]0;title\x07",
        b"\x1b[2J",
        b"\x1bc",
        b"z",
    ]
    .concat();
    let got = split_every_way(&stream);
    assert_eq!(
        got,
        vec![
            Piece::Bytes(b"a\x1b[31m".to_vec()),
            Piece::Seq(
                Seq::PrivateMode {
                    set: true,
                    modes: vec![1049]
                },
                b"\x1b[?1049h".to_vec()
            ),
            Piece::Command(Message::new(
                Control::from([("a", "doc"), ("s", "card")]),
                b"<p>hi</p>".to_vec()
            )),
            Piece::Bytes(b"\x1b]0;title\x07".to_vec()),
            Piece::Seq(Seq::EraseDisplay(2), b"\x1b[2J".to_vec()),
            Piece::Seq(Seq::Reset, b"\x1bc".to_vec()),
            Piece::Bytes(b"z".to_vec()),
        ]
    );
}

#[test]
fn a_chunked_command_comes_out_whole() {
    let data: Vec<u8> = (0..20_000u32).map(|i| (i * 7919 % 251) as u8).collect();
    let cmd = res("big", "application/octet-stream", &data).to_string();
    let stream = [b"x".as_slice(), cmd.as_bytes(), b"y"].concat();
    let got = split(&[&stream]);
    assert_eq!(got.len(), 3);
    let Piece::Command(m) = &got[1] else {
        panic!("{got:?}")
    };
    assert_eq!(m.payload, data);
    let bytes: Vec<&[u8]> = stream.chunks(997).collect();
    assert_eq!(split(&bytes), got);
}

#[test]
fn malformed_commands_are_dropped_and_said_why() {
    let got = split_every_way(b"\x1b]7279;a=ok\x1b[A");
    assert_eq!(
        got,
        vec![
            Piece::Invalid("hotty command cut short by ESC"),
            Piece::Bytes(b"\x1b[A".to_vec()),
        ]
    );
    let got = split(&[b"\x1b]7279;a b\x1b\\"]);
    assert!(matches!(got.as_slice(), [Piece::Invalid(_)]), "{got:?}");
    // A chunk cut short by another command: both reported, the second runs.
    let got = split(&[b"\x1b]7279;a=res:id=x:m=1;AAAA\x1b\\\x1b]7279;a=del\x1b\\"]);
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(matches!(got[0], Piece::Invalid(_)));
    assert!(matches!(&got[1], Piece::Command(m) if m.action() == "del"));
}

#[test]
fn a_reset_inside_another_string_is_no_reset() {
    let got = split_every_way(b"\x1bPq\x1bc\x1b\\");
    assert_eq!(got, vec![Piece::Bytes(b"\x1bPq\x1bc\x1b\\".to_vec())]);
}

// --- keys, for a host ----------------------------------------------------------

#[test]
fn key_parts_split_and_join() {
    let k = KeyParts::split("ctrl+shift+arrow_left");
    assert_eq!(k.kind(), Kind::Physical);
    assert!(k.shift());
    assert_eq!(k.name(), "ctrl+shift+arrow_left");
    assert_eq!(
        KeyParts::new(false, true, false, true, "a").name(),
        "ctrl+shift+a"
    );
    assert_eq!(char_key(SHIFT, "A"), "shift+a");
    assert_eq!(char_key(SHIFT, "!"), "!");
    assert_eq!(char_key(0, " "), "space");
}

#[test]
fn a_press_is_asked_by_the_name_the_keymap_binds() {
    let m = parse_keymap(&Platform::default(), "ctrl+key_w=program");
    let names = vec!["ctrl+key_w".to_string(), "ctrl+w".to_string()];
    assert_eq!(m.press(&names), Some("ctrl+key_w"));
    let p = Platform::new(Mod::Super);
    assert_eq!(p.edit_action("super+c").as_deref(), Some("copy"));
    assert_eq!(
        p.edit_press(&["super+key_v".into(), "super+v".into()])
            .as_deref(),
        Some("paste")
    );
    assert_eq!(p.edit_action("ctrl+c"), None);
}

// --- what hotty-blitz's hotty-wire checked of its scanner, kept -------------

/// A tiny deterministic PRNG, so the property tests need no dependency.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Everything a splitter hands on, flattened: the bytes passed on (a
/// sequence's included), the sequences, the commands and the drops.
#[derive(Default)]
struct Collected {
    bytes: Vec<u8>,
    seqs: Vec<Seq>,
    commands: Vec<Message>,
    invalid: Vec<&'static str>,
}

fn collect(s: &mut Splitter, pieces: impl Iterator<Item = Vec<u8>>) -> Collected {
    let mut out = Collected::default();
    for p in pieces {
        s.feed(&p, &mut |o| match o {
            Output::Bytes(b) => out.bytes.extend_from_slice(b),
            Output::Seq(q, b) => {
                out.bytes.extend_from_slice(b);
                out.seqs.push(q);
            }
            Output::Command(m) => out.commands.push(m),
            Output::Invalid(w) => out.invalid.push(w),
        });
    }
    out
}

// Fed in random pieces of 1 to 40 bytes.
fn split_randomly(input: &[u8], rng: &mut Lcg) -> Collected {
    let mut pieces = Vec::new();
    let mut i = 0;
    while i < input.len() {
        let n = 1 + rng.below(40.min(input.len() - i));
        pieces.push(input[i..i + n].to_vec());
        i += n;
    }
    collect(&mut Splitter::new(), pieces.into_iter())
}

/// Random terminal output that holds no hotty command.
fn noise(rng: &mut Lcg, len: usize) -> Vec<u8> {
    let pieces: [&[u8]; 14] = [
        b"hello ",
        "héllo wörld Ü ".as_bytes(),
        b"\x1b[1;31m",
        b"\x1b[0m",
        b"\x1b]0;title\x07",
        b"\x1b]8;;https://x.y\x1b\\",
        b"\x1b]72791;not ours\x07",
        b"\x1b]72;t=a:i=1\x1b\\",
        b"\x1bP1$r0m\x1b\\",
        b"\x1b_Ga=q,i=1;AAAA\x1b\\",
        b"\x1b[?25l",
        b"\x1b[H\x1b[2J",
        b"\r\n",
        b"\x1b\x1b[A",
    ];
    let mut out = Vec::new();
    while out.len() < len {
        if rng.below(4) == 0 {
            out.push((rng.below(95) + 32) as u8);
        } else {
            out.extend_from_slice(pieces[rng.below(pieces.len())]);
        }
    }
    out
}

#[test]
fn what_is_not_hottys_passes_byte_exact_however_it_is_split() {
    let mut rng = Lcg(7);
    for round in 0..300 {
        let input = noise(&mut rng, 50 + round * 3);
        let got = split_randomly(&input, &mut rng);
        assert_eq!(got.bytes, input, "round {round}");
        assert!(got.commands.is_empty());
        assert!(got.invalid.is_empty(), "{:?}", got.invalid);
    }
}

#[test]
fn commands_come_out_whole_among_noise_however_it_is_split() {
    let mut rng = Lcg(42);
    let big: String = (0..5000)
        .map(|i| format!("<div id=r{i}>row {i}</div>"))
        .collect();
    let random_big: Vec<u8> = (0..20000).map(|_| rng.next() as u8).collect();
    let commands = [
        msg(&[("a", "q"), ("n", "1")], b""),
        msg(
            &[("a", "doc"), ("s", "main")],
            "<p>héllo</p>\n<pre>a\n\tb</pre>".as_bytes(),
        ),
        msg(&[("a", "doc"), ("s", "big")], big.as_bytes()),
        msg(
            &[
                ("a", "res"),
                ("id", "blob"),
                ("type", "application/octet-stream"),
            ],
            &random_big,
        ),
    ];
    for round in 0..40 {
        let (mut input, mut passed) = (Vec::new(), Vec::new());
        for c in &commands {
            let n = noise(&mut rng, 30);
            input.extend_from_slice(&n);
            passed.extend_from_slice(&n);
            input.extend_from_slice(encode(&c.control, &c.payload).as_bytes());
        }
        let got = split_randomly(&input, &mut rng);
        assert!(got.invalid.is_empty(), "round {round}: {:?}", got.invalid);
        assert_eq!(got.bytes, passed, "round {round}");
        assert_eq!(got.commands, commands, "round {round}");
    }
}

#[test]
fn bel_ends_a_command_and_the_sequences_a_host_acts_on_are_said() {
    let input = b"\x1b[?1049h\x1b[?2026;1000l\x1b]7279;a=q:n=9\x07\x1b[2J\x1bcdone";
    let got = split_randomly(input, &mut Lcg(1));
    assert_eq!(got.commands, [msg(&[("a", "q"), ("n", "9")], b"")]);
    assert_eq!(
        got.seqs,
        [
            Seq::PrivateMode {
                set: true,
                modes: vec![1049]
            },
            Seq::PrivateMode {
                set: false,
                modes: vec![2026, 1000]
            },
            Seq::EraseDisplay(2),
            Seq::Reset,
        ]
    );
    assert_eq!(got.bytes, b"\x1b[?1049h\x1b[?2026;1000l\x1b[2J\x1bcdone");
}

fn with_max(input: &[u8], max: usize) -> Collected {
    collect(
        &mut Splitter::with_max(max),
        std::iter::once(input.to_vec()),
    )
}

#[test]
fn the_limit_is_on_decoded_bytes() {
    for (n, ok) in [(4096, true), (4097, false)] {
        let cmd = res("x", "application/octet-stream", &vec![0u8; n]);
        let got = with_max(encode_plain(&cmd.control(), cmd.payload()).as_bytes(), 4096);
        assert_eq!(got.commands.len(), usize::from(ok), "{n} bytes");
        assert_eq!(got.invalid.len(), usize::from(!ok), "{n} bytes");
    }
}

#[cfg(feature = "zlib")]
#[test]
fn zlib_past_the_limit_is_refused_not_cut_short() {
    let cmd = res("x", "application/octet-stream", &[0; 4096]);
    let packed = encode(&cmd.control(), cmd.payload());
    assert!(packed.contains("o=z"));
    assert_eq!(
        with_max(packed.as_bytes(), 4096).commands[0].payload.len(),
        4096
    );
    let got = with_max(packed.as_bytes(), 4095);
    assert!(got.commands.is_empty());
    assert_eq!(got.invalid.len(), 1);
}

#[test]
fn a_chunked_command_past_the_limit_is_dropped_whole_and_said_once() {
    let chunk = "A".repeat(400);
    let mut input = format!("\x1b]7279;a=doc:s=x:m=1;{chunk}\x1b\\");
    for _ in 0..5 {
        input += &format!("\x1b]7279;m=1;{chunk}\x1b\\");
    }
    input += &format!("\x1b]7279;m=0;{chunk}\x1b\\\x1b]7279;a=del:s=x\x1b\\");
    let got = with_max(input.as_bytes(), 1024);
    assert_eq!(got.invalid.len(), 1, "{:?}", got.invalid);
    assert_eq!(got.commands, [msg(&[("a", "del"), ("s", "x")], b"")]);
    assert!(got.bytes.is_empty());
}

#[test]
fn the_chunks_after_one_too_large_to_hold_are_dropped_too() {
    let mut input = b"\x1b]7279;a=doc:s=x:m=1;".to_vec();
    input.extend(std::iter::repeat_n(b'A', 8000));
    input.extend_from_slice(b"\x1b\\\x1b]7279;m=1;AAAA\x1b\\\x1b]7279;m=0;AAAA\x1b\\");
    input.extend_from_slice(b"\x1b]7279;a=del:s=x\x1b\\");
    let got = with_max(&input, 1024);
    assert_eq!(got.invalid, ["hotty command too large"]);
    assert_eq!(got.commands, [msg(&[("a", "del"), ("s", "x")], b"")]);
}

// --- the versions (SPEC §4, §15) ---------------------------------------------

#[test]
fn the_query_lists_every_version() {
    assert_eq!(VERSION, "0.13");
    assert_eq!(VERSIONS, ["0.11", "0.12", "0.13"]);
    let q = command(query(1));
    assert_eq!(q.get("v"), Some("0.11,0.12,0.13"));
}

fn version_of(r: &Reply) -> Option<&str> {
    r.caps.as_ref().and_then(|c| c.v.as_deref())
}

#[test]
fn a_host_answers_a_query_in_the_highest_version_it_shares() {
    for (listed, want) in [
        ("0.10,0.11", Some("0.11")),
        ("0.11,0.10", Some("0.11")),
        ("0.10", None),
        ("0.11", Some("0.11")),
        ("0.11,0.12", Some("0.12")),
        ("0.13,0.12", Some("0.13")),
        ("0.5,0.11,99.0", Some("0.11")),
        ("0.5", None),
        ("0.9", None),
        ("0.1", None),
        ("0.110", None),
        ("0.100", None),
        ("", None),
    ] {
        let q = msg(&[("a", "q"), ("n", "1"), ("v", listed)], b"");
        assert_eq!(hotty::host::answer_in(&q), want, "v={listed}");
        assert_eq!(hotty::host::speaks(&q), want.is_some(), "v={listed}");
        let r = reply_of(reply_query(&q, &Caps::default()));
        match want {
            Some(v) => assert_eq!((r.ok, version_of(&r)), (true, Some(v)), "v={listed}"),
            None => assert_eq!(
                (r.ok, r.code.as_deref(), r.detail.as_deref()),
                (false, Some("EVERSION"), Some("0.11,0.12,0.13")),
                "v={listed}"
            ),
        }
    }
    let none = msg(&[("a", "q"), ("n", "1")], b"");
    assert_eq!(hotty::host::answer_in(&none), None);
}

#[test]
fn the_detector_takes_either_version_and_refuses_others() {
    for (v, native) in [
        ("0.10", false),
        ("0.11", true),
        ("0.12", true),
        ("0.13", true),
        ("99.0", false),
        ("0.9", false),
        ("0.8", false),
        ("0.7", false),
        ("0.6", false),
        ("0.5", false),
    ] {
        let mut d = Detector::new(1);
        d.start(0);
        let caps = Caps {
            v: Some(v.into()),
            ..Caps::default()
        };
        let r = reply_of(reply_ok(
            &command(query(1)),
            &[],
            &hotty::host::caps_body(&caps),
        ));
        assert!(d.reply(&r, 10), "v={v}: it answers the query");
        assert_eq!(
            d.state(),
            if native { State::Native } else { State::Text },
            "v={v}"
        );
        assert_eq!(d.caps().and_then(|c| c.v.as_deref()), native.then_some(v));
    }
}

#[test]
fn what_local_feedback_adds_reads_back() {
    let at = |x, y| Some(Vec2 { x, y });
    let drag = Some(Drag {
        c: 4,
        r: 1,
        ..Drag::default()
    });
    let end = Event {
        drag: drag.clone(),
        translation: at(30.0, -2.5),
        velocity: at(0.0, 1.25),
        to: "right".into(),
        ..ev(kind::DRAG_END, Some("s"), "")
    };
    let e = event_of(encode_event(&end));
    assert_eq!(
        (e.translation, e.velocity, e.to),
        (at(30.0, -2.5), at(0.0, 1.25), "right".to_string())
    );
    // They are a dragend's alone.
    let moved = event_of(encode_event(&Event {
        kind: kind::DRAG.into(),
        ..end
    }));
    assert_eq!(
        (moved.translation, moved.velocity, moved.to.as_str()),
        (None, None, "")
    );
    let e = event_of(encode_event(&Event {
        to: "down".into(),
        ..ev(kind::AIM, Some("s"), "sheet")
    }));
    assert_eq!(e.to, "down");
    let e = event_of(encode_event(&Event {
        translation: at(-120.0, 0.0),
        to: "left".into(),
        ..ev(kind::WHEEL_END, Some("s"), "toast")
    }));
    assert_eq!((e.translation, e.to.as_str()), (at(-120.0, 0.0), "left"));
}

#[test]
fn a_session_before_0_12_hears_none_of_its_fields() {
    let at = |x, y| Some(Vec2 { x, y });
    let e = Event {
        drag: Some(Drag::default()),
        translation: at(30.0, -2.5),
        velocity: at(0.0, 1.25),
        to: "right".into(),
        ..ev(kind::DRAG_END, Some("s"), "")
    };
    let d = event_of(hotty::host::encode_event_in(&e, "0.11"));
    assert_eq!((d.translation, d.velocity, d.to.as_str()), (None, None, ""));
    let e = Event {
        gesture: Some(Gesture {
            fingers: 2,
            ..Gesture::default()
        }),
        translation: at(4.0, 0.0),
        origin: at(1.0, 2.0),
        to: "2".into(),
        ..ev(kind::GESTURE_END, Some("s"), "map")
    };
    let g = event_of(hotty::host::encode_event_in(&e, "0.11"));
    assert_eq!((g.translation, g.origin, g.to.as_str()), (None, None, ""));
}

#[test]
fn a_gestures_turn_is_angle_before_0_12() {
    let e = Event {
        gesture: Some(Gesture {
            rotation: 12.5,
            fingers: 2,
            ..Gesture::default()
        }),
        ..ev(kind::GESTURE, Some("s"), "map")
    };
    for (version, key, other) in [("0.12", "rotation", "angle"), ("0.11", "angle", "rotation")] {
        let wire = hotty::host::encode_event_in(&e, version);
        let read = event_of(wire);
        let has = |k: &str| {
            let k = k.as_bytes();
            read.message.payload.windows(k.len()).any(|w| w == k)
        };
        assert!(has(key) && !has(other), "{version}");
        assert_eq!(read.gesture.map(|g| g.rotation), Some(12.5), "{version}");
    }
}

#[test]
fn the_host_and_program_agree_on_motion_details() {
    for k in [kind::MOTION, kind::CAMERA] {
        let commit = k == kind::MOTION;
        let e = Event {
            rev: Some(13),
            travel: Some(hotty::Vec2 { x: -3.5, y: 1.0 }),
            drop: Some("row".into()),
            camera: Some([10.25, -8.0, 0.5]),
            phase: Some("rest".into()),
            cut: true,
            ..ev(k, Some("canvas"), if commit { "go" } else { "" })
        };
        let d = event_of(hotty::host::encode_event_in(&e, "0.13"));
        assert_eq!(d.rev, e.rev);
        assert_eq!(d.camera, e.camera);
        assert_eq!(d.phase, if commit { None } else { e.phase });
        assert_eq!(d.cut, !commit);
        assert_eq!(d.travel, if commit { e.travel } else { None });
        assert_eq!(d.drop, if commit { e.drop } else { None });
    }
    let landed = Event {
        rev: Some(300),
        ..ev(kind::LANDED, Some("canvas"), "")
    };
    let d = event_of(hotty::host::encode_event_in(&landed, "0.13"));
    assert_eq!(d.rev, Some(300));
    assert_eq!(d.message.payload, b"\x81\xa3rev\xcd\x01\x2c");
}
