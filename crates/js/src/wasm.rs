//! WebAssembly in the realm (M29, decision D21; see
//! `docs/design/wasm.md`): the `wasmi` store a realm's modules live in,
//! made at its first module, and the natives the bootstrap's
//! `WebAssembly` classes call, the same on each engine (J5.6b):
//! [`WASM_NATIVES`] is their table, reading and answering [`Raw`]
//! values, which each backend makes of its own. A module's bytes cross
//! from the realm as base64, which `Uint8Array.prototype.toBase64` makes.
//!
//! A module calls a script's function by `wasmi`'s resumable call: the
//! host function made for the script's callable stops the module there
//! ([`CallJs`]), the native gives its arguments to the bootstrap, which
//! calls the callable with no borrow of the store held and resumes the
//! module with what it returned. So that function may call into modules
//! again, and nothing calls the realm from inside `wasmi`. A call's
//! answer to the bootstrap is an array: `[0, results...]` when it
//! returned, `[1, id, slot, arguments...]` when it stopped at a script's
//! function, `[2, class, message]` when it failed.
//!
//! A memory's bytes are the store's. Its buffer is each engine's to make
//! (`wasmMemoryBuffer`, `wasmSyncIn` and `wasmDetach`): on QuickJS-ng a
//! copy, its mirror, what scripts wrote in it going into the memory when
//! a call enters the store, and what modules wrote going out into it,
//! in runs of [`MIRROR_CHUNK`] bytes that differ, when a call leaves
//! ([`Wasm::sync_out`]), at most [`SYNC_SLICE`] bytes at once, as base64.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};

use wasmi::errors::{ErrorKind, HostError, InstantiationError};
use wasmi::{
    CompilationMode, Config, Engine, Error, Extern, ExternRef, ExternType, F32, F64, Func,
    FuncType, Global, Instance, Memory, MemoryType, Module, Mutability, Nullable, Ref, RefType,
    ResourceLimiter, ResumableCall, ResumableCallHostTrap, Store, Table, TableType, TrapCode, Val,
    ValType,
};
use wasmi_core::LimiterError;

use crate::WORK_PER_STEP;
use crate::natives::Budget;

use std::rc::Rc;

/// A run's budget as the store charges it (J5.6c): each engine's
/// backend keeps its own, QuickJS-ng's counting steps up to a limit,
/// MirelJS's counting its interrupt checks down.
pub(crate) trait RunBudget {
    /// The steps the run has left; none once it is spent.
    fn left(&self) -> u32;
    /// Adds `units` of work, a step for each [`WORK_PER_STEP`].
    fn charge(&self, units: u64);
    /// Spends what is left: the run ends at its next check.
    fn spend(&self);
}

impl RunBudget for Budget {
    fn left(&self) -> u32 {
        if self.exhausted.get() {
            0
        } else {
            self.limit.saturating_sub(self.steps.get())
        }
    }

    fn charge(&self, units: u64) {
        Budget::charge(self, units);
    }

    fn spend(&self) {
        self.exhausted.set(true);
    }
}

/// What a memory's buffer is kept as (J5.6c): a copy of the memory, on
/// an engine that lends no buffer's bytes (QuickJS-ng's mirror), or the
/// memory's own bytes lent in place, of the length they had when the
/// buffer was made (MirelJS's external store).
pub(crate) enum Mirror {
    #[allow(dead_code)]
    Copy(Vec<u8>),
    // MirelJS's backend's alone.
    #[cfg_attr(not(feature = "mireljs"), allow(dead_code))]
    Lent(usize),
}

/// The largest module a realm compiles.
pub(crate) const MAX_WASM_MODULE_BYTES: usize = 64 << 20;

/// A module's work a step of the run's budget buys, in `wasmi`'s fuel.
pub(crate) const WASM_FUEL_PER_STEP: u64 = 100_000;

/// What a realm's memories and tables hold, in all.
pub(crate) const MAX_WASM_MEMORY: usize = 256 << 20;

/// A realm's instances; its memories and tables, ten times as many each.
pub(crate) const MAX_WASM_INSTANCES: usize = 1_000;

/// A table's length.
pub(crate) const MAX_WASM_TABLE_ELEMENTS: usize = 10_000_000;

/// Calls between modules and scripts, nested.
pub(crate) const MAX_WASM_NESTING: usize = 64;

/// A module's calls, nested; deeper is a stack overflow (`RangeError`),
/// as the reference browser's is.
const MAX_WASM_RECURSION: usize = 10_000;

const _: () = assert!(WASM_FUEL_PER_STEP.is_multiple_of(WORK_PER_STEP));

/// What a realm's store may hold ([`MAX_WASM_MEMORY`] in all, a table's
/// element counted as 8 bytes): `wasmi` asks before it allocates.
#[derive(Default)]
pub(crate) struct Limiter {
    /// The bytes taken, and those the last growth took, given back if
    /// it failed after all.
    taken: usize,
    last: usize,
}

impl Limiter {
    fn take(&mut self, bytes: usize) -> bool {
        match self.taken.checked_add(bytes) {
            Some(taken) if taken <= MAX_WASM_MEMORY => {
                self.taken = taken;
                self.last = bytes;
                true
            }
            _ => false,
        }
    }

    fn give_back(&mut self) {
        self.taken -= std::mem::take(&mut self.last);
    }
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        Ok(self.take(desired.saturating_sub(current)))
    }

    fn table_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> Result<bool, LimiterError> {
        let bytes = desired.saturating_sub(current).saturating_mul(8);
        Ok(desired <= MAX_WASM_TABLE_ELEMENTS && self.take(bytes))
    }

    fn memory_grow_failed(
        &mut self,
        _error: &wasmi::errors::MemoryError,
    ) -> Result<(), LimiterError> {
        self.give_back();
        Ok(())
    }

    fn table_grow_failed(
        &mut self,
        _error: &wasmi::errors::TableError,
    ) -> Result<(), LimiterError> {
        self.give_back();
        Ok(())
    }

    fn instances(&self) -> usize {
        MAX_WASM_INSTANCES
    }

    fn tables(&self) -> usize {
        10 * MAX_WASM_INSTANCES
    }

    fn memories(&self) -> usize {
        10 * MAX_WASM_INSTANCES
    }
}

/// A memory's bytes and its buffer's are compared in runs of this many.
pub(crate) const MIRROR_CHUNK: usize = 4096;

/// The most bytes of a memory that cross into the store or out of it at
/// once (the bindings' `SYNC_SLICE`): a memory of megabytes as base64 at
/// once could take the realm's whole heap.
const SYNC_SLICE: usize = 1 << 16;

/// A value between the bootstrap and the store (J5.6b): what each
/// engine's backend reads a native's arguments as, and makes of its
/// answer.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Raw {
    Undefined,
    Null,
    Bool(bool),
    /// A number.
    Number(f64),
    /// A number made as a double whatever its value (a module's `f32` or
    /// `f64`), so that `-0` stays `-0` on an engine that would make a
    /// whole number an integer.
    Float(f64),
    /// A BigInt of 64 bits (an `i64`'s).
    BigInt(i64),
    Str(String),
    /// An array. A native's arguments hold arrays of values, not of
    /// arrays (which a backend reads as undefined); its answers nest.
    List(Vec<Raw>),
    /// A new `ArrayBuffer` of these bytes.
    Bytes(Vec<u8>),
}

impl Raw {
    /// The number it is, either kind.
    pub(crate) fn number(&self) -> Option<f64> {
        match self {
            Raw::Number(n) | Raw::Float(n) => Some(*n),
            _ => None,
        }
    }

    fn is_null(&self) -> bool {
        matches!(self, Raw::Null)
    }

    fn str(text: impl Into<String>) -> Raw {
        Raw::Str(text.into())
    }
}

/// What a native throws: a `TypeError` (the bootstrap broke a rule of
/// its own), a `RangeError`, or an internal error (the realm's
/// WebAssembly given up).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WasmError {
    Type(String),
    Range(String),
    Internal(String),
}

/// What a realm's modules are made in.
pub(crate) struct Wasm {
    engine: Engine,
    store: Store<Limiter>,
    /// The run's budget, which a module's work is charged to, and the
    /// fuel the call under way was given.
    budget: Rc<dyn RunBudget>,
    given: u64,
    /// The modules compiled, by their handles.
    modules: Vec<Compiled>,
    /// The instances made, by their handles, each with its module's.
    instances: Vec<(Instance, usize)>,
    /// The functions a script has been given, by their keys ([`key`]).
    funcs: HashMap<u32, Func>,
    /// The host functions made for scripts' callables, by their keys:
    /// each one's slot in the bootstrap and its index in its module.
    hosts: HashMap<u32, (u32, u32)>,
    /// Each instance's defined functions: the key of the first, how many,
    /// and the first's index in its module; in the order of their keys.
    defined: Vec<(u32, u32, u32)>,
    /// The external references made, by the index each holds of the
    /// bootstrap's values.
    externs: Vec<ExternRef>,
    /// The calls stopped at a script's function, by their ids.
    pending: Vec<Option<Pending>>,
    /// The memories, tables and globals a script has been given, by
    /// their keys.
    memories: HashMap<u32, Memory>,
    tables: HashMap<u32, Table>,
    globals: HashMap<u32, Global>,
    /// What the buffer a script has of a memory holds, by the memory's
    /// key: the memory as the last call into the store left it.
    mirrors: HashMap<u32, Mirror>,
    /// The runs of [`MIRROR_CHUNK`] bytes scripts' writes brought into
    /// memories ([`Wasm::sync_in`]), for the tests.
    #[allow(dead_code)]
    synced_in: u64,
}

