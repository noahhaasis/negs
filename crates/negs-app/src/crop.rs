//! A presentation crop, like the border: changing one never re-renders. The
//! rectangle is a fraction of the unrotated photograph, origin top left, so
//! it turns with the photograph. Straightening turns the photograph by
//! `angle` degrees (clockwise as shown) about its centre, and the rectangle
//! is then in that turned frame. Export and Save Preview crop with
//! `spektrafilm-io::crop`, which this module calls for the pixel rounding.
//! Mirrors `Crop.swift` in the macOS app.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub const MAX_ANGLE: f64 = spektrafilm_io::crop::MAX_ANGLE;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Size {
    pub width: f64,
    pub height: f64,
}

impl Size {
    pub const ZERO: Size = Size { width: 0.0, height: 0.0 };
    pub fn new(width: f64, height: f64) -> Self {
        Self { width, height }
    }
    pub fn swapped(self) -> Self {
        Self { width: self.height, height: self.width }
    }
    pub fn is_zero(self) -> bool {
        self.width == 0.0 && self.height == 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const UNIT: Rect = Rect { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };
    pub const fn new(x: f64, y: f64, width: f64, height: f64) -> Self {
        Self { x, y, width, height }
    }
    pub fn of_size(size: Size) -> Self {
        Self::new(0.0, 0.0, size.width, size.height)
    }
    pub fn max_x(&self) -> f64 {
        self.x + self.width
    }
    pub fn max_y(&self) -> f64 {
        self.y + self.height
    }
    pub fn mid_x(&self) -> f64 {
        self.x + self.width / 2.0
    }
    pub fn mid_y(&self) -> f64 {
        self.y + self.height / 2.0
    }
    pub fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }
    pub fn inset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width - 2.0 * dx, self.height - 2.0 * dy)
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.max_x() && p.y >= self.y && p.y < self.max_y()
    }
    pub fn intersection(&self, other: &Rect) -> Rect {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.max_x().min(other.max_x());
        let y1 = self.max_y().min(other.max_y());
        Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
    }
    #[cfg(test)]
    pub fn offset(&self, dx: f64, dy: f64) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.width, self.height)
    }
}

/// `[[x, y], [width, height]]`, as the macOS app's session file writes a CGRect.
impl Serialize for Rect {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        [[self.x, self.y], [self.width, self.height]].serialize(s)
    }
}
impl<'de> Deserialize<'de> for Rect {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let [[x, y], [width, height]] = <[[f64; 2]; 2]>::deserialize(d)?;
        Ok(Rect { x, y, width, height })
    }
}
impl Serialize for Size {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        [self.width, self.height].serialize(s)
    }
}
impl<'de> Deserialize<'de> for Size {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let [width, height] = <[f64; 2]>::deserialize(d)?;
        Ok(Size { width, height })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CropAspect {
    #[default]
    #[serde(rename = "original")]
    Original,
    #[serde(rename = "freeform")]
    Freeform,
    #[serde(rename = "square")]
    Square,
    #[serde(rename = "16:9")]
    SixteenNine,
    #[serde(rename = "3:2")]
    ThreeTwo,
    #[serde(rename = "4:3")]
    FourThree,
    #[serde(rename = "5:4")]
    FiveFour,
    #[serde(rename = "7:5")]
    SevenFive,
    #[serde(rename = "custom")]
    Custom,
}

impl CropAspect {
    pub const ALL: [CropAspect; 9] = [
        Self::Original,
        Self::Freeform,
        Self::Square,
        Self::SixteenNine,
        Self::ThreeTwo,
        Self::FourThree,
        Self::FiveFour,
        Self::SevenFive,
        Self::Custom,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Original => "Original",
            Self::Freeform => "Freeform",
            Self::Square => "Square",
            Self::SixteenNine => "16:9",
            Self::ThreeTwo => "3:2",
            Self::FourThree => "4:3",
            Self::FiveFour => "5:4",
            Self::SevenFive => "7:5",
            Self::Custom => "Custom",
        }
    }

    /// The film or print format with that shape.
    pub fn format(self) -> Option<&'static str> {
        match self {
            Self::Square => Some("6×6"),
            Self::ThreeTwo => Some("35mm"),
            Self::FourThree => Some("645"),
            Self::FiveFour => Some("4×5"),
            Self::SevenFive => Some("5×7"),
            _ => None,
        }
    }

    /// The long side over the short side, for a photograph shown at `photo`.
    pub fn ratio(self, photo: Size) -> Option<f64> {
        match self {
            Self::Freeform | Self::Custom => None,
            Self::Original => (photo.width > 0.0 && photo.height > 0.0)
                .then(|| photo.width.max(photo.height) / photo.width.min(photo.height)),
            Self::Square => Some(1.0),
            Self::SixteenNine => Some(16.0 / 9.0),
            Self::ThreeTwo => Some(1.5),
            Self::FourThree => Some(4.0 / 3.0),
            Self::FiveFour => Some(1.25),
            Self::SevenFive => Some(1.4),
        }
    }

    /// Whether the ratio has a landscape and a portrait orientation.
    pub fn turns(self) -> bool {
        self != Self::Freeform && self != Self::Square
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CropSettings {
    pub rect: Rect,
    /// The aspect ratio the rectangle was drawn with, offered again next time.
    pub aspect: CropAspect,
    /// The custom ratio, width by height as shown.
    pub custom: Size,
    pub angle: f64,
}

impl Default for CropSettings {
    fn default() -> Self {
        Self { rect: Rect::UNIT, aspect: CropAspect::Original, custom: Size::new(5.0, 4.0), angle: 0.0 }
    }
}

impl CropSettings {
    pub fn cropped(&self) -> bool {
        self.rect != Rect::UNIT || self.angle != 0.0
    }

    pub fn engine(&self) -> spektrafilm_io::crop::Crop {
        spektrafilm_io::crop::Crop { x: self.rect.x, y: self.rect.y, width: self.rect.width, height: self.rect.height, angle: self.angle }
    }

    /// The pixel rectangle in a `size` photograph, rounded like the
    /// exporter: edges round to the nearest pixel, and at least one pixel
    /// remains. A straightened crop keeps its origin and rounds its sides.
    pub fn pixels(&self, size: Size) -> Rect {
        if !self.cropped() {
            return Rect::of_size(size);
        }
        let (w, h) = (size.width.round() as u32, size.height.round() as u32);
        if w == 0 || h == 0 {
            return Rect::of_size(size);
        }
        let crop = self.engine();
        if self.angle != 0.0 {
            let (sw, sh) = crop.straightened_size(w, h);
            return Rect::new(self.rect.x * w as f64, self.rect.y * h as f64, sw as f64, sh as f64);
        }
        let (x, y, pw, ph) = crop.pixels(w, h);
        Rect::new(x as f64, y as f64, pw as f64, ph as f64)
    }

    /// The cropped photograph's size, before rotation.
    pub fn size_of(&self, size: Size) -> Size {
        if size.is_zero() { Size::ZERO } else { self.pixels(size).size() }
    }

    /// The rectangle as the photograph is shown: mirrored left to right if
    /// `flip`, then after `rotation` clockwise quarter turns, like
    /// `ImageBuf::flipped_rotated_cw`.
    pub fn shown(rect: Rect, rotation: i32, flip: bool) -> Rect {
        let mut r = if flip { Self::mirrored(rect) } else { rect };
        for _ in 0..rotation.rem_euclid(4) {
            r = Rect::new(1.0 - r.y - r.height, r.x, r.height, r.width);
        }
        r
    }

    /// The inverse of `shown`.
    pub fn unrotated(rect: Rect, rotation: i32, flip: bool) -> Rect {
        let mut r = rect;
        for _ in 0..rotation.rem_euclid(4) {
            r = Rect::new(r.y, 1.0 - r.x - r.width, r.height, r.width);
        }
        if flip { Self::mirrored(r) } else { r }
    }

    /// A fraction of the photograph mirrored left to right.
    pub fn mirrored(rect: Rect) -> Rect {
        Rect::new(1.0 - rect.max_x(), rect.y, rect.width, rect.height)
    }
}

/// How the cropped photograph is shown (`io.flip`, `io.rotate_cw`): mirrored
/// left to right if `flip`, then turned `turns` quarter turns clockwise. A
/// mirror top to bottom is a flip and a half turn, so one Flip covers both
/// (`Orientation` in `Crop.swift`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orientation {
    pub turns: i32,
    pub flip: bool,
}

