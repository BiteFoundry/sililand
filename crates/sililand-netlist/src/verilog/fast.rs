//! Structural Verilog without sv-parser: gate-level netlists that declare
//! their ports, nets and parameters before any connection, or plain nets
//! between connections that use them later, the shapes that synthesis and
//! place-and-route tools write. The file streams through in
//! 64 KiB chunks. Anything outside that subset returns
//! [`FastOutcome::Fallback`] and the caller hands the file to sv-parser, so
//! both paths build the same modules and report the same errors.

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use smol_str::SmolStr;

use super::{ModuleBuilder, bit_range, unescape, unnamed_gate};
use sililand_core::ir::{
    AssignEdge, BitRange, Instance, InstanceId, Module, ModuleId, NetId, NetKind, Parameter,
    PortConn, PortDir, SourceSpan,
};

/// Bytes read at a time. Tokens may run across chunks.
const CHUNK: usize = 64 << 10;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum FastOutcome {
    /// Every module of the file was added.
    Parsed,
    /// Not in the subset or not valid: sv-parser should parse the file. Any
    /// modules added are to be dropped.
    Fallback,
}

pub(super) fn try_parse_file(path: &Path, modules: &mut Vec<Module>) -> FastOutcome {
    match sililand_core::io::open_tracked(path) {
        Ok(file) => try_parse_reader(BufReader::with_capacity(CHUNK, file), path, modules),
        Err(_) => FastOutcome::Fallback,
    }
}

pub(super) fn try_parse_str(src: &str, path: &Path, modules: &mut Vec<Module>) -> FastOutcome {
    try_parse_reader(src.as_bytes(), path, modules)
}

/// The modules of `src`, read from `path`, as [`try_parse_file`] gives them.
pub(super) fn try_parse_reader(
    src: impl BufRead,
    path: &Path,
    modules: &mut Vec<Module>,
) -> FastOutcome {
    let mut parser = Parser {
        lex: Lexer::new(src),
        tok: Token::default(),
        file: Arc::from(path),
        scratch: Expr::default(),
        cell_names: foldhash::HashSet::default(),
    };
    parser.bump();
    match parser.source_text(modules) {
        Some(()) if !parser.lex.broken => FastOutcome::Parsed,
        _ => FastOutcome::Fallback,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    Eof,
    Ident,
    Keyword,
    Escaped,
    Number,
    Str,
    Sym,
    Directive,
    AttrOpen,
    AttrClose,
    /// Nothing the subset has: any use of it falls back.
    Bad,
}

#[derive(Debug, Default)]
struct Token {
    kind: Kind,
    /// The source text; an escaped identifier keeps its `\`. Empty for strings.
    text: SmolStr,
    line: usize,
    col: usize,
    /// Whitespace or a comment comes before it.
    space: bool,
    comment: bool,
}

struct Lexer<R> {
    src: R,
    buf: Vec<u8>,
    pos: usize,
    /// End of the bytes known to be UTF-8; the rest begin a split character.
    valid: usize,
    line: usize,
    col: usize,
    /// A read error or invalid UTF-8 ended the input early.
    broken: bool,
    word: String,
}

impl<R: BufRead> Lexer<R> {
    fn new(src: R) -> Self {
        Self {
            src,
            buf: Vec::with_capacity(CHUNK + 4),
            pos: 0,
            valid: 0,
            line: 1,
            col: 1,
            broken: false,
            word: String::new(),
        }
    }

    fn peek(&mut self) -> Option<u8> {
        if self.pos == self.valid && !self.refill() {
            return None;
        }
        Some(self.buf[self.pos])
    }

    /// Reads the next chunk, keeping the start of a character it splits.
    fn refill(&mut self) -> bool {
        self.buf.drain(..self.valid);
        (self.pos, self.valid) = (0, 0);
        while self.valid == 0 {
            let Ok(data) = self.src.fill_buf() else {
                self.broken = true;
                return false;
            };
            if data.is_empty() {
                self.broken |= !self.buf.is_empty();
                return false;
            }
            let n = data.len().min(CHUNK);
            self.buf.extend_from_slice(&data[..n]);
            self.src.consume(n);
            self.valid = match std::str::from_utf8(&self.buf) {
                Ok(_) => self.buf.len(),
                Err(e) if e.error_len().is_none() => e.valid_up_to(),
                Err(_) => {
                    self.broken = true;
                    return false;
                }
            };
        }
        true
    }

    /// Consumes the byte [`Self::peek`] returned. Lines start after LF only;
    /// columns count bytes from 1.
    fn bump(&mut self) -> u8 {
        let b = self.buf[self.pos];
        self.pos += 1;
        if b == b'\n' {
            (self.line, self.col) = (self.line + 1, 1);
        } else {
            self.col += 1;
        }
        b
    }

    /// Consumes ASCII bytes into `word` while `keep` holds, a run of the
    /// chunk at a time. No `keep` takes a newline, so each byte is a column.
    fn take_while(&mut self, keep: impl Fn(u8) -> bool) {
        while self.peek().is_some() {
            let rest = &self.buf[self.pos..self.valid];
            let run = rest.iter().position(|&b| !keep(b)).unwrap_or(rest.len());
            self.word.extend(rest[..run].iter().map(|&b| char::from(b)));
            self.pos += run;
            self.col += run;
            if self.pos < self.valid {
                break;
            }
        }
    }

    fn take(&mut self) {
        let b = self.bump();
        self.word.push(char::from(b));
    }

    fn next(&mut self) -> Token {
        let (mut space, mut comment) = (false, false);
        let (kind, line, col) = loop {
            let (line, col) = (self.line, self.col);
            match self.peek() {
                Some(b' ' | b'\t' | b'\r' | b'\n') => {
                    self.bump();
                    space = true;
                }
                Some(b'/') => {
                    self.bump();
                    match self.peek() {
                        Some(b'/') => {
                            while self.peek().is_some_and(|b| b != b'\n') {
                                self.bump();
                            }
                        }
                        Some(b'*') if self.block_comment() => {}
                        Some(b'*') => break (Kind::Bad, line, col),
                        _ => {
                            self.word.clear();
                            self.word.push('/');
                            break (Kind::Sym, line, col);
                        }
                    }
                    (space, comment) = (true, true);
                }
                _ => break (self.token(), line, col),
            }
        };
        Token {
            kind,
            text: SmolStr::new(&self.word),
            line,
            col,
            space,
            comment,
        }
    }

    /// The rest of a `/* */` comment after its `/`; false if it never ends.
    fn block_comment(&mut self) -> bool {
        self.bump();
        while let Some(b) = self.peek() {
            self.bump();
            if b == b'*' && self.peek() == Some(b'/') {
                self.bump();
                return true;
            }
        }
        false
    }

    fn token(&mut self) -> Kind {
        self.word.clear();
        let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
        let Some(b) = self.peek() else {
            return Kind::Eof;
        };
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                self.take_while(ident);
                if is_keyword(&self.word) {
                    Kind::Keyword
                } else {
                    Kind::Ident
                }
            }
            // Up to whitespace, in ASCII.
            b'\\' => {
                self.take_while(|b| b.is_ascii_graphic());
                let ends = matches!(self.peek(), None | Some(b' ' | b'\t' | b'\r' | b'\n'));
                if ends && self.word.len() > 1 {
                    Kind::Escaped
                } else {
                    Kind::Bad
                }
            }
            b'0'..=b'9' | b'\'' => self.number(),
            b'"' => self.string(),
            b'`' => {
                self.bump();
                self.take_while(ident);
                Kind::Directive
            }
            b'(' | b'*' => {
                self.take();
                match (b, self.peek()) {
                    (b'(', Some(b'*')) => {
                        self.take();
                        Kind::AttrOpen
                    }
                    (b'*', Some(b')')) => {
                        self.take();
                        Kind::AttrClose
                    }
                    (b'*', Some(b'*')) => {
                        self.take();
                        Kind::Sym
                    }
                    _ => Kind::Sym,
                }
            }
            _ if b")[]{},;:.=#?+-!~&|^<>%".contains(&b) => self.operator(),
            _ => Kind::Bad,
        }
    }

    /// The longest of [`OPERATORS`]. `&&&`, `++`, `--`, `->`, `==?` and `!=?` are
    /// left to sv-parser.
    fn operator(&mut self) -> Kind {
        self.take();
        while let Some(b) = self.peek() {
            self.word.push(char::from(b));
            if !OPERATORS.contains(&self.word.as_str()) {
                self.word.pop();
                break;
            }
            self.bump();
        }
        let next = self.peek().unwrap_or(0);
        let left_out = match self.word.as_str() {
            "&&" => next == b'&',
            "+" => next == b'+',
            "-" => matches!(next, b'-' | b'>'),
            "==" | "!=" => next == b'?',
            _ => false,
        };
        if left_out { Kind::Bad } else { Kind::Sym }
    }

    /// A decimal number, or a based or unbased literal such as `8'shF_F` or `'1`,
    /// without the whitespace Verilog allows inside one.
    fn number(&mut self) -> Kind {
        let sized = self.peek() != Some(b'\'');
        if sized {
            self.take_while(|b| b.is_ascii_digit() || b == b'_');
            if self.peek() != Some(b'\'') {
                return Kind::Number;
            }
            if self.word.starts_with('0') {
                return Kind::Bad;
            }
        }
        self.take();
        let signed = matches!(self.peek(), Some(b's' | b'S'));
        if signed {
            self.take();
        }
        let digit: fn(u8) -> bool = match self.peek() {
            Some(b'0' | b'1' | b'x' | b'X' | b'z' | b'Z') if !sized && !signed => {
                self.take();
                return Kind::Number;
            }
            Some(b'b' | b'B') => |b| b"01xXzZ?_".contains(&b),
            Some(b'o' | b'O') => |b| b"01234567xXzZ?_".contains(&b),
            Some(b'd' | b'D') => |b| b.is_ascii_digit() || b == b'_',
            Some(b'h' | b'H') => |b| b.is_ascii_hexdigit() || b"xXzZ?_".contains(&b),
            _ => return Kind::Bad,
        };
        self.take();
        if !self.peek().is_some_and(|b| digit(b) && b != b'_') {
            return Kind::Bad;
        }
        self.take_while(digit);
        Kind::Number
    }

    /// A string literal on one line. Only attributes take one, so its text
    /// is not kept.
    fn string(&mut self) -> Kind {
        self.bump();
        loop {
            match self.peek() {
                None | Some(b'\n') => return Kind::Bad,
                Some(b'"') => {
                    self.bump();
                    return Kind::Str;
                }
                Some(b'\\') => {
                    self.bump();
                    if matches!(self.peek(), None | Some(b'\n')) {
                        return Kind::Bad;
                    }
                    self.bump();
                }
                Some(_) => {
                    self.bump();
                }
            }
        }
    }
}

