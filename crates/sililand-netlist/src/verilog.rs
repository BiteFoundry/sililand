use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::BuildHasher;
#[cfg(feature = "sv-parser")]
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, bail};
use hashbrown::HashTable;
use smol_str::{SmolStr, SmolStrBuilder, format_smolstr};
#[cfg(feature = "sv-parser")]
use sv_parser::{
    AnsiPortDeclaration, Define, DefineText, Defines, Description, Expression, GateInstantiation,
    ListOfPortConnections, ListOfPorts, Locate, ModuleDeclaration, NamedPortConnection,
    NetPortHeaderOrInterfacePortHeader, NetType, NodeEvent, PortDeclaration, PortDirection,
    RefNode, RefNodes, SyntaxTree, parse_sv, parse_sv_str, unwrap_locate, unwrap_node,
};

#[cfg(feature = "sv-parser")]
use sililand_core::io::read_to_string_maybe_gz;
use sililand_core::io::{effective_extension, install_read_counter, is_gz, read_counter, strip_gz};
#[cfg(feature = "sv-parser")]
use sililand_core::ir::{AssignEdge, Instance, Parameter};
use sililand_core::ir::{
    BitRange, CellLibrary, Design, Diagnostic, GateKind, InstanceId, Module, ModuleId, ModuleKind,
    Net, NetId, NetKind, Port, PortConn, PortDir, PortId, SimMetadata, SourceSpan,
};

mod fast;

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
///
/// Without the `sv-parser` feature only structural netlists are read: a
/// `define macro or a file outside that subset is an error.
pub fn parse_verilog(opts: &ParseOptions) -> Result<Design> {
    parse_verilog_with_lib(opts, None)
}

/// Parses Verilog/SystemVerilog files and directories into a [`Design`],
/// resolving instances of undefined modules that `lib` has as its cells.
pub fn parse_verilog_with_lib(
    opts: &ParseOptions,
    lib: Option<Arc<CellLibrary>>,
) -> Result<Design> {
    parse_files(opts, lib, true)
}

/// [`parse_verilog_with_lib`], also recording in `meta.behavioral_modules` the
/// modules with `always`/`initial` code, which the simulator refuses.
pub fn parse_verilog_with_sim_meta(
    opts: &ParseOptions,
    lib: Option<Arc<CellLibrary>>,
    meta: &mut SimMetadata,
) -> Result<Design> {
    let w = sililand_core::worker_budget();
    parse_files_meta(opts, lib, true, w, &mut meta.behavioral_modules)
}

fn parse_files(opts: &ParseOptions, lib: Option<Arc<CellLibrary>>, fast: bool) -> Result<Design> {
    let w = sililand_core::worker_budget();
    parse_files_meta(opts, lib, fast, w, &mut HashSet::new())
}

/// [`parse_verilog_with_lib`], trying the [`fast`] path on each file first
/// when `fast`. The fast path takes no macro, so the files it leaves to
/// sv-parser get the macros of every file before them. It never accepts
/// `always`/`initial`, so only sv-parser runs add to `behavioral`.
///
/// With `w > 1` threads and several files, the fast path reads them all at
/// once first; the files it leaves then go to sv-parser in order here.
fn parse_files_meta(
    opts: &ParseOptions,
    lib: Option<Arc<CellLibrary>>,
    fast: bool,
    w: usize,
    #[cfg_attr(not(feature = "sv-parser"), expect(unused))] behavioral: &mut HashSet<SmolStr>,
) -> Result<Design> {
    #[cfg(not(feature = "sv-parser"))]
    if !opts.defines.is_empty() {
        bail!("`define macros require the `sv-parser` feature");
    }
    #[cfg(feature = "sv-parser")]
    let mut defines: Defines = opts
        .defines
        .iter()
        .map(|(name, value)| {
            let text = value.clone().map(|v| DefineText::new(v, None));
            (name.clone(), Some(Define::new(name.clone(), vec![], text)))
        })
        .collect();
    let mut design = Design::default();
    #[cfg(feature = "sv-parser")]
    let mut sources = Sources::default();
    // Instances with a `.*` connection, completed once every module is known.
    #[cfg(feature = "sv-parser")]
    let mut wildcards = Vec::new();
    #[cfg(feature = "sv-parser")]
    let mut used_sv_parser = false;
    let (files, twins) = collect_sources(&opts.paths, true)?;
    for gz in twins {
        let message = format!(
            "skipped; reading the plain {} instead",
            strip_gz(&gz).display()
        );
        design.diagnostics.push(Diagnostic {
            file: gz,
            line: None,
            col: None,
            message,
        });
    }
    let mut ahead = if fast && files.len() >= 2 && w > 1 {
        fast_parse_all(&files, w)
    } else {
        Vec::new()
    }
    .into_iter();
    for path in files {
        if fast && let Some(modules) = ahead.next().unwrap_or_else(|| fast_parse(&path)) {
            // Numbered from 0 within their file.
            for mut m in modules {
                m.id = ModuleId(design.modules.len() as u32);
                design.modules.push(m);
            }
            continue;
        }
        #[cfg(not(feature = "sv-parser"))]
        bail!(
            "{}: could not parse structural Verilog. Check the input or enable `sv-parser` for RTL.",
            path.display()
        );
        #[cfg(feature = "sv-parser")]
        {
            used_sv_parser = true;
            note_sv_parser_run();
            // A compressed file's text is indexed under its own path first, so
            // spans never reopen it from disk.
            let parsed = match sv_parser_text(&path, SV_PARSER_LIMIT)? {
                Some(src) => {
                    sources.insert_str(&path, &src);
                    parse_sv_str(&src, &path, &defines, &opts.include_dirs, false, false)
                }
                None => parse_sv(&path, &defines, &opts.include_dirs, false, false),
            };
            match parsed {
                Ok((tree, file_defines)) => {
                    // Macros persist across files, as in a single compilation unit.
                    defines = file_defines;
                    let modules = &mut design.modules;
                    extract_modules(&tree, &mut sources, modules, &mut wildcards, behavioral);
                }
                Err(err) => design
                    .diagnostics
                    .push(diagnostic(&path, err, &mut sources)),
            }
        }
    }
    #[cfg(feature = "sv-parser")]
    if used_sv_parser {
        clear_packrat_cache();
    }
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
    check_ids(&design.modules)?;
    #[cfg(feature = "sv-parser")]
    link_instances(&mut design, &wildcards, lib.as_deref());
    #[cfg(not(feature = "sv-parser"))]
    link_instances(&mut design, &[], lib.as_deref());
    design.cell_lib = lib;
    design.top_modules = select_tops(&design, opts.top.as_deref())?;
    Ok(design)
}

