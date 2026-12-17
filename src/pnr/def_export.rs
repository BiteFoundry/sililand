//! Mini P&R results as a DEF 5.8 file and as an indexed [`PhysicalLayout`].
//!
//! Mini P&R works on an integer grid with `+Y` down; one grid unit is one μm.
//! Both outputs place the die's lower-left corner at the chip origin with
//! `+Y` up, so with `H = floorplan.die_h` a cell `(x, y, w, h)` sits at
//! `(x, H - y - h)` (its lower-left corner, orientation `N`) and a pin, wire
//! end or via at `(x, y)` sits at `(x, H - y)`. Cells are the virtual cells
//! of [`crate::pnr::cell_lib`], so a cell pin is named after its offset from
//! the cell's top-left grid corner (`P{offset_x}_{offset_y}`).

use std::collections::HashSet;
use std::fmt::{self, Display, Write as _};
use std::io;

use smol_str::{SmolStr, format_smolstr};

use crate::ir::PortDir;
use crate::phys::{
    PdkPreset, PdkStack, PhysCellDef, PhysComponentMeta, PhysGeom, PhysNetMeta, PhysRef, PhysShape,
    PhysicalLayout, chip_aabb_to_world,
};
use crate::pnr::{Floorplan, PnrCell, PnrFrame, PnrNetlist, Terminal};
use crate::scene::{Aabb, Anchor, Point};

/// DEF database units per μm (one grid unit).
const DBU: i64 = 1000;
/// Half side of the square drawn for an I/O pin, in DBU.
const PIN_HALF_DBU: i64 = 200;
/// Half of the 0.2 μm wire width `load_def` gives regular nets.
const WIRE_HALF_UM: f64 = 0.1;
/// Layer of the die area, cell outlines and cell names, as `load_def` uses it.
const BOUNDARY: &str = "prBoundary";
/// DEF names of route layers `0..=2` and of the vias above layers `0..=1`.
const METALS: [&str; 3] = ["metal1", "metal2", "metal3"];
const VIAS: [&str; 2] = ["via1", "via2"];

/// The DEF 5.8 text of one P&R frame; see [`write_def`].
pub fn export_def(netlist: &PnrNetlist, floorplan: &Floorplan, frame: &PnrFrame) -> String {
    let mut out = Vec::new();
    write_def(netlist, floorplan, frame, &mut out).expect("writing to memory cannot fail");
    String::from_utf8(out).expect("the DEF writer emits UTF-8")
}

/// Streams one P&R frame as DEF 5.8: the die, the placed cells, the I/O pins
/// and every net with its connections and the metal and vias the frame has.
/// Without routing, or for nets still unrouted, a net lists only its
/// connections; flylines and congestion are display aids and never written.
pub fn write_def(
    netlist: &PnrNetlist,
    fp: &Floorplan,
    frame: &PnrFrame,
    mut w: impl io::Write,
) -> io::Result<()> {
    let (names, pin_net) = net_names(netlist);
    let at = |p: (i32, i32)| Pt(chip_point(fp, p));
    writeln!(w, "VERSION 5.8 ;")?;
    writeln!(w, "DIVIDERCHAR \"/\" ;")?;
    writeln!(w, "BUSBITCHARS \"[]\" ;")?;
    writeln!(w, "DESIGN {} ;", Name(&netlist.module_name))?;
    writeln!(w, "UNITS DISTANCE MICRONS {DBU} ;")?;
    writeln!(w, "\nDIEAREA {} {} ;", Pt((0, 0)), Pt((fp.die_w, fp.die_h)))?;

    writeln!(w, "\nCOMPONENTS {} ;", netlist.cells.len())?;
    for (cell, &pos) in netlist.cells.iter().zip(&frame.placement.cell_pos) {
        let (name, origin) = (Name(&cell.name), Pt(cell_origin(fp, cell, pos)));
        writeln!(w, "  - {name} {} + PLACED {origin} N ;", macro_name(cell))?;
    }
    writeln!(w, "END COMPONENTS")?;

    writeln!(w, "\nPINS {} ;", netlist.pins.len())?;
    for (p, pin) in netlist.pins.iter().enumerate() {
        let dir = match pin.dir {
            PortDir::Input => "INPUT",
            PortDir::Output => "OUTPUT",
            PortDir::InOut => "INOUT",
        };
        let (name, net, r) = (Name(&pin.name), Name(names[pin_net[p]]), PIN_HALF_DBU);
        let (metal, placed) = (METALS[0], at(fp.io_pos[p]));
        writeln!(
            w,
            "  - {name} + NET {net} + DIRECTION {dir} + LAYER {metal} ( -{r} -{r} ) ( {r} {r} ) + PLACED {placed} N ;"
        )?;
    }
    writeln!(w, "END PINS")?;

    // One path per segment and one per via, each at its own point.
    let mut paths = vec![Vec::new(); names.len()];
    for s in frame.routing.iter().flat_map(|r| &r.segments) {
        let (a, b) = (at((s.x0, s.y0)), at((s.x1, s.y1)));
        paths[s.net].push(format!("{} {a} {b}", METALS[usize::from(s.layer)]));
    }
    for v in frame.routing.iter().flat_map(|r| &r.vias) {
        let l = usize::from(v.lower_layer);
        paths[v.net].push(format!("{} {} {}", METALS[l], at((v.x, v.y)), VIAS[l]));
    }
    writeln!(w, "\nNETS {} ;", names.len())?;
    for (i, name) in names.iter().enumerate() {
        write!(w, "  - {}", Name(name))?;
        match netlist.nets.get(i) {
            Some(net) => {
                for &t in &net.terminals {
                    match t {
                        Terminal::IoPin { pin_idx } => {
                            write!(w, " ( PIN {} )", Name(&netlist.pins[pin_idx].name))?;
                        }
                        Terminal::CellPin {
                            cell_idx,
                            offset_x,
                            offset_y,
                        } => {
                            let cell = Name(&netlist.cells[cell_idx].name);
                            write!(w, " ( {cell} P{offset_x}_{offset_y} )")?;
                        }
                    }
                }
            }
            // A pin no routable net connects keeps a net of its own name.
            None => write!(w, " ( PIN {} )", Name(name))?,
        }
        for (k, path) in paths[i].iter().enumerate() {
            let start = if k == 0 { "+ ROUTED" } else { "NEW" };
            write!(w, "\n    {start} {path}")?;
        }
        writeln!(w, " ;")?;
    }
    writeln!(w, "END NETS")?;
    writeln!(w, "\nEND DESIGN")
}

