//! WebAssembly on QuickJS-ng (M29): the engine-neutral natives of
//! `crate::wasm` (J5.6b), their [`Raw`] values made of QuickJS-ng's, and
//! the memories' buffers, which are QuickJS-ng's own: a copy of each
//! memory, its mirror, as `rquickjs` lends no buffer's bytes safely.
//! What scripts wrote in a buffer goes into its memory when a call enters
//! the store, read in place in the one `unsafe` block of this module
//! ([`sync_in`]); what modules wrote comes out by `wasmSyncOut`.

use std::rc::Rc;

use rquickjs::function::Rest;
use rquickjs::{Array, ArrayBuffer, Ctx, Exception, Function, Object, Value};

use super::dom::Budget;
use crate::wasm::{Bridge, MAX_WASM_MODULE_BYTES, Raw, WASM_NATIVES, Wasm, WasmError, with};

/// `value` as the core reads a native's argument: an array's values one
/// level down (an array in an array is undefined), a BigInt of more than
/// 64 bits undefined too.
fn to_raw(value: &Value<'_>, nested: bool) -> rquickjs::Result<Raw> {
    if let Some(n) = value.as_number() {
        return Ok(Raw::Number(n));
    }
    if let Some(text) = value.as_string() {
        return Ok(Raw::Str(text.to_string()?));
    }
    if value.is_null() {
        return Ok(Raw::Null);
    }
    if let Some(flag) = value.as_bool() {
        return Ok(Raw::Bool(flag));
    }
    if let Some(n) = value.as_big_int() {
        return Ok(n.clone().to_i64().map_or(Raw::Undefined, Raw::BigInt));
    }
    if !nested && let Some(array) = value.as_array() {
        let mut values = Vec::with_capacity(array.len());
        for item in array.iter::<Value<'_>>() {
            values.push(to_raw(&item?, true)?);
        }
        return Ok(Raw::List(values));
    }
    Ok(Raw::Undefined)
}

/// The core's answer as a script's value.
fn from_raw<'js>(ctx: &Ctx<'js>, raw: Raw) -> rquickjs::Result<Value<'js>> {
    Ok(match raw {
        Raw::Undefined => Value::new_undefined(ctx.clone()),
        Raw::Null => Value::new_null(ctx.clone()),
        Raw::Bool(flag) => Value::new_bool(ctx.clone(), flag),
        Raw::Number(n) => Value::new_number(ctx.clone(), n),
        Raw::Float(n) => Value::new_float(ctx.clone(), n),
        Raw::BigInt(n) => Value::new_big_int(ctx.clone(), n)?,
        Raw::Str(text) => rquickjs::String::from_str(ctx.clone(), &text)?.into_value(),
        Raw::List(values) => {
            let array = Array::new(ctx.clone())?;
            for (i, value) in values.into_iter().enumerate() {
                array.set(i, from_raw(ctx, value)?)?;
            }
            array.into_value()
        }
        Raw::Bytes(bytes) => ArrayBuffer::new(ctx.clone(), bytes)?.into_value(),
    })
}

/// What a native throws for the core's refusal.
fn thrown(ctx: &Ctx<'_>, error: WasmError) -> rquickjs::Error {
    match error {
        WasmError::Type(message) => Exception::throw_type(ctx, &message),
        WasmError::Range(message) => Exception::throw_range(ctx, &message),
        WasmError::Internal(message) => Exception::throw_internal(ctx, &message),
    }
}

/// What a script wrote in a memory's buffer, into the memory, the
/// buffer's bytes read where they are ([`Wasm::sync_in`] compares them
/// with the mirror and copies the runs that differ).
#[allow(unsafe_code)]
fn sync_in(wasm: &mut Wasm, handle: f64, buffer: &ArrayBuffer<'_>) -> Result<(), WasmError> {
    // SAFETY: the slice is the buffer's bytes, which QuickJS-ng owns,
    // valid while no JavaScript runs and nothing reaches QuickJS (a
    // script could write the buffer, detach it or reallocate it; a
    // collection could free it). Between taking it and its end, in
    // `Wasm::sync_in`, nothing does: no value is made or freed, no
    // rquickjs function is called, and the store is only copied into
    // (its memory's bytes; no limiter, no growth, nothing that calls
    // back). The buffer is borrowed for the call, and kept alive by the
    // caller's argument.
    let bytes = unsafe { buffer.as_bytes() };
    wasm.sync_in(handle, bytes)
}

