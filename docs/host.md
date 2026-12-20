---
group: Reference
parent: hotty-rs
order: 30
nav: A host or a relay
path: hotty-rs/host
description: the host's side of the wire in Rust, what hotty-blitz is built on
---

# A host or a relay in Rust

`hotty::host` is the other side of the wire: what a host reads of a
program's output and writes back, and what a relay does that stands between
programs and a host. hotty-blitz, the renderer behind hottyterm and
`hotty run`, is built on it.

```rust
use hotty::host::{Output, Splitter, delta_of, reply_err};

let mut split = Splitter::new();
split.feed(&program_output, &mut |o| match o {
    // To the cells, as they are.
    Output::Bytes(b) => terminal.write(b),
    // The alternate screen, a reset, …: the host acts, then passes on.
    Output::Seq(seq, b) => {
        on_mode(&seq);
        terminal.write(b)
    }
    Output::Command(cmd) => match cmd.action() {
        // Checked whole before any op applies (SPEC §6.1).
        "delta" => match delta_of(&cmd) {
            Ok(ops) => apply(ops),
            // EINVAL, and the index of the op at fault.
            Err(e) => send(reply_err(&cmd, &e)),
        },
        _ => {}
    },
    Output::Invalid(why) => log(why),
});
```

## Reading a program

- **`Splitter`** cuts a program's output, however its reads split it, into
  the bytes to pass on, the control sequences a host acts on (`Seq`:
  private modes such as the alternate screen and synchronized output,
  erase in display, a full reset) with their bytes, and hotty's commands,
  their chunks joined and decoded. `with_max` sets the most a command
  decodes to, which the host reports as `limits.message`.
- **`delta_of`, `field_of`, `menu_of`, `menu_show_of`, `touch_of`,
  `placement_of`** read a command as SPEC has a host read it, and refuse
  one it would refuse, with the `EINVAL` to answer: the detail, and for a
  delta the index of the op at fault. `field_of` checks what needs no
  document; **`control_kind`** and **`field_fits`** say whether the target
  is a control and the change's fields are for it (SPEC §6.4). A
  select's option, `rev` (`ESTALE`) and then the positions are the
  host's: a stale command is `ESTALE` whatever its positions, and one
  that is not is `EINVAL` when a position is negative, past the end, or
  inside a code point. `placement_of` reads `b=1`, and only `1`, as a
  backdrop (SPEC §5.2): a host without the feature `backdrop` ignores it,
  and a relay that places the surface again with `place` passes it on, as
  it does `z`.
- **`hit_of`** reads a hit query into `Hit { c, r }`, signed decimal cells
  counted from the surface's top left, or returns `EINVAL` (SPEC §9.7).
  The host checks `ENOENT` and `EDETACHED` against its surfaces. `quiet_of`
  treats `hit` as a query, implying level 0 with or without `n`.
- **`quiet_of`** says how much of a reply a command asks for, and
  **`answer_in`** the version a query is answered in, the highest of
  `hotty::VERSIONS` (0.11 through 0.13) it lists, or `None`; **`speaks`** whether
  it lists one.
- **`placement_of`** reads `pace` with the other flags, `None` when it is
  left out. **`edit_of`** reads an `a=edit` into `EditTake { names, pace }`
  (SPEC §10.6): with `pace` the terminal's stream is paced, and a held
  key's repeats merge into one `command` with `times`.
- **`answer_of`** reads the `ack` any command carries into `Answer {
  surface, ack }`, `surface` `None` for the terminal's stream, or returns
  `EINVAL` for one that is not a whole number up to 2^53 − 1 (SPEC §9.10).
  `a=ready` is a command that carries `ack` and does nothing else.

## Writing back

- **`reply_ok`, `reply_err`**: a reply that echoes the command's `n` and
  `s` and names its action, with the keys a reply adds (a placement's `c`
  and `r`) or the error's code and detail.
- **`reply_query`**: the capabilities to a query that lists a version of
  `VERSIONS`, with `v` set to `answer_in`'s (a 0.11 session stays as 0.11
  has it, HOST.md §5), and `EVERSION` to one that doesn't, its detail
  `0.11,0.12,0.13`. **`caps_body`** is the capabilities
  alone.
