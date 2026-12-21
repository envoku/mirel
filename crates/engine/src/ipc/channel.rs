//! Messages over a pair of byte streams (M34.2): each message a frame,
//! its length in 32 bits and then its bytes, at most [`MAX_MESSAGE`]; a
//! [`Sender`] that any thread may write through, or queue for a writer
//! thread of its own (a child's, which may not read); a reader thread that
//! decodes each frame and hands it on; and [`Calls`], the questions a
//! thread asks and waits on, matched to their answers by number.

use std::collections::{HashMap, VecDeque};
use std::io::{self, BufReader, Read, Write};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread::{self, JoinHandle};

use super::{Encoder, MAX_MESSAGE, Malformed, Wire, decode_all};

/// The channel is closed: the other side is gone, or this side closed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

impl std::fmt::Display for Closed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the channel is closed")
    }
}

/// Why a channel's reading stopped other than at its end.
#[derive(Debug)]
pub enum ReadError {
    /// The stream failed, or ended inside a frame.
    Io(io::Error),
    /// A frame said it was longer than [`MAX_MESSAGE`].
    TooLong(usize),
    /// A frame's bytes were no message.
    Malformed(Malformed),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Io(error) => write!(f, "{error}"),
            ReadError::TooLong(len) => write!(f, "a message of {len} bytes"),
            ReadError::Malformed(malformed) => write!(f, "a malformed message: {malformed}"),
        }
    }
}

/// `message`'s frame: its length and its bytes. `None` for a message
/// longer than [`MAX_MESSAGE`], which this side never makes: bodies and
/// pixels go in pieces.
pub fn frame<M: Wire>(message: &M) -> Option<Vec<u8>> {
    let mut out = Encoder::after(&[0; 4]);
    message.encode(&mut out);
    let mut bytes = out.into_bytes();
    let len = bytes.len() - 4;
    if len > MAX_MESSAGE {
        return None;
    }
    bytes[..4].copy_from_slice(&(len as u32).to_le_bytes());
    Some(bytes)
}

/// The next message of `reader`; `None` at its end between two frames.
pub fn read_message<M: Wire>(reader: &mut impl Read) -> Result<Option<M>, ReadError> {
    read_message_sized(reader).map(|read| read.map(|(message, _)| message))
}

/// [`read_message`], with the length of the message's frame: what a
/// reader charges a writer's budget.
pub fn read_message_sized<M: Wire>(
    reader: &mut impl Read,
) -> Result<Option<(M, usize)>, ReadError> {
    let mut head = [0; 4];
    let mut got = 0;
    while got < head.len() {
        match reader.read(&mut head[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => return Err(ReadError::Io(io::ErrorKind::UnexpectedEof.into())),
            Ok(n) => got += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ReadError::Io(error)),
        }
    }
    let len = u32::from_le_bytes(head) as usize;
    if len > MAX_MESSAGE {
        return Err(ReadError::TooLong(len));
    }
    // Read as the bytes come, so that a length alone allocates nothing.
    let mut bytes = Vec::new();
    reader
        .take(len as u64)
        .read_to_end(&mut bytes)
        .map_err(ReadError::Io)?;
    if bytes.len() != len {
        return Err(ReadError::Io(io::ErrorKind::UnexpectedEof.into()));
    }
    decode_all(&bytes)
        .map(|message| Some((message, len)))
        .map_err(ReadError::Malformed)
}

/// Where messages of type `M` are written: any thread may send through
/// a clone; a message is written whole or not at all. Written at once,
/// or queued for a writer thread of the sender's own
/// ([`Sender::queued`]): then a send never waits on the other side.
pub struct Sender<M> {
    way: Arc<Way>,
    message: PhantomData<fn(&M)>,
}

/// How a sender's frames are written.
enum Way {
    /// On the sending thread, under the lock.
    Direct(Mutex<Option<Box<dyn Write + Send>>>),
    /// By the sender's writer thread, from its queue.
    Queued(Queue),
}

