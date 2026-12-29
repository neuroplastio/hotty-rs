//! A program's commands, as a host or a relay reads them.

use crate::commands::{
    FieldChange, MENU_DEPTH, MenuItem, MenuTree, Op, Placement, Quiet, TOUCH_MAX, TouchArea,
    TouchDrag, Window, ZONES_MAX, Zone,
};
use crate::messages::{Error, Message};
use crate::msgpack::{self, Value};
use crate::{MAX_SIZE, OPS, VERSIONS, code};

/// The `EINVAL` a host answers a command with: what was wrong, and the op
/// at fault in a delta.
fn invalid(m: &Message, detail: impl Into<String>, op: Option<usize>) -> Error {
    Error {
        code: code::EINVAL.to_string(),
        detail: detail.into(),
        re: m.action().to_string(),
        surface: m.get("s").map(str::to_string),
        op: op.and_then(|i| u32::try_from(i).ok()),
    }
}

// The body as one msgpack map, read strictly (SPEC §3.3, SDK.md §3.9).
fn map_of(m: &Message) -> Option<Value> {
    msgpack::read(&m.payload).filter(|v| matches!(v, Value::Map(_)))
}

// A str field: absent is empty, another type an error.
fn text(of: &Value, name: &str) -> Result<String, String> {
    match of.get(name) {
        None => Ok(String::new()),
        Some(Value::Str(s)) => Ok(s.clone()),
        Some(_) => Err(format!("{name} is not a str")),
    }
}

// An array field: absent is empty, another type an error.
fn list<'a>(of: &'a Value, name: &str) -> Result<&'a [Value], String> {
    match of.get(name) {
        None => Ok(&[]),
        Some(Value::Array(a)) => Ok(a),
        Some(_) => Err(format!("{name} is not an array")),
    }
}

/// The quiet level a command asks for (SPEC §3.5): its `q` when that is 0,
/// 1 or 2, and otherwise what the wire implies: 0 for a query and for a
/// command with `n`, 1 for any other.
pub fn quiet_of(m: &Message) -> Quiet {
    match m.get("q") {
        Some("0") => Quiet::ReplyAlways,
        Some("1") => Quiet::ReplyOnError,
        Some("2") => Quiet::NoReply,
        _ if matches!(m.action(), "q" | "hit") || m.get("n").is_some() => Quiet::ReplyAlways,
        _ => Quiet::ReplyOnError,
    }
}

/// The version a host answers a query in (`v`, comma-separated, SPEC §4):
/// the highest of [`VERSIONS`] the query lists, or `None` when it lists none
/// (or no `v`). The host speaks that version to the program from then on,
/// and the capabilities' `v` is it ([`reply_query`](crate::host::reply_query)).
pub fn answer_in(query: &Message) -> Option<&'static str> {
    let listed = query.get("v")?;
    VERSIONS
        .iter()
        .rev()
        .copied()
        .find(|v| listed.split(',').any(|l| l == *v))
}

/// Whether a query lists a version of [`VERSIONS`] (`v`, comma-separated,
/// SPEC §4): whether [`answer_in`] has one. A host that speaks these answers
/// such a query with its capabilities, and any other with `EVERSION`
/// ([`reply_query`](crate::host::reply_query)).
pub fn speaks(query: &Message) -> bool {
    answer_in(query).is_some()
}

/// The cell a program asks a surface about (SPEC §9.7), counted from the
/// surface's top-left cell and negative above it and to its left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    /// The column in the surface.
    pub c: i64,
    /// The row in the surface.
    pub r: i64,
}

/// Reads a hit query's cell (SPEC §9.7). A missing `c` or `r`, or one that
/// is not a whole decimal number with an optional minus, is `EINVAL`.
/// The host checks the surface's existence and attachment itself.
pub fn hit_of(m: &Message) -> Result<Hit, Error> {
    let cell = |key| {
        let value = m.get(key).unwrap_or_default();
        let digits = value.strip_prefix('-').unwrap_or(value);
        if !digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && let Ok(n) = value.parse()
        {
            return Ok(n);
        }
        Err(invalid(m, format!("hit needs a whole decimal {key}"), None))
    };
    Ok(Hit {
        c: cell("c")?,
        r: cell("r")?,
    })
}

