//! Extracts the placeable cells, fixed I/O pins and routable nets of one module.

use std::collections::HashMap;

use smol_str::{SmolStr, format_smolstr};

use crate::ir::{Design, DesignRef, Module, ModuleId, NetId, NetKind, Port, PortDir};
use crate::pnr::cell_lib::{ROW_H, assign_template, fit_width, pin_offset, template_for};
use crate::pnr::{CellKind, PnrCell, PnrNet, PnrNetlist, PnrPin, Terminal};
use crate::scene::Rgba;

/// Terminals of every net of the module, indexed by `NetId`.
type NetTerminals = Vec<Vec<Terminal>>;

pub fn from_module(design: &Design, module_id: ModuleId) -> PnrNetlist {
    let module = design.module(module_id);
    let mut terminals: NetTerminals = vec![Vec::new(); module.nets.len()];

    let mut pins = Vec::with_capacity(module.ports.len());
    for (pin_idx, port) in module.ports.iter().enumerate() {
        if let Some(net) = port.net_id.or_else(|| module.find_net(&port.name)) {
            terminals[net.index()].push(Terminal::IoPin { pin_idx });
        }
        pins.push(PnrPin {
            name: port.name.clone(),
            dir: port.dir,
            design_ref: DesignRef::Port(module_id, port.id),
        });
    }

    let mut cells = Vec::with_capacity(module.instances.len() + module.assigns.len());
    // Ports of each child module by name; the first port wins a repeated name.
    let mut child_ports: HashMap<ModuleId, HashMap<&str, &Port>> = HashMap::new();
    // (child port, side, net) for every connected net, in child port order;
    // the side is `None` for inouts.
    let mut ends = Vec::new();
    for inst in &module.instances {
        let child = design.module(inst.module_id);
        let by_name = child_ports.entry(inst.module_id).or_insert_with(|| {
            child
                .ports
                .iter()
                .rev()
                .map(|p| (p.name.as_str(), p))
                .collect()
        });
        ends.clear();
        for conn in &inst.connections {
            let port = match &conn.port_name {
                Some(name) => by_name.get(name.as_str()).copied(),
                None => child.ports.get(conn.port_index),
            };
            let Some(port) = port else { continue };
            if design.is_pg_pin(inst.module_id, &port.name) {
                continue;
            }
            let is_output = (port.dir != PortDir::InOut).then_some(port.dir == PortDir::Output);
            ends.extend(conn.net_ids.iter().map(|&net| (port.id, is_output, net)));
        }
        ends.sort_by_key(|&(port, _, _)| port);
        let template = template_for(child.kind, child.ports.len());
        let design_ref = DesignRef::Instance(module_id, inst.id);
        let cell = add_cell(
            &mut terminals,
            module,
            cells.len(),
            inst.name.clone(),
            template,
            design_ref,
            ends.iter().map(|&(_, is_output, net)| (is_output, net)),
        );
        cells.push(cell);
    }

    for (i, a) in module.assigns.iter().enumerate() {
        let ins = a.rhs_nets.iter().map(|&net| (Some(false), net));
        let outs = a.lhs_nets.iter().map(|&net| (Some(true), net));
        // Same representative driven net as the schematic's assign box.
        let design_ref = a
            .lhs_nets
            .first()
            .map(|&n| DesignRef::Net(module_id, n))
            .unwrap_or(DesignRef::Module(module_id));
        let name = format_smolstr!("assign_{i}");
        let ends = ins.chain(outs);
        let cell = add_cell(
            &mut terminals,
            module,
            cells.len(),
            name,
            assign_template(),
            design_ref,
            ends,
        );
        cells.push(cell);
    }

    let nets = terminals
        .into_iter()
        .zip(&module.nets)
        .filter(|(t, _)| t.len() >= 2)
        .map(|(terminals, net)| PnrNet {
            original_net: net.id,
            name: net.name.clone(),
            is_bus: net.is_bus(),
            design_ref: DesignRef::Net(module_id, net.id),
            terminals,
        })
        .collect();

    PnrNetlist {
        module_id,
        module_name: module.name.clone(),
        cells,
        pins,
        nets,
    }
}

/// Builds cell `cell_idx` with one pin per distinct net on each edge, taken
/// from `ends` (is_output, net) in slot order, and records each pin as a
/// terminal of its net. An inout (`None`) net no edge has yet goes to the
/// edge with fewer pins, the output edge on a tie, so a black box of inouts
/// alternates between the two. Internal `supply0`/`supply1` nets get no pin.
fn add_cell(
    terminals: &mut [Vec<Terminal>],
    module: &Module,
    cell_idx: usize,
    name: SmolStr,
    (template, width, color): (CellKind, i32, Rgba),
    design_ref: DesignRef,
    ends: impl Iterator<Item = (Option<bool>, NetId)>,
) -> PnrCell {
    let mut sides: [Vec<NetId>; 2] = [Vec::new(), Vec::new()];
    let mut inouts = Vec::new();
    let signal = |&(_, n): &(Option<bool>, NetId)| {
        let net = module.net(n);
        net.is_port || !matches!(net.kind, NetKind::Supply0 | NetKind::Supply1)
    };
    for (is_output, net) in ends.filter(signal) {
        let side = match is_output {
            Some(is_output) => &mut sides[usize::from(is_output)],
            None => &mut inouts,
        };
        if !side.contains(&net) {
            side.push(net);
        }
    }
    for net in inouts {
        if !sides.iter().any(|s| s.contains(&net)) {
            let side = usize::from(sides[1].len() <= sides[0].len());
            sides[side].push(net);
        }
    }
    let width = fit_width(width, sides[0].len().max(sides[1].len()));
    for (side, nets) in sides.iter().enumerate() {
        for (slot, &net) in nets.iter().enumerate() {
            let (offset_x, offset_y) = pin_offset(width, ROW_H, slot, side == 1);
            terminals[net.index()].push(Terminal::CellPin {
                cell_idx,
                offset_x,
                offset_y,
            });
        }
    }
    PnrCell {
        name,
        template,
        width,
        height: ROW_H,
        color,
        design_ref,
    }
}
