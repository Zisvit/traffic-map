//! Comet animation of the traffic map.
//!
//! Ported from `src/trafficmap/anim.py`.  The animator is driven by the
//! events of the flow table: every event is handed to `handle_event`, and
//! the frame is painted with `draw`.  It also owns the peers, the comets and
//! the pulses of the packets (handed over with `spawn_pulse`).
//!
//! The geometry helpers (`project` and `great_circle`) are ported here as
//! well so this module stays self-contained; they are the same algorithms
//! as in `projection.py`.

use std::collections::{HashMap, HashSet};

use crate::{Flow, FlowEvent, Geo, Viewport};

// -- styles -----------------------------------------------------------------

/// Style of the land background.
pub const STYLE_LAND: u8 = 1;
/// Style of the oldest points of a tail.
pub const STYLE_TRAIL_DIM: u8 = 2;
/// Style of the middle points of a tail.
pub const STYLE_TRAIL_MID: u8 = 3;
/// Style of a peer.
pub const STYLE_PEER: u8 = 4;
/// Style of the newest points of a tail.
pub const STYLE_TRAIL_BRIGHT: u8 = 5;
/// Style of the head of a comet.
pub const STYLE_COMET_HEAD: u8 = 6;
/// Style of the anchor.
pub const STYLE_ANCHOR: u8 = 7;
/// Style of a pulse that is going out.
pub const STYLE_PULSE_DIM: u8 = 8;
/// Style of a pulse that has just been born.
pub const STYLE_PULSE: u8 = 9;

// -- policy -----------------------------------------------------------------

/// Rate a flow must exceed before a comet is spawned for it, in B/s.
pub const MIN_SPAWN_RATE: f64 = 4.0 * 1024.0;
/// Shortest time between two comets of the same flow, in seconds.
pub const SPAWN_COOLDOWN: f64 = 0.3;
/// Life of a peer without a touch, in seconds.
pub const PEER_TTL: f64 = 10.0;
/// Life of a comet, in seconds.
pub const COMET_TTL: f64 = 1.2;
/// Life of a pulse, in seconds.
pub const PULSE_TTL: f64 = 0.7;
/// Share of the life of a pulse after which it is drawn dim.
pub const PULSE_FADE: f64 = 0.55;
/// Bytes from which a pulse is drawn as a block of four dots.
pub const PULSE_BIG_BYTES: f64 = 8.0 * 1024.0;
/// Number of samples of the great circle a comet flies along.
pub const PATH_SAMPLES: usize = 160;
/// Number of points of the tail of a comet.
pub const TRAIL_LENGTH: usize = PATH_SAMPLES / 4;
/// Greatest number of comets that live at the same time.
pub const MAX_COMETS: usize = 200;
/// Greatest number of pulses that live at the same time.
pub const MAX_PULSES: usize = 400;

// ---------------------------------------------------------------------------
// Geometry (ported from projection.py)
// ---------------------------------------------------------------------------

/// Project a geographic point to dot-grid indices (`projection.project`).
fn project(lat: f64, lon: f64, vp: &Viewport) -> Option<(i64, i64)> {
    // Python's `%` is euclidean; Rust's `%` keeps the sign of the dividend.
    let dlon = (lon - vp.center_lon + 180.0).rem_euclid(360.0) - 180.0;
    if dlon.abs() > vp.lon_span / 2.0 || (lat - vp.center_lat).abs() > vp.lat_span / 2.0 {
        return None;
    }
    let x = ((dlon + vp.lon_span / 2.0) / vp.lon_span * (vp.width - 1) as f64 + 0.5) as i64;
    let y = ((vp.lat_span / 2.0 - (lat - vp.center_lat)) / vp.lat_span * (vp.height - 1) as f64
        + 0.5) as i64;
    Some((
        x.clamp(0, vp.width as i64 - 1),
        y.clamp(0, vp.height as i64 - 1),
    ))
}

/// Sample the great circle between two `(lat, lon)` points in degrees.
fn great_circle(a: (f64, f64), b: (f64, f64), n: usize) -> Result<Vec<(f64, f64)>, String> {
    if n < 2 {
        return Err(format!("n must be at least 2, got {n}"));
    }
    let va = to_xyz(a.0, a.1);
    let vb = to_xyz(b.0, b.1);
    let dot = (va.0 * vb.0 + va.1 * vb.1 + va.2 * vb.2).clamp(-1.0, 1.0);
    let omega = dot.acos();
    let chord = ((va.0 - vb.0).powi(2) + (va.1 - vb.1).powi(2) + (va.2 - vb.2).powi(2)).sqrt();
    const EPS: f64 = 1e-9;

    if omega < EPS || chord < EPS {
        // Interpolate the short way around the antimeridian.
        let dlon = (b.1 - a.1 + 180.0).rem_euclid(360.0) - 180.0;
        return Ok((0..n)
            .map(|i| {
                let t = i as f64 / (n - 1) as f64;
                (a.0 + (b.0 - a.0) * t, a.1 + dlon * t)
            })
            .collect());
    }

    let sin_omega = omega.sin();
    let sum_norm = ((va.0 + vb.0).powi(2) + (va.1 + vb.1).powi(2) + (va.2 + vb.2).powi(2)).sqrt();
    if sin_omega.abs() < EPS || sum_norm < 1e-6 {
        return Ok(antipodal_path(va, n));
    }

    let mut points = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / (n - 1) as f64;
        let f = ((1.0 - t) * omega).sin() / sin_omega;
        let g = (t * omega).sin() / sin_omega;
        points.push(to_geo(
            f * va.0 + g * vb.0,
            f * va.1 + g * vb.1,
            f * va.2 + g * vb.2,
        ));
    }
    Ok(points)
}

fn antipodal_path(v: (f64, f64, f64), n: usize) -> Vec<(f64, f64)> {
    let axis = orthogonal_axis(v);
    (0..n)
        .map(|i| {
            let angle = std::f64::consts::PI * (i as f64 / (n - 1) as f64);
            let (cos_a, sin_a) = (angle.cos(), angle.sin());
            to_geo(
                v.0 * cos_a + axis.0 * sin_a,
                v.1 * cos_a + axis.1 * sin_a,
                v.2 * cos_a + axis.2 * sin_a,
            )
        })
        .collect()
}

