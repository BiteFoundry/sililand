use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use smol_str::{SmolStr, format_smolstr};
use sv_parser::{
    AnsiPortDeclaration, Define, DefineText, Defines, Expression, ListOfPortConnections,
    ListOfPorts, Locate, NamedPortConnection, PortDeclaration, PortDirection, RefNode, RefNodes,
    SyntaxTree, parse_sv, unwrap_locate, unwrap_node,
};

use crate::ir::{
    AssignEdge, BitRange, Design, Diagnostic, Instance, InstanceId, Module, ModuleId, ModuleKind,
    Net, NetId, Parameter, Port, PortConn, PortDir, PortId, SourceSpan,
};

#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    pub paths: Vec<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<(String, Option<String>)>,
    pub top: Option<String>,
}

/// Parses Verilog/SystemVerilog files and directories into a [`Design`].
///
/// Files that fail to parse are reported in `Design::diagnostics` and the
/// modules from the other files are kept. Returns an error when no module
/// could be parsed, a directory cannot be read, or `opts.top` names no module.
pub fn parse_verilog(opts: &ParseOptions) -> Result<Design> {
    let mut defines: Defines = opts
        .defines
        .iter()
        .map(|(name, value)| {
            let text = value.clone().map(|v| DefineText::new(v, None));
            (name.clone(), Some(Define::new(name.clone(), vec![], text)))
        })
        .collect();
    let mut design = Design::default();
    let mut sources = Sources::default();
    for path in collect_files(&opts.paths)? {
        match parse_sv(&path, &defines, &opts.include_dirs, false, false) {
            Ok((tree, file_defines)) => {
                // Macros persist across files, as in a single compilation unit.
                defines = file_defines;
                extract_modules(&tree, &mut sources, &mut design.modules);
            }
            Err(err) => design
                .diagnostics
                .push(diagnostic(&path, err, &mut sources)),
        }
    }
    // Parsing an empty string clears sv-parser's thread-local packrat cache,
    // which otherwise keeps ~160 MB alive after a large design.
    let _ = sv_parser::parse_sv_str(
        "",
        Path::new(""),
        &HashMap::new(),
        &[] as &[PathBuf],
        false,
        false,
    );
    if design.modules.is_empty() {
        let inputs: Vec<String> = opts.paths.iter().map(|p| p.display().to_string()).collect();
        let mut msg = format!(
            "no Verilog modules could be parsed from {}",
            inputs.join(", ")
        );
        for d in &design.diagnostics {
            msg.push_str("\n  ");
            msg.push_str(&describe(d));
        }
        bail!(msg);
    }
    link_instances(&mut design);
    design.top_modules = select_tops(&design, opts.top.as_deref())?;
    Ok(design)
}

fn collect_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut found = Vec::new();
            walk_dir(path, &mut found)?;
            found.sort();
            files.extend(found);
        } else {
            files.push(path.clone());
        }
    }
    Ok(files)
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
    let entries = fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        // Symlinks are not followed, so a link back up cannot loop. Hidden and
        // tool output directories (`runs`, `build`, `target`) hold generated
        // netlists, not sources.
        if entry.file_type()?.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with('.') && !matches!(&*name, "runs" | "build" | "target") {
                walk_dir(&path, out)?;
            }
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("v" | "sv")) {
            out.push(path);
        }
    }
    Ok(())
}

/// Line start offsets and byte length per file, for turning byte offsets
/// into line/column.
#[derive(Default)]
struct Sources(HashMap<PathBuf, (Vec<usize>, usize)>);

impl Sources {
    fn line_col(&mut self, path: &Path, offset: usize) -> (usize, usize) {
        let (starts, len) = match self.0.get(path) {
            Some(index) => index,
            None => {
                let text = fs::read_to_string(path).unwrap_or_default();
                let starts = std::iter::once(0)
                    .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                    .collect();
                &*self
                    .0
                    .entry(path.to_path_buf())
                    .or_insert((starts, text.len()))
            }
        };
        let offset = offset.min(*len);
        let line = starts.partition_point(|&start| start <= offset);
        (line, offset - starts[line - 1] + 1)
    }

