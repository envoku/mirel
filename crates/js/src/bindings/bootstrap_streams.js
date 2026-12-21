// Streams (the Streams Standard; G67, 2026-12-07): readable streams,
// their default and byte controllers and their default and BYOB readers,
// teeing and async iteration; writable streams; transform streams;
// piping; the queuing strategies; and the encoding standard's
// TextEncoderStream and TextDecoderStream. A binding chunk (D64),
// compiled apart from the bootstrap and read into a realm only when a
// page first uses it: a function of what of the bootstrap's it uses, as
// the bootstrap names it, giving what the bootstrap calls of it (a
// body's stream, and the reading of one whole). The bootstrap's rules
// hold here: what is kept of the built-ins was kept before any page
// ran, nothing looked up on a built-in's prototype when a page calls
// in. The abstract operations follow the standard's, by its names.
(function (env) {
  "use strict";
  const {
    $DOMException, $Promise, $RangeError, $TypeError, $Uint8Array, $ArrayBuffer, $DataView,
    $Number, $WeakMap, ArrayPush, ArrayShift, KEY, PromiseResolve, PromiseThen, ReflectApply,
    ReflectGet, ObjectCreate, ReflectGetPrototypeOf, defineProperty, expose, illegalConstructor,
    illegalInvocation, need, signalOf, isSignal, viewBuffer, viewOffset, viewLength,
    dataViewBuffer, dataViewOffset, dataViewLength, bufferLength, bufferGone, TypedArraySet,
    TypedArraySlice, transferBuffer, cloneValue, TYPED_ARRAYS, asyncIteratorSymbol,
    iteratorSymbol, AsyncIteratorPrototype, toStringTagSymbol, TextEncoder, TextDecoder, str,
    WeakMapGet, WeakMapSet, NumberIsNaN, MathMin, MathFloor, CharCodeAt, StringSlice,
    TextEncoderEncode, TextDecoderDecode, TextDecoderEncoding, TextDecoderFatal,
    TextDecoderIgnoreBOM, newAbortController,
  } = env;

  // ---- Promises, as the standard's "a new promise" and its reactions ----

  // A promise with its resolving functions, and whether it settled,
  // which the writer's "ensure ... rejected" steps read.
  function newPromise() {
    const record = { promise: undefined, resolve: undefined, reject: undefined, settled: false };
    record.promise = new $Promise((res, rej) => {
      record.resolve = (value) => {
        record.settled = true;
        res(value);
      };
      record.reject = (reason) => {
        record.settled = true;
        rej(reason);
      };
    });
    return record;
  }

  function resolvedWith(value) {
    return PromiseResolve(value);
  }

  function rejectedWith(reason) {
    return new $Promise((_, reject) => reject(reason));
  }

  // "Upon fulfillment / rejection": `then` of the kept built-in, its
  // own promise handled, as the standard's reactions leave no promise a
  // page could see rejected unhandled.
  function uponPromise(promise, onFulfilled, onRejected) {
    const derived = PromiseThen(promise, onFulfilled, onRejected);
    setHandled(derived);
    return derived;
  }

  // "Mark as handled": no unhandled-rejection report for it.
  function setHandled(promise) {
    PromiseThen(promise, undefined, () => {});
  }

  function transformPromise(promise, onFulfilled, onRejected) {
    return PromiseThen(promise, onFulfilled, onRejected);
  }

  // Web IDL's "invoke a callback function": its result, or a promise
  // for a promise-returning one, an exception becoming a rejection.
  function promiseCall(fn, thisArg, args) {
    try {
      return resolvedWith(ReflectApply(fn, thisArg, args));
    } catch (e) {
      return rejectedWith(e);
    }
  }

  function queueMicrotaskKept(fn) {
    PromiseThen(resolvedWith(undefined), fn);
  }

  // ---- Web IDL conversions ---------------------------------------------

  function isObject(value) {
    return (typeof value === "object" && value !== null) || typeof value === "function";
  }

  function callable(value, member, dictionary) {
    if (typeof value !== "function") {
      throw new $TypeError(
        "Failed to read the '" + member + "' property from '" + dictionary + "': The provided value is not of type 'Function'.",
      );
    }
    return value;
  }

  function dictionaryOf(value, name) {
    if (value === undefined || value === null) return null;
    if (!isObject(value)) {
      throw new $TypeError("The provided value is not of type '" + name + "'.");
    }
    return value;
  }

  function unrestrictedDouble(value) {
    return +value;
  }

  // [EnforceRange] unsigned long long.
  function enforceRange(value, what) {
    let x = +value;
    if (NumberIsNaN(x) || x === Infinity || x === -Infinity) {
      throw new $TypeError(what + " is not a finite number.");
    }
    x = x < 0 ? -MathFloor(-x) : MathFloor(x);
    if (x < 0 || x > 9007199254740991) {
      throw new $TypeError(what + " is outside the range of an unsigned long long.");
    }
    return x;
  }

  // ---- Queues with sizes (Streams section 8.1) --------------------------

  function resetQueue(container) {
    container.queue = [];
    container.queueTotalSize = 0;
  }

  function enqueueValueWithSize(container, value, size) {
    if (typeof size !== "number" || NumberIsNaN(size) || size < 0 || size === Infinity) {
      throw new $RangeError("The size of a chunk must be a finite, non-negative number.");
    }
    ArrayPush(container.queue, { value, size });
    container.queueTotalSize += size;
  }

  function dequeueValue(container) {
    const pair = ArrayShift(container.queue);
    container.queueTotalSize -= pair.size;
    if (container.queueTotalSize < 0) container.queueTotalSize = 0;
    return pair.value;
  }

  function peekQueueValue(container) {
    return container.queue[0].value;
  }

  // ---- Buffers ----------------------------------------------------------

  // A view's kind: its constructor and its element size, DataView's 1.
  function viewKind(view) {
    const proto = ReflectGetPrototypeOf(view);
    for (let i = 0; i < TYPED_ARRAYS.length; i += 3) {
      if (TYPED_ARRAYS[i] === proto) return { ctor: TYPED_ARRAYS[i + 1], size: TYPED_ARRAYS[i + 2] };
    }
    return { ctor: $DataView, size: 1 };
  }

  function isDataView(view) {
    return viewKind(view).ctor === $DataView;
  }

  // An ArrayBufferView's buffer, offset and length, or null for any
  // other value.
  function viewParts(value) {
    if (!isObject(value)) return null;
    try {
      return { buffer: viewBuffer(value), offset: viewOffset(value), length: viewLength(value) };
    } catch (_) {
      try {
        return { buffer: dataViewBuffer(value), offset: dataViewOffset(value), length: dataViewLength(value) };
      } catch (_e) {
        return null;
      }
    }
  }

  function isArrayBuffer(value) {
    if (!isObject(value)) return false;
    try {
      bufferLength(value);
      return true;
    } catch (_) {
      return false;
    }
  }

  function isDetached(buffer) {
    return bufferGone(buffer);
  }

  function canTransfer(buffer) {
    return !isDetached(buffer);
  }

  function copyBytes(dest, destOffset, src, srcOffset, count) {
    TypedArraySet(new $Uint8Array(dest, destOffset, count), new $Uint8Array(src, srcOffset, count));
  }

  function cloneArrayBuffer(buffer, offset, length) {
    const copy = new $ArrayBuffer(length);
    copyBytes(copy, 0, buffer, offset, length);
    return copy;
  }

  function cloneAsUint8Array(view) {
    const parts = viewParts(view);
    return new $Uint8Array(cloneArrayBuffer(parts.buffer, parts.offset, parts.length));
  }

  function makeView(ctor, buffer, offset, length) {
    return new ctor(buffer, offset, length);
  }

  // ---- ReadableStream (section 4.2) --------------------------------------

  let streamOf;
  let isReadableStream;

  // What the bindings pass the constructors to make a stream with no
  // controller yet, which the abstract operations then set up: no page
  // can name it.
  const BARE = { __proto__: null };

  class ReadableStream {
    #s;

    static {
      streamOf = (stream) => {
        if (isObject(stream) && #s in stream) return stream.#s;
        throw illegalInvocation();
      };
      isReadableStream = (value) => isObject(value) && #s in value;
    }

    constructor(underlyingSource = undefined, strategy = undefined) {
      if (underlyingSource === BARE && strategy === BARE) {
        this.#s = newStreamState(this);
        return;
      }
      if (underlyingSource === null) {
        throw new $TypeError("Failed to construct 'ReadableStream': The provided value is not of type 'object'.");
      }
      const strategyDict = queuingStrategyDict(strategy);
      const sourceDict = underlyingSourceDict(underlyingSource);
      this.#s = newStreamState(this);
      if (sourceDict.type === "bytes") {
        if (strategyDict.size !== undefined) {
          throw new $RangeError("The strategy for a byte stream cannot have a size function.");
        }
        const hwm = extractHighWaterMark(strategyDict, 0);
        setUpByteControllerFromSource(this.#s, underlyingSource, sourceDict, hwm);
      } else {
        const sizeAlgorithm = extractSizeAlgorithm(strategyDict);
        const hwm = extractHighWaterMark(strategyDict, 1);
        setUpDefaultControllerFromSource(this.#s, underlyingSource, sourceDict, hwm, sizeAlgorithm);
      }
    }

    static from(asyncIterable) {
      return readableStreamFromIterable(asyncIterable);
    }

    get locked() {
      return isLocked(streamOf(this));
    }

    cancel(reason = undefined) {
      let s;
      try {
        s = streamOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (isLocked(s)) return rejectedWith(new $TypeError("Cannot cancel a locked stream."));
      return readableStreamCancel(s, reason);
    }

    getReader(options = undefined) {
      const s = streamOf(this);
      const o = dictionaryOf(options, "ReadableStreamGetReaderOptions");
      let mode;
      if (o !== null && o.mode !== undefined) {
        mode = str(o.mode);
        if (mode !== "byob") {
          throw new $TypeError("Failed to execute 'getReader' on 'ReadableStream': The provided value '" + mode + "' is not a valid enum value of type ReadableStreamReaderMode.");
        }
      }
      if (mode === undefined) return acquireDefaultReader(s);
      return acquireBYOBReader(s);
    }

    pipeThrough(transform, options = undefined) {
      const s = streamOf(this);
      need(arguments.length, 1, "pipeThrough", "ReadableStream");
      const t = dictionaryOf(transform, "ReadableWritablePair");
      if (t === null) throw new $TypeError("Failed to execute 'pipeThrough' on 'ReadableStream': parameter 1 is not an object.");
      const readable = t.readable;
      if (!isReadableStream(readable)) {
        throw new $TypeError("Failed to execute 'pipeThrough' on 'ReadableStream': Failed to read the 'readable' property from 'ReadableWritablePair': Required member is undefined or not a ReadableStream.");
      }
      const writable = t.writable;
      if (!isWritableStream(writable)) {
        throw new $TypeError("Failed to execute 'pipeThrough' on 'ReadableStream': Failed to read the 'writable' property from 'ReadableWritablePair': Required member is undefined or not a WritableStream.");
      }
      const opts = pipeOptions(options);
      if (isLocked(s)) throw new $TypeError("Cannot pipe a locked stream.");
      const ws = writableOf(writable);
      if (writableIsLocked(ws)) throw new $TypeError("Cannot pipe to a locked stream.");
      const promise = readableStreamPipeTo(s, ws, opts.preventClose, opts.preventAbort, opts.preventCancel, opts.signal);
      setHandled(promise);
      return readable;
    }

    pipeTo(destination, options = undefined) {
      let s;
      try {
        s = streamOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (arguments.length < 1) {
        return rejectedWith(new $TypeError("Failed to execute 'pipeTo' on 'ReadableStream': 1 argument required, but only 0 present."));
      }
      if (!isWritableStream(destination)) {
        return rejectedWith(new $TypeError("Failed to execute 'pipeTo' on 'ReadableStream': parameter 1 is not of type 'WritableStream'."));
      }
      let opts;
      try {
        opts = pipeOptions(options);
      } catch (e) {
        return rejectedWith(e);
      }
      if (isLocked(s)) return rejectedWith(new $TypeError("Cannot pipe a locked stream."));
      const ws = writableOf(destination);
      if (writableIsLocked(ws)) return rejectedWith(new $TypeError("Cannot pipe to a locked stream."));
      return readableStreamPipeTo(s, ws, opts.preventClose, opts.preventAbort, opts.preventCancel, opts.signal);
    }

    tee() {
      const s = streamOf(this);
      const [a, b] = readableStreamTee(s, false);
      return [a.stream, b.stream];
    }

    values(options = undefined) {
      const s = streamOf(this);
      const o = dictionaryOf(options, "ReadableStreamIteratorOptions");
      const preventCancel = o === null ? false : !!o.preventCancel;
      return newAsyncIterator(s, preventCancel);
    }
  }

  defineProperty(ReadableStream.prototype, asyncIteratorSymbol, {
    value: ReadableStream.prototype.values,
    writable: true,
    configurable: true,
    enumerable: false,
  });

  function pipeOptions(options) {
    const o = dictionaryOf(options, "StreamPipeOptions");
    if (o === null) return { preventAbort: false, preventCancel: false, preventClose: false, signal: undefined };
    const preventAbort = !!o.preventAbort;
    const preventCancel = !!o.preventCancel;
    const preventClose = !!o.preventClose;
    const signal = o.signal;
    if (signal !== undefined && !isSignal(signal)) {
      throw new $TypeError("Failed to read the 'signal' property from 'StreamPipeOptions': The provided value is not of type 'AbortSignal'.");
    }
    return { preventAbort, preventCancel, preventClose, signal };
  }

  // The dictionaries' members, read in Web IDL's order (alphabetical).
  function underlyingSourceDict(source) {
    const o = dictionaryOf(source, "UnderlyingSource");
    const d = { autoAllocateChunkSize: undefined, cancel: undefined, pull: undefined, start: undefined, type: undefined };
    if (o === null) return d;
    const auto = o.autoAllocateChunkSize;
    if (auto !== undefined) d.autoAllocateChunkSize = enforceRange(auto, "autoAllocateChunkSize");
    const cancel = o.cancel;
    if (cancel !== undefined) d.cancel = callable(cancel, "cancel", "UnderlyingSource");
    const pull = o.pull;
    if (pull !== undefined) d.pull = callable(pull, "pull", "UnderlyingSource");
    const start = o.start;
    if (start !== undefined) d.start = callable(start, "start", "UnderlyingSource");
    const type = o.type;
    if (type !== undefined) {
      const t = str(type);
      if (t !== "bytes") {
        throw new $TypeError("Failed to read the 'type' property from 'UnderlyingSource': The provided value '" + t + "' is not a valid enum value of type ReadableStreamType.");
      }
      d.type = t;
    }
    return d;
  }

  function queuingStrategyDict(strategy) {
    const o = dictionaryOf(strategy, "QueuingStrategy");
    const d = { highWaterMark: undefined, size: undefined };
    if (o === null) return d;
    const hwm = o.highWaterMark;
    if (hwm !== undefined) d.highWaterMark = unrestrictedDouble(hwm);
    const size = o.size;
    if (size !== undefined) d.size = callable(size, "size", "QueuingStrategy");
    return d;
  }

  function extractHighWaterMark(strategy, defaultHWM) {
    if (strategy.highWaterMark === undefined) return defaultHWM;
    const hwm = strategy.highWaterMark;
    if (NumberIsNaN(hwm) || hwm < 0) {
      throw new $RangeError("A queuing strategy's highWaterMark must be a non-negative number.");
    }
    return hwm;
  }

  function extractSizeAlgorithm(strategy) {
    const size = strategy.size;
    if (size === undefined) return () => 1;
    return (chunk) => ReflectApply(size, undefined, [chunk]);
  }

  // ---- The stream's state (section 4.2.1's slots) -----------------------

  function newStreamState(stream) {
    return {
      stream,
      state: "readable",
      reader: undefined,
      storedError: undefined,
      disturbed: false,
      controller: undefined,
    };
  }

  function isLocked(s) {
    return s.reader !== undefined;
  }

  // A stream the abstract operations make, its controller theirs to set.
  function newReadableStream() {
    return streamOf(new ReadableStream(BARE, BARE));
  }

  function createReadableStream(startAlgorithm, pullAlgorithm, cancelAlgorithm, highWaterMark = 1, sizeAlgorithm = () => 1) {
    const s = newReadableStream();
    const controller = newDefaultController();
    setUpDefaultController(s, controller, startAlgorithm, pullAlgorithm, cancelAlgorithm, highWaterMark, sizeAlgorithm);
    return s;
  }

  function createReadableByteStream(startAlgorithm, pullAlgorithm, cancelAlgorithm) {
    const s = newReadableStream();
    const controller = newByteController();
    setUpByteController(s, controller, startAlgorithm, pullAlgorithm, cancelAlgorithm, 0, undefined);
    return s;
  }

  // ---- Reading, as the standard's "ReadableStream" operations ----------

  function readableStreamCancel(s, reason) {
    s.disturbed = true;
    if (s.state === "closed") return resolvedWith(undefined);
    if (s.state === "errored") return rejectedWith(s.storedError);
    readableStreamClose(s);
    const reader = s.reader;
    if (reader !== undefined && reader.kind === "byob") {
      const requests = reader.readIntoRequests;
      reader.readIntoRequests = [];
      for (let i = 0; i < requests.length; i++) requests[i].close(undefined);
    }
    const sourceCancelPromise = s.controller.cancelSteps(reason);
    return transformPromise(sourceCancelPromise, () => undefined);
  }

  function readableStreamClose(s) {
    s.state = "closed";
    const reader = s.reader;
    if (reader === undefined) return;
    reader.closedPromise.resolve(undefined);
    if (reader.kind === "default") {
      const requests = reader.readRequests;
      reader.readRequests = [];
      for (let i = 0; i < requests.length; i++) requests[i].close();
    }
  }

  function readableStreamError(s, e) {
    s.state = "errored";
    s.storedError = e;
    const reader = s.reader;
    if (reader === undefined) return;
    reader.closedPromise.reject(e);
    setHandled(reader.closedPromise.promise);
    if (reader.kind === "default") {
      readerErrorReadRequests(reader, e);
    } else {
      readerErrorReadIntoRequests(reader, e);
    }
  }

  function readableStreamAddReadRequest(s, request) {
    ArrayPush(s.reader.readRequests, request);
  }

  function readableStreamAddReadIntoRequest(s, request) {
    ArrayPush(s.reader.readIntoRequests, request);
  }

  function readableStreamFulfillReadRequest(s, chunk, done) {
    const reader = s.reader;
    const request = ArrayShift(reader.readRequests);
    if (done) request.close();
    else request.chunk(chunk);
  }

  function readableStreamFulfillReadIntoRequest(s, chunk, done) {
    const reader = s.reader;
    const request = ArrayShift(reader.readIntoRequests);
    if (done) request.close(chunk);
    else request.chunk(chunk);
  }

  function readableStreamGetNumReadRequests(s) {
    return s.reader.readRequests.length;
  }

  function readableStreamGetNumReadIntoRequests(s) {
    return s.reader.readIntoRequests.length;
  }

  function readableStreamHasDefaultReader(s) {
    return s.reader !== undefined && s.reader.kind === "default";
  }

  function readableStreamHasBYOBReader(s) {
    return s.reader !== undefined && s.reader.kind === "byob";
  }

  // ---- Readers (section 4.3 to 4.5) ---------------------------------------

  let readerOf;
  let isDefaultReader;

  function newReaderState(kind) {
    return {
      kind,
      stream: undefined,
      closedPromise: undefined,
      readRequests: [],
      readIntoRequests: [],
    };
  }

  function readerGenericInitialize(r, s) {
    r.stream = s;
    s.reader = r;
    if (s.state === "readable") {
      r.closedPromise = newPromise();
    } else if (s.state === "closed") {
      r.closedPromise = newPromise();
      r.closedPromise.resolve(undefined);
    } else {
      r.closedPromise = newPromise();
      r.closedPromise.reject(s.storedError);
      setHandled(r.closedPromise.promise);
    }
  }

  function readerGenericCancel(r, reason) {
    return readableStreamCancel(r.stream, reason);
  }

  function readerGenericRelease(r) {
    const s = r.stream;
    const error = new $TypeError("The reader was released.");
    if (s.state === "readable") {
      r.closedPromise.reject(error);
    } else {
      r.closedPromise = newPromise();
      r.closedPromise.reject(error);
    }
    setHandled(r.closedPromise.promise);
    s.controller.releaseSteps();
    s.reader = undefined;
    r.stream = undefined;
  }

  function readerErrorReadRequests(r, e) {
    const requests = r.readRequests;
    r.readRequests = [];
    for (let i = 0; i < requests.length; i++) requests[i].error(e);
  }

  function readerErrorReadIntoRequests(r, e) {
    const requests = r.readIntoRequests;
    r.readIntoRequests = [];
    for (let i = 0; i < requests.length; i++) requests[i].error(e);
  }

  function defaultReaderRead(r, request) {
    const s = r.stream;
    s.disturbed = true;
    if (s.state === "closed") request.close();
    else if (s.state === "errored") request.error(s.storedError);
    else s.controller.pullSteps(request);
  }

  function defaultReaderRelease(r) {
    readerGenericRelease(r);
    readerErrorReadRequests(r, new $TypeError("The reader was released."));
  }

  class ReadableStreamDefaultReader {
    #r;

    static {
      readerOf = (reader, kind) => {
        if (isObject(reader) && #r in reader) return reader.#r;
        throw illegalInvocation();
      };
      isDefaultReader = (value) => isObject(value) && #r in value;
    }

    constructor(stream) {
      need(arguments.length, 1, undefined, "ReadableStreamDefaultReader");
      if (!isReadableStream(stream)) {
        throw new $TypeError("Failed to construct 'ReadableStreamDefaultReader': parameter 1 is not of type 'ReadableStream'.");
      }
      const s = streamOf(stream);
      if (isLocked(s)) throw new $TypeError("This stream is already locked to a reader.");
      const r = newReaderState("default");
      r.object = this;
      this.#r = r;
      readerGenericInitialize(r, s);
    }

    get closed() {
      let r;
      try {
        r = readerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      return r.closedPromise.promise;
    }

    cancel(reason = undefined) {
      let r;
      try {
        r = readerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (r.stream === undefined) return rejectedWith(new $TypeError("The reader has no stream."));
      return readerGenericCancel(r, reason);
    }

    read() {
      let r;
      try {
        r = readerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (r.stream === undefined) return rejectedWith(new $TypeError("The reader has no stream."));
      const p = newPromise();
      defaultReaderRead(r, {
        chunk: (chunk) => p.resolve(iterResult(chunk, false)),
        close: () => p.resolve(iterResult(undefined, true)),
        error: (e) => p.reject(e),
      });
      return p.promise;
    }

    releaseLock() {
      const r = readerOf(this);
      if (r.stream === undefined) return;
      defaultReaderRelease(r);
    }
  }

  function iterResult(value, done) {
    return { value, done };
  }

  function acquireDefaultReader(s) {
    return new ReadableStreamDefaultReader(s.stream);
  }

  let byobReaderOf;
  let isBYOBReader;

  function byobReaderRead(r, view, min, request) {
    const s = r.stream;
    s.disturbed = true;
    if (s.state === "errored") request.error(s.storedError);
    else byteControllerPullInto(s.controller, view, min, request);
  }

  function byobReaderRelease(r) {
    readerGenericRelease(r);
    readerErrorReadIntoRequests(r, new $TypeError("The reader was released."));
  }

  class ReadableStreamBYOBReader {
    #r;

    static {
      byobReaderOf = (reader) => {
        if (isObject(reader) && #r in reader) return reader.#r;
        throw illegalInvocation();
      };
      isBYOBReader = (value) => isObject(value) && #r in value;
    }

    constructor(stream) {
      need(arguments.length, 1, undefined, "ReadableStreamBYOBReader");
      if (!isReadableStream(stream)) {
        throw new $TypeError("Failed to construct 'ReadableStreamBYOBReader': parameter 1 is not of type 'ReadableStream'.");
      }
      const s = streamOf(stream);
      if (isLocked(s)) throw new $TypeError("This stream is already locked to a reader.");
      if (!s.controller.isByte) {
        throw new $TypeError("Cannot construct a ReadableStreamBYOBReader for a stream not constructed with a byte source.");
      }
      const r = newReaderState("byob");
      r.object = this;
      this.#r = r;
      readerGenericInitialize(r, s);
    }

    get closed() {
      let r;
      try {
        r = byobReaderOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      return r.closedPromise.promise;
    }

    cancel(reason = undefined) {
      let r;
      try {
        r = byobReaderOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (r.stream === undefined) return rejectedWith(new $TypeError("The reader has no stream."));
      return readerGenericCancel(r, reason);
    }

    read(view, options = undefined) {
      let r;
      try {
        r = byobReaderOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (arguments.length < 1) {
        return rejectedWith(new $TypeError("Failed to execute 'read' on 'ReadableStreamBYOBReader': 1 argument required, but only 0 present."));
      }
      const parts = viewParts(view);
      if (parts === null) {
        return rejectedWith(new $TypeError("Failed to execute 'read' on 'ReadableStreamBYOBReader': parameter 1 is not of type 'ArrayBufferView'."));
      }
      let min = 1;
      try {
        const o = dictionaryOf(options, "ReadableStreamBYOBReaderReadOptions");
        if (o !== null && o.min !== undefined) min = enforceRange(o.min, "min");
      } catch (e) {
        return rejectedWith(e);
      }
      if (parts.length === 0) return rejectedWith(new $TypeError("The view's length must be greater than 0."));
      if (bufferLength(parts.buffer) === 0) return rejectedWith(new $TypeError("The view's buffer must have a length greater than 0."));
      if (isDetached(parts.buffer)) return rejectedWith(new $TypeError("The view's buffer has been detached."));
      if (min === 0) return rejectedWith(new $TypeError("min must be greater than 0."));
      const kind = viewKind(view);
      if (kind.ctor !== $DataView) {
        if (min > parts.length / kind.size) return rejectedWith(new $RangeError("min must be at most the view's length."));
      } else if (min > parts.length) {
        return rejectedWith(new $RangeError("min must be at most the view's byte length."));
      }
      if (r.stream === undefined) return rejectedWith(new $TypeError("The reader has no stream."));
      const p = newPromise();
      byobReaderRead(r, view, min, {
        chunk: (chunk) => p.resolve(iterResult(chunk, false)),
        close: (chunk) => p.resolve(iterResult(chunk, true)),
        error: (e) => p.reject(e),
      });
      return p.promise;
    }

    releaseLock() {
      const r = byobReaderOf(this);
      if (r.stream === undefined) return;
      byobReaderRelease(r);
    }
  }

  function acquireBYOBReader(s) {
    return new ReadableStreamBYOBReader(s.stream);
  }

  // A reader's state, from either kind's object.
  function anyReaderOf(reader) {
    if (isDefaultReader(reader)) return readerOf(reader);
    return byobReaderOf(reader);
  }

  // ---- The default controller (section 4.6) ------------------------------

  let defaultControllerOf;

  function newDefaultController() {
    const c = {
      isByte: false,
      stream: undefined,
      queue: [],
      queueTotalSize: 0,
      started: false,
      closeRequested: false,
      pullAgain: false,
      pulling: false,
      strategyHWM: 0,
      strategySizeAlgorithm: undefined,
      pullAlgorithm: undefined,
      cancelAlgorithm: undefined,
      object: undefined,
    };
    c.object = new ReadableStreamDefaultController(KEY, c);
    c.cancelSteps = (reason) => {
      resetQueue(c);
      const result = c.cancelAlgorithm(reason);
      defaultControllerClearAlgorithms(c);
      return result;
    };
    c.pullSteps = (request) => {
      const s = c.stream;
      if (c.queue.length > 0) {
        const chunk = dequeueValue(c);
        if (c.closeRequested && c.queue.length === 0) {
          defaultControllerClearAlgorithms(c);
          readableStreamClose(s);
        } else {
          defaultControllerCallPullIfNeeded(c);
        }
        request.chunk(chunk);
      } else {
        readableStreamAddReadRequest(s, request);
        defaultControllerCallPullIfNeeded(c);
      }
    };
    c.releaseSteps = () => {};
    return c;
  }

  class ReadableStreamDefaultController {
    #c;

    static {
      defaultControllerOf = (controller) => {
        if (isObject(controller) && #c in controller) return controller.#c;
        throw illegalInvocation();
      };
    }

    constructor(key, c) {
      if (key !== KEY) throw illegalConstructor("ReadableStreamDefaultController");
      this.#c = c;
    }

    get desiredSize() {
      return defaultControllerGetDesiredSize(defaultControllerOf(this));
    }

    close() {
      const c = defaultControllerOf(this);
      if (!defaultControllerCanCloseOrEnqueue(c)) {
        throw new $TypeError("The stream is not in a state that permits close.");
      }
      defaultControllerClose(c);
    }

    enqueue(chunk = undefined) {
      const c = defaultControllerOf(this);
      if (!defaultControllerCanCloseOrEnqueue(c)) {
        throw new $TypeError("The stream is not in a state that permits enqueue.");
      }
      defaultControllerEnqueue(c, chunk);
    }

    error(e = undefined) {
      defaultControllerError(defaultControllerOf(this), e);
    }
  }

  function setUpDefaultController(s, c, startAlgorithm, pullAlgorithm, cancelAlgorithm, highWaterMark, sizeAlgorithm) {
    c.stream = s;
    resetQueue(c);
    c.started = false;
    c.closeRequested = false;
    c.pullAgain = false;
    c.pulling = false;
    c.strategySizeAlgorithm = sizeAlgorithm;
    c.strategyHWM = highWaterMark;
    c.pullAlgorithm = pullAlgorithm;
    c.cancelAlgorithm = cancelAlgorithm;
    s.controller = c;
    const startResult = startAlgorithm();
    const startPromise = resolvedWith(startResult);
    uponPromise(startPromise, () => {
      c.started = true;
      defaultControllerCallPullIfNeeded(c);
    }, (r) => {
      defaultControllerError(c, r);
    });
  }

  function setUpDefaultControllerFromSource(s, source, dict, highWaterMark, sizeAlgorithm) {
    const c = newDefaultController();
    let startAlgorithm = () => undefined;
    let pullAlgorithm = () => resolvedWith(undefined);
    let cancelAlgorithm = () => resolvedWith(undefined);
    if (dict.start !== undefined) startAlgorithm = () => ReflectApply(dict.start, source, [c.object]);
    if (dict.pull !== undefined) pullAlgorithm = () => promiseCall(dict.pull, source, [c.object]);
    if (dict.cancel !== undefined) cancelAlgorithm = (reason) => promiseCall(dict.cancel, source, [reason]);
    setUpDefaultController(s, c, startAlgorithm, pullAlgorithm, cancelAlgorithm, highWaterMark, sizeAlgorithm);
  }

  function defaultControllerCallPullIfNeeded(c) {
    if (!defaultControllerShouldCallPull(c)) return;
    if (c.pulling) {
      c.pullAgain = true;
      return;
    }
    c.pulling = true;
    const pullPromise = c.pullAlgorithm();
    uponPromise(pullPromise, () => {
      c.pulling = false;
      if (c.pullAgain) {
        c.pullAgain = false;
        defaultControllerCallPullIfNeeded(c);
      }
    }, (e) => {
      defaultControllerError(c, e);
    });
  }

  function defaultControllerShouldCallPull(c) {
    const s = c.stream;
    if (!defaultControllerCanCloseOrEnqueue(c)) return false;
    if (!c.started) return false;
    if (isLocked(s) && readableStreamHasDefaultReader(s) && readableStreamGetNumReadRequests(s) > 0) return true;
    const desired = defaultControllerGetDesiredSize(c);
    return desired > 0;
  }

  function defaultControllerClearAlgorithms(c) {
    c.pullAlgorithm = undefined;
    c.cancelAlgorithm = undefined;
    c.strategySizeAlgorithm = undefined;
  }

  function defaultControllerClose(c) {
    if (!defaultControllerCanCloseOrEnqueue(c)) return;
    const s = c.stream;
    c.closeRequested = true;
    if (c.queue.length === 0) {
      defaultControllerClearAlgorithms(c);
      readableStreamClose(s);
    }
  }

  function defaultControllerEnqueue(c, chunk) {
    if (!defaultControllerCanCloseOrEnqueue(c)) return;
    const s = c.stream;
    if (isLocked(s) && readableStreamHasDefaultReader(s) && readableStreamGetNumReadRequests(s) > 0) {
      readableStreamFulfillReadRequest(s, chunk, false);
    } else {
      let chunkSize;
      try {
        chunkSize = c.strategySizeAlgorithm(chunk);
      } catch (e) {
        defaultControllerError(c, e);
        throw e;
      }
      try {
        enqueueValueWithSize(c, chunk, chunkSize);
      } catch (e) {
        defaultControllerError(c, e);
        throw e;
      }
    }
    defaultControllerCallPullIfNeeded(c);
  }

  function defaultControllerError(c, e) {
    const s = c.stream;
    if (s.state !== "readable") return;
    resetQueue(c);
    defaultControllerClearAlgorithms(c);
    readableStreamError(s, e);
  }

  function defaultControllerGetDesiredSize(c) {
    const state = c.stream.state;
    if (state === "errored") return null;
    if (state === "closed") return 0;
    return c.strategyHWM - c.queueTotalSize;
  }

  function defaultControllerHasBackpressure(c) {
    return !defaultControllerShouldCallPull(c);
  }

  function defaultControllerCanCloseOrEnqueue(c) {
    return !c.closeRequested && c.stream.state === "readable";
  }

  // ---- The byte controller (section 4.7 to 4.9) ---------------------------

  let byteControllerOf;
  let byobRequestOf;

  function newByteController() {
    const c = {
      isByte: true,
      stream: undefined,
      queue: [],
      queueTotalSize: 0,
      started: false,
      closeRequested: false,
      pullAgain: false,
      pulling: false,
      strategyHWM: 0,
      pullAlgorithm: undefined,
      cancelAlgorithm: undefined,
      autoAllocateChunkSize: undefined,
      byobRequest: null,
      pendingPullIntos: [],
      object: undefined,
    };
    c.object = new ReadableByteStreamController(KEY, c);
    c.cancelSteps = (reason) => {
      byteControllerClearPendingPullIntos(c);
      resetQueue(c);
      const result = c.cancelAlgorithm(reason);
      byteControllerClearAlgorithms(c);
      return result;
    };
    c.pullSteps = (request) => {
      const s = c.stream;
      if (c.queueTotalSize > 0) {
        byteControllerFillReadRequestFromQueue(c, request);
        return;
      }
      const autoAllocateChunkSize = c.autoAllocateChunkSize;
      if (autoAllocateChunkSize !== undefined) {
        let buffer;
        try {
          buffer = new $ArrayBuffer(autoAllocateChunkSize);
        } catch (e) {
          request.error(e);
          return;
        }
        ArrayPush(c.pendingPullIntos, {
          buffer,
          bufferByteLength: autoAllocateChunkSize,
          byteOffset: 0,
          byteLength: autoAllocateChunkSize,
          bytesFilled: 0,
          minimumFill: 1,
          elementSize: 1,
          viewConstructor: $Uint8Array,
          readerType: "default",
        });
      }
      readableStreamAddReadRequest(s, request);
      byteControllerCallPullIfNeeded(c);
    };
    c.releaseSteps = () => {
      if (c.pendingPullIntos.length > 0) {
        const first = c.pendingPullIntos[0];
        first.readerType = "none";
        c.pendingPullIntos = [first];
      }
    };
    return c;
  }

  class ReadableByteStreamController {
    #c;

    static {
      byteControllerOf = (controller) => {
        if (isObject(controller) && #c in controller) return controller.#c;
        throw illegalInvocation();
      };
    }

    constructor(key, c) {
      if (key !== KEY) throw illegalConstructor("ReadableByteStreamController");
      this.#c = c;
    }

    get byobRequest() {
      return byteControllerGetBYOBRequest(byteControllerOf(this));
    }

    get desiredSize() {
      return byteControllerGetDesiredSize(byteControllerOf(this));
    }

    close() {
      const c = byteControllerOf(this);
      if (c.closeRequested) throw new $TypeError("The stream is already closing.");
      if (c.stream.state !== "readable") throw new $TypeError("The stream is not readable.");
      byteControllerClose(c);
    }

    enqueue(chunk) {
      const c = byteControllerOf(this);
      need(arguments.length, 1, "enqueue", "ReadableByteStreamController");
      const parts = viewParts(chunk);
      if (parts === null) {
        throw new $TypeError("Failed to execute 'enqueue' on 'ReadableByteStreamController': parameter 1 is not of type 'ArrayBufferView'.");
      }
      if (parts.length === 0) throw new $TypeError("The chunk's length must be greater than 0.");
      if (bufferLength(parts.buffer) === 0) throw new $TypeError("The chunk's buffer must have a length greater than 0.");
      if (c.closeRequested) throw new $TypeError("The stream is closing.");
      if (c.stream.state !== "readable") throw new $TypeError("The stream is not readable.");
      byteControllerEnqueue(c, chunk);
    }

    error(e = undefined) {
      byteControllerError(byteControllerOf(this), e);
    }
  }

  class ReadableStreamBYOBRequest {
    #q;

    static {
      byobRequestOf = (request) => {
        if (isObject(request) && #q in request) return request.#q;
        throw illegalInvocation();
      };
    }

    constructor(key, q) {
      if (key !== KEY) throw illegalConstructor("ReadableStreamBYOBRequest");
      this.#q = q;
    }

    get view() {
      return byobRequestOf(this).view;
    }

    respond(bytesWritten) {
      const q = byobRequestOf(this);
      need(arguments.length, 1, "respond", "ReadableStreamBYOBRequest");
      const written = enforceRange(bytesWritten, "bytesWritten");
      if (q.controller === undefined) throw new $TypeError("This BYOB request has been invalidated.");
      const parts = viewParts(q.view);
      if (isDetached(parts.buffer)) throw new $TypeError("The view's buffer has been detached.");
      byteControllerRespond(q.controller, written);
    }

    respondWithNewView(view) {
      const q = byobRequestOf(this);
      need(arguments.length, 1, "respondWithNewView", "ReadableStreamBYOBRequest");
      const parts = viewParts(view);
      if (parts === null) {
        throw new $TypeError("Failed to execute 'respondWithNewView' on 'ReadableStreamBYOBRequest': parameter 1 is not of type 'ArrayBufferView'.");
      }
      if (q.controller === undefined) throw new $TypeError("This BYOB request has been invalidated.");
      if (isDetached(parts.buffer)) throw new $TypeError("The view's buffer has been detached.");
      byteControllerRespondWithNewView(q.controller, view);
    }
  }

  function setUpByteController(s, c, startAlgorithm, pullAlgorithm, cancelAlgorithm, highWaterMark, autoAllocateChunkSize) {
    c.stream = s;
    c.pullAgain = false;
    c.pulling = false;
    c.byobRequest = null;
    resetQueue(c);
    c.closeRequested = false;
    c.started = false;
    c.strategyHWM = highWaterMark;
    c.pullAlgorithm = pullAlgorithm;
    c.cancelAlgorithm = cancelAlgorithm;
    c.autoAllocateChunkSize = autoAllocateChunkSize;
    c.pendingPullIntos = [];
    s.controller = c;
    const startResult = startAlgorithm();
    uponPromise(resolvedWith(startResult), () => {
      c.started = true;
      byteControllerCallPullIfNeeded(c);
    }, (r) => {
      byteControllerError(c, r);
    });
  }

  function setUpByteControllerFromSource(s, source, dict, highWaterMark) {
    const c = newByteController();
    let startAlgorithm = () => undefined;
    let pullAlgorithm = () => resolvedWith(undefined);
    let cancelAlgorithm = () => resolvedWith(undefined);
    if (dict.start !== undefined) startAlgorithm = () => ReflectApply(dict.start, source, [c.object]);
    if (dict.pull !== undefined) pullAlgorithm = () => promiseCall(dict.pull, source, [c.object]);
    if (dict.cancel !== undefined) cancelAlgorithm = (reason) => promiseCall(dict.cancel, source, [reason]);
    const auto = dict.autoAllocateChunkSize;
    if (auto === 0) throw new $TypeError("autoAllocateChunkSize must be greater than 0.");
    setUpByteController(s, c, startAlgorithm, pullAlgorithm, cancelAlgorithm, highWaterMark, auto);
  }

  function byteControllerCallPullIfNeeded(c) {
    if (!byteControllerShouldCallPull(c)) return;
    if (c.pulling) {
      c.pullAgain = true;
      return;
    }
    c.pulling = true;
    const pullPromise = c.pullAlgorithm();
    uponPromise(pullPromise, () => {
      c.pulling = false;
      if (c.pullAgain) {
        c.pullAgain = false;
        byteControllerCallPullIfNeeded(c);
      }
    }, (e) => {
      byteControllerError(c, e);
    });
  }

  function byteControllerClearAlgorithms(c) {
    c.pullAlgorithm = undefined;
    c.cancelAlgorithm = undefined;
  }

  function byteControllerClearPendingPullIntos(c) {
    byteControllerInvalidateBYOBRequest(c);
    c.pendingPullIntos = [];
  }

  function byteControllerClose(c) {
    const s = c.stream;
    if (c.closeRequested || s.state !== "readable") return;
    if (c.queueTotalSize > 0) {
      c.closeRequested = true;
      return;
    }
    if (c.pendingPullIntos.length > 0) {
      const first = c.pendingPullIntos[0];
      if (first.bytesFilled % first.elementSize !== 0) {
        const e = new $TypeError("Insufficient bytes to fill elements in the given buffer.");
        byteControllerError(c, e);
        throw e;
      }
    }
    byteControllerClearAlgorithms(c);
    readableStreamClose(s);
  }

  function byteControllerCommitPullIntoDescriptor(s, pullInto) {
    let done = false;
    if (s.state === "closed") done = true;
    const filledView = byteControllerConvertPullIntoDescriptor(pullInto);
    if (pullInto.readerType === "default") {
      readableStreamFulfillReadRequest(s, filledView, done);
    } else {
      readableStreamFulfillReadIntoRequest(s, filledView, done);
    }
  }

  function byteControllerConvertPullIntoDescriptor(pullInto) {
    const bytesFilled = pullInto.bytesFilled;
    const elementSize = pullInto.elementSize;
    const buffer = transferBuffer(pullInto.buffer);
    return makeView(pullInto.viewConstructor, buffer, pullInto.byteOffset, (bytesFilled / elementSize) | 0);
  }

  function byteControllerEnqueue(c, chunk) {
    const s = c.stream;
    if (c.closeRequested || s.state !== "readable") return;
    const parts = viewParts(chunk);
    const buffer = parts.buffer;
    const byteOffset = parts.offset;
    const byteLength = parts.length;
    if (isDetached(buffer)) throw new $TypeError("The chunk's buffer has been detached.");
    const transferredBuffer = transferBuffer(buffer);
    if (c.pendingPullIntos.length > 0) {
      const first = c.pendingPullIntos[0];
      if (isDetached(first.buffer)) throw new $TypeError("The BYOB request's buffer has been detached.");
      byteControllerInvalidateBYOBRequest(c);
      first.buffer = transferBuffer(first.buffer);
      if (first.readerType === "none") byteControllerEnqueueDetachedPullIntoToQueue(c, first);
    }
    if (readableStreamHasDefaultReader(s)) {
      byteControllerProcessReadRequestsUsingQueue(c);
      if (readableStreamGetNumReadRequests(s) === 0) {
        byteControllerEnqueueChunkToQueue(c, transferredBuffer, byteOffset, byteLength);
      } else {
        if (c.pendingPullIntos.length > 0) byteControllerShiftPendingPullInto(c);
        const view = new $Uint8Array(transferredBuffer, byteOffset, byteLength);
        readableStreamFulfillReadRequest(s, view, false);
      }
    } else if (readableStreamHasBYOBReader(s)) {
      byteControllerEnqueueChunkToQueue(c, transferredBuffer, byteOffset, byteLength);
      const filled = byteControllerProcessPullIntoDescriptorsUsingQueue(c);
      for (let i = 0; i < filled.length; i++) byteControllerCommitPullIntoDescriptor(s, filled[i]);
    } else {
      byteControllerEnqueueChunkToQueue(c, transferredBuffer, byteOffset, byteLength);
    }
    byteControllerCallPullIfNeeded(c);
  }

  function byteControllerEnqueueChunkToQueue(c, buffer, byteOffset, byteLength) {
    ArrayPush(c.queue, { buffer, byteOffset, byteLength });
    c.queueTotalSize += byteLength;
  }

  function byteControllerEnqueueClonedChunkToQueue(c, buffer, byteOffset, byteLength) {
    let clone;
    try {
      clone = cloneArrayBuffer(buffer, byteOffset, byteLength);
    } catch (e) {
      byteControllerError(c, e);
      throw e;
    }
    byteControllerEnqueueChunkToQueue(c, clone, 0, byteLength);
  }

  function byteControllerEnqueueDetachedPullIntoToQueue(c, pullInto) {
    if (pullInto.bytesFilled > 0) {
      byteControllerEnqueueClonedChunkToQueue(c, pullInto.buffer, pullInto.byteOffset, pullInto.bytesFilled);
    }
    byteControllerShiftPendingPullInto(c);
  }

  function byteControllerFillPullIntoDescriptorFromQueue(c, pullInto) {
    const maxBytesToCopy = MathMin(c.queueTotalSize, pullInto.byteLength - pullInto.bytesFilled);
    const maxBytesFilled = pullInto.bytesFilled + maxBytesToCopy;
    let totalBytesToCopyRemaining = maxBytesToCopy;
    let ready = false;
    const remainderBytes = maxBytesFilled % pullInto.elementSize;
    const maxAlignedBytes = maxBytesFilled - remainderBytes;
    if (maxAlignedBytes >= pullInto.minimumFill) {
      totalBytesToCopyRemaining = maxAlignedBytes - pullInto.bytesFilled;
      ready = true;
    }
    const queue = c.queue;
    while (totalBytesToCopyRemaining > 0) {
      const head = queue[0];
      const bytesToCopy = MathMin(totalBytesToCopyRemaining, head.byteLength);
      const destStart = pullInto.byteOffset + pullInto.bytesFilled;
      copyBytes(pullInto.buffer, destStart, head.buffer, head.byteOffset, bytesToCopy);
      if (head.byteLength === bytesToCopy) {
        ArrayShift(queue);
      } else {
        head.byteOffset += bytesToCopy;
        head.byteLength -= bytesToCopy;
      }
      c.queueTotalSize -= bytesToCopy;
      byteControllerFillHeadPullIntoDescriptor(c, bytesToCopy, pullInto);
      totalBytesToCopyRemaining -= bytesToCopy;
    }
    return ready;
  }

  function byteControllerFillReadRequestFromQueue(c, request) {
    const entry = ArrayShift(c.queue);
    c.queueTotalSize -= entry.byteLength;
    byteControllerHandleQueueDrain(c);
    const view = new $Uint8Array(entry.buffer, entry.byteOffset, entry.byteLength);
    request.chunk(view);
  }

  function byteControllerGetBYOBRequest(c) {
    if (c.byobRequest === null && c.pendingPullIntos.length > 0) {
      const first = c.pendingPullIntos[0];
      const view = new $Uint8Array(first.buffer, first.byteOffset + first.bytesFilled, first.byteLength - first.bytesFilled);
      const q = { controller: c, view };
      c.byobRequest = new ReadableStreamBYOBRequest(KEY, q);
      c.byobRequestState = q;
    }
    return c.byobRequest;
  }

  function byteControllerGetDesiredSize(c) {
    const state = c.stream.state;
    if (state === "errored") return null;
    if (state === "closed") return 0;
    return c.strategyHWM - c.queueTotalSize;
  }

  function byteControllerHandleQueueDrain(c) {
    if (c.queueTotalSize === 0 && c.closeRequested) {
      byteControllerClearAlgorithms(c);
      readableStreamClose(c.stream);
    } else {
      byteControllerCallPullIfNeeded(c);
    }
  }

  function byteControllerInvalidateBYOBRequest(c) {
    if (c.byobRequest === null) return;
    c.byobRequestState.controller = undefined;
    c.byobRequestState.view = null;
    c.byobRequest = null;
    c.byobRequestState = undefined;
  }

  function byteControllerProcessPullIntoDescriptorsUsingQueue(c) {
    const filled = [];
    while (c.pendingPullIntos.length > 0) {
      if (c.queueTotalSize === 0) break;
      const pullInto = c.pendingPullIntos[0];
      if (byteControllerFillPullIntoDescriptorFromQueue(c, pullInto)) {
        byteControllerShiftPendingPullInto(c);
        ArrayPush(filled, pullInto);
      }
    }
    return filled;
  }

  function byteControllerProcessReadRequestsUsingQueue(c) {
    const reader = c.stream.reader;
    while (reader.readRequests.length > 0) {
      if (c.queueTotalSize === 0) return;
      const request = ArrayShift(reader.readRequests);
      byteControllerFillReadRequestFromQueue(c, request);
    }
  }

  function byteControllerPullInto(c, view, min, request) {
    const s = c.stream;
    const kind = viewKind(view);
    const elementSize = kind.size;
    const ctor = kind.ctor;
    const parts = viewParts(view);
    const minimumFill = min * elementSize;
    const byteOffset = parts.offset;
    const byteLength = parts.length;
    let buffer;
    try {
      buffer = transferBuffer(parts.buffer);
    } catch (e) {
      request.error(e);
      return;
    }
    const pullInto = {
      buffer,
      bufferByteLength: bufferLength(buffer),
      byteOffset,
      byteLength,
      bytesFilled: 0,
      minimumFill,
      elementSize,
      viewConstructor: ctor,
      readerType: "byob",
    };
    if (c.pendingPullIntos.length > 0) {
      ArrayPush(c.pendingPullIntos, pullInto);
      readableStreamAddReadIntoRequest(s, request);
      return;
    }
    if (s.state === "closed") {
      const emptyView = makeView(ctor, pullInto.buffer, pullInto.byteOffset, 0);
      request.close(emptyView);
      return;
    }
    if (c.queueTotalSize > 0) {
      if (byteControllerFillPullIntoDescriptorFromQueue(c, pullInto)) {
        const filledView = byteControllerConvertPullIntoDescriptor(pullInto);
        byteControllerHandleQueueDrain(c);
        request.chunk(filledView);
        return;
      }
      if (c.closeRequested) {
        const e = new $TypeError("Insufficient bytes to fill elements in the given buffer.");
        byteControllerError(c, e);
        request.error(e);
        return;
      }
    }
    ArrayPush(c.pendingPullIntos, pullInto);
    readableStreamAddReadIntoRequest(s, request);
    byteControllerCallPullIfNeeded(c);
  }

  function byteControllerRespond(c, bytesWritten) {
    const first = c.pendingPullIntos[0];
    const state = c.stream.state;
    if (state === "closed") {
      if (bytesWritten !== 0) throw new $TypeError("bytesWritten must be 0 when calling respond() on a closed stream.");
    } else {
      if (bytesWritten === 0) throw new $TypeError("bytesWritten must be greater than 0 when calling respond() on a readable stream.");
      if (first.bytesFilled + bytesWritten > first.byteLength) throw new $RangeError("bytesWritten out of range.");
    }
    first.buffer = transferBuffer(first.buffer);
    byteControllerRespondInternal(c, bytesWritten);
  }

  function byteControllerRespondInClosedState(c, first) {
    if (first.readerType === "none") byteControllerShiftPendingPullInto(c);
    const s = c.stream;
    if (readableStreamHasBYOBReader(s)) {
      const filled = [];
      while (filled.length < readableStreamGetNumReadIntoRequests(s)) {
        ArrayPush(filled, byteControllerShiftPendingPullInto(c));
      }
      for (let i = 0; i < filled.length; i++) byteControllerCommitPullIntoDescriptor(s, filled[i]);
    }
  }

  function byteControllerRespondInReadableState(c, bytesWritten, pullInto) {
    byteControllerFillHeadPullIntoDescriptor(c, bytesWritten, pullInto);
    if (pullInto.readerType === "none") {
      byteControllerEnqueueDetachedPullIntoToQueue(c, pullInto);
      const filled = byteControllerProcessPullIntoDescriptorsUsingQueue(c);
      for (let i = 0; i < filled.length; i++) byteControllerCommitPullIntoDescriptor(c.stream, filled[i]);
      return;
    }
    if (pullInto.bytesFilled < pullInto.minimumFill) return;
    byteControllerShiftPendingPullInto(c);
    const remainderSize = pullInto.bytesFilled % pullInto.elementSize;
    if (remainderSize > 0) {
      const end = pullInto.byteOffset + pullInto.bytesFilled;
      byteControllerEnqueueClonedChunkToQueue(c, pullInto.buffer, end - remainderSize, remainderSize);
    }
    pullInto.bytesFilled -= remainderSize;
    const filled = byteControllerProcessPullIntoDescriptorsUsingQueue(c);
    byteControllerCommitPullIntoDescriptor(c.stream, pullInto);
    for (let i = 0; i < filled.length; i++) byteControllerCommitPullIntoDescriptor(c.stream, filled[i]);
  }

  function byteControllerRespondInternal(c, bytesWritten) {
    const first = c.pendingPullIntos[0];
    byteControllerInvalidateBYOBRequest(c);
    const state = c.stream.state;
    if (state === "closed") byteControllerRespondInClosedState(c, first);
    else byteControllerRespondInReadableState(c, bytesWritten, first);
    byteControllerCallPullIfNeeded(c);
  }

  function byteControllerRespondWithNewView(c, view) {
    const first = c.pendingPullIntos[0];
    const state = c.stream.state;
    const parts = viewParts(view);
    if (state === "closed") {
      if (parts.length !== 0) throw new $TypeError("The view's length must be 0 when calling respondWithNewView() on a closed stream.");
    } else if (parts.length === 0) {
      throw new $TypeError("The view's length must be greater than 0 when calling respondWithNewView() on a readable stream.");
    }
    if (first.byteOffset + first.bytesFilled !== parts.offset) throw new $RangeError("The region specified by view does not match byobRequest.");
    if (first.bufferByteLength !== bufferLength(parts.buffer)) throw new $RangeError("The buffer of view has different capacity than byobRequest.");
    if (first.bytesFilled + parts.length > first.byteLength) throw new $RangeError("The region specified by view is larger than byobRequest.");
    const viewByteLength = parts.length;
    first.buffer = transferBuffer(parts.buffer);
    byteControllerRespondInternal(c, viewByteLength);
  }

  function byteControllerShiftPendingPullInto(c) {
    return ArrayShift(c.pendingPullIntos);
  }

  function byteControllerFillHeadPullIntoDescriptor(c, size, pullInto) {
    pullInto.bytesFilled += size;
  }

  function byteControllerShouldCallPull(c) {
    const s = c.stream;
    if (s.state !== "readable") return false;
    if (c.closeRequested) return false;
    if (!c.started) return false;
    if (readableStreamHasDefaultReader(s) && readableStreamGetNumReadRequests(s) > 0) return true;
    if (readableStreamHasBYOBReader(s) && readableStreamGetNumReadIntoRequests(s) > 0) return true;
    const desired = byteControllerGetDesiredSize(c);
    return desired > 0;
  }

  function byteControllerError(c, e) {
    const s = c.stream;
    if (s.state !== "readable") return;
    byteControllerClearPendingPullIntos(c);
    resetQueue(c);
    byteControllerClearAlgorithms(c);
    readableStreamError(s, e);
  }

  // ---- Teeing (section 4.9.1) ---------------------------------------------

  function readableStreamTee(s, cloneForBranch2) {
    if (s.controller.isByte) return byteStreamTee(s);
    return defaultTee(s, cloneForBranch2);
  }

  function defaultTee(s, cloneForBranch2) {
    const reader = readerOf(acquireDefaultReader(s));
    let reading = false;
    let readAgain = false;
    let canceled1 = false;
    let canceled2 = false;
    let reason1;
    let reason2;
    let branch1;
    let branch2;
    const cancelPromise = newPromise();
    const pullAlgorithm = () => {
      if (reading) {
        readAgain = true;
        return resolvedWith(undefined);
      }
      reading = true;
      defaultReaderRead(reader, {
        chunk: (chunk) => {
          queueMicrotaskKept(() => {
            readAgain = false;
            const chunk1 = chunk;
            let chunk2 = chunk;
            if (!canceled2 && cloneForBranch2) {
              try {
                chunk2 = cloneValue(chunk);
              } catch (e) {
                defaultControllerError(branch1.controller, e);
                defaultControllerError(branch2.controller, e);
                cancelPromise.resolve(readableStreamCancel(s, e));
                return;
              }
            }
            if (!canceled1) defaultControllerEnqueue(branch1.controller, chunk1);
            if (!canceled2) defaultControllerEnqueue(branch2.controller, chunk2);
            reading = false;
            if (readAgain) pullAlgorithm();
          });
        },
        close: () => {
          reading = false;
          if (!canceled1) defaultControllerClose(branch1.controller);
          if (!canceled2) defaultControllerClose(branch2.controller);
          if (!canceled1 || !canceled2) cancelPromise.resolve(undefined);
        },
        error: () => {
          reading = false;
        },
      });
      return resolvedWith(undefined);
    };
    const cancel1Algorithm = (reason) => {
      canceled1 = true;
      reason1 = reason;
      if (canceled2) {
        const compositeReason = [reason1, reason2];
        const cancelResult = readableStreamCancel(s, compositeReason);
        cancelPromise.resolve(cancelResult);
      }
      return cancelPromise.promise;
    };
    const cancel2Algorithm = (reason) => {
      canceled2 = true;
      reason2 = reason;
      if (canceled1) {
        const compositeReason = [reason1, reason2];
        const cancelResult = readableStreamCancel(s, compositeReason);
        cancelPromise.resolve(cancelResult);
      }
      return cancelPromise.promise;
    };
    const startAlgorithm = () => undefined;
    branch1 = createReadableStream(startAlgorithm, pullAlgorithm, cancel1Algorithm);
    branch2 = createReadableStream(startAlgorithm, pullAlgorithm, cancel2Algorithm);
    uponPromise(reader.closedPromise.promise, undefined, (r) => {
      defaultControllerError(branch1.controller, r);
      defaultControllerError(branch2.controller, r);
      if (!canceled1 || !canceled2) cancelPromise.resolve(undefined);
    });
    return [branch1, branch2];
  }

  function byteStreamTee(s) {
    let reader = readerOf(acquireDefaultReader(s));
    let reading = false;
    let readAgainForBranch1 = false;
    let readAgainForBranch2 = false;
    let canceled1 = false;
    let canceled2 = false;
    let reason1;
    let reason2;
    let branch1;
    let branch2;
    const cancelPromise = newPromise();
    const forwardReaderError = (thisReader) => {
      uponPromise(thisReader.closedPromise.promise, undefined, (r) => {
        if (thisReader !== reader) return;
        byteControllerError(branch1.controller, r);
        byteControllerError(branch2.controller, r);
        if (!canceled1 || !canceled2) cancelPromise.resolve(undefined);
      });
    };
    const pullWithDefaultReader = () => {
      if (reader.kind === "byob") {
        byobReaderRelease(reader);
        reader = readerOf(acquireDefaultReader(s));
        forwardReaderError(reader);
      }
      defaultReaderRead(reader, {
        chunk: (chunk) => {
          queueMicrotaskKept(() => {
            readAgainForBranch1 = false;
            readAgainForBranch2 = false;
            const chunk1 = chunk;
            let chunk2 = chunk;
            if (!canceled1 && !canceled2) {
              try {
                chunk2 = cloneAsUint8Array(chunk);
              } catch (e) {
                byteControllerError(branch1.controller, e);
                byteControllerError(branch2.controller, e);
                cancelPromise.resolve(readableStreamCancel(s, e));
                return;
              }
            }
            if (!canceled1) byteControllerEnqueue(branch1.controller, chunk1);
            if (!canceled2) byteControllerEnqueue(branch2.controller, chunk2);
            reading = false;
            if (readAgainForBranch1) pull1Algorithm();
            else if (readAgainForBranch2) pull2Algorithm();
          });
        },
        close: () => {
          reading = false;
          if (!canceled1) byteControllerClose(branch1.controller);
          if (!canceled2) byteControllerClose(branch2.controller);
          if (branch1.controller.pendingPullIntos.length > 0) byteControllerRespond(branch1.controller, 0);
          if (branch2.controller.pendingPullIntos.length > 0) byteControllerRespond(branch2.controller, 0);
          if (!canceled1 || !canceled2) cancelPromise.resolve(undefined);
        },
        error: () => {
          reading = false;
        },
      });
    };
    const pullWithBYOBReader = (view, forBranch2) => {
      if (reader.kind === "default") {
        defaultReaderRelease(reader);
        reader = byobReaderOf(acquireBYOBReader(s));
        forwardReaderError(reader);
      }
      const byobBranch = forBranch2 ? branch2 : branch1;
      const otherBranch = forBranch2 ? branch1 : branch2;
      byobReaderRead(reader, view, 1, {
        chunk: (chunk) => {
          queueMicrotaskKept(() => {
            readAgainForBranch1 = false;
            readAgainForBranch2 = false;
            const byobCanceled = forBranch2 ? canceled2 : canceled1;
            const otherCanceled = forBranch2 ? canceled1 : canceled2;
            if (!otherCanceled) {
              let clonedChunk;
              try {
                clonedChunk = cloneAsUint8Array(chunk);
              } catch (e) {
                byteControllerError(byobBranch.controller, e);
                byteControllerError(otherBranch.controller, e);
                cancelPromise.resolve(readableStreamCancel(s, e));
                return;
              }
              if (!byobCanceled) byteControllerRespondWithNewView(byobBranch.controller, chunk);
              byteControllerEnqueue(otherBranch.controller, clonedChunk);
            } else if (!byobCanceled) {
              byteControllerRespondWithNewView(byobBranch.controller, chunk);
            }
            reading = false;
            if (readAgainForBranch1) pull1Algorithm();
            else if (readAgainForBranch2) pull2Algorithm();
          });
        },
        close: (chunk) => {
          reading = false;
          const byobCanceled = forBranch2 ? canceled2 : canceled1;
          const otherCanceled = forBranch2 ? canceled1 : canceled2;
          if (!byobCanceled) byteControllerClose(byobBranch.controller);
          if (!otherCanceled) byteControllerClose(otherBranch.controller);
          if (chunk !== undefined) {
            if (!byobCanceled) byteControllerRespondWithNewView(byobBranch.controller, chunk);
            if (!otherCanceled && otherBranch.controller.pendingPullIntos.length > 0) {
              byteControllerRespond(otherBranch.controller, 0);
            }
          }
          if (!byobCanceled || !otherCanceled) cancelPromise.resolve(undefined);
        },
        error: () => {
          reading = false;
        },
      });
    };
    const pull1Algorithm = () => {
      if (reading) {
        readAgainForBranch1 = true;
        return resolvedWith(undefined);
      }
      reading = true;
      const byobRequest = byteControllerGetBYOBRequest(branch1.controller);
      if (byobRequest === null) pullWithDefaultReader();
      else pullWithBYOBReader(byobRequestOf(byobRequest).view, false);
      return resolvedWith(undefined);
    };
    const pull2Algorithm = () => {
      if (reading) {
        readAgainForBranch2 = true;
        return resolvedWith(undefined);
      }
      reading = true;
      const byobRequest = byteControllerGetBYOBRequest(branch2.controller);
      if (byobRequest === null) pullWithDefaultReader();
      else pullWithBYOBReader(byobRequestOf(byobRequest).view, true);
      return resolvedWith(undefined);
    };
    const cancel1Algorithm = (reason) => {
      canceled1 = true;
      reason1 = reason;
      if (canceled2) cancelPromise.resolve(readableStreamCancel(s, [reason1, reason2]));
      return cancelPromise.promise;
    };
    const cancel2Algorithm = (reason) => {
      canceled2 = true;
      reason2 = reason;
      if (canceled1) cancelPromise.resolve(readableStreamCancel(s, [reason1, reason2]));
      return cancelPromise.promise;
    };
    const startAlgorithm = () => undefined;
    branch1 = createReadableByteStream(startAlgorithm, pull1Algorithm, cancel1Algorithm);
    branch2 = createReadableByteStream(startAlgorithm, pull2Algorithm, cancel2Algorithm);
    forwardReaderError(reader);
    return [branch1, branch2];
  }

  // ---- Async iteration (section 4.2.5) -------------------------------------

  const ITERATOR_STATE = new $WeakMap();

  const ReadableStreamAsyncIteratorPrototype = ObjectCreate(AsyncIteratorPrototype);
  defineProperty(ReadableStreamAsyncIteratorPrototype, "next", {
    value: function next() {
      const it = WeakMapGet(ITERATOR_STATE, this);
      if (it === undefined) return rejectedWith(new $TypeError("Illegal invocation"));
      const nextSteps = () => {
        if (it.finished) return resolvedWith(iterResult(undefined, true));
        const p = iteratorNext(it);
        it.ongoing = p;
        return p;
      };
      it.ongoing = it.ongoing === undefined
        ? nextSteps()
        : transformPromise(it.ongoing, nextSteps, nextSteps);
      return it.ongoing;
    },
    writable: true,
    configurable: true,
    enumerable: true,
  });
  const iteratorReturnMethod = {
    return(value) {
      const it = WeakMapGet(ITERATOR_STATE, this);
      if (it === undefined) return rejectedWith(new $TypeError("Illegal invocation"));
      const returnSteps = () => {
        if (it.finished) return resolvedWith(iterResult(value, true));
        it.finished = true;
        return iteratorReturn(it, value);
      };
      it.ongoing = it.ongoing === undefined
        ? returnSteps()
        : transformPromise(it.ongoing, returnSteps, returnSteps);
      return transformPromise(it.ongoing, () => iterResult(value, true));
    },
  }.return;
  defineProperty(ReadableStreamAsyncIteratorPrototype, "return", {
    value: iteratorReturnMethod,
    writable: true,
    configurable: true,
    enumerable: true,
  });
  defineProperty(ReadableStreamAsyncIteratorPrototype, toStringTagSymbol, {
    value: "ReadableStream AsyncIterator",
    configurable: true,
  });

  function newAsyncIterator(s, preventCancel) {
    const reader = readerOf(acquireDefaultReader(s));
    const iterator = ObjectCreate(ReadableStreamAsyncIteratorPrototype);
    WeakMapSet(ITERATOR_STATE, iterator, { reader, preventCancel, ongoing: undefined, finished: false });
    return iterator;
  }

  function iteratorNext(it) {
    const reader = it.reader;
    const p = newPromise();
    defaultReaderRead(reader, {
      chunk: (chunk) => p.resolve(iterResult(chunk, false)),
      close: () => {
        defaultReaderRelease(reader);
        it.finished = true;
        p.resolve(iterResult(undefined, true));
      },
      error: (e) => {
        defaultReaderRelease(reader);
        it.finished = true;
        p.reject(e);
      },
    });
    return p.promise;
  }

  function iteratorReturn(it, arg) {
    const reader = it.reader;
    if (!it.preventCancel) {
      const result = readerGenericCancel(reader, arg);
      defaultReaderRelease(reader);
      return result;
    }
    defaultReaderRelease(reader);
    return resolvedWith(undefined);
  }

  // ---- ReadableStream.from (section 4.9.3) ----------------------------------

  function getAsyncIterator(obj) {
    if (!isObject(obj)) throw new $TypeError("ReadableStream.from() takes an async iterable or iterable object.");
    const asyncMethod = obj === null || obj === undefined ? undefined : obj[asyncIteratorSymbol];
    if (asyncMethod !== undefined && asyncMethod !== null) {
      if (typeof asyncMethod !== "function") throw new $TypeError("The object's Symbol.asyncIterator is not callable.");
      const iterator = ReflectApply(asyncMethod, obj, []);
      if (!isObject(iterator)) throw new $TypeError("The async iterator is not an object.");
      return { iterator, next: iterator.next, sync: false };
    }
    const syncMethod = obj === null || obj === undefined ? undefined : obj[iteratorSymbol];
    if (syncMethod === undefined || syncMethod === null) {
      throw new $TypeError("The object is not async iterable.");
    }
    if (typeof syncMethod !== "function") throw new $TypeError("The object's Symbol.iterator is not callable.");
    const iterator = ReflectApply(syncMethod, obj, []);
    if (!isObject(iterator)) throw new $TypeError("The iterator is not an object.");
    return { iterator, next: iterator.next, sync: true };
  }

  function iteratorStep(record) {
    const result = ReflectApply(record.next, record.iterator, []);
    if (record.sync) {
      if (!isObject(result)) throw new $TypeError("The iterator's result is not an object.");
      const done = !!result.done;
      return transformPromise(resolvedWith(result.value), (value) => ({ value, done }));
    }
    return result;
  }

  function readableStreamFromIterable(asyncIterable) {
    let s;
    const record = getAsyncIterator(asyncIterable);
    const startAlgorithm = () => undefined;
    const pullAlgorithm = () => {
      let nextResult;
      try {
        nextResult = iteratorStep(record);
      } catch (e) {
        return rejectedWith(e);
      }
      const nextPromise = resolvedWith(nextResult);
      return transformPromise(nextPromise, (iterResultValue) => {
        if (!isObject(iterResultValue)) throw new $TypeError("The iterator's result is not an object.");
        if (iterResultValue.done) {
          defaultControllerClose(s.controller);
        } else {
          defaultControllerEnqueue(s.controller, iterResultValue.value);
        }
      });
    };
    const cancelAlgorithm = (reason) => {
      const iterator = record.iterator;
      let returnMethod;
      try {
        returnMethod = iterator.return;
      } catch (e) {
        return rejectedWith(e);
      }
      if (returnMethod === undefined || returnMethod === null) return resolvedWith(undefined);
      let returnResult;
      try {
        returnResult = ReflectApply(returnMethod, iterator, [reason]);
      } catch (e) {
        return rejectedWith(e);
      }
      return transformPromise(resolvedWith(returnResult), (r) => {
        if (!isObject(r)) throw new $TypeError("The iterator's return result is not an object.");
        return undefined;
      });
    };
    s = createReadableStream(startAlgorithm, pullAlgorithm, cancelAlgorithm, 0);
    return s.stream;
  }

  // ---- WritableStream (section 5) --------------------------------------------

  let writableOf;
  let isWritableStream;
  let writableControllerOf;
  let writerOf;
  let isWriter;

  class WritableStream {
    #w;

    static {
      writableOf = (stream) => {
        if (isObject(stream) && #w in stream) return stream.#w;
        throw illegalInvocation();
      };
      isWritableStream = (value) => isObject(value) && #w in value;
    }

    constructor(underlyingSink = undefined, strategy = undefined) {
      if (underlyingSink === BARE && strategy === BARE) {
        this.#w = newWritableState(this);
        return;
      }
      if (underlyingSink === null) {
        throw new $TypeError("Failed to construct 'WritableStream': The provided value is not of type 'object'.");
      }
      const strategyDict = queuingStrategyDict(strategy);
      const sinkDict = underlyingSinkDict(underlyingSink);
      if (sinkDict.type !== undefined) throw new $RangeError("Invalid type is specified.");
      const w = newWritableState(this);
      this.#w = w;
      const sizeAlgorithm = extractSizeAlgorithm(strategyDict);
      const hwm = extractHighWaterMark(strategyDict, 1);
      setUpWritableControllerFromSink(w, underlyingSink, sinkDict, hwm, sizeAlgorithm);
    }

    get locked() {
      return writableIsLocked(writableOf(this));
    }

    abort(reason = undefined) {
      let w;
      try {
        w = writableOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (writableIsLocked(w)) return rejectedWith(new $TypeError("Cannot abort a locked stream."));
      return writableStreamAbort(w, reason);
    }

    close() {
      let w;
      try {
        w = writableOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (writableIsLocked(w)) return rejectedWith(new $TypeError("Cannot close a locked stream."));
      if (writableCloseQueuedOrInFlight(w)) return rejectedWith(new $TypeError("The stream is already closing."));
      return writableStreamClose(w);
    }

    getWriter() {
      return acquireWriter(writableOf(this));
    }
  }

  function underlyingSinkDict(sink) {
    const o = dictionaryOf(sink, "UnderlyingSink");
    const d = { abort: undefined, close: undefined, start: undefined, type: undefined, write: undefined };
    if (o === null) return d;
    const abort = o.abort;
    if (abort !== undefined) d.abort = callable(abort, "abort", "UnderlyingSink");
    const close = o.close;
    if (close !== undefined) d.close = callable(close, "close", "UnderlyingSink");
    const start = o.start;
    if (start !== undefined) d.start = callable(start, "start", "UnderlyingSink");
    d.type = o.type;
    const write = o.write;
    if (write !== undefined) d.write = callable(write, "write", "UnderlyingSink");
    return d;
  }

  function newWritableState(stream) {
    return {
      stream,
      state: "writable",
      storedError: undefined,
      writer: undefined,
      controller: undefined,
      inFlightWriteRequest: undefined,
      closeRequest: undefined,
      inFlightCloseRequest: undefined,
      pendingAbortRequest: undefined,
      writeRequests: [],
      backpressure: false,
    };
  }

  function writableIsLocked(w) {
    return w.writer !== undefined;
  }

  function createWritableStream(startAlgorithm, writeAlgorithm, closeAlgorithm, abortAlgorithm, highWaterMark = 1, sizeAlgorithm = () => 1) {
    const w = writableOf(new WritableStream(BARE, BARE));
    const c = newWritableController();
    setUpWritableController(w, c, startAlgorithm, writeAlgorithm, closeAlgorithm, abortAlgorithm, highWaterMark, sizeAlgorithm);
    return w;
  }

  function writableStreamAbort(w, reason) {
    if (w.state === "closed" || w.state === "errored") return resolvedWith(undefined);
    w.controller.abortSignalController.abort(reason);
    const state = w.state;
    if (state === "closed" || state === "errored") return resolvedWith(undefined);
    if (w.pendingAbortRequest !== undefined) return w.pendingAbortRequest.promise.promise;
    let wasAlreadyErroring = false;
    if (state === "erroring") {
      wasAlreadyErroring = true;
      reason = undefined;
    }
    const promise = newPromise();
    w.pendingAbortRequest = { promise, reason, wasAlreadyErroring };
    if (!wasAlreadyErroring) writableStreamStartErroring(w, reason);
    return promise.promise;
  }

  function writableStreamClose(w) {
    const state = w.state;
    if (state === "closed" || state === "errored") {
      return rejectedWith(new $TypeError("The stream is closed or errored."));
    }
    const promise = newPromise();
    w.closeRequest = promise;
    const writer = w.writer;
    if (writer !== undefined && w.backpressure && state === "writable") writer.readyPromise.resolve(undefined);
    writableControllerClose(w.controller);
    return promise.promise;
  }

  function writableStreamAddWriteRequest(w) {
    const promise = newPromise();
    ArrayPush(w.writeRequests, promise);
    return promise.promise;
  }

  function writableStreamDealWithRejection(w, error) {
    if (w.state === "writable") {
      writableStreamStartErroring(w, error);
      return;
    }
    writableStreamFinishErroring(w);
  }

  function writableStreamFinishErroring(w) {
    w.state = "errored";
    w.controller.errorSteps();
    const storedError = w.storedError;
    const requests = w.writeRequests;
    w.writeRequests = [];
    for (let i = 0; i < requests.length; i++) requests[i].reject(storedError);
    if (w.pendingAbortRequest === undefined) {
      writableStreamRejectCloseAndClosedPromiseIfNeeded(w);
      return;
    }
    const abortRequest = w.pendingAbortRequest;
    w.pendingAbortRequest = undefined;
    if (abortRequest.wasAlreadyErroring) {
      abortRequest.promise.reject(storedError);
      writableStreamRejectCloseAndClosedPromiseIfNeeded(w);
      return;
    }
    const promise = w.controller.abortSteps(abortRequest.reason);
    uponPromise(promise, () => {
      abortRequest.promise.resolve(undefined);
      writableStreamRejectCloseAndClosedPromiseIfNeeded(w);
    }, (reason) => {
      abortRequest.promise.reject(reason);
      writableStreamRejectCloseAndClosedPromiseIfNeeded(w);
    });
  }

  function writableStreamFinishInFlightClose(w) {
    w.inFlightCloseRequest.resolve(undefined);
    w.inFlightCloseRequest = undefined;
    const state = w.state;
    if (state === "erroring") {
      w.storedError = undefined;
      if (w.pendingAbortRequest !== undefined) {
        w.pendingAbortRequest.promise.resolve(undefined);
        w.pendingAbortRequest = undefined;
      }
    }
    w.state = "closed";
    const writer = w.writer;
    if (writer !== undefined) writer.closedPromise.resolve(undefined);
  }

  function writableStreamFinishInFlightCloseWithError(w, error) {
    w.inFlightCloseRequest.reject(error);
    w.inFlightCloseRequest = undefined;
    if (w.pendingAbortRequest !== undefined) {
      w.pendingAbortRequest.promise.reject(error);
      w.pendingAbortRequest = undefined;
    }
    writableStreamDealWithRejection(w, error);
  }

  function writableStreamFinishInFlightWrite(w) {
    w.inFlightWriteRequest.resolve(undefined);
    w.inFlightWriteRequest = undefined;
  }

  function writableStreamFinishInFlightWriteWithError(w, error) {
    w.inFlightWriteRequest.reject(error);
    w.inFlightWriteRequest = undefined;
    writableStreamDealWithRejection(w, error);
  }

  function writableHasOperationMarkedInFlight(w) {
    return w.inFlightWriteRequest !== undefined || w.inFlightCloseRequest !== undefined;
  }

  function writableStreamMarkCloseRequestInFlight(w) {
    w.inFlightCloseRequest = w.closeRequest;
    w.closeRequest = undefined;
  }

  function writableStreamMarkFirstWriteRequestInFlight(w) {
    w.inFlightWriteRequest = ArrayShift(w.writeRequests);
  }

  function writableStreamRejectCloseAndClosedPromiseIfNeeded(w) {
    if (w.closeRequest !== undefined) {
      w.closeRequest.reject(w.storedError);
      w.closeRequest = undefined;
    }
    const writer = w.writer;
    if (writer !== undefined) {
      writer.closedPromise.reject(w.storedError);
      setHandled(writer.closedPromise.promise);
    }
  }

  function writableStreamStartErroring(w, reason) {
    const controller = w.controller;
    w.state = "erroring";
    w.storedError = reason;
    const writer = w.writer;
    if (writer !== undefined) writerEnsureReadyPromiseRejected(writer, reason);
    if (!writableHasOperationMarkedInFlight(w) && controller.started) writableStreamFinishErroring(w);
  }

  function writableStreamUpdateBackpressure(w, backpressure) {
    const writer = w.writer;
    if (writer !== undefined && backpressure !== w.backpressure) {
      if (backpressure) {
        writer.readyPromise = newPromise();
      } else {
        writer.readyPromise.resolve(undefined);
      }
    }
    w.backpressure = backpressure;
  }

  function writableCloseQueuedOrInFlight(w) {
    return w.closeRequest !== undefined || w.inFlightCloseRequest !== undefined;
  }

  // ---- The writer (section 5.3) -----------------------------------------------

  function newWriterState() {
    return { stream: undefined, readyPromise: undefined, closedPromise: undefined, object: undefined };
  }

  class WritableStreamDefaultWriter {
    #r;

    static {
      writerOf = (writer) => {
        if (isObject(writer) && #r in writer) return writer.#r;
        throw illegalInvocation();
      };
      isWriter = (value) => isObject(value) && #r in value;
    }

    constructor(stream) {
      need(arguments.length, 1, undefined, "WritableStreamDefaultWriter");
      if (!isWritableStream(stream)) {
        throw new $TypeError("Failed to construct 'WritableStreamDefaultWriter': parameter 1 is not of type 'WritableStream'.");
      }
      const w = writableOf(stream);
      if (writableIsLocked(w)) throw new $TypeError("This stream is already locked to a writer.");
      const r = newWriterState();
      r.object = this;
      this.#r = r;
      setUpWriter(r, w);
    }

    get closed() {
      let r;
      try {
        r = writerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      return r.closedPromise.promise;
    }

    get desiredSize() {
      const r = writerOf(this);
      if (r.stream === undefined) throw new $TypeError("The writer has no stream.");
      return writerGetDesiredSize(r);
    }

    get ready() {
      let r;
      try {
        r = writerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      return r.readyPromise.promise;
    }

    abort(reason = undefined) {
      let r;
      try {
        r = writerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (r.stream === undefined) return rejectedWith(new $TypeError("The writer has no stream."));
      return writableStreamAbort(r.stream, reason);
    }

    close() {
      let r;
      try {
        r = writerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      const w = r.stream;
      if (w === undefined) return rejectedWith(new $TypeError("The writer has no stream."));
      if (writableCloseQueuedOrInFlight(w)) return rejectedWith(new $TypeError("The stream is already closing."));
      return writableStreamClose(w);
    }

    releaseLock() {
      const r = writerOf(this);
      if (r.stream === undefined) return;
      writerRelease(r);
    }

    write(chunk = undefined) {
      let r;
      try {
        r = writerOf(this);
      } catch (e) {
        return rejectedWith(e);
      }
      if (r.stream === undefined) return rejectedWith(new $TypeError("The writer has no stream."));
      return writerWrite(r, chunk);
    }
  }

  function acquireWriter(w) {
    return new WritableStreamDefaultWriter(w.stream);
  }

  function setUpWriter(r, w) {
    r.stream = w;
    w.writer = r;
    const state = w.state;
    if (state === "writable") {
      r.readyPromise = newPromise();
      if (!writableCloseQueuedOrInFlight(w) && w.backpressure) {
        // pending
      } else {
        r.readyPromise.resolve(undefined);
      }
      r.closedPromise = newPromise();
    } else if (state === "erroring") {
      r.readyPromise = newPromise();
      r.readyPromise.reject(w.storedError);
      setHandled(r.readyPromise.promise);
      r.closedPromise = newPromise();
    } else if (state === "closed") {
      r.readyPromise = newPromise();
      r.readyPromise.resolve(undefined);
      r.closedPromise = newPromise();
      r.closedPromise.resolve(undefined);
    } else {
      const storedError = w.storedError;
      r.readyPromise = newPromise();
      r.readyPromise.reject(storedError);
      setHandled(r.readyPromise.promise);
      r.closedPromise = newPromise();
      r.closedPromise.reject(storedError);
      setHandled(r.closedPromise.promise);
    }
  }

  function writerCloseWithErrorPropagation(r) {
    const w = r.stream;
    const state = w.state;
    if (writableCloseQueuedOrInFlight(w) || state === "closed") return resolvedWith(undefined);
    if (state === "errored") return rejectedWith(w.storedError);
    return writableStreamClose(w);
  }

  function writerEnsureClosedPromiseRejected(r, error) {
    r.closedPromise = rejectedRecord(r.closedPromise, error);
  }

  function writerEnsureReadyPromiseRejected(r, error) {
    r.readyPromise = rejectedRecord(r.readyPromise, error);
  }

  // A promise record rejected with `error`: the pending one rejected, or
  // a new one in place of one already settled.
  function rejectedRecord(record, error) {
    if (!record.settled) {
      record.reject(error);
      setHandled(record.promise);
      return record;
    }
    const fresh = newPromise();
    fresh.reject(error);
    setHandled(fresh.promise);
    return fresh;
  }

  function writerGetDesiredSize(r) {
    const w = r.stream;
    const state = w.state;
    if (state === "errored" || state === "erroring") return null;
    if (state === "closed") return 0;
    return writableControllerGetDesiredSize(w.controller);
  }

  function writerRelease(r) {
    const w = r.stream;
    const releasedError = new $TypeError("The writer was released.");
    writerEnsureReadyPromiseRejected(r, releasedError);
    writerEnsureClosedPromiseRejected(r, releasedError);
    w.writer = undefined;
    r.stream = undefined;
  }

  function writerWrite(r, chunk) {
    const w = r.stream;
    const controller = w.controller;
    const chunkSize = writableControllerGetChunkSize(controller, chunk);
    if (w !== r.stream) return rejectedWith(new $TypeError("The writer was released."));
    const state = w.state;
    if (state === "errored") return rejectedWith(w.storedError);
    if (writableCloseQueuedOrInFlight(w) || state === "closed") {
      return rejectedWith(new $TypeError("The stream is closing or closed."));
    }
    if (state === "erroring") return rejectedWith(w.storedError);
    const promise = writableStreamAddWriteRequest(w);
    writableControllerWrite(controller, chunk, chunkSize);
    return promise;
  }

  // ---- The writable controller (section 5.4) --------------------------------

  const CLOSE_SENTINEL = { __proto__: null };

  function newWritableController() {
    const c = {
      stream: undefined,
      queue: [],
      queueTotalSize: 0,
      started: false,
      strategyHWM: 0,
      strategySizeAlgorithm: undefined,
      writeAlgorithm: undefined,
      closeAlgorithm: undefined,
      abortAlgorithm: undefined,
      abortSignalController: undefined,
      object: undefined,
    };
    c.object = new WritableStreamDefaultController(KEY, c);
    c.abortSteps = (reason) => {
      const result = c.abortAlgorithm(reason);
      writableControllerClearAlgorithms(c);
      return result;
    };
    c.errorSteps = () => {
      resetQueue(c);
    };
    return c;
  }

  class WritableStreamDefaultController {
    #c;

    static {
      writableControllerOf = (controller) => {
        if (isObject(controller) && #c in controller) return controller.#c;
        throw illegalInvocation();
      };
    }

    constructor(key, c) {
      if (key !== KEY) throw illegalConstructor("WritableStreamDefaultController");
      this.#c = c;
    }

    get signal() {
      return writableControllerOf(this).abortSignalController.signal;
    }

    error(e = undefined) {
      const c = writableControllerOf(this);
      if (c.stream.state !== "writable") return;
      writableControllerError(c, e);
    }
  }

  function setUpWritableController(w, c, startAlgorithm, writeAlgorithm, closeAlgorithm, abortAlgorithm, highWaterMark, sizeAlgorithm) {
    c.stream = w;
    w.controller = c;
    resetQueue(c);
    c.abortSignalController = newAbortController();
    c.started = false;
    c.strategySizeAlgorithm = sizeAlgorithm;
    c.strategyHWM = highWaterMark;
    c.writeAlgorithm = writeAlgorithm;
    c.closeAlgorithm = closeAlgorithm;
    c.abortAlgorithm = abortAlgorithm;
    const backpressure = writableControllerGetBackpressure(c);
    writableStreamUpdateBackpressure(w, backpressure);
    const startResult = startAlgorithm();
    uponPromise(resolvedWith(startResult), () => {
      c.started = true;
      writableControllerAdvanceQueueIfNeeded(c);
    }, (r) => {
      c.started = true;
      writableStreamDealWithRejection(w, r);
    });
  }

  function setUpWritableControllerFromSink(w, sink, dict, highWaterMark, sizeAlgorithm) {
    const c = newWritableController();
    let startAlgorithm = () => undefined;
    let writeAlgorithm = () => resolvedWith(undefined);
    let closeAlgorithm = () => resolvedWith(undefined);
    let abortAlgorithm = () => resolvedWith(undefined);
    if (dict.start !== undefined) startAlgorithm = () => ReflectApply(dict.start, sink, [c.object]);
    if (dict.write !== undefined) writeAlgorithm = (chunk) => promiseCall(dict.write, sink, [chunk, c.object]);
    if (dict.close !== undefined) closeAlgorithm = () => promiseCall(dict.close, sink, []);
    if (dict.abort !== undefined) abortAlgorithm = (reason) => promiseCall(dict.abort, sink, [reason]);
    setUpWritableController(w, c, startAlgorithm, writeAlgorithm, closeAlgorithm, abortAlgorithm, highWaterMark, sizeAlgorithm);
  }

  function writableControllerAdvanceQueueIfNeeded(c) {
    const w = c.stream;
    if (!c.started) return;
    if (w.inFlightWriteRequest !== undefined) return;
    const state = w.state;
    if (state === "erroring") {
      writableStreamFinishErroring(w);
      return;
    }
    if (c.queue.length === 0) return;
    const value = peekQueueValue(c);
    if (value === CLOSE_SENTINEL) writableControllerProcessClose(c);
    else writableControllerProcessWrite(c, value);
  }

  function writableControllerClearAlgorithms(c) {
    c.writeAlgorithm = undefined;
    c.closeAlgorithm = undefined;
    c.abortAlgorithm = undefined;
    c.strategySizeAlgorithm = undefined;
  }

  function writableControllerClose(c) {
    enqueueValueWithSize(c, CLOSE_SENTINEL, 0);
    writableControllerAdvanceQueueIfNeeded(c);
  }

  function writableControllerError(c, error) {
    const w = c.stream;
    writableControllerClearAlgorithms(c);
    writableStreamStartErroring(w, error);
  }

  function writableControllerErrorIfNeeded(c, error) {
    if (c.stream.state === "writable") writableControllerError(c, error);
  }

  function writableControllerGetBackpressure(c) {
    return writableControllerGetDesiredSize(c) <= 0;
  }

  function writableControllerGetChunkSize(c, chunk) {
    if (c.strategySizeAlgorithm === undefined) return 1;
    try {
      return c.strategySizeAlgorithm(chunk);
    } catch (e) {
      writableControllerErrorIfNeeded(c, e);
      return 1;
    }
  }

  function writableControllerGetDesiredSize(c) {
    return c.strategyHWM - c.queueTotalSize;
  }

  function writableControllerProcessClose(c) {
    const w = c.stream;
    writableStreamMarkCloseRequestInFlight(w);
    dequeueValue(c);
    const sinkClosePromise = c.closeAlgorithm();
    writableControllerClearAlgorithms(c);
    uponPromise(sinkClosePromise, () => {
      writableStreamFinishInFlightClose(w);
    }, (reason) => {
      writableStreamFinishInFlightCloseWithError(w, reason);
    });
  }

  function writableControllerProcessWrite(c, chunk) {
    const w = c.stream;
    writableStreamMarkFirstWriteRequestInFlight(w);
    const sinkWritePromise = c.writeAlgorithm(chunk);
    uponPromise(sinkWritePromise, () => {
      writableStreamFinishInFlightWrite(w);
      const state = w.state;
      dequeueValue(c);
      if (!writableCloseQueuedOrInFlight(w) && state === "writable") {
        const backpressure = writableControllerGetBackpressure(c);
        writableStreamUpdateBackpressure(w, backpressure);
      }
      writableControllerAdvanceQueueIfNeeded(c);
    }, (reason) => {
      if (w.state === "writable") writableControllerClearAlgorithms(c);
      writableStreamFinishInFlightWriteWithError(w, reason);
    });
  }

  function writableControllerWrite(c, chunk, chunkSize) {
    try {
      enqueueValueWithSize(c, chunk, chunkSize);
    } catch (e) {
      writableControllerErrorIfNeeded(c, e);
      return;
    }
    const w = c.stream;
    if (!writableCloseQueuedOrInFlight(w) && w.state === "writable") {
      const backpressure = writableControllerGetBackpressure(c);
      writableStreamUpdateBackpressure(w, backpressure);
    }
    writableControllerAdvanceQueueIfNeeded(c);
  }

  // ---- Piping (section 4.9.2) --------------------------------------------------

  function readableStreamPipeTo(source, dest, preventClose, preventAbort, preventCancel, signal) {
    const reader = readerOf(acquireDefaultReader(source));
    const writer = writerOf(acquireWriter(dest));
    source.disturbed = true;
    let shuttingDown = false;
    let currentWrite = resolvedWith(undefined);
    const promise = newPromise();
    let abortAlgorithm;
    if (signal !== undefined) {
      abortAlgorithm = () => {
        const error = signalOf(signal).reason;
        const actions = [];
        if (!preventAbort) {
          ArrayPush(actions, () => {
            if (dest.state === "writable") return writableStreamAbort(dest, error);
            return resolvedWith(undefined);
          });
        }
        if (!preventCancel) {
          ArrayPush(actions, () => {
            if (source.state === "readable") return readableStreamCancel(source, error);
            return resolvedWith(undefined);
          });
        }
        shutdownWithAction(() => promiseAll(actions), true, error);
      };
      if (signalOf(signal).aborted) {
        abortAlgorithm();
        return promise.promise;
      }
      ArrayPush(signalOf(signal).algorithms, abortAlgorithm);
    }

    function promiseAll(actions) {
      const results = [];
      for (let i = 0; i < actions.length; i++) ArrayPush(results, actions[i]());
      const all = newPromise();
      let remaining = results.length;
      if (remaining === 0) {
        all.resolve(undefined);
        return all.promise;
      }
      let rejected = false;
      for (let i = 0; i < results.length; i++) {
        uponPromise(results[i], () => {
          remaining--;
          if (remaining === 0 && !rejected) all.resolve(undefined);
        }, (e) => {
          if (!rejected) {
            rejected = true;
            all.reject(e);
          }
        });
      }
      return all.promise;
    }

    function pipeStep() {
      if (shuttingDown) return resolvedWith(true);
      return transformPromise(writer.readyPromise.promise, () => {
        const p = newPromise();
        defaultReaderRead(reader, {
          chunk: (chunk) => {
            currentWrite = transformPromise(writerWrite(writer, chunk), undefined, () => {});
            p.resolve(false);
          },
          close: () => p.resolve(true),
          error: (e) => p.reject(e),
        });
        return p.promise;
      });
    }

    function pipeLoop() {
      const loop = newPromise();
      const next = (done) => {
        if (done) {
          loop.resolve(undefined);
          return;
        }
        uponPromise(pipeStep(), next, (e) => loop.reject(e));
      };
      next(false);
      return loop.promise;
    }

    // Errors must be propagated forward.
    isOrBecomesErrored(source, reader.closedPromise.promise, (storedError) => {
      if (!preventAbort) shutdownWithAction(() => writableStreamAbort(dest, storedError), true, storedError);
      else shutdown(true, storedError);
    });
    // Errors must be propagated backward.
    isOrBecomesErrored(dest, writer.closedPromise.promise, (storedError) => {
      if (!preventCancel) shutdownWithAction(() => readableStreamCancel(source, storedError), true, storedError);
      else shutdown(true, storedError);
    });
    // Closing must be propagated forward.
    isOrBecomesClosed(source, reader.closedPromise.promise, () => {
      if (!preventClose) shutdownWithAction(() => writerCloseWithErrorPropagation(writer));
      else shutdown();
    });
    // Closing must be propagated backward.
    if (writableCloseQueuedOrInFlight(dest) || dest.state === "closed") {
      const destClosed = new $TypeError("The destination writable stream closed before all data could be piped to it.");
      if (!preventCancel) shutdownWithAction(() => readableStreamCancel(source, destClosed), true, destClosed);
      else shutdown(true, destClosed);
    }

    setHandled(pipeLoop());

    function waitForWritesToFinish() {
      const oldCurrentWrite = currentWrite;
      return transformPromise(currentWrite, () => (oldCurrentWrite !== currentWrite ? waitForWritesToFinish() : undefined));
    }

    function isOrBecomesErrored(stream, closedPromise, action) {
      if (stream.state === "errored") action(stream.storedError);
      else uponPromise(closedPromise, undefined, action);
    }

    function isOrBecomesClosed(stream, closedPromise, action) {
      if (stream.state === "closed") action();
      else uponPromise(closedPromise, action, undefined);
    }

    function shutdownWithAction(action, originalIsError, originalError) {
      if (shuttingDown) return;
      shuttingDown = true;
      if (dest.state === "writable" && !writableCloseQueuedOrInFlight(dest)) {
        uponPromise(waitForWritesToFinish(), doTheRest);
      } else {
        doTheRest();
      }
      function doTheRest() {
        uponPromise(action(), () => finalize(originalIsError, originalError), (newError) => finalize(true, newError));
      }
    }

    function shutdown(isError, error) {
      if (shuttingDown) return;
      shuttingDown = true;
      if (dest.state === "writable" && !writableCloseQueuedOrInFlight(dest)) {
        uponPromise(waitForWritesToFinish(), () => finalize(isError, error));
      } else {
        finalize(isError, error);
      }
    }

    function finalize(isError, error) {
      writerRelease(writer);
      defaultReaderRelease(reader);
      if (signal !== undefined) {
        const algorithms = signalOf(signal).algorithms;
        for (let i = 0; i < algorithms.length; i++) {
          if (algorithms[i] === abortAlgorithm) {
            algorithms[i] = () => {};
          }
        }
      }
      if (isError) promise.reject(error);
      else promise.resolve(undefined);
    }

    return promise.promise;
  }

  // ---- TransformStream (section 6) --------------------------------------------

  let transformOf;
  let transformControllerOf;

  class TransformStream {
    #t;

    static {
      transformOf = (stream) => {
        if (isObject(stream) && #t in stream) return stream.#t;
        throw illegalInvocation();
      };
    }

    constructor(transformer = undefined, writableStrategy = undefined, readableStrategy = undefined) {
      if (transformer === null) {
        throw new $TypeError("Failed to construct 'TransformStream': The provided value is not of type 'object'.");
      }
      const writableStrategyDict = queuingStrategyDict(writableStrategy);
      const readableStrategyDict = queuingStrategyDict(readableStrategy);
      const transformerDict = transformerDictOf(transformer);
      if (transformerDict.readableType !== undefined) throw new $RangeError("Invalid readableType specified.");
      if (transformerDict.writableType !== undefined) throw new $RangeError("Invalid writableType specified.");
      const readableHighWaterMark = extractHighWaterMark(readableStrategyDict, 0);
      const readableSizeAlgorithm = extractSizeAlgorithm(readableStrategyDict);
      const writableHighWaterMark = extractHighWaterMark(writableStrategyDict, 1);
      const writableSizeAlgorithm = extractSizeAlgorithm(writableStrategyDict);
      const startPromise = newPromise();
      const t = { readable: undefined, writable: undefined, backpressure: undefined, backpressureChangePromise: undefined, controller: undefined, object: this };
      this.#t = t;
      initializeTransformStream(t, startPromise.promise, writableHighWaterMark, writableSizeAlgorithm, readableHighWaterMark, readableSizeAlgorithm);
      setUpTransformControllerFromTransformer(t, transformer, transformerDict);
      if (transformerDict.start !== undefined) {
        startPromise.resolve(ReflectApply(transformerDict.start, transformer, [t.controller.object]));
      } else {
        startPromise.resolve(undefined);
      }
    }

    get readable() {
      return transformOf(this).readable.stream;
    }

    get writable() {
      return transformOf(this).writable.stream;
    }
  }

  function transformerDictOf(transformer) {
    const o = dictionaryOf(transformer, "Transformer");
    const d = { cancel: undefined, flush: undefined, readableType: undefined, start: undefined, transform: undefined, writableType: undefined };
    if (o === null) return d;
    const cancel = o.cancel;
    if (cancel !== undefined) d.cancel = callable(cancel, "cancel", "Transformer");
    const flush = o.flush;
    if (flush !== undefined) d.flush = callable(flush, "flush", "Transformer");
    d.readableType = o.readableType;
    const start = o.start;
    if (start !== undefined) d.start = callable(start, "start", "Transformer");
    const transform = o.transform;
    if (transform !== undefined) d.transform = callable(transform, "transform", "Transformer");
    d.writableType = o.writableType;
    return d;
  }

  function initializeTransformStream(t, startPromise, writableHighWaterMark, writableSizeAlgorithm, readableHighWaterMark, readableSizeAlgorithm) {
    const startAlgorithm = () => startPromise;
    const writeAlgorithm = (chunk) => transformSinkWrite(t, chunk);
    const abortAlgorithm = (reason) => transformSinkAbort(t, reason);
    const closeAlgorithm = () => transformSinkClose(t);
    t.writable = createWritableStream(startAlgorithm, writeAlgorithm, closeAlgorithm, abortAlgorithm, writableHighWaterMark, writableSizeAlgorithm);
    const pullAlgorithm = () => transformSourcePull(t);
    const cancelAlgorithm = (reason) => transformSourceCancel(t, reason);
    t.readable = createReadableStream(startAlgorithm, pullAlgorithm, cancelAlgorithm, readableHighWaterMark, readableSizeAlgorithm);
    t.backpressure = undefined;
    t.backpressureChangePromise = undefined;
    transformSetBackpressure(t, true);
    t.controller = undefined;
  }

  function transformError(t, e) {
    defaultControllerError(t.readable.controller, e);
    transformErrorWritableAndUnblockWrite(t, e);
  }

  function transformErrorWritableAndUnblockWrite(t, e) {
    transformControllerClearAlgorithms(t.controller);
    writableControllerErrorIfNeeded(t.writable.controller, e);
    transformUnblockWrite(t);
  }

  function transformUnblockWrite(t) {
    if (t.backpressure) transformSetBackpressure(t, false);
  }

  function transformSetBackpressure(t, backpressure) {
    if (t.backpressureChangePromise !== undefined) t.backpressureChangePromise.resolve(undefined);
    t.backpressureChangePromise = newPromise();
    t.backpressure = backpressure;
  }

  class TransformStreamDefaultController {
    #c;

    static {
      transformControllerOf = (controller) => {
        if (isObject(controller) && #c in controller) return controller.#c;
        throw illegalInvocation();
      };
    }

    constructor(key, c) {
      if (key !== KEY) throw illegalConstructor("TransformStreamDefaultController");
      this.#c = c;
    }

    get desiredSize() {
      const c = transformControllerOf(this);
      return defaultControllerGetDesiredSize(c.stream.readable.controller);
    }

    enqueue(chunk = undefined) {
      transformControllerEnqueue(transformControllerOf(this), chunk);
    }

    error(reason = undefined) {
      transformError(transformControllerOf(this).stream, reason);
    }

    terminate() {
      transformControllerTerminate(transformControllerOf(this));
    }
  }

  function setUpTransformController(t, c, transformAlgorithm, flushAlgorithm, cancelAlgorithm) {
    c.stream = t;
    t.controller = c;
    c.transformAlgorithm = transformAlgorithm;
    c.flushAlgorithm = flushAlgorithm;
    c.cancelAlgorithm = cancelAlgorithm;
  }

  function newTransformController() {
    const c = { stream: undefined, transformAlgorithm: undefined, flushAlgorithm: undefined, cancelAlgorithm: undefined, finishPromise: undefined, object: undefined };
    c.object = new TransformStreamDefaultController(KEY, c);
    return c;
  }

  function setUpTransformControllerFromTransformer(t, transformer, dict) {
    const c = newTransformController();
    let transformAlgorithm = (chunk) => {
      try {
        transformControllerEnqueue(c, chunk);
        return resolvedWith(undefined);
      } catch (e) {
        return rejectedWith(e);
      }
    };
    let flushAlgorithm = () => resolvedWith(undefined);
    let cancelAlgorithm = () => resolvedWith(undefined);
    if (dict.transform !== undefined) transformAlgorithm = (chunk) => promiseCall(dict.transform, transformer, [chunk, c.object]);
    if (dict.flush !== undefined) flushAlgorithm = () => promiseCall(dict.flush, transformer, [c.object]);
    if (dict.cancel !== undefined) cancelAlgorithm = (reason) => promiseCall(dict.cancel, transformer, [reason]);
    setUpTransformController(t, c, transformAlgorithm, flushAlgorithm, cancelAlgorithm);
  }

  function transformControllerClearAlgorithms(c) {
    c.transformAlgorithm = undefined;
    c.flushAlgorithm = undefined;
    c.cancelAlgorithm = undefined;
  }

  function transformControllerEnqueue(c, chunk) {
    const t = c.stream;
    const readableController = t.readable.controller;
    if (!defaultControllerCanCloseOrEnqueue(readableController)) {
      throw new $TypeError("Readable side is not in a state that permits enqueue.");
    }
    try {
      defaultControllerEnqueue(readableController, chunk);
    } catch (e) {
      transformErrorWritableAndUnblockWrite(t, e);
      throw t.readable.storedError;
    }
    const backpressure = defaultControllerHasBackpressure(readableController);
    if (backpressure !== t.backpressure) transformSetBackpressure(t, true);
  }

  function transformControllerError(c, e) {
    transformError(c.stream, e);
  }

  function transformControllerPerformTransform(c, chunk) {
    const transformPromise_ = c.transformAlgorithm(chunk);
    return transformPromise(transformPromise_, undefined, (r) => {
      transformError(c.stream, r);
      throw r;
    });
  }

  function transformControllerTerminate(c) {
    const t = c.stream;
    defaultControllerClose(t.readable.controller);
    const error = new $TypeError("The transform stream has been terminated.");
    transformErrorWritableAndUnblockWrite(t, error);
  }

  function transformSinkWrite(t, chunk) {
    const c = t.controller;
    if (t.backpressure) {
      const backpressureChangePromise = t.backpressureChangePromise.promise;
      return transformPromise(backpressureChangePromise, () => {
        const writable = t.writable;
        if (writable.state === "erroring") throw writable.storedError;
        return transformControllerPerformTransform(c, chunk);
      });
    }
    return transformControllerPerformTransform(c, chunk);
  }

  function transformSinkAbort(t, reason) {
    const c = t.controller;
    if (c.finishPromise !== undefined) return c.finishPromise.promise;
    const readable = t.readable;
    c.finishPromise = newPromise();
    const cancelPromise = c.cancelAlgorithm(reason);
    transformControllerClearAlgorithms(c);
    uponPromise(cancelPromise, () => {
      if (readable.state === "errored") c.finishPromise.reject(readable.storedError);
      else {
        defaultControllerError(readable.controller, reason);
        c.finishPromise.resolve(undefined);
      }
    }, (r) => {
      defaultControllerError(readable.controller, r);
      c.finishPromise.reject(r);
    });
    return c.finishPromise.promise;
  }

  function transformSinkClose(t) {
    const c = t.controller;
    if (c.finishPromise !== undefined) return c.finishPromise.promise;
    const readable = t.readable;
    c.finishPromise = newPromise();
    const flushPromise = c.flushAlgorithm();
    transformControllerClearAlgorithms(c);
    uponPromise(flushPromise, () => {
      if (readable.state === "errored") c.finishPromise.reject(readable.storedError);
      else {
        defaultControllerClose(readable.controller);
        c.finishPromise.resolve(undefined);
      }
    }, (r) => {
      defaultControllerError(readable.controller, r);
      c.finishPromise.reject(r);
    });
    return c.finishPromise.promise;
  }

  function transformSourceCancel(t, reason) {
    const c = t.controller;
    if (c.finishPromise !== undefined) return c.finishPromise.promise;
    const writable = t.writable;
    c.finishPromise = newPromise();
    const cancelPromise = c.cancelAlgorithm(reason);
    transformControllerClearAlgorithms(c);
    uponPromise(cancelPromise, () => {
      if (writable.state === "errored") c.finishPromise.reject(writable.storedError);
      else {
        writableControllerErrorIfNeeded(writable.controller, reason);
        transformUnblockWrite(t);
        c.finishPromise.resolve(undefined);
      }
    }, (r) => {
      writableControllerErrorIfNeeded(writable.controller, r);
      transformUnblockWrite(t);
      c.finishPromise.reject(r);
    });
    return c.finishPromise.promise;
  }

  function transformSourcePull(t) {
    transformSetBackpressure(t, false);
    return t.backpressureChangePromise.promise;
  }

  // ---- Queuing strategies (section 7) -------------------------------------------

  // Methods, as Web IDL makes them: no constructors, no prototypes.
  const byteLengthSize = {
    size(chunk) {
      return chunk.byteLength;
    },
  }.size;
  const countSize = {
    size() {
      return 1;
    },
  }.size;

  let byteStrategyOf;
  let countStrategyOf;

  function strategyInit(init, iface) {
    if (arguments.length < 1 || init === undefined) {
      throw new $TypeError("Failed to construct '" + iface + "': 1 argument required, but only 0 present.");
    }
    const o = dictionaryOf(init, "QueuingStrategyInit");
    if (o === null) {
      throw new $TypeError("Failed to construct '" + iface + "': Failed to read the 'highWaterMark' property from 'QueuingStrategyInit': Required member is undefined.");
    }
    const hwm = o.highWaterMark;
    if (hwm === undefined) {
      throw new $TypeError("Failed to construct '" + iface + "': Failed to read the 'highWaterMark' property from 'QueuingStrategyInit': Required member is undefined.");
    }
    return unrestrictedDouble(hwm);
  }

  class ByteLengthQueuingStrategy {
    #hwm;

    static {
      byteStrategyOf = (strategy) => {
        if (isObject(strategy) && #hwm in strategy) return strategy.#hwm;
        throw illegalInvocation();
      };
    }

    constructor(init) {
      this.#hwm = strategyInit(init, "ByteLengthQueuingStrategy");
    }

    get highWaterMark() {
      return byteStrategyOf(this);
    }

    get size() {
      byteStrategyOf(this);
      return byteLengthSize;
    }
  }

  class CountQueuingStrategy {
    #hwm;

    static {
      countStrategyOf = (strategy) => {
        if (isObject(strategy) && #hwm in strategy) return strategy.#hwm;
        throw illegalInvocation();
      };
    }

    constructor(init) {
      this.#hwm = strategyInit(init, "CountQueuingStrategy");
    }

    get highWaterMark() {
      return countStrategyOf(this);
    }

    get size() {
      countStrategyOf(this);
      return countSize;
    }
  }

  // ---- TextEncoderStream and TextDecoderStream (Encoding 7.4, 7.5) ---------------

  let encoderStreamOf;
  let decoderStreamOf;

  class TextEncoderStream {
    #e;

    static {
      encoderStreamOf = (stream) => {
        if (isObject(stream) && #e in stream) return stream.#e;
        throw illegalInvocation();
      };
    }

    constructor() {
      const e = { pendingHighSurrogate: null, transform: undefined };
      this.#e = e;
      const encoder = new TextEncoder();
      const transformAlgorithm = (chunk) => {
        try {
          // The chunk as a string, a lone high surrogate at its end kept
          // for the next (Encoding 7.4.3): not str(), which would make it
          // U+FFFD.
          let input = typeof chunk === "symbol" ? str(chunk) : "" + chunk;
          if (e.pendingHighSurrogate !== null) {
            input = e.pendingHighSurrogate + input;
            e.pendingHighSurrogate = null;
          }
          const last = input.length > 0 ? CharCodeAt(input, input.length - 1) : 0;
          if (last >= 0xd800 && last <= 0xdbff) {
            e.pendingHighSurrogate = StringSlice(input, input.length - 1);
            input = StringSlice(input, 0, input.length - 1);
          }
          if (input.length > 0) {
            const bytes = TextEncoderEncode(encoder, input);
            transformControllerEnqueue(e.transform.controller, bytes);
          }
          return resolvedWith(undefined);
        } catch (err) {
          return rejectedWith(err);
        }
      };
      const flushAlgorithm = () => {
        if (e.pendingHighSurrogate !== null) {
          transformControllerEnqueue(e.transform.controller, new $Uint8Array([0xef, 0xbf, 0xbd]));
        }
        return resolvedWith(undefined);
      };
      e.transform = makeTransform(transformAlgorithm, flushAlgorithm);
    }

    get encoding() {
      encoderStreamOf(this);
      return "utf-8";
    }

    get readable() {
      return encoderStreamOf(this).transform.readable.stream;
    }

    get writable() {
      return encoderStreamOf(this).transform.writable.stream;
    }
  }

  class TextDecoderStream {
    #d;

    static {
      decoderStreamOf = (stream) => {
        if (isObject(stream) && #d in stream) return stream.#d;
        throw illegalInvocation();
      };
    }

    constructor(label = "utf-8", options = undefined) {
      const decoder = new TextDecoder(label, options);
      const d = { decoder, transform: undefined };
      this.#d = d;
      const transformAlgorithm = (chunk) => {
        try {
          if (viewParts(chunk) === null && !isArrayBuffer(chunk)) {
            throw new $TypeError("The provided value is not of type '(ArrayBuffer or ArrayBufferView)'.");
          }
          const text = TextDecoderDecode(decoder, chunk, { stream: true });
          if (text !== "") transformControllerEnqueue(d.transform.controller, text);
          return resolvedWith(undefined);
        } catch (err) {
          return rejectedWith(err);
        }
      };
      const flushAlgorithm = () => {
        try {
          const text = TextDecoderDecode(decoder);
          if (text !== "") transformControllerEnqueue(d.transform.controller, text);
          return resolvedWith(undefined);
        } catch (err) {
          return rejectedWith(err);
        }
      };
      d.transform = makeTransform(transformAlgorithm, flushAlgorithm);
    }

    get encoding() {
      return TextDecoderEncoding(decoderStreamOf(this).decoder);
    }

    get fatal() {
      return TextDecoderFatal(decoderStreamOf(this).decoder);
    }

    get ignoreBOM() {
      return TextDecoderIgnoreBOM(decoderStreamOf(this).decoder);
    }

    get readable() {
      return decoderStreamOf(this).transform.readable.stream;
    }

    get writable() {
      return decoderStreamOf(this).transform.writable.stream;
    }
  }

  // A transform stream of the platform's own algorithms (Streams 6.4's
  // "set up"), as the encoding streams make one.
  function makeTransform(transformAlgorithm, flushAlgorithm) {
    const startPromise = newPromise();
    const t = { readable: undefined, writable: undefined, backpressure: undefined, backpressureChangePromise: undefined, controller: undefined, object: undefined };
    initializeTransformStream(t, startPromise.promise, 1, () => 1, 0, () => 1);
    const c = newTransformController();
    const transform = (chunk) => {
      const result = transformAlgorithm(chunk);
      return result;
    };
    setUpTransformController(t, c, transform, flushAlgorithm, () => resolvedWith(undefined));
    startPromise.resolve(undefined);
    return t;
  }

  // ---- What the bootstrap calls: bodies' streams (Fetch 5.3) -------------------

  // A byte stream of `bytes`, all of them, which a body has whole.
  function bodyStream(bytes) {
    let given = false;
    let s;
    const startAlgorithm = () => undefined;
    const pullAlgorithm = () => {
      if (!given) {
        given = true;
        const c = s.controller;
        if (bytes !== null && viewLength(bytes) > 0) {
          byteControllerEnqueue(c, new $Uint8Array(TypedArraySlice(bytes)));
        }
        byteControllerClose(c);
        if (c.pendingPullIntos.length > 0) byteControllerRespond(c, 0);
      }
      return resolvedWith(undefined);
    };
    const cancelAlgorithm = () => resolvedWith(undefined);
    s = createReadableByteStream(startAlgorithm, pullAlgorithm, cancelAlgorithm);
    return s.stream;
  }

  // Every chunk of `stream`, read whole, as one Uint8Array: what a body's
  // `text()` and the rest read of a stream's body. A chunk that is no
  // Uint8Array rejects with a TypeError.
  function readAllBytes(stream) {
    const s = streamOf(stream);
    const reader = readerOf(acquireDefaultReader(s));
    const chunks = [];
    let total = 0;
    const done = newPromise();
    const step = () => {
      defaultReaderRead(reader, {
        chunk: (chunk) => {
          if (!isUint8Array(chunk)) {
            const error = new $TypeError("The body's stream gave a chunk that is not a Uint8Array.");
            uponPromise(readerGenericCancel(reader, error), () => {}, () => {});
            done.reject(error);
            return;
          }
          ArrayPush(chunks, TypedArraySlice(chunk));
          total += viewLength(chunk);
          step();
        },
        close: () => {
          const out = new $Uint8Array(total);
          let at = 0;
          for (let i = 0; i < chunks.length; i++) {
            TypedArraySet(out, chunks[i], at);
            at += viewLength(chunks[i]);
          }
          done.resolve(out);
        },
        error: (e) => done.reject(e),
      });
    };
    step();
    return done.promise;
  }

  function isUint8Array(value) {
    return isObject(value) && ReflectGetPrototypeOf(value) === $Uint8Array.prototype;
  }

  function isStreamDisturbed(stream) {
    return streamOf(stream).disturbed;
  }

  function isStreamLocked(stream) {
    return isLocked(streamOf(stream));
  }

  function isStreamErrored(stream) {
    return streamOf(stream).state === "errored";
  }

  // A stream's body moved into another (Fetch's "clone" of a body): the
  // stream teed, the original's place taken by the first branch.
  function teeStream(stream) {
    const s = streamOf(stream);
    const [a, b] = readableStreamTee(s, true);
    return [a.stream, b.stream];
  }

  // A Blob's stream (File API 3.3.6).
  function blobStream(bytes) {
    return bodyStream(bytes);
  }

  expose(ReadableStream, "ReadableStream");
  expose(ReadableStreamDefaultReader, "ReadableStreamDefaultReader");
  expose(ReadableStreamBYOBReader, "ReadableStreamBYOBReader");
  expose(ReadableStreamDefaultController, "ReadableStreamDefaultController");
  expose(ReadableByteStreamController, "ReadableByteStreamController");
  expose(ReadableStreamBYOBRequest, "ReadableStreamBYOBRequest");
  expose(WritableStream, "WritableStream");
  expose(WritableStreamDefaultWriter, "WritableStreamDefaultWriter");
  expose(WritableStreamDefaultController, "WritableStreamDefaultController");
  expose(TransformStream, "TransformStream");
  expose(TransformStreamDefaultController, "TransformStreamDefaultController");
  expose(ByteLengthQueuingStrategy, "ByteLengthQueuingStrategy");
  expose(CountQueuingStrategy, "CountQueuingStrategy");
  expose(TextEncoderStream, "TextEncoderStream");
  expose(TextDecoderStream, "TextDecoderStream");

  return {
    isReadableStream, bodyStream, readAllBytes, isStreamDisturbed, isStreamLocked,
    isStreamErrored, teeStream, blobStream,
  };
});
