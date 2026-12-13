//! Extracts the placeable cells, fixed I/O pins and routable nets of one module.

use std::collections::BTreeMap;

use smol_str::{SmolStr, format_smolstr};

use crate::ir::{Design, DesignRef, ModuleId, NetId, PortDir};
use crate::pnr::cell_lib::{ROW_H, assign_template, fit_width, pin_offset, template_for};
use crate::pnr::{CellKind, PnrCell, PnrNet, PnrNetlist, PnrPin, Terminal};
use crate::scene::Rgba;

type NetTerminals = BTreeMap<NetId, Vec<Terminal>>;

pub fn from_module(design: &Design, module_id: ModuleId) -> PnrNetlist {
    let module = design.module(module_id);
    let mut terminals = NetTerminals::new();

    let mut pins = Vec::with_capacity(module.ports.len());
    for (pin_idx, port) in module.ports.iter().enumerate() {
        if let Some(net) = module.find_net(&port.name) {
            terminals
                .entry(net)
                .or_default()
                .push(Terminal::IoPin { pin_idx });
        }
        pins.push(PnrPin {
            name: port.name.clone(),
            dir: port.dir,
            design_ref: DesignRef::Port(module_id, port.id),
        });
    }

    let mut cells = Vec::with_capacity(module.instances.len() + module.assigns.len());
    for inst in &module.instances {
        let child = design.module(inst.module_id);
        // (child port, is_output, net) for every connected net, in child port order.
        let mut ends = Vec::new();
        for conn in &inst.connections {
            let port = match &conn.port_name {
                Some(name) => child.ports.iter().find(|p| p.name == *name),
                None => child.ports.get(conn.port_index),
            };
            let Some(port) = port else { continue };
            let is_output = port.dir != PortDir::Input;
            ends.extend(conn.net_ids.iter().map(|&net| (port.id, is_output, net)));
        }
        ends.sort_by_key(|&(port, _, _)| port);
        let ends = ends.into_iter().map(|(_, is_output, net)| (is_output, net));
        let template = template_for(child.kind, child.ports.len());
        let design_ref = DesignRef::Instance(module_id, inst.id);
        let cell = add_cell(
            &mut terminals,
            cells.len(),
            inst.name.clone(),
            template,
            design_ref,
            ends,
        );
        cells.push(cell);
    }

    for (i, a) in module.assigns.iter().enumerate() {
        let ins = a.rhs_nets.iter().map(|&net| (false, net));
        let outs = a.lhs_nets.iter().map(|&net| (true, net));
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
        .filter(|(_, t)| t.len() >= 2)
        .map(|(id, terminals)| {
            let net = module.net(id);
            PnrNet {
                original_net: id,
                name: net.name.clone(),
                is_bus: net.is_bus(),
                design_ref: DesignRef::Net(module_id, id),
                terminals,
            }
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
/// terminal of its net.
fn add_cell(
    terminals: &mut NetTerminals,
    cell_idx: usize,
    name: SmolStr,
    (template, width, color): (CellKind, i32, Rgba),
    design_ref: DesignRef,
    ends: impl Iterator<Item = (bool, NetId)>,
) -> PnrCell {
    let mut sides: [Vec<NetId>; 2] = [Vec::new(), Vec::new()];
    for (is_output, net) in ends {
        let side = &mut sides[usize::from(is_output)];
        if !side.contains(&net) {
            side.push(net);
        }
    }
    let width = fit_width(width, sides[0].len().max(sides[1].len()));
    for (side, nets) in sides.iter().enumerate() {
        for (slot, &net) in nets.iter().enumerate() {
            let (offset_x, offset_y) = pin_offset(width, ROW_H, slot, side == 1);
            terminals.entry(net).or_default().push(Terminal::CellPin {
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
