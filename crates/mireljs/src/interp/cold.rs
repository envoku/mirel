//! Rare bytecode instructions, separated from the hot dispatch loop.
use super::*;

impl Agent {
    /// The instructions run_frames' loop does not run itself (J4.9): rare
    /// ones, so that the loop's own code stays small. An error comes
    /// back with the top frame's place set as the loop would set it.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cold_op(
        &mut self,
        op: Op,
        r: &mut Reader<'_>,
        base: u32,
        u: u32,
        fi: u32,
        start: usize,
        strict: bool,
        unit: &CompiledUnit,
    ) -> Res<Flow> {
        macro_rules! cfail {
            ($e:expr) => {{
                return Err($e);
            }};
        }
        macro_rules! ctri {
            ($e:expr, $start:expr) => {
                match $e {
                    Ok(v) => v,
                    Err(e) => {
                        if let Some(top) = self.vm.frames.last_mut() {
                            top.pc = $start as u32;
                        }
                        cfail!(e)
                    }
                }
            };
        }
        let _ = (strict, unit, start);
        match op {
            Op::LdaNewTarget => self.vm.acc = self.top().new_target,
            Op::LdaClosure => self.vm.acc = self.top().closure,
            Op::LdaGlobalThis => self.vm.acc = self.realm().global,
            Op::ThrowConstAssign => {
                let _ = r.u();
                ctri!(
                    Err::<(), Abrupt>(
                        self.throw_error(ErrorType::TypeError, messages::CONST_ASSIGNMENT)
                    ),
                    start
                );
            }
            Op::ThrowInvalidLhs => {
                ctri!(
                    Err::<(), Abrupt>(
                        self.throw_error(ErrorType::ReferenceError, messages::INVALID_ASSIGNMENT)
                    ),
                    start
                );
            }
            Op::LdaImport => {
                let (d, s, k) = (r.u(), r.u(), r.u());
                let env = self.env_at(self.top().context, d);
                let held = self.slot(env, s);
                let name = self.name_text(u, fi, k);
                self.vm.acc = ctri!(self.import_value(held, &name), start);
            }
            Op::InitGlobalLexical => {
                let k = r.u();
                let key = self.key_constant(u, fi, k);
                let v = self.vm.acc;
                if let Some(realm) = self.realm_mut()
                    && let Some(b) = realm.lexical.get_mut(&key)
                {
                    b.value = v;
                }
            }
            Op::LdaDynamic | Op::LdaDynamicTypeof => {
                let k = r.u();
                let key = self.key_constant(u, fi, k);
                let context = self.top().context;
                self.vm.acc = ctri!(
                    self.dynamic_get(context, key, op == Op::LdaDynamicTypeof),
                    start
                );
            }
            Op::StaDynamic => {
                let k = r.u();
                let key = self.key_constant(u, fi, k);
                let context = self.top().context;
                let v = self.vm.acc;
                ctri!(self.dynamic_set(context, key, v, strict), start);
                // A setter run by the store leaves its own result
                // here: an assignment's value is what it stored.
                self.vm.acc = v;
            }
            Op::StaDynamicPast => {
                let (k, out) = (r.u(), r.u());
                let key = self.key_constant(u, fi, k);
                let mut context = self.top().context;
                for _ in 0..out {
                    context = match context.as_reference() {
                        Some((RefKind::Internal, e)) => match self.heap.internals.get(e) {
                            Some(InternalCell::Env(env)) => env.parent,
                            _ => Value::UNDEFINED,
                        },
                        _ => Value::UNDEFINED,
                    };
                }
                let v = self.vm.acc;
                ctri!(self.dynamic_set(context, key, v, strict), start);
                // A setter run by the store leaves its own result
                // here: an assignment's value is what it stored.
                self.vm.acc = v;
            }
            Op::DeleteName => {
                let k = r.u();
                let key = self.key_constant(u, fi, k);
                let context = self.top().context;
                self.vm.acc = Value::bool(ctri!(self.dynamic_delete(context, key), start));
            }
            Op::LdaDynamicCallee => {
                let (k, x) = (r.u(), r.u());
                let key = self.key_constant(u, fi, k);
                let context = self.top().context;
                let (f, this) = ctri!(self.dynamic_callee(context, key), start);
                self.set_reg(base, x, this);
                self.vm.acc = f;
            }
            Op::StoreContext => {
                let x = r.u();
                let env = self.top().context;
                self.set_reg(base, x, env);
            }
            Op::CreateFunctionContext => {
                let scope = r.u();
                let outer = self.top().context;
                let env = ctri!(self.new_env(u, scope, outer), start);
                // A sloppy eval's own scope is not its variable
                // environment: that stays its caller's.
                let sloppy_eval = fi == 0 && unit.eval && !strict;
                if let Some(top) = self.vm.frames.last_mut() {
                    top.context = env;
                    if !sloppy_eval {
                        top.fn_context = env;
                    }
                }
            }
            Op::CopyContext => {
                let current = self.top().context;
                let copy = match current
                    .as_reference()
                    .and_then(|(_, i)| self.heap.internals.get(i))
                {
                    Some(InternalCell::Env(e)) => Some(e.clone()),
                    _ => None,
                };
                if let Some(e) = copy {
                    let env = ctri!(self.alloc_internal(InternalCell::Env(e)), start);
                    if let Some(top) = self.vm.frames.last_mut() {
                        top.context = env;
                    }
                }
            }
            Op::PushWithContext => {
                let x = r.u();
                let object = self.vm.acc;
                if object.is_nullish() {
                    ctri!(
                        Err::<(), Abrupt>(
                            self.throw_error(ErrorType::TypeError, messages::NULLISH_TO_OBJECT)
                        ),
                        start
                    );
                }
                let outer = self.top().context;
                self.set_reg(base, x, outer);
                let env = ctri!(
                    self.alloc_internal(InternalCell::Env(Env {
                        parent: outer,
                        slots: Vec::new(),
                        scope: None,
                        object,
                        vars: Value::UNDEFINED,
                    })),
                    start
                );
                if let Some(top) = self.vm.frames.last_mut() {
                    top.context = env;
                }
            }
            Op::CreateArguments => {
                let mapped = r.u() != 0;
                let frame = *self.top();
                self.vm.acc = ctri!(self.make_arguments(&frame, mapped), start);
            }
            Op::CreateRestParameter => {
                let from = r.u();
                let frame = *self.top();
                let argc = (frame.base - frame.args) as usize;
                let from = from.min(argc);
                self.vm.acc = ctri!(
                    self.make_array_from_stack(frame.args as usize + from, argc - from),
                    start
                );
            }
            Op::CreateRegExp => {
                let (b, f) = (r.u(), r.u());
                self.vm.acc = ctri!(self.create_regexp(u, fi, b, f), start);
            }
            Op::DefineGetter | Op::DefineSetter => {
                let (o, k) = (r.u(), r.u());
                let target = self.reg(base, o);
                let kv = self.reg(base, k);
                let key = ctri!(self.property_key(kv), start);
                let f = self.vm.acc;
                if let Some(t) = target.as_object() {
                    let desc = if op == Op::DefineGetter {
                        Descriptor {
                            get: Some(f),
                            enumerable: Some(true),
                            configurable: Some(true),
                            ..Descriptor::default()
                        }
                    } else {
                        Descriptor {
                            set: Some(f),
                            enumerable: Some(true),
                            configurable: Some(true),
                            ..Descriptor::default()
                        }
                    };
                    self.heap.define_own_property(t, key, desc);
                }
            }
            Op::SetProtoLiteral => {
                let o = r.u();
                let proto = self.vm.acc;
                if (proto.as_object().is_some() || proto.is_null())
                    && let Some(t) = self.reg(base, o).as_object()
                {
                    self.heap.set_prototype_of(t, proto);
                }
            }
            Op::CopyDataProperties => {
                let o = r.u();
                let target = self.reg(base, o);
                let source = self.vm.acc;
                ctri!(self.copy_data_properties(target, source), start);
            }
            Op::SetFunctionName => {
                let (k, prefix) = (r.u(), r.u());
                let kv = self.reg(base, k);
                let f = self.vm.acc;
                ctri!(self.set_function_name(f, kv, prefix), start);
            }
            Op::ToPropertyKey => {
                let v = self.vm.acc;
                self.vm.acc = ctri!(self.property_key_value(v), start);
            }
            Op::DeleteProperty => {
                let o = r.u();
                let target = self.reg(base, o);
                let k = self.vm.acc;
                self.vm.acc = ctri!(self.delete_property(target, k, strict), start);
            }
            Op::ToString => {
                let v = self.vm.acc;
                self.vm.acc = ctri!(self.string_value(v), start);
            }
            Op::TestIn => {
                let x = r.u();
                let key = self.reg(base, x);
                let object = self.vm.acc;
                self.vm.acc = Value::bool(ctri!(self.has_in(key, object), start));
            }
            Op::TestInstanceof => {
                let x = r.u();
                let value = self.reg(base, x);
                let target = self.vm.acc;
                self.vm.acc = Value::bool(ctri!(self.instance_of(value, target), start));
            }
            Op::Throw => {
                self.vm.exception = self.vm.acc;
                // A `throw` is its exception's place, a rethrow's its own.
                self.thrown.0 = Value::HOLE;
                if let Some(top) = self.vm.frames.last_mut() {
                    top.pc = start as u32;
                }
                cfail!(Abrupt::Throw)
            }
            Op::Debugger => {}
            Op::ForInEnumerate => {
                let v = self.vm.acc;
                self.vm.acc = ctri!(self.for_in_start(v), start);
            }
            Op::CreateClass
            | Op::SetHomeObject
            | Op::DefineMethod
            | Op::LdaHomeObject
            | Op::GetSuperBase
            | Op::GetSuper
            | Op::SetSuper
            | Op::CheckSuperOnce
            | Op::CreatePrivateName
            | Op::DefinePrivateMethod
            | Op::AddClassField
            | Op::GetClassField
            | Op::AddPrivateBrand
            | Op::DefineFieldKey
            | Op::GetPrivate
            | Op::SetPrivate
            | Op::HasPrivate
            | Op::ThrowSuperDelete => {
                ctri!(self.class_op(op, r, base, u, fi), start);
            }
            Op::ReturnDerived => {
                // [[Construct]]'s check, past the body (section
                // 10.2.2): no handler of the constructor's own
                // catches what it throws.
                if let Err(e) = self.class_op(op, r, base, u, fi) {
                    if let Some(top) = self.vm.frames.last_mut() {
                        top.pc = u32::MAX;
                    }
                    cfail!(e)
                }
            }
            Op::SuperCall | Op::SuperCallSpread | Op::SuperCallForward => {
                let (fr, ntr) = (r.u(), r.u());
                let args = match op {
                    Op::SuperCall => {
                        let (first, n) = (r.u(), r.u());
                        self.push_registers(base, first, n)
                    }
                    Op::SuperCallSpread => {
                        let a = r.u();
                        let array = self.reg(base, a);
                        ctri!(self.push_array_elements(array), start)
                    }
                    _ => self.push_own_arguments(),
                };
                let (f, nt) = (self.reg(base, fr), self.reg(base, ntr));
                let at = (start as u32, r.pc as u32);
                match ctri!(self.super_call(f, nt, args, at.0, at.1), start) {
                    class::SuperCall::Value(v) => self.vm.acc = v,
                    class::SuperCall::Frame => return Ok(Flow::Frames),
                }
            }
            Op::AsyncStart => {
                ctri!(self.async_start(), start);
            }
            Op::Await => {
                let m = r.u();
                let (v, frame) = ctri!(self.async_await(r.pc as u32, m), start);
                self.vm.acc = v;
                if frame.entry {
                    return Ok(Flow::Return(v));
                }
                return Ok(Flow::Frames);
            }
            Op::IteratorResult => {
                let d = r.u();
                let off = r.j();
                if ctri!(self.op_iterator_result(base, d), start) {
                    r.pc = target(start, off);
                }
            }
            Op::IteratorReturnCall => {
                let (it, d, quiet) = (r.u(), r.u(), r.u());
                let off = r.j();
                if !ctri!(self.op_iterator_return_call(base, it, d, quiet == 1), start) {
                    r.pc = target(start, off);
                }
            }
            Op::CheckIterResult => {
                ctri!(self.check_iter_result(), start);
            }
            Op::DisposeNew => {
                let kind = crate::object::ObjectKind::DisposeCapability;
                let cap = ctri!(self.new_dispose_capability(Value::NULL, kind), start);
                self.vm.acc = cap;
            }
            Op::DisposeAdd => {
                let (c, hint) = (r.u(), r.u());
                let (cap, v) = (self.reg(base, c), self.vm.acc);
                ctri!(self.add_disposable(cap, v, hint == 1), start);
            }
            Op::DisposeThrow => {
                let c = r.u();
                let (cap, e) = (self.reg(base, c), self.vm.acc);
                ctri!(self.dispose_throw(cap, e), start);
            }
            Op::DisposeStep => {
                let (c, w) = (r.u(), r.u());
                let off = r.j();
                let cap = self.reg(base, c);
                match ctri!(self.dispose_step(cap), start) {
                    crate::builtins::Step::Done => r.pc = target(start, off),
                    crate::builtins::Step::Next => self.vm.acc = Value::FALSE,
                    crate::builtins::Step::Await(v) => {
                        self.set_reg(base, w, v);
                        self.vm.acc = Value::TRUE;
                    }
                }
            }
            Op::DisposeEnd => {
                let c = r.u();
                let cap = self.reg(base, c);
                ctri!(self.dispose_end(cap), start);
            }
            Op::AsyncDelegateMethod => {
                let (it, nx, m, o) = (r.u(), r.u(), r.u(), r.u());
                ctri!(self.op_async_delegate_method(base, it, nx, m, o), start);
            }
            Op::AsyncDelegateResult => {
                let (m, o) = (r.u(), r.u());
                ctri!(self.op_async_delegate_result(base, m, o), start);
            }
            Op::ThrowNoThrowMethod => {
                let e = self.throw_error(ErrorType::TypeError, messages::DELEGATE_NO_THROW);
                ctri!(Err::<(), Abrupt>(e), start);
            }
            Op::GetTemplateObject => {
                let k = r.u();
                self.vm.acc = ctri!(self.template_object(u, fi, k), start);
            }
            Op::ImportCall => {
                let (s, o) = (r.u(), r.u());
                let (s, o) = (self.reg(base, s), self.reg(base, o));
                self.vm.acc = ctri!(self.import_call(u, s, o), start);
            }
            Op::ImportMeta => {
                self.vm.acc = ctri!(self.import_meta(u), start);
            }
            Op::AsyncYield => {
                let m = r.u();
                match ctri!(self.async_gen_yield(r.pc as u32, m), start) {
                    None => {}
                    Some((v, frame)) => {
                        self.vm.acc = v;
                        if frame.entry {
                            return Ok(Flow::Return(v));
                        }
                        return Ok(Flow::Frames);
                    }
                }
            }
            Op::GeneratorStart => {
                let (g, frame) = ctri!(self.generator_start(r.pc as u32), start);
                self.vm.acc = g;
                if frame.entry {
                    return Ok(Flow::Return(g));
                }
                return Ok(Flow::Frames);
            }
            Op::Yield | Op::YieldDelegate => {
                let m = r.u();
                let delegate = op == Op::YieldDelegate;
                let (v, frame) = ctri!(self.generator_yield(r.pc as u32, m, delegate), start);
                self.vm.acc = v;
                if frame.entry {
                    return Ok(Flow::Return(v));
                }
                return Ok(Flow::Frames);
            }
            Op::ResumeYield => {
                let m = r.u();
                let off = r.j();
                let how = self.reg(base, m);
                if how == Value::int(generator::Resume::Throw as i32) {
                    self.vm.exception = self.vm.acc;
                    ctri!(Err::<(), Abrupt>(Abrupt::Throw), start);
                } else if how == Value::int(generator::Resume::Return as i32) {
                    r.pc = target(start, off);
                }
            }
            Op::DelegateStep => {
                let (it, nx, m, out) = (r.u(), r.u(), r.u(), r.u());
                let how = self.reg(base, m).as_number().unwrap_or(0.0) as i64;
                let (s, resume) = (start as u32, r.pc as u32);
                match ctri!(self.delegate_step(base, it, nx, how, out, s, resume), start) {
                    generator::DelegateCall::Value(v) => self.vm.acc = v,
                    generator::DelegateCall::Frame => return Ok(Flow::Frames),
                }
            }
            Op::DelegateCheck => {
                let (m, out) = (r.u(), r.u());
                let how = self.reg(base, m).as_number().unwrap_or(0.0) as i64;
                ctri!(self.delegate_check(base, how, out), start);
            }
            Op::GetIterator => {
                let (it, nx, plain) = (r.u(), r.u(), r.u());
                ctri!(
                    self.op_get_iterator(base, it, nx, plain, u, fi, start as u32),
                    start
                );
            }
            Op::IteratorNext => {
                let (it, nx, d) = (r.u(), r.u(), r.u());
                let off = r.j();
                if !ctri!(self.op_iterator_next(base, it, nx, d), start) {
                    r.pc = target(start, off);
                }
            }
            Op::IteratorClose | Op::IteratorCloseQuiet => {
                let (it, d) = (r.u(), r.u());
                let quiet = op == Op::IteratorCloseQuiet;
                ctri!(self.op_iterator_close(base, it, d, quiet), start);
            }
            Op::ArrayPushHole => {
                let o = r.u();
                let a = self.reg(base, o);
                ctri!(self.array_push_hole(a), start);
            }
            Op::SpreadInto => {
                let (o, call) = (r.u(), r.u());
                ctri!(
                    self.op_spread_into(base, o, call == 1, u, fi, start as u32),
                    start
                );
            }
            Op::RequireObjectCoercible => {
                let (n, plain) = (r.u(), r.u());
                if self.vm.acc.is_nullish() {
                    let e = self.destructure_error(n, plain == 1, u, fi, start as u32);
                    ctri!(Err::<(), Abrupt>(e), start);
                }
            }
            Op::CopyRest => {
                let k = r.u();
                let (source, keys) = (self.vm.acc, self.reg(base, k));
                self.vm.acc = ctri!(self.copy_rest(source, keys), start);
            }
            Op::CallSpread | Op::NewSpread => {
                let callee = r.u();
                let recv = (op == Op::CallSpread).then(|| r.u());
                let array = r.u();
                let flags = if op == Op::CallSpread { r.u() } else { 0 };
                let at = (u, fi, start as u32, r.pc as u32);
                match ctri!(
                    self.op_call_spread(op, base, callee, recv, array, flags, at),
                    start
                ) {
                    SpreadCall::Value(v) => self.vm.acc = v,
                    SpreadCall::Frame => return Ok(Flow::Frames),
                }
            }
            Op::ForInNext => {
                let x = r.u();
                let it = self.reg(base, x);
                self.vm.acc = ctri!(self.for_in_next(it), start);
            }
            _ => {}
        }
        Ok(Flow::Next)
    }
}
