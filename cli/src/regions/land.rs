//! What the ground of a drawn region is like, told beside it so a designer or an agent names it
//! by its land: how much of it is liquid, how high and how broken its ground lies, and how warm
//! and wet its air is.

use std::fmt;

use engine::core::ground::Air;
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::AreaDef;
use geo::{Area as _, Contains, Coord, LineString, Point, Polygon};

/// The ground of a region, as samples laid evenly over it find it.
pub struct Ground {
    square_km: f64,
    liquid: f64,
    /// The dry ground's heights at its tenth, half and ninetieth share from the lowest.
    heights: Option<[f64; 3]>,
    warmth: Option<f64>,
    rain: f64,
}

impl Ground {
    pub fn of(area: &AreaDef, air: Option<Air>, border: &[Pos<Meters>]) -> Ground {
        let ring: Vec<Coord<f64>> = border.iter().map(|at| Coord { x: at.x, y: at.y }).collect();
        let polygon = Polygon::new(LineString::new(ring), Vec::new());
        let (mut min, mut max): (Pos<Meters>, Pos<Meters>) =
            (Pos::new(f64::MAX, f64::MAX), Pos::new(f64::MIN, f64::MIN));
        for at in border {
            min = Pos::new(min.x.min(at.x), min.y.min(at.y));
            max = Pos::new(max.x.max(at.x), max.y.max(at.y));
        }
        let step = ((max.x - min.x).max(max.y - min.y) / SAMPLES_ACROSS).max(1.0);
        let spacing = Meters(step);
        let (mut wet, mut all) = (0usize, 0usize);
        let (mut heights, mut warmths, mut rain) = (Vec::new(), Vec::new(), 0.0);
        let mut y = min.y + step / 2.0;
        while y < max.y {
            let mut x = min.x + step / 2.0;
            while x < max.x {
                let at = Pos::new(x, y);
                if polygon.contains(&Point::new(x, y)) {
                    all += 1;
                    rain += area.rain.share_at(at, spacing);
                    let ground = area.heights.height_at_spacing(at, spacing).0;
                    let liquid = area.liquid.height_at_spacing(at, spacing).0;
                    if liquid - ground > WET {
                        wet += 1;
                    } else {
                        heights.push(ground);
                        if let Some(air) = &air {
                            let near_sea = area.warmth.warmth_at(at, spacing);
                            warmths.push(f64::from(air.warmth(near_sea, Meters(ground)).0));
                        }
                    }
                }
                x += step;
            }
            y += step;
        }
        heights.sort_by(f64::total_cmp);
        let share = |part: f64| heights[((heights.len() - 1) as f64 * part) as usize];
        Ground {
            square_km: polygon.unsigned_area() / 1e6,
            liquid: wet as f64 / all.max(1) as f64,
            heights: (!heights.is_empty()).then(|| [share(0.1), share(0.5), share(0.9)]),
            warmth: (!warmths.is_empty())
                .then(|| warmths.iter().sum::<f64>() / warmths.len() as f64),
            rain: rain / all.max(1) as f64,
        }
    }
}

impl fmt::Display for Ground {
    fn fmt(&self, out: &mut fmt::Formatter) -> fmt::Result {
        if self.square_km >= 1.0 {
            write!(out, "{:.1} km²", self.square_km)?;
        } else {
            write!(out, "{:.1} ha", self.square_km * 100.0)?;
        }
        write!(out, ", {:.0}% liquid", self.liquid * 100.0)?;
        if let Some([low, middle, high]) = self.heights {
            write!(
                out,
                ", ground {low:.0} / {middle:.0} / {high:.0} m, relief {:.0} m",
                high - low
            )?;
        }
        if let Some(warmth) = self.warmth {
            write!(out, ", {warmth:.1} °C")?;
        }
        write!(out, ", rain {:.2}", self.rain)
    }
}

/// How many samples are laid across a region's widest span.
const SAMPLES_ACROSS: f64 = 120.0;
/// How deep liquid must stand over the ground for a sample to count as liquid.
const WET: f64 = 0.05;