/// Reads a delta's ops (SPEC §6.1), checking the whole body before any op
/// applies. It is `EINVAL`, with [`Error::op`] the index of the first op at
/// fault where one is, when the body does not decode or is not `{"ops":
/// [op]}` with at least one op; an op is not a map, holds `op`, `t`, `k` or
/// `v` as anything but a str, or names an op the table does not have; an op
/// lacks the `t` it needs (every op but `morph`, whose empty `t` is none,
/// and `scroll`, whose empty `t` is the root) or
/// the `k` of `attr`, `unattr` and `var`; or `reveal` has a `v` other than
/// `start` or `end`, or `scroll` has no scroll action. A `v` an op does not take is dropped, and so is a key
/// the table does not name.
pub fn delta_of(m: &Message) -> Result<Vec<Op>, Error> {
    use msgpack::Head;
    // The body is checked whole, then walked in place: an op's strs are
    // copied once, into it.
    let mut w = msgpack::Walk::new(&m.payload);
    let root = match msgpack::valid(&m.payload).then(|| w.head()).flatten() {
        Some(Head::Map(n)) => n,
        _ => return Err(invalid(m, "the delta's body does not decode", None)),
    };
    let not_ops = || invalid(m, "the delta's body is not {\"ops\": [op]}", None);
    let mut count = None;
    for _ in 0..root {
        let Some(Head::Str(k)) = w.head() else {
            return Err(not_ops());
        };
        if k != "ops" {
            w.skip().ok_or_else(not_ops)?;
            continue;
        }
        count = match w.head() {
            Some(Head::Array(0)) => return Err(invalid(m, "the delta has no ops", None)),
            Some(Head::Array(n)) => Some(n),
            _ => return Err(not_ops()),
        };
        break;
    }
    let count = count.ok_or_else(not_ops)?;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let at = |detail: String| invalid(m, detail, Some(i));
        let Some(Head::Map(n)) = w.head() else {
            return Err(at(format!("op {i} is not a map")));
        };
        // op, t, k and v, each a str or not; a key the table does not name
        // is passed over.
        let mut fields: [Option<Option<&str>>; 4] = [None; 4];
        for _ in 0..n {
            let Some(Head::Str(k)) = w.head() else {
                return Err(at(format!("op {i} is not a map")));
            };
            let slot = match k {
                "op" => 0,
                "t" => 1,
                "k" => 2,
                "v" => 3,
                _ => {
                    w.skip().ok_or_else(|| at(format!("op {i} is not a map")))?;
                    continue;
                }
            };
            let entries = match w.head() {
                Some(Head::Str(v)) => {
                    fields[slot] = Some(Some(v));
                    continue;
                }
                Some(Head::Map(n)) => 2 * n,
                Some(Head::Array(n)) => n,
                _ => 0,
            };
            // Not a str: its entries, if any, are passed over, and the
            // fields checked in their order below.
            for _ in 0..entries {
                w.skip().ok_or_else(|| at(format!("op {i} is not a map")))?;
            }
            fields[slot] = Some(None);
        }
        let [op, t, k, v] = fields;
        // A field absent, a str, or (Err) something else.
        fn str_of(f: Option<Option<&str>>) -> Result<Option<&str>, ()> {
            f.map_or(Ok(None), |s| s.map(Some).ok_or(()))
        }
        let field =
            |name: &str, f| str_of(f).map_err(|()| at(format!("op {i}: {name} is not a str")));
        let name = field("op", op)?.ok_or_else(|| at(format!("op {i} names no op")))?;
        if !OPS.contains(&name) {
            return Err(at(format!("op {i}: unknown op {name}")));
        }
        let (t, k, v) = (field("t", t)?, field("k", k)?, field("v", v)?);
        if !matches!(name, "morph" | "scroll") && t.is_none_or(str::is_empty) {
            return Err(at(format!("op {i}: {name} needs t")));
        }
        if matches!(name, "attr" | "unattr" | "var") && k.is_none_or(str::is_empty) {
            return Err(at(format!("op {i}: {name} needs k")));
        }
        let v = v.filter(|_| !matches!(name, "remove" | "unattr"));
        if name == "reveal" && v.is_some_and(|v| !matches!(v, "start" | "end")) {
            return Err(at(format!("op {i}: reveal takes start, end or nothing")));
        }
        if name == "scroll" && !v.is_some_and(crate::keys::is_scroll) {
            return Err(at(format!("op {i}: scroll needs a scroll action")));
        }
        out.push(Op {
            op: name.to_string(),
            target: t.unwrap_or_default().to_string(),
            key: k.unwrap_or_default().to_string(),
            value: v.map(str::to_string),
        });
    }
    Ok(out)
}

