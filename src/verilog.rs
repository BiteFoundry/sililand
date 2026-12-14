use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use smol_str::{SmolStr, SmolStrBuilder, format_smolstr};
use sv_parser::{
    AnsiPortDeclaration, Define, DefineText, Defines, Description, Expression, GateInstantiation,
    ListOfPortConnections, ListOfPorts, Locate, ModuleDeclaration, NamedPortConnection,
    NetPortHeaderOrInterfacePortHeader, NodeEvent, PortDeclaration, PortDirection, RefNode,
    RefNodes, SyntaxTree, parse_sv, unwrap_locate, unwrap_node,
};

use crate::ir::{
    AssignEdge, BitRange, CellLibrary, Design, Diagnostic, GateKind, Instance, InstanceId, Module,
    ModuleId, ModuleKind, Net, NetId, NetKind, Parameter, Port, PortConn, PortDir, PortId,
    SourceSpan,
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
    parse_verilog_with_lib(opts, None)
}

/// Parses Verilog/SystemVerilog files and directories into a [`Design`],
/// optionally resolving undefined standard-cell instances against `lib`.
pub fn parse_verilog_with_lib(
    opts: &ParseOptions,
    lib: Option<Arc<CellLibrary>>,
) -> Result<Design> {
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
    // Instances with a `.*` connection, completed once every module is known.
    let mut wildcards = Vec::new();
    for path in collect_files(&opts.paths)? {
        match parse_sv(&path, &defines, &opts.include_dirs, false, false) {
            Ok((tree, file_defines)) => {
                // Macros persist across files, as in a single compilation unit.
                defines = file_defines;
                extract_modules(&tree, &mut sources, &mut design.modules, &mut wildcards);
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
    link_instances(&mut design, &wildcards);
    if let Some(lib) = lib {
        design.apply_cell_library(lib);
    }
    design.top_modules = select_tops(&design, opts.top.as_deref())?;
    Ok(design)
}

/// `paths` with each directory replaced by the `.v`/`.sv` files under it, sorted.
pub(crate) fn collect_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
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

/// Per file: the path every span shares, line start offsets and byte length,
/// for turning byte offsets into line/column.
#[derive(Default)]
struct Sources(HashMap<PathBuf, (Arc<Path>, Vec<usize>, usize)>);

impl Sources {
    fn file(&mut self, path: &Path) -> &(Arc<Path>, Vec<usize>, usize) {
        if !self.0.contains_key(path) {
            let text = fs::read_to_string(path).unwrap_or_default();
            let starts = std::iter::once(0)
                .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                .collect();
            let index = (Arc::from(path), starts, text.len());
            self.0.insert(path.to_path_buf(), index);
        }
        &self.0[path]
    }

    fn line_col(&mut self, path: &Path, offset: usize) -> (usize, usize) {
        let (_, starts, len) = self.file(path);
        let offset = offset.min(*len);
        let line = starts.partition_point(|&start| start <= offset);
        (line, offset - starts[line - 1] + 1)
    }

    fn span(&mut self, tree: &SyntaxTree, locate: Option<&Locate>) -> Option<SourceSpan> {
        let (file, offset) = tree.get_origin(locate?)?;
        let (line, col) = self.line_col(file, offset);
        Some(SourceSpan {
            file: self.file(file).0.clone(),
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
    let mut words = raw.split_whitespace();
    let mut out = SmolStrBuilder::new();
    out.push_str(words.next().unwrap_or_default());
    for word in words {
        out.push(' ');
        out.push_str(word);
    }
    out.finish()
}

/// Evaluates decimal integers joined by `+`, `-`, unary signs and
/// parentheses, such as `8-1` or `-(2+1)`; anything else is symbolic.
fn eval(expr: &str) -> Option<i32> {
    // A plain (signed) number, the usual case.
    if let Ok(value) = expr.parse() {
        return Some(value);
    }
    let mut rest = expr.as_bytes();
    let value = eval_sum(&mut rest)?;
    if !rest.trim_ascii_start().is_empty() {
        return None;
    }
    i32::try_from(value).ok()
}

/// `term (('+' | '-') term)*`
fn eval_sum(s: &mut &[u8]) -> Option<i64> {
    let mut value = eval_term(s)?;
    loop {
        *s = s.trim_ascii_start();
        let op = match s.first() {
            Some(&op @ (b'+' | b'-')) => op,
            _ => return Some(value),
        };
        *s = &s[1..];
        let rhs = eval_term(s)?;
        value = if op == b'+' {
            value.checked_add(rhs)?
        } else {
            value.checked_sub(rhs)?
        };
    }
}

/// A number, a parenthesized sum, or a signed term.
fn eval_term(s: &mut &[u8]) -> Option<i64> {
    *s = s.trim_ascii_start();
    let (&first, rest) = s.split_first()?;
    match first {
        b'+' => {
            *s = rest;
            eval_term(s)
        }
        b'-' => {
            *s = rest;
            eval_term(s)?.checked_neg()
        }
        b'(' => {
            *s = rest;
            let value = eval_sum(s)?;
            *s = s.trim_ascii_start().strip_prefix(b")")?;
            Some(value)
        }
        _ => {
            let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
            let (number, rest) = s.split_at(digits);
            *s = rest;
            std::str::from_utf8(number).ok()?.parse().ok()
        }
    }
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

fn extract_modules(
    tree: &SyntaxTree,
    sources: &mut Sources,
    modules: &mut Vec<Module>,
    wildcards: &mut Vec<(ModuleId, InstanceId)>,
) {
    // Only top-level declarations are modules of the design; a nested one
    // is local to its parent.
    let Some(RefNode::SourceText(source)) = tree.into_iter().next() else {
        return;
    };
    for description in &source.nodes.2 {
        let Description::ModuleDeclaration(declaration) = description else {
            continue;
        };
        let (node, keyword, name, port_list) = match &**declaration {
            ModuleDeclaration::Ansi(m) => (
                RefNode::ModuleDeclarationAnsi(m),
                &m.nodes.0.nodes.1,
                &m.nodes.0.nodes.3,
                None,
            ),
            ModuleDeclaration::Nonansi(m) => (
                RefNode::ModuleDeclarationNonansi(m),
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
        let later = builder.declarations(node);
        if let Some(list) = port_list {
            builder.order_ports(list);
        }
        builder.connections(later, sources, wildcards);
        modules.push(builder.module);
    }
}

/// The nodes of a module declaration, leaving out the bodies of functions,
/// tasks, procedural blocks and nested modules, whose declarations are local.
fn module_scope<'a>(module: RefNode<'a>) -> impl Iterator<Item = RefNode<'a>> {
    let local = |n: &RefNode| {
        matches!(
            n,
            RefNode::FunctionDeclaration(_)
                | RefNode::TaskDeclaration(_)
                | RefNode::AlwaysConstruct(_)
                | RefNode::InitialConstruct(_)
                | RefNode::FinalConstruct(_)
                | RefNode::ModuleDeclarationAnsi(_)
                | RefNode::ModuleDeclarationNonansi(_)
        )
    };
    // The module itself is the first scope entered: depth 1 is its own scope.
    let mut depth = 0;
    module
        .into_iter()
        .event()
        .filter_map(move |event| match event {
            NodeEvent::Enter(n) if local(&n) => {
                depth += 1;
                None
            }
            NodeEvent::Leave(n) if local(&n) => {
                depth -= 1;
                None
            }
            NodeEvent::Enter(n) if depth == 1 => Some(n),
            _ => None,
        })
}

struct ModuleBuilder<'t> {
    tree: &'t SyntaxTree,
    module: Module,
    net_ids: HashMap<SmolStr, NetId>,
    /// Parameter, localparam, genvar and enum names, which never become nets.
    consts: HashSet<SmolStr>,
}

impl ModuleBuilder<'_> {
    /// Ports, nets and parameters. Returns the instances and assignments, in
    /// source order, for [`Self::connections`] once every net is declared.
    fn declarations<'a>(&mut self, node: RefNode<'a>) -> Vec<RefNode<'a>> {
        let tree = self.tree;
        // ANSI ports without their own header inherit direction and range.
        let mut ansi_dir = PortDir::InOut;
        let mut ansi_range = None;
        let mut later = Vec::new();
        for n in module_scope(node) {
            match n {
                RefNode::ModuleInstantiation(_)
                | RefNode::GateInstantiation(_)
                | RefNode::NetAssignment(_)
                | RefNode::NetDeclAssignment(_) => later.push(n),
                RefNode::AnsiPortDeclaration(p) => {
                    let (has_header, interface) = match p {
                        AnsiPortDeclaration::Net(x) => (
                            x.nodes.0.is_some(),
                            matches!(
                                x.nodes.0,
                                Some(NetPortHeaderOrInterfacePortHeader::InterfacePortHeader(_))
                            ),
                        ),
                        AnsiPortDeclaration::Variable(x) => (x.nodes.0.is_some(), false),
                        AnsiPortDeclaration::Paren(x) => (x.nodes.0.is_some(), false),
                    };
                    if interface {
                        // An interface port has neither a direction nor a range.
                        ansi_dir = PortDir::InOut;
                        ansi_range = None;
                    } else if has_header {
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
                RefNode::GenvarIdentifier(g) => {
                    self.consts.insert(text(tree, g));
                }
                RefNode::EnumNameDeclaration(e) => {
                    self.consts.insert(text(tree, &e.nodes.0));
                }
                _ => {}
            }
        }
        later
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
        let net = self.add_net(name.clone(), range.clone(), true);
        // `reg [3:0] y; output y;`: the width comes from the net declaration.
        let range = range.or_else(|| self.module.nets[net.index()].range.clone());
        let id = PortId(self.module.ports.len() as u32);
        self.module.ports.push(Port {
            id,
            name,
            dir,
            range,
            net_id: Some(net),
        });
    }

    fn add_net(&mut self, name: SmolStr, range: Option<BitRange>, is_port: bool) -> NetId {
        if let Some(&id) = self.net_ids.get(&name) {
            let net = &mut self.module.nets[id.index()];
            net.is_port |= is_port;
            if net.range.is_none() && range.is_some() {
                net.range = range.clone();
                // `output y; reg [3:0] y;`: the port takes the width too.
                if let Some(port) = self.module.ports.iter_mut().find(|p| p.name == name) {
                    port.range = range;
                }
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
            kind: NetKind::Wire,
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
    fn connections(
        &mut self,
        nodes: Vec<RefNode>,
        sources: &mut Sources,
        wildcards: &mut Vec<(ModuleId, InstanceId)>,
    ) {
        let tree = self.tree;
        for n in nodes {
            match n {
                RefNode::ModuleInstantiation(inst) => {
                    let module_name = text(tree, &inst.nodes.0);
                    for hier in inst.nodes.2.contents() {
                        let id = InstanceId(self.module.instances.len() as u32);
                        let mut connections = Vec::new();
                        match &hier.nodes.1.nodes.1 {
                            Some(ListOfPortConnections::Ordered(list)) => {
                                for (i, c) in list.nodes.0.contents().into_iter().enumerate() {
                                    connections.push(self.port_conn(None, i, c.nodes.1.as_ref()));
                                }
                            }
                            Some(ListOfPortConnections::Named(list)) => {
                                for (i, c) in list.nodes.0.contents().into_iter().enumerate() {
                                    let c = match c {
                                        NamedPortConnection::Identifier(c) => c,
                                        // Completed by `link_instances`.
                                        NamedPortConnection::Asterisk(_) => {
                                            wildcards.push((self.module.id, id));
                                            continue;
                                        }
                                    };
                                    let name = text(tree, &c.nodes.2);
                                    connections.push(match &c.nodes.3 {
                                        Some(paren) => {
                                            self.port_conn(Some(name), i, paren.nodes.1.as_ref())
                                        }
                                        // `.clk` is `.clk(clk)` without an implicit net.
                                        None => PortConn {
                                            port_name: Some(name.clone()),
                                            port_index: i,
                                            net_ids: self
                                                .net_named(name.clone(), false)
                                                .into_iter()
                                                .collect(),
                                            expr: name,
                                        },
                                    });
                                }
                            }
                            None => {}
                        }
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
                RefNode::GateInstantiation(g) => self.gates(g, sources),
                RefNode::NetAssignment(a) => self.assign((&a.nodes.0).into(), (&a.nodes.2).into()),
                // `wire w = a & b;`
                RefNode::NetDeclAssignment(a) => {
                    if let Some((_, rhs)) = &a.nodes.2 {
                        self.assign((&a.nodes.0).into(), rhs.into());
                    }
                }
                _ => {}
            }
        }
    }

    fn assign(&mut self, lhs: RefNode, rhs: RefNode) {
        let edge = AssignEdge {
            lhs_expr: text(self.tree, vec![lhs.clone()]),
            rhs_expr: text(self.tree, vec![rhs.clone()]),
            lhs_nets: self.nets_in(lhs, true),
            rhs_nets: self.nets_in(rhs, false),
        };
        self.module.assigns.push(edge);
    }

    /// Built-in gates, connected by position: `and (y, a, b)` has its output
    /// first, `buf (y1, y2, a)` its input last.
    fn gates(&mut self, g: &GateInstantiation, sources: &mut Sources) {
        let tree = self.tree;
        let (gate, instances): (SmolStr, Vec<RefNode>) = match g {
            GateInstantiation::NInput(g) => (
                text(tree, &g.nodes.0),
                g.nodes
                    .3
                    .contents()
                    .into_iter()
                    .map(RefNode::from)
                    .collect(),
            ),
            GateInstantiation::NOutput(g) => (
                text(tree, &g.nodes.0),
                g.nodes
                    .3
                    .contents()
                    .into_iter()
                    .map(RefNode::from)
                    .collect(),
            ),
            _ => return,
        };
        for inst in instances {
            let id = InstanceId(self.module.instances.len() as u32);
            let mut name = None;
            let mut connections = Vec::new();
            for n in inst.clone() {
                match n {
                    RefNode::NameOfInstance(x) => name = Some(text(tree, x)),
                    RefNode::OutputTerminal(_) | RefNode::InputTerminal(_) => {
                        connections.push(PortConn {
                            port_name: None,
                            port_index: connections.len(),
                            expr: text(tree, vec![n.clone()]),
                            net_ids: self.nets_in(n, true),
                        });
                    }
                    _ => {}
                }
            }
            self.module.instances.push(Instance {
                id,
                // Like Yosys cells, unnamed gates get a name no identifier has.
                name: name.unwrap_or_else(|| format_smolstr!("${gate}_{}", id.0)),
                module_name: gate.clone(),
                // Resolved in `link_instances`.
                module_id: ModuleId(0),
                connections,
                source_span: sources.span(tree, unwrap_locate!(inst)),
            });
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
            if let Some(id) = self.net_named(name, implicit)
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        ids
    }

    /// The net called `name`, made implicitly if `implicit` and undeclared.
    fn net_named(&mut self, name: SmolStr, implicit: bool) -> Option<NetId> {
        if self.consts.contains(&name) {
            return None;
        }
        match self.net_ids.get(&name) {
            Some(&id) => Some(id),
            None if implicit => Some(self.add_net(name, None, false)),
            None => None,
        }
    }
}

/// Points every instance at its module, creating a `BlackBox` (with ports
/// named after its connections) for each module that has no definition and a
/// `PrimitiveGate` per built-in gate and terminal count. Then connects the
/// ports a `.*` in `wildcards` leaves out to the parent's nets of that name.
fn link_instances(design: &mut Design, wildcards: &[(ModuleId, InstanceId)]) {
    let user_count = design.modules.len();
    // Gates are told apart by terminal count too.
    let mut ids: HashMap<(SmolStr, Option<usize>), ModuleId> = design
        .modules
        .iter()
        .map(|m| ((m.name.clone(), None), m.id))
        .collect();
    // Each leaf with the port names a black box already has.
    let mut leaves: Vec<(Module, HashSet<SmolStr>)> = Vec::new();
    for inst in design.modules.iter_mut().flat_map(|m| &mut m.instances) {
        let gate = gate_kind(&inst.module_name);
        let terminals = inst.connections.len();
        let key = (inst.module_name.clone(), gate.map(|_| terminals));
        let id = *ids.entry(key).or_insert_with(|| {
            let id = ModuleId((user_count + leaves.len()) as u32);
            let leaf = Module {
                id,
                name: inst.module_name.clone(),
                kind: gate.map_or(ModuleKind::BlackBox, ModuleKind::PrimitiveGate),
                params: Vec::new(),
                ports: match gate {
                    Some(_) => gate_ports(&inst.module_name, terminals),
                    None => Vec::new(),
                },
                instances: Vec::new(),
                nets: Vec::new(),
                assigns: Vec::new(),
                source_span: None,
            };
            leaves.push((leaf, HashSet::new()));
            id
        });
        inst.module_id = id;
        if id.index() < user_count || gate.is_some() {
            continue;
        }
        let (black_box, names) = &mut leaves[id.index() - user_count];
        for conn in &inst.connections {
            let name = conn
                .port_name
                .clone()
                .unwrap_or_else(|| format_smolstr!("p{}", conn.port_index));
            if names.insert(name.clone()) {
                black_box.ports.push(Port {
                    id: PortId(black_box.ports.len() as u32),
                    name,
                    dir: PortDir::InOut,
                    range: None,
                    net_id: None,
                });
            }
        }
    }
    design
        .modules
        .extend(leaves.into_iter().map(|(leaf, _)| leaf));

    for &(parent, id) in wildcards {
        let module = design.module(parent);
        let inst = module.instance(id);
        let target = design.module(inst.module_id);
        // A black box has no ports beyond the named connections.
        if target.kind != ModuleKind::UserModule {
            continue;
        }
        let named = |port: &SmolStr| {
            inst.connections
                .iter()
                .any(|c| c.port_name.as_ref() == Some(port))
        };
        let implied: Vec<PortConn> = target
            .ports
            .iter()
            .filter(|p| !named(&p.name))
            .filter_map(|p| Some((p.name.clone(), module.find_net(&p.name)?)))
            .enumerate()
            .map(|(k, (name, net))| PortConn {
                port_name: Some(name.clone()),
                port_index: inst.connections.len() + k,
                expr: name,
                net_ids: vec![net],
            })
            .collect();
        design.modules[parent.index()].instances[id.index()]
            .connections
            .extend(implied);
    }
}

/// The kinds of the built-in gates. `buf` has no symbol of its own and keeps
/// its name on a generic cell.
fn gate_kind(name: &str) -> Option<GateKind> {
    Some(match name {
        "and" => GateKind::And,
        "or" => GateKind::Or,
        "xor" => GateKind::Xor,
        "not" => GateKind::Not,
        "nand" => GateKind::Nand,
        "nor" => GateKind::Nor,
        "xnor" => GateKind::Xnor,
        "buf" => GateKind::Other,
        _ => return None,
    })
}

/// `Y, A0, A1, ...`, or `Y0, Y1, ..., A` for `buf` and `not`.
fn gate_ports(gate: &str, terminals: usize) -> Vec<Port> {
    let numbered =
        |prefix, dir| (0..terminals - 1).map(move |i| (format_smolstr!("{prefix}{i}"), dir));
    let ports: Vec<(SmolStr, PortDir)> = if matches!(gate, "buf" | "not") {
        numbered("Y", PortDir::Output)
            .chain([("A".into(), PortDir::Input)])
            .collect()
    } else {
        [("Y".into(), PortDir::Output)]
            .into_iter()
            .chain(numbered("A", PortDir::Input))
            .collect()
    };
    (ports.into_iter().enumerate())
        .map(|(i, (name, dir))| Port {
            id: PortId(i as u32),
            name,
            dir,
            range: None,
            net_id: None,
        })
        .collect()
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
    fn eval_takes_signs_and_parentheses_over_the_whole_input() {
        for (expr, value) in [
            ("8-1", Some(7)),
            ("-1", Some(-1)),
            ("+4", Some(4)),
            ("-(2+1)", Some(-3)),
            ("(8 - 1) + -2", Some(5)),
            ("((3))", Some(3)),
            ("2147483648-1", Some(i32::MAX)),
            ("-2147483648", Some(i32::MIN)),
            ("2147483648", None),
            ("99999999999999999999", None),
            ("WIDTH-1", None),
            ("3*2", None),
            ("8-1)", None),
            ("(8-1", None),
            ("1 2", None),
            ("4'd3", None),
            ("", None),
        ] {
            assert_eq!(eval(expr), value, "{expr}");
        }
    }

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
