//! Inline-cache queries and writes, using the object storage primitives.
use super::*;

impl Heap {
    /// Whether an object's own lookup of the named `key` is its shape's
    /// or entries' alone: not an exotic object's, an array's or a
    /// `String` wrapper's `length`, or a typed array's numeric key.
    fn plain_for(&self, cell: &ObjectCell, key: PropertyKey) -> bool {
        match cell.kind {
            ObjectKind::Proxy | ObjectKind::ModuleNamespace => false,
            ObjectKind::Array | ObjectKind::String => key != self.length_key,
            ObjectKind::TypedArray => self.numeric_key(key).is_none(),
            _ => true,
        }
    }

    /// How an inline cache may keep `[[Get]]` of the named `key` on
    /// object `o` (J6b): an own data property by the object's shape and
    /// slot; one found on a prototype by its shape, its prototype, the
    /// holder and the place there, the objects past `o` up to the holder
    /// watched from now on. None for an index, an object in dictionary
    /// mode, an own accessor, an exotic lookup along the way, or a key
    /// found nowhere.
    pub(crate) fn cacheable(&mut self, o: u32, key: PropertyKey) -> Option<Cached> {
        if let PropertyKey::Index(_) = key {
            return None;
        }
        let cell = self.objects.get(o)?;
        let shape = cell.shape()?;
        if !self.plain_for(cell, key) {
            return None;
        }
        if let Some(at) = cell.find(&self.shapes, key) {
            return match at {
                Named::Slot(slot, flags) if flags & ACCESSOR == 0 => Some(Cached::Own {
                    shape,
                    slot: u32::try_from(slot).ok()?,
                }),
                _ => None,
            };
        }
        let proto = cell.proto().as_object()?;
        let mut on = proto;
        let (holder, at) = loop {
            let c = self.objects.get(on)?;
            if !self.plain_for(c, key) {
                return None;
            }
            if let Some(found) = c.find(&self.shapes, key) {
                let (i, flags, entry) = match found {
                    Named::Slot(i, flags) => (i, flags, 0),
                    Named::Entry(i, flags) => (i, flags, AT_ENTRY),
                };
                let i = u32::try_from(i).ok().filter(|&i| i <= AT_INDEX)?;
                let getter = if flags & ACCESSOR != 0 { AT_GETTER } else { 0 };
                break (on, i | entry | getter);
            }
            on = c.proto().as_object()?;
        };
        if self.shapes.epoch() == u32::MAX {
            return None;
        }
        let mut w = proto;
        loop {
            let c = self.objects.get_mut(w)?;
            c.watched = true;
            if w == holder {
                break;
            }
            w = c.proto().as_object()?;
        }
        Some(Cached::Proto {
            shape,
            proto,
            holder,
            at,
        })
    }

    /// An own data property an inline cache kept: object `o`'s `slot`,
    /// if it is of `shape`.
    #[inline]
    pub(crate) fn cached_own(&self, o: u32, shape: u32, slot: u32) -> Option<Value> {
        let cell = self.objects.get(o)?;
        (cell.shape == shape).then(|| cell.slot(slot as usize))
    }

    /// A prototype's property an inline cache kept, if object `o` is of
    /// `shape` with prototype `proto` (the caller checks the epoch): the
    /// value at `at` in `holder`, or its getter.
    #[inline]
    pub(crate) fn cached_proto(
        &self,
        o: u32,
        shape: u32,
        proto: u32,
        holder: u32,
        at: u32,
    ) -> Option<Got> {
        let cell = self.objects.get(o)?;
        if cell.shape != shape || cell.proto != Value::reference(RefKind::Object, proto) {
            return None;
        }
        let h = self.objects.get(holder)?;
        let i = (at & AT_INDEX) as usize;
        let value = if at & AT_ENTRY != 0 {
            h.dict().get(i)?.value
        } else {
            h.slot(i)
        };
        Some(if at & AT_GETTER != 0 {
            Got::Getter(h.accessor(value).get)
        } else {
            Got::Value(value)
        })
    }

    /// How an inline cache may keep `[[Set]]` of the named `key` on
    /// object `o`, `o` the receiver, asked before the set (J6b2): an own
    /// writable data property by the object's shape and slot; else, where
    /// the prototypes hold no setter and no read-only `key` and nothing
    /// exotic, the property added: the shape it is added to, the
    /// transition's shape and slot, and the prototype, the prototypes
    /// looked through watched from now on. None for anything else: an
    /// index, dictionary mode, an object not extensible or watched (its
    /// key gained must bump the epoch), or one at the shaped limit.
    pub(crate) fn cacheable_set(&mut self, o: u32, key: PropertyKey) -> Option<Cached> {
        if let PropertyKey::Index(_) = key {
            return None;
        }
        let cell = self.objects.get(o)?;
        let shape = cell.shape()?;
        if !self.plain_for(cell, key) {
            return None;
        }
        if let Some(at) = cell.find(&self.shapes, key) {
            return match at {
                Named::Slot(slot, flags) if flags & (WRITABLE | ACCESSOR) == WRITABLE => {
                    Some(Cached::Own {
                        shape,
                        slot: u32::try_from(slot).ok()?,
                    })
                }
                _ => None,
            };
        }
        if !cell.extensible
            || cell.watched
            || self.shapes.count(shape) >= SHAPED_UP_TO
            || self.shapes.epoch() == u32::MAX
        {
            return None;
        }
        let first = cell.proto().as_object();
        let proto = match first {
            Some(p) => p,
            None if cell.proto().is_null() => NO_PROTO,
            None => return None,
        };
        // The prototypes: none exotic, and `key` on one of them, if it
        // is there, a writable data property (the set adds it to `o`).
        let mut on = first;
        let mut last = None;
        while let Some(p) = on {
            let c = self.objects.get(p)?;
            if !self.plain_for(c, key) {
                return None;
            }
            last = Some(p);
            if let Some(found) = c.find(&self.shapes, key) {
                let (Named::Slot(_, flags) | Named::Entry(_, flags)) = found;
                if flags & (WRITABLE | ACCESSOR) != WRITABLE {
                    return None;
                }
                break;
            }
            on = c.proto().as_object();
        }
        let mut w = first;
        while let Some(p) = w {
            let c = self.objects.get_mut(p)?;
            c.watched = true;
            if Some(p) == last {
                break;
            }
            w = c.proto().as_object();
        }
        // The shape it takes is read after the set ([`Heap::added_shape`]):
        // the transition made once, where the set makes it.
        Some(Cached::Add {
            shape,
            to: shape,
            slot: self.shapes.count(shape),
            proto,
        })
    }

