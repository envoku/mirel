//! The tasks the host gives a realm (M26), engine-neutral since J5.4d:
//! each task as the call of the bindings' entry point that runs it, by
//! the entry's name and its arguments as plain values, which each
//! engine's backend makes values of its own and calls. Three tasks need
//! an engine's own work and are not here: `Navigated` (the window a
//! navigation leaves), `Imported` (a module graph given) and `Fetched`
//! (a fetch's answer as an object).

use crate::{Field, MessageTarget, Target, Task};

/// An entry point's argument.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum TaskArg<'a> {
    Null,
    Bool(bool),
    Number(f64),
    String(&'a str),
    /// A string, or `null`.
    MaybeString(Option<&'a str>),
    /// An array of strings.
    Strings(&'a [String]),
    /// An array of numbers.
    Ids(&'a [u32]),
    /// A new `ArrayBuffer` of these bytes.
    Bytes(&'a [u8]),
    /// A new `ArrayBuffer` of these bytes, or `null` for none.
    MaybeBytes(&'a [u8]),
    /// An event's dictionary: an object with no prototype, its members
    /// these fields (`Field::Window` the realm's global).
    Init(&'a [(&'static str, Field)]),
}

/// A task as the call of the bindings' entry point that runs it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TaskCall<'a> {
    pub entry: &'static str,
    pub args: Vec<TaskArg<'a>>,
}

/// `task` as its entry point's call; `None` for the three an engine runs
/// its own way.
pub(crate) fn task_call(task: &Task) -> Option<TaskCall<'_>> {
    use TaskArg::{Bool, Bytes, Ids, Init, MaybeBytes, MaybeString, Null, Number, Strings};
    let string = TaskArg::String;
    let node = |handle: crate::Handle| Number(handle.0 as f64);
    let (entry, args) = match task {
        Task::Navigated(_) | Task::Imported { .. } | Task::Fetched { .. } => return None,
        Task::Timer(id) => ("timer", vec![Number(f64::from(*id))]),
        Task::Dispatch { target, event } => (
            "dispatch",
            vec![
                match target {
                    Target::Node(handle) => node(*handle),
                    Target::Window => Null,
                },
                string(event.interface),
                string(&event.kind),
                Init(&event.fields),
            ],
        ),
        Task::AnimationFrames(now) => ("frames", vec![Number(*now)]),
        Task::Message {
            target,
            data,
            origin,
        } => {
            let (kind, n) = match target {
                MessageTarget::Global => (0, 0),
                MessageTarget::Worker(n) => (1, *n),
                MessageTarget::Port(n) => (2, *n),
                MessageTarget::Frame(n) => (3, *n),
            };
            (
                "message",
                vec![
                    Number(f64::from(kind)),
                    Number(f64::from(n)),
                    string(data),
                    string(origin),
                ],
            )
        }
        Task::WorkerError { worker, error } => (
            "workerError",
            match error {
                Some(error) => vec![
                    Number(f64::from(*worker)),
                    string(&error.message),
                    string(&error.url),
                    Number(f64::from(error.line)),
                    Number(f64::from(error.column)),
                ],
                None => vec![
                    Number(f64::from(*worker)),
                    Null,
                    string(""),
                    Number(0.0),
                    Number(0.0),
                ],
            },
        ),
        Task::WorkerEnded(worker) => ("workerEnded", vec![Number(f64::from(*worker))]),
        Task::FrameList(names) => ("frameList", vec![Strings(names)]),
        Task::Detach => ("detach", vec![]),
        Task::GuardCode => ("guardCode", vec![]),
        Task::Evaluate {
            expression,
            selected,
        } => (
            "evaluate",
            vec![string(expression), selected.map_or(Null, node)],
        ),
        Task::Idb => ("idb", vec![]),
        Task::DevTools(message) => ("devtools", vec![string(message)]),
        Task::Media(message) => ("media", vec![string(message)]),
        Task::Animations(message) => ("animations", vec![string(message)]),
        Task::Broadcast {
            name,
            data,
            sender,
            origin,
        } => (
            "broadcast",
            vec![
                string(name),
                string(data),
                Number(*sender as f64),
                string(origin),
            ],
        ),
        Task::Observations(text) => ("observations", vec![string(text)]),
        Task::Mutations => ("mutations", vec![]),
        Task::Construct { name, is, prefix } => (
            "construct",
            vec![
                string(name),
                MaybeString(is.as_deref()),
                MaybeString(prefix.as_deref()),
            ],
        ),
        Task::Reactions => ("reactions", vec![]),
        Task::PopState(state) => ("popState", vec![MaybeString(state.as_deref())]),
        Task::MediaChanged(ids) => ("mediaChanged", vec![Ids(ids)]),
        Task::CloseRequest { can_prevent } => ("closeRequest", vec![Bool(*can_prevent)]),
        Task::LightDismiss { target, up, x, y } => (
            "lightDismiss",
            vec![node(*target), Bool(*up), Number(*x), Number(*y)],
        ),
        Task::Interest {
            source,
            target,
            gained,
        } => (
            "interest",
            vec![node(*source), node(*target), Bool(*gained)],
        ),
        Task::Gpu(message, bytes) => ("gpu", vec![string(message), MaybeBytes(bytes)]),
        Task::Audio(message, bytes) => ("audio", vec![string(message), MaybeBytes(bytes)]),
        Task::Socket(message, bytes) => ("socket", vec![string(message), MaybeBytes(bytes)]),
        Task::Crypto(message, bytes) => ("crypto", vec![string(message), Bytes(bytes)]),
        Task::Source(message) => ("source", vec![string(message)]),
        Task::ServiceWorker(message) => ("serviceWorker", vec![string(message)]),
    };
    Some(TaskCall { entry, args })
}
