//! Retained sources and local motion (SPEC §5.6).
use super::{Cmd, Control, Quiet, Writer};
use std::collections::BTreeMap;

/// A view in a stage. Coordinates are CSS pixels, in world space if `world`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionView {
    /// Identity across poses.
    pub id: String,
    /// Retained source or empty for a hit zone or native cells.
    pub src: String,
    /// Destination [x, y, width, height]. Omit for placed cells.
    pub r: Option<[f64; 4]>,
    /// Stage-space clip [x, y, width, height].
    pub clip: Option<[f64; 4]>,
    /// Opacity, default 1.
    pub alpha: Option<f64>,
    /// Transform the destination through the pose's camera.
    pub world: bool,
    /// Local scroll group.
    pub scroll: String,
    /// Gesture to action tokens. Some(empty) intercepts hits, None passes through.
    pub hit: Option<BTreeMap<String, String>>,
    /// Name of the live cell surface, only in the active pose.
    pub cells: String,
}

/// A destination the host can preview and reverse without a round trip.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionRoute {
    /// Destination views, back to front.
    pub views: Vec<MotionView>,
    /// Travel of unmatched views.
    pub shift: Option<[f64; 2]>,
    /// CSS pixels for a full scrub.
    pub distance: Option<f64>,
    /// CSS pixels at which release commits.
    pub threshold: Option<f64>,
    /// Destination camera [x, y, scale].
    pub camera: Option<[f64; 3]>,
}

/// Stage state and prepared destinations for [`motion`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MotionPlan {
    /// Positive, increasing revision.
    pub rev: u32,
    /// Current views, back to front.
    pub views: Vec<MotionView>,
    /// Destinations keyed by action token.
    pub routes: BTreeMap<String, MotionRoute>,
    /// Current camera [x, y, scale].
    pub camera: Option<[f64; 3]>,
    /// Travel of unmatched views on programmatic transitions.
    pub shift: Option<[f64; 2]>,
    /// Duration in milliseconds, including zero for an immediate placement.
    pub ms: Option<u32>,
    /// Token of the action being confirmed. Independent of a paced command's ack.
    pub ack: String,
    /// Route for a pinch out of a pane.
    pub reveal: String,
}

// Geometry on the program side accepts both ints and floats. Send integral
// coordinates compactly. Event details from the host always have floats.
fn number(w: &mut Writer, n: f64) {
    if n.fract() == 0.0 && n.abs() <= 1_000_000.0 {
        w.int(n as i64)
    } else {
        w.float(n)
    }
}
fn vector(w: &mut Writer, key: &str, v: Option<&[f64]>) {
    if let Some(v) = v {
        w.str(key);
        w.array(v.len());
        for n in v {
            number(w, *n);
        }
    }
}
fn text(w: &mut Writer, key: &str, v: &str) {
    if !v.is_empty() {
        w.kv_str(key, v);
    }
}
fn views(w: &mut Writer, vs: &[MotionView]) {
    w.str("views");
    w.array(vs.len());
    for v in vs {
        w.map(
            1 + [
                v.alpha.is_some(),
                !v.cells.is_empty(),
                v.clip.is_some(),
                v.hit.is_some(),
                v.r.is_some(),
                !v.scroll.is_empty(),
                !v.src.is_empty(),
                v.world,
            ]
            .into_iter()
            .filter(|x| *x)
            .count(),
        );
        if let Some(a) = v.alpha {
            w.str("alpha");
            number(w, a);
        }
        text(w, "cells", &v.cells);
        vector(w, "clip", v.clip.as_ref().map(|r| r.as_slice()));
        if let Some(hit) = &v.hit {
            w.str("hit");
            w.map(hit.len());
            for (key, t) in hit {
                w.kv_str(key, t);
            }
        }
        w.kv_str("id", &v.id);
        vector(w, "r", v.r.as_ref().map(|r| r.as_slice()));
        text(w, "scroll", &v.scroll);
        text(w, "src", &v.src);
        if v.world {
            w.str("world");
            w.bool(true);
        }
    }
}
impl MotionPlan {
    fn bytes(&self) -> Vec<u8> {
        let mut writer = Writer::new();
        let w = &mut writer;
        w.map(
            2 + [
                !self.ack.is_empty(),
                self.camera.is_some(),
                self.ms.is_some(),
                !self.reveal.is_empty(),
                !self.routes.is_empty(),
                self.shift.is_some(),
            ]
            .into_iter()
            .filter(|x| *x)
            .count(),
        );
        text(w, "ack", &self.ack);
        vector(w, "camera", self.camera.as_ref().map(|r| r.as_slice()));
        if let Some(ms) = self.ms {
            w.str("ms");
            w.int(ms.into());
        }
        w.str("rev");
        w.int(self.rev.into());
        text(w, "reveal", &self.reveal);
        if !self.routes.is_empty() {
            w.str("routes");
            w.map(self.routes.len());
            for (key, r) in &self.routes {
                w.str(key);
                w.map(
                    1 + [
                        r.camera.is_some(),
                        r.distance.is_some(),
                        r.shift.is_some(),
                        r.threshold.is_some(),
                    ]
                    .into_iter()
                    .filter(|x| *x)
                    .count(),
                );
                vector(w, "camera", r.camera.as_ref().map(|r| r.as_slice()));
                if let Some(d) = r.distance {
                    w.str("distance");
                    number(w, d);
                }
                vector(w, "shift", r.shift.as_ref().map(|r| r.as_slice()));
                if let Some(t) = r.threshold {
                    w.str("threshold");
                    number(w, t);
                }
                views(w, &r.views);
            }
        }
        vector(w, "shift", self.shift.as_ref().map(|r| r.as_slice()));
        views(w, &self.views);
        writer.finish()
    }
}

