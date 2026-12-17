//! NLDM table lookup: bilinear interpolation over input slew (rows) and
//! output load (columns), with every operand kept for display.

use crate::model::ValueState;

/// A delay table and, optionally, its output-transition table.
#[derive(Clone, Debug, PartialEq)]
pub struct NldmTable {
    pub slew_axis_ps: Vec<f64>,
    pub load_axis_ff: Vec<f64>,
    /// `delay_ps[slew row][load column]`.
    pub delay_ps: Vec<Vec<f64>>,
    /// Same shape as `delay_ps`; without it the output slew is unsupported.
    pub transition_ps: Option<Vec<Vec<f64>>>,
}

/// One lookup: the bracketing corners, weights and partial results.
#[derive(Clone, Debug, PartialEq)]
pub struct NldmEval {
    pub slew_ps: f64,
    pub load_ff: f64,
    /// Lower slew row and load column of the bracket; the upper ones are `+ 1`.
    pub row: usize,
    pub col: usize,
    /// `[row lo col lo, row lo col hi, row hi col lo, row hi col hi]`.
    pub corners: [f64; 4],
    /// Slew weight `(slew - slew_lo) / (slew_hi - slew_lo)`.
    pub u: f64,
    /// Load weight `(load - load_lo) / (load_hi - load_lo)`.
    pub v: f64,
    /// The lower and upper slew rows interpolated at `v`.
    pub row_lo: f64,
    pub row_hi: f64,
    pub delay_ps: f64,
    pub out_slew: ValueState,
}

/// The bracket `axis[i]..=axis[i + 1]` holding `x` (the last one for the
/// upper end) and the weight of `axis[i + 1]`.
fn bracket(axis: &[f64], name: &'static str, x: f64) -> Result<(usize, f64), ValueState> {
    let (min, max) = (axis[0], axis[axis.len() - 1]);
    if !(min..=max).contains(&x) {
        return Err(ValueState::OutOfRange {
            axis: name,
            value: x,
            min,
            max,
        });
    }
    let i = axis.iter().rposition(|&a| a <= x).unwrap_or(0);
    let i = i.min(axis.len() - 2);
    Ok((i, (x - axis[i]) / (axis[i + 1] - axis[i])))
}

impl NldmTable {
    /// Bilinear lookup; [`ValueState::OutOfRange`] outside either axis.
    pub fn lookup(&self, slew_ps: f64, load_ff: f64) -> Result<NldmEval, ValueState> {
        let (row, u) = bracket(&self.slew_axis_ps, "slew", slew_ps)?;
        let (col, v) = bracket(&self.load_axis_ff, "load", load_ff)?;
        let interpolate = |t: &[Vec<f64>]| {
            let c = [
                t[row][col],
                t[row][col + 1],
                t[row + 1][col],
                t[row + 1][col + 1],
            ];
            let (lo, hi) = (c[0] + v * (c[1] - c[0]), c[2] + v * (c[3] - c[2]));
            (c, lo, hi, lo + u * (hi - lo))
        };
        let (corners, row_lo, row_hi, delay_ps) = interpolate(&self.delay_ps);
        let out_slew = match &self.transition_ps {
            Some(t) => ValueState::of(interpolate(t).3),
            None => ValueState::Unsupported("no transition table"),
        };
        Ok(NldmEval {
            slew_ps,
            load_ff,
            row,
            col,
            corners,
            u,
            v,
            row_lo,
            row_hi,
            delay_ps,
            out_slew,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::model::ValueState;
    use crate::scenarios::nldm_table;

    #[test]
    fn single_stage_vectors() {
        let t = nldm_table(true);
        let e = t.lookup(25.0, 25.0).unwrap();
        assert_eq!(e.corners, [23.0, 30.0, 29.0, 37.0]);
        assert_eq!((e.row, e.col, e.u, e.v), (1, 1, 0.5, 0.5));
        assert_eq!((e.row_lo, e.row_hi, e.delay_ps), (26.5, 33.0, 29.75));
        assert_eq!(e.out_slew, ValueState::Value(37.5));
        let delay = |s, l| t.lookup(s, l).unwrap().delay_ps;
        assert_eq!(delay(25.0, 30.0), 33.5);
        assert_eq!(delay(20.0, 30.0), 30.0);
        // Upper endpoints use the last bracket with weight 1.
        let top = t.lookup(30.0, 40.0).unwrap();
        assert_eq!(
            (top.row, top.col, top.u, top.v, top.delay_ps),
            (1, 2, 1.0, 1.0, 46.0)
        );
    }

    #[test]
    fn delay_only_table_keeps_the_delay() {
        let e = nldm_table(false).lookup(25.0, 25.0).unwrap();
        assert_eq!(e.delay_ps, 29.75);
        assert_eq!(e.out_slew, ValueState::Unsupported("no transition table"));
    }

    #[test]
    fn out_of_range_names_the_axis() {
        let t = nldm_table(true);
        let oor = |axis, value, min, max| ValueState::OutOfRange {
            axis,
            value,
            min,
            max,
        };
        assert_eq!(t.lookup(35.0, 25.0), Err(oor("slew", 35.0, 10.0, 30.0)));
        assert_eq!(t.lookup(25.0, 5.0), Err(oor("load", 5.0, 10.0, 40.0)));
    }
}