/// The modules the [`fast`] path reads from `path`, or `None` for sv-parser:
/// the modules it read before it gave up are dropped.
fn fast_parse(path: &Path) -> Option<Vec<Module>> {
    let mut modules = Vec::new();
    (fast::try_parse_file(path, &mut modules) == fast::FastOutcome::Parsed).then_some(modules)
}

/// [`fast_parse`] of every file on `w` threads, the caller and `w - 1`
/// scoped ones, each taking the next file. Their reads count on the
/// caller's read counter.
fn fast_parse_all(files: &[PathBuf], w: usize) -> Vec<Option<Vec<Module>>> {
    // Taken here: a new thread starts without the caller's counter.
    let counter = read_counter();
    let next = AtomicUsize::new(0);
    let slots: Vec<OnceLock<_>> = files.iter().map(|_| OnceLock::new()).collect();
    let run = || {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(path) = files.get(i) else { break };
            let _ = slots[i].set(fast_parse(path));
        }
    };
    std::thread::scope(|s| {
        for _ in 1..w.min(files.len()) {
            let counter = counter.clone();
            s.spawn(move || {
                let _counted = counter.map(install_read_counter);
                run();
            });
        }
        run();
    });
    slots
        .into_iter()
        .map(|slot| slot.into_inner().flatten())
        .collect()
}

/// Parses a single self-contained Verilog/SystemVerilog source string in memory
/// with zero disk reads (`ignore_include = true`), using `name` as the virtual
/// filename in [`SourceSpan`]s and diagnostics.
pub fn parse_verilog_str(src: &str, name: &str, lib: Option<Arc<CellLibrary>>) -> Result<Design> {
    parse_str(src, name, lib, true)
}

/// [`parse_verilog_str`], also recording behavioral modules in `meta`.
pub fn parse_verilog_str_with_sim_meta(
    src: &str,
    name: &str,
    lib: Option<Arc<CellLibrary>>,
    meta: &mut SimMetadata,
) -> Result<Design> {
    parse_strs_meta(&[(name, src)], lib, true, &mut meta.behavioral_modules)
}

/// Parses several self-contained sources in memory, in order, as one
/// compilation unit with zero disk reads (`ignore_include = true`), the way
/// [`parse_verilog`] reads the same files from disk: macros carry into the
/// next source, and each source's [`SourceSpan`]s and line numbers name it.
///
/// Each element is `(name, src)`: the virtual filename first, the reverse
/// of [`parse_verilog_str`]'s `(src, name)`. Unlike a directory load, a
/// source that fails to parse is an error, as with [`parse_verilog_str`].
pub fn parse_verilog_strs(files: &[(&str, &str)], lib: Option<Arc<CellLibrary>>) -> Result<Design> {
    parse_strs_meta(files, lib, true, &mut HashSet::new())
}

/// [`parse_verilog_strs`], also recording behavioral modules in `meta`.
pub fn parse_verilog_strs_with_sim_meta(
    files: &[(&str, &str)],
    lib: Option<Arc<CellLibrary>>,
    meta: &mut SimMetadata,
) -> Result<Design> {
    parse_strs_meta(files, lib, true, &mut meta.behavioral_modules)
}

fn parse_str(src: &str, name: &str, lib: Option<Arc<CellLibrary>>, fast: bool) -> Result<Design> {
    parse_strs_meta(&[(name, src)], lib, fast, &mut HashSet::new())
}

