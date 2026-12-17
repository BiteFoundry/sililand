pub mod cross_section;
pub mod png;
pub mod scope;
pub mod svg;

use std::str::FromStr;

/// The unit of a [`PageFit`] size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitUnit {
    Mm,
    Px,
}

/// Which way a [`PageFit`] page turns; `Auto` follows the drawing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Auto,
    Portrait,
    Landscape,
}

/// `export --fit`: the page a drawing is centred on, its aspect kept.
/// Presets (`a4`, `a3`, `letter`) turn with the drawing unless a
/// `:portrait` or `:landscape` is given; `WxH` sizes keep their order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageFit {
    pub width: f64,
    pub height: f64,
    pub unit: FitUnit,
    pub orientation: Orientation,
}

impl FromStr for PageFit {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let lower = s.to_ascii_lowercase();
        let (name, turn) = match lower.split_once(':') {
            Some((name, turn)) => (name, Some(turn)),
            None => (lower.as_str(), None),
        };
        let preset = match name {
            "a4" => Some((210.0, 297.0)),
            "a3" => Some((297.0, 420.0)),
            "letter" => Some((215.9, 279.4)),
            _ => None,
        };
        if let Some((width, height)) = preset {
            let orientation = match turn {
                None => Orientation::Auto,
                Some("portrait") => Orientation::Portrait,
                Some("landscape") => Orientation::Landscape,
                Some(_) => {
                    return Err(format!(
                        "expected {name}:portrait or {name}:landscape, got {s}"
                    ));
                }
            };
            let unit = FitUnit::Mm;
            return Ok(Self {
                width,
                height,
                unit,
                orientation,
            });
        }
        let bad = || {
            format!(
                "expected a4, a3, letter (with :portrait or :landscape) or WxH in mm or px such as 300x200mm, got {s}"
            )
        };
        let (dims, unit) = match (lower.strip_suffix("mm"), lower.strip_suffix("px")) {
            (Some(d), _) => (d, FitUnit::Mm),
            (_, Some(d)) => (d, FitUnit::Px),
            _ => return Err(bad()),
        };
        let size = |v: &str| v.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0);
        let (w, h) = dims.split_once('x').ok_or_else(bad)?;
        let (Some(width), Some(height)) = (size(w), size(h)) else {
            return Err(bad());
        };
        // A written size is already turned the way it reads.
        let orientation = if width > height {
            Orientation::Landscape
        } else {
            Orientation::Portrait
        };
        Ok(Self {
            width,
            height,
            unit,
            orientation,
        })
    }
}

impl PageFit {
    /// The page's width and height, landscape for a wider drawing in `Auto`.
    pub fn page(&self, wide: bool) -> (f64, f64) {
        let (short, long) = (self.width.min(self.height), self.width.max(self.height));
        let landscape = match self.orientation {
            Orientation::Auto => wide,
            o => o == Orientation::Landscape,
        };
        if landscape {
            (long, short)
        } else {
            (short, long)
        }
    }

    /// `[x, y, width, height]` grown about its centre on one axis to the
    /// page's shape, and the page size.
    pub fn fit(&self, view: [f64; 4]) -> ([f64; 4], (f64, f64)) {
        let [x, y, w, h] = view;
        let (pw, ph) = self.page(w > h);
        let page_ar = pw / ph;
        let grown = if w / h < page_ar {
            let nw = h * page_ar;
            [x - (nw - w) / 2.0, y, nw, h]
        } else if w / h > page_ar {
            let nh = w / page_ar;
            [x, y - (nh - h) / 2.0, w, nh]
        } else {
            view
        };
        (grown, (pw, ph))
    }

    pub fn unit_name(&self) -> &'static str {
        match self.unit {
            FitUnit::Mm => "mm",
            FitUnit::Px => "px",
        }
    }
}