/// A queued sender's frames not yet written, and its writer's state.
struct Queue {
    state: Mutex<Waiting>,
    changed: Condvar,
    /// The most bytes it may hold: past them, the other side is taken
    /// as not reading, the channel closes and `overflow` is called.
    most: usize,
    overflow: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Waiting {
    frames: VecDeque<Vec<u8>>,
    bytes: usize,
    /// No more frames are taken: what is queued is written, then the
    /// stream closes.
    closing: bool,
    /// The stream failed, or the queue overflowed: nothing more is
    /// written.
    failed: bool,
}

impl<M> Clone for Sender<M> {
    fn clone(&self) -> Self {
        Sender {
            way: self.way.clone(),
            message: PhantomData,
        }
    }
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the queue's frames to `stream` as they come, until it is
    /// closed and empty, or fails.
    fn write(&self, mut stream: Box<dyn Write + Send>) {
        loop {
            let frame = {
                let mut waiting = self.lock();
                loop {
                    if waiting.failed {
                        return;
                    }
                    if let Some(frame) = waiting.frames.pop_front() {
                        waiting.bytes -= frame.len();
                        break frame;
                    }
                    if waiting.closing {
                        return;
                    }
                    waiting = self
                        .changed
                        .wait(waiting)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            if stream
                .write_all(&frame)
                .and_then(|()| stream.flush())
                .is_err()
            {
                let mut waiting = self.lock();
                waiting.failed = true;
                waiting.frames.clear();
                waiting.bytes = 0;
                return;
            }
        }
    }
}

impl<M: Wire> Sender<M> {
    pub fn new(writer: impl Write + Send + 'static) -> Sender<M> {
        Sender {
            way: Arc::new(Way::Direct(Mutex::new(Some(Box::new(writer))))),
            message: PhantomData,
        }
    }

    /// A sender whose frames a thread named `name` writes, so that no
    /// send waits on the other side: for a child, which may be slow to
    /// read, stopped, or hostile. Past `most` bytes queued the channel
    /// closes, and `overflow` is called once.
    pub fn queued(
        name: &str,
        writer: impl Write + Send + 'static,
        most: usize,
        overflow: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Sender<M>> {
        let way = Arc::new(Way::Queued(Queue {
            state: Mutex::default(),
            changed: Condvar::new(),
            most,
            overflow: Box::new(overflow),
        }));
        let writing = way.clone();
        let stream: Box<dyn Write + Send> = Box::new(writer);
        thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                if let Way::Queued(queue) = &*writing {
                    queue.write(stream);
                }
            })?;
        Ok(Sender {
            way,
            message: PhantomData,
        })
    }

    /// Writes `message`, or queues it; the channel closes if the stream
    /// fails, or a queued sender's queue overflows.
    pub fn send(&self, message: &M) -> Result<(), Closed> {
        let frame = frame(message).ok_or(Closed)?;
        match &*self.way {
            Way::Direct(writer) => {
                let mut writer = writer.lock().unwrap_or_else(PoisonError::into_inner);
                let stream = writer.as_mut().ok_or(Closed)?;
                if stream
                    .write_all(&frame)
                    .and_then(|()| stream.flush())
                    .is_err()
                {
                    *writer = None;
                    return Err(Closed);
                }
                Ok(())
            }
            Way::Queued(queue) => {
                let mut waiting = queue.lock();
                if waiting.failed || waiting.closing {
                    return Err(Closed);
                }
                if waiting.bytes + frame.len() > queue.most {
                    waiting.failed = true;
                    waiting.frames.clear();
                    waiting.bytes = 0;
                    drop(waiting);
                    queue.changed.notify_all();
                    (queue.overflow)();
                    return Err(Closed);
                }
                waiting.bytes += frame.len();
                waiting.frames.push_back(frame);
                drop(waiting);
                queue.changed.notify_all();
                Ok(())
            }
        }
    }

    /// Closes the stream: the other side reads its end, after what a
    /// queued sender still holds.
    pub fn close(&self) {
        match &*self.way {
            Way::Direct(writer) => *writer.lock().unwrap_or_else(PoisonError::into_inner) = None,
            Way::Queued(queue) => {
                queue.lock().closing = true;
                queue.changed.notify_all();
            }
        }
    }

    /// Whether the channel is closed on this side.
    pub fn is_closed(&self) -> bool {
        match &*self.way {
            Way::Direct(writer) => writer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none(),
            Way::Queued(queue) => {
                let waiting = queue.lock();
                waiting.closing || waiting.failed
            }
        }
    }

    /// How many bytes a queued sender holds unwritten; none for one that
    /// writes at once.
    pub fn queued_bytes(&self) -> usize {
        match &*self.way {
            Way::Direct(_) => 0,
            Way::Queued(queue) => queue.lock().bytes,
        }
    }
}

/// Starts a thread named `name` that reads `reader`'s messages and gives
/// each to `deliver`, then, at the stream's end or at what stops it,
/// calls `closed` with the reason (none at a clean end).
pub fn spawn_reader<M, R>(
    name: &str,
    reader: R,
    mut deliver: impl FnMut(M) + Send + 'static,
    closed: impl FnOnce(Option<ReadError>) + Send + 'static,
) -> io::Result<JoinHandle<()>>
where
    M: Wire + Send + 'static,
    R: Read + Send + 'static,
{
    spawn_reader_sized(name, reader, move |message, _| deliver(message), closed)
}

/// [`spawn_reader`], each message given with its frame's length.
pub fn spawn_reader_sized<M, R>(
    name: &str,
    reader: R,
    mut deliver: impl FnMut(M, usize) + Send + 'static,
    closed: impl FnOnce(Option<ReadError>) + Send + 'static,
) -> io::Result<JoinHandle<()>>
where
    M: Wire + Send + 'static,
    R: Read + Send + 'static,
{
    thread::Builder::new().name(name.to_owned()).spawn(move || {
        let mut reader = BufReader::with_capacity(64 << 10, reader);
        let reason = loop {
            match read_message_sized::<M>(&mut reader) {
                Ok(Some((message, len))) => deliver(message, len),
                Ok(None) => break None,
                Err(error) => break Some(error),
            }
        };
        closed(reason);
    })
}

/// The questions a side asks and waits on, each with its number, and
/// their answers of type `A`.
pub struct Calls<A> {
    next: AtomicU64,
    /// `None` once the channel closed: no question waits any more.
    waiting: Mutex<Option<HashMap<u64, mpsc::Sender<A>>>>,
}

impl<A> Default for Calls<A> {
    fn default() -> Self {
        Calls {
            next: AtomicU64::new(1),
            waiting: Mutex::new(Some(HashMap::new())),
        }
    }
}

impl<A> Calls<A> {
    pub fn new() -> Calls<A> {
        Calls::default()
    }

