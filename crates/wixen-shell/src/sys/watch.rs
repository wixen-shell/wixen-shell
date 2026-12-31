//! What is read on a thread of its own, every two seconds, and only while someone asks for it: what a
//! tab of the dashboard shows.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// As often as the bar reads the processor and the memory.
const EVERY: Duration = Duration::from_secs(2);
/// The first figure is one between two readings: a short time apart.
const FIRST: Duration = Duration::from_millis(500);
/// Asked for nothing for that long, the thread ends.
const IDLE: Duration = Duration::from_secs(4);

/// Something that can be read again and again. It lives on the thread that reads.
pub trait Reader: Sized {
    type Read: Clone + Default + Send;
    /// None: this computer does not tell.
    fn open() -> Option<Self>;
    /// Bring `read` up to date. False: nothing to tell yet (a rate takes two readings).
    fn read(&mut self, read: &mut Self::Read) -> bool;
}

struct State<T> {
    /// The last time someone asked.
    asked: Option<Instant>,
    running: bool,
    missing: bool,
    read: Option<T>,
}

impl<T> State<T> {
    fn wanted(&self) -> bool {
        !self.missing && self.asked.is_some_and(|t| t.elapsed() < IDLE)
    }
}

pub struct Watch<R: Reader> {
    /// The thread's.
    name: &'static str,
    state: Mutex<State<R::Read>>,
    /// No one asks any more: the thread need not wait for its next reading.
    stopped: Condvar,
}

impl<R: Reader + 'static> Watch<R> {
    pub const fn new(name: &'static str) -> Self {
        Watch {
            name,
            state: Mutex::new(State {
                asked: None,
                running: false,
                missing: false,
                read: None,
            }),
            stopped: Condvar::new(),
        }
    }

    /// What was read last: nothing at first, it is read from now on, as long as this is called every
    /// second or so. `then` is called after each reading, on the thread that reads. None when this
    /// computer does not tell.
    pub fn read(&'static self, then: fn()) -> Option<R::Read> {
        let mut st = self.state.lock().ok()?;
        if st.missing {
            return None;
        }
        st.asked = Some(Instant::now());
        if !st.running {
            let thread = std::thread::Builder::new().name(self.name.into());
            st.running = thread.spawn(move || self.run(then)).is_ok();
        }
        Some(st.read.clone().unwrap_or_default())
    }

    /// No one looks any more: nothing is read until the next [`Watch::read`].
    pub fn stop(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.asked = None;
            self.stopped.notify_all();
        }
    }

    fn run(&self, then: fn()) {
        let mut reader = R::open();
        let mut read = R::Read::default();
        let mut wait = FIRST;
        loop {
            // (Not locked meanwhile: the panel does not wait for it.)
            let known = reader.as_mut().is_some_and(|r| r.read(&mut read));
            let Ok(mut st) = self.state.lock() else { return };
            st.missing = reader.is_none();
            if known {
                (st.read, wait) = (Some(read.clone()), EVERY);
            }
            if st.wanted() {
                if known {
                    drop(st);
                    then();
                    match self.state.lock() {
                        Ok(again) => st = again,
                        Err(_) => return,
                    }
                }
                let Ok((again, _)) = self.stopped.wait_timeout_while(st, wait, |st| st.wanted()) else {
                    return;
                };
                st = again;
            }
            if !st.wanted() {
                // What was read is too old for the next time.
                (st.running, st.read) = (false, None);
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// Knows something from its second reading on.
    struct Count(u32);

    impl Reader for Count {
        type Read = u32;
        fn open() -> Option<Self> {
            Some(Count(0))
        }
        fn read(&mut self, read: &mut u32) -> bool {
            self.0 += 1;
            *read = self.0;
            self.0 > 1
        }
    }

    struct Missing;

    impl Reader for Missing {
        type Read = u32;
        fn open() -> Option<Self> {
            None
        }
        fn read(&mut self, _: &mut u32) -> bool {
            unreachable!()
        }
    }

    fn until(what: impl Fn() -> bool) {
        let begun = Instant::now();
        while !what() {
            assert!(begun.elapsed() < Duration::from_secs(20), "it never came");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn it_reads_only_while_someone_asks() {
        static WATCH: Watch<Count> = Watch::new("test-watch");
        static TOLD: AtomicU32 = AtomicU32::new(0);
        let read = || {
            WATCH.read(|| {
                TOLD.fetch_add(1, Ordering::Relaxed);
            })
        };
        // Nothing known at first; then the second reading, said once.
        assert_eq!(read(), Some(0));
        until(|| read() == Some(2));
        until(|| TOLD.load(Ordering::Relaxed) == 1);
        WATCH.stop();
        until(|| !WATCH.state.lock().unwrap().running);
        // From the beginning the next time.
        assert_eq!(read(), Some(0));
        WATCH.stop();
    }

    #[test]
    fn what_a_computer_does_not_tell_is_asked_once() {
        static WATCH: Watch<Missing> = Watch::new("test-missing");
        until(|| WATCH.read(|| ()).is_none());
        until(|| !WATCH.state.lock().unwrap().running);
        assert_eq!(WATCH.read(|| ()), None);
        assert!(!WATCH.state.lock().unwrap().running);
    }
}