/// Reads a menu (SPEC §10.7): `None` for a command with no body, which
/// leaves the program no menu. Every field of the tree is filled: empty
/// strs, `enabled` false where an item has none, and no items for an
/// action. A body that is no menu, holds a field of another type, or nests
/// its items deeper than [`MENU_DEPTH`] is `EINVAL`. A command with `show`
/// is not a menu: [`menu_show_of`] reads it.
pub fn menu_of(m: &Message) -> Result<Option<MenuTree>, Error> {
    if m.payload.is_empty() {
        return Ok(None);
    }
    let Some(root) = map_of(m) else {
        return Err(invalid(m, "the menu's body does not decode", None));
    };
    fn items(of: &Value, depth: usize) -> Result<Vec<MenuItem>, String> {
        let list = list(of, "items")?;
        if depth > MENU_DEPTH && !list.is_empty() {
            return Err(format!("items nest more than {MENU_DEPTH} deep"));
        }
        list.iter()
            .map(|i| {
                if !matches!(i, Value::Map(_)) {
                    return Err("an item is not a map".to_string());
                }
                Ok(MenuItem {
                    key: text(i, "key")?,
                    label: text(i, "label")?,
                    name: text(i, "name")?,
                    enabled: match i.get("enabled") {
                        None => false,
                        Some(Value::Bool(b)) => *b,
                        Some(_) => return Err("enabled is not a bool".to_string()),
                    },
                    items: items(i, depth + 1)?,
                })
            })
            .collect()
    }
    let tree = (|| {
        Ok::<_, String>(MenuTree {
            label: text(&root, "label")?,
            items: items(&root, 1)?,
        })
    })();
    tree.map(Some).map_err(|e| invalid(m, e, None))
}

/// Reads `a=menu:show=1`'s keys (SPEC §10.7): the keys typed, as the program
/// names them, whose level to show. No body, or no `seq` in it, is the top
/// level: none. A body that is no map, or whose `seq` is not an array of
/// strs, is `EINVAL`.
pub fn menu_show_of(m: &Message) -> Result<Vec<String>, Error> {
    if m.payload.is_empty() {
        return Ok(Vec::new());
    }
    let Some(root) = map_of(m) else {
        return Err(invalid(m, "the body does not decode", None));
    };
    list(&root, "seq")
        .and_then(|seq| {
            seq.iter()
                .map(|k| {
                    k.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| "seq holds a non-str".to_string())
                })
                .collect()
        })
        .map_err(|e| invalid(m, e, None))
}

/// Read and validate a complete replacement for one screen's input
/// zones (SPEC §9.13). A host checks negotiation before applying it.
pub fn zones_of(m: &Message) -> Result<Vec<Zone>, Error> {
    if m.payload.is_empty() {
        return Ok(Vec::new());
    }
    let root = map_of(m).ok_or_else(|| invalid(m, "invalid zones map", None))?;
    let Some(Value::Array(areas)) = root.get("areas") else {
        return Err(invalid(m, "expected an areas array", None));
    };
    if areas.len() > ZONES_MAX {
        return Err(invalid(m, "too many zones", None));
    }
    let mut ids = std::collections::BTreeSet::new();
    let mut out = Vec::with_capacity(areas.len());
    for (i, a) in areas.iter().enumerate() {
        let bad = |field: &str| invalid(m, format!("invalid zone {i} field {field}"), None);
        let id = a
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| crate::valid_name(s) && ids.insert(*s))
            .ok_or_else(|| bad("id"))?;
        let number = |k: &str, min: i64| {
            a.get(k)
                .and_then(Value::as_int)
                .filter(|&v| v >= min)
                .map(|v| v as u64)
                .ok_or_else(|| bad(k))
        };
        let flag = |k: &str| match a.get(k) {
            None => Ok(false),
            Some(Value::Bool(v)) => Ok(*v),
            _ => Err(bad(k)),
        };
        let mut wheel = Vec::new();
        for v in list(a, "wheel").map_err(|_| bad("wheel"))? {
            let mask = v
                .as_int()
                .filter(|n| (1..=15).contains(n))
                .ok_or_else(|| bad("wheel"))? as u8;
            if wheel.contains(&mask) {
                return Err(bad("wheel"));
            }
            wheel.push(mask);
        }
        let swipe = flag("swipe")?;
        let gesture = flag("gesture")?;
        if !swipe && !gesture && wheel.is_empty() {
            return Err(invalid(m, format!("zone {i} selects no input"), None));
        }
        out.push(Zone {
            id: id.to_owned(),
            c: number("c", 0)?,
            r: number("r", 0)?,
            w: number("w", 1)?,
            h: number("h", 1)?,
            swipe,
            gesture,
            wheel,
        });
    }
    Ok(out)
}

