//! The `pace` vectors: what [`Acks`] counts, what it stamps, and when a
//! count starts (SDK.md §4.9).

mod common;
mod wire;

use hotty::{Acks, Decoder, Fed};
use serde_json::Value;
use wire::Out;

// The output split into raw bytes and commands, adjacent raw bytes merged.
fn pieces(out: &[u8]) -> Vec<Out> {
    let mut merged: Vec<Out> = Vec::new();
    for o in wire::read(out) {
        match (merged.last_mut(), o) {
            (Some(Out::Raw(a)), Out::Raw(b)) => a.extend_from_slice(&b),
            (_, o) => merged.push(o),
        }
    }
    merged
}

fn check(i: usize, got: &[u8], want: &Value) {
    let got = pieces(got);
    let want = want.as_array().unwrap();
    assert_eq!(got.len(), want.len(), "op {i}: pieces {got:?}");
    for (g, w) in got.iter().zip(want) {
        match (g, w.as_object().unwrap().iter().next().unwrap()) {
            (Out::Raw(b), (k, t)) if k == "raw" => {
                assert_eq!(b, t.as_str().unwrap().as_bytes(), "op {i}: raw")
            }
            // In order: ack goes after every other key (SDK.md §4.9).
            (Out::Cmd(m), (k, c)) if k == "cmd" => {
                assert_eq!(
                    m.control,
                    wire::control_of(&c["control"]),
                    "op {i}: control"
                );
                assert_eq!(m.payload, wire::payload_of(c), "op {i}: payload");
            }
            (g, (k, _)) => panic!("op {i}: got {g:?}, want {k}"),
        }
    }
}

fn run(v: &Value) {
    // Its output is checked by decoding it, and SDK.md §3.6 allows a
    // decoder built without zlib to reject compressed bodies.
    if !cfg!(feature = "zlib")
        && common::name(v).starts_with("Stamp puts ack after every other key")
    {
        return;
    }
    let mut acks = Acks::new();
    if let Some(version) = v["v"].as_str() {
        acks.set_version(version);
    }
    let mut dec = Decoder::new();
    for (i, op) in v["ops"].as_array().unwrap().iter().enumerate() {
        if let Some(seqs) = op["read"].as_array() {
            for seq in seqs {
                let e = match dec.feed(&common::bytes(seq)) {
                    Fed::Complete(m) => m.event(),
                    _ => None,
                };
                let e = e.unwrap_or_else(|| panic!("op {i}: {seq} is no event"));
                acks.read(&e);
            }
        } else if let Some(text) = op["stamp"].as_str() {
            check(i, acks.stamp(text).as_bytes(), &op["out"]);
        } else if let Some(s) = op["reset"].as_str() {
            acks.reset(s);
        } else if op["reset_stream"].as_bool() == Some(true) {
            acks.reset_stream();
        } else {
            panic!("op {i}: unknown {op}");
        }
    }
}

#[test]
fn pace() {
    common::run_all("pace", &common::section("pace"), run);
}

/// The bytes Stamp is given need not be UTF-8, and come back with the
/// stamps alone added.
#[test]
fn stamp_bytes_passes_what_is_not_utf8() {
    let mut acks = Acks::new();
    let out = acks.stamp_bytes(b"\xff\x1b]7279;a=ready:s=x\x1b\\\xfe");
    assert_eq!(out, b"\xff\x1b]7279;a=ready:s=x:ack=0\x1b\\\xfe");
}
