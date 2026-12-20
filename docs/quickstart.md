---
group: Reference
parent: hotty-rs
order: 10
nav: Quick start
path: hotty-rs/quickstart
description: a Rust program that prints HTML in the terminal, and text where it can't
---

# hotty in Rust: a quick start

This page takes a Rust program from nothing to a line of HTML in the
terminal, then to a surface it changes in place. It uses the `hotty` crate
alone: no UI framework. A full-screen program on ratatui reads
[hotty in a ratatui program](ratatui.md) next.

## Install

hotty-rs isn't on crates.io yet. Depend on it from GitHub, and pin a
commit for builds you can reproduce:

```toml
[dependencies]
hotty = { git = "https://github.com/neuroplastio/hotty-rs" }
```

It speaks hotty 0.11 through 0.13. Its `Terminal` is Unix's: it opens `/dev/tty`. It
needs Rust 1.88 or later.

## Hello

```rust
use hotty::{Placement, Terminal};

fn main() -> std::io::Result<()> {
    let Ok(t) = Terminal::open("hello") else {
        println!("Hello."); // no terminal at all: a pipe, a cron job
        return Ok(());
    };
    if !t.detect() {
        println!("Hello. (This terminal is not a hotty host.)");
        return Ok(());
    }
    t.line_start(); // a surface is placed at the cursor: start a line
    t.print(
        "hello",
        "<p>Hello, <b>HTML</b> in the terminal.</p>",
        &Placement::new(40, 1),
    )?;
    t.fence().ok(); // read the host's replies before the shell does
    Ok(())
}
```