    fn span(&mut self, tree: &SyntaxTree, locate: Option<&Locate>) -> Option<SourceSpan> {
        let (file, offset) = tree.get_origin(locate?)?;
        let (line, col) = self.line_col(file, offset);
        Some(SourceSpan {
            file: file.clone(),
            line,
            col,
        })
    }
}

fn diagnostic(path: &Path, mut err: sv_parser::Error, sources: &mut Sources) -> Diagnostic {
    use sv_parser::Error;
    while let Error::Include { source } = err {
        err = *source;
    }
    let (location, message) = match err {
        Error::Parse(Some(at)) => (Some(at), "syntax error".to_string()),
        Error::Preprocess(Some(at)) => (Some(at), "preprocessor error".to_string()),
        Error::File { source, path } => (None, format!("cannot read {}: {source}", path.display())),
        other => (None, other.to_string()),
    };
    match location {
        Some((file, offset)) => {
            let (line, col) = sources.line_col(&file, offset);
            Diagnostic {
                file,
                line: Some(line),
                col: Some(col),
                message,
            }
        }
        None => Diagnostic {
            file: path.to_path_buf(),
            line: None,
            col: None,
            message,
        },
    }
}

fn describe(d: &Diagnostic) -> String {
    match (d.line, d.col) {
        (Some(line), Some(col)) => format!("{}:{line}:{col}: {}", d.file.display(), d.message),
        _ => format!("{}: {}", d.file.display(), d.message),
    }
}

/// Source text of a node with whitespace runs collapsed to single spaces.
fn text<'a>(tree: &SyntaxTree, nodes: impl Into<RefNodes<'a>>) -> SmolStr {
    let raw = tree.get_str_trim(nodes).unwrap_or_default();
    raw.split_whitespace().collect::<Vec<_>>().join(" ").into()
}

/// Evaluates integer `+`/`-` chains such as `8-1`; anything else is symbolic.
fn eval(expr: &str) -> Option<i32> {
    let spaced = expr.replace('+', " + ").replace('-', " - ");
    let mut tokens = spaced.split_whitespace();
    let mut value: i32 = tokens.next()?.parse().ok()?;
    while let Some(op) = tokens.next() {
        let rhs: i32 = tokens.next()?.parse().ok()?;
        value = match op {
            "+" => value.checked_add(rhs)?,
            "-" => value.checked_sub(rhs)?,
            _ => return None,
        };
    }
    Some(value)
}

/// First packed dimension (`[msb:lsb]`) found under `node`.
fn packed_range<'a>(
    tree: &SyntaxTree,
    node: impl IntoIterator<Item = RefNode<'a>>,
) -> Option<BitRange> {
    let range = node.into_iter().find_map(|n| match n {
        RefNode::PackedDimensionRange(r) => Some(r),
        _ => None,
    })?;
    let (msb, _, lsb) = &range.nodes.0.nodes.1.nodes;
    let (msb, lsb) = (text(tree, msb), text(tree, lsb));
    Some(match (eval(&msb), eval(&lsb)) {
        (Some(m), Some(l)) => BitRange::numeric(m, l),
        (m, l) => BitRange {
            msb: m,
            lsb: l,
            expr: Some(format_smolstr!("{msb}:{lsb}")),
        },
    })
}

fn extract_modules(tree: &SyntaxTree, sources: &mut Sources, modules: &mut Vec<Module>) {
    for node in tree {
        let (keyword, name, port_list) = match node {
            RefNode::ModuleDeclarationAnsi(m) => (&m.nodes.0.nodes.1, &m.nodes.0.nodes.3, None),
            RefNode::ModuleDeclarationNonansi(m) => (
                &m.nodes.0.nodes.1,
                &m.nodes.0.nodes.3,
                Some(&m.nodes.0.nodes.6),
            ),
            _ => continue,
        };
        let mut builder = ModuleBuilder {
            tree,
            module: Module {
                id: ModuleId(modules.len() as u32),
                name: text(tree, name),
                kind: ModuleKind::UserModule,
                params: Vec::new(),
                ports: Vec::new(),
                instances: Vec::new(),
                nets: Vec::new(),
                assigns: Vec::new(),
                source_span: sources.span(tree, unwrap_locate!(keyword)),
            },
            net_ids: HashMap::new(),
            consts: HashSet::new(),
        };
        builder.declarations(node.clone());
        if let Some(list) = port_list {
            builder.order_ports(list);
        }
        builder.connections(node, sources);
        modules.push(builder.module);
    }
}