    fn lock(&self) -> MutexGuard<'_, Option<HashMap<u64, mpsc::Sender<A>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new question's number, and where its answer will come.
    pub fn begin(&self) -> Result<(u64, mpsc::Receiver<A>), Closed> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = mpsc::channel();
        self.lock().as_mut().ok_or(Closed)?.insert(id, answer);
        Ok((id, answered))
    }

    /// Gives question `id` its answer; false when no question waits by
    /// that number.
    pub fn answer(&self, id: u64, answer: A) -> bool {
        let waiting = self.lock().as_mut().and_then(|waiting| waiting.remove(&id));
        waiting.is_some_and(|waiting| waiting.send(answer).is_ok())
    }

    /// How many questions wait.
    pub fn waiting(&self) -> usize {
        self.lock().as_ref().map_or(0, HashMap::len)
    }

    /// Every question waiting ends unanswered, and none is asked again.
    pub fn close(&self) {
        *self.lock() = None;
    }

    /// Asks through `sender` the message `ask` makes of the question's
    /// number, and waits for its answer.
    pub fn call<M: Wire>(
        &self,
        sender: &Sender<M>,
        ask: impl FnOnce(u64) -> M,
    ) -> Result<A, Closed> {
        let (id, answered) = self.begin()?;
        if sender.send(&ask(id)).is_err() {
            if let Some(waiting) = self.lock().as_mut() {
                waiting.remove(&id);
            }
            return Err(Closed);
        }
        answered.recv().map_err(|_| Closed)
    }
}