/// [`parse_verilog_strs`], trying the [`fast`] path on each source first
/// when `fast`, as [`parse_files_meta`] does.
fn parse_strs_meta(
    files: &[(&str, &str)],
    lib: Option<Arc<CellLibrary>>,
    fast: bool,
    #[cfg_attr(not(feature = "sv-parser"), expect(unused))] behavioral: &mut HashSet<SmolStr>,
) -> Result<Design> {
    let mut design = Design::default();
    #[cfg(feature = "sv-parser")]
    let mut sources = Sources::default();
    #[cfg(feature = "sv-parser")]
    let mut defines = Defines::new();
    #[cfg(feature = "sv-parser")]
    let mut wildcards = Vec::new();
    #[cfg(feature = "sv-parser")]
    let mut used_sv_parser = false;
    for &(name, src) in files {
        let path = Path::new(name);
        if fast {
            let start = design.modules.len();
            match fast::try_parse_str(src, path, &mut design.modules) {
                fast::FastOutcome::Parsed => continue,
                // Only this source's modules go; earlier ones keep theirs.
                fast::FastOutcome::Fallback => design.modules.truncate(start),
            }
        }
        #[cfg(not(feature = "sv-parser"))]
        bail!(
            "{}: could not parse structural Verilog. Check the input or enable `sv-parser` for RTL.",
            path.display()
        );
        #[cfg(feature = "sv-parser")]
        {
            used_sv_parser = true;
            sources.insert_str(path, src);
            note_sv_parser_run();
            match sv_parser::parse_sv_str(src, path, &defines, &[] as &[PathBuf], true, false) {
                Ok((tree, file_defines)) => {
                    defines = file_defines;
                    let modules = &mut design.modules;
                    extract_modules(&tree, &mut sources, modules, &mut wildcards, behavioral);
                }
                Err(err) => {
                    let diag = diagnostic(path, err, &mut sources);
                    clear_packrat_cache();
                    bail!("{}", describe(&diag));
                }
            }
        }
    }
    #[cfg(feature = "sv-parser")]
    if used_sv_parser {
        clear_packrat_cache();
    }
    if design.modules.is_empty() {
        let names: Vec<&str> = files.iter().map(|&(name, _)| name).collect();
        bail!(
            "no Verilog modules could be parsed from {}",
            names.join(", ")
        );
    }
    check_ids(&design.modules)?;
    #[cfg(feature = "sv-parser")]
    link_instances(&mut design, &wildcards, lib.as_deref());
    #[cfg(not(feature = "sv-parser"))]
    link_instances(&mut design, &[], lib.as_deref());
    design.cell_lib = lib;
    design.top_modules = select_tops(&design, None)?;
    Ok(design)
}

/// Parsing an empty string clears sv-parser's thread-local packrat cache,
/// which otherwise keeps ~160 MB alive after a large design.
#[cfg(feature = "sv-parser")]
fn clear_packrat_cache() {
    note_sv_parser_run();
    let _ = sv_parser::parse_sv_str(
        "",
        Path::new(""),
        &HashMap::new(),
        &[] as &[PathBuf],
        false,
        false,
    );
}

#[cfg(all(test, feature = "sv-parser"))]
thread_local!(static SV_PARSER_RUNS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

/// Counts sv-parser runs on this thread, for tests to tell the fast path was taken.
#[cfg(feature = "sv-parser")]
fn note_sv_parser_run() {
    #[cfg(test)]
    SV_PARSER_RUNS.with(|runs| runs.set(runs.get() + 1));
}

/// Bytes of text sv-parser reads at most from one file: it holds all of it
/// and a syntax tree many times its size.
#[cfg(feature = "sv-parser")]
const SV_PARSER_LIMIT: u64 = 100 << 20;

/// The text of compressed `path`, decompressed once for sv-parser to index
/// and parse, or `None` for a plain file it reads itself. A file of more
/// than `limit` bytes of text, on disk or decompressed, is an error.
#[cfg(feature = "sv-parser")]
fn sv_parser_text(path: &Path, limit: u64) -> Result<Option<String>> {
    let too_large = || {
        anyhow::anyhow!(
            "{}: more than {limit} bytes of text for sv-parser; split the file or write it as a structural netlist",
            path.display()
        )
    };
    if !is_gz(path) {
        // A file that cannot be read is sv-parser's diagnostic.
        if fs::metadata(path).is_ok_and(|m| m.len() > limit) {
            return Err(too_large());
        }
        return Ok(None);
    }
    let mut bytes = Vec::new();
    sililand_core::io::open_tracked(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .with_context(|| format!("cannot read {}", path.display()))?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    let text = String::from_utf8(bytes)
        .with_context(|| format!("cannot read {}: not UTF-8", path.display()))?;
    Ok(Some(text))
}

/// Errs when an ID would not fit in its `u32`: a module with more nets,
/// ports, instances or connections than that, or more modules and instances
/// in all, each of which may get a leaf with a port per connection. Checked
/// before anything relies on the IDs the parsers numbered the items with.
fn check_ids(modules: &[Module]) -> Result<()> {
    let fits = |n: usize| u32::try_from(n).is_ok();
    let mut leaves = modules.len();
    for m in modules {
        let connections = m.instances.iter().map(|i| i.connections.len()).sum();
        leaves = leaves.saturating_add(m.instances.len());
        if ![m.nets.len(), m.ports.len(), m.instances.len(), connections]
            .into_iter()
            .all(fits)
        {
            bail!(
                "module `{}` has more than {} nets, ports, instances or connections",
                m.name,
                u32::MAX
            );
        }
    }
    if !fits(leaves) {
        bail!(
            "the design has more than {} modules and instances",
            u32::MAX
        );
    }
    Ok(())
}

/// Pushes `id` unless `ids` has it already, which `seen` tells once `ids`
/// holds more than 32.
pub(crate) fn push_new(ids: &mut Vec<NetId>, seen: &mut foldhash::HashSet<NetId>, id: NetId) {
    let new = if ids.len() <= 32 {
        !ids.contains(&id)
    } else {
        if seen.is_empty() {
            seen.extend(ids.iter().copied());
        }
        seen.insert(id)
    };
    if new {
        ids.push(id);
    }
}

/// `paths` with each directory replaced by the `.v`/`.sv`/`.vg` files under it, sorted.
pub fn collect_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    Ok(collect_sources(paths, false)?.0)
}

/// [`collect_files`], with `gz` also taking `.v.gz`/`.sv.gz`/`.vg.gz` from
/// directories (for sililand's own parser, not external tools); a compressed
/// file beside its plain twin is left out and returned second.
fn collect_sources(paths: &[PathBuf], gz: bool) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let (mut files, mut twins) = (Vec::new(), Vec::new());
    for path in paths {
        if path.is_dir() {
            let mut found = Vec::new();
            walk_dir(path, &mut found, gz)?;
            found.sort();
            let twin = |p: &PathBuf| {
                is_gz(p) && found.binary_search_by(|f| (**f).cmp(&strip_gz(p))).is_ok()
            };
            let (skip, keep): (Vec<_>, Vec<_>) = found.iter().cloned().partition(twin);
            files.extend(keep);
            twins.extend(skip);
        } else {
            files.push(path.clone());
        }
    }
    Ok((files, twins))
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>, gz: bool) -> Result<()> {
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
                walk_dir(&path, out, gz)?;
            }
        } else if (gz || !is_gz(&path))
            && matches!(effective_extension(&path), Some("v" | "sv" | "vg"))
        {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(feature = "sv-parser")]