/// Reads `a=touch`'s areas (SPEC §9.6): none for a command with no body. A
/// body that is not `{"areas": [area]}`, an area without one of `c`, `r`,
/// `w`, `h` and `drag` or with one of another type (an int sent as a float
/// among them), `c` or `r` under 0, `w` or `h` under 1, a `drag` other than
/// `x`, `y` and `xy`, or more than [`TOUCH_MAX`] areas is `EINVAL`.
pub fn touch_of(m: &Message) -> Result<Vec<TouchArea>, Error> {
    if m.payload.is_empty() {
        return Ok(Vec::new());
    }
    let Some(root) = map_of(m) else {
        return Err(invalid(m, "the body does not decode", None));
    };
    let areas = match root.get("areas") {
        Some(Value::Array(a)) => a,
        Some(_) => return Err(invalid(m, "areas is not an array", None)),
        None => return Err(invalid(m, "the body is not {\"areas\": [area]}", None)),
    };
    if areas.len() > TOUCH_MAX {
        let n = areas.len();
        return Err(invalid(
            m,
            format!("{n} areas, more than {TOUCH_MAX}"),
            None,
        ));
    }
    areas
        .iter()
        .enumerate()
        .map(|(i, a)| {
            if !matches!(a, Value::Map(_)) {
                return Err(format!("area {i} is not a map"));
            }
            let int = |name: &str, least: i64| match a.get(name) {
                Some(Value::Int(v)) if *v >= least => Ok(u32::try_from(*v).unwrap_or(u32::MAX)),
                Some(Value::Int(_)) => Err(format!("area {i}: {name} is under {least}")),
                Some(_) => Err(format!("area {i}: {name} is not an int")),
                None => Err(format!("area {i} has no {name}")),
            };
            let drag = match a.get("drag") {
                Some(Value::Str(d)) => match d.as_str() {
                    "x" => TouchDrag::X,
                    "y" => TouchDrag::Y,
                    "xy" => TouchDrag::Xy,
                    _ => return Err(format!("area {i}: drag {d:?} is not x, y or xy")),
                },
                Some(_) => return Err(format!("area {i}: drag is not a str")),
                None => return Err(format!("area {i} has no drag")),
            };
            Ok(TouchArea {
                c: int("c", 0)?,
                r: int("r", 0)?,
                w: int("w", 1)?,
                h: int("h", 1)?,
                drag,
            })
        })
        .collect::<Result<_, _>>()
        .map_err(|e| invalid(m, e, None))
}