Run it in a host: [hottyterm](https://github.com/neuroplastio/hotty/blob/main/docs/hosts.md#hottyterm), or a
page with the browser's host. Anywhere else it prints the text.

What each step does:

- **`Terminal::open`** opens the process's terminal, whatever its standard
  streams are, so `x=$(hello)` still draws on the screen. It fails when
  there is no terminal; then the program writes plain data.
- **`detect`** asks the terminal whether it is a host of hotty 0.11 through 0.13, and
  waits until the answer is in: at once on a host, 150 ms on a terminal
  that answers only its device attributes, 1.5 s at most.
- **`print`** sends the document and places it at the cursor, in one
  write. The document is *detached*: nothing in it reports to the program,
  so it can stay in the scrollback after the program exits.
- **`fence`** waits until the terminal has taken everything written, and
  returns the replies nobody read: the errors, mostly. Read them before
  exiting, or the shell reads them as typing.

## A surface that changes

A program changes a surface it sent with a *delta*: ops that the host
applies together. `var` sets a CSS custom property, the cheap way to move
a bar; `text` replaces an element's text.

```rust
use hotty::{Placement, Terminal, attr, delta, text, var};

const BAR: &str = r#"<style>
  #fill { height: 8px; background: var(--hotty-ansi-4);
          width: calc(var(--p, 0) * 1%) }
</style>
<div id=row><span id=label></span><div id=fill></div></div>"#;

let s = t.print("bar", BAR, &Placement::new(60, 1))?;
for pct in 0..=100 {
    let ops = [var("fill", "p", pct), text("label", format!("{pct}%"))];
    t.send(delta(&s, &ops))?;
    std::thread::sleep(std::time::Duration::from_millis(30));
}
t.send(delta(&s, &[attr("row", "class", "done")]))?;
```

`print` returned the surface's full name: the program's name, its process
id and `bar`, so two runs never share a surface. The
[progress example](https://github.com/neuroplastio/hotty-rs/blob/main/crates/hotty/examples/progress.rs)
is this program, with the line drawn in cells where the terminal is not a
host, and a line a step into a pipe.

## Hearing the user

A surface that is not detached reports what the user does in it. The
events come on the terminal's input, with the keys:

```rust
use hotty::{Placement, doc, place};
use hotty::link::Input;

let s = t.surface("ask");
let form = "<form><input name=who autofocus><button>OK</button></form>";
let at = Placement::new(40, 2);
t.send(format_args!("{}{}", doc(&s, form), place(&s, &at)))?;
while let Some(input) = t.next_input(None) {
    match input {
        Input::Message(m) => {
            if let Some(e) = m.event().filter(|e| e.kind == "submit") {
                println!("{:?}", e.fields);
                break;
            }
        }
        Input::Data(keys) => { /* keys typed outside the surface */ }
        Input::Host(_) => {}
    }
}
t.detach_all()?; // what stays on the screen reports to nobody now
```

## Context menus

Put `contextmenu` in the element's `data-on`, and open the menu from
`kind::CONTEXT_MENU`. If the element opts into `rightbutton`, the physical
secondary button arrives as `kind::AUX_CLICK` with
`event.button == Some(hotty::BUTTON_SECONDARY)`.

Anchor the menu at the event's pointer cell when supplied. A host can
report the menu key or Shift+F10 as a `contextmenu` with no pointer cell.
Use the event's `area` in that case. If the keys arrive as ordinary input,
handle `context_menu` and `shift+f10` (`KeyCode::Menu` and Shift+F10 in
ratatui). Open the same menu at the area of the last focused element.
On a surface, the last `focus` event names that element. In cells, use
the program's focus state and layout. Place the menu surface at a higher
`z`, give it focus, and close it on a pick, blur, the menu key, Escape,
scroll or resize (SDK.md §4.7).

## Fingers, gestures and the wheel

For the look, write CSS: `@media (pointer: coarse)` for thumb-sized
targets, `@media (hover: none)` where only a hover shows something. The
host matches the device that draws, and the program hears nothing of it
(SDK.md §4.8).

What the program hears follows the input:
- **The kind.** `event.pointer` is `"mouse"`, `"pen"` or `"touch"`
  (`hotty::POINTER_MOUSE`, …) on a `click`, `press`, `contextmenu`,
  `dragstart`, `gesturestart` and `wheel`, and empty from the keyboard. A
  program in the cells reads `Session::pointer` (or `Link::pointer`), the
  last `pointer` event's kind, the mouse until the first. Take a kind you
  don't know as the mouse.
- **A drag per finger.** Key a drag by `event.surface` and `event.finger`,
  `None` for the mouse's and a pen's. Drop what a `dragend` with
  `event.cut` ended: a gesture, a hide or a new document cut it short.
- **Gestures.** `data-on="gesture"` makes two fingers on the element a
  `gesturestart`, `gesture`s and a `gestureend`, each with
  `event.gesture`: the centre's cell, `scale` and `rotation` since the start,
  and the `fingers` down. Apply the whole transform to the view you had at
  the start.
- **The wheel.** `data-on="wheel"` makes the wheel over the element a
  `wheel` with `event.wheel`: `dx` and `dy` in CSS pixels, the cell, and
  `precise`. Zoom on a wheel that is not precise or has `MOD_CTRL`, pan on
  a precise one.
- **Every point of a stroke.** `data-on="drag path"` gives each `drag` and
  `dragend` `event.drag.points`, every point since the event before, each
  `x`, `y` and the `ms` since the press, and a pen's `pressure` at each.
  Draw through them; `x` and `y` alone are the last.
- **Where the pointer is.** `data-on="move"` sends `move` while no button
  is held, at most once a frame, with `event.move_`: the cell and steps,
  or `out` when the pointer leaves.
- **Where a tap landed.** On an element with `data-steps`, a pointer's
  `click`, `press`, `auxclick` and `contextmenu` carry `event.step`.

A whiteboard is `data-on="drag path gesture wheel aux"` with
`touch-action: none`, placed with `pace` (`Placement { pace: Some(true),
.. }`): the host then merges drags, moves and wheels while the program is
busy, and the program answers each round. The `Session` and `Link` stamp
every command with the count it answers, and the `Session` sends `ready`
when nothing else went; a program on the `Terminal` alone calls
`Terminal::ready` once it has handled what it read (SPEC §9.10, SDK.md
§4.9). A paced surface that is never answered holds its drags.

## Local feedback

A host with `caps.has(hotty::feature::FEEDBACK)` moves some things itself on
a paced surface of a 0.12 or later session, and holds them until the program's answer
([SPEC §9.11](https://github.com/neuroplastio/hotty/blob/main/SPEC.md)). The
document asks for it:

| in the document | the host itself |
| --- | --- |
| `data-on="drag"`, `gesture`, `data-wheel="move"` | moves the element as it is dragged, pinched or scrolled |
| `data-release` | settles or coasts it when it is let go |
| `data-zoom` | bounds and snaps its scale |
| `data-ink` | draws the stroke under the pointer |
| `data-view-margin` | sends `view` ahead of what comes into sight, and while it moves |

CSS styles what moves with the `--hotty-*` properties the host writes, and
with its `data-hotty-moving` and `aria-busy` attributes. The program hears
where things ended up in `event.translation`, `velocity`, `origin` and `to`,
and a `wheel` over a moved element has `event.offset`. It also hears
`kind::AIM`, `kind::COAST_CANCEL` and `kind::WHEEL_END`. Answer each round
with the document as it should be: the answer is what ends the hold. A host
without the feature sends the same drags and wheels and moves nothing, so
the program still works, a round trip behind the hand.

## Next

- [hotty in a ratatui program](ratatui.md): surfaces as widgets in a
  full-screen program.
- [A host or a relay](host.md): the other side of the wire.
- The API docs: `cargo doc --open -p hotty`. The builders are named after
  the protocol's actions: `doc`, `place`, `delta`, `set_field`, `hide`, `del`,
  `focus`, `menu`, …, each with SPEC's section.
- [The protocol](https://github.com/neuroplastio/hotty/blob/main/SPEC.md), and
  [how hotty works](https://github.com/neuroplastio/hotty/blob/main/docs/concepts/how-it-works.md).