fn index_text(path: &Path, text: &str) -> (Arc<Path>, Vec<usize>, usize) {
    let starts = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    (Arc::from(path), starts, text.len())
}

/// Per file: the path every span shares, line start offsets and byte length,
/// for turning byte offsets into line/column.
#[cfg(feature = "sv-parser")]
#[derive(Default)]
struct Sources(HashMap<PathBuf, (Arc<Path>, Vec<usize>, usize)>);

#[cfg(feature = "sv-parser")]
impl Sources {
    fn insert_str(&mut self, path: &Path, text: &str) {
        self.0.insert(path.to_path_buf(), index_text(path, text));
    }

    fn file(&mut self, path: &Path) -> &(Arc<Path>, Vec<usize>, usize) {
        if !self.0.contains_key(path) {
            let text = read_to_string_maybe_gz(path).unwrap_or_default();
            self.0.insert(path.to_path_buf(), index_text(path, &text));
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

#[cfg(feature = "sv-parser")]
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
#[cfg(feature = "sv-parser")]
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

/// [`text`] with escaped identifiers made plain: `\u_alu/U1 ` is `u_alu/U1`
/// and `{a, \q[0] }` is `{a, q[0]}`. Allocates only when there is a `\`.
#[cfg(feature = "sv-parser")]
fn ident<'a>(tree: &SyntaxTree, nodes: impl Into<RefNodes<'a>>) -> SmolStr {
    unescape(text(tree, nodes))
}

/// The escaped identifiers in whitespace-collapsed `text` made plain, as [`ident`].
fn unescape(text: SmolStr) -> SmolStr {
    if !text.contains('\\') {
        return text;
    }
    let mut out = SmolStrBuilder::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        // The name runs to the space ending it, which goes too before punctuation.
        let name = &rest[at + 1..];
        let end = name.find(' ').unwrap_or(name.len());
        out.push_str(&name[..end]);
        rest = &name[end..];
        if let Some(after) = rest.strip_prefix(' ')
            && after.starts_with([',', ')', '}', ']', '[', '.'])
        {
            rest = after;
        }
    }
    out.push_str(rest);
    out.finish()
}

/// The kind of the first net type under `node`: `supply0`, `supply1`, `tri*`.
#[cfg(feature = "sv-parser")]
fn net_kind<'a>(node: impl IntoIterator<Item = RefNode<'a>>) -> NetKind {
    match unwrap_node!(node, NetType) {
        Some(RefNode::NetType(NetType::Supply0(_))) => NetKind::Supply0,
        Some(RefNode::NetType(NetType::Supply1(_))) => NetKind::Supply1,
        Some(RefNode::NetType(
            NetType::Tri(_)
            | NetType::Triand(_)
            | NetType::Trior(_)
            | NetType::Trireg(_)
            | NetType::Tri0(_)
            | NetType::Tri1(_),
        )) => NetKind::Tri,
        _ => NetKind::Wire,
    }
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
#[cfg(feature = "sv-parser")]
fn packed_range<'a>(
    tree: &SyntaxTree,
    node: impl IntoIterator<Item = RefNode<'a>>,
) -> Option<BitRange> {
    let range = node.into_iter().find_map(|n| match n {
        RefNode::PackedDimensionRange(r) => Some(r),
        _ => None,
    })?;
    let (msb, _, lsb) = &range.nodes.0.nodes.1.nodes;
    Some(bit_range(&text(tree, msb), &text(tree, lsb)))
}

/// `[msb:lsb]` from its bounds' source text: numbers when both evaluate.
fn bit_range(msb: &str, lsb: &str) -> BitRange {
    match (eval(msb), eval(lsb)) {
        (Some(m), Some(l)) => BitRange::numeric(m, l),
        (m, l) => BitRange {
            msb: m,
            lsb: l,
            expr: Some(format_smolstr!("{msb}:{lsb}")),
        },
    }
}