fn orthogonal_axis(v: (f64, f64, f64)) -> (f64, f64, f64) {
    let up = if v.2.abs() > 0.999 {
        (1.0, 0.0, 0.0)
    } else {
        (0.0, 0.0, 1.0)
    };
    let cross = (
        v.1 * up.2 - v.2 * up.1,
        v.2 * up.0 - v.0 * up.2,
        v.0 * up.1 - v.1 * up.0,
    );
    let length = (cross.0 * cross.0 + cross.1 * cross.1 + cross.2 * cross.2).sqrt();
    (cross.0 / length, cross.1 / length, cross.2 / length)
}

fn to_xyz(lat: f64, lon: f64) -> (f64, f64, f64) {
    let (lat_rad, lon_rad) = (lat.to_radians(), lon.to_radians());
    let cos_lat = lat_rad.cos();
    (
        cos_lat * lon_rad.cos(),
        cos_lat * lon_rad.sin(),
        lat_rad.sin(),
    )
}

fn to_geo(x: f64, y: f64, z: f64) -> (f64, f64) {
    (
        z.clamp(-1.0, 1.0).asin().to_degrees(),
        y.atan2(x).to_degrees(),
    )
}

// ---------------------------------------------------------------------------
// Comet, Peer, Pulse
// ---------------------------------------------------------------------------

/// One burst of traffic, flying from one place to another (`anim.Comet`).
#[derive(Clone, Debug, PartialEq)]
pub struct Comet {
    /// The points of the route, in the order they are flown through.
    pub path: Vec<(f64, f64)>,
    /// Moment the comet appeared, in seconds.
    pub born: f64,
    /// How long the comet lives, in seconds.
    pub ttl: f64,
    /// How heavy the traffic the comet carries is.
    pub weight: f64,
    /// Key of the flow the comet belongs to (empty when none).
    pub flow_key: String,
    /// Direction of the traffic: `"out"` or `"in"`.
    pub kind: String,
}

impl Comet {
    /// A comet with default ttl, kind, weight and flow key.
    pub fn new(path: Vec<(f64, f64)>, born: f64) -> Result<Self, String> {
        Self::with_options(path, born, COMET_TTL, "out", 1.0, "")
    }

    /// A comet with all options set.
    pub fn with_options(
        path: Vec<(f64, f64)>,
        born: f64,
        ttl: f64,
        kind: impl Into<String>,
        weight: f64,
        flow_key: impl Into<String>,
    ) -> Result<Self, String> {
        if path.is_empty() {
            return Err("a comet needs a route".to_owned());
        }
        if ttl <= 0.0 {
            return Err(format!("ttl must be positive, got {ttl}"));
        }
        Ok(Self {
            path,
            born,
            ttl,
            weight,
            flow_key: flow_key.into(),
            kind: kind.into(),
        })
    }

    /// Point of the route the comet is at.
    pub fn head(&self, now: f64) -> (f64, f64) {
        self.path[self.index(now)]
    }

    /// Points the comet has just left behind, oldest first, head last.
    pub fn trail(&self, now: f64, length: usize) -> Vec<(f64, f64)> {
        let index = self.index(now);
        let start = index.saturating_sub(length.saturating_sub(1));
        self.path[start..=index].to_vec()
    }

    /// Trail of the default length.
    pub fn default_trail(&self, now: f64) -> Vec<(f64, f64)> {
        self.trail(now, TRAIL_LENGTH)
    }

    /// Whether the comet is past its life.
    pub fn expired(&self, now: f64) -> bool {
        now - self.born > self.ttl
    }

    fn index(&self, now: f64) -> usize {
        let fraction = ((now - self.born) / self.ttl).clamp(0.0, 1.0);
        (fraction * (self.path.len() - 1) as f64) as usize
    }
}

/// One remote address of the map (`anim.Peer`).
#[derive(Clone, Debug, PartialEq)]
pub struct Peer {
    /// Place of the address.
    pub geo: Geo,
    /// How heavy the traffic of the peer is.
    pub weight: f64,
    /// Moment of the last touch, `None` while it was never touched.
    pub last_seen: Option<f64>,
}

impl Peer {
    /// A peer that was never touched.
    pub fn new(geo: Geo) -> Self {
        Self {
            geo,
            weight: 0.0,
            last_seen: None,
        }
    }

    /// A peer with a starting weight.
    pub fn with_weight(geo: Geo, weight: f64) -> Self {
        Self {
            geo,
            weight,
            last_seen: None,
        }
    }

    /// Note that the peer is alive (`anim.Peer.touch`).
    pub fn touch(&mut self, now: f64, weight: f64) {
        self.touch_at(now, weight, None);
    }

    /// Note that the peer is alive and update its place when it is known.
    pub fn touch_at(&mut self, now: f64, weight: f64, geo: Option<Geo>) {
        self.last_seen = Some(now);
        self.weight = weight;
        if let Some(geo) = geo {
            self.geo = geo;
        }
    }

    /// Whether the peer is past its life.  A peer that was never touched is
    /// not expired.
    pub fn expired(&self, now: f64) -> bool {
        match self.last_seen {
            None => false,
            Some(last) => now - last > PEER_TTL,
        }
    }
}

/// The packets of one peer, shown as a spark (`anim.Pulse`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pulse {
    /// Place of the peer.
    pub geo: Geo,
    /// Moment the pulse appeared, in seconds.
    pub born: f64,
    /// How long the pulse lives, in seconds.
    pub ttl: f64,
    /// Bytes the packets carried.
    pub weight: f64,
    /// Key of the flow of the packets (empty when none).
    pub flow_key: String,
}

impl Pulse {
    /// A pulse with default ttl, weight and flow key.
    pub fn new(geo: Geo, born: f64) -> Result<Self, String> {
        Self::with_options(geo, born, PULSE_TTL, 0.0, "")
    }

    /// A pulse with all options set.
    pub fn with_options(
        geo: Geo,
        born: f64,
        ttl: f64,
        weight: f64,
        flow_key: impl Into<String>,
    ) -> Result<Self, String> {
        if ttl <= 0.0 {
            return Err(format!("ttl must be positive, got {ttl}"));
        }
        Ok(Self {
            geo,
            born,
            ttl,
            weight,
            flow_key: flow_key.into(),
        })
    }

    /// Whether the pulse is past its life.
    pub fn expired(&self, now: f64) -> bool {
        now - self.born > self.ttl
    }