impl Orientation {
    pub fn new(turns: i32, flip: bool) -> Self {
        Self { turns: turns.rem_euclid(4), flip }
    }

    /// Mirrored left to right as shown: a flip conjugates the turns, so a
    /// quarter turn becomes three.
    pub fn flipped_as_shown(self) -> Self {
        Self::new(4 - self.turns, !self.flip)
    }

    #[allow(dead_code)]
    /// Where a point at `fraction` of the cropped photograph (unmirrored,
    /// unturned, from its top left) is shown, as a fraction of the shown photograph.
    pub fn shown(self, fraction: Point) -> Point {
        let mut p = if self.flip { Point { x: 1.0 - fraction.x, y: fraction.y } } else { fraction };
        for _ in 0..self.turns {
            p = Point { x: 1.0 - p.y, y: p.x };
        }
        p
    }

    #[allow(dead_code)]
    /// The inverse of `shown`.
    pub fn unshown(self, fraction: Point) -> Point {
        let mut p = fraction;
        for _ in 0..self.turns {
            p = Point { x: p.y, y: 1.0 - p.x };
        }
        if self.flip { Point { x: 1.0 - p.x, y: p.y } } else { p }
    }
}

/// A point at `shown` (fractions of the photograph as the canvas shows it
/// through `crop`) back to a fraction of the whole, uncropped photograph:
/// through the crop, its straightening (turned back about the photograph's
/// centre, as the canvas's shader samples it), the turns and the flip.
/// `turned` is the whole photograph's size as shown, after the turns. None
/// outside the photograph.
pub fn unshown_point(orientation: Orientation, crop: &CropSettings, turned: Size, shown: [f64; 2]) -> Option<Point> {
    if !(0.0..=1.0).contains(&shown[0]) || !(0.0..=1.0).contains(&shown[1]) || turned.width <= 0.0 || turned.height <= 0.0 {
        return None;
    }
    let p = unshown_anywhere(orientation, crop, turned, shown);
    ((0.0..=1.0).contains(&p.x) && (0.0..=1.0).contains(&p.y)).then_some(p)
}

/// `unshown_point` also beyond the photograph's edges, where a brush stroke
/// may run. `turned` isn't empty.
pub fn unshown_anywhere(orientation: Orientation, crop: &CropSettings, turned: Size, shown: [f64; 2]) -> Point {
    let (x0, y0, x1, y1) = shown_crop(orientation, crop);
    // In the turned photograph's pixels, about its centre.
    let (cx, cy) = (turned.width / 2.0, turned.height / 2.0);
    let (dx, dy) = ((x0 + shown[0] * (x1 - x0)) * turned.width - cx, (y0 + shown[1] * (y1 - y0)) * turned.height - cy);
    let (s, k) = shown_angle(orientation, crop).to_radians().sin_cos();
    orientation.unshown(Point { x: (cx + dx * k + dy * s) / turned.width, y: (cy - dx * s + dy * k) / turned.height })
}

/// The inverse of `unshown_anywhere`: where a point of the whole photograph
/// is shown, as fractions of the photograph as the canvas shows it.
pub fn shown_point(orientation: Orientation, crop: &CropSettings, turned: Size, point: Point) -> [f64; 2] {
    let (x0, y0, x1, y1) = shown_crop(orientation, crop);
    let (cx, cy) = (turned.width / 2.0, turned.height / 2.0);
    let g = orientation.shown(point);
    let (dx, dy) = (g.x * turned.width - cx, g.y * turned.height - cy);
    let (s, k) = shown_angle(orientation, crop).to_radians().sin_cos();
    let (x, y) = ((cx + dx * k - dy * s) / turned.width, (cy + dx * s + dy * k) / turned.height);
    [(x - x0) / (x1 - x0).max(f64::MIN_POSITIVE), (y - y0) / (y1 - y0).max(f64::MIN_POSITIVE)]
}

/// The crop's corners in the turned photograph: left, top, right, bottom.
fn shown_crop(orientation: Orientation, crop: &CropSettings) -> (f64, f64, f64, f64) {
    let r = crop.rect;
    let (a, b) = (orientation.shown(Point { x: r.x, y: r.y }), orientation.shown(Point { x: r.x + r.width, y: r.y + r.height }));
    (a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
}

/// Straightened in the unflipped photograph: the other way round as shown.
fn shown_angle(orientation: Orientation, crop: &CropSettings) -> f64 {
    if orientation.flip { -crop.angle } else { crop.angle }
}

/// An edge or corner: -1 is the left or top edge, 1 the right or bottom,
/// 0 neither. Both zero moves the rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Handle {
    pub x: i32,
    pub y: i32,
}

impl Handle {
    pub const MOVE: Handle = Handle { x: 0, y: 0 };
}

fn clamp(value: f64, low: f64, high: f64) -> f64 {
    value.max(low).min(low.max(high))
}

/// The largest `ratio` (width over height) rectangle in `bounds`, centred
/// on `center` as far as it fits.
pub fn fit(ratio: f64, center: Point, bounds: Rect) -> Rect {
    let width = bounds.width.min(bounds.height * ratio);
    let height = width / ratio;
    Rect::new(
        clamp(center.x - width / 2.0, bounds.x, bounds.max_x() - width),
        clamp(center.y - height / 2.0, bounds.y, bounds.max_y() - height),
        width,
        height,
    )
}