/// Multi-character operators, and their prefixes that are operators too.
const OPERATORS: &[&str] = &[
    "<<<", ">>>", "===", "!==", "&&", "||", "==", "!=", "<=", ">=", "<<", ">>", "~&", "~|", "~^",
    "^~", "+:", "-:",
];
const BINARY: &[&str] = &[
    "+", "-", "*", "/", "%", "==", "!=", "===", "!==", "&&", "||", "**", "<", "<=", ">", ">=", "&",
    "|", "^", "^~", "~^", ">>", "<<", ">>>", "<<<",
];
const UNARY: &[&str] = &["+", "-", "!", "~", "&", "~&", "|", "~|", "^", "~^", "^~"];
const GATES: &[&str] = &["and", "nand", "or", "nor", "xor", "xnor", "buf", "not"];
/// Declaration keywords besides port directions and net types.
const DECLARATIONS: &[&str] = &["reg", "logic", "parameter", "localparam"];
/// What may be declared after a connection: no port, parameter or
/// `wand`/`wor`/`uwire`/`tri*` net, though [`net_type`] takes those too.
const LATE_DECLARATIONS: &[&str] = &["wire", "tri", "supply0", "supply1", "reg", "logic"];

/// IEEE 1800-2017 keywords, sorted: sv-parser's default list.
const KEYWORDS: &str = "accept_on alias always always_comb always_ff always_latch and assert assign assume \
    automatic before begin bind bins binsof bit break buf bufif0 bufif1 byte case casex \
    casez cell chandle checker class clocking cmos config const constraint context continue \
    cover covergroup coverpoint cross deassign default defparam design disable dist do edge \
    else end endcase endchecker endclass endclocking endconfig endfunction endgenerate \
    endgroup endinterface endmodule endpackage endprimitive endprogram endproperty \
    endsequence endspecify endtable endtask enum event eventually expect export extends \
    extern final first_match for force foreach forever fork forkjoin function generate \
    genvar global highz0 highz1 if iff ifnone ignore_bins illegal_bins implements implies \
    import incdir include initial inout input inside instance int integer interconnect \
    interface intersect join join_any join_none large let liblist library local localparam \
    logic longint macromodule matches medium modport module nand negedge nettype new \
    nexttime nmos nor noshowcancelled not notif0 notif1 null or output package packed \
    parameter pmos posedge primitive priority program property protected pull0 pull1 \
    pulldown pullup pulsestyle_ondetect pulsestyle_onevent pure rand randc randcase \
    randsequence rcmos real realtime ref reg reject_on release repeat restrict return rnmos \
    rpmos rtran rtranif0 rtranif1 s_always s_eventually s_nexttime s_until s_until_with \
    scalared sequence shortint shortreal showcancelled signed small soft solve specify \
    specparam static string strong strong0 strong1 struct super supply0 supply1 \
    sync_accept_on sync_reject_on table tagged task this throughout time timeprecision \
    timeunit tran tranif0 tranif1 tri tri0 tri1 triand trior trireg type typedef union \
    unique unique0 unsigned until until_with untyped use uwire var vectored virtual void \
    wait wait_order wand weak weak0 weak1 while wildcard wire with within wor xnor xor";
static KEYWORD_LIST: LazyLock<Vec<&str>> = LazyLock::new(|| KEYWORDS.split(' ').collect());
/// The longest keyword, `pulsestyle_ondetect`.
const KEYWORD_MAX: usize = 19;
/// [`KEYWORD_LIST`] by first letter and length, at [`keyword_slot`].
static KEYWORD_TABLE: LazyLock<Vec<Vec<&str>>> = LazyLock::new(|| {
    let mut table = vec![Vec::new(); 26 * (KEYWORD_MAX + 1)];
    for word in KEYWORD_LIST.iter() {
        table[keyword_slot(word).expect("keywords start with a-z")].push(*word);
    }
    table
});

fn keyword_slot(word: &str) -> Option<usize> {
    let letter = word.bytes().next()?.wrapping_sub(b'a');
    (letter < 26 && word.len() <= KEYWORD_MAX)
        .then(|| usize::from(letter) * (KEYWORD_MAX + 1) + word.len())
}

/// Whether `word` is in [`KEYWORD_LIST`], comparing only the keywords of
/// its first letter and length.
fn is_keyword(word: &str) -> bool {
    keyword_slot(word).is_some_and(|slot| KEYWORD_TABLE[slot].contains(&word))
}

/// The kind of a net type keyword: `supply0`, `supply1`, `tri*` or a plain wire.
fn net_type(word: &str) -> Option<NetKind> {
    Some(match word {
        "wire" | "wand" | "wor" | "uwire" => NetKind::Wire,
        "tri" | "triand" | "trior" | "trireg" | "tri0" | "tri1" => NetKind::Tri,
        "supply0" => NetKind::Supply0,
        "supply1" => NetKind::Supply1,
        _ => return None,
    })
}

/// What an expression gives the netlist.
#[derive(Default)]
struct Expr {
    /// Source text with whitespace runs collapsed, as `text` in the parent module.
    text: String,
    /// Identifiers in source order.
    names: Vec<SmolStr>,
}

struct Parser<R> {
    lex: Lexer<R>,
    tok: Token,
    file: Arc<Path>,
    /// The expression at hand, kept between connections for its capacity.
    scratch: Expr,
    /// Each module name instances use, once, for all of them to share.
    cell_names: foldhash::HashSet<SmolStr>,
}

/// A module's resolutions so far, which a net declared after them must not
/// contradict: sv-parser declares every net before it connects any.
#[derive(Default)]
struct Refs {
    /// A connection made an implicit net, so a later net would come before
    /// it in sv-parser's `NetId` order.
    created_implicit: bool,
    /// Names read without making a net before any declaration of them.
    unresolved_refs: HashSet<SmolStr>,
}

type Builder = ModuleBuilder<Refs>;

impl<R: BufRead> Parser<R> {
    fn bump(&mut self) -> Token {
        std::mem::replace(&mut self.tok, self.lex.next())
    }