/// Reads a placement (SPEC §5.2): `rows` 0 for `r=auto` or none, and the
/// window as the command gives it, its defaults filled in: `w` reaches the
/// surface's right edge, and `h` its bottom, which with `rows` 0 is the
/// host's to find (`h` 0). A placement that leaves `press`, `fit`, `hover`
/// or `pace` out, or gives one a value other than `0` or `1`, has it
/// `None`; a host leaves `pace` as it was in a 0.10 session, where it is a
/// key the session does not know (SPEC §9.10). It is a
/// `backdrop` with `b=1` only: without `b`, or with any other value, it is
/// above the cells. A host without the feature `backdrop` ignores it, and a
/// relay that places the surface again with [`place`](crate::place) passes
/// it on. A command without `c`, or with a size, a window or a `z` out of
/// range, is `EINVAL`.
pub fn placement_of(m: &Message) -> Result<Placement, Error> {
    let num = |k: &str, default: i64, lo: i64, hi: i64| -> Option<i64> {
        match m.get(k) {
            None => Some(default),
            Some(v) => v.parse::<i64>().ok().filter(|n| (lo..=hi).contains(n)),
        }
    };
    let max = i64::from(MAX_SIZE);
    if m.get("c").is_none() {
        return Err(invalid(m, "place needs c=<cols>", None));
    }
    let cols = num("c", 0, 1, max).ok_or_else(|| invalid(m, "c out of range", None))?;
    let rows = match m.get("r") {
        None | Some("auto") => 0,
        Some(_) => num("r", 0, 1, max).ok_or_else(|| invalid(m, "r out of range", None))?,
    };
    let window = if ["x", "y", "w", "h"].iter().any(|k| m.get(k).is_some()) {
        // A default is not range-checked: with auto rows, an h left out is
        // 0, the host's to find.
        let x = num("x", 0, 0, max - 1);
        let y = num("y", 0, 0, max - 1);
        let w = x.and_then(|x| num("w", cols - x, 1, max));
        let h = y.and_then(|y| num("h", (rows - y).max(0), 1, max));
        match (x, y, w, h) {
            (Some(x), Some(y), Some(w), Some(h))
                if w >= 1 && x + w <= cols && (rows == 0 || (h >= 1 && y + h <= rows)) =>
            {
                Some(Window {
                    x: x as u32,
                    y: y as u32,
                    w: w as u32,
                    h: h as u32,
                })
            }
            _ => return Err(invalid(m, "the window is not inside the surface", None)),
        }
    } else {
        None
    };
    let z = num("z", 0, -1000, 1000)
        .ok_or_else(|| invalid(m, "z is an integer from -1000 to 1000", None))?;
    let flag = |k: &str| match m.get(k) {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    };
    Ok(Placement {
        cols: cols as u32,
        rows: rows as u32,
        window,
        z: z as i32,
        press: flag("p"),
        fit: flag("f"),
        hover: flag("v"),
        keep_cursor: m.get("C") == Some("1"),
        backdrop: m.get("b") == Some("1"),
        pace: flag("pace"),
        keep_keyboard: m.get("keep") == Some("1"),
    })
}

/// What a command answers of a paced surface's events, or of the terminal's
/// stream's (SPEC §9.10): its `ack`, a count of the events the host sent
/// there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// The surface the command names (`s`); `None` for the terminal's
    /// stream, a command with none, as `a=ready:ack=<n>`.
    pub surface: Option<String>,
    /// How many of the surface's events, or the stream's, the program is
    /// done with: every round whose events are all within it is answered.
    /// One no greater than the last the host heard answers nothing, and
    /// one past what it sent is taken as all of them.
    pub ack: u64,
}

/// Reads the `ack` any command carries (SPEC §9.10): `None` for a command
/// without one, which answers nothing. One that is not a whole number from
/// 0 to 2^53 − 1 in decimal is `EINVAL`, and the command is not applied. A
/// command answers whether it succeeds or fails otherwise, and at its last
/// chunk; `a=ready` answers and does nothing else, and is replied to as any
/// command (SPEC §3.6). An `ack` to a surface that is not paced, or an
/// `a=ready` to one, does nothing and is no error. In a 0.10 session `ack`
/// is a key the host does not know, and `a=ready` is `EINVAL`: the host
/// checks the session's version before it asks.
pub fn answer_of(m: &Message) -> Result<Option<Answer>, Error> {
    let Some(v) = m.get("ack") else {
        return Ok(None);
    };
    let ack = crate::acks::parse_ack(v).ok_or_else(|| {
        invalid(
            m,
            "ack is a whole number from 0 to 2^53 - 1, in decimal without leading zeros",
            None,
        )
    })?;
    Ok(Some(Answer {
        surface: m.get("s").filter(|s| !s.is_empty()).map(str::to_string),
        ack,
    }))
}