struct ModuleBuilder<'t> {
    tree: &'t SyntaxTree,
    module: Module,
    net_ids: HashMap<SmolStr, NetId>,
    /// Parameter and localparam names, which never become nets.
    consts: HashSet<SmolStr>,
}

impl ModuleBuilder<'_> {
    /// Ports, nets and parameters.
    fn declarations(&mut self, node: RefNode) {
        let tree = self.tree;
        // ANSI ports without their own header inherit direction and range.
        let mut ansi_dir = PortDir::InOut;
        let mut ansi_range = None;
        for n in node {
            match n {
                RefNode::AnsiPortDeclaration(p) => {
                    let has_header = match p {
                        AnsiPortDeclaration::Net(x) => x.nodes.0.is_some(),
                        AnsiPortDeclaration::Variable(x) => x.nodes.0.is_some(),
                        AnsiPortDeclaration::Paren(x) => x.nodes.0.is_some(),
                    };
                    if has_header {
                        if let Some(RefNode::PortDirection(d)) = unwrap_node!(p, PortDirection) {
                            ansi_dir = match d {
                                PortDirection::Input(_) => PortDir::Input,
                                PortDirection::Output(_) => PortDir::Output,
                                PortDirection::Inout(_) | PortDirection::Ref(_) => PortDir::InOut,
                            };
                        }
                        ansi_range = packed_range(tree, p);
                    }
                    if let Some(RefNode::PortIdentifier(name)) = unwrap_node!(p, PortIdentifier) {
                        self.add_port(text(tree, name), ansi_dir, ansi_range.clone());
                    }
                }
                RefNode::PortDeclaration(p) => {
                    let dir = match p {
                        PortDeclaration::Input(_) => PortDir::Input,
                        PortDeclaration::Output(_) => PortDir::Output,
                        PortDeclaration::Inout(_) => PortDir::InOut,
                        _ => continue,
                    };
                    let range = packed_range(tree, p);
                    for n in p {
                        if let RefNode::PortIdentifier(name) = n {
                            self.add_port(text(tree, name), dir, range.clone());
                        }
                    }
                }
                RefNode::NetDeclaration(d) => {
                    let range = packed_range(tree, d);
                    for n in d {
                        if let RefNode::NetIdentifier(name) = n {
                            self.add_net(text(tree, name), range.clone(), false);
                        }
                    }
                }
                RefNode::DataDeclarationVariable(d) => {
                    let range = packed_range(tree, d);
                    for n in d {
                        if let RefNode::VariableIdentifier(name) = n {
                            self.add_net(text(tree, name), range.clone(), false);
                        }
                    }
                }
                RefNode::ParameterDeclaration(p) => self.add_params(p),
                // `#(WIDTH = 8)`: parameter port list without the `parameter` keyword.
                RefNode::ParameterPortListAssignment(p) => self.add_params(&p.nodes.1.nodes.1.0),
                RefNode::ParamAssignment(a) => {
                    self.consts.insert(text(tree, &a.nodes.0));
                }
                _ => {}
            }
        }
    }

    fn add_params<'a>(&mut self, node: impl IntoIterator<Item = RefNode<'a>>) {
        for n in node {
            if let RefNode::ParamAssignment(a) = n {
                self.module.params.push(Parameter {
                    name: text(self.tree, &a.nodes.0),
                    default: a.nodes.2.as_ref().map(|(_, value)| text(self.tree, value)),
                });
            }
        }
    }

    fn add_port(&mut self, name: SmolStr, dir: PortDir, range: Option<BitRange>) {
        self.add_net(name.clone(), range.clone(), true);
        let id = PortId(self.module.ports.len() as u32);
        self.module.ports.push(Port {
            id,
            name,
            dir,
            range,
        });
    }

    fn add_net(&mut self, name: SmolStr, range: Option<BitRange>, is_port: bool) -> NetId {
        if let Some(&id) = self.net_ids.get(&name) {
            let net = &mut self.module.nets[id.index()];
            net.is_port |= is_port;
            if net.range.is_none() {
                net.range = range;
            }
            return id;
        }
        let id = NetId(self.module.nets.len() as u32);
        self.net_ids.insert(name.clone(), id);
        self.module.nets.push(Net {
            id,
            name,
            range,
            is_port,
        });
        id
    }

    /// Non-ANSI modules: port order comes from the header list, not the declarations.
    fn order_ports(&mut self, list: &ListOfPorts) {
        let order: Vec<SmolStr> = list
            .into_iter()
            .filter_map(|n| match n {
                RefNode::PortIdentifier(name) => Some(text(self.tree, name)),
                _ => None,
            })
            .collect();
        let ports = &mut self.module.ports;
        ports.sort_by_key(|p| order.iter().position(|name| *name == p.name));
        for (i, port) in ports.iter_mut().enumerate() {
            port.id = PortId(i as u32);
        }
    }

    /// Instances and continuous assignments.
    fn connections(&mut self, node: RefNode, sources: &mut Sources) {
        let tree = self.tree;
        for n in node {
            match n {
                RefNode::ModuleInstantiation(inst) => {
                    let module_name = text(tree, &inst.nodes.0);
                    for hier in inst.nodes.2.contents() {
                        let mut connections = Vec::new();
                        match &hier.nodes.1.nodes.1 {
                            Some(ListOfPortConnections::Ordered(list)) => {
                                for (i, c) in list.nodes.0.contents().into_iter().enumerate() {
                                    connections.push(self.port_conn(None, i, c.nodes.1.as_ref()));
                                }
                            }
                            Some(ListOfPortConnections::Named(list)) => {
                                for (i, c) in list.nodes.0.contents().into_iter().enumerate() {
                                    if let NamedPortConnection::Identifier(c) = c {
                                        let expr =
                                            c.nodes.3.as_ref().and_then(|p| p.nodes.1.as_ref());
                                        let name = text(tree, &c.nodes.2);
                                        connections.push(self.port_conn(Some(name), i, expr));
                                    }
                                }
                            }
                            None => {}
                        }
                        let id = InstanceId(self.module.instances.len() as u32);
                        self.module.instances.push(Instance {
                            id,
                            name: text(tree, &hier.nodes.0),
                            module_name: module_name.clone(),
                            // Resolved in `link_instances` once every file is parsed.
                            module_id: ModuleId(0),
                            connections,
                            source_span: sources.span(tree, unwrap_locate!(&hier.nodes.0)),
                        });
                    }
                }
                RefNode::NetAssignment(a) => {
                    let (lhs, _, rhs) = &a.nodes;
                    let edge = AssignEdge {
                        lhs_nets: self.nets_in(lhs, true),
                        rhs_nets: self.nets_in(rhs, false),
                        lhs_expr: text(tree, lhs),
                        rhs_expr: text(tree, rhs),
                    };
                    self.module.assigns.push(edge);
                }
                _ => {}
            }
        }
    }

    fn port_conn(
        &mut self,
        port_name: Option<SmolStr>,
        port_index: usize,
        expr: Option<&Expression>,
    ) -> PortConn {
        PortConn {
            port_name,
            port_index,
            expr: expr.map(|e| text(self.tree, e)).unwrap_or_default(),
            net_ids: expr.map(|e| self.nets_in(e, true)).unwrap_or_default(),
        }
    }

    /// Nets referenced in an expression. Undeclared names become implicit nets
    /// where Verilog allows it (port connections and assignment targets).
    fn nets_in<'a>(
        &mut self,
        node: impl IntoIterator<Item = RefNode<'a>>,
        implicit: bool,
    ) -> Vec<NetId> {
        let mut ids = Vec::new();
        for n in node {
            let name = match n {
                RefNode::HierarchicalIdentifier(x) => text(self.tree, x),
                RefNode::NetIdentifier(x) => text(self.tree, x),
                _ => continue,
            };
            if self.consts.contains(&name) {
                continue;
            }
            let id = match self.net_ids.get(&name) {
                Some(&id) => id,
                None if implicit => self.add_net(name, None, false),
                None => continue,
            };
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids
    }
}