    fn is(&self, kind: Kind, text: &str) -> bool {
        self.tok.kind == kind && self.tok.text == text
    }

    fn sym(&self, text: &str) -> bool {
        self.is(Kind::Sym, text)
    }

    fn eat(&mut self, sym: &str) -> bool {
        let found = self.sym(sym);
        if found {
            self.bump();
        }
        found
    }

    fn expect(&mut self, sym: &str) -> Option<()> {
        self.eat(sym).then_some(())
    }

    fn eat_keyword(&mut self, word: &str) -> bool {
        let found = self.is(Kind::Keyword, word);
        if found {
            self.bump();
        }
        found
    }

    fn span(&self) -> SourceSpan {
        SourceSpan {
            file: self.file.clone(),
            line: self.tok.line,
            col: self.tok.col,
        }
    }

    /// An identifier, escaped ones without their `\`.
    fn name(&mut self) -> Option<SmolStr> {
        match self.tok.kind {
            Kind::Ident => Some(self.bump().text),
            Kind::Escaped => Some(unescape(self.bump().text)),
            _ => None,
        }
    }

    fn source_text(&mut self, modules: &mut Vec<Module>) -> Option<()> {
        let start = modules.len();
        loop {
            match self.tok.kind {
                Kind::Eof => return (modules.len() > start).then_some(()),
                Kind::Directive if self.tok.text == "timescale" => self.timescale()?,
                Kind::Directive if self.tok.text == "default_nettype" => self.default_nettype()?,
                // A module may follow on the same line.
                Kind::Directive
                    if matches!(&*self.tok.text, "celldefine" | "endcelldefine" | "resetall") =>
                {
                    self.bump();
                }
                Kind::AttrOpen => {
                    self.attributes()?;
                    if !self.is(Kind::Keyword, "module") {
                        return None;
                    }
                }
                Kind::Keyword if self.tok.text == "module" => self.module(modules)?,
                _ => return None,
            }
        }
    }

    /// `` `timescale 1ns / 1ps ``: just its two time literals.
    fn timescale(&mut self) -> Option<()> {
        self.bump();
        self.time_literal()?;
        if self.tok.comment {
            return None;
        }
        self.expect("/")?;
        self.time_literal()
    }

    /// `` `default_nettype none ``: its one argument, on its line.
    fn default_nettype(&mut self) -> Option<()> {
        let (line, arg) = (self.bump().line, self.bump());
        let kind = net_type(&arg.text);
        (arg.line == line
            && !arg.comment
            && matches!(arg.kind, Kind::Keyword | Kind::Ident)
            && (matches!(kind, Some(NetKind::Wire | NetKind::Tri)) || arg.text == "none"))
            .then_some(())
    }

    fn time_literal(&mut self) -> Option<()> {
        let (number, unit) = (self.bump(), self.bump());
        let units = ["s", "ms", "us", "ns", "ps", "fs"];
        (number.kind == Kind::Number
            && !number.comment
            && matches!(number.text.as_str(), "1" | "10" | "100")
            && unit.kind == Kind::Ident
            && !unit.space
            && units.contains(&unit.text.as_str()))
        .then_some(())
    }

    /// `(* name = value, ... *)`, as many as there are.
    fn attributes(&mut self) -> Option<()> {
        while self.tok.kind == Kind::AttrOpen {
            self.bump();
            loop {
                self.name()?;
                if self.eat("=") {
                    if self.tok.kind == Kind::Str {
                        self.bump();
                    } else {
                        self.expr(&mut Expr::default())?;
                    }
                }
                if self.tok.kind == Kind::AttrClose {
                    self.bump();
                    break;
                }
                self.expect(",")?;
            }
        }
        Some(())
    }

