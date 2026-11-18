//! Braille dot canvas for the terminal world map.
//!
//! Ported from `src/trafficmap/braille.py`.  Every terminal character cell
//! provides a 2x4 grid of Braille dots, each carrying a style byte.  A dot
//! keeps the maximum style ever set on it (style 0 is a no-op), and the
//! style of a cell is the maximum over its eight dots.

/// Bit of every dot inside a Braille cell: `BITS[y][x]`.
pub const BITS: [[u8; 2]; 4] = [
    [0x01, 0x08],
    [0x02, 0x10],
    [0x04, 0x20],
    [0x40, 0x80],
];

const CELL_WIDTH: usize = 2;
const CELL_HEIGHT: usize = 4;
const LAND_STYLE: u8 = 1;
const MAX_STYLE: u16 = 255;

fn check_style(style: u16) -> Result<u8, String> {
    if style > MAX_STYLE {
        return Err(format!("style must be in the range 0..255, got {}", style));
    }
    Ok(style as u8)
}

/// Glyph of every canvas style in ASCII mode (ported from `ui_style.py`,
/// where the ASCII palette actually lives in the Python program).
fn ascii_glyph(style: u8) -> char {
    match style {
        0 => ' ',
        1 => '#',
        2 | 3 | 5 => '-',
        4 => '*',
        6 => '+',
        7 => 'O',
        8 | 9 => '*',
        _ => ' ',
    }
}

/// A grid of Braille dots with a per-dot style.
///
/// `width` is rounded up to a multiple of two, `height` to a multiple of
/// four, so the grid always holds whole character cells.  The `ascii` flag
/// is a Rust-side convenience (the Python `braille.py` has no ASCII mode;
/// the renderer maps styles to glyphs in `ui_style.py`): when set, [`rows`]
/// returns one ASCII glyph per cell instead of Braille characters.
#[derive(Clone, Debug)]
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    dots: Vec<u8>,
    ascii: bool,
}

impl Canvas {
    /// Create a canvas, rounding the size up to whole cells.
    pub fn new(width: usize, height: usize) -> Result<Self, String> {
        Self::new_impl(width, height, false)
    }

    /// Create a canvas whose [`rows`] output uses the ASCII palette.
    pub fn new_ascii(width: usize, height: usize) -> Result<Self, String> {
        Self::new_impl(width, height, true)
    }

    fn new_impl(width: usize, height: usize, ascii: bool) -> Result<Self, String> {
        if width < 1 || height < 1 {
            return Err(format!(
                "canvas size must be positive, got {}x{}",
                width, height
            ));
        }
        let width = width + (CELL_WIDTH - width % CELL_WIDTH) % CELL_WIDTH;
        let height = height + (CELL_HEIGHT - height % CELL_HEIGHT) % CELL_HEIGHT;
        Ok(Self {
            width,
            height,
            dots: vec![0; width * height],
            ascii,
        })
    }

    /// Number of character cells per row.
    pub fn cell_width(&self) -> usize {
        self.width / CELL_WIDTH
    }

    /// Number of character rows.
    pub fn cell_height(&self) -> usize {
        self.height / CELL_HEIGHT
    }

    /// Erase every dot.
    pub fn clear(&mut self) {
        self.dots.fill(0);
    }

    /// Set the style of one dot, keeping the maximum style ever set on it.
    ///
    /// Out-of-bounds coordinates are ignored and style 0 is a no-op.
    pub fn set(&mut self, x: i64, y: i64, style: u8) -> Result<(), String> {
        // Kept fallible to mirror Python's `set`, which validates the style.
        check_style(style as u16)?;
        if let Some(index) = self.index(x, y) {
            if style > self.dots[index] {
                self.dots[index] = style;
            }
        }
        Ok(())
    }

    /// Return the style of one dot (0 outside the grid).
    pub fn dot_style(&self, x: i64, y: i64) -> u8 {
        self.index(x, y)
            .map(|index| self.dots[index])
            .unwrap_or(0)
    }

