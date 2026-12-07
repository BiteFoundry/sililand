//! Yosys `write_json` netlists as [`Design`]s.
//!
//! Connectivity inside a module follows Yosys bit IDs. Each bit belongs to one
//! net: ports claim their bits first (inputs before the rest), then named
//! wires (visible before hidden), then `n<bit>` nets synthesized for bits no
//! wire names. A wire repeating a port's bits (an alias) therefore resolves to
//! the port's net, which the schematic routes to the port box.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::Value;
use smol_str::{SmolStr, format_smolstr};

use crate::ir::{
    AssignEdge, BitRange, Design, GateKind, Instance, InstanceId, Module, ModuleId, ModuleKind,
    Net, NetId, Port, PortConn, PortDir, PortId,
};
use crate::verilog::ParseOptions;

#[derive(Deserialize)]
struct JsonDesign {
    #[serde(default)]
    modules: BTreeMap<String, JsonModule>,
}

#[derive(Deserialize)]
struct JsonModule {
    #[serde(default)]
    attributes: BTreeMap<String, Value>,
    #[serde(default)]
    ports: BTreeMap<String, JsonPort>,
    #[serde(default)]
    cells: BTreeMap<String, JsonCell>,
    #[serde(default)]
    netnames: BTreeMap<String, JsonNet>,
}

#[derive(Deserialize)]
struct JsonPort {
    direction: String,
    bits: Vec<Bit>,
}

#[derive(Deserialize)]
struct JsonCell {
    #[serde(rename = "type")]
    cell_type: String,
    #[serde(default)]
    port_directions: BTreeMap<String, String>,
    #[serde(default)]
    connections: BTreeMap<String, Vec<Bit>>,
}

#[derive(Deserialize)]
struct JsonNet {
    #[serde(default)]
    hide_name: u8,
    bits: Vec<Bit>,
}

/// A signal bit ID, or a constant `"0"`, `"1"`, `"x"`, `"z"`. Vectors are LSB first.
#[derive(Deserialize, Clone)]
#[serde(untagged)]
enum Bit {
    Id(u64),
    Const(String),
}

/// Reads a Yosys JSON netlist. `top` picks the top module by name; otherwise
/// modules marked with the Yosys `top` attribute, else the modules no other
/// module instantiates.
pub fn parse_yosys_json(path: &Path, top: Option<&str>) -> Result<Design> {
    let text =
        fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
    let json: JsonDesign = serde_json::from_str(&text)
        .with_context(|| format!("{} is not a Yosys JSON netlist", path.display()))?;
    if json.modules.is_empty() {
        bail!("{} contains no modules", path.display());
    }
    let ids: HashMap<&str, ModuleId> = json
        .modules
        .keys()
        .enumerate()
        .map(|(i, name)| (name.as_str(), ModuleId(i as u32)))
        .collect();
    let mut leaves = Leaves {
        first_id: json.modules.len(),
        ids: HashMap::new(),
        modules: Vec::new(),
    };
    let mut design = Design::default();
    for (i, (name, m)) in json.modules.iter().enumerate() {
        let module = build_module(ModuleId(i as u32), name, m, &ids, &mut leaves);
        design.modules.push(module);
    }
    design.modules.extend(leaves.modules);
    design.top_modules = select_tops(&design, &json.modules, top)?;
    Ok(design)
}

fn empty_module(id: ModuleId, name: &str, kind: ModuleKind) -> Module {
    Module {
        id,
        name: name.into(),
        kind,
        params: Vec::new(),
        ports: Vec::new(),
        instances: Vec::new(),
        nets: Vec::new(),
        assigns: Vec::new(),
        source_span: None,
    }
}