    fn module(&mut self, modules: &mut Vec<Module>) -> Option<()> {
        let span = self.span();
        self.bump();
        let name = self.name()?;
        let id = ModuleId(modules.len() as u32);
        let mut m = Builder::new(Refs::default(), id, name, Some(span));
        // `module m(a, b);` is ANSI unless the body declares ports.
        let mut bare = None;
        if self.eat("(") {
            if self.direction().is_some() {
                self.ansi_ports(&mut m)?;
            } else {
                // A trailing comma would be an empty, non-ANSI port.
                let mut names = Vec::new();
                if !self.sym(")") {
                    loop {
                        names.push(self.name()?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                }
                bare = Some(names);
            }
            self.expect(")")?;
        }
        self.expect(";")?;
        let mut order = None;
        let mut seen_connection = false;
        loop {
            let attributes = self.tok.kind == Kind::AttrOpen;
            self.attributes()?;
            let port = self.direction().is_some();
            if let Some(names) = bare.take() {
                if port {
                    order = Some(names);
                } else {
                    for name in names {
                        m.add_port(name, PortDir::InOut, None, NetKind::Wire);
                    }
                }
            }
            let word = &*self.tok.text;
            match self.tok.kind {
                Kind::Keyword if word == "endmodule" && !attributes => break,
                Kind::Keyword
                    if port || net_type(word).is_some() || DECLARATIONS.contains(&word) =>
                {
                    // Names resolve as after sv-parser's declaration pass: a
                    // net declared after a connection must not come before an
                    // implicit one. ANSI modules declare no ports.
                    if (port && order.is_none()) || (seen_connection && m.tree.created_implicit) {
                        return None;
                    }
                    seen_connection |= self.declaration(&mut m, seen_connection)?;
                }
                Kind::Keyword if word == "assign" => {
                    seen_connection = true;
                    self.assign(&mut m)?;
                }
                Kind::Keyword if GATES.contains(&word) => {
                    seen_connection = true;
                    self.gates(&mut m)?;
                }
                Kind::Ident | Kind::Escaped => {
                    seen_connection = true;
                    self.instances(&mut m)?;
                }
                _ => return None,
            }
        }
        self.bump();
        if let Some(order) = order {
            m.sort_ports(&order);
        }
        modules.push(m.finish());
        Some(())
    }

    fn direction(&self) -> Option<PortDir> {
        match (self.tok.kind, self.tok.text.as_str()) {
            (Kind::Keyword, "input") => Some(PortDir::Input),
            (Kind::Keyword, "output") => Some(PortDir::Output),
            (Kind::Keyword, "inout") => Some(PortDir::InOut),
            _ => None,
        }
    }

    /// `input tri [3:0] a, b, output reg c`: an item without a direction takes
    /// the previous one's direction, kind and range.
    fn ansi_ports(&mut self, m: &mut Builder) -> Option<()> {
        let (mut dir, mut kind, mut range) = (PortDir::InOut, NetKind::Wire, None);
        loop {
            if let Some(d) = self.direction() {
                self.bump();
                dir = d;
                (kind, range) = self.data_type(true)?;
            }
            let name = self.name()?;
            m.add_port(name, dir, range.clone(), kind);
            if !self.eat(",") {
                return Some(());
            }
        }
    }

    /// `[net type] [signed] [[msb:lsb]]`, with `reg` or `logic` for a net type
    /// if `variable`.
    fn data_type(&mut self, variable: bool) -> Option<(NetKind, Option<BitRange>)> {
        let mut kind = NetKind::Wire;
        if self.tok.kind == Kind::Keyword
            && let Some(k) = net_type(&self.tok.text)
        {
            kind = k;
            self.bump();
        } else if variable && !self.eat_keyword("reg") {
            self.eat_keyword("logic");
        }
        Some((kind, self.packed()?))
    }

    /// `[signed] [[msb:lsb]]`
    fn packed(&mut self) -> Option<Option<BitRange>> {
        self.eat_keyword("signed");
        if self.sym("[") {
            self.range().map(Some)
        } else {
            Some(None)
        }
    }

    fn range(&mut self) -> Option<BitRange> {
        self.expect("[")?;
        let msb = self.constant()?;
        self.expect(":")?;
        let lsb = self.constant()?;
        self.expect("]")?;
        Some(bit_range(&msb, &lsb))
    }

    /// A port, net, variable or parameter declaration. Returns whether it
    /// connects nets too, as `wire w = a & b;` does. One `late`, after a
    /// connection, is only new [`LATE_DECLARATIONS`] that nothing read yet.
    fn declaration(&mut self, m: &mut Builder, late: bool) -> Option<bool> {
        let dir = self.direction();
        let word = self.bump().text;
        if late && !LATE_DECLARATIONS.contains(&&*word) {
            return None;
        }
        if word == "parameter" || word == "localparam" {
            loop {
                let name = self.name()?;
                self.expect("=")?;
                let default = Some(self.constant()?);
                // Both are constants; only `parameter`s can be overridden.
                if word == "parameter" {
                    let name = name.clone();
                    m.module.params.push(Parameter { name, default });
                }
                m.consts.insert(name);
                if !self.eat(",") {
                    return self.expect(";").map(|()| false);
                }
            }
        }
        let net = net_type(&word);
        let (kind, range) = match dir {
            // sv-parser's tree has no port for `input reg a;`.
            Some(dir) => self.data_type(dir == PortDir::Output)?,
            None => (net.unwrap_or_default(), self.packed()?),
        };
        loop {
            let name = self.name()?;
            let known = |n| m.net_id(n).is_some() || m.tree.unresolved_refs.contains(n);
            if late && (self.sym("=") || known(&name)) {
                return None;
            }
            if let Some(dir) = dir {
                m.add_port(name, dir, range.clone(), kind);
            } else {
                m.add_net(name.clone(), range.clone(), false, kind);
                // `wire w = a & b;`, last in its declaration so that every
                // name on its right is declared already.
                if net.is_some() && self.eat("=") {
                    let mut rhs = self.expr_only()?;
                    let lhs_nets = m.nets_named([name.clone()], true);
                    assign(m, name, lhs_nets, &mut rhs);
                    self.scratch = rhs;
                    return self.expect(";").map(|()| true);
                }
            }
            if !self.eat(",") {
                return self.expect(";").map(|()| false);
            }
        }
    }

    /// `assign a = b, c = d;`
    fn assign(&mut self, m: &mut Builder) -> Option<()> {
        self.bump();
        loop {
            let mut lhs = Expr::default();
            if !self.expr(&mut lhs)? {
                return None;
            }
            self.expect("=")?;
            let mut rhs = self.expr_only()?;
            let lhs_nets = nets(m, &mut lhs.names, true);
            assign(m, unescape(lhs.text.into()), lhs_nets, &mut rhs);
            self.scratch = rhs;
            if !self.eat(",") {
                return self.expect(";");
            }
        }
    }

    /// `and g1 (y, a, b), (z, a, b);`: connected by position, output first,
    /// or input last for `buf` and `not`.
    fn gates(&mut self, m: &mut Builder) -> Option<()> {
        let gate = self.bump().text;
        loop {
            let id = InstanceId(m.module.instances.len() as u32);
            let span = self.span();
            let name = if self.sym("(") {
                None
            } else {
                Some(self.name()?)
            };
            self.expect("(")?;
            let mut terminals = Vec::new();
            loop {
                let mut e = Expr::default();
                let lvalue = self.expr(&mut e)?;
                terminals.push((e, lvalue));
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(")")?;
            let outputs = match gate.as_str() {
                "buf" | "not" => terminals.len() - 1,
                _ => 1,
            };
            if terminals.len() < 2 || terminals[..outputs].iter().any(|(_, lvalue)| !lvalue) {
                return None;
            }
            let mut connections = Vec::new();
            for (port_index, (mut e, _)) in terminals.into_iter().enumerate() {
                connections.push(port_conn(m, None, port_index, &mut e));
            }
            m.module.instances.push(Instance {
                id,
                name: name.unwrap_or_else(|| unnamed_gate(&gate, id)),
                module_name: gate.clone(),
                module_id: ModuleId(0),
                connections,
                source_span: Some(span),
            });
            if !self.eat(",") {
                return self.expect(";");
            }
        }
    }

    /// `X u1 (.A(a), .B), u2 (a, , b);`
    fn instances(&mut self, m: &mut Builder) -> Option<()> {
        let module_name = self.name()?;
        let module_name = match self.cell_names.get(&module_name) {
            Some(known) => known.clone(),
            None => {
                self.cell_names.insert(module_name.clone());
                module_name
            }
        };
        loop {
            let id = InstanceId(m.module.instances.len() as u32);
            let span = self.span();
            let name = self.name()?;
            self.expect("(")?;
            let mut connections = Vec::new();
            let named = self.sym(".");
            loop {
                let port_index = connections.len();
                let conn = if named {
                    self.expect(".")?;
                    let port = self.name()?;
                    if self.eat("(") {
                        let mut e = self.scratch();
                        if !self.sym(")") {
                            self.expr(&mut e)?;
                        }
                        self.expect(")")?;
                        let conn = port_conn(m, Some(port), port_index, &mut e);
                        self.scratch = e;
                        conn
                    } else {
                        // `.clk` is `.clk(clk)` without an implicit net.
                        PortConn {
                            net_ids: nets(m, &mut vec![port.clone()], false),
                            expr: port.clone(),
                            port_name: Some(port),
                            port_index,
                        }
                    }
                } else {
                    // An empty slot keeps its place; `u()` has one.
                    let mut e = self.scratch();
                    if !self.sym(",") && !self.sym(")") {
                        self.expr(&mut e)?;
                    }
                    let conn = port_conn(m, None, port_index, &mut e);
                    self.scratch = e;
                    conn
                };
                connections.push(conn);
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(")")?;
            m.module.instances.push(Instance {
                id,
                name,
                module_name: module_name.clone(),
                module_id: ModuleId(0),
                connections,
                source_span: Some(span),
            });
            if !self.eat(",") {
                return self.expect(";");
            }
        }
    }

    /// The text of a constant expression: a parameter value or a range bound.
    fn constant(&mut self) -> Option<SmolStr> {
        Some(self.expr_only()?.text.into())
    }

    fn expr_only(&mut self) -> Option<Expr> {
        let mut e = self.scratch();
        self.expr(&mut e)?;
        Some(e)
    }

    /// The reused expression, empty; whoever takes it may put it back.
    fn scratch(&mut self) -> Expr {
        let mut e = std::mem::take(&mut self.scratch);
        e.text.clear();
        e.names.clear();
        e
    }

    /// Moves the current token into `e`'s text.
    fn take(&mut self, e: &mut Expr) -> Option<Token> {
        if !e.text.is_empty() {
            // sv-parser's text of the expression would keep the comment.
            if self.tok.comment {
                return None;
            }
            if self.tok.space {
                e.text.push(' ');
            }
        }
        let tok = self.bump();
        e.text.push_str(&tok.text);
        Some(tok)
    }

    /// `operand {binary operand} [? expr : expr]`. Returns whether it is a
    /// net lvalue: a name with selects, or a concatenation of those.
    fn expr(&mut self, e: &mut Expr) -> Option<bool> {
        let mut lvalue = self.operand(e)?;
        loop {
            if self.tok.kind == Kind::Sym && BINARY.contains(&self.tok.text.as_str()) {
                self.take(e)?;
                self.operand(e)?;
                lvalue = false;
            } else if self.sym("?") {
                self.take(e)?;
                self.expr(e)?;
                self.close(e, ":")?;
                self.expr(e)?;
                return Some(false);
            } else {
                return Some(lvalue);
            }
        }
    }

    /// A primary after at most one unary operator.
    fn operand(&mut self, e: &mut Expr) -> Option<bool> {
        if self.tok.kind == Kind::Sym && UNARY.contains(&self.tok.text.as_str()) {
            self.take(e)?;
            self.primary(e)?;
            return Some(false);
        }
        self.primary(e)
    }

    fn primary(&mut self, e: &mut Expr) -> Option<bool> {
        match self.tok.kind {
            Kind::Number => {
                self.take(e)?;
                Some(false)
            }
            Kind::Ident | Kind::Escaped => {
                let tok = self.take(e)?;
                e.names.push(match tok.kind {
                    Kind::Escaped => unescape(tok.text),
                    _ => tok.text,
                });
                self.selects(e)?;
                Some(true)
            }
            Kind::Sym if self.tok.text == "(" => {
                self.take(e)?;
                self.expr(e)?;
                self.close(e, ")")?;
                Some(false)
            }
            Kind::Sym if self.tok.text == "{" => {
                self.take(e)?;
                let mut lvalue = self.expr(e)?;
                if self.sym("{") {
                    // `{4{b}}`
                    self.take(e)?;
                    self.expr(e)?;
                    while self.sym(",") {
                        self.take(e)?;
                        self.expr(e)?;
                    }
                    self.close(e, "}")?;
                    lvalue = false;
                } else {
                    while self.sym(",") {
                        self.take(e)?;
                        lvalue &= self.expr(e)?;
                    }
                }
                self.close(e, "}")?;
                Some(lvalue)
            }
            _ => None,
        }
    }

    /// `[i]`s then at most one `[msb:lsb]`, `[i+:w]` or `[i-:w]`, of numbers only:
    /// sv-parser reads a name there as a net or a constant by position.
    fn selects(&mut self, e: &mut Expr) -> Option<()> {
        while self.sym("[") {
            let names = e.names.len();
            self.take(e)?;
            self.expr(e)?;
            let part = self.tok.kind == Kind::Sym && matches!(&*self.tok.text, ":" | "+:" | "-:");
            if part {
                self.take(e)?;
                self.expr(e)?;
            }
            self.close(e, "]")?;
            if e.names.len() > names {
                return None;
            }
            if part {
                break;
            }
        }
        Some(())
    }

    fn close(&mut self, e: &mut Expr, sym: &str) -> Option<()> {
        self.sym(sym).then_some(())?;
        self.take(e).map(drop)
    }
}

/// [`ModuleBuilder::nets_named`] of `names`, which it empties, noting in
/// [`Refs`] what it found.
fn nets(m: &mut Builder, names: &mut Vec<SmolStr>, implicit: bool) -> Vec<NetId> {
    let count = m.module.nets.len();
    if !implicit {
        for name in names.iter() {
            if m.net_id(name).is_none() && !m.consts.contains(name) {
                m.tree.unresolved_refs.insert(name.clone());
            }
        }
    }
    let ids = m.nets_named(names.drain(..), implicit);
    m.tree.created_implicit |= m.module.nets.len() > count;
    ids
}

fn assign(m: &mut Builder, lhs_expr: SmolStr, lhs_nets: Vec<NetId>, rhs: &mut Expr) {
    let rhs_nets = nets(m, &mut rhs.names, false);
    m.module.assigns.push(AssignEdge {
        lhs_nets,
        rhs_nets,
        lhs_expr,
        rhs_expr: unescape(rhs.text.as_str().into()),
    });
}

fn port_conn(
    m: &mut Builder,
    port_name: Option<SmolStr>,
    port_index: usize,
    e: &mut Expr,
) -> PortConn {
    let net_ids = nets(m, &mut e.names, true);
    // A lone net, not a select or a constant with it, shares its name.
    let text = e.text.strip_prefix('\\').unwrap_or(&e.text);
    let expr = match net_ids[..] {
        [id] if m.module.nets[id.index()].name == text => m.module.nets[id.index()].name.clone(),
        _ => unescape(e.text.as_str().into()),
    };
    PortConn {
        port_name,
        port_index,
        net_ids,
        expr,
    }
}

#[cfg(all(test, feature = "sv-parser"))]
mod tests {
    use std::fmt::Write as _;
    use std::fs;
    use std::path::PathBuf;

    use sililand_core::ir::{CellLibrary, Design};

    use super::super::{ParseOptions, SV_PARSER_RUNS, parse_files, parse_str};
    use super::*;

    fn sv_parser_runs() -> usize {
        SV_PARSER_RUNS.with(|runs| runs.get())
    }

    fn fixture(rel: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel)
    }

    fn outcome(src: &str) -> FastOutcome {
        try_parse_str(src, Path::new("t.v"), &mut Vec::new())
    }

    /// The fast path parses `src` without sv-parser, into sv-parser's design.
    #[track_caller]
    fn parsed_alike(src: &str) -> Design {
        assert_eq!(outcome(src), FastOutcome::Parsed, "{src}");
        let runs = sv_parser_runs();
        let fast = parse_str(src, "t.v", None, true).unwrap();
        assert_eq!(sv_parser_runs(), runs, "sv-parser ran on {src}");
        assert_eq!(fast, parse_str(src, "t.v", None, false).unwrap(), "{src}");
        fast
    }

    /// The fast path leaves `src` to sv-parser, with sv-parser's result.
    #[track_caller]
    fn falls_back(src: &str) {
        assert_eq!(outcome(src), FastOutcome::Fallback, "{src}");
        let fast = parse_str(src, "t.v", None, true).map_err(|e| e.to_string());
        let slow = parse_str(src, "t.v", None, false).map_err(|e| e.to_string());
        assert_eq!(fast, slow, "{src}");
    }

    /// `paths` parsed with and without the fast path, which must agree, and
    /// the sv-parser runs the fast one took.
    #[track_caller]
    fn files_alike(paths: &[PathBuf], lib: Option<Arc<CellLibrary>>) -> (Design, usize) {
        let opts = ParseOptions {
            paths: paths.to_vec(),
            ..ParseOptions::default()
        };
        let runs = sv_parser_runs();
        let fast = parse_files(&opts, lib.clone(), true).unwrap();
        let runs = sv_parser_runs() - runs;
        assert_eq!(fast, parse_files(&opts, lib, false).unwrap());
        (fast, runs)
    }

    /// Writes `files` to a new directory, returning their paths.
    fn temp_files(name: &str, files: &[(&str, &[u8])]) -> Vec<PathBuf> {
        let dir = std::env::temp_dir().join(format!("sililand-fast-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        (files.iter())
            .map(|(file, text)| {
                let path = dir.join(file);
                fs::write(&path, text).unwrap();
                path
            })
            .collect()
    }

    fn remove(paths: &[PathBuf]) {
        for path in paths {
            let _ = fs::remove_file(path);
        }
        if let Some(dir) = paths.first().and_then(|p| p.parent()) {
            let _ = fs::remove_dir(dir);
        }
    }

    /// `benches/sililand_bench.rs`'s flat netlist.
    fn flat_netlist(instances: usize) -> String {
        let mut s = String::from("module flat_top(input clk, input a, output y);\n");
        for i in 0..instances {
            let _ = writeln!(s, "  wire w{i};");
        }
        for i in 0..instances {
            let src = if i == 0 {
                "a".into()
            } else {
                format!("w{}", i - 1)
            };
            let _ = writeln!(s, "  dff u{i} (.C(clk), .D({src}), .Q(w{i}));");
        }
        let _ = writeln!(s, "  assign y = w{};\nendmodule", instances - 1);
        s
    }

    #[test]
    fn synthesized_netlist_skips_sv_parser_with_and_without_liberty() {
        let vg = fixture("fixtures/synopsys/alu_syn.vg");
        assert_eq!(try_parse_file(&vg, &mut Vec::new()), FastOutcome::Parsed);
        let lib = sililand_liberty::load_liberty(&[fixture("fixtures/synopsys/mini_stdcell.lib")]);
        for lib in [None, Some(Arc::new(lib.unwrap()))] {
            let (design, runs) = files_alike(std::slice::from_ref(&vg), lib);
            assert_eq!(runs, 0);
            assert!(design.modules.iter().any(|m| !m.instances.is_empty()));
        }
        parsed_alike(&fs::read_to_string(&vg).unwrap());
    }

    #[test]
    fn gzipped_netlist_skips_sv_parser() {
        let vg = fixture("fixtures/synopsys/alu_syn.vg");
        let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut enc, &fs::read(&vg).unwrap()).unwrap();
        let paths = temp_files("vggz", &[("alu_syn.vg.gz", &enc.finish().unwrap())]);
        let (design, runs) = files_alike(&paths, None);
        remove(&paths);
        assert_eq!(runs, 0);
        let plain = files_alike(&[vg], None).0;
        let count = |d: &Design| d.modules.iter().map(|m| m.instances.len()).sum::<usize>();
        assert_eq!(count(&design), count(&plain));
        assert!(count(&design) > 0);
    }

    #[test]
    fn flat_netlists_skip_sv_parser() {
        let design = parsed_alike(&flat_netlist(2_000));
        assert_eq!(design.modules[0].instances.len(), 2_000);
        let paths = temp_files("flat5k", &[("flat5k.v", flat_netlist(5_000).as_bytes())]);
        let (design, runs) = files_alike(&paths, None);
        remove(&paths);
        assert_eq!(runs, 0);
        assert_eq!(design.modules[0].nets.len(), 5_003);
    }

    #[test]
    fn declarations_merge_as_in_sv_parser() {
        for src in [
            // ANSI items without a header inherit direction, kind and range.
            "module a(input tri x, y, input z, output [3:0] q, r, output reg [1:0] s, \
             inout wire signed [7:0] t); endmodule",
            "module b(a, b); endmodule",
            "module b2(input reg a, output logic [1:0] b); endmodule",
            "module c(); endmodule",
            // Non-ANSI: header order, declaration order for nets, widths from either.
            "module p(y, a); input a; output y; reg [3:0] y; endmodule",
            "module p2(clk, y); input clk; output [3:0] y; wire w; endmodule",
            "module p3(q, d); output q; input [1:0] d; reg q; wire [1:0] d; endmodule",
            "module p4(a); inout a; tri a; endmodule",
            "module m; parameter W = 8, D = W - 1; localparam K = 2; \
             wire [W-1:0] a; wire [(3+4):-(1-1)] b; wire [D : K] c; assign y = a[3]; endmodule",
            "module n; supply0 g; supply1 v; tri t; triand ta; trior to; trireg tr; tri0 t0; \
             tri1 t1; wand wa; wor wo; uwire u; wire signed [7:0] s; logic [3:0] l; reg r; \
             endmodule",
        ] {
            parsed_alike(src);
        }
    }

    #[test]
    fn connections_match_sv_parser() {
        for src in [
            "module c(input clk); wire t; X u(.clk, .a(), .b(t), .c(t)); X v(t, , clk); \
             X w(); X x(t,); X y(missing); endmodule",
            "module l(input [3:0] t, input clk); \
             Y y1 (.A(~t & clk), .B(32'hFF), .C(8'shF_F), .D('0), .E('1), .F(1'bx), \
             .G(1'bz), .H({t, {4{clk}}, t[3:0], t[1]}), .I(t[2+:2] ^ t[3-:2]), .J(-1_000)); \
             endmodule",
            "module s(input a, b, c, d); assign y = missing; assign z = a; \
             assign {p, q} = a + b, r = a ? b : c == d; assign w[0] = (a | b) && !c; \
             assign v = a<b ? a>=b : a**2 % 3 >>> 1 << 2; endmodule",
            "module d(input a, b); wire x, w = a & b; assign y = w; endmodule",
            "module d2(input a, b); wire [3:0] v = {a, b, 2'b0}; endmodule",
            "module d3; tri t = x; endmodule",
            "module g(input a, b, c, output y, z, w); and g1 (y, a, b), (z, a, b); \
             nand (w, a, b); buf (p, q, a); not n1 (r, a), (s, b); or (o, a, b, c); \
             xnor x1 ({k, l}, a); endmodule",
            // Escaped names lose their backslash and the space before punctuation.
            "module e(input \\a[0] , output \\u/y ); wire \\n/1 ; \
             X \\u/a[0] (.A({\\n/1 , \\a[0] }), .Y(\\u/y )); \
             assign \\q[0]  = \\a[0]  & \\n/1 ; assign k = \\a[0]  ; endmodule",
            // `timescale` takes just its literals; attributes go anywhere an item starts.
            "`timescale 1ns/1ps module t; endmodule",
            "`timescale 10ns / 100ps\n(* a = \"x *) y\", b *) (* c = 1 *)\nmodule t2(input a); \
             (* keep *) wire w; (* dont_touch = \"true\" *) X u (.A(a)); \
             (* src = \"t.v:3\" *) assign w = a; endmodule",
            "module m1; endmodule\nmodule m2; m1 u(); endmodule // trailing",
        ] {
            parsed_alike(src);
        }
    }

    #[test]
    fn spans_count_lines_after_lf_and_columns_in_bytes() {
        let src = "/*\u{d55c}*/ module m(input a, b);\r\n\t// \u{fc} \u{1f600}\r\n  X \\u/a[0] (a);\r\n\
                   \tand g (y, a, b), (z, a, b);\r\nendmodule\r\n";
        let design = parsed_alike(src);
        let m = &design.modules[0];
        let at = |span: &Option<SourceSpan>| span.as_ref().map(|s| (s.line, s.col));
        assert_eq!(at(&m.source_span), Some((1, 9)));
        let spans: Vec<_> = m.instances.iter().map(|i| at(&i.source_span)).collect();
        assert_eq!(spans, [Some((3, 5)), Some((4, 6)), Some((4, 19))]);
    }

    #[test]
    fn tokens_and_characters_may_cross_chunks() {
        let mut src = String::from("module top(input a);\n");
        // Each piece starts a few bytes before the next multiple of CHUNK.
        for (i, piece) in [
            "// \u{d55c}\u{d55c}\n",
            "wire \\w/x[0] ;\n",
            "/* \u{fc} */ X u1 (.A(a));\n",
            "and g1 (y, a, \\w/x[0] );\n",
        ]
        .into_iter()
        .enumerate()
        {
            let pad = (i + 1) * CHUNK - 4 - src.len();
            let _ = writeln!(src, "//{}", "-".repeat(pad - 3));
            src.push_str(piece);
        }
        src.push_str("endmodule\n");
        parsed_alike(&src);
        let paths = temp_files("chunks", &[("chunks.v", src.as_bytes())]);
        let (design, runs) = files_alike(&paths, None);
        remove(&paths);
        assert_eq!((runs, design.modules[0].instances.len()), (0, 2));
    }

    #[test]
    fn late_declarations_fall_back() {
        for src in [
            "module m; X u(.A(b)); wire a; wire [7:0] b; endmodule",
            "module t; assign y = a; wire a; endmodule",
            "module p(clk,y); X u(.clk, .Y(y)); output y; input clk; reg [3:0] y; endmodule",
            "module q; wire a = b, b = 1'b0; endmodule",
            "module q2; wire a = 1'b0, b; endmodule",
            "module r; and (y, a, b); parameter P = 1; endmodule",
            "module s(input a); input b; endmodule",
            "module u(a, b); wire w; input a; endmodule",
            // A net after an implicit one, even of another name, or after a
            // read of its name; a second declaration, an initializer, a port,
            // a parameter or another net type after a connection.
            "module m; X u(.A(b)); wire a; endmodule",
            "module m; assign y = 1'b0; wire a; endmodule",
            "module m; buf (y, 1'b0); wire a; endmodule",
            "module m; wire w = b; wire b; endmodule",
            "module m; X u(.clk); wire clk; endmodule",
            "module m; wire a; X u(a); wire a; endmodule",
            "module m(input a); wire y; assign y = b; wire c, b; endmodule",
            "module m(input a); X u(a); wire w = a; endmodule",
            "module m(input a); X u(a); input b; endmodule",
            "module m(input a); X u(a); localparam P = 1; endmodule",
            "module m(input a); X u(a); wand w; endmodule",
            "module m(input a); X u(a); tri0 w; endmodule",
        ] {
            falls_back(src);
        }
    }

    /// `tests/sim_sandbox.rs`'s flat netlist: each row declares its nets,
    /// then connects them and the rows before.
    fn interleaved_netlist(rows: usize) -> String {
        let mut s =
            String::from("module flat(input clk, input rn, input [7:0] a, output [7:0] y);\n");
        for i in 0..rows {
            let prev = if i == 0 {
                "a[0]".into()
            } else {
                format!("q{}", i - 1)
            };
            let (b, c) = (i % 8, (i + 3) % 8);
            let _ = writeln!(
                s,
                "  wire n{i}, x{i}, o{i}, d{i}, q{i};\n  NAND2_X1 un{i} (.A({prev}), .B(a[{b}]), .Y(n{i}));\n  \
                 XOR2_X1 ux{i} (.A(n{i}), .B(q{i}), .Y(x{i}));\n  \
                 OAI21_X1 uo{i} (.A1(x{i}), .A2(n{i}), .B(a[{c}]), .Y(o{i}));\n  \
                 INV_X1 ui{i} (.A(o{i}), .Y(d{i}));\n  DFFR_X1 uf{i} (.CK(clk), .D(d{i}), .RN(rn), .Q(q{i}));"
            );
        }
        s + "  assign y = {q7, q6, q5, q4, q3, q2, q1, q0};\nendmodule\n"
    }

    #[test]
    fn nets_declared_between_connections_skip_sv_parser() {
        for src in [
            "module m(input a, output y); wire n; X u(.A(a), .Y(n)); tri t; reg r; logic [1:0] l; \
             supply0 g; supply1 v; X w(.A(n), .B(t), .C(r), .D(l)); wire k; and (k, n, g); \
             assign y = k; wire z; endmodule",
            "module m(a, y); input a; output y; X u(a, y); wire w; X v(.A(w), .clk); endmodule",
            "module m(input a); wire w = a; wire b; assign b = w; endmodule",
            "module m(input a); wire y; assign y = missing; wire b; X u(.A(a), .B(missing)); endmodule",
        ] {
            parsed_alike(src);
        }
        let design = parsed_alike(&interleaved_netlist(100));
        assert_eq!(design.modules[0].instances.len(), 500);
        let paths = temp_files(
            "interleaved",
            &[("flat.v", interleaved_netlist(1_000).as_bytes())],
        );
        let (design, runs) = files_alike(&paths, None);
        remove(&paths);
        assert_eq!(runs, 0);
        assert_eq!(design.modules[0].nets.len(), 5_004);
    }

    #[test]
    fn other_verilog_falls_back() {
        for src in [
            "module m; logic w = a; endmodule",
            "module m; reg r = 1'b0; endmodule",
            "module m; input reg a; endmodule",
            "module m; wire mem [0:3]; endmodule",
            "module m; wire [1:0][7:0] a; endmodule",
            "module m; parameter [7:0] P = 1; endmodule",
            "module m(input a); X u(.*); endmodule",
            "module m #(WIDTH = 8) (input a); endmodule",
            "module m; X #(.W(8)) u(.A(a)); endmodule",
            "module m; X u[1:0] (.A(a)); endmodule",
            "module m; X u(.A(a.b)); endmodule",
            "module m; X u(.A(a[i])); endmodule",
            "module m; X u(.A(f(a))); endmodule",
            "module m; X u(.A($signed(a))); endmodule",
            "module m; X u(.A(a), b); endmodule",
            "module m; assign y = a + ; endmodule",
            "module m; assign y = a /* c */ + b; endmodule",
            "module m; assign y = \"s\"; endmodule",
            "module m; assign #1 y = a; endmodule",
            "module m; assign y = a++; endmodule",
            "module m; and g(); endmodule",
            "module m; and g(y); endmodule",
            "module m; and g(1'b0, a); endmodule",
            "module m; and #1 (y, a, b); endmodule",
            "module m; bufif0 (y, a, en); endmodule",
            "module m; wire endmodule; endmodule",
            "module m; always @(*) y = a; endmodule",
            "module m; initial y = 0; endmodule",
            "module m; generate endgenerate endmodule",
            "module m; genvar i; endmodule",
            "module m; integer i; endmodule",
            "module m; defparam u.W = 1; endmodule",
            "module m; module n; endmodule endmodule",
            "module m; endmodule : m",
            "macromodule m; endmodule",
            "primitive p(y, a); output y; input a; table 0:1; endtable endprimitive",
            "interface i; endinterface",
            "package k; endpackage",
            "\x60include \"x.v\"\nmodule m; endmodule",
            "\x60define W 8\nmodule m; endmodule",
            "\x60ifdef W\nmodule m; endmodule\n\x60endif",
            "\x60timescale 1 ns / 1 ps\nmodule m; endmodule",
            "\x60timescale 2ns/1ps\nmodule m; endmodule",
            "(* keep module m; endmodule",
            "module m; (* keep *) endmodule",
            "module m; /* open",
            "module m;",
            "",
            "// nothing\n",
        ] {
            falls_back(src);
        }
    }

    #[test]
    fn rtl_fixtures_fall_back_to_the_same_design() {
        for rel in [
            "fixtures/verilog/01_counter.v",
            "fixtures/verilog/02_alu_hier.v",
        ] {
            let path = fixture(rel);
            assert_eq!(
                try_parse_file(&path, &mut Vec::new()),
                FastOutcome::Fallback
            );
            let (_, runs) = files_alike(std::slice::from_ref(&path), None);
            assert!(runs > 0);
            falls_back(&fs::read_to_string(&path).unwrap());
        }
    }

    #[test]
    fn a_fallback_drops_only_its_own_files_modules() {
        let paths = temp_files(
            "multi",
            &[
                (
                    "a.v",
                    b"module leaf(input a, output y); assign y = a; endmodule\n",
                ),
                (
                    "b.v",
                    b"module top(input a, output y); leaf u(.*); endmodule\n",
                ),
                (
                    "c.v",
                    b"module fine; endmodule\nmodule broken; assign y = a + ; endmodule\n",
                ),
                (
                    "d.v",
                    b"module half; endmodule\nmodule rest; always @(*) y = 1; endmodule\n",
                ),
                ("e.v", b"module bad_utf8; endmodule // \xff\n"),
                ("f.v", b"module last(input a); leaf u(.a(a)); endmodule\n"),
            ],
        );
        let mut all = paths.clone();
        all.push(paths[0].with_file_name("missing.v"));
        let mut modules = Vec::new();
        assert_eq!(try_parse_file(&paths[0], &mut modules), FastOutcome::Parsed);
        for path in &all[1..5] {
            assert_eq!(try_parse_file(path, &mut modules), FastOutcome::Fallback);
        }
        let (design, runs) = files_alike(&all, None);
        remove(&paths);
        assert!(runs > 0);
        let names: Vec<_> = design.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["leaf", "top", "half", "rest", "last"]);
        assert_eq!(design.diagnostics.len(), 3);
        let top = &design.modules[1].instances[0];
        assert_eq!(top.connections.len(), 2);
    }

    /// Whatever the fast path parses, sv-parser parses the same way.
    #[test]
    fn mutated_sources_parse_alike_or_fall_back() {
        let seeds = [
            "module a(input tri x, y, input z, output [3:0] q, r, output reg [1:0] s); endmodule",
            "module p(y, a); input a; output y; reg [3:0] y; endmodule",
            "module m; parameter W = 8, D = W - 1; localparam K = 2; wire [W-1:0] a; assign y = a[3]; endmodule",
            "module c(input clk); wire t; X u(.clk, .a(), .b(t), .c(t)); X v(t, , clk); X w(); endmodule",
            "module l(input [3:0] t, input clk); Y y1 (.A(~t & clk), .B(32'hFF), .H({t, {4{clk}}, t[3:0]})); endmodule",
            "module s(input a, b, c, d); assign {p, q} = a + b, r = a ? b : c == d; endmodule",
            "module d(input a, b); wire x, w = a & b; assign y = w; endmodule",
            "module g(input a, b, c, output y, z, w); and g1 (y, a, b), (z, a, b); buf (p, q, a); endmodule",
            "module e(input \\a[0] , output \\u/y ); wire \\n/1 ; X \\u/a[0] (.A({\\n/1 , \\a[0] })); endmodule",
            "\x60timescale 1ns/1ps (* a = \"x *) y\" *) module t2(input a); (* keep *) wire w; endmodule",
            "module n(o, i); output [3:0] o; input i; wire [1:0] w; supply0 g; tri1 t; nand (o, i, w), n2 (w, g, t); endmodule",
            "module k(input a); assign y = -a ^~ ~&a | 'z & 4'b10_1z ? (a) : {2{a}}; Z z(.A(a), .B(), .C); endmodule",
            "module q(input a, b); wire [7:0] v = 8'shF_F; not (x, y, a); assign v[3] = a, {x, y} = {a, b}; endmodule",
            "module r(a);\r\n\tinout a;\r\n\ttri a;\r\n\t// c\r\n\tX u (a, , a);\r\nendmodule\r\nmodule z; endmodule",
            "module i(input a); wire n; X u(.A(a), .Y(n)); wire [1:0] m2; and (m2[0], n, a); reg r; endmodule",
            "module alu_top ( clk, instr, zero_flag );\n  input [31:0] instr;\n  input clk;\n  output zero_flag;\n  wire   \\u_rf/regs[0][0] , \\u_rf/rd_n ;\n  tri    alu_zero;\n  supply1 VDD;\n  BUF_X1 \\u_dec/U0  ( .A(instr[28]), .Y(alu_op[0]) );\n  DFFR_X1 \\u_rf/U_REG_0  ( .CK(clk), .D(\\u_rf/n0 ), .RN(1'b1), .Q(\\u_rf/regs[0][0] ), .VDD(VDD) );\n  assign zero_flag = alu_zero;\nendmodule\n",
        ];
        let pieces = [
            ";",
            ",",
            "(",
            ")",
            "[",
            "]",
            "{",
            "}",
            ".",
            "#",
            "=",
            "'",
            "\"",
            "\\",
            " ",
            "\n",
            "/*",
            "*/",
            "//",
            "(*",
            "*)",
            "endmodule",
            "module m;",
            "wire",
            "reg",
            "input",
            "output",
            "assign",
            "and",
            "buf",
            "1'b0",
            "'1",
            "8'hF",
            "[1:0]",
            "[0]",
            "a",
            "\\x ",
            "\x60",
            "?",
            ":",
            "-",
            "+",
            "~",
            "&",
            "|",
            "^",
            "**",
            "<<",
            "<=",
            "!",
            "0",
            "1_0",
            "s",
            "\t",
            "\r\n",
            "parameter",
            "X u(",
        ];
        let mut state = 0xd1b5_4a32_d192_ed03u64;
        let mut next = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % n as u64) as usize
        };
        let (mut parsed, mut total) = (0, 0);
        for _ in 0..10_000 {
            let mut src: Vec<u8> = seeds[next(seeds.len())].as_bytes().to_vec();
            for _ in 0..1 + next(3) {
                let at = next(src.len() + 1);
                match next(3) {
                    0 if at < src.len() => {
                        let len = (1 + next(4)).min(src.len() - at);
                        src.drain(at..at + len);
                    }
                    _ => {
                        let piece = pieces[next(pieces.len())].as_bytes();
                        src.splice(at..at, piece.iter().copied());
                    }
                }
            }
            let Ok(src) = String::from_utf8(src) else {
                continue;
            };
            total += 1;
            if outcome(&src) == FastOutcome::Parsed {
                parsed += 1;
                let fast = parse_str(&src, "t.v", None, true).map_err(|e| e.to_string());
                let slow = parse_str(&src, "t.v", None, false).map_err(|e| e.to_string());
                assert_eq!(fast, slow, "{src:?}");
            }
        }
        assert!(parsed > total / 50, "{parsed} of {total} parsed");
    }

    #[test]
    fn keywords_are_sorted() {
        assert!(KEYWORD_LIST.is_sorted());
        assert!(KEYWORD_LIST.binary_search(&"endmodule").is_ok());
    }

    #[test]
    fn keyword_table_agrees_with_the_list() {
        let listed = |w: &str| KEYWORD_LIST.binary_search(&w).is_ok();
        let mut words: Vec<String> = Vec::new();
        for k in KEYWORD_LIST.iter() {
            words.extend((1..=k.len()).map(|n| k[..n].to_string()));
            words.extend([
                format!("{k}x"),
                format!("{k}_"),
                format!("{k}0"),
                k.to_uppercase(),
            ]);
            words.push(format!("{}{}", &k[..k.len() - 1], "z"));
        }
        let alphabet = "abcdefghijklmnopqrstuvwxyzA_0$";
        for a in alphabet.chars() {
            words.push(a.to_string());
            for b in alphabet.chars() {
                words.push(format!("{a}{b}"));
                words.extend(alphabet.chars().map(|c| format!("{a}{b}{c}")));
            }
        }
        words.push("pulsestyle_ondetectx".into());
        for word in &words {
            assert_eq!(is_keyword(word), listed(word), "{word}");
        }
        assert!(KEYWORD_LIST.iter().all(|k| is_keyword(k)));
    }

    #[test]
    fn netlist_directives_take_their_arguments_only() {
        for src in [
            "\x60default_nettype none
\x60celldefine module m(input a); X u(.A(a)); endmodule
\x60endcelldefine
",
            "\x60resetall module m; endmodule \x60default_nettype wire
",
            "\x60timescale 1ns/1ps \x60celldefine
module m; endmodule
\x60endcelldefine \x60resetall",
            "\x60default_nettype tri1 module m(input a); assign y = a; endmodule",
        ] {
            parsed_alike(src);
        }
        for src in [
            "\x60default_nettype
none module m; endmodule",
            "\x60default_nettype supply0 module m; endmodule",
            "\x60default_nettype /* c */ wire module m; endmodule",
            "\x60default_nettype module m; endmodule",
            "module m; \x60celldefine endmodule",
            "\x60unconnected_drive pull1 module m; endmodule",
        ] {
            falls_back(src);
        }
    }

    #[test]
    fn many_ports_keep_header_order_widths_and_first_seen_nets() {
        let names: Vec<String> = (0..40).map(|i| format!("p{i}")).collect();
        let mut src = format!("module m({});\n", names.join(", "));
        for name in names.iter().rev() {
            let _ = writeln!(src, "  output {name};");
        }
        for name in &names {
            let _ = writeln!(src, "  reg [3:0] {name};");
        }
        let _ = writeln!(
            src,
            "  assign q = {{{}, p3, p0}};\nendmodule",
            names.join(", ")
        );
        let design = parsed_alike(&src);
        let m = &design.modules[0];
        let ports: Vec<_> = m.ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(ports, names);
        for (i, port) in m.ports.iter().enumerate() {
            assert_eq!(port.id.0 as usize, i);
            assert_eq!(port.range.as_ref().and_then(BitRange::width), Some(4));
        }
        let rhs: Vec<_> = m.assigns[0]
            .rhs_nets
            .iter()
            .map(|n| m.net(*n).name.as_str())
            .collect();
        assert_eq!(rhs, names);
    }

    #[test]
    fn a_lone_net_connection_shares_the_net_name() {
        let long = "a_net_name_longer_than_23_bytes";
        let src = format!(
            "module m; wire {long}; X u(.A({long}), .B({long}[0]), .C(\\{long} )); endmodule"
        );
        let design = parsed_alike(&src);
        let (m, conns) = (
            &design.modules[0],
            &design.modules[0].instances[0].connections,
        );
        let shared = |c: &PortConn| c.expr.as_ptr() == m.nets[0].name.as_ptr();
        assert_eq!(
            conns.iter().map(shared).collect::<Vec<_>>(),
            [true, false, true]
        );
    }

    /// Files the fast path takes leave the macros of the files before them
    /// to the files after them, `undef` too.
    #[test]
    fn macros_carry_past_fast_files() {
        let paths = temp_files(
            "macros",
            &[
                (
                    "a.v",
                    b"\x60define W 3\nmodule a(input [\x60W:0] x); endmodule\n",
                ),
                ("b.v", b"module b(input x); endmodule\n"),
                (
                    "c.v",
                    b"module c(input [\x60W:0] y); endmodule\n\x60undef W\n",
                ),
                ("d.v", b"module d; endmodule\n"),
                (
                    "e.v",
                    b"\x60ifdef W\nmodule bad; endmodule\n\x60endif\nmodule e; endmodule\n",
                ),
            ],
        );
        let (design, runs) = files_alike(&paths, None);
        remove(&paths);
        // a, c and e, then the cache clear: b and d took the fast path.
        assert_eq!(runs, 4);
        let names: Vec<_> = design.modules.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["a", "b", "c", "d", "e"]);
        assert_eq!(
            design.modules[2].ports[0].range.as_ref().unwrap().msb,
            Some(3)
        );
    }
}