/// Define a retained, fixed-size HTML document for a stage (SPEC §5.6).
pub fn source(surface: &str, stage: &str, cols: u32, rows: u32, html: &str) -> Cmd {
    let mut c = Control::from([("a", "doc"), ("s", surface)]);
    c.push("c", cols.to_string());
    c.push("r", rows.to_string());
    c.push("source", stage);
    Cmd::new(c, html.as_bytes(), Quiet::ReplyOnError)
}

/// Declare a native cell surface. Use [`super::place`] for its rectangle.
pub fn cells(surface: &str) -> Cmd {
    Cmd::new(
        Control::from([("a", "cells"), ("s", surface)]),
        [],
        Quiet::ReplyOnError,
    )
}

/// Place a stage at the home position, preserving the cursor (SPEC §5.6).
pub fn motion(surface: &str, cols: u32, rows: u32, plan: &MotionPlan) -> Cmd {
    let mut c = Control::from([("a", "place"), ("s", surface)]);
    c.push("c", cols.to_string());
    c.push("r", rows.to_string());
    c.push("C", "1");
    c.push("motion", "1");
    Cmd::new(c, plan.bytes(), Quiet::ReplyOnError)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msgpack::{Value, read};

    #[test]
    fn native_coordinates_are_implicit_and_the_route_keeps_fractional_geometry() {
        let live = MotionView {
            id: "pane".into(),
            cells: "tty".into(),
            hit: Some(BTreeMap::from([("left".into(), "go".into())])),
            ..Default::default()
        };
        let target = MotionView {
            id: "pane".into(),
            src: "copy".into(),
            world: true,
            r: Some([0.25, 10., 30., 50.]),
            clip: Some([0., 0., 40., 70.]),
            alpha: Some(0.75),
            scroll: "list".into(),
            ..Default::default()
        };
        let route = MotionRoute {
            views: vec![target],
            shift: Some([-200., 0.]),
            camera: Some([0., 1., 0.5]),
            distance: Some(120.),
            threshold: Some(40.),
        };
        let p = MotionPlan {
            rev: 3,
            ms: Some(0),
            views: vec![live],
            routes: BTreeMap::from([("go".into(), route)]),
            shift: Some([0., -50.]),
            camera: Some([0., 0., 1.]),
            ack: "return".into(),
            reveal: "go".into(),
        };
        let plan = read(&p.bytes()).unwrap();
        let first = |v: &Value| v.get("views").unwrap().as_array().unwrap()[0].clone();
        let grid = first(&plan);
        assert_eq!(grid.get("cells").unwrap().as_str(), Some("tty"));
        assert!(grid.get("r").is_none());
        let next = first(plan.get("routes").unwrap().get("go").unwrap());
        assert_eq!(
            next.get("r").unwrap().as_array().unwrap()[0].as_float(),
            Some(0.25)
        );
    }
}