/// The frame as one indexed top cell on the `pdk` layer stack, with the
/// shapes and names `load_def` reads back from [`export_def`] but real cell
/// outlines (`has_lef_size`) instead of bare placement marks.
pub fn to_physical_layout(
    netlist: &PnrNetlist,
    fp: &Floorplan,
    frame: &PnrFrame,
    pdk: PdkPreset,
) -> PhysicalLayout {
    let (names, pin_net) = net_names(netlist);
    let at = |p: (i32, i32)| {
        let (x, y) = chip_point(fp, p);
        Point::new(f64::from(x), f64::from(y))
    };
    let mut stack = PdkStack::from_preset(pdk);
    let mut shapes = Vec::new();
    let mut net_bbox: Vec<Option<Aabb>> = vec![None; names.len()];
    let mut add = |layer: &str, ref_id: Option<PhysRef>, geom: PhysGeom| {
        if let Some(PhysRef::Net(id)) = ref_id {
            let world = chip_aabb_to_world(geom.bbox());
            let b = &mut net_bbox[id as usize];
            *b = Some(b.map_or(world, |b| b.union(world)));
        }
        let layer = stack.resolve_def(layer);
        shapes.push(PhysShape {
            layer,
            ref_id,
            geom,
        });
    };
    let die = Aabb::new(0.0, 0.0, f64::from(fp.die_w), f64::from(fp.die_h));
    add(BOUNDARY, None, PhysGeom::Rect(die));

    let mut components = Vec::with_capacity(netlist.cells.len());
    let placed = netlist.cells.iter().zip(&frame.placement.cell_pos);
    for (id, (cell, &pos)) in placed.enumerate() {
        let id = id as u32;
        let (x, y) = cell_origin(fp, cell, pos);
        let origin = Point::new(f64::from(x), f64::from(y));
        let (w, h) = (f64::from(cell.width), f64::from(cell.height));
        let body = Aabb::new(origin.x, origin.y, origin.x + w, origin.y + h);
        let r = Some(PhysRef::Component(id));
        add(BOUNDARY, r, PhysGeom::Rect(body));
        let name = PhysGeom::label(body.center(), cell.name.clone(), Anchor::Center);
        add(BOUNDARY, r, name);
        components.push(PhysComponentMeta {
            id,
            inst_name: cell.name.clone(),
            macro_name: macro_name(cell),
            bbox: chip_aabb_to_world(body),
            origin_um: origin,
            orient: SmolStr::new_static("N"),
            has_lef_size: true,
        });
    }

    let pin_half = PIN_HALF_DBU as f64 / DBU as f64;
    for (p, pin) in netlist.pins.iter().enumerate() {
        let (pos, r) = (at(fp.io_pos[p]), Some(PhysRef::Net(pin_net[p] as u32)));
        let square = Aabb::from_point(pos).expand(pin_half);
        add(METALS[0], r, PhysGeom::Rect(square));
        let name = PhysGeom::label(pos, pin.name.clone(), Anchor::Center);
        add(METALS[0], r, name);
    }
    for s in frame.routing.iter().flat_map(|r| &r.segments) {
        let (a, b) = (at((s.x0, s.y0)), at((s.x1, s.y1)));
        let wire = Aabb::from_point(a)
            .union(Aabb::from_point(b))
            .expand(WIRE_HALF_UM);
        let (layer, r) = (
            METALS[usize::from(s.layer)],
            Some(PhysRef::Net(s.net as u32)),
        );
        add(layer, r, PhysGeom::Rect(wire));
    }
    for v in frame.routing.iter().flat_map(|r| &r.vias) {
        let layer = VIAS[usize::from(v.lower_layer)];
        let r = Some(PhysRef::Net(v.net as u32));
        add(layer, r, PhysGeom::Via(at((v.x, v.y))));
    }

    let used: HashSet<_> = shapes.iter().map(|s| s.layer).collect();
    let top = PhysCellDef::new(netlist.module_name.clone(), shapes, Vec::new());
    PhysicalLayout {
        title: netlist.module_name.clone(),
        top_cell: 0,
        bounds: chip_aabb_to_world(top.local_bbox),
        layers: stack.used_layers(&used),
        cells: vec![top],
        components,
        synthetic_components: false,
        nets: (names.iter().zip(net_bbox).enumerate())
            .map(|(id, (&name, bbox))| PhysNetMeta {
                id: id as u32,
                net_name: name.clone(),
                bbox,
                pins: Vec::new(),
            })
            .collect(),
        divider_char: '/',
        bus_bit_chars: ('[', ']'),
        die_map: None,
    }
}

