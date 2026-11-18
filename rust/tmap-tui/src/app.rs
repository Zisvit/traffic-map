//! The live map on ratatui (the port of Python `ui.run`, `ui._loop` and
//! `ui._draw`).
//!
//! All terminal output goes through the ratatui handle, which owns the
//! alternate screen.  Diagnostics and errors are reported to the caller and
//! printed on stderr by `main`; nothing here writes to stdout directly.

use std::io::{self, IsTerminal, Write};
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyModifiers, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Terminal;
use tmap_core::flows::FlowTable;
use tmap_core::{Burst, Config, Flow, FlowEvent, Geo, GeoLookup, SocketRow, Stats};
use tmap_geo::GeoResolver;
use tmap_io::mock::MockCollector;
use tmap_io::PcapCollector;
use tmap_io::ss::parse_sockets;

use crate::input::{handle_key, is_filter_key, zoom_at, ZOOM_STEP};
use crate::render::{render, spawn_pulses};
use crate::{Frame, MapView, State};

/// Smallest terminal the map is drawn on (`ui_const.MIN_COLS/MIN_ROWS`).
const MIN_COLS: u16 = 80;
const MIN_ROWS: u16 = 24;

/// The terminal handle used by the live interface.
type AppTerminal = Terminal<CrosstermBackend<io::Stdout>>;

/// The answer of the background search for this machine's place.
type AnchorResult = (Option<Geo>, Option<f64>);

// ---------------------------------------------------------------------------
// Terminal setup
// ---------------------------------------------------------------------------

/// The port of Python's `sys.stdout.isatty()` check.
fn require_terminal(is_tty: bool) -> Result<(), String> {
    if is_tty {
        Ok(())
    } else {
        Err("TUI requires a terminal".to_owned())
    }
}

fn setup_terminal() -> Result<AppTerminal, String> {
    enable_raw_mode().map_err(|exc| format!("cannot enter raw mode: {exc}"))?;
    let mut out = io::stdout();
    if let Err(exc) = execute!(out, EnterAlternateScreen, EnableMouseCapture, Hide) {
        let _ = disable_raw_mode();
        return Err(format!("cannot enter the alternate screen: {exc}"));
    }
    match Terminal::new(CrosstermBackend::new(out)) {
        Ok(terminal) => Ok(terminal),
        Err(exc) => {
            restore_terminal();
            Err(format!("cannot create the terminal: {exc}"))
        }
    }
}

/// Put the terminal back the way we found it, even after an error.
fn restore_terminal() {
    let _ = disable_raw_mode();
    let mut out = io::stdout();
    let _ = execute!(out, LeaveAlternateScreen, DisableMouseCapture, Show);
    let _ = out.flush();
}

// ---------------------------------------------------------------------------
// Painting a `Frame`
// ---------------------------------------------------------------------------

/// The palette of `ui_style._PALETTE`, indexed by the `u8` codes of a frame.
fn style_of(code: u8) -> Style {
    match code {
        0 => Style::default(),
        1 => Style::default().fg(Color::Blue),                  // land
        2 => Style::default().fg(Color::White).add_modifier(Modifier::BOLD), // anchor
        3 => Style::default().fg(Color::Yellow),                // peer
        4 => Style::default().fg(Color::Green).add_modifier(Modifier::DIM),
        5 => Style::default().fg(Color::Green),
        6 => Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
        7 => Style::default().fg(Color::Cyan).add_modifier(Modifier::DIM),
        8 => Style::default().fg(Color::Cyan),
        9 => Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        10 => Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD), // warning
        11 => Style::default().fg(Color::White).bg(Color::Blue),               // panel
        12 => Style::default().fg(Color::White).add_modifier(Modifier::DIM),
        13 => Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD), // pulse
        14 => Style::default().fg(Color::White).add_modifier(Modifier::DIM),
        15 => Style::default().fg(Color::Cyan).add_modifier(Modifier::DIM),
        _ => Style::default(),
    }
}

/// Flatten the styled segments of a line into one cell per character.
fn cells_from_segments(segments: &[(String, u8)]) -> Vec<(char, Style)> {
    let mut cells = Vec::new();
    for (text, code) in segments {
        let style = style_of(*code);
        cells.extend(text.chars().map(|ch| (ch, style)));
    }
    cells
}