/// Points every instance at its module, creating a `BlackBox` (with ports
/// named after its connections) for each module that has no definition.
fn link_instances(design: &mut Design) {
    let user_count = design.modules.len();
    let mut ids: HashMap<SmolStr, ModuleId> = design
        .modules
        .iter()
        .map(|m| (m.name.clone(), m.id))
        .collect();
    let mut black_boxes: Vec<Module> = Vec::new();
    for inst in design.modules.iter_mut().flat_map(|m| &mut m.instances) {
        let id = *ids.entry(inst.module_name.clone()).or_insert_with(|| {
            let id = ModuleId((user_count + black_boxes.len()) as u32);
            black_boxes.push(Module {
                id,
                name: inst.module_name.clone(),
                kind: ModuleKind::BlackBox,
                params: Vec::new(),
                ports: Vec::new(),
                instances: Vec::new(),
                nets: Vec::new(),
                assigns: Vec::new(),
                source_span: None,
            });
            id
        });
        inst.module_id = id;
        if id.index() < user_count {
            continue;
        }
        let black_box = &mut black_boxes[id.index() - user_count];
        for conn in &inst.connections {
            let name = conn
                .port_name
                .clone()
                .unwrap_or_else(|| format_smolstr!("p{}", conn.port_index));
            if black_box.find_port(&name).is_none() {
                black_box.ports.push(Port {
                    id: PortId(black_box.ports.len() as u32),
                    name,
                    dir: PortDir::InOut,
                    range: None,
                });
            }
        }
    }
    design.modules.extend(black_boxes);
}

