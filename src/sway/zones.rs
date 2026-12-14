#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl From<swayipc::Rect> for Rect {
    fn from(rect: swayipc::Rect) -> Rect {
        Rect {
            x: rect.x,
            y: rect.y,
            width: rect.width,
            height: rect.height,
        }
    }
}

impl Rect {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        let (x, y) = (i64::from(x), i64::from(y));
        let (left, top) = (i64::from(self.x), i64::from(self.y));
        x >= left
            && y >= top
            && x < left + i64::from(self.width)
            && y < top + i64::from(self.height)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zone {
    pub name: &'static str,
    pub label: &'static str,
    pub across: u8,
    pub down: u8,
    pub wide: u8,
    pub tall: u8,
}

const fn zone_of(name: &'static str, label: &'static str, cells: [u8; 4]) -> Zone {
    Zone {
        name,
        label,
        across: cells[0],
        down: cells[1],
        wide: cells[2],
        tall: cells[3],
    }
}

pub const ZONES: [Zone; 14] = [
    zone_of("left", "Left half", [0, 0, 3, 6]),
    zone_of("right", "Right half", [3, 0, 3, 6]),
    zone_of("top", "Top half", [0, 0, 6, 3]),
    zone_of("bottom", "Bottom half", [0, 3, 6, 3]),
    zone_of("top-left", "Top left quarter", [0, 0, 3, 3]),
    zone_of("top-right", "Top right quarter", [3, 0, 3, 3]),
    zone_of("bottom-left", "Bottom left quarter", [0, 3, 3, 3]),
    zone_of("bottom-right", "Bottom right quarter", [3, 3, 3, 3]),
    zone_of("full", "Whole screen", [0, 0, 6, 6]),
    zone_of("left-third", "Left third", [0, 0, 2, 6]),
    zone_of("middle-third", "Middle third", [2, 0, 2, 6]),
    zone_of("right-third", "Right third", [4, 0, 2, 6]),
    zone_of("left-two-thirds", "Left two thirds", [0, 0, 4, 6]),
    zone_of("right-two-thirds", "Right two thirds", [2, 0, 4, 6]),
];

pub const GAP: i32 = 10;

const CELLS: i64 = 6;

fn span(start: i32, length: i32, from: u8, to: u8, gap: i32) -> (i32, i32) {
    let (from, to) = (i64::from(from), i64::from(to));
    let (start, length, half) = (i64::from(start), i64::from(length), i64::from(gap) / 2);
    let mut low = start + length * from / CELLS;
    let mut high = start + length * to / CELLS;
    if from != 0 {
        low += half;
    }
    if to != CELLS {
        high -= half;
    }
    let fit = |value: i64| value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
    (fit(low), fit(high - low))
}

pub fn zone(name: &str, screen: Rect, gap: i32) -> Option<Rect> {
    let zone = ZONES.iter().find(|zone| zone.name == name)?;
    let (x, width) = span(
        screen.x,
        screen.width,
        zone.across,
        zone.across + zone.wide,
        gap,
    );
    let (y, height) = span(
        screen.y,
        screen.height,
        zone.down,
        zone.down + zone.tall,
        gap,
    );
    Some(Rect {
        x,
        y,
        width,
        height,
    })
}