/// Write an overlay over the cells of a line, like `ui_style._addstr`.
fn write_overlay(cells: &mut Vec<(char, Style)>, column: usize, text: &str, style: Style) {
    for (offset, ch) in text.chars().enumerate() {
        let index = column + offset;
        while cells.len() <= index {
            cells.push((' ', Style::default()));
        }
        cells[index] = (ch, style);
    }
}

/// Merge cells with the same style back into spans.
fn cells_to_line(cells: Vec<(char, Style)>) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut run: Option<(String, Style)> = None;
    for (ch, style) in cells {
        match run.take() {
            Some((mut text, previous)) if previous == style => {
                text.push(ch);
                run = Some((text, previous));
            }
            Some((text, previous)) => {
                spans.push(Span::styled(text, previous));
                run = Some((ch.to_string(), style));
            }
            None => run = Some((ch.to_string(), style)),
        }
    }
    if let Some((text, style)) = run {
        spans.push(Span::styled(text, style));
    }
    Line::from(spans)
}

/// Convert one rendered frame into ratatui lines: map rows, then overlays,
/// then the status lines below the map.
fn frame_to_lines(frame: &Frame) -> Vec<Line<'static>> {
    let mut lines = Vec::with_capacity(frame.map_height.max(frame.rows.len()) + frame.status.len());
    for row in 0..frame.map_height.max(frame.rows.len()) {
        let mut cells = frame
            .rows
            .get(row)
            .map(|segments| cells_from_segments(segments))
            .unwrap_or_default();
        for (line, column, text, code) in &frame.overlays {
            if *line == row {
                write_overlay(&mut cells, *column, text, style_of(*code));
            }
        }
        lines.push(cells_to_line(cells));
    }
    for segments in &frame.status {
        lines.push(cells_to_line(cells_from_segments(segments)));
    }
    lines
}

