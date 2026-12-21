//! Time awake, from looks at a clock (G265): the late-look rule the GPU
//! process's watch and the page unresponsive bar share. A waiter looks
//! every [`LOOK_EVERY`]; a look far later than that says the machine
//! slept (or the waiter was held), and what was waited is let go: the
//! wait begins again from the look.

use std::time::Duration;

/// How often a waiter looks at its clock.
pub const LOOK_EVERY: Duration = Duration::from_secs(1);

/// A look this long after the last says the machine slept.
pub const SLEPT_AFTER: Duration = Duration::from_secs(5);

/// A waiter's looks at its clock.
#[derive(Debug, Clone, Copy)]
pub struct Looks {
    last: Option<Duration>,
    slept: Duration,
}

impl Looks {
    /// Looks for which a gap past `slept` says the machine slept.
    pub fn new(slept: Duration) -> Looks {
        Looks { last: None, slept }
    }

    /// A look at `now`: the time since the last look, or `None` when it
    /// came past `slept` after it (the machine slept, and the wait
    /// begins again). The first look is no time.
    pub fn look(&mut self, now: Duration) -> Option<Duration> {
        let gap = self
            .last
            .map_or(Duration::ZERO, |last| now.saturating_sub(last));
        self.last = Some(now);
        (gap <= self.slept).then_some(gap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_in_time_count_and_a_late_one_does_not() {
        let mut looks = Looks::new(SLEPT_AFTER);
        assert_eq!(looks.look(Duration::from_secs(100)), Some(Duration::ZERO));
        assert_eq!(looks.look(Duration::from_secs(101)), Some(LOOK_EVERY));
        assert_eq!(looks.look(Duration::from_secs(106)), Some(SLEPT_AFTER));
        assert_eq!(
            looks.look(Duration::from_secs(3706)),
            None,
            "an hour asleep"
        );
        assert_eq!(looks.look(Duration::from_secs(3707)), Some(LOOK_EVERY));
    }
}