/// The edit commands a program takes, and whether a held key's repeats
/// are paced (SPEC §10.6): what an `a=edit` says, for the screen it is sent
/// on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditTake {
    /// The names in `take`, in the order given, none for an empty one;
    /// names the host does not know are left to it to drop.
    pub names: Vec<String>,
    /// `pace=1`: the stream's repeats paced by the program's answers, and
    /// merged into one `command` with `times` (SPEC §9.10). `pace=0`, none,
    /// or any other value sends each repeat as it comes.
    pub pace: bool,
}

/// Reads an `a=edit` (SPEC §10.6): its `take` and its `pace`.
pub fn edit_of(m: &Message) -> EditTake {
    EditTake {
        names: m
            .get("take")
            .unwrap_or_default()
            .split(',')
            .filter(|n| !n.is_empty())
            .map(str::to_string)
            .collect(),
        pace: m.get("pace") == Some("1"),
    }
}

/// Reads `a=field`'s change (SPEC §6.4), with the checks that need no
/// document. It is `EINVAL` when the command has no `t`; the body does not
/// decode or is no map; `rev` is missing; `value` or `text` is not a str,
/// `from` or `to` not an int, `checked` not a bool, or `sel` not two ints
/// (a float among them); no field but `rev` is there; `value` comes with
/// `text`, `from` or `to`; `from` or `to` comes without the other, or
/// without `text`; or `from` is past `to`. A key the table does not name
/// is dropped. What needs the target is the host's: whether it is a
/// control and the fields fit it ([`field_fits`]), a select's option, its
/// `rev` (`ESTALE`), and last the positions. When more than one error
/// holds, the answer is the first of `EDETACHED`, `ENOTARGET`, `EINVAL`
/// and `ESTALE`, so a host answers a detached surface and a missing
/// element before it calls this. Positions count bytes of the value the
/// program heard, so a host checks them only when the command is not
/// stale: a stale one is `ESTALE` whatever its positions, and one that is
/// not is `EINVAL` when a position is negative, past the end of the value,
/// or inside a code point.
pub fn field_of(m: &Message) -> Result<FieldChange, Error> {
    if m.get("t").is_none_or(str::is_empty) {
        return Err(invalid(m, "field needs t=<element id>", None));
    }
    let Some(root) = map_of(m) else {
        return Err(invalid(m, "the field's body does not decode", None));
    };
    let read = || -> Result<FieldChange, String> {
        let str_of = |k: &str| match root.get(k) {
            None => Ok(None),
            Some(Value::Str(s)) => Ok(Some(s.clone())),
            Some(_) => Err(format!("{k} is not a str")),
        };
        let int_of = |k: &str| match root.get(k) {
            None => Ok(None),
            Some(Value::Int(i)) => Ok(Some(*i)),
            Some(_) => Err(format!("{k} is not an int")),
        };
        let rev = int_of("rev")?.ok_or("rev is missing")?;
        let sel = match root.get("sel") {
            None => None,
            Some(Value::Array(a)) => match a.as_slice() {
                [Value::Int(anchor), Value::Int(caret)] => Some((*anchor, *caret)),
                _ => return Err("sel is not two ints".to_string()),
            },
            Some(_) => return Err("sel is not two ints".to_string()),
        };
        let checked = match root.get("checked") {
            None => None,
            Some(Value::Bool(b)) => Some(*b),
            Some(_) => return Err("checked is not a bool".to_string()),
        };
        let c = FieldChange {
            rev,
            value: str_of("value")?,
            from: int_of("from")?,
            to: int_of("to")?,
            text: str_of("text")?,
            sel,
            checked,
        };
        let range = c.from.is_some() || c.to.is_some();
        if c.value.is_none() && c.text.is_none() && !range && sel.is_none() && checked.is_none() {
            return Err("no field but rev".to_string());
        }
        if c.value.is_some() && (c.text.is_some() || range) {
            return Err("value comes with text, from or to".to_string());
        }
        if range && (c.from.is_none() || c.to.is_none() || c.text.is_none()) {
            return Err("from and to come together, with text".to_string());
        }
        if let (Some(from), Some(to)) = (c.from, c.to)
            && from > to
        {
            return Err("from is past to".to_string());
        }
        Ok(c)
    };
    read().map_err(|e| invalid(m, e, None))
}