#[cfg(feature = "sv-parser")]
fn extract_modules(
    tree: &SyntaxTree,
    sources: &mut Sources,
    modules: &mut Vec<Module>,
    wildcards: &mut Vec<(ModuleId, InstanceId)>,
    behavioral: &mut HashSet<SmolStr>,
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
        let mut builder = ModuleBuilder::new(
            tree,
            ModuleId(modules.len() as u32),
            ident(tree, name),
            sources.span(tree, unwrap_locate!(keyword)),
        );
        let procedural = |n| {
            matches!(
                n,
                RefNode::AlwaysConstruct(_) | RefNode::InitialConstruct(_)
            )
        };
        if node.clone().into_iter().any(procedural) {
            behavioral.insert(builder.module.name.clone());
        }
        let later = builder.declarations(node);
        if let Some(list) = port_list {
            builder.order_ports(list);
        }
        builder.connections(later, sources, wildcards);
        modules.push(builder.finish());
    }
}

/// The nodes of a module declaration, leaving out the bodies of functions,
/// tasks, procedural blocks and nested modules, whose declarations are local.
#[cfg(feature = "sv-parser")]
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

/// A module under construction. Declarations merge the same way whether they
/// come from an sv-parser tree or, with `fast::Refs` in `tree`, from the [`fast`] path.
struct ModuleBuilder<T> {
    tree: T,
    module: Module,
    net_ids: NetIndex,
    /// Parameter, localparam, genvar and enum names, which never become nets.
    consts: HashSet<SmolStr>,
    /// Each port's position by name, kept once there are more than 32.
    port_at: foldhash::HashMap<SmolStr, usize>,
}

/// Net IDs by name. It holds IDs only and hashes the names in
/// `module.nets`, so each name is stored once.
#[derive(Default)]
struct NetIndex {
    table: HashTable<NetId>,
    hasher: foldhash::fast::RandomState,
}

impl NetIndex {
    fn get(&self, nets: &[Net], name: &str) -> Option<NetId> {
        let hash = self.hasher.hash_one(name);
        (self.table.find(hash, |id| nets[id.index()].name == name)).copied()
    }

    /// Indexes the last of `nets`, whose name no other net has.
    fn push(&mut self, nets: &[Net]) {
        let hash = |id: &NetId| self.hasher.hash_one(nets[id.index()].name.as_str());
        let id = nets[nets.len() - 1].id;
        self.table.insert_unique(hash(&id), id, hash);
    }
}

#[cfg(feature = "sv-parser")]
impl ModuleBuilder<&SyntaxTree> {
    /// Ports, nets and parameters. Returns the instances and assignments, in
    /// source order, for [`Self::connections`] once every net is declared.
    fn declarations<'a>(&mut self, node: RefNode<'a>) -> Vec<RefNode<'a>> {
        let tree = self.tree;
        // ANSI ports without their own header inherit direction, range and kind.
        let mut ansi_dir = PortDir::InOut;
        let mut ansi_range = None;
        let mut ansi_kind = NetKind::Wire;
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
                        ansi_kind = NetKind::Wire;
                    } else if has_header {
                        if let Some(RefNode::PortDirection(d)) = unwrap_node!(p, PortDirection) {
                            ansi_dir = match d {
                                PortDirection::Input(_) => PortDir::Input,
                                PortDirection::Output(_) => PortDir::Output,
                                PortDirection::Inout(_) | PortDirection::Ref(_) => PortDir::InOut,
                            };
                        }
                        ansi_range = packed_range(tree, p);
                        ansi_kind = net_kind(p);
                    }
                    if let Some(RefNode::PortIdentifier(name)) = unwrap_node!(p, PortIdentifier) {
                        self.add_port(ident(tree, name), ansi_dir, ansi_range.clone(), ansi_kind);
                    }
                }
                RefNode::PortDeclaration(p) => {
                    let dir = match p {
                        PortDeclaration::Input(_) => PortDir::Input,
                        PortDeclaration::Output(_) => PortDir::Output,
                        PortDeclaration::Inout(_) => PortDir::InOut,
                        _ => continue,
                    };
                    let (range, kind) = (packed_range(tree, p), net_kind(p));
                    for n in p {
                        if let RefNode::PortIdentifier(name) = n {
                            self.add_port(ident(tree, name), dir, range.clone(), kind);
                        }
                    }
                }
                RefNode::NetDeclaration(d) => {
                    let (range, kind) = (packed_range(tree, d), net_kind(d));
                    for n in d {
                        if let RefNode::NetIdentifier(name) = n {
                            self.add_net(ident(tree, name), range.clone(), false, kind);
                        }
                    }
                }
                RefNode::DataDeclarationVariable(d) => {
                    let range = packed_range(tree, d);
                    for n in d {
                        if let RefNode::VariableIdentifier(name) = n {
                            self.add_net(ident(tree, name), range.clone(), false, NetKind::Wire);
                        }
                    }
                }
                RefNode::ParameterDeclaration(p) => self.add_params(p),
                // `#(WIDTH = 8)`: parameter port list without the `parameter` keyword.
                RefNode::ParameterPortListAssignment(p) => self.add_params(&p.nodes.1.nodes.1.0),
                RefNode::ParamAssignment(a) => {
                    self.consts.insert(ident(tree, &a.nodes.0));
                }
                RefNode::GenvarIdentifier(g) => {
                    self.consts.insert(ident(tree, g));
                }
                RefNode::EnumNameDeclaration(e) => {
                    self.consts.insert(ident(tree, &e.nodes.0));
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
                    name: ident(self.tree, &a.nodes.0),
                    default: a.nodes.2.as_ref().map(|(_, value)| text(self.tree, value)),
                });
            }
        }
    }

    /// Non-ANSI modules: port order comes from the header list, not the declarations.
    fn order_ports(&mut self, list: &ListOfPorts) {
        let tree = self.tree;
        let order: Vec<SmolStr> = list
            .into_iter()
            .filter_map(|n| match n {
                RefNode::PortIdentifier(name) => Some(ident(tree, name)),
                _ => None,
            })
            .collect();
        self.sort_ports(&order);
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
                    let module_name = ident(tree, &inst.nodes.0);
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
                                    let name = ident(tree, &c.nodes.2);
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
                            name: ident(tree, &hier.nodes.0),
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
            lhs_expr: ident(self.tree, vec![lhs.clone()]),
            rhs_expr: ident(self.tree, vec![rhs.clone()]),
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
                    RefNode::NameOfInstance(x) => name = Some(ident(tree, x)),
                    RefNode::OutputTerminal(_) | RefNode::InputTerminal(_) => {
                        connections.push(PortConn {
                            port_name: None,
                            port_index: connections.len(),
                            expr: ident(tree, vec![n.clone()]),
                            net_ids: self.nets_in(n, true),
                        });
                    }
                    _ => {}
                }
            }
            self.module.instances.push(Instance {
                id,
                // Like Yosys cells, unnamed gates get a name no identifier has.
                name: name.unwrap_or_else(|| unnamed_gate(&gate, id)),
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
            expr: expr.map(|e| ident(self.tree, e)).unwrap_or_default(),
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
        let tree = self.tree;
        let names = node.into_iter().filter_map(|n| match n {
            RefNode::HierarchicalIdentifier(x) => Some(ident(tree, x)),
            RefNode::NetIdentifier(x) => Some(ident(tree, x)),
            _ => None,
        });
        self.nets_named(names, implicit)
    }
}

