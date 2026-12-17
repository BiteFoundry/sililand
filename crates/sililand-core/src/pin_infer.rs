//! Pin directions and roles guessed from common standard-cell pin and cell
//! names (Nangate, Sky130, IHP, ASAP7, Synopsys), for leaf cells that
//! neither Liberty nor LEF describe (`--infer-pins`).

use std::collections::BTreeMap;

use smol_str::SmolStr;

use crate::ir::{Design, Module, PinHint, PortDir, SeqKind};
use crate::name;

/// What a cell's name and pins say about it, which some pin names depend
/// on: `C` is a clock only on a register or clock gate, `S` an output only
/// on an adder and a set only on a register without `SN`/`SET`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellContext {
    pub seq: Option<SeqKind>,
    /// A clock gate: clock pins without holding state.
    pub is_icg: bool,
    pub is_adder: bool,
    pub is_mux: bool,
    pub has_explicit_set: bool,
}

const FLOP: &str = "DFF SDFF EDFF SEDFF DFQ DFR DFS DFB DFC DFN DFP DFX SDF _DFF _SDFF";
const NOT_FLOP: &str = "BUF DIFF DLY DELAY DECAP FILL TAP";
const LATCH: &str = "DLATCH LATCH DLAT TLAT LDN LDP";
const ICG: &str = "CLKGATE CKLNQ CKLHQ ICG PREICG SNPS_CLOCK_GATE";
const ADDER: &str = "HA FA HADD FADD ADDH ADDF";
const MUX: &str = "MUX MX2 MX4";

const PG: &str = "VDD VSS VPWR VGND VPB VNB VDDQ VSSQ VDDG VSSG AVDD AVSS VCC GND";
const INOUT: &str = "IO INOUT PAD BIDIR DQ";
const CLOCK: &str = "CK CKN CKB CLK CLKN CLKB CLK_N CLK_B CP CPN CLOCK SCAN_CLK";
const SCAN_IN: &str = "SI SIN SE SEN SCD SCE TI TE SCAN_IN SCAN_EN SCAN_MODE TEST_SI TEST_SE";
const SCAN_OUT: &str = "SO SON SCAN_OUT TEST_SO";
const RESET: &str = "RN RB RST RSTN RSTB RST_N RST_B RESET RESETN RESET_N RESET_B SRST ARST SRSTN ARSTN CDN CLR CLRN CLRB CLEAR SN SB SET SETN SET_N SET_B SDN PRE PRN PRESET PRESETN";
const OUTPUT: &str =
    "Y YN YB Y_N Z ZN ZB Z_N Q QN QB Q_N Q_B O OUT CO COUT SUM LO HI GCK ECK GCLK DOUT RDATA";
const INPUT: &str = "A B C D E F G H I AN AB BN BB CN CB DN DB A_N B_N C_N D_N EN ENB IN CI CIN SEL SELB CE WE OE CS CSB CSN DIN DATA WDATA ADDR";

impl CellContext {
    /// The context of cell `cell_name` with pins `pin_names`; `known_seq`
    /// (from Liberty) wins over the cell name.
    pub fn from_cell<'a>(
        cell_name: &str,
        known_seq: Option<SeqKind>,
        pin_names: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let cell = cell_key(cell_name);
        let named = |list: &str| list.split_whitespace().any(|p| cell.starts_with(p));
        let pins: Vec<String> = pin_names.into_iter().map(normalize).collect();
        let has = |names: &str| pins.iter().any(|p| listed(names, p));
        let is_icg = named(ICG);
        let flop = named(FLOP) && !NOT_FLOP.split_whitespace().any(|w| cell.contains(w));
        let seq = known_seq.or(match () {
            _ if is_icg => None,
            _ if named(LATCH) => Some(SeqKind::Latch),
            _ if flop => Some(SeqKind::FlipFlop),
            _ => None,
        });
        let adder_pins = has("CO COUT") && has("A B CI CIN") && !has("Y Z ZN X");
        Self {
            seq,
            is_icg,
            is_adder: named(ADDER) || adder_pins,
            is_mux: named(MUX),
            has_explicit_set: has("SN SET"),
        }
    }

    /// The guessed direction and role of pin `pin_name`, or `None` for a
    /// name none of the tables knows.
    pub fn classify_pin(&self, pin_name: &str) -> Option<PinHint> {
        use PortDir::{InOut, Input, Output};
        let name = normalize(pin_name);
        let n = name.as_str();
        let seq = self.seq.is_some();
        let hint = |dir, [is_pg, is_clock, is_reset, is_scan]: [bool; 4]| {
            Some(PinHint {
                dir: Some(dir),
                is_pg,
                is_clock,
                is_reset,
                is_scan,
            })
        };
        let none = [false; 4];
        let bare_set = n == "S" && !self.has_explicit_set && !self.is_adder && !self.is_mux;
        if listed(PG, n) {
            hint(InOut, [true, false, false, false])
        } else if listed(INOUT, n) {
            hint(InOut, none)
        } else if listed(CLOCK, n)
            || ((seq || self.is_icg) && matches!(n, "C" | "G" | "GATE" | "GATE_N"))
        {
            hint(Input, [false, true, false, false])
        } else if listed(SCAN_IN, n) {
            hint(Input, [false, false, false, true])
        } else if listed(SCAN_OUT, n) {
            hint(Output, [false, false, false, true])
        } else if listed(RESET, n) || (seq && (matches!(n, "R" | "CD" | "SD") || bare_set)) {
            hint(Input, [false, false, true, false])
        } else if listed(OUTPUT, n)
            || numbered(n, &["Y", "Z", "Q", "YN", "ZN", "QN", "OUT"], &[])
            || (self.is_adder && n == "S")
        {
            hint(Output, none)
        } else if listed(INPUT, n)
            || n == "S"
            || numbered(n, &["A", "B", "C", "D"], &["N", "_N"])
            || numbered(n, &["S"], &["N"])
            || numbered(n, &["I", "IN", "SEL", "DATA"], &[])
        {
            hint(Input, none)
        } else if matches!(n, "X" | "XN") || numbered(n, &["X"], &[]) {
            hint(Output, none)
        } else {
            None
        }
    }
}