/// What `a=field` can change in a control (SPEC §6.4): which of its fields
/// are for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ControlKind {
    /// A text field: an `input` of a text type, a `textarea`. `value`,
    /// `text`, `from`, `to` and `sel`.
    Text,
    /// A checkbox or a radio button: `checked`.
    Check,
    /// A `select`: `value`, one of its options'.
    Select,
    /// Any other `input`: a range, a date, a colour. `value`.
    Other,
}

/// The kind of control an element is (SPEC §6.4, §10.2), by its tag name
/// and its `type`, as the document has them: `None` when it is no control,
/// an `input` of type `hidden`, `button`, `submit`, `reset`, `image` or
/// `file` among them. An `input` of a type the host does not know is a
/// text field.
pub fn control_kind(tag: &str, input_type: Option<&str>) -> Option<ControlKind> {
    if tag.eq_ignore_ascii_case("textarea") {
        return Some(ControlKind::Text);
    }
    if tag.eq_ignore_ascii_case("select") {
        return Some(ControlKind::Select);
    }
    if !tag.eq_ignore_ascii_case("input") {
        return None;
    }
    let t = input_type.unwrap_or("text").trim().to_ascii_lowercase();
    Some(match t.as_str() {
        "hidden" | "button" | "submit" | "reset" | "image" | "file" => return None,
        "checkbox" | "radio" => ControlKind::Check,
        "range" | "color" | "date" | "time" | "datetime-local" | "month" | "week" => {
            ControlKind::Other
        }
        _ => ControlKind::Text,
    })
}

/// Whether each field of `change` is for a control of `kind` (SPEC §6.4's
/// table): `EINVAL` when one is not, `checked` on a text field or `sel` on
/// a range among them.
pub fn field_fits(m: &Message, change: &FieldChange, kind: ControlKind) -> Result<(), Error> {
    let text = change.text.is_some() || change.from.is_some() || change.sel.is_some();
    let fits = match kind {
        ControlKind::Text => change.checked.is_none(),
        ControlKind::Check => change.value.is_none() && !text,
        ControlKind::Select | ControlKind::Other => change.checked.is_none() && !text,
    };
    if fits {
        return Ok(());
    }
    let field = [
        (
            "value",
            change.value.is_some() && kind == ControlKind::Check,
        ),
        ("text", change.text.is_some() && kind != ControlKind::Text),
        ("sel", change.sel.is_some() && kind != ControlKind::Text),
        (
            "checked",
            change.checked.is_some() && kind != ControlKind::Check,
        ),
    ]
    .into_iter()
    .find_map(|(k, wrong)| wrong.then_some(k))
    .unwrap_or("a field");
    Err(invalid(m, format!("{field} is not for this control"), None))
}