fn select_tops(design: &Design, top: Option<&str>) -> Result<Vec<ModuleId>> {
    let user_modules = || {
        design
            .modules
            .iter()
            .filter(|m| m.kind == ModuleKind::UserModule)
    };
    if let Some(name) = top {
        let Some(module) = user_modules().find(|m| m.name == name) else {
            let names: Vec<&str> = user_modules().map(|m| m.name.as_str()).collect();
            bail!(
                "top module `{name}` not found; available modules: {}",
                names.join(", ")
            );
        };
        return Ok(vec![module.id]);
    }
    let instantiated: HashSet<ModuleId> = design
        .modules
        .iter()
        .flat_map(|m| &m.instances)
        .map(|i| i.module_id)
        .collect();
    let tops: Vec<ModuleId> = user_modules()
        .filter(|m| !instantiated.contains(&m.id))
        .map(|m| m.id)
        .collect();
    // Every module is instantiated somewhere (a cycle): offer all of them.
    Ok(if tops.is_empty() {
        user_modules().map(|m| m.id).collect()
    } else {
        tops
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_col_is_one_based_in_bytes() {
        let path = std::env::temp_dir().join(format!("sililand-line-col-{}.v", std::process::id()));
        // Bytes: a b \n ç(2) d \n \n e f, 10 in all.
        fs::write(&path, "ab\nçd\n\nef").unwrap();
        let mut sources = Sources::default();
        let offsets = [0, 1, 2, 3, 5, 6, 7, 8, 10, 99];
        let got: Vec<_> = offsets.map(|o| sources.line_col(&path, o)).into();
        fs::remove_file(&path).unwrap();
        assert_eq!(
            got,
            [
                (1, 1),
                (1, 2),
                (1, 3),
                (2, 1),
                (2, 3),
                (2, 4),
                (3, 1),
                (4, 1),
                (4, 3),
                (4, 3)
            ]
        );
    }
}