fn build_module(
    id: ModuleId,
    name: &str,
    m: &JsonModule,
    ids: &HashMap<&str, ModuleId>,
    leaves: &mut Leaves,
) -> Module {
    let mut module = empty_module(id, name, ModuleKind::UserModule);
    let mut nets = Nets::default();

    // Inputs claim their bits first, so an output repeating an input's bits
    // (`assign out = in`) is driven from it through an assign.
    let mut ports: Vec<_> = m.ports.iter().collect();
    ports.sort_by_key(|(_, p)| p.direction != "input");
    for (port_name, p) in ports {
        let dir = match p.direction.as_str() {
            "input" => PortDir::Input,
            "output" => PortDir::Output,
            _ => PortDir::InOut,
        };
        module.ports.push(Port {
            id: PortId(module.ports.len() as u32),
            name: port_name.into(),
            dir,
            range: bus_range(p.bits.len()),
        });
        let net = nets.add(port_name, &p.bits, true);
        // Constant bits, or bits another port already owns.
        if dir != PortDir::Input && p.bits.iter().any(|b| nets.owner(b) != Some(net)) {
            module.assigns.push(AssignEdge {
                lhs_nets: vec![net],
                rhs_nets: nets
                    .ids(&p.bits)
                    .into_iter()
                    .filter(|&n| n != net)
                    .collect(),
                lhs_expr: port_name.into(),
                rhs_expr: nets.expr(&p.bits),
            });
        }
    }

    let mut named: Vec<_> = m.netnames.iter().collect();
    named.sort_by_key(|(_, n)| n.hide_name != 0);
    for (net_name, n) in named {
        if n.bits.iter().any(|b| nets.is_free(b)) {
            nets.add(net_name, &n.bits, false);
        }
    }

    for (cell_name, cell) in &m.cells {
        for bits in cell.connections.values() {
            let free: Vec<Bit> = bits.iter().filter(|b| nets.is_free(b)).cloned().collect();
            if let Some(Bit::Id(first)) = free.first() {
                nets.add(&format!("n{first}"), &free, false);
            }
        }
        let connections = cell
            .connections
            .iter()
            .enumerate()
            .map(|(i, (pin, bits))| PortConn {
                port_name: Some(pin.into()),
                port_index: i,
                expr: nets.expr(bits),
                net_ids: nets.ids(bits),
            })
            .collect();
        let module_id = match ids.get(cell.cell_type.as_str()) {
            Some(&id) => id,
            None => leaves.get(cell),
        };
        module.instances.push(Instance {
            id: InstanceId(module.instances.len() as u32),
            name: cell_name.into(),
            module_name: cell.cell_type.as_str().into(),
            module_id,
            connections,
            source_span: None,
        });
    }
    module.nets = nets.nets;
    module
}

fn bus_range(width: usize) -> Option<BitRange> {
    (width > 1).then(|| BitRange::numeric(width as i32 - 1, 0))
}

/// Nets of one module and the (net, bit index) each Yosys bit ID belongs to.
#[derive(Default)]
struct Nets {
    nets: Vec<Net>,
    bits: HashMap<u64, (NetId, u32)>,
}

impl Nets {
    fn add(&mut self, name: &str, bits: &[Bit], is_port: bool) -> NetId {
        let id = NetId(self.nets.len() as u32);
        self.nets.push(Net {
            id,
            name: name.into(),
            range: bus_range(bits.len()),
            is_port,
        });
        for (i, bit) in bits.iter().enumerate() {
            if let Bit::Id(b) = bit {
                self.bits.entry(*b).or_insert((id, i as u32));
            }
        }
        id
    }

    fn owner(&self, bit: &Bit) -> Option<NetId> {
        match bit {
            Bit::Id(b) => self.bits.get(b).map(|&(net, _)| net),
            Bit::Const(_) => None,
        }
    }

    fn is_free(&self, bit: &Bit) -> bool {
        matches!(bit, Bit::Id(b) if !self.bits.contains_key(b))
    }

    /// Nets touched by `bits`, in order of first appearance.
    fn ids(&self, bits: &[Bit]) -> Vec<NetId> {
        let mut ids = Vec::new();
        for net in bits.iter().filter_map(|b| self.owner(b)) {
            if !ids.contains(&net) {
                ids.push(net);
            }
        }
        ids
    }