/// Names of the routable nets followed by one single-pin net per I/O pin no
/// routable net connects (named after the pin), and the index in that list
/// of each pin's net.
fn net_names(netlist: &PnrNetlist) -> (Vec<&SmolStr>, Vec<usize>) {
    let mut names: Vec<&SmolStr> = netlist.nets.iter().map(|n| &n.name).collect();
    let mut pin_net = vec![None; netlist.pins.len()];
    for (i, net) in netlist.nets.iter().enumerate() {
        for &t in &net.terminals {
            if let Terminal::IoPin { pin_idx } = t {
                pin_net[pin_idx].get_or_insert(i);
            }
        }
    }
    let pin_net = (pin_net.into_iter().zip(&netlist.pins))
        .map(|(net, pin)| {
            net.unwrap_or_else(|| {
                names.push(&pin.name);
                names.len() - 1
            })
        })
        .collect();
    (names, pin_net)
}

/// Lower-left corner of `cell` placed at grid `(x, y)` (its top-left corner).
fn cell_origin(fp: &Floorplan, cell: &PnrCell, (x, y): (i32, i32)) -> (i32, i32) {
    (x, fp.die_h - y - cell.height)
}

/// Chip position of grid point `(x, y)`.
fn chip_point(fp: &Floorplan, (x, y): (i32, i32)) -> (i32, i32) {
    (x, fp.die_h - y)
}

/// A chip point in DEF syntax, `( x y )` in DBU.
struct Pt((i32, i32));

impl Display for Pt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (x, y) = self.0;
        write!(f, "( {} {} )", i64::from(x) * DBU, i64::from(y) * DBU)
    }
}

/// Virtual macro of a cell: its template and size, so cells of one macro
/// share an outline.
fn macro_name(cell: &PnrCell) -> SmolStr {
    format_smolstr!("{}_{}x{}", cell.template.label(), cell.width, cell.height)
}

/// A DEF name: what the DEF lexer would split or comment out at (whitespace,
/// `( ) ; " # \`) gets a backslash, and everything else, Yosys `$` names
/// included, stays as written so `load_def` reads back the same name.
struct Name<'a>(&'a str);

impl Display for Name<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for c in self.0.chars() {
            if c.is_whitespace() || matches!(c, '(' | ')' | ';' | '"' | '#' | '\\') {
                f.write_char('\\')?;
            }
            f.write_char(c)?;
        }
        Ok(())
    }
}