- **`reply_hit`** answers a hit query with a `hotty::HitCell`: the target
  `t`, empty for none, and the steps `tx` and `ty` where it has them (SPEC
  §9.7). **`hit_body`** writes that body alone, omitting absent fields.
- **`encode_event`** writes the detail for the event kind (SPEC §3.3,
  §9), each field the `Event` has as its type. Send a primary `press`, a
  `contextmenu`, or an `auxclick` as the gesture calls for, and put the
  button on a non-primary `dragstart`. A relay that renames an event's
  surface passes its detail on as it came.
- **What 0.10 adds** is typed on `Event` too (SPEC §9, §9.1, §9.8, §9.9):
  `pointer`, the kind (`POINTER_MOUSE`, `POINTER_PEN`, `POINTER_TOUCH`),
  on a `click`, `press`, `contextmenu`, `dragstart`, `gesturestart` and
  `wheel`, and the whole of the terminal's `pointer` event; `finger` on a
  touch's drag; `cut` on a `dragend` something other than the release
  ended; `gesture` (`Gesture`) on `gesturestart`, `gesture` and
  `gestureend`; `wheel` (`Wheel`) on `wheel`. Each is written only for
  the kinds that carry it, and only when set.
- **What 0.11 adds** is typed the same way (SPEC §9, §9.1, §9.4, §10.6):
  `move_` (`Move`: the cell, steps, `mods` and `pointer`, or `out`) for a
  `move` event; `step` (`Step`, `x` and `y`) on a `click`, `press`,
  `auxclick` and `contextmenu`; a drag's `points` (`Point { x, y, ms }`,
  written as `pts`) and `pressure`, on `drag` and `dragend`, always written
  as floats; a `command`'s `times` when above 1.
- **What 0.12 adds** is flat on `Event` (SPEC §9.1, §9.8, §9.11):
  `translation`, `velocity`, `origin` and `offset`, each a `Vec2`, and
  `to`; with the kinds `wheelend`, `coastcancel` and `aim`. Each is
  written only for the kinds that carry it. `encode_event` writes the
  latest version; **`encode_event_in`** writes an event as a session of a
  version hears it: before 0.12 without those fields, and with a gesture's
  turn as `angle`. Send none of the new kinds there (HOST.md §5).

Nothing written is compressed: a host never compresses (SPEC §3.3).

## Keys

A host that sees the key itself names a press two ways, by its place and
by what it types (`ctrl+key_w`, `ctrl+w`, SPEC §10.4). `hotty::keys` has
what such a host needs beside what every SDK has: `KeyParts` to take a name
apart and put it together, `char_key`, `Keymap::press` to pick the name a
keymap binds, and `Platform::edit_press` for the edit shortcuts.

Use `resolve(&platform, reader, own, inner)` to resolve a focused
element's `data-keys` and the ancestors' `data-keys-inner` from the root
down. Pick the reader for the control. With nothing focused, use
`Reader::Element`, the body's own keymap and the root's and body's inner
keymaps. Use those same attributes with `Reader::Selection` for selection
copy.

`parse_keymap` reads either attribute and keeps `tab=program` and
`tab=default`. `Keymap::program` gives Tab to the program on a field's
resolved keymap when bound to `program` (SPEC §10.2). An own binding to
`default` restores the reader's default behavior.

## Relaying input

Advertise the capabilities your relay carries in full. Over the window
of a relayed surface on the alternate screen with mouse tracking off,
drop wheels along an axis the surface's document scrolls. Otherwise
pass the wheel on. The surface placement and the document's `scroll`
value supply the information for the decision (SDK.md §4.5, SPEC §5.3).

A relay that answers a pane's program in 0.11 while its terminal speaks
0.12 passes the terminal's events on, naming a gesture's `rotation`
`angle`. It keeps each hop's
pacing apart (SPEC §15): it passes `pace`, the events and the answers on,
and turns each answer's `ack` into the count of what that terminal sent,
reading it with `hotty::ack_of` and setting it with `hotty::with_ack`
(`hotty::Acks` keeps a program's side of the counts). An event it passes
to a program that is not paced counts for the
terminal as read once passed. A multiplexer also sends each
pane's program its own `pointer` event, for input in that pane, before
what the input made (SPEC §9).