    /// Verilog text of an LSB-first bit vector, e.g. `{a[3:1], 1'b0}` or `4'b1000`.
    fn expr(&self, bits: &[Bit]) -> SmolStr {
        enum Run {
            Net(NetId, u32, u32),
            Const(String),
        }
        let mut runs: Vec<Run> = Vec::new();
        for bit in bits {
            match (bit, runs.last_mut()) {
                (Bit::Id(b), Some(Run::Net(net, _, hi))) if self.bits[b] == (*net, *hi + 1) => {
                    *hi += 1
                }
                (Bit::Id(b), _) => {
                    let (net, i) = self.bits[b];
                    runs.push(Run::Net(net, i, i));
                }
                (Bit::Const(c), Some(Run::Const(text))) => text.insert_str(0, c),
                (Bit::Const(c), _) => runs.push(Run::Const(c.clone())),
            }
        }
        let parts: Vec<String> = runs
            .iter()
            .rev()
            .map(|run| match run {
                Run::Const(text) => format!("{}'b{text}", text.len()),
                Run::Net(net, lo, hi) => {
                    let net = &self.nets[net.index()];
                    let width = net.range.as_ref().and_then(BitRange::width).unwrap_or(1);
                    if *lo == 0 && hi + 1 == width {
                        net.name.to_string()
                    } else if lo == hi {
                        format!("{}[{lo}]", net.name)
                    } else {
                        format!("{}[{hi}:{lo}]", net.name)
                    }
                }
            })
            .collect();
        // Repeated bits (sign extension, enables) become `{n{a[7]}}`.
        let parts: Vec<String> = parts
            .chunk_by(|a, b| a == b)
            .map(|same| match same {
                [one] => one.clone(),
                _ => format!("{{{}{{{}}}}}", same.len(), same[0]),
            })
            .collect();
        match parts.as_slice() {
            [one] => one.into(),
            _ => format_smolstr!("{{{}}}", parts.join(", ")),
        }
    }
}

/// Primitive and black-box definitions, one per cell type and pin signature,
/// with the pin directions Yosys reports.
struct Leaves {
    first_id: usize,
    ids: HashMap<(String, Vec<(String, PortDir)>), ModuleId>,
    modules: Vec<Module>,
}

impl Leaves {
    fn get(&mut self, cell: &JsonCell) -> ModuleId {
        let pins: Vec<(String, PortDir)> = cell
            .connections
            .keys()
            .map(|pin| {
                let dir = match cell.port_directions.get(pin).map(String::as_str) {
                    Some("input") => PortDir::Input,
                    Some("output") => PortDir::Output,
                    _ => PortDir::InOut,
                };
                (pin.clone(), dir)
            })
            .collect();
        let key = (cell.cell_type.clone(), pins);
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let id = ModuleId((self.first_id + self.modules.len()) as u32);
        let kind = if cell.cell_type.starts_with('$') {
            ModuleKind::PrimitiveGate(gate_kind(&cell.cell_type))
        } else {
            ModuleKind::BlackBox
        };
        let mut module = empty_module(id, &cell.cell_type, kind);
        module.ports = key
            .1
            .iter()
            .enumerate()
            .map(|(i, (name, dir))| Port {
                id: PortId(i as u32),
                name: name.into(),
                dir: *dir,
                range: None,
            })
            .collect();
        self.modules.push(module);
        self.ids.insert(key, id);
        id
    }
}

fn gate_kind(cell_type: &str) -> GateKind {
    match cell_type {
        "$and" | "$_AND_" => GateKind::And,
        "$or" | "$_OR_" => GateKind::Or,
        "$xor" | "$_XOR_" => GateKind::Xor,
        "$not" | "$_NOT_" => GateKind::Not,
        "$mux" | "$_MUX_" => GateKind::Mux,
        "$add" => GateKind::Add,
        "$sub" => GateKind::Sub,
        "$eq" => GateKind::Eq,
        // $dff, $sdff, $adffe, $_DFF_P_, $_SDFFE_PP0P_, ...
        t if t.to_ascii_lowercase().contains("dff") => GateKind::Dff,
        t if t.starts_with("$mem") => GateKind::Mem,
        _ => GateKind::Other,
    }
}