    /// The shape object `o` took when a set added `key` at `slot`, as
    /// [`Heap::cacheable_set`] said it would: `key` there, plain data,
    /// the last of its keys.
    pub(crate) fn added_shape(&self, o: u32, key: PropertyKey, slot: u32) -> Option<u32> {
        let to = self.objects.get(o)?.shape()?;
        (self.shapes.lookup(to, key) == Some((slot, DEFAULT)) && self.shapes.count(to) == slot + 1)
            .then_some(to)
    }

    /// An own writable data property an inline cache kept: object `o`'s
    /// `slot` written, if it is of `shape`.
    #[inline]
    pub(crate) fn cached_store(&mut self, o: u32, shape: u32, slot: u32, value: Value) -> bool {
        match self.objects.get_mut(o) {
            Some(cell) if cell.shape == shape => match cell.slot_mut(slot as usize) {
                Some(v) => {
                    *v = value;
                    true
                }
                None => false,
            },
            _ => false,
        }
    }

    /// A property's addition an inline cache kept: object `o`, if it is
    /// of `shape` with prototype `proto`, extensible and not watched,
    /// takes shape `to` with `value` at `slot` (the caller checks the
    /// epoch, for the prototypes).
    #[inline]
    pub(crate) fn cached_add(
        &mut self,
        o: u32,
        shape: u32,
        to: u32,
        slot: u32,
        proto: u32,
        value: Value,
    ) -> bool {
        let Some(cell) = self.objects.get_mut(o) else {
            return false;
        };
        if cell.shape != shape
            || cell.proto != proto_value(proto)
            || !cell.extensible
            || cell.watched
        {
            return false;
        }
        let slot = slot as usize;
        if slot < INLINE {
            cell.add_slot(to, slot, value);
        } else {
            let before = cell.extra_bytes();
            cell.add_slot(to, slot, value);
            let after = cell.extra_bytes();
            self.objects.update_extra(before, after);
        }
        true
    }

    /// Element `i` of object `o` read without a lookup (J6b2): its own,
    /// where its elements are a vector that holds it, on an object whose
    /// indices are not exotic. A vector's elements are all plain data.
    #[inline]
    pub(crate) fn plain_element(&self, o: u32, i: u32) -> Option<Value> {
        let cell = self.objects.get(o)?;
        if matches!(
            cell.kind,
            ObjectKind::String
                | ObjectKind::TypedArray
                | ObjectKind::Arguments
                | ObjectKind::Proxy
                | ObjectKind::ModuleNamespace
        ) {
            return None;
        }
        match &cell.extra.as_ref()?.elements {
            Elements::Packed(v) | Elements::Holey(v) => {
                v.get(i as usize).copied().filter(|v| *v != Value::HOLE)
            }
            Elements::Sparse(_) => None,
        }
    }
}

/// An inline cache's prototype that is null.
pub(crate) const NO_PROTO: u32 = u32::MAX;

/// The prototype an inline cache keeps, as a value.
#[inline]
fn proto_value(proto: u32) -> Value {
    if proto == NO_PROTO {
        Value::NULL
    } else {
        Value::reference(RefKind::Object, proto)
    }
}

/// A place an inline cache keeps on a prototype: an entry's index, not
/// a slot's (the holder is in dictionary mode).
const AT_ENTRY: u32 = 1 << 31;
/// The place holds an accessor: its getter is called.
const AT_GETTER: u32 = 1 << 30;
/// The place's index.
const AT_INDEX: u32 = AT_GETTER - 1;

/// What an inline cache keeps of a named property's lookup (J6b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Cached {
    /// The receiver's own data property: its shape and the slot.
    Own { shape: u32, slot: u32 },
    /// On a prototype: the receiver's shape and prototype, the object
    /// that holds it and where.
    Proto {
        shape: u32,
        proto: u32,
        holder: u32,
        at: u32,
    },
    /// A property added to the receiver (J6b2): the shape it had, the
    /// shape it takes (`shape` again until the set has made it), the
    /// slot and its prototype ([`NO_PROTO`] for null).
    Add {
        shape: u32,
        to: u32,
        slot: u32,
        proto: u32,
    },
}