    /// Whether the pulse is still bright (young).
    pub fn bright(&self, now: f64) -> bool {
        (now - self.born) / self.ttl < PULSE_FADE
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

/// The two drawing primitives the animator needs.  `Canvas` implements it;
/// tests use a recording implementation to check the exact drawing calls.
pub trait DrawTarget {
    /// Paint one dot.
    fn dot(&mut self, x: i64, y: i64, style: u8);
    /// Join two dots with a line.
    fn stroke(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, style: u8);
}

impl DrawTarget for crate::braille::Canvas {
    fn dot(&mut self, x: i64, y: i64, style: u8) {
        // Canvas::set only fails for an invalid style; the animator's
        // styles are all in range (and out-of-bounds points are ignored).
        let _ = self.set(x, y, style);
    }

    fn stroke(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, style: u8) {
        self.line(x0, y0, x1, y1, style);
    }
}

/// Style of a point of a tail, by its age (`anim._trail_style`).
fn trail_style(index: usize, count: usize) -> u8 {
    if count <= 1 {
        return STYLE_TRAIL_BRIGHT;
    }
    let third = (count / 3).max(1);
    if index >= count - third {
        STYLE_TRAIL_BRIGHT
    } else if index >= count - 2 * third {
        STYLE_TRAIL_MID
    } else {
        STYLE_TRAIL_DIM
    }
}

// ---------------------------------------------------------------------------
// Animator
// ---------------------------------------------------------------------------

/// The animation of the map: the peers, the comets and the pulses.
pub struct Animator {
    /// Place of this machine; without it there is no route and no comet.
    pub anchor: Option<Geo>,
    /// Greatest number of comets alive at the same time.
    pub max_comets: usize,
    /// Greatest number of pulses alive at the same time.
    pub max_pulses: usize,
    /// Number of points of the tail of a comet.
    pub trail_length: usize,
    /// Comets alive, oldest first.
    pub comets: Vec<Comet>,
    /// Pulses alive, oldest first.
    pub pulses: Vec<Pulse>,
    /// Keys of the flows that are not on the map.
    pub hidden: HashSet<String>,
    /// Peers alive, oldest first: `(flow key, peer)`.
    peers: Vec<(String, Peer)>,
    /// Moment of the newest comet of each flow, for the cooldown.
    last_spawn: HashMap<String, f64>,
}

impl Animator {
    /// An animator with the default limits.
    pub fn new() -> Self {
        Self {
            anchor: None,
            max_comets: MAX_COMETS,
            max_pulses: MAX_PULSES,
            trail_length: TRAIL_LENGTH,
            comets: Vec::new(),
            pulses: Vec::new(),
            hidden: HashSet::new(),
            peers: Vec::new(),
            last_spawn: HashMap::new(),
        }
    }

    /// An animator with explicit limits.
    pub fn with_limits(
        max_comets: usize,
        trail_length: usize,
        max_pulses: usize,
    ) -> Result<Self, String> {
        if max_comets < 1 {
            return Err(format!("max_comets must be positive, got {max_comets}"));
        }
        if trail_length < 1 {
            return Err(format!("trail_length must be positive, got {trail_length}"));
        }
        if max_pulses < 1 {
            return Err(format!("max_pulses must be positive, got {max_pulses}"));
        }
        let mut animator = Self::new();
        animator.max_comets = max_comets;
        animator.trail_length = trail_length;
        animator.max_pulses = max_pulses;
        Ok(animator)
    }

    /// The comets that are alive, oldest first.
    pub fn comets(&self) -> &[Comet] {
        &self.comets
    }

    /// The pulses that are alive, oldest first.
    pub fn pulses(&self) -> &[Pulse] {
        &self.pulses
    }

    /// The peers that are alive, oldest first.
    pub fn peers(&self) -> Vec<&Peer> {
        self.peers.iter().map(|(_, peer)| peer).collect()
    }

    /// The peers that are on the map; hidden flows are alive but not drawn.
    pub fn visible_peers(&self) -> Vec<&Peer> {
        self.peers
            .iter()
            .filter(|(key, _)| !self.hidden.contains(key))
            .map(|(_, peer)| peer)
            .collect()
    }

    /// The keys of the flows that are not on the map.
    pub fn hidden(&self) -> &HashSet<String> {
        &self.hidden
    }

    /// Hide some flows without losing them (`anim.set_hidden`).
    pub fn set_hidden<I, S>(&mut self, keys: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.hidden = keys.into_iter().map(Into::into).collect();
    }

    /// Take one event of the flow table into account.
    pub fn handle_event(&mut self, event: &FlowEvent, now: f64) {
        match event {
            FlowEvent::Opened { flow } => {
                self.touch_peer(flow, now);
                self.spawn_for(flow, "out", now);
            }
            FlowEvent::Updated { flow, dtx, drx } => {
                self.touch_peer(flow, now);
                self.spawn_for_update(flow, *dtx, *drx, now);
            }
            FlowEvent::Renamed { key, flow } => self.rename(key, &flow.key),
            FlowEvent::Closed { key } => self.remove_peer(key),
        }
    }

    /// Put a comet on the map.
    pub fn spawn(&mut self, kind: &str, path: Vec<(f64, f64)>, now: f64, flow_key: &str) {
        self.comets.push(
            Comet::with_options(path, now, COMET_TTL, kind, 1.0, flow_key)
                .expect("spawn builds comets with a route and a positive ttl"),
        );
        while self.comets.len() > self.max_comets {
            self.comets.remove(0);
        }
        if !flow_key.is_empty() {
            self.last_spawn.insert(flow_key.to_owned(), now);
        }
    }

    /// Put a comet on the map without a flow key.
    pub fn spawn_basic(&mut self, kind: &str, path: Vec<(f64, f64)>, now: f64) {
        self.spawn(kind, path, now, "");
    }

    /// Put a spark of packets on the map.
    pub fn spawn_pulse(&mut self, geo: &Geo, born: f64, weight: f64, flow_key: &str) {
        if geo.lat.is_none() || geo.lon.is_none() {
            return;
        }
        self.pulses.push(
            Pulse::with_options(geo.clone(), born, PULSE_TTL, weight, flow_key)
                .expect("spawn_pulse uses a positive ttl"),
        );
        while self.pulses.len() > self.max_pulses {
            self.pulses.remove(0);
        }
    }

    /// Put a spark of packets without a flow key.
    pub fn spawn_pulse_basic(&mut self, geo: &Geo, born: f64) {
        self.spawn_pulse(geo, born, 0.0, "");
    }

    /// Take the comets, peers and pulses that are past their life out.
    pub fn prune(&mut self, now: f64) {
        self.comets.retain(|comet| !comet.expired(now));
        self.pulses.retain(|pulse| !pulse.expired(now));
        self.peers.retain(|(_, peer)| !peer.expired(now));
        self.last_spawn
            .retain(|_, moment| now - *moment <= SPAWN_COOLDOWN);
    }

    /// Draw the animation on a canvas using the animator's anchor.
    ///
    /// The canvas is not cleared: the caller paints the land first.
    pub fn draw(&self, canvas: &mut crate::braille::Canvas, vp: &Viewport, now: f64) {
        self.draw_to(canvas, vp, now, self.anchor.as_ref());
    }

    /// Draw the animation with an explicit anchor (Python's `draw` argument).
    pub fn draw_with_anchor(
        &self,
        canvas: &mut crate::braille::Canvas,
        vp: &Viewport,
        now: f64,
        anchor: Option<&Geo>,
    ) {
        self.draw_to(canvas, vp, now, anchor);
    }

    // -- internals -----------------------------------------------------------

    /// The shared drawing implementation, generic for testability.
    fn draw_to<T: DrawTarget>(&self, target: &mut T, vp: &Viewport, now: f64, anchor: Option<&Geo>) {
        self.draw_anchor(target, vp, anchor);
        self.draw_peers(target, vp, now);
        self.draw_comets(target, vp, now);
        self.draw_pulses(target, vp, now);
    }

    fn draw_anchor<T: DrawTarget>(&self, target: &mut T, vp: &Viewport, anchor: Option<&Geo>) {
        let anchor = match anchor {
            Some(anchor) => anchor,
            None => return,
        };
        let (lat, lon) = match (anchor.lat, anchor.lon) {
            (Some(lat), Some(lon)) => (lat, lon),
            _ => return,
        };
        if let Some((x, y)) = project(lat, lon, vp) {
            target.dot(x, y, STYLE_ANCHOR);
        }
    }

    fn draw_peers<T: DrawTarget>(&self, target: &mut T, vp: &Viewport, now: f64) {
        for (key, peer) in &self.peers {
            if self.hidden.contains(key) || peer.expired(now) {
                continue;
            }
            let (lat, lon) = match (peer.geo.lat, peer.geo.lon) {
                (Some(lat), Some(lon)) => (lat, lon),
                _ => continue,
            };
            if let Some((x, y)) = project(lat, lon, vp) {
                target.dot(x, y, STYLE_PEER);
            }
        }
    }

    fn draw_comets<T: DrawTarget>(&self, target: &mut T, vp: &Viewport, now: f64) {
        for comet in &self.comets {
            if comet.expired(now)
                || (!comet.flow_key.is_empty() && self.hidden.contains(&comet.flow_key))
            {
                continue;
            }
            // The last point of the trail is the head, painted with the
            // head style rather than with a tail style.
            let points = comet.trail(now, self.trail_length);
            if points.is_empty() {
                continue;
            }
            let tail = &points[..points.len() - 1];
            let mut previous: Option<(i64, i64)> = None;
            let mut previous_style = STYLE_TRAIL_DIM;
            for (index, &(lat, lon)) in tail.iter().enumerate() {
                let style = trail_style(index, tail.len());
                let point = match (lat, lon) {
                    (lat, lon) => project(lat, lon, vp),
                };
                let point = match point {
                    Some(point) => point,
                    None => {
                        previous = None;
                        continue;
                    }
                };
                if let Some((px, py)) = previous {
                    target.stroke(px, py, point.0, point.1, previous_style);
                }
                target.dot(point.0, point.1, style);
                previous = Some(point);
                previous_style = style;
            }
            let &(lat, lon) = points.last().unwrap();
            if let Some(point) = project(lat, lon, vp) {
                if let Some((px, py)) = previous {
                    target.stroke(px, py, point.0, point.1, STYLE_TRAIL_BRIGHT);
                }
                target.dot(point.0, point.1, STYLE_COMET_HEAD);
            }
        }
    }

    fn draw_pulses<T: DrawTarget>(&self, target: &mut T, vp: &Viewport, now: f64) {
        for pulse in &self.pulses {
            if pulse.expired(now)
                || (!pulse.flow_key.is_empty() && self.hidden.contains(&pulse.flow_key))
            {
                continue;
            }
            let (lat, lon) = match (pulse.geo.lat, pulse.geo.lon) {
                (Some(lat), Some(lon)) => (lat, lon),
                _ => continue,
            };
            let (x, y) = match project(lat, lon, vp) {
                Some(point) => point,
                None => continue,
            };
            let style = if pulse.bright(now) {
                STYLE_PULSE
            } else {
                STYLE_PULSE_DIM
            };
            let size = if pulse.weight >= PULSE_BIG_BYTES { 2 } else { 1 };
            for dy in 0..size {
                for dx in 0..size {
                    target.dot(x + dx, y + dy, style);
                }
            }
        }
    }

    /// Note that the peer of a flow is alive.
    fn touch_peer(&mut self, flow: &Flow, now: f64) {
        let weight = flow.tx_rate + flow.rx_rate;
        let geo = flow.remote.clone();
        match self.peers.iter_mut().find(|(key, _)| key == &flow.key) {
            Some((_, peer)) => peer.touch_at(now, weight, Some(geo)),
            None => {
                let mut peer = Peer::with_weight(geo.clone(), weight);
                peer.touch_at(now, weight, Some(geo));
                self.peers.push((flow.key.clone(), peer));
            }
        }
    }

    fn remove_peer(&mut self, key: &str) {
        if let Some(index) = self.peers.iter().position(|(k, _)| k == key) {
            self.peers.remove(index);
        }
    }

    /// Spawn the comet of an update when the flow deserves one.
    fn spawn_for_update(&mut self, flow: &Flow, dtx: u64, drx: u64, now: f64) {
        if flow.tx_rate + flow.rx_rate <= MIN_SPAWN_RATE {
            return;
        }
        if !self.may_spawn(&flow.key, now) {
            return;
        }
        let kind = if dtx >= drx { "out" } else { "in" };
        self.spawn_for(flow, kind, now);
    }

    fn may_spawn(&self, flow_key: &str, now: f64) -> bool {
        match self.last_spawn.get(flow_key) {
            None => true,
            Some(last) => now - last >= SPAWN_COOLDOWN,
        }
    }

    /// Spawn the comet of a flow along the route to its peer.
    fn spawn_for(&mut self, flow: &Flow, kind: &str, now: f64) {
        let anchor = match &self.anchor {
            Some(anchor) => anchor,
            None => return,
        };
        let remote = &flow.remote;
        let (a_lat, a_lon) = match (anchor.lat, anchor.lon) {
            (Some(lat), Some(lon)) => (lat, lon),
            _ => return,
        };
        let (r_lat, r_lon) = match (remote.lat, remote.lon) {
            (Some(lat), Some(lon)) => (lat, lon),
            _ => return,
        };
        let here = (a_lat, a_lon);
        let there = (r_lat, r_lon);
        let path = if kind == "in" {
            great_circle(there, here, PATH_SAMPLES)
        } else {
            great_circle(here, there, PATH_SAMPLES)
        };
        if let Ok(path) = path {
            let key = flow.key.clone();
            self.spawn(kind, path, now, &key);
        }
    }

    /// Move the peer and the sparks of a flow to its new key.
    fn rename(&mut self, old_key: &str, new_key: &str) {
        if let Some(index) = self.peers.iter().position(|(key, _)| key == old_key) {
            let (_, peer) = self.peers.remove(index);
            self.peers.push((new_key.to_owned(), peer));
        }
        if let Some(moment) = self.last_spawn.remove(old_key) {
            self.last_spawn.insert(new_key.to_owned(), moment);
        }
        if self.hidden.remove(old_key) {
            self.hidden.insert(new_key.to_owned());
        }
        for comet in &mut self.comets {
            if comet.flow_key == old_key {
                comet.flow_key = new_key.to_owned();
            }
        }
        for pulse in &mut self.pulses {
            if pulse.flow_key == old_key {
                pulse.flow_key = new_key.to_owned();
            }
        }
    }
}

impl Default for Animator {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Tests -- ported from tests/test_anim.py
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FlowEvent;

    const TOL: f64 = 1e-9;

    fn geo(ip: &str, lat: f64, lon: f64, country: &str, city: &str) -> Geo {
        Geo {
            ip: ip.to_owned(),
            lat: Some(lat),
            lon: Some(lon),
            country: country.to_owned(),
            city: Some(city.to_owned()),
            asn: Some(15169),
            org: Some("Example".to_owned()),
        }
    }

    fn anchor() -> Geo {
        geo("10.0.0.1", 0.0, 0.0, "GB", "London")
    }
    fn greenwich() -> Geo {
        geo("1.1.1.1", 51.4779, -0.0015, "GB", "London")
    }
    fn moscow() -> Geo {
        geo("8.8.8.8", 55.75, 37.61, "RU", "Moscow")
    }
    fn world() -> Viewport {
        Viewport {
            width: 100,
            height: 50,
            center_lat: 0.0,
            center_lon: 0.0,
            lon_span: 360.0,
            lat_span: 180.0,
        }
    }

    fn flow(key: &str, remote: Geo, tx_rate: f64, rx_rate: f64) -> Flow {
        Flow {
            key: key.to_owned(),
            remote,
            process: "curl".to_owned(),
            pid: Some(100),
            proto: "tcp".to_owned(),
            port: 443,
            tx: 0,
            rx: 0,
            tx_rate,
            rx_rate,
            first_seen: 0.0,
            last_seen: 0.0,
            state: "ESTAB".to_owned(),
        }
    }

    fn default_flow() -> Flow {
        flow("1.1.1.1|100|tcp", greenwich(), 0.0, 0.0)
    }

    /// A canvas that records exactly what the animator asks it to paint.
    #[derive(Default)]
    struct Recording {
        dots: HashMap<(i64, i64), u8>,
        lines: Vec<(i64, i64, i64, i64, u8)>,
    }

    impl DrawTarget for Recording {
        fn dot(&mut self, x: i64, y: i64, style: u8) {
            self.dots.insert((x, y), style);
        }
        fn stroke(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, style: u8) {
            self.lines.push((x0, y0, x1, y1, style));
        }
    }

    fn styles_on(rec: &Recording) -> HashSet<u8> {
        rec.dots.values().copied().collect()
    }

    fn assert_close(a: f64, b: f64) {
        assert!(
            (a - b).abs() <= TOL,
            "expected {a} ~= {b} (tolerance {TOL})"
        );
    }

    fn assert_point_close(a: (f64, f64), b: (f64, f64)) {
        assert_close(a.0, b.0);
        assert_close(a.1, b.1);
    }

    // -- Comet ---------------------------------------------------------------

    #[test]
    fn comet_position_over_time() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        let c = Comet::with_options(path, 0.0, 1.0, "out", 1.0, "").unwrap();
        assert_eq!(c.head(0.0), (0.0, 0.0));
        assert_point_close(c.head(1.0), (0.0, 90.0));
    }

    #[test]
    fn comet_expires() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        let c = Comet::with_options(path, 0.0, 1.0, "out", 1.0, "").unwrap();
        assert!(c.expired(1.1));
        assert!(!c.expired(1.0));
    }