fn select_tops(
    design: &Design,
    json: &BTreeMap<String, JsonModule>,
    top: Option<&str>,
) -> Result<Vec<ModuleId>> {
    let users = &design.modules[..json.len()];
    if let Some(name) = top {
        let Some(module) = users.iter().find(|m| m.name == name) else {
            let names: Vec<&str> = users.iter().map(|m| m.name.as_str()).collect();
            bail!(
                "top module `{name}` not found; available modules: {}",
                names.join(", ")
            );
        };
        return Ok(vec![module.id]);
    }
    // Yosys writes the attribute as a bit string, "000...01".
    let marked: Vec<ModuleId> = json
        .values()
        .zip(users)
        .filter(|(m, _)| match m.attributes.get("top") {
            Some(Value::String(bits)) => bits.ends_with('1'),
            Some(Value::Number(n)) => n.as_u64() == Some(1),
            _ => false,
        })
        .map(|(_, m)| m.id)
        .collect();
    if !marked.is_empty() {
        return Ok(marked);
    }
    let instantiated: HashSet<ModuleId> = users
        .iter()
        .flat_map(|m| &m.instances)
        .map(|i| i.module_id)
        .collect();
    let tops: Vec<ModuleId> = users
        .iter()
        .filter(|m| !instantiated.contains(&m.id))
        .map(|m| m.id)
        .collect();
    // Every module is instantiated somewhere (a cycle): offer all of them.
    Ok(if tops.is_empty() {
        users.iter().map(|m| m.id).collect()
    } else {
        tops
    })
}

static RUNS: AtomicUsize = AtomicUsize::new(0);

/// Synthesizes `opts.paths` with `yosys` (`prep`, generic RTL cells) and
/// reads the netlist it writes to a temporary JSON file.
pub fn run_yosys_verilog(opts: &ParseOptions) -> Result<Design> {
    let json = std::env::temp_dir().join(format!(
        "sililand-yosys-{}-{}.json",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    let result = run_yosys(opts, &json).and_then(|()| parse_yosys_json(&json, opts.top.as_deref()));
    let _ = fs::remove_file(&json);
    result
}

fn run_yosys(opts: &ParseOptions, json: &Path) -> Result<()> {
    // Source paths go to yosys as separate arguments. Include dirs and defines
    // pass through its frontend command line, which splits at whitespace.
    let mut frontend = String::from("verilog -sv");
    for dir in &opts.include_dirs {
        let dir = dir.to_string_lossy();
        if dir.contains(char::is_whitespace) {
            bail!(
                "yosys cannot take include directory `{dir}` because it contains whitespace; pass it as a relative path without spaces"
            );
        }
        frontend.push_str(&format!(" -I{dir}"));
    }
    for (name, value) in &opts.defines {
        let define = match value {
            Some(value) => format!("{name}={value}"),
            None => name.clone(),
        };
        if define.contains(char::is_whitespace) {
            bail!("yosys cannot take define `{define}` because it contains whitespace");
        }
        frontend.push_str(&format!(" -D{define}"));
    }
    let top = match &opts.top {
        Some(top) => format!("-top {top}"),
        None => "-auto-top".to_string(),
    };
    // `hierarchy` without `-check` keeps undefined modules as black-box cells.
    let script = format!(
        "hierarchy {top}; prep -run coarse; write_json \"{}\"",
        json.display()
    );
    let output = Command::new("yosys")
        .args(["-q", "-f", &frontend, "-p", &script])
        .args(&opts.paths)
        .output();
    let output = match output {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            bail!(
                "`--yosys` needs the `yosys` executable, but it was not found on PATH; install Yosys or open a Yosys JSON netlist instead"
            )
        }
        output => output.context("cannot run yosys")?,
    };
    if !output.status.success() {
        bail!(
            "yosys failed ({}):\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}