/// Without sv-parser, structural netlists still load, and anything else is an
/// error naming its input rather than a partial design.
#[cfg(all(test, not(feature = "sv-parser")))]
mod without_sv_parser {
    use std::path::PathBuf;

    use super::super::{ParseOptions, parse_verilog, parse_verilog_str};

    fn opts(rel: &str) -> ParseOptions {
        ParseOptions {
            paths: vec![
                PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../..")
                    .join(rel),
            ],
            ..ParseOptions::default()
        }
    }

    #[test]
    fn synthesized_netlist_parses() {
        let design = parse_verilog(&opts("fixtures/synopsys/alu_syn.vg")).unwrap();
        assert!(design.modules.iter().any(|m| !m.instances.is_empty()));
    }

    #[test]
    fn rtl_is_an_error_naming_its_input() {
        let err = parse_verilog(&opts("fixtures/verilog/01_counter.v")).unwrap_err();
        let err = err.to_string();
        assert!(
            err.contains("01_counter.v: could not parse structural Verilog"),
            "{err}"
        );
        let src =
            "module m(input clk, output reg q);\n  always @(posedge clk) q <= 1'b1;\nendmodule\n";
        let err = parse_verilog_str(src, "rtl.v", None)
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("rtl.v: could not parse structural Verilog"),
            "{err}"
        );
    }

    #[test]
    fn define_macros_are_an_error() {
        let mut opts = opts("fixtures/synopsys/alu_syn.vg");
        opts.defines.push(("WIDTH".into(), Some("8".into())));
        let err = parse_verilog(&opts).unwrap_err().to_string();
        assert_eq!(err, "`define macros require the `sv-parser` feature");
    }
}