    fn index(&self, x: i64, y: i64) -> Option<usize> {
        if x < 0 || y < 0 {
            return None;
        }
        let (x, y) = (x as usize, y as usize);
        if x < self.width && y < self.height {
            Some(y * self.width + x)
        } else {
            None
        }
    }

    /// Draw a straight line with Bresenham's algorithm.
    ///
    /// Every point of the line keeps the maximum style rule; out-of-bounds
    /// points are clipped and style 0 cannot erase a dot.
    pub fn line(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, style: u8) {
        let mut x0 = x0;
        let mut y0 = y0;
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            if let Some(index) = self.index(x0, y0) {
                if style > self.dots[index] {
                    self.dots[index] = style;
                }
            }
            if x0 == x1 && y0 == y1 {
                break;
            }
            let err2 = 2 * err;
            if err2 >= dy {
                err += dy;
                x0 += sx;
            }
            if err2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    /// Paint land pixels from a flat row-major mask of 0/1 values.
    ///
    /// A land pixel gives style 1 but never lowers an existing style.
    pub fn blit_land(&mut self, mask: &[u8]) -> Result<(), String> {
        let size = self.width * self.height;
        if mask.len() != size {
            return Err(format!(
                "land mask must hold {} dots, got {}",
                size,
                mask.len()
            ));
        }
        for (index, value) in mask.iter().enumerate() {
            if self.dots[index] == 0 && *value != 0 {
                self.dots[index] = LAND_STYLE;
            }
        }
        Ok(())
    }

    /// Return the Braille character of one cell.
    ///
    /// # Panics
    /// Panics if the cell is outside the canvas (Python raises `IndexError`).
    pub fn cell_char(&self, cx: usize, cy: usize) -> char {
        self.check_cell(cx, cy);
        let x0 = cx * CELL_WIDTH;
        let y0 = cy * CELL_HEIGHT;
        let mut mask = 0u32;
        for dy in 0..CELL_HEIGHT {
            let base = (y0 + dy) * self.width + x0;
            if self.dots[base] != 0 {
                mask |= BITS[dy][0] as u32;
            }
            if self.dots[base + 1] != 0 {
                mask |= BITS[dy][1] as u32;
            }
        }
        char::from_u32(0x2800 | mask).unwrap()
    }

    /// Return the maximum dot style of one cell (0 when it is empty).
    ///
    /// # Panics
    /// Panics if the cell is outside the canvas (Python raises `IndexError`).
    pub fn cell_style(&self, cx: usize, cy: usize) -> u8 {
        self.check_cell(cx, cy);
        let x0 = cx * CELL_WIDTH;
        let y0 = cy * CELL_HEIGHT;
        let mut best = 0;
        for dy in 0..CELL_HEIGHT {
            let base = (y0 + dy) * self.width + x0;
            for dx in 0..CELL_WIDTH {
                best = best.max(self.dots[base + dx]);
            }
        }
        best
    }

    fn check_cell(&self, cx: usize, cy: usize) {
        assert!(
            cx < self.cell_width() && cy < self.cell_height(),
            "cell {},{} is outside the {}x{} cell grid",
            cx,
            cy,
            self.cell_width(),
            self.cell_height()
        );
    }

    /// Return the style of every cell, one row per character row.
    pub fn cell_styles(&self) -> Vec<Vec<u8>> {
        (0..self.cell_height())
            .map(|cy| (0..self.cell_width()).map(|cx| self.cell_style(cx, cy)).collect())
            .collect()
    }

    /// Return the canvas as text, one string per character row.
    ///
    /// A canvas made with [`Canvas::new_ascii`] renders one ASCII glyph per
    /// cell; otherwise every cell holds one Braille character.
    pub fn rows(&self) -> Vec<String> {
        if self.ascii {
            self.rows_ascii()
        } else {
            self.rows_braille()
        }
    }

    /// Return the canvas as Braille text, regardless of the ASCII flag.
    pub fn rows_braille(&self) -> Vec<String> {
        (0..self.cell_height())
            .map(|cy| {
                (0..self.cell_width())
                    .map(|cx| self.cell_char(cx, cy))
                    .collect()
            })
            .collect()
    }

    /// Return the canvas as one ASCII glyph per cell, using the cell style.
    pub fn rows_ascii(&self) -> Vec<String> {
        self.cell_styles()
            .into_iter()
            .map(|row| row.into_iter().map(ascii_glyph).collect())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas(w: usize, h: usize) -> Canvas {
        Canvas::new(w, h).unwrap()
    }

    /// Straightforward per-dot reference implementation of `rows_braille`.
    fn reference_rows(c: &Canvas) -> Vec<String> {
        (0..c.cell_height())
            .map(|cy| {
                (0..c.cell_width())
                    .map(|cx| {
                        let mut mask = 0u32;
                        for dy in 0..4 {
                            for dx in 0..2 {
                                if c.dot_style((cx * 2 + dx) as i64, (cy * 4 + dy) as i64) != 0 {
                                    mask |= BITS[dy][dx] as u32;
                                }
                            }
                        }
                        char::from_u32(0x2800 | mask).unwrap()
                    })
                    .collect()
            })
            .collect()
    }

    /// Independent per-cell implementation of the cell styles.
    fn reference_styles(c: &Canvas) -> Vec<Vec<u8>> {
        (0..c.cell_height())
            .map(|cy| {
                (0..c.cell_width())
                    .map(|cx| {
                        (0..4)
                            .flat_map(|dy| (0..2).map(move |dx| (dx, dy)))
                            .map(|(dx, dy)| c.dot_style((cx * 2 + dx) as i64, (cy * 4 + dy) as i64))
                            .max()
                            .unwrap_or(0)
                    })
                    .collect()
            })
            .collect()
    }

    /// The points of a Bresenham line, used by the model tests.
    fn put(
        c: &Canvas,
        model: &mut std::collections::HashMap<(usize, usize), u8>,
        x: i64,
        y: i64,
        style: u8,
    ) {
        if let Some(index) = c.index(x, y) {
            let key = (index / c.width, index % c.width);
            if style > *model.get(&key).unwrap_or(&0) {
                model.insert(key, style);
            }
        }
    }

    fn bresenham(mut x0: i64, mut y0: i64, x1: i64, y1: i64) -> Vec<(i64, i64)> {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let mut points = Vec::new();
        loop {
            points.push((x0, y0));
            if x0 == x1 && y0 == y1 {
                return points;
            }
            let err2 = 2 * err;
            if err2 >= dy {
                err += dy;
                x0 += sx;
            }
            if err2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    struct Rng(u64);

    impl Rng {
        fn new(seed: u64) -> Self {
            Self(seed)
        }
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
    }

    #[test]
    fn corner_bits() {
        let mut c = canvas(2, 4);
        c.set(0, 0, 1).unwrap();
        assert_eq!(c.cell_char(0, 0), char::from_u32(0x2801).unwrap());
        c.set(1, 3, 1).unwrap();
        assert_eq!(c.cell_char(0, 0), char::from_u32(0x2881).unwrap());
    }

    #[test]
    fn style_priority() {
        let mut c = canvas(2, 4);
        c.set(0, 0, 1).unwrap();
        c.set(0, 1, 7).unwrap();
        assert_eq!(c.cell_style(0, 0), 7);
    }

    #[test]
    fn every_dot_maps_to_its_own_bit() {
        let cases: [(usize, usize, u32); 8] = [
            (0, 0, 0x01),
            (1, 0, 0x08),
            (0, 1, 0x02),
            (1, 1, 0x10),
            (0, 2, 0x04),
            (1, 2, 0x20),
            (0, 3, 0x40),
            (1, 3, 0x80),
        ];
        for (dx, dy, bit) in cases {
            let mut c = canvas(2, 4);
            c.set(dx as i64, dy as i64, 1).unwrap();
            assert_eq!(c.cell_char(0, 0), char::from_u32(0x2800 | bit).unwrap());
            assert_eq!(c.cell_style(0, 0), 1);
        }
    }

    #[test]
    fn dimensions_are_rounded_up_to_whole_cells() {
        let c = canvas(3, 5);
        assert_eq!((c.width, c.height), (4, 8));
        assert_eq!((c.cell_width(), c.cell_height()), (2, 2));
    }

    #[test]
    fn dimensions_already_whole_are_kept() {
        let c = canvas(8, 12);
        assert_eq!((c.width, c.height), (8, 12));
        assert_eq!((c.cell_width(), c.cell_height()), (4, 3));
    }

    #[test]
    fn non_positive_size_is_rejected() {
        for (w, h) in [(0, 4), (4, 0), (4, 0)] {
            assert!(Canvas::new(w, h).is_err());
        }
    }

    #[test]
    fn out_of_bounds_set_is_ignored() {
        let mut c = canvas(4, 8);
        c.set(-1, 0, 1).unwrap();
        c.set(0, -1, 1).unwrap();
        c.set(4, 0, 1).unwrap();
        c.set(0, 8, 1).unwrap();
        c.set(999, 999, 1).unwrap();
        assert_eq!(c.rows(), vec![char::from_u32(0x2800).unwrap().to_string().repeat(2); 2]);
        assert_eq!(c.cell_styles(), vec![vec![0, 0], vec![0, 0]]);
    }

    #[test]
    fn set_keeps_the_maximum_style() {
        let mut c = canvas(2, 4);
        c.set(0, 0, 5).unwrap();
        c.set(0, 0, 3).unwrap();
        assert_eq!(c.cell_style(0, 0), 5);
        c.set(0, 0, 6).unwrap();
        assert_eq!(c.cell_style(0, 0), 6);
    }

    #[test]
    fn the_highest_style_is_accepted() {
        let mut c = canvas(2, 4);
        c.set(0, 0, 255).unwrap();
        assert_eq!(c.cell_style(0, 0), 255);
        assert_eq!(c.cell_styles(), vec![vec![255]]);
    }

    #[test]
    fn style_zero_cannot_erase_a_dot() {
        let mut c = canvas(2, 4);
        c.set(0, 0, 4).unwrap();
        c.set(0, 0, 0).unwrap();
        c.line(0, 1, 1, 1, 0);
        assert_eq!(c.cell_style(0, 0), 4);
        assert_eq!(c.cell_styles(), vec![vec![4]]);
    }

    #[test]
    fn line_draws_a_horizontal_run() {
        let mut c = canvas(10, 4);
        c.line(0, 0, 5, 0, 3);
        let drawn: Vec<usize> = (0..c.width).filter(|&x| c.dot_style(x as i64, 0) != 0).collect();
        assert_eq!(drawn, vec![0, 1, 2, 3, 4, 5]);
        assert!(drawn.iter().all(|&x| c.dot_style(x as i64, 0) == 3));
        assert!((0..c.width).all(|x| c.dot_style(x as i64, 1) == 0));
    }

    #[test]
    fn line_is_symmetric() {
        let mut forward = canvas(10, 8);
        let mut backward = canvas(10, 8);
        forward.line(1, 2, 8, 5, 4);
        backward.line(8, 5, 1, 2, 4);
        assert_eq!(forward.rows(), backward.rows());
        assert_eq!(forward.cell_styles(), backward.cell_styles());
    }

    #[test]
    fn line_diagonal_has_the_expected_length() {
        let mut c = canvas(10, 8);
        c.line(0, 0, 5, 5, 2);
        let count = (0..c.height)
            .flat_map(|y| (0..c.width).map(move |x| (x, y)))
            .filter(|(x, y)| c.dot_style(*x as i64, *y as i64) != 0)
            .count();
        assert_eq!(count, 6);
    }

    #[test]
    fn line_clips_out_of_bounds_endpoints() {
        let mut c = canvas(10, 4);
        c.line(-5, 0, 3, 0, 1);
        let drawn: Vec<usize> = (0..c.width).filter(|&x| c.dot_style(x as i64, 0) != 0).collect();
        assert_eq!(drawn, vec![0, 1, 2, 3]);
    }

    #[test]
    fn line_of_a_single_point() {
        let mut c = canvas(4, 4);
        c.line(2, 2, 2, 2, 3);
        assert_eq!(c.dot_style(2, 2), 3);
        let count = (0..c.height)
            .flat_map(|y| (0..c.width).map(move |x| (x, y)))
            .filter(|(x, y)| c.dot_style(*x as i64, *y as i64) != 0)
            .count();
        assert_eq!(count, 1);
    }

    #[test]
    fn blit_land_paints_empty_dots() {
        let mut c = canvas(4, 4);
        let mut mask = vec![0u8; c.width * c.height];
        mask[0] = 1;
        mask[5] = 1;
        c.blit_land(&mask).unwrap();
        assert_eq!(c.dot_style(0, 0), 1);
        assert_eq!(c.dot_style(1, 1), 1);
        assert_eq!(c.dot_style(2, 0), 0);
    }

    #[test]
    fn blit_land_never_lowers_an_existing_style() {
        let mut c = canvas(4, 4);
        c.set(0, 0, 5).unwrap();
        let mut mask = vec![0u8; c.width * c.height];
        mask[0] = 1;
        mask[1] = 1;
        c.blit_land(&mask).unwrap();
        assert_eq!(c.dot_style(0, 0), 5);
        assert_eq!(c.dot_style(1, 0), 1);
        assert_eq!(c.cell_style(0, 0), 5);
    }

    #[test]
    fn blit_land_with_wrong_length_is_rejected() {
        for length in [0, 1, 15, 17] {
            let mut c = canvas(4, 4);
            assert!(c.blit_land(&vec![0u8; length]).is_err());
        }
    }

    #[test]
    fn cell_char_of_an_empty_cell() {
        let c = canvas(2, 4);
        assert_eq!(c.cell_char(0, 0), char::from_u32(0x2800).unwrap());
    }

    #[test]
    #[should_panic]
    fn cell_outside_the_canvas_panics() {
        let c = canvas(2, 4);
        let _ = c.cell_char(1, 0);
    }

    #[test]
    #[should_panic]
    fn cell_style_outside_the_canvas_panics() {
        let c = canvas(2, 4);
        let _ = c.cell_style(0, 1);
    }

    #[test]
    fn rows_shape() {
        let c = canvas(8, 12);
        let rows = c.rows();
        assert_eq!(rows.len(), c.height / 4);
        assert!(rows.iter().all(|r| r.chars().count() == c.width / 2));
    }

    #[test]
    fn cell_styles_shape() {
        let c = canvas(8, 12);
        let styles = c.cell_styles();
        assert_eq!(styles.len(), c.height / 4);
        assert!(styles.iter().all(|r| r.len() == c.width / 2));
    }

    #[test]
    fn rows_and_cell_styles_agree() {
        let mut c = canvas(6, 8);
        c.set(0, 0, 3).unwrap();
        c.line(4, 5, 6, 6, 6);
        let styles = c.cell_styles();
        let rows = c.rows();
        for (cy, row) in rows.iter().enumerate() {
            for (cx, ch) in row.chars().enumerate() {
                assert_eq!(styles[cy][cx], c.cell_style(cx, cy));
                assert_eq!(ch == char::from_u32(0x2800).unwrap(), styles[cy][cx] == 0);
            }
        }
    }

    #[test]
    fn clear_erases_everything() {
        let mut c = canvas(4, 4);
        c.set(0, 0, 3).unwrap();
        c.clear();
        assert_eq!(c.rows(), vec![char::from_u32(0x2800).unwrap().to_string().repeat(2)]);
        assert_eq!(c.cell_styles(), vec![vec![0, 0]]);
    }

    #[test]
    fn cache_follows_the_dots() {
        let mut c = canvas(4, 4);
        let empty = char::from_u32(0x2800).unwrap().to_string().repeat(2);
        assert_eq!(c.rows(), vec![empty]);
        c.set(0, 0, 2).unwrap();
        let expected = format!("{}{}", char::from_u32(0x2801).unwrap(), char::from_u32(0x2800).unwrap());
        assert_eq!(c.rows(), vec![expected]);
        assert_eq!(c.cell_styles(), vec![vec![2, 0]]);
    }

    #[test]
    fn rows_returns_a_fresh_value() {
        let mut c = canvas(4, 4);
        c.set(0, 0, 2).unwrap();
        let mut rows = c.rows();
        rows[0] = "broken".to_owned();
        rows.push("extra".to_owned());
        let expected = format!("{}{}", char::from_u32(0x2801).unwrap(), char::from_u32(0x2800).unwrap());
        assert_eq!(c.rows(), vec![expected]);
        assert_eq!(c.rows().len(), 1);
    }

    #[test]
    fn cell_styles_returns_a_fresh_value() {
        let mut c = canvas(4, 4);
        c.set(0, 0, 2).unwrap();
        let mut styles = c.cell_styles();
        styles[0][0] = 99;
        styles.push(vec![1, 2]);
        assert_eq!(c.cell_styles(), vec![vec![2, 0]]);
        assert_eq!(c.cell_styles().len(), 1);
    }

    #[test]
    fn fast_paths_match_the_reference_implementation() {
        let mut rng = Rng::new(20261021);
        let mut c = canvas(37, 21);
        for _ in 0..2000 {
            let x = rng.below(c.width as u64) as i64;
            let y = rng.below(c.height as u64) as i64;
            let style = rng.below(8) as u8;
            c.set(x, y, style).unwrap();
        }
        assert_eq!(c.rows_braille(), reference_rows(&c));
        assert_eq!(c.cell_styles(), reference_styles(&c));
    }

    #[test]
    fn fast_paths_match_the_reference_with_land() {
        let mut rng = Rng::new(7);
        let mut c = canvas(20, 12);
        let mask: Vec<u8> = (0..c.width * c.height)
            .map(|_| rng.below(2) as u8)
            .collect();
        c.blit_land(&mask).unwrap();
        for _ in 0..200 {
            let x = rng.below(c.width as u64) as i64;
            let y = rng.below(c.height as u64) as i64;
            let style = rng.below(8) as u8 + 1;
            c.set(x, y, style).unwrap();
        }
        assert_eq!(c.rows_braille(), reference_rows(&c));
        assert_eq!(c.cell_styles(), reference_styles(&c));
    }

    #[test]
    fn cell_styles_match_a_naive_per_cell_reference() {
        let mut rng = Rng::new(31337);
        let mut c = canvas(24, 16);
        for _ in 0..300 {
            let x = rng.below(c.width as u64) as i64;
            let y = rng.below(c.height as u64) as i64;
            c.set(x, y, rng.below(8) as u8 + 1).unwrap();
        }
        let styles = c.cell_styles();
        let distinct: std::collections::HashSet<u8> =
            styles.iter().flatten().copied().collect();
        assert!(distinct.len() >= 4);
        assert_eq!(styles, reference_styles(&c));
    }

    #[test]
    fn large_canvas_is_consistent() {
        let mut c = canvas(400, 240);
        c.line(0, 0, 399, 239, 6);
        let mut mask = vec![0u8; c.width * c.height];
        for i in (0..mask.len()).step_by(7) {
            mask[i] = 1;
        }
        c.blit_land(&mask).unwrap();
        let styles = c.cell_styles();
        assert_eq!(styles.len(), 60);
        assert!(styles.iter().all(|row| row.len() == 200));
        assert!(c.rows()[0].chars().next().unwrap() as u32 & BITS[0][0] as u32 != 0);
    }

    #[test]
    fn high_style_values_are_kept() {
        let mut c = canvas(4, 4);
        c.set(0, 0, 200).unwrap();
        c.set(2, 2, 7).unwrap();
        assert_eq!(c.cell_style(0, 0), 200);
        assert_eq!(c.cell_style(1, 0), 7);
        assert_eq!(c.cell_styles(), vec![vec![200, 7]]);
    }

    #[test]
    fn clear_resets_the_styles() {
        let mut c = canvas(4, 4);
        c.set(0, 0, 200).unwrap();
        c.clear();
        c.set(1, 1, 3).unwrap();
        assert_eq!(c.cell_styles(), vec![vec![3, 0]]);
    }

    #[test]
    fn land_under_a_bright_dot() {
        let mut c = canvas(4, 4);
        c.set(0, 0, 6).unwrap();
        let mut mask = vec![0u8; c.width * c.height];
        mask[0] = 1;
        c.blit_land(&mask).unwrap();
        assert_eq!(c.dot_style(0, 0), 6);
        assert_eq!(c.cell_style(0, 0), 6);
    }

    #[test]
    fn random_operations_match_a_model() {
        let mut rng = Rng::new(4242);
        for _ in 0..30 {
            let mut c = canvas(rng.below(19) as usize + 1, rng.below(19) as usize + 1);
            let mut model: std::collections::HashMap<(usize, usize), u8> =
                std::collections::HashMap::new();
            for _ in 0..40 {
                match rng.below(100) {
                    x if x < 45 => {
                        let px = rng.below((c.width + 6) as u64) as i64 - 3;
                        let py = rng.below((c.height + 6) as u64) as i64 - 3;
                        let style = rng.below(9) as u8;
                        c.set(px, py, style).unwrap();
                        put(&c, &mut model, px, py, style);
                    }
                    x if x < 75 => {
                        let x0 = rng.below((c.width + 6) as u64) as i64 - 3;
                        let y0 = rng.below((c.height + 6) as u64) as i64 - 3;
                        let x1 = rng.below((c.width + 6) as u64) as i64 - 3;
                        let y1 = rng.below((c.height + 6) as u64) as i64 - 3;
                        let style = rng.below(8) as u8 + 1;
                        c.line(x0, y0, x1, y1, style);
                        for (px, py) in bresenham(x0, y0, x1, y1) {
                            put(&c, &mut model, px, py, style);
                        }
                    }
                    x if x < 92 => {
                        let mask: Vec<u8> = (0..c.width * c.height)
                            .map(|_| rng.below(2) as u8)
                            .collect();
                        c.blit_land(&mask).unwrap();
                        for (index, value) in mask.iter().enumerate() {
                            if *value != 0 {
                                let x = (index % c.width) as i64;
                                let y = (index / c.width) as i64;
                                put(&c, &mut model, x, y, 1);
                            }
                        }
                    }
                    _ => {
                        c.clear();
                        model.clear();
                    }
                }
                assert_eq!(c.rows_braille(), reference_rows(&c));
                assert_eq!(c.cell_styles(), reference_styles(&c));
            }
        }
    }

    #[test]
    fn ascii_mode_renders_one_glyph_per_cell() {
        let mut c = Canvas::new_ascii(4, 4).unwrap();
        c.set(0, 0, 1).unwrap();
        c.set(2, 0, 6).unwrap();
        assert_eq!(c.rows(), vec!["#+".to_owned()]);
        assert_eq!(c.rows_braille().len(), 1);
    }
}