impl<T> ModuleBuilder<T> {
    fn new(tree: T, id: ModuleId, name: SmolStr, source_span: Option<SourceSpan>) -> Self {
        Self {
            tree,
            module: Module {
                id,
                name,
                kind: ModuleKind::UserModule,
                params: Vec::new(),
                ports: Vec::new(),
                instances: Vec::new(),
                nets: Vec::new(),
                assigns: Vec::new(),
                source_span,
            },
            net_ids: NetIndex::default(),
            consts: HashSet::new(),
            port_at: foldhash::HashMap::default(),
        }
    }

    /// The module, without the spare capacity its vectors grew.
    fn finish(self) -> Module {
        let mut m = self.module;
        m.params.shrink_to_fit();
        m.ports.shrink_to_fit();
        m.instances.shrink_to_fit();
        m.nets.shrink_to_fit();
        m.assigns.shrink_to_fit();
        m
    }

    fn net_id(&self, name: &str) -> Option<NetId> {
        self.net_ids.get(&self.module.nets, name)
    }

    fn add_port(&mut self, name: SmolStr, dir: PortDir, range: Option<BitRange>, kind: NetKind) {
        let net = self.add_net(name.clone(), range.clone(), true, kind);
        // `reg [3:0] y; output y;`: the width comes from the net declaration.
        let range = range.or_else(|| self.module.nets[net.index()].range.clone());
        let ports = &mut self.module.ports;
        let id = PortId(ports.len() as u32);
        ports.push(Port {
            id,
            name,
            dir,
            range,
            net_id: Some(net),
        });
        if ports.len() > 32 {
            let new = if ports.len() == 33 {
                0
            } else {
                ports.len() - 1
            };
            for (i, port) in ports.iter().enumerate().skip(new) {
                self.port_at.entry(port.name.clone()).or_insert(i);
            }
        }
    }

    fn add_net(
        &mut self,
        name: SmolStr,
        range: Option<BitRange>,
        is_port: bool,
        kind: NetKind,
    ) -> NetId {
        if let Some(id) = self.net_id(&name) {
            let net = &mut self.module.nets[id.index()];
            net.is_port |= is_port;
            // `inout p; tri p;`: the net takes the kind of either declaration.
            if kind != NetKind::Wire {
                net.kind = kind;
            }
            if net.range.is_none() && range.is_some() {
                net.range = range.clone();
                // `output y; reg [3:0] y;`: the port takes the width too.
                let ports = &mut self.module.ports;
                let at = if ports.len() > 32 {
                    self.port_at.get(&name).copied()
                } else {
                    ports.iter().position(|p| p.name == name)
                };
                if let Some(at) = at {
                    ports[at].range = range;
                }
            }
            return id;
        }
        let id = NetId(self.module.nets.len() as u32);
        self.module.nets.push(Net {
            id,
            name,
            range,
            is_port,
            kind,
        });
        self.net_ids.push(&self.module.nets);
        id
    }

    /// Non-ANSI modules: port order comes from the header list, not the declarations.
    fn sort_ports(&mut self, order: &[SmolStr]) {
        let ports = &mut self.module.ports;
        if ports.len() > 32 {
            let mut at = foldhash::HashMap::default();
            for (i, name) in order.iter().enumerate() {
                at.entry(name.as_str()).or_insert(i);
            }
            ports.sort_by_key(|p| at.get(p.name.as_str()).copied());
        } else {
            ports.sort_by_key(|p| order.iter().position(|name| *name == p.name));
        }
        let indexed = ports.len() > 32;
        self.port_at.clear();
        for (i, port) in ports.iter_mut().enumerate() {
            port.id = PortId(i as u32);
            if indexed {
                self.port_at.entry(port.name.clone()).or_insert(i);
            }
        }
    }