pub fn move_rect(rect: Rect, dx: f64, dy: f64, bounds: Rect) -> Rect {
    Rect::new(
        clamp(rect.x + dx, bounds.x, bounds.max_x() - rect.width),
        clamp(rect.y + dy, bounds.y, bounds.max_y() - rect.height),
        rect.width,
        rect.height,
    )
}

/// Drags `handle` of `rect` to `point`. The opposite edges stay put; with a
/// `ratio`, an edge drag grows the other side about its centre, and a corner
/// follows whichever side the pointer pulls further.
pub fn resize(rect: Rect, handle: Handle, point: Point, ratio: Option<f64>, bounds: Rect, minimum: f64) -> Rect {
    let p = Point { x: clamp(point.x, bounds.x, bounds.max_x()), y: clamp(point.y, bounds.y, bounds.max_y()) };
    let anchor = Point {
        x: if handle.x < 0 { rect.max_x() } else { rect.x },
        y: if handle.y < 0 { rect.max_y() } else { rect.y },
    };
    let room = Size::new(
        if handle.x > 0 { bounds.max_x() - anchor.x } else if handle.x < 0 { anchor.x - bounds.x } else { bounds.width },
        if handle.y > 0 { bounds.max_y() - anchor.y } else if handle.y < 0 { anchor.y - bounds.y } else { bounds.height },
    );
    let pulled = Size::new(
        (handle.x as f64 * (p.x - anchor.x)).max(0.0),
        (handle.y as f64 * (p.y - anchor.y)).max(0.0),
    );
    let mut size = rect.size();
    if let Some(ratio) = ratio {
        let mut width = if handle.x != 0 { pulled.width } else { 0.0 };
        if handle.y != 0 {
            width = width.max(pulled.height * ratio);
        }
        let smallest = minimum.max(minimum * ratio);
        width = width.max(smallest).min(room.width.min(room.height * ratio));
        size = Size::new(width, width / ratio);
    } else {
        if handle.x != 0 {
            size.width = pulled.width.max(minimum.min(room.width)).min(room.width);
        }
        if handle.y != 0 {
            size.height = pulled.height.max(minimum.min(room.height)).min(room.height);
        }
    }
    let origin = |side: i32, anchor: f64, length: f64, mid: f64, low: f64, high: f64| {
        if side > 0 {
            anchor
        } else if side < 0 {
            anchor - length
        } else {
            clamp(mid - length / 2.0, low, high - length)
        }
    };
    Rect::new(
        origin(handle.x, anchor.x, size.width, rect.mid_x(), bounds.x, bounds.max_x()),
        origin(handle.y, anchor.y, size.height, rect.mid_y(), bounds.y, bounds.max_y()),
        size.width,
        size.height,
    )
}

/// The handle under `point`, for a crop drawn at `frame` (both in view pixels).
/// `scale` is the view's pixels per DIP, so the reach feels the same at any DPI.
pub fn handle_at(point: Point, frame: Rect, scale: f64) -> Option<Handle> {
    let reach = (18.0 * scale).min(frame.width / 3.0).min(frame.height / 3.0);
    let edge = 8.0 * scale;
    let side = |value: f64, low: f64, high: f64, tolerance: f64| {
        if (value - low).abs() <= tolerance {
            Some(-1)
        } else if (value - high).abs() <= tolerance {
            Some(1)
        } else {
            None
        }
    };
    let outer = frame.inset(-edge, -edge);
    if !(point.x >= outer.x && point.x <= outer.max_x() && point.y >= outer.y && point.y <= outer.max_y()) {
        return None;
    }
    if let (Some(x), Some(y)) = (side(point.x, frame.x, frame.max_x(), reach), side(point.y, frame.y, frame.max_y(), reach)) {
        return Some(Handle { x, y });
    }
    if let Some(x) = side(point.x, frame.x, frame.max_x(), edge) {
        return Some(Handle { x, y: 0 });
    }
    if let Some(y) = side(point.y, frame.y, frame.max_y(), edge) {
        return Some(Handle { x: 0, y });
    }
    Some(Handle::MOVE)
}

/// `point` turned `degrees` clockwise (y down) about `center`.
pub fn turn(point: Point, degrees: f64, center: Point) -> Point {
    let (sin, cos) = (degrees * std::f64::consts::PI / 180.0).sin_cos();
    let (dx, dy) = (point.x - center.x, point.y - center.y);
    Point { x: center.x + dx * cos - dy * sin, y: center.y + dx * sin + dy * cos }
}

/// The corners of a `photo` turned by `angle`, clockwise from top left.
pub fn corners(photo: Size, angle: f64) -> [Point; 4] {
    let center = Point { x: photo.width / 2.0, y: photo.height / 2.0 };
    [
        Point { x: 0.0, y: 0.0 },
        Point { x: photo.width, y: 0.0 },
        Point { x: photo.width, y: photo.height },
        Point { x: 0.0, y: photo.height },
    ]
    .map(|p| turn(p, angle, center))
}