/// Render one frame and hand it to ratatui.
fn draw_frame(terminal: &mut AppTerminal, map: &mut MapView, state: &State) -> Result<(), String> {
    let size = terminal
        .size()
        .map_err(|exc| format!("cannot read the terminal size: {exc}"))?;
    if size.width < MIN_COLS || size.height < MIN_ROWS {
        let message = format!("terminal too small: need {MIN_COLS}x{MIN_ROWS}");
        terminal
            .draw(|frame| {
                let line = Line::from(Span::styled(message.clone(), style_of(10)));
                frame.render_widget(Paragraph::new(line), frame.area());
            })
            .map_err(|exc| format!("cannot draw the map: {exc}"))?;
        return Ok(());
    }

    let image = render(map, state, state.now);
    let lines = frame_to_lines(&image);
    terminal
        .draw(|frame| {
            frame.render_widget(Paragraph::new(lines), frame.area());
        })
        .map_err(|exc| format!("cannot draw the map: {exc}"))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// The anchor (Python `_resolve_anchor`, `_anchor_label`, `_start_anchor_search`)
// ---------------------------------------------------------------------------

/// The text of the anchor in the status bar.
fn anchor_label(geo: Option<&Geo>, elapsed: Option<f64>) -> String {
    let Some(geo) = geo else {
        return "anchor unknown".to_owned();
    };
    let mut parts = vec![format!("anchor {}", geo.ip)];
    if !geo.country.is_empty() && geo.country != "--" {
        parts.push(geo.country.clone());
    }
    if let Some(elapsed) = elapsed {
        parts.push(format!("geo {elapsed:.0}ms"));
    }
    parts.join(" · ")
}

/// Find the place of this machine, sharing the resolver with the flow table
/// so that a place discovered here sets the home of anycast lookups.
fn resolve_anchor(resolver: &Arc<Mutex<GeoResolver>>, cfg: &Config) -> AnchorResult {
    if let Some((lat, lon)) = cfg.anchor {
        let geo = Geo {
            ip: format!("{lat:.4},{lon:.4}"),
            lat: Some(lat),
            lon: Some(lon),
            country: "--".to_owned(),
            city: None,
            asn: None,
            org: None,
        };
        resolver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .set_home(lat, lon);
        return (Some(geo), None);
    }
    let started = Instant::now();
    let geo = resolver
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .anchor();
    let Some(geo) = geo else {
        return (None, None);
    };
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    resolver
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .set_home_from(&geo);
    (Some(geo), Some(elapsed))
}

/// Look the place of the machine up in a thread of its own, so the map shows
/// up right away.  `None` means the search is disabled by `--no-anchor`.
fn start_anchor_search(
    resolver: Arc<Mutex<GeoResolver>>,
    cfg: &Config,
) -> Option<mpsc::Receiver<AnchorResult>> {
    if cfg.no_anchor {
        return None;
    }
    let cfg = cfg.clone();
    let (sender, receiver) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("trafficmap-anchor".to_owned())
        .spawn(move || {
            let result = resolve_anchor(&resolver, &cfg);
            let _ = sender.send(result);
        });
    Some(receiver)
}

// ---------------------------------------------------------------------------
// The collector (Python `ui_collect`)
// ---------------------------------------------------------------------------

/// The source of socket rows of one frame.  Live capture uses `tshark`, like
/// the Python program; `ss` and recordings work without privileges.
enum Source {
    Mock(MockCollector),
    Ss,
    Pcap(PcapCollector),
}

impl Source {
    fn rows(&mut self) -> Result<Vec<SocketRow>, String> {
        match self {
            Source::Mock(collector) => collector.poll(),
            Source::Pcap(collector) => collector.poll(),
            Source::Ss => {
                let output = Command::new("ss")
                    .args(["-H", "-p", "-n", "-t", "-u", "-i"])
                    .output()
                    .map_err(|exc| format!("cannot run ss: {exc}"))?;
                if !output.status.success() {
                    return Err("ss exited with a failure".to_owned());
                }
                Ok(parse_sockets(&String::from_utf8_lossy(&output.stdout)))
            }
        }
    }

    /// The clock of a recording is the time of its tick; every other source
    /// is read in real time (Python `_clock_of`).
    fn clock(&self, started: Instant) -> f64 {
        match self {
            Source::Mock(collector) => collector.current_time(),
            Source::Ss | Source::Pcap(_) => started.elapsed().as_secs_f64(),
        }
    }

    fn sockets_only(&self) -> bool {
        matches!(self, Source::Ss)
    }

    /// The packets of the last frame, drawn as sparks by the animator.
    fn bursts(&self) -> Vec<Burst> {
        match self {
            Source::Pcap(collector) => collector.drain_bursts(),
            _ => Vec::new(),
        }
    }
}

fn make_source(cfg: &Config) -> Result<Source, String> {
    if let Some(path) = &cfg.mock {
        return Ok(Source::Mock(MockCollector::new(path)?));
    }
    if cfg.capture == "ss" {
        return Ok(Source::Ss);
    }
    Ok(Source::Pcap(PcapCollector::new(&cfg.iface, cfg.pcap_file.as_deref(), None)?))
}

/// Adapt the shared resolver to the `GeoLookup` trait of the flow table.
struct SharedResolver(Arc<Mutex<GeoResolver>>);

impl GeoLookup for SharedResolver {
    fn resolve(&self, ip: &str) -> Geo {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .resolve(ip)
    }
}

// ---------------------------------------------------------------------------
// The filter line editor (Python `ui_input._read_filter`)
// ---------------------------------------------------------------------------

/// Read a process name while redrawing after every key.  Enter takes the
/// name, escape gives the filter up.
fn read_filter(
    terminal: &mut AppTerminal,
    state: &mut State,
    map: &mut MapView,
) -> Result<(), String> {
    let mut text = String::new();
    state.filter_input = Some(text.clone());
    draw_frame(terminal, map, state)?;

    let tick = Duration::from_millis(100);
    loop {
        if !event::poll(tick).map_err(|exc| format!("cannot read the keyboard: {exc}"))? {
            continue;
        }
        let key = match event::read().map_err(|exc| format!("cannot read the keyboard: {exc}"))? {
            Event::Key(key) => key,
            _ => continue,
        };
        match key.code {
            KeyCode::Enter => {
                state.set_filter(text.trim());
                break;
            }
            KeyCode::Esc => {
                state.set_filter("");
                break;
            }
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(ch)
                if !key.modifiers.contains(KeyModifiers::CONTROL) && !ch.is_control() =>
            {
                text.push(ch);
            }
            _ => continue,
        }
        state.filter_input = Some(text.clone());
        draw_frame(terminal, map, state)?;
    }
    state.filter_input = None;
    Ok(())
}

// ---------------------------------------------------------------------------
// The main loop (Python `ui._loop`)
// ---------------------------------------------------------------------------

fn event_loop(cfg: &Config, terminal: &mut AppTerminal) -> Result<(), String> {
    if !cfg.land_geojson.exists() {
        return Err(format!(
            "land map not found: {} (run 'make assets' to download the map)",
            cfg.land_geojson.display()
        ));
    }
    let resolver = GeoResolver::new(
        &cfg.city_db,
        cfg.asn_db.as_deref(),
        &cfg.cache_dir,
        true,
    )?;
    let shared = Arc::new(Mutex::new(resolver));
    let mut source = make_source(cfg)?;
    let mut anchor_receiver = start_anchor_search(shared.clone(), cfg);

    let mut state = State::new(cfg.clone());
    state.sockets_only = source.sockets_only();
    state.error_label = "collector error".to_owned();

    let size = terminal
        .size()
        .map_err(|exc| format!("cannot read the terminal size: {exc}"))?;
    let mut map = MapView::new(cfg, size.width as usize, size.height as usize);
    let mut table = FlowTable::new(
        Box::new(SharedResolver(shared)) as Box<dyn GeoLookup>,
        cfg.poll_ms.max(1),
    );

    let started = Instant::now();
    let poll_every = Duration::from_millis(cfg.poll_ms.max(1));
    let frame_every = Duration::from_millis(1000 / u64::from(cfg.fps.max(1)));
    let mut next_poll = Instant::now();
    let mut next_frame = Instant::now();
    let mut previous_clock: Option<f64> = None;
    let mut events: Vec<FlowEvent> = Vec::new();
    let mut latest: Option<(Vec<Flow>, Stats)> = None;

    loop {
        // Take the anchor as soon as the background lookup has finished.
        if let Some(receiver) = anchor_receiver.as_ref() {
            if let Ok((geo, elapsed)) = receiver.try_recv() {
                state.anchor_text = anchor_label(geo.as_ref(), elapsed);
                state.animator.anchor = geo.clone();
                map.anchor = geo.clone();
                state.anchor = geo;
                anchor_receiver = None;
            }
        }

        // One poll of the sockets per `poll_ms`.
        if Instant::now() >= next_poll {
            next_poll = Instant::now() + poll_every;
            let clock = source.clock(started);
            match source.rows() {
                Ok(rows) => {
                    state.error = None;
                    if previous_clock.map_or(true, |previous| previous != clock) {
                        let batch = table.update(&rows, clock);
                        previous_clock = Some(clock);
                        events.extend(batch);
                        latest = Some((table.flows(), table.stats()));
                    }
                }
                Err(message) => state.error = Some(message),
            }
        }

        // One painted frame per `1 / fps` second.
        let instant = Instant::now();
        if instant >= next_frame {
            next_frame = instant + frame_every;
            let frame_now = started.elapsed().as_secs_f64();

            // The flows of the table are the truth of the map, even when the
            // animation is paused.
            if let Some((flows, stats)) = latest.take() {
                state.update(flows, stats);
            }
            if state.paused {
                // A paused frame drops the batch, like the Python interface.
                events.clear();
            } else {
                state.now = frame_now;
                for event in events.drain(..) {
                    state.animator.handle_event(&event, frame_now);
                }
                spawn_pulses(&mut state, &source.bursts(), frame_now);
            }
            state.animator.prune(state.now);
            draw_frame(terminal, &mut map, &state)?;
        }

        // Keys, with a timeout that leaves room for the next frame.
        let timeout = next_frame
            .saturating_duration_since(Instant::now())
            .min(frame_every);
        if event::poll(timeout).map_err(|exc| format!("cannot read the keyboard: {exc}"))? {
            match event::read().map_err(|exc| format!("cannot read the keyboard: {exc}"))? {
                Event::Key(key) => {
                    if is_filter_key(key) {
                        read_filter(terminal, &mut state, &mut map)?;
                    } else if handle_key(key, &mut state, &mut map) {
                        break;
                    }
                }
                Event::Resize(columns, rows) => map.resize(columns as usize, rows as usize),
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        zoom_at(&mut map, ZOOM_STEP, mouse.column, mouse.row);
                    }
                    MouseEventKind::ScrollDown => {
                        zoom_at(&mut map, 1.0 / ZOOM_STEP, mouse.column, mouse.row);
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
    Ok(())
}

/// Show the live map until the user quits (Python `ui.run`).
pub fn run(cfg: Config) -> Result<(), String> {
    require_terminal(io::stdout().is_terminal())?;
    let mut terminal = setup_terminal()?;
    let result = event_loop(&cfg, &mut terminal);
    restore_terminal();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_text(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>()
    }

    #[test]
    fn app_requires_a_terminal() {
        assert!(require_terminal(true).is_ok());
        assert_eq!(
            require_terminal(false).unwrap_err(),
            "TUI requires a terminal"
        );
    }

    #[test]
    fn app_palette_follows_the_python_colours() {
        assert_eq!(style_of(0), Style::default());
        assert_eq!(style_of(1).fg, Some(Color::Blue));
        assert_eq!(style_of(3).fg, Some(Color::Yellow));
        assert_eq!(style_of(4).add_modifier, Modifier::DIM);
        assert_eq!(style_of(6).fg, Some(Color::Green));
        assert!(style_of(6).add_modifier.contains(Modifier::BOLD));
        assert_eq!(style_of(8).fg, Some(Color::Cyan));
        assert_eq!(style_of(11).bg, Some(Color::Blue));
        assert_eq!(style_of(13).fg, Some(Color::Magenta));
        assert_eq!(style_of(99), Style::default());
    }

    #[test]
    fn app_segments_keep_their_text_and_style() {
        let line = cells_to_line(cells_from_segments(&[
            ("hello".to_owned(), 3),
            (" world".to_owned(), 0),
        ]));
        assert_eq!(line_text(&line), "hello world");
        assert_eq!(line.spans.len(), 2);
        assert_eq!(line.spans[0].style, style_of(3));
        assert_eq!(line.spans[1].style, style_of(0));
    }

    #[test]
    fn app_frame_to_lines_applies_overlays_and_status() {
        let frame = Frame {
            cols: 5,
            map_height: 2,
            rows: vec![
                vec![("ab".to_owned(), 3), ("c".to_owned(), 0)],
                vec![("xyz".to_owned(), 1)],
            ],
            overlays: vec![(0, 1, "Z".to_owned(), 2)],
            status: vec![vec![("hi".to_owned(), 10)]],
        };
        let lines = frame_to_lines(&frame);
        assert_eq!(lines.len(), 3);
        assert_eq!(line_text(&lines[0]), "aZc");
        assert_eq!(line_text(&lines[1]), "xyz");
        assert_eq!(line_text(&lines[2]), "hi");
        let overlay = lines[0]
            .spans
            .iter()
            .find(|span| span.content.as_ref() == "Z")
            .unwrap();
        assert_eq!(overlay.style, style_of(2));
    }

    #[test]
    fn app_frame_to_lines_pads_short_rows() {
        let frame = Frame {
            cols: 4,
            map_height: 3,
            rows: vec![vec![("x".to_owned(), 0)]],
            overlays: Vec::new(),
            status: Vec::new(),
        };
        let lines = frame_to_lines(&frame);
        assert_eq!(lines.len(), 3);
        assert_eq!(line_text(&lines[0]), "x");
        assert_eq!(line_text(&lines[1]), "");
        assert_eq!(line_text(&lines[2]), "");
    }

    #[test]
    fn app_anchor_label_without_a_place() {
        assert_eq!(anchor_label(None, None), "anchor unknown");
    }

    #[test]
    fn app_anchor_label_with_a_place() {
        let geo = Geo {
            ip: "1.1.1.1".to_owned(),
            lat: None,
            lon: None,
            country: "AU".to_owned(),
            city: None,
            asn: None,
            org: None,
        };
        assert_eq!(
            anchor_label(Some(&geo), Some(12.3)),
            "anchor 1.1.1.1 · AU · geo 12ms"
        );
        assert_eq!(anchor_label(Some(&geo), None), "anchor 1.1.1.1 · AU");
        let unknown = Geo::unknown("1.1.1.1");
        assert_eq!(anchor_label(Some(&unknown), None), "anchor 1.1.1.1");
    }
}