    /// The nets `names` refer to, each once, in order. Undeclared names become
    /// implicit nets if `implicit`.
    fn nets_named(
        &mut self,
        names: impl IntoIterator<Item = SmolStr>,
        implicit: bool,
    ) -> Vec<NetId> {
        let (mut ids, mut seen) = (Vec::new(), foldhash::HashSet::default());
        for name in names {
            if let Some(id) = self.net_named(name, implicit) {
                push_new(&mut ids, &mut seen, id);
            }
        }
        ids
    }

    /// The net called `name`, made implicitly if `implicit` and undeclared.
    fn net_named(&mut self, name: SmolStr, implicit: bool) -> Option<NetId> {
        if self.consts.contains(&name) {
            return None;
        }
        match self.net_id(&name) {
            Some(id) => Some(id),
            None if implicit => Some(self.add_net(name, None, false, NetKind::Wire)),
            None => None,
        }
    }
}

/// Like Yosys cells, unnamed gates get a name no identifier has: `$and_3`.
fn unnamed_gate(gate: &str, id: InstanceId) -> SmolStr {
    format_smolstr!("${gate}_{}", id.0)
}

/// Points every instance at its module, creating a `PrimitiveGate` per
/// built-in gate and terminal count, one with the pins of each `lib` cell,
/// and a `BlackBox` for any other module that has no definition. Connections
/// to ports a leaf lacks add `InOut` ports named after them. Then connects the
/// ports a `.*` in `wildcards` leaves out to the parent's nets of that name.
fn link_instances(
    design: &mut Design,
    wildcards: &[(ModuleId, InstanceId)],
    lib: Option<&CellLibrary>,
) {
    let user_count = design.modules.len();
    // Gates are told apart by terminal count too.
    let mut ids: HashMap<(SmolStr, Option<usize>), ModuleId> = design
        .modules
        .iter()
        .map(|m| ((m.name.clone(), None), m.id))
        .collect();
    // Each leaf with the port names it already has.
    let mut leaves: Vec<(Module, HashSet<SmolStr>)> = Vec::new();
    for inst in design.modules.iter_mut().flat_map(|m| &mut m.instances) {
        let gate = gate_kind(&inst.module_name);
        let terminals = inst.connections.len();
        let key = (inst.module_name.clone(), gate.map(|_| terminals));
        let id = *ids.entry(key).or_insert_with(|| {
            let id = ModuleId((user_count + leaves.len()) as u32);
            let cell = lib.and_then(|lib| lib.get(&inst.module_name));
            let (kind, ports) = match (gate, cell) {
                (Some(gate), _) => (
                    ModuleKind::PrimitiveGate(gate),
                    gate_ports(&inst.module_name, terminals),
                ),
                (None, Some(cell)) => (
                    ModuleKind::PrimitiveGate(cell.gate_kind),
                    (cell.pins.iter().enumerate())
                        .map(|(i, pin)| Port {
                            id: PortId(i as u32),
                            name: pin.name.clone(),
                            dir: pin.dir,
                            range: None,
                            net_id: None,
                        })
                        .collect(),
                ),
                (None, None) => (ModuleKind::BlackBox, Vec::new()),
            };
            let names = ports.iter().map(|p| p.name.clone()).collect();
            let leaf = Module {
                id,
                name: inst.module_name.clone(),
                kind,
                params: Vec::new(),
                ports,
                instances: Vec::new(),
                nets: Vec::new(),
                assigns: Vec::new(),
                source_span: None,
            };
            leaves.push((leaf, names));
            id
        });
        inst.module_id = id;
        if id.index() < user_count || gate.is_some() {
            continue;
        }
        let (leaf, names) = &mut leaves[id.index() - user_count];
        for conn in &inst.connections {
            // A positional connection takes the port in its slot.
            if conn.port_name.is_none() && conn.port_index < leaf.ports.len() {
                continue;
            }
            let name = conn
                .port_name
                .clone()
                .unwrap_or_else(|| format_smolstr!("p{}", conn.port_index));
            if names.insert(name.clone()) {
                leaf.ports.push(Port {
                    id: PortId(leaf.ports.len() as u32),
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

    // The nets of the parent at hand by name, the first of each.
    let mut nets: (Option<ModuleId>, foldhash::HashMap<SmolStr, NetId>) = Default::default();
    for &(parent, id) in wildcards {
        let module = design.module(parent);
        let inst = module.instance(id);
        let target = design.module(inst.module_id);
        // A leaf has no ports to fill in beyond its connections.
        if target.kind != ModuleKind::UserModule {
            continue;
        }
        if nets.0 != Some(parent) {
            let by_name = module.nets.iter().rev().map(|n| (n.name.clone(), n.id));
            nets = (Some(parent), by_name.collect());
        }
        let named: foldhash::HashSet<&str> = (inst.connections.iter())
            .filter_map(|c| c.port_name.as_deref())
            .collect();
        let implied: Vec<PortConn> = target
            .ports
            .iter()
            .filter(|p| !named.contains(p.name.as_str()))
            .filter_map(|p| Some((p.name.clone(), *nets.1.get(&p.name)?)))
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
    let instantiated: foldhash::HashSet<ModuleId> = design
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

    #[cfg(feature = "sv-parser")]
    #[test]
    fn sv_parser_reads_text_up_to_its_limit() {
        let dir = std::env::temp_dir().join(format!("sililand-sv-limit-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let text = "module m; endmodule\n";
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut enc, text.as_bytes()).unwrap();
        let (gz, plain) = (dir.join("m.v.gz"), dir.join("m.v"));
        fs::write(&gz, enc.finish().unwrap()).unwrap();
        fs::write(&plain, text).unwrap();
        let read = |path: &Path, limit| sv_parser_text(path, limit).map_err(|e| e.to_string());
        let len = text.len() as u64;
        let (gz_at, gz_over) = (read(&gz, len), read(&gz, len - 1));
        let (plain_at, plain_over) = (read(&plain, len), read(&plain, len - 1));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(gz_at.unwrap().as_deref(), Some(text));
        assert_eq!(plain_at.unwrap(), None);
        for err in [gz_over.unwrap_err(), plain_over.unwrap_err()] {
            assert!(
                err.contains("more than 19 bytes of text for sv-parser"),
                "{err}"
            );
        }
    }

    #[test]
    fn files_parse_on_several_threads_as_on_one() {
        use std::sync::atomic::AtomicU64;

        let dir = std::env::temp_dir().join(format!("sililand-par-files-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let put = |name: &str, text: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, text).unwrap();
            path
        };
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(
            &mut gz,
            b"`define W 3\nmodule wide(input [`W:0] x); endmodule\n",
        )
        .unwrap();
        let structural = vec![
            // Only the directives the fast path takes.
            put(
                "a.v",
                b"`timescale 1ns / 1ps\n`default_nettype wire\n`celldefine\n\
                  module inv(input a, output y); not g(y, a); endmodule\n`endcelldefine\n`resetall\n",
            ),
            put(
                "b.v",
                b"module top(input a, output y); wire n;\n\
                  inv u0(.a(a), .y(n)); inv u1(.a(n), .y(y)); endmodule\n",
            ),
        ];
        let mut mixed = structural.clone();
        mixed.extend([
            // A macro the fast path leaves to sv-parser, for a later file.
            put("c.v.gz", &gz.finish().unwrap()),
            put(
                "d.v",
                b"module uses(input [`W:0] y); inv u(.a(y[0]), .y()); endmodule\n",
            ),
            put(
                "e.v",
                b"module kept; endmodule\nmodule broken; assign = ; endmodule\n",
            ),
            put(
                "f.v",
                b"module seq(input c, output reg q); always @(posedge c) q <= c; endmodule\n",
            ),
            put(
                "g.v",
                b"module last(input a); top t(.a(a), .y()); endmodule\n",
            ),
        ]);
        // The design or error, behavioral modules, sv-parser runs and bytes read.
        let parse = |paths: &[PathBuf], w| {
            let opts = ParseOptions {
                paths: paths.to_vec(),
                ..ParseOptions::default()
            };
            let counter = Arc::new(AtomicU64::new(0));
            let _counted = install_read_counter(counter.clone());
            let mut behavioral = HashSet::new();
            #[cfg(feature = "sv-parser")]
            let runs = || SV_PARSER_RUNS.with(|runs| runs.get());
            #[cfg(not(feature = "sv-parser"))]
            let runs = || 0;
            let before = runs();
            let design = parse_files_meta(&opts, None, true, w, &mut behavioral);
            let design = design.map_err(|e| format!("{e:#}"));
            let runs = runs() - before;
            (design, behavioral, runs, counter.load(Ordering::Relaxed))
        };
        let [serial, serial_mixed] = [&structural, &mixed].map(|paths| {
            let serial = parse(paths, 1);
            for w in 2..=4 {
                let (design, behavioral, runs, read) = parse(paths, w);
                assert_eq!(
                    (&design, &behavioral, runs),
                    (&serial.0, &serial.1, serial.2),
                    "{w} threads"
                );
                // Past a failure, files the serial parse never opens may be read.
                if design.is_ok() {
                    assert_eq!(read, serial.3, "{w} threads");
                }
            }
            serial
        });
        let structural_size: u64 = structural
            .iter()
            .map(|p| fs::metadata(p).unwrap().len())
            .sum();
        fs::remove_dir_all(&dir).unwrap();

        let (design, behavioral, runs, read) = serial;
        let design = design.unwrap();
        assert!(behavioral.is_empty() && runs == 0);
        assert_eq!(read, structural_size);
        assert_eq!(design.modules[1].instances[1].module_id, ModuleId(0));

        let (design, behavioral, runs, _) = serial_mixed;
        #[cfg(not(feature = "sv-parser"))]
        {
            let err = design.unwrap_err();
            assert!(err.starts_with(&mixed[2].display().to_string()), "{err}");
            assert!(behavioral.is_empty() && runs == 0);
        }
        #[cfg(feature = "sv-parser")]
        {
            let design = design.unwrap();
            let names: Vec<_> = design.modules.iter().map(|m| m.name.as_str()).collect();
            assert_eq!(names, ["inv", "top", "wide", "uses", "seq", "last", "not"]);
            assert!(
                design
                    .modules
                    .iter()
                    .enumerate()
                    .all(|(i, m)| m.id.index() == i)
            );
            let uses = &design.modules[3];
            assert_eq!(uses.ports[0].range.as_ref().unwrap().msb, Some(3));
            assert_eq!(design.modules[5].instances[0].module_id, ModuleId(1));
            assert_eq!(design.diagnostics.len(), 1);
            assert_eq!(design.diagnostics[0].file, mixed[4]);
            assert_eq!(behavioral, HashSet::from([SmolStr::new("seq")]));
            assert!(runs > 0);
        }
    }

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

    #[cfg(feature = "sv-parser")]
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