/// The natives of the `WebAssembly` classes: the core's table
/// (`crate::wasm::WASM_NATIVES`), `wasmModuleLimit`, and the memories'
/// buffers: `wasmMemoryBuffer(key)`, a new buffer of a memory, its
/// mirror; `wasmSyncIn(key, buffer)`, what scripts wrote in it into the
/// memory; `wasmDetach(buffer)`.
pub(super) fn install<'js>(
    ctx: &Ctx<'js>,
    natives: &Object<'js>,
    budget: &Budget,
) -> rquickjs::Result<()> {
    let bridge = Rc::new(Bridge::new(Rc::new(budget.clone())));
    natives.set("wasmModuleLimit", MAX_WASM_MODULE_BYTES as f64)?;
    for &(name, native) in WASM_NATIVES {
        let bridge = bridge.clone();
        let function = Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
                let mut raw = Vec::with_capacity(args.0.len());
                for value in &args.0 {
                    raw.push(to_raw(value, false)?);
                }
                match native(&bridge, &raw) {
                    Ok(answer) => from_raw(&ctx, answer),
                    Err(error) => Err(thrown(&ctx, error)),
                }
            },
        )?;
        natives.set(name, function)?;
    }
    let shared = bridge.clone();
    natives.set(
        "wasmMemoryBuffer",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, handle: f64| -> rquickjs::Result<ArrayBuffer<'js>> {
                let bytes = with(&shared, |wasm| wasm.memory_mirror(handle))
                    .map_err(|error| thrown(&ctx, error))?;
                ArrayBuffer::new(ctx.clone(), bytes)
            },
        )?,
    )?;
    let shared = bridge;
    natives.set(
        "wasmSyncIn",
        Function::new(
            ctx.clone(),
            move |ctx: Ctx<'js>, handle: f64, buffer: ArrayBuffer<'js>| -> rquickjs::Result<()> {
                with(&shared, |wasm| sync_in(wasm, handle, &buffer))
                    .map_err(|error| thrown(&ctx, error))
            },
        )?,
    )?;
    natives.set(
        "wasmDetach",
        Function::new(ctx.clone(), |buffer: Value<'js>| {
            if let Some(mut buffer) = ArrayBuffer::from_value(buffer) {
                buffer.detach();
            }
        })?,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget() -> Budget {
        Budget {
            steps: Rc::default(),
            work: Rc::default(),
            exhausted: Rc::default(),
            limit: 1_000,
        }
    }

    /// What scripts wrote in a memory's buffer goes in by the runs that
    /// differ, not the whole memory: a run of calls each writing a byte
    /// copies a run each, and one writing nothing copies none.
    #[test]
    fn a_buffer_goes_into_its_memory_by_the_runs_written() -> rquickjs::Result<()> {
        let runtime = rquickjs::Runtime::new().expect("a runtime");
        let context = rquickjs::Context::full(&runtime).expect("a context");
        context.with(|ctx| {
            let bridge = Bridge::new(Rc::new(budget()));
            let fail = |error: WasmError| thrown(&ctx, error);
            // Four pages: 64 runs.
            let new = WASM_NATIVES
                .iter()
                .find(|&&(name, _)| name == "wasmMemoryNew")
                .map(|&(_, f)| f)
                .expect("a native");
            let made = new(&bridge, &[Raw::Number(4.0), Raw::Number(-1.0)]).map_err(fail)?;
            let Raw::List(made) = made else {
                panic!("{made:?}")
            };
            let handle = made[1].number().unwrap_or(-1.0);
            let bytes = with(&bridge, |wasm| wasm.memory_mirror(handle)).map_err(fail)?;
            let buffer = ArrayBuffer::new(ctx.clone(), bytes)?;
            ctx.globals().set("buffer", buffer.clone())?;
            let write = |ctx: &Ctx<'_>, at: u32, value: u8| -> rquickjs::Result<()> {
                ctx.eval::<(), _>(format!("new Uint8Array(buffer)[{at}] = {value};"))
            };
            let sync = |buffer: &ArrayBuffer<'_>| {
                with(&bridge, |wasm| {
                    sync_in(wasm, handle, buffer)?;
                    Ok(wasm.synced_in())
                })
                .map_err(fail)
            };
            assert_eq!(sync(&buffer)?, 0, "nothing written");
            write(&ctx, 5000, 7)?;
            write(&ctx, 5001, 8)?;
            write(&ctx, 200_000, 9)?;
            assert_eq!(sync(&buffer)?, 2, "two runs written");
            let byte = |at: usize| {
                with(&bridge, |wasm| {
                    Ok(wasm
                        .with_memory_bytes(handle as u32, |bytes| bytes[at])
                        .unwrap_or_default())
                })
                .map_err(fail)
            };
            assert_eq!((byte(5000)?, byte(5001)?, byte(200_000)?), (7, 8, 9));
            for call in 0..10u8 {
                write(&ctx, 70_000, call + 1)?;
                sync(&buffer)?;
            }
            assert_eq!(sync(&buffer)?, 12, "a run a call, none for nothing written");
            assert_eq!(byte(70_000)?, 10);
            Ok(())
        })
    }
}