/// The turned photograph's bounding box.
pub fn bounds(photo: Size, angle: f64) -> Rect {
    let points = corners(photo, angle);
    let xs = points.map(|p| p.x);
    let ys = points.map(|p| p.y);
    let (x0, x1) = (xs.iter().cloned().fold(f64::INFINITY, f64::min), xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    let (y0, y1) = (ys.iter().cloned().fold(f64::INFINITY, f64::min), ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max));
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

/// Whether `rect` lies on the photograph turned by `angle`.
pub fn fits(rect: Rect, angle: f64, photo: Size) -> bool {
    let center = Point { x: photo.width / 2.0, y: photo.height / 2.0 };
    let tolerance = 1e-6 * photo.width.max(photo.height).max(1.0);
    [
        Point { x: rect.x, y: rect.y },
        Point { x: rect.max_x(), y: rect.y },
        Point { x: rect.max_x(), y: rect.max_y() },
        Point { x: rect.x, y: rect.max_y() },
    ]
    .iter()
    .all(|&corner| {
        let p = turn(corner, -angle, center);
        p.x >= -tolerance && p.y >= -tolerance && p.x <= photo.width + tolerance && p.y <= photo.height + tolerance
    })
}

/// The furthest step from `start` towards `target` that stays on the turned photograph.
pub fn constrain(start: Rect, target: Rect, angle: f64, photo: Size) -> Rect {
    if fits(target, angle, photo) {
        return target;
    }
    if !fits(start, angle, photo) {
        return start;
    }
    let lerp = |t: f64| {
        Rect::new(
            start.x + (target.x - start.x) * t,
            start.y + (target.y - start.y) * t,
            start.width + (target.width - start.width) * t,
            start.height + (target.height - start.height) * t,
        )
    };
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..24 {
        let mid = (low + high) / 2.0;
        if fits(lerp(mid), angle, photo) {
            low = mid;
        } else {
            high = mid;
        }
    }
    lerp(low)
}

/// `rect` shrunk about its centre, never grown, until it lies on the
/// photograph turned by `angle`. A centre off the turned photograph moves
/// towards its centre, as little as keeps nearly the largest size.
pub fn inscribe(rect: Rect, angle: f64, photo: Size) -> Rect {
    let center = Point { x: photo.width / 2.0, y: photo.height / 2.0 };
    let origin = Point::default();
    let half = [
        Point { x: -rect.width / 2.0, y: -rect.height / 2.0 },
        Point { x: rect.width / 2.0, y: -rect.height / 2.0 },
        Point { x: rect.width / 2.0, y: rect.height / 2.0 },
        Point { x: -rect.width / 2.0, y: rect.height / 2.0 },
    ]
    .map(|p| turn(p, -angle, origin));
    let scale = |middle: Point| -> Option<f64> {
        let q = turn(middle, -angle, center);
        if !(q.x >= 0.0 && q.y >= 0.0 && q.x <= photo.width && q.y <= photo.height) {
            return None;
        }
        let mut s: f64 = 1.0;
        for v in &half {
            if v.x > 0.0 {
                s = s.min((photo.width - q.x) / v.x);
            } else if v.x < 0.0 {
                s = s.min(q.x / -v.x);
            }
            if v.y > 0.0 {
                s = s.min((photo.height - q.y) / v.y);
            } else if v.y < 0.0 {
                s = s.min(q.y / -v.y);
            }
        }
        Some(s.max(0.0))
    };
    let candidates: Vec<(Point, f64)> = (0..=20)
        .map(|i| {
            let t = i as f64 / 20.0;
            let middle = Point { x: rect.mid_x() + (center.x - rect.mid_x()) * t, y: rect.mid_y() + (center.y - rect.mid_y()) * t };
            (middle, scale(middle).unwrap_or(0.0))
        })
        .collect();
    let best = candidates.iter().map(|c| c.1).fold(0.0, f64::max);
    let Some(&(middle, s)) = candidates.iter().find(|c| c.1 >= best * 0.98).filter(|_| best > 0.0) else {
        return rect;
    };
    let size = Size::new(rect.width * s, rect.height * s);
    Rect::new(middle.x - size.width / 2.0, middle.y - size.height / 2.0, size.width, size.height)
}

/// A ratio the user saved under a name (`Preferences::crop_ratios`), a
/// camera's film gate say. A photograph cropped with one keeps the numbers as
/// a custom ratio, and the name only to say which it was: editing or deleting
/// the saved ratio never changes the photograph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedRatio {
    pub name: String,
    pub width: f64,
    pub height: f64,
}

impl SavedRatio {
    pub const MAX_NAME: usize = 60;

    /// The same shape as `size`, lying or standing.
    pub fn fits(&self, size: Size) -> bool {
        let long = |w: f64, h: f64| w.max(h) / w.min(h);
        let (a, b) = (long(self.width, self.height), long(size.width, size.height));
        a.is_finite() && b.is_finite() && (a / b - 1.0).abs() < 1e-6
    }

    /// Why `name` can't name a ratio of `ratios` (other than the one at
    /// `except`, being edited), or None.
    pub fn problem(name: &str, ratios: &[SavedRatio], except: Option<usize>) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return Some("Enter a name.".into());
        }
        if name.chars().count() > Self::MAX_NAME {
            return Some(format!("Use at most {} characters.", Self::MAX_NAME));
        }
        let taken = |r: &SavedRatio| r.name.to_lowercase() == name.to_lowercase();
        ratios.iter().enumerate().any(|(i, r)| Some(i) != except && taken(r)).then(|| format!("There’s already a ratio named “{name}”."))
    }
}

/// The saved ratio a custom crop of `custom` called `name` shows as: the one
/// of that name if it still has that shape, else the first with the shape.
/// None once it was deleted or edited: the crop shows as Custom.
pub fn saved_ratio(ratios: &[SavedRatio], custom: Size, name: Option<&str>) -> Option<usize> {
    let named = ratios.iter().position(|r| Some(r.name.as_str()) == name && r.fits(custom));
    named.or_else(|| ratios.iter().position(|r| r.fits(custom)))
}

/// The angle that makes the line from `a` to `b`, drawn on the photograph
/// turned by `angle` (degrees clockwise, y down), level, or plumb when it's
/// nearer upright; None for a line shorter than `minimum`.
pub fn level_along(angle: f64, a: Point, b: Point, minimum: f64) -> Option<f64> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    if dx.hypot(dy) < minimum {
        return None;
    }
    // Its lean from the nearest of level and plumb, clockwise: within ±45°.
    let lean = (dy.atan2(dx).to_degrees() + 45.0).rem_euclid(90.0) - 45.0;
    Some((angle - lean).clamp(-MAX_ANGLE, MAX_ANGLE))
}

/// A flip mirrors the straightening: clockwise as shown is anticlockwise
/// on the unflipped photograph.
fn mirrored(angle: f64, flip: bool) -> f64 {
    if flip && angle != 0.0 { -angle } else { angle }
}

/// The crop being drawn. Nothing changes the edit until Done.
#[derive(Clone, Debug)]
pub struct CropSession {
    /// A fraction of the unrotated photograph, like `CropSettings::rect`.
    pub rect: Rect,
    pub aspect: CropAspect,
    /// The locked ratio is taller than wide (for presets; custom uses its sides).
    pub portrait: bool,
    pub custom: Size,
    /// The saved ratio `custom` came from, by name.
    pub ratio_name: Option<String>,
    /// Custom itself was chosen, or its numbers typed: it shows as Custom
    /// even when a saved ratio has the same shape.
    pub own_ratio: bool,
    /// Degrees clockwise as shown: `CropSettings::angle`, the other way
    /// round on a flipped photograph.
    pub angle: f64,
    /// The developed photograph as shown, in pixels, its rotation and flip.
    pub photo: Size,
    pub rotation: i32,
    pub flip: bool,
    /// A handle is being dragged; the thirds grid shows.
    pub adjusting: bool,
    /// The dial or slider is turning the photograph; a finer grid shows.
    pub straightening: bool,
    /// A ratio field has focus, so Return and Escape belong to it.
    pub typing: bool,
    /// The edit before cropping began; Cancel restores its rotation.
    pub start: crate::state::EditState,
    /// The crop when straightening began. The crop shrinks from it to stay on
    /// the turned photograph, and grows back as the angle returns.
    intended: Option<Rect>,
    /// The Straighten tool is chosen: a drag on the photograph draws a line
    /// to level it by. A Command-drag draws one without it.
    pub ruler: bool,
    /// The line being drawn, its ends in the shown photograph's pixels.
    pub ruled: Option<[Point; 2]>,
}