/// A call stopped at a script's function, and where its results go.
struct Pending {
    call: ResumableCallHostTrap,
    outputs: Vec<Val>,
}

/// What a host function made for a script's callable gives `wasmi` when
/// a module calls it: the call stops there, with the callable's slot and
/// the arguments.
#[derive(Debug)]
struct CallJs {
    slot: u32,
    params: Vec<Val>,
}

impl fmt::Display for CallJs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a call of the script's function {}", self.slot)
    }
}

impl HostError for CallJs {}

/// A module's section as its bytes have it: its id, where it begins, and
/// where its contents begin and end.
struct Section {
    id: u8,
    at: usize,
    start: usize,
    end: usize,
}

/// What the interface and the bridge read of a module's bytes, in the
/// module's own order, which `wasmi` keeps not (it has its exports by
/// name and its imports by kind).
#[derive(Default)]
struct Shape {
    /// Each import's module, name and kind.
    imports: Vec<(String, String, &'static str)>,
    /// Each export's name and kind.
    exports: Vec<(String, &'static str)>,
    /// How many functions it imports, and how many it defines.
    imported_funcs: u32,
    defined_funcs: u32,
    /// Its start function's index.
    start: Option<u32>,
    sections: Vec<Section>,
}

/// A WebAssembly integer in the variable-length form, and its length.
fn leb(bytes: &[u8]) -> Option<(u32, usize)> {
    let mut value = 0u32;
    for (i, &byte) in bytes.iter().enumerate().take(5) {
        value |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

fn put_leb(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

impl Shape {
    /// What `bytes` say; `None` for bytes that are no module.
    fn read(bytes: &[u8]) -> Option<Shape> {
        use wasmparser::{ExternalKind, Parser, Payload, TypeRef};
        let mut shape = Shape::default();
        let mut at = 8;
        while at < bytes.len() {
            let (size, n) = leb(bytes.get(at + 1..)?)?;
            let start = at + 1 + n;
            let end = start
                .checked_add(size as usize)
                .filter(|&end| end <= bytes.len())?;
            shape.sections.push(Section {
                id: bytes[at],
                at,
                start,
                end,
            });
            at = end;
        }
        for payload in Parser::new(0).parse_all(bytes) {
            match payload.ok()? {
                Payload::ImportSection(reader) => {
                    for import in reader {
                        let import = import.ok()?;
                        let kind = match import.ty {
                            TypeRef::Func(_) => {
                                shape.imported_funcs += 1;
                                "function"
                            }
                            TypeRef::Table(_) => "table",
                            TypeRef::Memory(_) => "memory",
                            TypeRef::Global(_) => "global",
                            TypeRef::Tag(_) => "tag",
                        };
                        shape.imports.push((
                            import.module.to_owned(),
                            import.name.to_owned(),
                            kind,
                        ));
                    }
                }
                Payload::FunctionSection(reader) => shape.defined_funcs = reader.count(),
                Payload::ExportSection(reader) => {
                    for export in reader {
                        let export = export.ok()?;
                        let kind = match export.kind {
                            ExternalKind::Func => "function",
                            ExternalKind::Table => "table",
                            ExternalKind::Memory => "memory",
                            ExternalKind::Global => "global",
                            ExternalKind::Tag => "tag",
                        };
                        shape.exports.push((export.name.to_owned(), kind));
                    }
                }
                Payload::StartSection { func, .. } => shape.start = Some(func),
                _ => {}
            }
        }
        Some(shape)
    }

    /// A name for an export of the bridge's, none of the module's.
    fn reserve(&self, base: &str, taken: Option<&str>) -> String {
        let mut name = base.to_owned();
        while taken == Some(name.as_str()) || self.exports.iter().any(|(n, _)| *n == name) {
            name.push('_');
        }
        name
    }

    /// `bytes` with the function exports `extra` added and the start
    /// section taken out.
    fn rewrite(&self, bytes: &[u8], extra: &[(&str, u32)]) -> Option<Vec<u8>> {
        let mut entries = Vec::new();
        for (name, index) in extra {
            put_leb(&mut entries, u32::try_from(name.len()).ok()?);
            entries.extend_from_slice(name.as_bytes());
            entries.push(0);
            put_leb(&mut entries, *index);
        }
        let section = |out: &mut Vec<u8>, count: u32, rest: &[u8]| {
            let mut body = Vec::with_capacity(rest.len() + entries.len() + 5);
            put_leb(&mut body, count);
            body.extend_from_slice(rest);
            body.extend_from_slice(&entries);
            out.push(7);
            put_leb(out, body.len() as u32);
            out.extend_from_slice(&body);
        };
        let added = u32::try_from(extra.len()).ok()?;
        let mut out = Vec::with_capacity(bytes.len() + entries.len() + 16);
        out.extend_from_slice(bytes.get(..8)?);
        let mut written = false;
        for s in &self.sections {
            match s.id {
                // The start section, which the bridge calls itself.
                8 => continue,
                7 => {
                    let (count, n) = leb(&bytes[s.start..s.end])?;
                    section(
                        &mut out,
                        count.checked_add(added)?,
                        &bytes[s.start + n..s.end],
                    );
                    written = true;
                    continue;
                }
                // The sections after the exports' place: start, element,
                // code, data and data count.
                8..=12 if !written => {
                    section(&mut out, added, &[]);
                    written = true;
                }
                _ => {}
            }
            out.extend_from_slice(&bytes[s.at..s.end]);
        }
        if !written {
            section(&mut out, added, &[]);
        }
        Some(out)
    }
}

/// A module compiled, and what the bridge reads of it.
struct Compiled {
    module: Module,
    shape: Shape,
    /// The exports of the bridge's own ([`compile`]): its first defined
    /// function's, by which its instances' functions are named, and its
    /// start function's.
    first: Option<String>,
    start: Option<String>,
}

/// `bytes` compiled. A module that defines functions or has a start
/// function is compiled with exports of the bridge's own added for them
/// and its start section taken out, so that the bridge calls its start
/// function itself, resumably: `wasmi` would call it at instantiation,
/// where it cannot stop at a script's function. A module that fails
/// fails with the error of its bytes as they came.
fn compile(engine: &Engine, bytes: &[u8]) -> Result<Compiled, String> {
    let Some(shape) = Shape::read(bytes) else {
        return Err(Module::new(engine, bytes).err().map_or_else(
            || "the module could not be read".to_owned(),
            |error| error.to_string(),
        ));
    };
    let first = (shape.defined_funcs > 0).then(|| shape.reserve("mirel.first", None));
    let start = shape
        .start
        .map(|_| shape.reserve("mirel.start", first.as_deref()));
    if first.is_some() || start.is_some() {
        let mut extra = Vec::new();
        if let Some(name) = &first {
            extra.push((name.as_str(), shape.imported_funcs));
        }
        if let (Some(name), Some(index)) = (&start, shape.start) {
            extra.push((name.as_str(), index));
        }
        let made = shape
            .rewrite(bytes, &extra)
            .and_then(|bytes| Module::new(engine, &bytes).ok());
        // The start function takes nothing and gives nothing, which the
        // module's own validation would have held it to.
        let fits = |module: &Module| {
            start.as_ref().is_none_or(|name| {
                module.exports().any(|export| {
                    export.name() == name
                        && matches!(export.ty(), ExternType::Func(ty)
                            if ty.params().is_empty() && ty.results().is_empty())
                })
            })
        };
        if let Some(module) = made.filter(fits) {
            return Ok(Compiled {
                module,
                shape,
                first,
                start,
            });
        }
    }
    match Module::new(engine, bytes) {
        Ok(module) => Ok(Compiled {
            module,
            shape,
            first: None,
            start: None,
        }),
        Err(error) => Err(error.to_string()),
    }
}

/// The key `wasmi` gave a function of the store, which tells two apart:
/// `wasmi` has no equality for them and names the key only in their
/// `Debug` form (its version held by the lockfile, and the form by the
/// tests of the functions' identity).
fn key(item: &impl fmt::Debug) -> Option<u32> {
    let text = format!("{item:?}");
    let digits = text.split_once("key: ")?.1;
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end].parse().ok()
}

/// `bytes` as base64, which `setFromBase64` reads.
fn to_base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let byte = |i: usize| u32::from(chunk.get(i).copied().unwrap_or(0));
        let word = byte(0) << 16 | byte(1) << 8 | byte(2);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(LETTERS[(word >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The value type the bootstrap names by `letter`.
fn value_type(letter: &str) -> Option<ValType> {
    Some(match letter {
        "i" => ValType::I32,
        "I" => ValType::I64,
        "f" => ValType::F32,
        "F" => ValType::F64,
        "r" => ValType::FuncRef,
        "e" => ValType::ExternRef,
        _ => return None,
    })
}

/// A reference value as a table holds it.
fn reference(val: Val) -> Ref {
    match val {
        Val::ExternRef(held) => Ref::Extern(held),
        Val::FuncRef(func) => Ref::Func(func),
        _ => Ref::Func(Nullable::Null),
    }
}

/// A table's element type: as a value's, and as the reference browser
/// names it.
fn element(ty: RefType) -> (ValType, &'static str) {
    match ty {
        RefType::Func => (ValType::FuncRef, "funcref"),
        RefType::Extern => (ValType::ExternRef, "externref"),
    }
}

/// A value type as the bootstrap names it.
fn letter(ty: ValType) -> char {
    match ty {
        ValType::I32 => 'i',
        ValType::I64 => 'I',
        ValType::F32 => 'f',
        ValType::F64 => 'F',
        ValType::V128 => 'v',
        ValType::FuncRef => 'r',
        ValType::ExternRef => 'e',
    }
}

/// A function type as the bootstrap reads it: its parameters' letters,
/// `:`, its results'.
fn signature(ty: &FuncType) -> String {
    let mut out: String = ty.params().iter().map(|&t| letter(t)).collect();
    out.push(':');
    out.extend(ty.results().iter().map(|&t| letter(t)));
    out
}

fn kind_of(ty: &ExternType) -> &'static str {
    match ty {
        ExternType::Func(_) => "function",
        ExternType::Table(_) => "table",
        ExternType::Memory(_) => "memory",
        ExternType::Global(_) => "global",
    }
}

/// For each of `module`'s imports as `wasmi` has them, by kind, its
/// place in the module's own order, which `kinds` gives.
fn places(kinds: &[&'static str], module: &Module) -> Option<Vec<usize>> {
    let mut cursors: HashMap<&str, usize> = HashMap::new();
    module
        .imports()
        .map(|import| {
            let kind = kind_of(import.ty());
            let cursor = cursors.entry(kind).or_insert(0);
            let at = (*cursor..kinds.len()).find(|&i| kinds[i] == kind)?;
            *cursor = at + 1;
            Some(at)
        })
        .collect()
}

/// The class and words of what the bootstrap throws for `error`: a trap
/// a `RuntimeError` in the reference browser's words, a recursion too
/// deep its `RangeError`, a resource refused a `RangeError`, an import
/// that does not fit a `LinkError`.
fn failure(error: &Error) -> (&'static str, String) {
    if let Some(code) = error.as_trap_code() {
        let words = match code {
            TrapCode::StackOverflow => {
                return ("RangeError", "Maximum call stack size exceeded".into());
            }
            TrapCode::UnreachableCodeReached => "unreachable",
            TrapCode::MemoryOutOfBounds => "memory access out of bounds",
            TrapCode::TableOutOfBounds => "table index is out of bounds",
            TrapCode::IndirectCallToNull => "null function",
            TrapCode::IntegerDivisionByZero => "divide by zero",
            TrapCode::IntegerOverflow => "divide result unrepresentable",
            TrapCode::BadConversionToInteger => "float unrepresentable in integer range",
            TrapCode::BadSignature => "function signature mismatch",
            _ => return ("RuntimeError", code.to_string()),
        };
        return ("RuntimeError", words.into());
    }
    let class = match error.kind() {
        ErrorKind::Instantiation(
            InstantiationError::TooManyInstances
            | InstantiationError::TooManyTables
            | InstantiationError::TooManyMemories
            | InstantiationError::FailedToInstantiateMemory(_)
            | InstantiationError::FailedToInstantiateTable(_),
        )
        | ErrorKind::Memory(_)
        | ErrorKind::Table(_) => "RangeError",
        ErrorKind::Instantiation(InstantiationError::ElementSegmentDoesNotFit { .. }) => {
            "RuntimeError"
        }
        ErrorKind::Instantiation(_) => "LinkError",
        _ => "RuntimeError",
    };
    (class, error.to_string())
}

/// `[0, values...]`: what the bootstrap reads of a native that may fail.
fn answer(values: Vec<Raw>) -> Raw {
    let mut out = Vec::with_capacity(values.len() + 1);
    out.push(Raw::Number(0.0));
    out.extend(values);
    Raw::List(out)
}

/// `[2, class, message]`: what the bootstrap throws.
fn failed(class: &str, message: &str) -> Raw {
    Raw::List(vec![Raw::Number(2.0), Raw::str(class), Raw::str(message)])
}

/// A handle the bootstrap gave that names nothing: a fault of its own.
fn unknown<T>(what: &str) -> Result<T, WasmError> {
    Err(WasmError::Type(format!("not {what}")))
}

impl Wasm {
    fn new(budget: Rc<dyn RunBudget>) -> Wasm {
        let mut config = Config::default();
        // The core 2.0 features, and 3.0's tail calls, extended
        // constant expressions and multiple memories, as `wasmi` has
        // them; not SIMD or memory64, which this build leaves out.
        config
            .wasm_custom_page_sizes(false)
            .wasm_wide_arithmetic(false)
            .compilation_mode(CompilationMode::LazyTranslation)
            .consume_fuel(true)
            .set_max_recursion_depth(MAX_WASM_RECURSION);
        let engine = Engine::new(&config);
        let mut store = Store::new(&engine, Limiter::default());
        store.limiter(|limiter| limiter as &mut dyn ResourceLimiter);
        Wasm {
            engine,
            store,
            budget,
            given: 0,
            modules: Vec::new(),
            instances: Vec::new(),
            funcs: HashMap::new(),
            hosts: HashMap::new(),
            defined: Vec::new(),
            externs: Vec::new(),
            pending: Vec::new(),
            memories: HashMap::new(),
            tables: HashMap::new(),
            globals: HashMap::new(),
            mirrors: HashMap::new(),
            synced_in: 0,
        }
    }

    /// `item`'s key, the item kept in `map` for the scripts that have it.
    fn keep<T: Copy + fmt::Debug>(map: &mut HashMap<u32, T>, item: T) -> Option<u32> {
        let key = key(&item)?;
        map.entry(key).or_insert(item);
        Some(key)
    }

    /// What a script's handle names in `map`.
    pub(crate) fn kept<T: Copy>(
        map: &HashMap<u32, T>,
        handle: f64,
        what: &str,
    ) -> Result<T, WasmError> {
        let key = index(handle).and_then(|key| u32::try_from(key).ok());
        match key.and_then(|key| map.get(&key)) {
            Some(item) => Ok(*item),
            None => unknown(what),
        }
    }

    fn module(&self, handle: f64) -> Result<&Compiled, WasmError> {
        match index(handle).and_then(|at| self.modules.get(at)) {
            Some(module) => Ok(module),
            None => unknown("a module"),
        }
    }

    /// `func`'s key, the function kept for the scripts that have it.
    fn func(&mut self, func: Func) -> Option<u32> {
        Wasm::keep(&mut self.funcs, func)
    }

    /// The function a script's handle names.
    fn func_of(&self, handle: f64) -> Result<Func, WasmError> {
        Wasm::kept(&self.funcs, handle, "a function of the store")
    }

    /// The name of the function `key`: its index in its module, as the
    /// interface names a function.
    fn name(&self, key: u32) -> u32 {
        if let Some(&(_, index)) = self.hosts.get(&key) {
            return index;
        }
        let at = self.defined.partition_point(|&(first, _, _)| first <= key);
        match at.checked_sub(1).map(|at| self.defined[at]) {
            Some((first, count, offset)) if key - first < count => offset + (key - first),
            _ => 0,
        }
    }

    /// A raw value of the bootstrap's, converted already by the
    /// interface's `ToWebAssemblyValue`, as one of `ty`.
    fn val(&mut self, value: &Raw, ty: ValType) -> Result<Val, WasmError> {
        let number = || value.number().ok_or("a number");
        let made = match ty {
            ValType::I32 => number().map(|n| Val::I32(n as i32)),
            ValType::I64 => match value {
                Raw::BigInt(n) => Ok(Val::I64(*n)),
                _ => Err("a BigInt"),
            },
            ValType::F32 => number().map(|n| Val::F32(F32::from_float(n as f32))),
            ValType::F64 => number().map(|n| Val::F64(F64::from_float(n))),
            ValType::FuncRef if value.is_null() => Ok(Val::FuncRef(Nullable::Null)),
            ValType::FuncRef => {
                let func = self.func_of(number().unwrap_or(-1.0))?;
                Ok(Val::FuncRef(Nullable::Val(func)))
            }
            ValType::ExternRef if value.is_null() => Ok(Val::ExternRef(Nullable::Null)),
            ValType::ExternRef => {
                let at = number().ok().and_then(index);
                match at {
                    Some(at) if at < self.externs.len() => Ok(self.externs[at]),
                    Some(at) if at == self.externs.len() => {
                        let made = ExternRef::new(&mut self.store, at as u32);
                        self.externs.push(made);
                        Ok(made)
                    }
                    _ => Err("an external value's index"),
                }
                .map(|made| Val::ExternRef(Nullable::Val(made)))
            }
            ValType::V128 => Err("a value of a known type"),
        };
        made.or_else(unknown)
    }

    /// `val` as the bootstrap reads it: a number, a BigInt, a function's
    /// key, an external value's index, or null.
    fn raw(&mut self, val: &Val) -> Result<Raw, WasmError> {
        Ok(match val {
            Val::I32(n) => Raw::Number(f64::from(*n)),
            Val::I64(n) => Raw::BigInt(*n),
            Val::F32(n) => Raw::Float(f64::from(n.to_float())),
            Val::F64(n) => Raw::Float(n.to_float()),
            Val::FuncRef(func) => match func.val() {
                Some(func) => match self.func(*func) {
                    Some(key) => Raw::Number(f64::from(key)),
                    None => return unknown("a function with a key"),
                },
                None => Raw::Null,
            },
            Val::ExternRef(held) => match held.val() {
                Some(held) => match held.data(&self.store).downcast_ref::<u32>() {
                    Some(&at) => Raw::Number(f64::from(at)),
                    None => Raw::Null,
                },
                None => Raw::Null,
            },
            Val::V128(_) => Raw::Null,
        })
    }

    /// The fuel the run's budget has left given to a call into the store.
    fn fuel(&mut self) {
        self.given = u64::from(self.budget.left()) * WASM_FUEL_PER_STEP;
        let _ = self.store.set_fuel(self.given);
    }

    /// The fuel the call burned, charged to the run.
    fn burned(&mut self) {
        let left = self.store.get_fuel().unwrap_or(0);
        let units = self.given.saturating_sub(left) / (WASM_FUEL_PER_STEP / WORK_PER_STEP);
        self.budget.charge(units);
        self.given = 0;
    }

    /// A call's answer to the bootstrap: its results, the script's
    /// function it stopped at, or its failure.
    fn outcome(
        &mut self,
        result: Result<ResumableCall, Error>,
        outputs: Vec<Val>,
    ) -> Result<Raw, WasmError> {
        match result {
            Ok(ResumableCall::Finished) => {
                let mut out = vec![Raw::Number(0.0)];
                for val in &outputs {
                    out.push(self.raw(val)?);
                }
                Ok(Raw::List(out))
            }
            Ok(ResumableCall::HostTrap(call)) => {
                let (slot, params) = match call.host_error().downcast_ref::<CallJs>() {
                    Some(stop) => (stop.slot, stop.params.clone()),
                    None => return Ok(failed("RuntimeError", &call.host_error().to_string())),
                };
                let id = self.pending.len();
                self.pending.push(Some(Pending { call, outputs }));
                let mut out = vec![
                    Raw::Number(1.0),
                    Raw::Number(id as f64),
                    Raw::Number(f64::from(slot)),
                ];
                for val in &params {
                    out.push(self.raw(val)?);
                }
                Ok(Raw::List(out))
            }
            // The run's budget is spent: the realm's interrupt ends the
            // run at its next check, as a script that loops is ended.
            Ok(ResumableCall::OutOfFuel(_)) => {
                self.budget.spend();
                Ok(failed("RangeError", "the script ran too long"))
            }
            Err(error) => {
                let (class, message) = failure(&error);
                Ok(failed(class, &message))
            }
        }
    }

    /// A call of the function `handle` with the raw arguments `args`;
    /// `top` when no other call is under way, so that any call still
    /// stopped is one a script's error left behind.
    fn call(&mut self, handle: f64, args: &[Raw], top: bool) -> Result<Raw, WasmError> {
        let func = self.func_of(handle)?;
        if top {
            self.pending.clear();
        }
        if self.pending.iter().flatten().count() >= MAX_WASM_NESTING {
            return Ok(failed("RangeError", "Maximum call stack size exceeded"));
        }
        let ty = func.ty(&self.store);
        let mut inputs = Vec::with_capacity(ty.params().len());
        for (i, &t) in ty.params().iter().enumerate() {
            inputs.push(self.val(args.get(i).unwrap_or(&Raw::Undefined), t)?);
        }
        let mut outputs: Vec<Val> = ty
            .results()
            .iter()
            .map(|&t| Val::default_for_ty(t))
            .collect();
        self.fuel();
        let result = func.call_resumable(&mut self.store, &inputs, &mut outputs);
        self.burned();
        self.outcome(result, outputs)
    }

    /// The call `id`, stopped at a script's function, resumed with what
    /// the function returned, raw.
    fn resume(&mut self, id: f64, results: &[Raw]) -> Result<Raw, WasmError> {
        // The calls stopped above it are over: a script's error left
        // them, its bootstrap unable to say so (its stack spent).
        let at = index(id).unwrap_or(usize::MAX);
        self.pending.truncate(at.saturating_add(1));
        let Some(Pending { call, mut outputs }) = self.pending.get_mut(at).and_then(Option::take)
        else {
            return unknown("a call stopped");
        };
        self.trim();
        let ty = call.host_func().ty(&self.store);
        let mut inputs = Vec::with_capacity(ty.results().len());
        for (i, &t) in ty.results().iter().enumerate() {
            inputs.push(self.val(results.get(i).unwrap_or(&Raw::Undefined), t)?);
        }
        self.fuel();
        let result = call.resume(&mut self.store, &inputs, &mut outputs);
        self.burned();
        self.outcome(result, outputs)
    }

    /// The calls stopped that are no longer, off the top.
    fn trim(&mut self) {
        while matches!(self.pending.last(), Some(None)) {
            self.pending.pop();
        }
    }

    /// An instance of the module `handle`, its imports `given` as the
    /// bootstrap resolved them in the module's order, a tag and a value
    /// each: `"f"` and a function's key, `"h"` and the slot of a script's
    /// callable, `"g"` and a global's value, `"m"`, `"t"` and `"G"` and
    /// a memory's, a table's and a global's key. `[0, instance, start]`,
    /// the key of the start function or -1; or why it failed.
    fn instantiate(&mut self, handle: f64, given: &[Raw]) -> Result<Raw, WasmError> {
        let Some(at) = index(handle).filter(|&at| at < self.modules.len()) else {
            return unknown("a module");
        };
        let compiled = &self.modules[at];
        let module = compiled.module.clone();
        let kinds: Vec<&'static str> = compiled.shape.imports.iter().map(|i| i.2).collect();
        let (imported, defined) = (compiled.shape.imported_funcs, compiled.shape.defined_funcs);
        let (first, start) = (compiled.first.clone(), compiled.start.clone());
        let Some(places) = places(&kinds, &module) else {
            return unknown("a module's imports");
        };
        let mut externs = Vec::with_capacity(places.len());
        for (import, place) in module.imports().zip(places) {
            let Some(Raw::Str(tag)) = given.get(2 * place) else {
                return unknown("an import's tag");
            };
            let value = given.get(2 * place + 1).unwrap_or(&Raw::Undefined);
            let label = format!(
                r#"Import #{place} "{}" "{}""#,
                import.module(),
                import.name()
            );
            externs.push(match (import.ty(), tag.as_str()) {
                (ExternType::Func(ty), "f") => {
                    let func = self.func_of(value.number().unwrap_or(-1.0))?;
                    if func.ty(&self.store) != *ty {
                        let message =
                            format!("{label}: imported function does not match the expected type");
                        return Ok(failed("LinkError", &message));
                    }
                    Extern::Func(func)
                }
                (ExternType::Func(ty), "h") => {
                    let slot = value.number().unwrap_or(0.0) as u32;
                    let func = Func::new(&mut self.store, ty.clone(), move |_, params, _| {
                        Err(Error::host(CallJs {
                            slot,
                            params: params.to_vec(),
                        }))
                    });
                    let Some(key) = self.func(func) else {
                        return unknown("a function with a key");
                    };
                    let index = kinds[..place].iter().filter(|k| **k == "function").count();
                    self.hosts.insert(key, (slot, index as u32));
                    Extern::Func(func)
                }
                (ExternType::Global(ty), "g") => {
                    let val = self.val(value, ty.content())?;
                    Extern::Global(Global::new(&mut self.store, val, Mutability::Const))
                }
                (ExternType::Memory(_), "m") => {
                    let handle = value.number().unwrap_or(-1.0);
                    Extern::Memory(Wasm::kept(&self.memories, handle, "a memory")?)
                }
                (ExternType::Table(_), "t") => {
                    let handle = value.number().unwrap_or(-1.0);
                    Extern::Table(Wasm::kept(&self.tables, handle, "a table")?)
                }
                (ExternType::Global(_), "G") => {
                    let handle = value.number().unwrap_or(-1.0);
                    Extern::Global(Wasm::kept(&self.globals, handle, "a global")?)
                }
                _ => return unknown("an import of its kind"),
            });
        }
        let instance = match Instance::new(&mut self.store, &module, &externs) {
            Ok(instance) => instance,
            Err(error) => {
                let (class, message) = failure(&error);
                return Ok(failed(class, &message));
            }
        };
        if let Some(func) = first.and_then(|name| instance.get_func(&self.store, &name))
            && let Some(key) = self.func(func)
        {
            let at = self.defined.partition_point(|&(first, _, _)| first <= key);
            self.defined.insert(at, (key, defined, imported));
        }
        let start = match start.and_then(|name| instance.get_func(&self.store, &name)) {
            Some(func) => self.func(func).map_or(-1.0, f64::from),
            None => -1.0,
        };
        self.instances.push((instance, at));
        Ok(answer(vec![
            Raw::Number((self.instances.len() - 1) as f64),
            Raw::Number(start),
        ]))
    }

    /// The instance `handle`'s exports in its module's order: each one's
    /// name, kind and key.
    fn exports(&mut self, handle: f64) -> Result<Raw, WasmError> {
        let Some(&(instance, at)) = index(handle).and_then(|at| self.instances.get(at)) else {
            return unknown("an instance");
        };
        let exports = self.modules[at].shape.exports.clone();
        let mut out = Vec::new();
        for (name, kind) in exports {
            let key = match instance.get_export(&self.store, &name) {
                Some(Extern::Func(func)) => self.func(func),
                Some(Extern::Memory(memory)) => Wasm::keep(&mut self.memories, memory),
                Some(Extern::Table(table)) => Wasm::keep(&mut self.tables, table),
                Some(Extern::Global(global)) => Wasm::keep(&mut self.globals, global),
                None => continue,
            };
            let Some(key) = key else {
                return unknown("an export with a key");
            };
            out.extend([Raw::Str(name), Raw::str(kind), Raw::Number(f64::from(key))]);
        }
        Ok(Raw::List(out))
    }

    /// A memory of `initial` pages, at most `maximum` (none when
    /// negative): `[0, key]`, or why there is none.
    fn memory_new(&mut self, initial: f64, maximum: f64) -> Raw {
        // The builder refuses limits that do not fit, where `new` panics.
        let mut ty = MemoryType::builder();
        ty.min(initial as u64)
            .max((maximum >= 0.0).then_some(maximum as u64));
        let made = ty
            .build()
            .ok()
            .and_then(|ty| Memory::new(&mut self.store, ty).ok())
            .and_then(|memory| Wasm::keep(&mut self.memories, memory));
        match made {
            Some(key) => answer(vec![Raw::Number(f64::from(key))]),
            None => failed("RangeError", "could not allocate memory"),
        }
    }

    /// The memory `handle` grown by `delta` pages: `[0, its pages
    /// before]`, or why it did not grow. Its buffer is the script's to
    /// detach.
    fn memory_grow(&mut self, handle: f64, delta: f64) -> Result<Raw, WasmError> {
        let memory = Wasm::kept(&self.memories, handle, "a memory")?;
        Ok(match memory.grow(&mut self.store, delta as u64) {
            Ok(before) => {
                self.mirrors.remove(&(handle as u32));
                answer(vec![Raw::Number(before as f64)])
            }
            Err(_) => failed("RangeError", "Maximum memory size exceeded"),
        })
    }

    /// The bytes of a new buffer of the memory `handle`, kept as its
    /// mirror.
    #[allow(dead_code)]
    pub(crate) fn memory_mirror(&mut self, handle: f64) -> Result<Vec<u8>, WasmError> {
        let memory = Wasm::kept(&self.memories, handle, "a memory")?;
        let bytes = memory.data(&self.store).to_vec();
        self.mirrors
            .insert(handle as u32, Mirror::Copy(bytes.clone()));
        Ok(bytes)
    }

    /// A new buffer of the memory `handle` over its own bytes, lent in
    /// place ([`Wasm::with_memory_bytes`]): their length, which the
    /// buffer keeps until [`Wasm::sync_out`] reports the memory grown.
    // MirelJS's backend's alone.
    #[cfg_attr(not(feature = "mireljs"), allow(dead_code))]
    pub(crate) fn memory_lent(&mut self, handle: f64) -> Result<usize, WasmError> {
        let memory = Wasm::kept(&self.memories, handle, "a memory")?;
        let len = memory.data(&self.store).len();
        self.mirrors.insert(handle as u32, Mirror::Lent(len));
        Ok(len)
    }

    /// `f` given the bytes of the memory `key`, where they are; `None`
    /// for a key that names none.
    // MirelJS's backend's alone.
    #[cfg_attr(not(feature = "mireljs"), allow(dead_code))]
    pub(crate) fn with_memory_bytes<R>(
        &mut self,
        key: u32,
        f: impl FnOnce(&mut [u8]) -> R,
    ) -> Option<R> {
        let memory = *self.memories.get(&key)?;
        Some(f(memory.data_mut(&mut self.store)))
    }

    /// The runs of bytes scripts' writes brought into memories.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn synced_in(&self) -> u64 {
        self.synced_in
    }

    /// What a script wrote in a memory's buffer, `bytes` as it holds
    /// them, into the memory: each run of [`MIRROR_CHUNK`] bytes that
    /// differs from the mirror, copied into it and the memory; the rest
    /// compared alone. Nothing of a buffer detached (no bytes), of one
    /// lent in place, or of a memory grown since its buffer was made: the
    /// next leaving's to report. Was every byte of the buffer as base64
    /// at each call into the store (Twitch's player's worker: 32 MB, a
    /// dozen times a second).
    #[allow(dead_code)]
    pub(crate) fn sync_in(&mut self, handle: f64, bytes: Option<&[u8]>) -> Result<(), WasmError> {
        let memory = Wasm::kept(&self.memories, handle, "a memory")?;
        let Some(Mirror::Copy(mirror)) = self.mirrors.get_mut(&(handle as u32)) else {
            return Ok(());
        };
        let data = memory.data_mut(&mut self.store);
        if mirror.len() != data.len() {
            return Ok(());
        }
        let mut copied = 0;
        if let Some(bytes) = bytes.filter(|bytes| bytes.len() == mirror.len()) {
            let runs = bytes
                .chunks(MIRROR_CHUNK)
                .zip(mirror.chunks_mut(MIRROR_CHUNK))
                .zip(data.chunks_mut(MIRROR_CHUNK));
            for ((given, kept), into) in runs {
                if given != kept {
                    kept.copy_from_slice(given);
                    into.copy_from_slice(given);
                    copied += 1;
                }
            }
        }
        self.synced_in += copied;
        Ok(())
    }

    /// What modules wrote, for the buffers, at most [`SYNC_SLICE`] bytes
    /// of it, the rest the next call's (none left when it is empty): each
    /// memory whose buffer differs, its key and each run of bytes that
    /// differs, its offset and its bytes as base64; a memory grown, its
    /// key alone, its buffer to be detached.
    fn sync_out(&mut self) -> Raw {
        let mut out = Vec::new();
        let mut grown = Vec::new();
        let mut left = SYNC_SLICE;
        for (&key, mirror) in &mut self.mirrors {
            let Some(memory) = self.memories.get(&key) else {
                continue;
            };
            let data = memory.data(&self.store);
            let mut change = vec![Raw::Number(f64::from(key))];
            let mirror = match mirror {
                Mirror::Copy(mirror) => mirror,
                // Its buffer reads the memory in place: grown, it is
                // detached, as the memory's bytes moved.
                Mirror::Lent(len) => {
                    if data.len() != *len {
                        grown.push(key);
                        out.push(Raw::List(change));
                    }
                    continue;
                }
            };
            if data.len() != mirror.len() {
                grown.push(key);
            } else {
                let end = |at: usize| (at + MIRROR_CHUNK).min(data.len());
                let mut at = 0;
                while at < data.len() && left > 0 {
                    let start = at;
                    while at < data.len()
                        && at - start < left
                        && data[at..end(at)] != mirror[at..end(at)]
                    {
                        at = end(at);
                    }
                    if at > start {
                        mirror[start..at].copy_from_slice(&data[start..at]);
                        change.push(Raw::Number(start as f64));
                        change.push(Raw::Str(to_base64(&data[start..at])));
                        left = left.saturating_sub(at - start);
                    } else {
                        at = end(at);
                    }
                }
                if change.len() == 1 {
                    continue;
                }
            }
            out.push(Raw::List(change));
        }
        for key in grown {
            self.mirrors.remove(&key);
        }
        Raw::List(out)
    }

    /// A table of `letter`'s references, `initial` long, at most
    /// `maximum` (none when negative), each element `init`: `[0, key]`,
    /// or why there is none.
    fn table_new(
        &mut self,
        letter: &str,
        limits: (f64, f64),
        init: &Raw,
    ) -> Result<Raw, WasmError> {
        let ty = match letter {
            "e" => RefType::Extern,
            _ => RefType::Func,
        };
        let init = reference(self.val(init, element(ty).0)?);
        let (initial, maximum) = (
            limits.0 as u32,
            (limits.1 >= 0.0).then_some(limits.1 as u32),
        );
        // `TableType::new` panics at limits that do not fit.
        if maximum.is_some_and(|maximum| maximum < initial) {
            return Ok(failed("RangeError", "could not allocate table"));
        }
        let ty = TableType::new(ty, initial, maximum);
        let made = Table::new(&mut self.store, ty, init)
            .ok()
            .and_then(|table| Wasm::keep(&mut self.tables, table));
        Ok(match made {
            Some(key) => answer(vec![Raw::Number(f64::from(key))]),
            None => failed("RangeError", "could not allocate table"),
        })
    }

    /// Why `index` is past the table's end, in the reference browser's
    /// words.
    fn past_end(&self, table: Table, index: f64) -> Raw {
        let message = format!(
            "invalid address {index} in {} table of size {}",
            element(table.ty(&self.store).element()).1,
            table.size(&self.store)
        );
        failed("RangeError", &message)
    }

    /// The element `index` of the table `handle`: `[0, value]`, or why
    /// there is none.
    fn table_get(&mut self, handle: f64, index: f64) -> Result<Raw, WasmError> {
        let table = Wasm::kept(&self.tables, handle, "a table")?;
        match table.get(&self.store, index as u64) {
            Some(held) => {
                let value = self.raw(&Val::from(held))?;
                Ok(answer(vec![value]))
            }
            None => Ok(self.past_end(table, index)),
        }
    }

    /// The element `index` of the table `handle` set to `value`: `[0]`,
    /// or why it is not.
    fn table_set(&mut self, handle: f64, index: f64, value: &Raw) -> Result<Raw, WasmError> {
        let table = Wasm::kept(&self.tables, handle, "a table")?;
        let ty = element(table.ty(&self.store).element()).0;
        let held = reference(self.val(value, ty)?);
        Ok(match table.set(&mut self.store, index as u64, held) {
            Ok(()) => answer(Vec::new()),
            Err(_) => self.past_end(table, index),
        })
    }

    /// The table `handle` grown by `delta` elements of `value`: `[0, its
    /// length before]`, or why it did not grow.
    fn table_grow(&mut self, handle: f64, delta: f64, value: &Raw) -> Result<Raw, WasmError> {
        let table = Wasm::kept(&self.tables, handle, "a table")?;
        let ty = element(table.ty(&self.store).element()).0;
        let held = reference(self.val(value, ty)?);
        Ok(match table.grow(&mut self.store, delta as u64, held) {
            Ok(before) => answer(vec![Raw::Number(before as f64)]),
            Err(_) => failed("RangeError", &format!("failed to grow table by {delta}")),
        })
    }

    /// A global of `letter`'s values, mutable or not, holding `value`:
    /// its key.
    fn global_new(&mut self, letter: &str, mutable: bool, value: &Raw) -> Result<f64, WasmError> {
        let Some(ty) = value_type(letter) else {
            return unknown("a value type");
        };
        let val = self.val(value, ty)?;
        let mutability = if mutable {
            Mutability::Var
        } else {
            Mutability::Const
        };
        let global = Global::new(&mut self.store, val, mutability);
        match Wasm::keep(&mut self.globals, global) {
            Some(key) => Ok(f64::from(key)),
            None => unknown("a global with a key"),
        }
    }
}

/// A handle's index: a whole number, not negative.
fn index(handle: f64) -> Option<usize> {
    (handle.fract() == 0.0 && handle >= 0.0 && handle < u32::MAX as f64).then_some(handle as usize)
}

/// `f` of the realm's WebAssembly, made if this is its first use. A
/// panic of `wasmi`'s, which a valid module should never cause, is
/// caught here: the call throws, and the realm's WebAssembly is given
/// up, every later call throwing too.
pub(crate) fn with<R>(
    bridge: &Bridge,
    f: impl FnOnce(&mut Wasm) -> Result<R, WasmError>,
) -> Result<R, WasmError> {
    let mut state = bridge.state.borrow_mut();
    if matches!(*state, State::Unmade) {
        *state = State::Live(Box::new(Wasm::new(bridge.budget.clone())));
    }
    let State::Live(wasm) = &mut *state else {
        return Err(WasmError::Internal(GIVEN_UP.to_owned()));
    };
    match catch_unwind(AssertUnwindSafe(|| f(wasm))) {
        Ok(result) => result,
        Err(_) => {
            *state = State::Dead;
            Err(WasmError::Internal(GIVEN_UP.to_owned()))
        }
    }
}

const GIVEN_UP: &str = "WebAssembly failed in this page and is no longer available";

/// The bytes of the memory `key` lent to `f` where they are, for an
/// engine's buffer over them (MirelJS's external store); nothing while
/// the realm's WebAssembly is busy with a native, made not yet, or given
/// up.
#[cfg_attr(not(feature = "mireljs"), allow(dead_code))]
pub(crate) fn lend_memory(bridge: &Bridge, key: u32, f: &mut dyn FnMut(&mut [u8])) {
    let Ok(mut state) = bridge.state.try_borrow_mut() else {
        return;
    };
    if let State::Live(wasm) = &mut *state {
        let _ = wasm.with_memory_bytes(key, |bytes| f(bytes));
    }
}

/// A realm's WebAssembly: made at its first use, given up after a panic.
enum State {
    Unmade,
    Live(Box<Wasm>),
    Dead,
}

/// What a realm's natives share: its WebAssembly and the run's budget.
pub(crate) struct Bridge {
    budget: Rc<dyn RunBudget>,
    state: RefCell<State>,
}

impl Bridge {
    /// A realm's, its WebAssembly made at its first use.
    pub(crate) fn new(budget: Rc<dyn RunBudget>) -> Bridge {
        Bridge {
            budget,
            state: RefCell::new(State::Unmade),
        }
    }
}

/// The bytes `text`, base64 as `toBase64` writes it, encode; `None` for
/// text that is not.
pub(crate) fn from_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    decode_into(text.as_bytes(), &mut out).then_some(out)
}

/// Each base64 letter's value, and 64 for any other byte.
const BASE64: [u8; 256] = {
    let mut table = [64u8; 256];
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut i = 0;
    while i < 64 {
        table[letters[i] as usize] = i as u8;
        i += 1;
    }
    table
};

/// The bytes base64 `text` encodes, into `out` in place of what it held
/// (a memory's mirror is a megabyte and more, read at every call into
/// the store): whether `text` is base64 as `toBase64` writes it.
fn decode_into(text: &[u8], out: &mut Vec<u8>) -> bool {
    out.clear();
    if !text.len().is_multiple_of(4) {
        return false;
    }
    let last = text.len().saturating_sub(4);
    let (body, tail) = text.split_at(last);
    out.resize(body.len() / 4 * 3, 0);
    for (group, bytes) in body
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<3>().0)
    {
        let [a, b, c, d] = group.map(|c| BASE64[usize::from(c)]);
        if (a | b | c | d) & 64 != 0 {
            return false;
        }
        let word = u32::from(a) << 18 | u32::from(b) << 12 | u32::from(c) << 6 | u32::from(d);
        bytes.copy_from_slice(&[(word >> 16) as u8, (word >> 8) as u8, word as u8]);
    }
    if tail.is_empty() {
        return true;
    }
    let pad = tail.iter().rev().take_while(|&&c| c == b'=').count();
    if pad > 2 {
        return false;
    }
    let mut word = 0u32;
    for &c in &tail[..4 - pad] {
        let value = BASE64[usize::from(c)];
        if value & 64 != 0 {
            return false;
        }
        word = word << 6 | u32::from(value);
    }
    word <<= 6 * pad as u32;
    out.extend_from_slice(&[(word >> 16) as u8, (word >> 8) as u8, word as u8][..3 - pad]);
    true
}

/// A module's bytes from the realm, within [`MAX_WASM_MODULE_BYTES`],
/// charged to the run's budget as they are read.
fn module_bytes(budget: &dyn RunBudget, text: &str, method: &str) -> Result<Vec<u8>, WasmError> {
    let bytes = from_base64(text).ok_or_else(|| WasmError::Type("not a module's bytes".into()))?;
    if bytes.len() > MAX_WASM_MODULE_BYTES {
        return Err(WasmError::Range(format!(
            "{method}: the module is larger than {} MiB",
            MAX_WASM_MODULE_BYTES >> 20
        )));
    }
    budget.charge(bytes.len() as u64 / 16);
    Ok(bytes)
}

/// Argument `i`, undefined past the last.
fn arg(args: &[Raw], i: usize) -> &Raw {
    args.get(i).unwrap_or(&Raw::Undefined)
}

/// Argument `i` as a number, NaN for any other value (a handle that
/// names nothing).
fn num(args: &[Raw], i: usize) -> f64 {
    arg(args, i).number().unwrap_or(f64::NAN)
}

/// Argument `i` as a string.
fn text(args: &[Raw], i: usize) -> Result<&str, WasmError> {
    match arg(args, i) {
        Raw::Str(text) => Ok(text),
        _ => unknown("a string"),
    }
}

/// Argument `i` as an array's values.
fn list(args: &[Raw], i: usize) -> Result<&[Raw], WasmError> {
    match arg(args, i) {
        Raw::List(values) => Ok(values),
        _ => unknown("an array"),
    }
}

/// Argument `i` as a boolean, false for any other value.
fn flag(args: &[Raw], i: usize) -> bool {
    matches!(arg(args, i), Raw::Bool(true))
}

/// A native of the table: its answer to the arguments.
pub(crate) type WasmNative = fn(&Bridge, &[Raw]) -> Result<Raw, WasmError>;

/// The natives of the `WebAssembly` classes, by the names the bootstrap
/// calls them by: `wasmValidate(bytes)`, whether bytes are a valid
/// module; `wasmCompile(bytes, method)`, a module's handle, or why it is
/// none, a `CompileError`'s message; `wasmModuleExports(module)`, its
/// exports' names and kinds in turn; `wasmModuleImports(module)`, its
/// imports' modules, names, kinds and types;
/// `wasmModuleCustomSections(module, name)`, the custom sections of
/// that name, as buffers; `wasmInstantiate(module, imports)`,
/// `wasmInstanceExports(instance)`, `wasmFuncInfo(key)`,
/// `wasmCall(key, args, top)`, `wasmResume(id, results)`,
/// `wasmAbandon(id)` and `wasmReset()`, the instances and calls; and of
/// the `Memory`, `Table` and `Global` classes: `wasmMemoryNew(initial,
/// maximum)`, `wasmMemoryGrow(key, delta)`, `wasmSyncOut()`,
/// `wasmTableNew(letter, initial, maximum, init)`, `wasmTableLength`,
/// `wasmTableType`, `wasmTableGet`, `wasmTableSet`, `wasmTableGrow`,
/// `wasmGlobalNew(letter, mutable, value)`, `wasmGlobalType`,
/// `wasmGlobalGet` and `wasmGlobalSet`. A memory's buffer is each
/// engine's (`wasmMemoryBuffer`, `wasmSyncIn`, `wasmDetach`).
pub(crate) const WASM_NATIVES: &[(&str, WasmNative)] = &[
    ("wasmValidate", |bridge, args| {
        let bytes = module_bytes(&*bridge.budget, text(args, 0)?, "WebAssembly.validate()")?;
        with(bridge, |wasm| {
            Ok(Raw::Bool(Module::validate(&wasm.engine, &bytes).is_ok()))
        })
    }),
    ("wasmCompile", |bridge, args| {
        let bytes = module_bytes(&*bridge.budget, text(args, 0)?, text(args, 1)?)?;
        with(bridge, |wasm| match compile(&wasm.engine, &bytes) {
            Ok(compiled) => {
                wasm.modules.push(compiled);
                Ok(Raw::Number((wasm.modules.len() - 1) as f64))
            }
            Err(message) => Ok(Raw::Str(message)),
        })
    }),
    ("wasmModuleExports", |bridge, args| {
        with(bridge, |wasm| {
            let module = wasm.module(num(args, 0))?;
            let mut out = Vec::new();
            for (name, kind) in &module.shape.exports {
                out.extend([Raw::str(name.as_str()), Raw::str(*kind)]);
            }
            Ok(Raw::List(out))
        })
    }),
    ("wasmModuleImports", |bridge, args| {
        with(bridge, |wasm| {
            let module = wasm.module(num(args, 0))?;
            // Each import's type, as the bootstrap reads it: a function's
            // signature, a global's value type and `m` or `c` for mutable
            // or constant.
            let imports = &module.shape.imports;
            let mut types = vec![String::new(); imports.len()];
            let kinds: Vec<&'static str> = imports.iter().map(|i| i.2).collect();
            let places = places(&kinds, &module.module).unwrap_or_default();
            for (import, place) in module.module.imports().zip(places) {
                types[place] = match import.ty() {
                    ExternType::Func(ty) => signature(ty),
                    ExternType::Global(ty) => {
                        let mutable = matches!(ty.mutability(), Mutability::Var);
                        format!(
                            "{}{}",
                            letter(ty.content()),
                            if mutable { 'm' } else { 'c' }
                        )
                    }
                    _ => String::new(),
                };
            }
            let mut out = Vec::new();
            for ((from, name, kind), ty) in imports.iter().zip(types) {
                out.extend([
                    Raw::str(from.as_str()),
                    Raw::str(name.as_str()),
                    Raw::str(*kind),
                    Raw::Str(ty),
                ]);
            }
            Ok(Raw::List(out))
        })
    }),
    ("wasmModuleCustomSections", |bridge, args| {
        let name = match arg(args, 1) {
            Raw::Str(name) => name,
            _ => return unknown("a name"),
        };
        with(bridge, |wasm| {
            let module = wasm.module(num(args, 0))?;
            Ok(Raw::List(
                module
                    .module
                    .custom_sections()
                    .filter(|section| section.name() == name.as_str())
                    .map(|section| Raw::Bytes(section.data().to_vec()))
                    .collect(),
            ))
        })
    }),
    ("wasmInstantiate", |bridge, args| {
        let given = list(args, 1)?;
        with(bridge, |wasm| wasm.instantiate(num(args, 0), given))
    }),
    ("wasmInstanceExports", |bridge, args| {
        with(bridge, |wasm| wasm.exports(num(args, 0)))
    }),
    ("wasmFuncInfo", |bridge, args| {
        let handle = num(args, 0);
        with(bridge, |wasm| {
            let func = wasm.func_of(handle)?;
            let key = handle as u32;
            Ok(Raw::List(vec![
                Raw::Str(signature(&func.ty(&wasm.store))),
                Raw::Str(wasm.name(key).to_string()),
                Raw::Number(
                    wasm.hosts
                        .get(&key)
                        .map_or(-1.0, |&(slot, _)| f64::from(slot)),
                ),
            ]))
        })
    }),
    ("wasmCall", |bridge, args| {
        let given = list(args, 1)?;
        with(bridge, |wasm| wasm.call(num(args, 0), given, flag(args, 2)))
    }),
    ("wasmResume", |bridge, args| {
        let results = list(args, 1)?;
        with(bridge, |wasm| wasm.resume(num(args, 0), results))
    }),
    ("wasmAbandon", |bridge, args| {
        with(bridge, |wasm| {
            wasm.pending
                .truncate(index(num(args, 0)).unwrap_or(usize::MAX));
            wasm.trim();
            Ok(Raw::Undefined)
        })
    }),
    ("wasmReset", |bridge, _| {
        if let State::Live(wasm) = &mut *bridge.state.borrow_mut() {
            wasm.pending.clear();
        }
        Ok(Raw::Undefined)
    }),
    ("wasmMemoryNew", |bridge, args| {
        with(bridge, |wasm| {
            Ok(wasm.memory_new(num(args, 0), num(args, 1)))
        })
    }),
    ("wasmMemoryGrow", |bridge, args| {
        with(bridge, |wasm| wasm.memory_grow(num(args, 0), num(args, 1)))
    }),
    ("wasmSyncOut", |bridge, _| {
        with(bridge, |wasm| Ok(wasm.sync_out()))
    }),
    ("wasmTableNew", |bridge, args| {
        let letter = text(args, 0)?;
        with(bridge, |wasm| {
            wasm.table_new(letter, (num(args, 1), num(args, 2)), arg(args, 3))
        })
    }),
    ("wasmTableLength", |bridge, args| {
        with(bridge, |wasm| {
            let table = Wasm::kept(&wasm.tables, num(args, 0), "a table")?;
            Ok(Raw::Number(table.size(&wasm.store) as f64))
        })
    }),
    ("wasmTableType", |bridge, args| {
        with(bridge, |wasm| {
            let table = Wasm::kept(&wasm.tables, num(args, 0), "a table")?;
            Ok(Raw::Str(
                letter(element(table.ty(&wasm.store).element()).0).to_string(),
            ))
        })
    }),
    ("wasmTableGet", |bridge, args| {
        with(bridge, |wasm| wasm.table_get(num(args, 0), num(args, 1)))
    }),
    ("wasmTableSet", |bridge, args| {
        with(bridge, |wasm| {
            wasm.table_set(num(args, 0), num(args, 1), arg(args, 2))
        })
    }),
    ("wasmTableGrow", |bridge, args| {
        with(bridge, |wasm| {
            wasm.table_grow(num(args, 0), num(args, 1), arg(args, 2))
        })
    }),
    ("wasmGlobalNew", |bridge, args| {
        let letter = text(args, 0)?;
        with(bridge, |wasm| {
            wasm.global_new(letter, flag(args, 1), arg(args, 2))
                .map(Raw::Number)
        })
    }),
    ("wasmGlobalType", |bridge, args| {
        with(bridge, |wasm| {
            let global = Wasm::kept(&wasm.globals, num(args, 0), "a global")?;
            let ty = global.ty(&wasm.store);
            let mutable = matches!(ty.mutability(), Mutability::Var);
            Ok(Raw::Str(format!(
                "{}{}",
                letter(ty.content()),
                if mutable { 'm' } else { 'c' }
            )))
        })
    }),
    ("wasmGlobalGet", |bridge, args| {
        with(bridge, |wasm| {
            let global = Wasm::kept(&wasm.globals, num(args, 0), "a global")?;
            let val = global.get(&wasm.store);
            wasm.raw(&val)
        })
    }),
    ("wasmGlobalSet", |bridge, args| {
        with(bridge, |wasm| {
            let global = Wasm::kept(&wasm.globals, num(args, 0), "a global")?;
            let val = wasm.val(arg(args, 1), global.ty(&wasm.store).content())?;
            global
                .set(&mut wasm.store, val)
                .map(|()| Raw::Undefined)
                .map_err(|_| WasmError::Type("an immutable global".into()))
        })
    }),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn budget() -> Rc<dyn RunBudget> {
        Rc::new(Budget {
            steps: Rc::default(),
            work: Rc::default(),
            exhausted: Rc::default(),
            limit: 1_000,
        })
    }

    /// A run already spent (stopped by its interrupt, its steps short of
    /// the limit) gives a call into the store no fuel: it fails as one
    /// that ran too long.
    #[test]
    fn a_spent_run_gives_a_call_no_fuel() -> Result<(), WasmError> {
        let budget = Rc::new(Budget {
            steps: Rc::default(),
            work: Rc::default(),
            exhausted: Rc::default(),
            limit: 1_000,
        });
        let bridge = Bridge::new(budget.clone());
        let bytes = wat::parse_str(r#"(module (func (export "f") (result i32) i32.const 1))"#)
            .expect("it parses");
        let module = native("wasmCompile")(&bridge, &[Raw::Str(to_base64(&bytes)), Raw::str("c")])?;
        let made = native("wasmInstantiate")(&bridge, &[module, Raw::List(Vec::new())])?;
        let Raw::List(made) = made else {
            panic!("{made:?}")
        };
        let Raw::List(exports) = native("wasmInstanceExports")(&bridge, &[made[1].clone()])? else {
            panic!("no exports")
        };
        let call = || {
            native("wasmCall")(
                &bridge,
                &[exports[2].clone(), Raw::List(Vec::new()), Raw::Bool(true)],
            )
        };
        assert_eq!(call()?, Raw::List(vec![Raw::Number(0.0), Raw::Number(1.0)]));
        budget.exhausted.set(true);
        assert_eq!(RunBudget::left(&*budget), 0);
        assert_eq!(call()?, failed("RangeError", "the script ran too long"));
        Ok(())
    }

    /// A memory lent in place (MirelJS's buffer) reads and writes the
    /// memory's own bytes, has nothing synced in or out, and is reported
    /// grown alone, its buffer to be detached.
    #[test]
    fn a_memory_lent_in_place_is_reported_grown_alone() -> Result<(), WasmError> {
        let mut wasm = Wasm::new(budget());
        let Raw::List(made) = wasm.memory_new(1.0, 4.0) else {
            panic!("no memory")
        };
        let handle = made[1].number().unwrap_or(-1.0);
        assert_eq!(wasm.memory_lent(handle)?, 65_536);
        let key = handle as u32;
        assert_eq!(
            wasm.with_memory_bytes(key, |bytes| {
                bytes[9] = 7;
                bytes.len()
            }),
            Some(65_536)
        );
        assert_eq!(wasm.with_memory_bytes(key + 1, |_| ()), None);
        wasm.sync_in(handle, Some(&[0; 65_536]))?;
        assert_eq!(wasm.synced_in, 0, "nothing synced into a lent memory");
        assert_eq!(wasm.sync_out(), Raw::List(Vec::new()), "nothing out either");
        assert_eq!(wasm.with_memory_bytes(key, |bytes| bytes[9]), Some(7));
        // A module grows it: reported once, by its key alone.
        let memory = wasm.memories[&key];
        memory
            .grow(&mut wasm.store, 1)
            .map_err(|_| WasmError::Range("grow".into()))?;
        let grown = Raw::List(vec![Raw::List(vec![Raw::Number(f64::from(key))])]);
        assert_eq!(wasm.sync_out(), grown);
        assert_eq!(wasm.sync_out(), Raw::List(Vec::new()));
        Ok(())
    }

    /// The native `name` of the table.
    fn native(name: &str) -> WasmNative {
        WASM_NATIVES
            .iter()
            .find(|&&(n, _)| n == name)
            .map(|&(_, f)| f)
            .expect("a native")
    }

    #[test]
    fn a_panic_in_the_engine_gives_up_the_realms_webassembly() {
        let bridge = Bridge::new(budget());
        let made = with(&bridge, |wasm| Ok(wasm.modules.len()));
        assert_eq!(made.ok(), Some(0));
        let panicked = with(&bridge, |_| -> Result<(), WasmError> {
            panic!("a fault of the engine's")
        });
        assert_eq!(panicked, Err(WasmError::Internal(GIVEN_UP.to_owned())));
        assert!(matches!(*bridge.state.borrow(), State::Dead));
        assert!(with(&bridge, |_| Ok(())).is_err());
        // The table's natives with it.
        assert!(native("wasmMemoryNew")(&bridge, &[Raw::Number(1.0)]).is_err());
    }

    #[test]
    fn the_limiter_counts_what_the_store_holds() {
        let mut limiter = Limiter::default();
        assert_eq!(
            limiter.memory_growing(0, MAX_WASM_MEMORY, None).ok(),
            Some(true)
        );
        assert_eq!(limiter.memory_growing(0, 1, None).ok(), Some(false));
        let failed = wasmi::errors::MemoryError::OutOfBoundsGrowth;
        limiter
            .memory_grow_failed(&failed)
            .expect("it is given back");
        assert_eq!(limiter.table_growing(0, 1000, None).ok(), Some(true));
        assert_eq!(limiter.taken, 8000);
        let past = MAX_WASM_TABLE_ELEMENTS + 1;
        assert_eq!(limiter.table_growing(0, past, None).ok(), Some(false));
    }

    /// The realm's stack ends a page's nesting long before the bound
    /// (M29 step 4), which holds all the same.
    #[test]
    fn calls_nest_no_deeper_than_the_bound() -> Result<(), WasmError> {
        let mut wasm = Wasm::new(budget());
        let text = r#"(module (import "env" "f" (func $f)) (func (export "g") call $f))"#;
        let bytes = wat::parse_str(text).expect("it parses");
        let compiled = compile(&wasm.engine, &bytes).expect("it compiles");
        wasm.modules.push(compiled);
        let given = [Raw::str("h"), Raw::Number(0.0)];
        let made = wasm.instantiate(0.0, &given)?;
        let Raw::List(made) = made else {
            panic!("{made:?}")
        };
        let Raw::List(exports) = wasm.exports(made[1].number().unwrap_or(-1.0))? else {
            panic!("no exports")
        };
        let g = exports[2].number().unwrap_or(-1.0);
        let first = |answer: &Raw| match answer {
            Raw::List(values) => values.first().and_then(Raw::number),
            _ => None,
        };
        for depth in 0..MAX_WASM_NESTING {
            let stopped = wasm.call(g, &[], depth == 0)?;
            assert_eq!(first(&stopped), Some(1.0), "{depth}");
        }
        let refused = wasm.call(g, &[], false)?;
        assert_eq!(
            refused,
            failed("RangeError", "Maximum call stack size exceeded")
        );
        // The outermost call resumed: those above it are dropped.
        let done = wasm.resume(0.0, &[])?;
        assert_eq!(first(&done), Some(0.0));
        assert!(wasm.pending.is_empty());
        // A call with none under way drops what an error left.
        wasm.call(g, &[], true)?;
        wasm.call(g, &[], false)?;
        wasm.call(g, &[], true)?;
        assert_eq!(wasm.pending.len(), 1);
        Ok(())
    }

    /// A module's `f64` results come back as doubles, `-0` kept.
    #[test]
    fn floats_stay_doubles() -> Result<(), WasmError> {
        let bridge = Bridge::new(budget());
        let text = r#"(module (func (export "z") (result f64) f64.const -0)
                      (func (export "i") (result i32) i32.const 7))"#;
        let bytes = wat::parse_str(text).expect("it parses");
        let base64 = to_base64(&bytes);
        let module = native("wasmCompile")(&bridge, &[Raw::Str(base64), Raw::str("compile")])?;
        let made = native("wasmInstantiate")(&bridge, &[module, Raw::List(Vec::new())])?;
        let Raw::List(made) = made else {
            panic!("{made:?}")
        };
        let Raw::List(exports) = native("wasmInstanceExports")(&bridge, &[made[1].clone()])? else {
            panic!("no exports")
        };
        let call = |key: &Raw| {
            native("wasmCall")(
                &bridge,
                &[key.clone(), Raw::List(Vec::new()), Raw::Bool(true)],
            )
        };
        assert_eq!(
            call(&exports[2])?,
            Raw::List(vec![Raw::Number(0.0), Raw::Float(-0.0)])
        );
        assert_eq!(
            call(&exports[5])?,
            Raw::List(vec![Raw::Number(0.0), Raw::Number(7.0)])
        );
        // `-0` is not `0` as the core hands it over.
        let Raw::List(z) = call(&exports[2])? else {
            panic!("no answer")
        };
        assert!(matches!(z[1], Raw::Float(f) if f.is_sign_negative()));
        Ok(())
    }
}