/// The leaf modules hints may apply to (not built-in gates), by cell name.
pub fn leaf_cells(design: &Design) -> BTreeMap<&SmolStr, Vec<&Module>> {
    let mut cells: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for m in &design.modules {
        if m.kind.is_leaf() && !m.is_builtin_gate() {
            cells.entry(&m.name).or_default().push(m);
        }
    }
    cells
}

/// The context of one leaf cell from the pins of all its `modules` (one
/// per pin signature) and the kind of state Liberty gives it.
pub fn cell_context(design: &Design, modules: &[&Module]) -> CellContext {
    let Some(first) = modules.first() else {
        return CellContext::default();
    };
    let seq = design.cell_meta(first.id).and_then(|c| c.seq);
    let names = modules
        .iter()
        .flat_map(|m| &m.ports)
        .map(|p| p.name.as_str());
    CellContext::from_cell(&first.name, seq, names)
}

/// `name` as the tables spell it: without escapes or a trailing bit or
/// slice index, in upper case.
pub fn normalize(name: &str) -> String {
    strip_index(&name::plain(name)).to_ascii_uppercase()
}

/// `name` without a trailing numeric bit (`[3]`, `<3>`) or slice
/// (`[7:0]`, `<7:0>`).
pub fn strip_index(name: &str) -> &str {
    [('[', ']'), ('<', '>')]
        .into_iter()
        .find_map(|(open, close)| {
            name::strip_bus_bit(name, (open, close)).or_else(|| {
                let (base, range) = name.strip_suffix(close)?.rsplit_once(open)?;
                let (msb, lsb) = range.split_once(':')?;
                (digits(msb) && digits(lsb)).then_some(base)
            })
        })
        .unwrap_or(name)
}

/// The cell name without a library prefix (`sky130_fd_sc_hd__`,
/// `sg13g2_`, `asap7..._`), in upper case.
fn cell_key(cell: &str) -> String {
    let plain = name::plain(cell);
    let mut key: &str = plain.rsplit_once("__").map_or(&plain, |(_, tail)| tail);
    let prefixed = |p: &str| {
        key.get(..p.len())
            .is_some_and(|k| k.eq_ignore_ascii_case(p))
    };
    if prefixed("sg13g2_") {
        key = &key[7..];
    } else if prefixed("asap7") {
        key = key.split_once('_').map_or(key, |(_, rest)| rest);
    }
    key.to_ascii_uppercase()
}

/// `n` is one of the space-separated words of `list`.
fn listed(list: &str, n: &str) -> bool {
    list.split_whitespace().any(|w| w == n)
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// `n` is one of `prefixes` followed by digits, optionally then one of
/// `suffixes`.
fn numbered(n: &str, prefixes: &[&str], suffixes: &[&str]) -> bool {
    prefixes
        .iter()
        .filter_map(|p| n.strip_prefix(p))
        .any(|rest| {
            digits(rest) || (suffixes.iter()).any(|s| rest.strip_suffix(s).is_some_and(digits))
        })
}