    #[test]
    fn the_head_of_a_new_comet_is_at_the_start_of_its_route() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        let c = Comet::with_options(path.clone(), 5.0, 1.0, "out", 1.0, "").unwrap();
        assert_eq!(c.head(5.0), path[0]);
        assert_eq!(c.head(4.0), path[0]);
        assert_eq!(c.head(6.0), *path.last().unwrap());
        assert_eq!(c.head(99.0), *path.last().unwrap());
    }

    #[test]
    fn the_trail_grows_with_time() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        let c = Comet::with_options(path, 0.0, 1.0, "out", 1.0, "").unwrap();
        assert_eq!(c.trail(0.0, 12).len(), 1);
        assert_eq!(c.trail(0.5, 12).len(), 10);
        assert_eq!(c.trail(1.0, 12).len(), 12);
    }

    #[test]
    fn the_trail_is_capped_at_the_wanted_length() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        let c = Comet::with_options(path, 0.0, 1.0, "out", 1.0, "").unwrap();
        assert_eq!(c.trail(1.0, 5).len(), 5);
        assert_eq!(c.trail(0.5, 40).len(), 10);
    }

    #[test]
    fn the_trail_ends_at_the_head() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        let c = Comet::with_options(path.clone(), 0.0, 1.0, "out", 1.0, "").unwrap();
        let trail = c.trail(0.5, TRAIL_LENGTH);
        assert_eq!(*trail.last().unwrap(), c.head(0.5));
        assert_eq!(trail[0], path[0]);
    }

    #[test]
    fn a_comet_without_a_route_is_refused() {
        assert!(Comet::new(Vec::new(), 0.0).is_err());
    }

    #[test]
    fn a_comet_without_a_life_is_refused() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        assert!(Comet::with_options(path, 0.0, 0.0, "out", 1.0, "").is_err());
    }

    #[test]
    fn the_kind_of_a_comet() {
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        assert_eq!(Comet::new(path.clone(), 0.0).unwrap().kind, "out");
        assert_eq!(
            Comet::with_options(path, 0.0, COMET_TTL, "in", 1.0, "")
                .unwrap()
                .kind,
            "in"
        );
    }

    // -- Animator caps and constants ----------------------------------------

    #[test]
    fn the_animator_caps_comets() {
        let mut a = Animator::with_limits(3, TRAIL_LENGTH, MAX_PULSES).unwrap();
        for i in 0..10 {
            a.spawn_basic("out", great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap(), i as f64);
        }
        assert_eq!(a.comets.len(), 3);
    }

    #[test]
    fn the_oldest_comet_is_pushed_out() {
        let mut a = Animator::with_limits(2, TRAIL_LENGTH, MAX_PULSES).unwrap();
        let path = great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap();
        for i in 0..3 {
            a.spawn_basic("out", path.clone(), i as f64);
        }
        assert_eq!(
            a.comets.iter().map(|c| c.born).collect::<Vec<_>>(),
            [1.0, 2.0]
        );
    }

    #[test]
    fn the_animator_refuses_an_impossible_limit() {
        assert!(Animator::with_limits(0, TRAIL_LENGTH, MAX_PULSES).is_err());
        assert!(Animator::with_limits(MAX_COMETS, 0, MAX_PULSES).is_err());
        assert!(Animator::with_limits(MAX_COMETS, TRAIL_LENGTH, 0).is_err());
    }

    #[test]
    fn the_default_trail_is_a_quarter_of_the_path() {
        assert_eq!(MAX_COMETS, 200);
        assert_eq!(MIN_SPAWN_RATE, 4.0 * 1024.0);
        assert_eq!(TRAIL_LENGTH, PATH_SAMPLES / 4);
        let c = Comet::new(great_circle((0.0, 0.0), (0.0, 90.0), PATH_SAMPLES).unwrap(), 0.0)
            .unwrap();
        assert_eq!(c.default_trail(1.0).len(), TRAIL_LENGTH);
        assert_eq!(TRAIL_LENGTH, 40);
    }

    // -- events --------------------------------------------------------------

    #[test]
    fn an_opened_flow_spawns_a_comet_and_a_peer() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        assert_eq!(a.comets.len(), 1);
        assert_eq!(a.peers().len(), 1);
        assert_eq!(a.comets[0].kind, "out");
    }

    #[test]
    fn an_opened_flow_spawns_a_comet_along_the_great_circle() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        let moscow = moscow();
        a.handle_event(
            &FlowEvent::Opened {
                flow: flow("1.1.1.1|100|tcp", moscow.clone(), 0.0, 0.0),
            },
            0.0,
        );
        let comet = &a.comets[0];
        assert_point_close(comet.path[0], (anchor().lat.unwrap(), anchor().lon.unwrap()));
        assert_point_close(
            *comet.path.last().unwrap(),
            (moscow.lat.unwrap(), moscow.lon.unwrap()),
        );
    }

    #[test]
    fn without_an_anchor_no_comet_is_spawned() {
        let mut a = Animator::new();
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        assert!(a.comets.is_empty());
        assert_eq!(a.peers().len(), 1);
    }

    #[test]
    fn a_peer_that_was_never_touched_is_not_expired() {
        let peer = Peer::new(greenwich());
        assert!(!peer.expired(0.0));
        assert!(!peer.expired(1000.0));
    }

    #[test]
    fn a_peer_expires_after_ten_seconds() {
        let mut peer = Peer::new(greenwich());
        peer.touch(0.0, 1.0);
        assert!(!peer.expired(5.0));
        assert!(!peer.expired(10.0));
        assert!(peer.expired(10.1));
    }

    #[test]
    fn a_touch_keeps_the_peer_alive() {
        let mut peer = Peer::new(greenwich());
        peer.touch(0.0, 1.0);
        peer.touch(9.0, 2.0);
        assert!(!peer.expired(12.0));
        assert_close(peer.weight, 2.0);
    }

    #[test]
    fn the_peer_follows_the_place_of_the_flow() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        assert_eq!(a.peers()[0].geo.city.as_deref(), Some("London"));
        a.handle_event(
            &FlowEvent::Opened {
                flow: flow("1.1.1.1|100|tcp", moscow(), 0.0, 0.0),
            },
            1.0,
        );
        assert_eq!(a.peers().len(), 1);
        assert_eq!(a.peers()[0].geo.city.as_deref(), Some("Moscow"));
    }

    // -- spawn policy --------------------------------------------------------

    fn update(tx_rate: f64, rx_rate: f64, dtx: u64, drx: u64) -> FlowEvent {
        FlowEvent::Updated {
            flow: flow("1.1.1.1|100|tcp", greenwich(), tx_rate, rx_rate),
            dtx,
            drx,
        }
    }

    #[test]
    fn an_update_below_the_rate_threshold_does_not_spawn() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&update(1000.0, 1000.0, 1000, 1000), 0.0);
        assert!(a.comets.is_empty());
    }

    #[test]
    fn an_update_at_five_kibibytes_spawns() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&update(5.0 * 1024.0, 0.0, 5 * 1024, 0), 0.0);
        assert_eq!(a.comets.len(), 1);
    }

    #[test]
    fn an_update_at_the_rate_threshold_does_not_spawn() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&update(MIN_SPAWN_RATE, 0.0, MIN_SPAWN_RATE as u64, 0), 0.0);
        assert!(a.comets.is_empty());
    }

    #[test]
    fn the_second_update_within_the_cooldown_does_not_spawn() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        let event = update(MIN_SPAWN_RATE * 2.0, 0.0, (MIN_SPAWN_RATE * 2.0) as u64, 0);
        a.handle_event(&event, 0.0);
        a.handle_event(&event, 0.1);
        assert_eq!(a.comets.len(), 1);
    }

    #[test]
    fn an_update_after_the_cooldown_spawns_again() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        let event = update(MIN_SPAWN_RATE * 2.0, 0.0, (MIN_SPAWN_RATE * 2.0) as u64, 0);
        a.handle_event(&event, 0.0);
        a.handle_event(&event, SPAWN_COOLDOWN);
        assert_eq!(a.comets.len(), 2);
    }

    #[test]
    fn the_cooldown_only_holds_the_same_flow_back() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        let one = update(MIN_SPAWN_RATE * 2.0, 0.0, (MIN_SPAWN_RATE * 2.0) as u64, 0);
        let two = FlowEvent::Updated {
            flow: flow("8.8.8.8|100|tcp", greenwich(), MIN_SPAWN_RATE * 2.0, 0.0),
            dtx: (MIN_SPAWN_RATE * 2.0) as u64,
            drx: 0,
        };
        a.handle_event(&one, 0.0);
        a.handle_event(&two, 0.01);
        assert_eq!(a.comets.len(), 2);
    }

    #[test]
    fn the_opened_event_starts_the_cooldown_of_its_flow() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        let event = update(MIN_SPAWN_RATE * 2.0, 0.0, (MIN_SPAWN_RATE * 2.0) as u64, 0);
        let opened = match &event {
            FlowEvent::Updated { flow, .. } => FlowEvent::Opened { flow: flow.clone() },
            _ => unreachable!(),
        };
        a.handle_event(&opened, 0.0);
        a.handle_event(&event, 0.01);
        assert_eq!(a.comets.len(), 1);
    }

    #[test]
    fn the_direction_follows_the_bigger_delta() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&update(MIN_SPAWN_RATE * 2.0, 0.0, (MIN_SPAWN_RATE * 2.0) as u64, 0), 0.0);
        assert_eq!(a.comets[0].kind, "out");
    }

    #[test]
    fn an_incoming_comet_flies_from_the_peer_to_the_anchor() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        let incoming = FlowEvent::Updated {
            flow: flow("8.8.8.8|100|tcp", moscow(), 0.0, MIN_SPAWN_RATE * 2.0),
            dtx: 0,
            drx: (MIN_SPAWN_RATE * 2.0) as u64,
        };
        a.handle_event(&incoming, 0.0);
        let comet = &a.comets[0];
        assert_eq!(comet.kind, "in");
        let m = moscow();
        assert_point_close(comet.path[0], (m.lat.unwrap(), m.lon.unwrap()));
        let a_geo = anchor();
        assert_point_close(
            *comet.path.last().unwrap(),
            (a_geo.lat.unwrap(), a_geo.lon.unwrap()),
        );
    }

    #[test]
    fn a_closed_flow_drops_its_peer() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        assert_eq!(a.peers().len(), 1);
        a.handle_event(&FlowEvent::Closed { key: "1.1.1.1|100|tcp".to_owned() }, 1.0);
        assert!(a.peers().is_empty());
    }

    #[test]
    fn a_renamed_flow_keeps_its_peer_and_its_spark() {
        let old = flow("1.1.1.1|None|tcp", greenwich(), 0.0, 0.0);
        let new = default_flow();
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&FlowEvent::Opened { flow: old.clone() }, 0.0);
        a.spawn_pulse(&greenwich(), 0.5, 0.0, &old.key);
        a.set_hidden([new.key.clone()]);

        a.handle_event(&FlowEvent::Renamed { key: old.key.clone(), flow: new.clone() }, 1.0);

        assert_eq!(a.comets.len(), 1);
        assert_eq!(a.peers().len(), 1);
        assert_eq!(a.comets[0].flow_key, new.key);
        assert_eq!(a.pulses[0].flow_key, new.key);
        assert!(a.hidden().contains(&new.key));

        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 1.0, None);
        assert!(!styles_on(&rec).contains(&STYLE_PULSE));
        assert!(!styles_on(&rec).contains(&STYLE_PULSE_DIM));

        a.handle_event(&FlowEvent::Closed { key: new.key }, 2.0);
        assert!(a.peers().is_empty());
    }

    // -- prune ---------------------------------------------------------------

    #[test]
    fn prune_removes_the_expired_comets() {
        let mut a = Animator::new();
        a.spawn_basic("out", great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap(), 0.0);
        a.prune(0.5);
        assert_eq!(a.comets.len(), 1);
        a.prune(10.0);
        assert!(a.comets.is_empty());
    }

    #[test]
    fn prune_removes_the_expired_peers() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        a.prune(PEER_TTL);
        assert_eq!(a.peers().len(), 1);
        a.prune(PEER_TTL + 0.1);
        assert!(a.peers().is_empty());
    }

    // -- draw ----------------------------------------------------------------

    #[test]
    fn draw_marks_the_head_of_a_comet_with_style_six() {
        let mut a = Animator::new();
        let path = great_circle((0.0, 0.0), (greenwich().lat.unwrap(), greenwich().lon.unwrap()), 20)
            .unwrap();
        a.spawn_basic("out", path, 0.0);
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), COMET_TTL, None);
        let g = greenwich();
        let point = project(g.lat.unwrap(), g.lon.unwrap(), &world()).unwrap();
        assert_eq!(rec.dots.get(&point), Some(&STYLE_COMET_HEAD));
        assert!(styles_on(&rec).contains(&STYLE_COMET_HEAD));
    }

    #[test]
    fn draw_marks_the_anchor_with_style_seven() {
        let a = Animator::new();
        let mut rec = Recording::default();
        let anchor = anchor();
        a.draw_to(&mut rec, &world(), 0.0, Some(&anchor));
        let point = project(anchor.lat.unwrap(), anchor.lon.unwrap(), &world()).unwrap();
        assert_eq!(rec.dots.get(&point), Some(&STYLE_ANCHOR));
        assert!(styles_on(&rec).contains(&STYLE_ANCHOR));
    }

    #[test]
    fn draw_marks_the_peer_with_style_four() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 0.0, None);
        let g = greenwich();
        let point = project(g.lat.unwrap(), g.lon.unwrap(), &world()).unwrap();
        assert_eq!(rec.dots.get(&point), Some(&STYLE_PEER));
    }

    #[test]
    fn draw_marks_the_tail_with_the_fading_styles() {
        let mut a = Animator::new();
        a.spawn_basic(
            "out",
            vec![(0.0, 0.0), (0.0, 45.0), (0.0, 90.0), (0.0, 135.0)],
            0.0,
        );
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), COMET_TTL, None);
        let vp = world();
        assert_eq!(
            rec.dots.get(&project(0.0, 0.0, &vp).unwrap()),
            Some(&STYLE_TRAIL_DIM)
        );
        assert_eq!(
            rec.dots.get(&project(0.0, 45.0, &vp).unwrap()),
            Some(&STYLE_TRAIL_MID)
        );
        assert_eq!(
            rec.dots.get(&project(0.0, 90.0, &vp).unwrap()),
            Some(&STYLE_TRAIL_BRIGHT)
        );
        assert_eq!(
            rec.dots.get(&project(0.0, 135.0, &vp).unwrap()),
            Some(&STYLE_COMET_HEAD)
        );
        let styles = styles_on(&rec);
        for style in [STYLE_TRAIL_DIM, STYLE_TRAIL_MID, STYLE_TRAIL_BRIGHT, STYLE_COMET_HEAD] {
            assert!(styles.contains(&style));
        }
    }

    #[test]
    fn draw_without_an_anchor_draws_no_comet() {
        let mut a = Animator::new();
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 0.0, None);
        assert!(a.comets.is_empty());
        assert_eq!(styles_on(&rec), [STYLE_PEER].into_iter().collect());
    }

    #[test]
    fn draw_skips_the_points_outside_the_viewport() {
        let mut a = Animator::new();
        a.spawn_basic("out", great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap(), 0.0);
        let mut rec = Recording::default();
        let narrow = Viewport {
            width: 100,
            height: 50,
            center_lat: 0.0,
            center_lon: 90.0,
            lon_span: 10.0,
            lat_span: 10.0,
        };
        a.draw_to(&mut rec, &narrow, 0.0, None);
        assert!(styles_on(&rec).is_empty());
    }

    #[test]
    fn draw_does_not_clear_the_canvas() {
        // The recording canvas keeps whatever was painted before the draw;
        // the animator only adds dots and never clears them.
        let mut rec = Recording::default();
        rec.dot(0, 0, STYLE_LAND);
        let a = Animator::new();
        a.draw_to(&mut rec, &world(), 0.0, None);
        assert_eq!(rec.dots.get(&(0, 0)), Some(&STYLE_LAND));
    }

    #[test]
    fn an_expired_comet_is_not_drawn() {
        let mut a = Animator::new();
        a.spawn_basic("out", great_circle((0.0, 0.0), (0.0, 90.0), 20).unwrap(), 0.0);
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 10.0, None);
        assert!(styles_on(&rec).is_empty());
    }

    #[test]
    fn an_expired_peer_is_not_drawn() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        a.handle_event(&FlowEvent::Opened { flow: default_flow() }, 0.0);
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), PEER_TTL + 0.1, None);
        assert!(!styles_on(&rec).contains(&STYLE_PEER));
    }

    // -- pulses --------------------------------------------------------------

    #[test]
    fn a_pulse_is_drawn_as_a_spark() {
        let mut a = Animator::new();
        a.spawn_pulse(&greenwich(), 0.0, 100.0, "");
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 0.0, None);
        let g = greenwich();
        let point = project(g.lat.unwrap(), g.lon.unwrap(), &world()).unwrap();
        assert_eq!(rec.dots.get(&point), Some(&STYLE_PULSE));
        assert!(styles_on(&rec).contains(&STYLE_PULSE));
    }

    #[test]
    fn a_pulse_turns_dim_before_it_goes_out() {
        let mut a = Animator::new();
        a.spawn_pulse(&greenwich(), 0.0, 1.0, "");
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), PULSE_TTL * 0.9, None);
        let g = greenwich();
        let point = project(g.lat.unwrap(), g.lon.unwrap(), &world()).unwrap();
        assert_eq!(rec.dots.get(&point), Some(&STYLE_PULSE_DIM));
    }

    #[test]
    fn an_expired_pulse_is_taken_away() {
        let mut a = Animator::new();
        a.spawn_pulse(&greenwich(), 0.0, 0.0, "");
        a.prune(PULSE_TTL + 0.1);
        assert!(a.pulses.is_empty());
    }

    #[test]
    fn a_heavy_pulse_is_a_block_of_four_dots() {
        let mut a = Animator::new();
        a.spawn_pulse(&greenwich(), 0.0, PULSE_BIG_BYTES, "");
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 0.0, None);
        let g = greenwich();
        let (x, y) = project(g.lat.unwrap(), g.lon.unwrap(), &world()).unwrap();
        for dy in 0..2 {
            for dx in 0..2 {
                assert_eq!(rec.dots.get(&(x + dx, y + dy)), Some(&STYLE_PULSE));
            }
        }
    }

    #[test]
    fn a_light_pulse_is_a_single_dot() {
        let mut a = Animator::new();
        a.spawn_pulse(&greenwich(), 0.0, PULSE_BIG_BYTES - 1.0, "");
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 0.0, None);
        let g = greenwich();
        let (x, y) = project(g.lat.unwrap(), g.lon.unwrap(), &world()).unwrap();
        assert_eq!(rec.dots.get(&(x, y)), Some(&STYLE_PULSE));
        assert_eq!(rec.dots.get(&(x + 1, y)), None);
    }

    #[test]
    fn the_pulse_of_a_hidden_flow_is_not_drawn() {
        let mut a = Animator::new();
        a.spawn_pulse(&greenwich(), 0.0, 0.0, "1.1.1.1|100|tcp");
        a.set_hidden(["1.1.1.1|100|tcp"]);
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 0.0, None);
        assert!(!styles_on(&rec).contains(&STYLE_PULSE));
    }

    #[test]
    fn the_animator_caps_the_pulses() {
        let mut a = Animator::with_limits(MAX_COMETS, TRAIL_LENGTH, 3).unwrap();
        for index in 0..10 {
            a.spawn_pulse(&greenwich(), index as f64, 0.0, "");
        }
        assert_eq!(a.pulses.len(), 3);
        assert!(MAX_PULSES > 0);
    }

    #[test]
    fn a_place_that_is_not_known_has_no_spark() {
        let mut a = Animator::new();
        let unknown = Geo::unknown("1.1.1.1");
        a.spawn_pulse(&unknown, 0.0, 0.0, "");
        assert!(a.pulses.is_empty());
    }

    #[test]
    fn a_pulse_needs_a_life() {
        assert!(Pulse::with_options(greenwich(), 0.0, 0.0, 0.0, "").is_err());
    }

    // -- scenes --------------------------------------------------------------

    #[test]
    fn a_scene_of_two_hundred_comets() {
        let mut a = Animator::new();
        a.anchor = Some(anchor());
        let path = great_circle((0.0, 0.0), (40.0, 120.0), PATH_SAMPLES).unwrap();
        for i in 0..200 {
            a.spawn("out", path.clone(), i as f64 * 0.01, &format!("flow-{i}"));
        }
        assert_eq!(a.comets.len(), 200);
        let mut rec = Recording::default();
        a.draw_to(&mut rec, &world(), 0.5, None);
        assert!(!rec.dots.is_empty());
        assert!(styles_on(&rec).contains(&STYLE_COMET_HEAD));
    }
}