impl CropSession {
    pub fn new(start: crate::state::EditState, photo: Size, rotation: i32, flip: bool) -> Self {
        let settings = start.crop;
        let ratio_name = start.crop_name.clone();
        let shown = CropSettings::shown(settings.rect, rotation, flip);
        let portrait = shown.height * photo.height > shown.width * photo.width;
        let mut custom = settings.custom;
        if settings.aspect == CropAspect::Custom && (custom.height > custom.width) != portrait {
            custom = custom.swapped();
        }
        Self {
            rect: settings.rect,
            aspect: settings.aspect,
            portrait,
            custom,
            ratio_name,
            own_ratio: false,
            angle: mirrored(settings.angle, flip),
            photo,
            rotation,
            flip,
            adjusting: false,
            straightening: false,
            typing: false,
            start,
            intended: None,
            ruler: false,
            ruled: None,
        }
    }

    pub fn settings(&self) -> CropSettings {
        if self.angle != 0.0 {
            return CropSettings { rect: self.rect, aspect: self.aspect, custom: self.custom, angle: mirrored(self.angle, self.flip) };
        }
        let unit = self.rect.intersection(&Rect::UNIT);
        // Within a thousandth of the whole photograph is no crop.
        let whole = unit.x.abs() < 1e-3 && unit.y.abs() < 1e-3 && (unit.max_x() - 1.0).abs() < 1e-3 && (unit.max_y() - 1.0).abs() < 1e-3;
        CropSettings { rect: if whole { Rect::UNIT } else { unit }, aspect: self.aspect, custom: self.custom, angle: 0.0 }
    }

    /// Puts the crop into `state`, with the name of the saved ratio it uses.
    pub fn put(&self, state: &mut crate::state::EditState) {
        state.crop = self.settings();
        state.crop_name = self.ratio_name.clone().filter(|_| self.aspect == CropAspect::Custom);
    }

    /// The saved ratio being used, by its place in `ratios`; None for every
    /// other ratio, Custom too.
    pub fn saved(&self, ratios: &[SavedRatio]) -> Option<usize> {
        if self.aspect != CropAspect::Custom || self.own_ratio {
            return None;
        }
        saved_ratio(ratios, self.custom, self.ratio_name.as_deref())
    }

    /// Crops to a saved ratio, lying or standing as the crop is now.
    pub fn choose_saved(&mut self, ratio: &SavedRatio) {
        let portrait = self.orientation_portrait();
        let side = |v: f64| v.clamp(0.1, 1000.0);
        let size = Size::new(side(ratio.width), side(ratio.height));
        self.custom = if (size.height > size.width) != portrait { size.swapped() } else { size };
        self.portrait = portrait;
        self.aspect = CropAspect::Custom;
        self.ratio_name = Some(ratio.name.clone());
        self.own_ratio = false;
        self.refit();
    }

    pub fn modified(&self) -> bool {
        self.rect != Rect::UNIT || self.aspect != CropAspect::Original || self.angle != 0.0
    }

    pub fn orientation_portrait(&self) -> bool {
        if self.aspect == CropAspect::Custom { self.custom.height > self.custom.width } else { self.portrait }
    }

    /// Width over height of the locked ratio, as shown; None for freeform.
    pub fn ratio(&self) -> Option<f64> {
        if self.aspect == CropAspect::Custom {
            return (self.custom.width > 0.0 && self.custom.height > 0.0).then(|| self.custom.width / self.custom.height);
        }
        let ratio = self.aspect.ratio(self.photo)?;
        Some(if self.portrait { 1.0 / ratio } else { ratio })
    }

    /// The rectangle in pixels of the photograph as shown.
    pub fn shown(&self) -> Rect {
        let r = CropSettings::shown(self.rect, self.rotation, self.flip);
        Rect::new(r.x * self.photo.width, r.y * self.photo.height, r.width * self.photo.width, r.height * self.photo.height)
    }

    pub fn set_shown(&mut self, value: Rect) {
        if self.photo.width <= 0.0 || self.photo.height <= 0.0 {
            return;
        }
        let r = Rect::new(value.x / self.photo.width, value.y / self.photo.height, value.width / self.photo.width, value.height / self.photo.height);
        self.rect = CropSettings::unrotated(r, self.rotation, self.flip);
    }

    /// Where the rectangle can go: the turned photograph's bounding box.
    pub fn bounds(&self) -> Rect {
        bounds(self.photo, self.angle)
    }

    /// A newer render: a quarter turn swaps the locked ratio's orientation,
    /// as the rectangle turns with the photograph. A flip mirrors the
    /// rectangle and the straightening with it.
    pub fn update(&mut self, photo: Size, rotation: i32, flip: bool) {
        if (rotation - self.rotation) % 2 != 0 {
            self.portrait = !self.portrait;
            self.custom = self.custom.swapped();
        }
        if flip != self.flip {
            self.angle = mirrored(self.angle, true);
            self.intended = None;
        }
        self.photo = photo;
        self.rotation = rotation;
        self.flip = flip;
    }

    pub fn choose(&mut self, aspect: CropAspect) {
        // From a saved ratio or Custom, the next keeps its orientation.
        if self.aspect == CropAspect::Custom && self.custom.width != self.custom.height {
            self.portrait = self.custom.height > self.custom.width;
        }
        self.aspect = aspect;
        self.ratio_name = None;
        self.own_ratio = aspect == CropAspect::Custom;
        if aspect == CropAspect::Original {
            self.portrait = self.photo.height > self.photo.width;
        }
        self.refit();
    }

    pub fn orient(&mut self, portrait: bool) {
        if self.aspect == CropAspect::Custom {
            if (self.custom.height > self.custom.width) != portrait {
                self.custom = self.custom.swapped();
            }
        } else {
            self.portrait = portrait;
        }
        self.refit();
    }

    pub fn set_custom(&mut self, width: Option<f64>, height: Option<f64>) {
        if let Some(width) = width {
            self.custom.width = width.clamp(0.1, 1000.0);
        }
        if let Some(height) = height {
            self.custom.height = height.clamp(0.1, 1000.0);
        }
        self.ratio_name = None;
        self.own_ratio = true;
        self.refit();
    }

    pub fn reset(&mut self) {
        self.rect = Rect::UNIT;
        self.aspect = CropAspect::Original;
        self.ratio_name = None;
        self.own_ratio = false;
        self.angle = 0.0;
        self.portrait = self.photo.height > self.photo.width;
    }

    /// Any other way of turning the photograph puts the Straighten tool away.
    pub fn begin_straightening(&mut self) {
        self.put_away_ruler();
        if self.intended.is_none() {
            self.intended = Some(self.shown());
        }
        self.straightening = true;
    }