/// The cursor's move a placement without `C=1` makes (SPEC §5.2): `rows`
/// index operations (IND) and a carriage return, to the start of the line
/// below the placement. A relay that keeps a placement from the screen it
/// emulates feeds it this instead.
pub fn cursor_below(rows: u32) -> String {
    let mut s = "\x1bD".repeat(rows as usize);
    s.push('\r');
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msgpack::Writer;

    /// The delta reader as it was, on the decoded tree: the walk must
    /// give the same ops and refuse with the same error.
    fn delta_of_tree(m: &Message) -> Result<Vec<Op>, Error> {
        let Some(Value::Map(root)) = map_of(m) else {
            return Err(invalid(m, "the delta's body does not decode", None));
        };
        // The tree is this call's: its strs move into the ops.
        let ops = match root.into_iter().find(|(k, _)| k == "ops") {
            Some((_, Value::Array(a))) if !a.is_empty() => a,
            Some((_, Value::Array(_))) => return Err(invalid(m, "the delta has no ops", None)),
            _ => return Err(invalid(m, "the delta's body is not {\"ops\": [op]}", None)),
        };
        let mut out = Vec::with_capacity(ops.len());
        for (i, o) in ops.into_iter().enumerate() {
            let at = |detail: String| invalid(m, detail, Some(i));
            let Value::Map(entries) = o else {
                return Err(at(format!("op {i} is not a map")));
            };
            // op, t, k and v; a key the table does not name is dropped.
            let mut fields: [Option<Value>; 4] = Default::default();
            for (k, v) in entries {
                let slot = match k.as_str() {
                    "op" => 0,
                    "t" => 1,
                    "k" => 2,
                    "v" => 3,
                    _ => continue,
                };
                fields[slot] = Some(v);
            }
            let [op, t, k, v] = fields;
            let field = |name: &str, f: Option<Value>| match f {
                None => Ok(None),
                Some(Value::Str(s)) => Ok(Some(s)),
                Some(_) => Err(at(format!("op {i}: {name} is not a str"))),
            };
            let name = field("op", op)?.ok_or_else(|| at(format!("op {i} names no op")))?;
            if !OPS.contains(&name.as_str()) {
                return Err(at(format!("op {i}: unknown op {name}")));
            }
            let (t, k, v) = (field("t", t)?, field("k", k)?, field("v", v)?);
            if !matches!(name.as_str(), "morph" | "scroll")
                && t.as_deref().is_none_or(str::is_empty)
            {
                return Err(at(format!("op {i}: {name} needs t")));
            }
            if matches!(name.as_str(), "attr" | "unattr" | "var")
                && k.as_deref().is_none_or(str::is_empty)
            {
                return Err(at(format!("op {i}: {name} needs k")));
            }
            let v = v.filter(|_| !matches!(name.as_str(), "remove" | "unattr"));
            if name == "reveal" && v.as_deref().is_some_and(|v| !matches!(v, "start" | "end")) {
                return Err(at(format!("op {i}: reveal takes start, end or nothing")));
            }
            if name == "scroll" && !v.as_deref().is_some_and(crate::keys::is_scroll) {
                return Err(at(format!("op {i}: scroll needs a scroll action")));
            }
            out.push(Op {
                op: name,
                target: t.unwrap_or_default(),
                key: k.unwrap_or_default(),
                value: v,
            });
        }
        Ok(out)
    }

    fn message(payload: Vec<u8>) -> Message {
        Message::new([("a", "delta"), ("s", "x")].into_iter().collect(), payload)
    }

    fn bodies() -> Vec<Vec<u8>> {
        let body = |f: &dyn Fn(&mut Writer)| {
            let mut w = Writer::new();
            f(&mut w);
            w.finish()
        };
        vec![
            body(&|w| {
                w.map(1);
                w.str("ops");
                w.array(3);
                w.map(4);
                w.kv_str("op", "var");
                w.kv_str("t", "m1");
                w.kv_str("k", "t");
                w.kv_str("v", "translate(1px, 2px)");
                w.map(3);
                w.kv_str("v", "start");
                w.kv_str("t", "list");
                w.kv_str("op", "reveal");
                w.map(2);
                w.kv_str("op", "remove");
                w.kv_str("t", "gone");
            }),
            body(&|w| {
                w.map(2);
                w.str("x");
                w.array(2);
                w.int(1);
                w.bool(true);
                w.str("ops");
                w.array(2);
                w.map(3);
                w.str("t");
                w.int(5);
                w.str("op");
                w.str("attr");
                w.str("extra");
                w.map(1);
                w.kv_str("a", "b");
                w.map(2);
                w.kv_str("op", "morph");
                w.str("v");
                w.array(1);
                w.float(1.5);
            }),
            body(&|w| {
                w.map(1);
                w.str("ops");
                w.array(0);
            }),
            body(&|w| {
                w.map(1);
                w.str("ops");
                w.str("no");
            }),
            body(&|w| {
                w.array(1);
                w.int(1);
            }),
        ]
    }

    #[test]
    fn the_walk_reads_and_refuses_as_the_tree_does() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut checked = 0;
        for b in bodies() {
            let mut cases = vec![b.clone()];
            for _ in 0..4000 {
                let mut m = b.clone();
                for _ in 0..1 + rand() % 3 {
                    let at = (rand() as usize) % (m.len() + 1);
                    match rand() % 3 {
                        0 if at < m.len() => m[at] = rand() as u8,
                        1 if at < m.len() => {
                            m.remove(at);
                        }
                        _ => m.insert(at, rand() as u8),
                    }
                }
                cases.push(m);
            }
            for c in cases {
                assert_eq!(
                    msgpack::valid(&c),
                    msgpack::read(&c).is_some(),
                    "valid vs read: {c:02x?}"
                );
                let m = message(c.clone());
                assert_eq!(delta_of(&m), delta_of_tree(&m), "{c:02x?}");
                checked += 1;
            }
        }
        assert!(checked > 20_000);
    }
}