    /// What the canvas says while the Straighten tool waits for a line, as
    /// Prep's pickers say what to click.
    pub fn prompt(&self) -> Option<&'static str> {
        self.ruler.then_some("Drag along something that should be level or upright. Esc puts the tool away.")
    }

    /// Puts the Straighten tool away and drops a line half drawn; false when
    /// it wasn't out, as Escape then cancels the crop.
    pub fn put_away_ruler(&mut self) -> bool {
        let out = self.ruler || self.ruled.is_some();
        self.ruler = false;
        self.ruled = None;
        out
    }

    /// Turns the photograph, shrinking the crop as needed to stay on it.
    pub fn straighten(&mut self, degrees: f64) {
        let base = self.intended.unwrap_or_else(|| self.shown());
        self.angle = ((degrees * 10.0).round() / 10.0).clamp(-MAX_ANGLE, MAX_ANGLE);
        self.set_shown(inscribe(base, self.angle, self.photo));
    }

    pub fn end_straightening(&mut self) {
        self.intended = None;
        self.straightening = false;
    }

    /// Straightens by the line drawn with the Straighten tool and puts the
    /// tool away. Lines under `minimum` long change nothing.
    pub fn straighten_along(&mut self, [a, b]: [Point; 2], minimum: f64) {
        self.put_away_ruler();
        if let Some(angle) = level_along(self.angle, a, b, minimum) {
            self.straighten(angle);
        }
    }

    /// The largest rectangle with the locked ratio, around the current centre.
    fn refit(&mut self) {
        let Some(ratio) = self.ratio() else { return };
        let current = self.shown();
        let fitted = fit(ratio, Point { x: current.mid_x(), y: current.mid_y() }, Rect::of_size(self.photo));
        self.set_shown(inscribe(fitted, self.angle, self.photo));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::EditState;

    fn assert_rect(a: Rect, b: Rect, accuracy: f64) {
        for (x, y) in [(a.x, b.x), (a.y, b.y), (a.width, b.width), (a.height, b.height)] {
            assert!((x - y).abs() <= accuracy, "{a:?} ≠ {b:?}");
        }
    }

    /// The same values as `pixels_round_edges_and_keep_one_pixel` in `spektrafilm-io::crop`.
    #[test]
    fn pixels_round_like_the_exporter() {
        let crop = CropSettings { rect: Rect::new(0.1004, 0.0, 0.5, 1.0), ..Default::default() };
        assert_eq!(crop.pixels(Size::new(1000.0, 800.0)), Rect::new(100.0, 0.0, 500.0, 800.0));
        let sliver = CropSettings { rect: Rect::new(0.999, 0.0, 0.0001, 1.0), ..Default::default() };
        assert_eq!(sliver.pixels(Size::new(10.0, 10.0)), Rect::new(9.0, 0.0, 1.0, 10.0));
        assert_eq!(CropSettings::default().size_of(Size::new(96.0, 64.0)), Size::new(96.0, 64.0));
    }

    /// Clockwise like `ImageBuf::rotated_cw`: the top-left corner turns to the top right.
    #[test]
    fn rectangle_turns_with_the_photograph() {
        let top_left = Rect::new(0.0, 0.0, 0.5, 0.25);
        assert_rect(CropSettings::shown(top_left, 1, false), Rect::new(0.75, 0.0, 0.25, 0.5), 1e-9);
        assert_rect(CropSettings::shown(top_left, 2, false), Rect::new(0.5, 0.75, 0.5, 0.25), 1e-9);
        let any = Rect::new(0.1, 0.2, 0.3, 0.4);
        for rotation in 0..4 {
            assert_rect(CropSettings::unrotated(CropSettings::shown(any, rotation, false), rotation, false), any, 1e-9);
        }
        assert_rect(CropSettings::shown(any, 4, false), any, 1e-9);
        // Mirrored first, then turned, like `ImageBuf::flipped_rotated_cw`.
        assert_rect(CropSettings::shown(top_left, 0, true), Rect::new(0.5, 0.0, 0.5, 0.25), 1e-9);
        assert_rect(CropSettings::shown(top_left, 1, true), Rect::new(0.75, 0.5, 0.25, 0.5), 1e-9);
        for rotation in 0..4 {
            assert_rect(CropSettings::unrotated(CropSettings::shown(any, rotation, true), rotation, true), any, 1e-9);
        }
    }

    /// Flip mirrors as shown (`Orientation.flippedAsShown`): a turned
    /// photograph's turns are conjugated, so flipping twice is where it began.
    #[test]
    fn flipping_mirrors_the_photograph_as_shown() {
        for turns in 0..4 {
            for flip in [false, true] {
                let o = Orientation::new(turns, flip);
                let f = o.flipped_as_shown();
                assert_eq!(f.flipped_as_shown(), o);
                for p in [Point { x: 0.2, y: 0.7 }, Point { x: 0.9, y: 0.1 }] {
                    let (a, b) = (o.shown(p), f.shown(p));
                    assert!((a.x - (1.0 - b.x)).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9, "{o:?} {p:?}");
                    let back = o.unshown(a);
                    assert!((back.x - p.x).abs() < 1e-9 && (back.y - p.y).abs() < 1e-9);
                }
            }
        }
    }

    /// The straightening is kept in the unflipped photograph: the session
    /// shows it the other way round on a flipped one.
    #[test]
    fn a_flip_mirrors_the_straightening() {
        let mut start = EditState::default();
        start.crop.angle = 3.0;
        start.crop.rect = Rect::new(0.1, 0.1, 0.5, 0.5);
        let mut session = CropSession::new(start.clone(), Size::new(600.0, 400.0), 0, true);
        assert_eq!(session.angle, -3.0);
        assert_eq!(session.settings().angle, 3.0);
        session.update(Size::new(600.0, 400.0), 0, false);
        assert_eq!((session.angle, session.settings().angle), (3.0, 3.0));
        let shown = CropSession::new(start, Size::new(600.0, 400.0), 0, true).shown();
        assert_rect(shown, Rect::new(240.0, 40.0, 300.0, 200.0), 1e-9);
    }

    #[test]
    fn resize_keeps_the_ratio_and_stays_inside() {
        let bounds = Rect::of_size(Size::new(600.0, 400.0));
        let start = Rect::new(100.0, 100.0, 300.0, 200.0);
        let corner = resize(start, Handle { x: 1, y: 1 }, Point { x: 900.0, y: 900.0 }, Some(1.5), bounds, 10.0);
        assert_rect(corner, Rect::new(100.0, 100.0, 450.0, 300.0), 1e-9);
        let edge = resize(start, Handle { x: 1, y: 0 }, Point { x: 460.0, y: 0.0 }, Some(1.5), bounds, 10.0);
        assert_rect(edge, Rect::new(100.0, 80.0, 360.0, 240.0), 1e-9);
        let free = resize(start, Handle { x: -1, y: -1 }, Point { x: 395.0, y: -50.0 }, None, bounds, 20.0);
        assert_rect(free, Rect::new(380.0, 0.0, 20.0, 300.0), 1e-9);
        let moved = move_rect(start, 1000.0, -1000.0, bounds);
        assert_rect(moved, Rect::new(300.0, 0.0, 300.0, 200.0), 1e-9);
        assert_rect(fit(1.0, Point { x: 580.0, y: 200.0 }, bounds), Rect::new(200.0, 0.0, 400.0, 400.0), 1e-9);
    }

    #[test]
    fn handles_under_the_pointer() {
        let frame = Rect::new(100.0, 100.0, 300.0, 200.0);
        let at = |x, y| handle_at(Point { x, y }, frame, 1.0);
        assert_eq!(at(104.0, 96.0), Some(Handle { x: -1, y: -1 }));
        assert_eq!(at(398.0, 200.0), Some(Handle { x: 1, y: 0 }));
        assert_eq!(at(250.0, 302.0), Some(Handle { x: 0, y: 1 }));
        assert_eq!(at(250.0, 200.0), Some(Handle::MOVE));
        assert_eq!(at(20.0, 20.0), None);
    }

    #[test]
    fn session_locks_ratios_and_turns_them_with_the_photograph() {
        let mut session = CropSession::new(EditState::default(), Size::new(600.0, 400.0), 0, false);
        assert!(!session.modified());
        session.choose(CropAspect::Square);
        assert_rect(session.shown(), Rect::new(100.0, 0.0, 400.0, 400.0), 1e-9);
        session.choose(CropAspect::ThreeTwo);
        session.orient(true);
        assert_rect(session.shown(), Rect::new(166.666666, 0.0, 266.666666, 400.0), 1e-3);
        let rect = session.rect;
        session.update(Size::new(400.0, 600.0), 1, false);
        assert_eq!(session.rect, rect);
        assert!(!session.orientation_portrait());
        assert!((session.ratio().unwrap() - 1.5).abs() < 1e-9);
        session.choose(CropAspect::Custom);
        session.set_custom(Some(4.0), Some(5.0));
        assert!(session.orientation_portrait());
        assert!((session.shown().width / session.shown().height - 0.8).abs() < 1e-9);
        session.reset();
        assert_eq!(
            session.settings(),
            CropSettings { rect: Rect::UNIT, aspect: CropAspect::Original, custom: Size::new(4.0, 5.0), angle: 0.0 }
        );
        assert!(!session.modified());
    }

    #[test]
    fn original_is_the_default_aspect() {
        assert_eq!(CropSettings::default().aspect, CropAspect::Original);
        let session = CropSession::new(EditState::default(), Size::new(400.0, 600.0), 0, false);
        assert!((session.ratio().unwrap() - 2.0 / 3.0).abs() < 1e-9);
        let resized = resize(session.shown(), Handle { x: 1, y: 1 }, Point { x: 300.0, y: 100.0 }, session.ratio(), Rect::of_size(session.photo), 10.0);
        assert!((resized.width / resized.height - 2.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn straightening_shrinks_the_crop_onto_the_turned_photograph() {
        let photo = Size::new(600.0, 400.0);
        let mut session = CropSession::new(EditState::default(), photo, 0, false);
        session.begin_straightening();
        session.straighten(5.0);
        assert_eq!(session.angle, 5.0);
        let shown = session.shown();
        assert!(fits(shown, 5.0, photo));
        assert!((shown.width / shown.height - 1.5).abs() < 1e-6);
        assert!((shown.mid_x() - 300.0).abs() < 1e-6 && (shown.mid_y() - 200.0).abs() < 1e-6);
        assert!(shown.width < 600.0);
        let larger = shown.inset(-shown.width * 0.005, -shown.height * 0.005);
        assert!(!fits(larger, 5.0, photo));
        session.straighten(0.0);
        assert_rect(session.shown(), Rect::of_size(photo), 1e-6);
        session.straighten(-3.04);
        session.end_straightening();
        assert_eq!(session.angle, -3.0);
        assert_eq!(session.settings().angle, -3.0);
        assert!(session.settings().cropped());
        assert!(session.modified());
        session.straighten(99.0);
        assert_eq!(session.angle, 45.0);
    }

    #[test]
    fn constrain_stops_at_the_turned_edge() {
        let photo = Size::new(600.0, 400.0);
        let start = inscribe(Rect::new(250.0, 150.0, 100.0, 100.0), 10.0, photo);
        assert_eq!(start, Rect::new(250.0, 150.0, 100.0, 100.0));
        let far = start.offset(1000.0, 0.0);
        let stopped = constrain(start, far, 10.0, photo);
        assert!(fits(stopped, 10.0, photo));
        assert!(stopped.x > start.x);
        assert!(!fits(stopped.offset(1.0, 0.0), 10.0, photo));
        let b = bounds(photo, 10.0);
        assert!(b.y < 0.0 && b.max_x() > 600.0);
    }

    #[test]
    fn straightened_size_rounds_sides_like_the_exporter() {
        let crop = CropSettings { rect: Rect::new(0.2, 0.1, 0.5, 0.25), angle: -3.0, ..Default::default() };
        assert_eq!(crop.size_of(Size::new(1000.0, 800.0)), Size::new(500.0, 200.0));
    }

    fn ratio(name: &str, width: f64, height: f64) -> SavedRatio {
        SavedRatio { name: name.into(), width, height }
    }

    #[test]
    fn a_saved_ratio_crops_as_a_custom_one_and_keeps_its_name() {
        let ratios = [ratio("Hasselblad", 55.75, 55.5), ratio("RB67", 69.5, 56.0), ratio("RZ67", 56.0, 69.5)];
        let mut session = CropSession::new(EditState::default(), Size::new(600.0, 400.0), 0, false);
        session.choose_saved(&ratios[2]);
        // Lying, as the photograph is.
        assert_eq!((session.custom, session.saved(&ratios)), (Size::new(69.5, 56.0), Some(2)));
        assert!((session.shown().width / session.shown().height - 69.5 / 56.0).abs() < 1e-9);
        session.orient(true);
        assert_eq!((session.custom, session.saved(&ratios)), (Size::new(56.0, 69.5), Some(2)));
        let mut state = EditState::default();
        session.put(&mut state);
        assert_eq!((state.crop.aspect, state.crop_name.as_deref()), (CropAspect::Custom, Some("RZ67")));
        // Cropped again: the name tells it from the RB67.
        let again = CropSession::new(state.clone(), Size::new(600.0, 400.0), 0, false);
        assert_eq!(again.saved(&ratios), Some(2));
        // Another ratio leaves the name behind, and stays standing.
        session.choose(CropAspect::ThreeTwo);
        session.put(&mut state);
        assert!(session.portrait);
        assert_eq!((session.saved(&ratios), state.crop_name), (None, None));
    }

    #[test]
    fn an_edited_or_deleted_saved_ratio_leaves_the_crop_custom() {
        let gates = [ratio("RB67", 69.5, 56.0), ratio("RZ67", 69.5, 56.0)];
        let custom = Size::new(56.0, 69.5);
        assert_eq!(saved_ratio(&gates, custom, Some("RZ67")), Some(1));
        // Without its name, or that name gone: the first of the shape.
        assert_eq!(saved_ratio(&gates, custom, None), Some(0));
        assert_eq!(saved_ratio(&gates[..1], custom, Some("RZ67")), Some(0));
        // Edited: the photograph has the old numbers.
        assert_eq!(saved_ratio(&[ratio("RZ67", 70.0, 56.0)], custom, Some("RZ67")), None);
        assert_eq!(saved_ratio(&[], custom, Some("RZ67")), None);
        assert_eq!(saved_ratio(&[ratio("broken", 0.0, 0.0)], custom, Some("broken")), None);
    }

    #[test]
    fn custom_stays_custom_when_its_numbers_are_a_saved_ratios() {
        let gates = [ratio("RB67", 69.5, 56.0)];
        let mut session = CropSession::new(EditState::default(), Size::new(600.0, 400.0), 0, false);
        session.choose_saved(&gates[0]);
        session.choose(CropAspect::Custom);
        assert_eq!((session.custom, session.saved(&gates)), (Size::new(69.5, 56.0), None));
        session.choose_saved(&gates[0]);
        session.set_custom(Some(70.0), None);
        assert_eq!((session.saved(&gates), session.ratio_name), (None, None));
    }

    #[test]
    fn saved_ratios_need_names_of_their_own() {
        let gates = [ratio("RB67", 69.5, 56.0), ratio("XPan", 65.0, 24.0)];
        assert_eq!(SavedRatio::problem("M6", &gates, None), None);
        assert!(SavedRatio::problem("  ", &gates, None).is_some());
        assert!(SavedRatio::problem(" rb67 ", &gates, None).is_some());
        assert_eq!(SavedRatio::problem("RB67", &gates, Some(0)), None);
        assert!(SavedRatio::problem("RB67", &gates, Some(1)).is_some());
        assert!(SavedRatio::problem(&"x".repeat(61), &gates, None).is_some());
    }

    #[test]
    fn crop_edits_do_not_change_the_rendered_state() {
        let mut state = EditState::default();
        let rendered = state.rendered();
        state.crop = CropSettings { rect: Rect::new(0.0, 0.0, 0.5, 0.5), ..Default::default() };
        state.crop_name = Some("RB67".into());
        assert_eq!(state.rendered(), rendered);
    }

    #[test]
    fn settings_round_trip_the_mac_session_format() {
        let json = r#"{"rect":[[0.1,0.2],[0.5,0.25]],"aspect":"3:2","custom":[5,4],"angle":-3}"#;
        let crop: CropSettings = serde_json::from_str(json).unwrap();
        assert_eq!(crop.aspect, CropAspect::ThreeTwo);
        assert_eq!(crop.rect, Rect::new(0.1, 0.2, 0.5, 0.25));
        let again: CropSettings = serde_json::from_str(&serde_json::to_string(&crop).unwrap()).unwrap();
        assert_eq!(again, crop);
    }

    #[test]
    fn a_mark_is_shown_where_the_pointer_put_it() {
        let crop = CropSettings { rect: Rect::new(0.2, 0.1, 0.5, 0.6), angle: 7.0, ..Default::default() };
        let photo = Size::new(6000.0, 4000.0);
        for turns in 0..4 {
            for flip in [false, true] {
                let o = Orientation::new(turns, flip);
                let turned = if turns % 2 == 1 { Size::new(photo.height, photo.width) } else { photo };
                for shown in [[0.0, 0.0], [0.3, 0.8], [1.0, 0.5], [1.2, -0.1]] {
                    let p = unshown_anywhere(o, &crop, turned, shown);
                    let back = shown_point(o, &crop, turned, p);
                    assert!((back[0] - shown[0]).abs() < 1e-9 && (back[1] - shown[1]).abs() < 1e-9, "{turns} {flip} {shown:?} {back:?}");
                    if let Some(inside) = unshown_point(o, &crop, turned, shown) {
                        assert_eq!((inside.x, inside.y), (p.x, p.y));
                    }
                }
            }
        }
        // Uncropped and unturned, they're the same point.
        assert_eq!(shown_point(Orientation::new(0, false), &CropSettings::default(), photo, Point { x: 0.25, y: 0.75 }), [0.25, 0.75]);
    }

    #[test]
    fn a_ruled_line_comes_out_level_or_plumb() {
        let p = |x: f64, y: f64| Point { x, y };
        // A line dropping 5° to the right, on an unturned photograph: turn it back.
        let (s, c) = 5f64.to_radians().sin_cos();
        let angle = level_along(0.0, p(0.0, 0.0), p(100.0 * c, 100.0 * s), 10.0).unwrap();
        assert!((angle + 5.0).abs() < 1e-9, "{angle}");
        // Drawn either way, the same.
        assert!((level_along(0.0, p(100.0 * c, 100.0 * s), p(0.0, 0.0), 10.0).unwrap() - angle).abs() < 1e-9);
        // Nearer upright: made plumb. A post leaning 3° clockwise (its top to the right).
        let (s, c) = 3f64.to_radians().sin_cos();
        let angle = level_along(2.0, p(0.0, 100.0), p(100.0 * s, 100.0 - 100.0 * c), 10.0).unwrap();
        assert!((angle - (2.0 - 3.0)).abs() < 1e-9, "on top of the 2° turn: {angle}");
        // Short lines are a click.
        assert_eq!(level_along(0.0, p(0.0, 0.0), p(5.0, 1.0), 10.0), None);
        // The turn stays within Straighten's range.
        assert_eq!(level_along(40.0, p(0.0, 0.0), p(100.0, -50.0), 10.0), Some(MAX_ANGLE));
    }

    #[test]
    fn straightening_along_a_line_puts_the_tool_away() {
        let mut session = CropSession::new(EditState::default(), Size::new(300.0, 200.0), 0, false);
        session.ruler = true;
        session.straighten_along([Point { x: 0.0, y: 0.0 }, Point { x: 100.0, y: 10.0 }], 10.0);
        assert!(!session.ruler && session.ruled.is_none());
        assert!((session.angle + 5.7).abs() < 0.051, "{}", session.angle);
        assert!(fits(session.shown(), session.angle, session.photo), "the crop stays on the turned photograph");
    }
}
