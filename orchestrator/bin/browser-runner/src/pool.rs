//! The browsers that run: which chat has which, who waits, and which one goes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use orch_browser::{Answer, BrowserError, Call, Tool};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::child::Process;

/// How long one call may take, the page's loading included.
const CALL_TIME: Duration = Duration::from_secs(35);
/// How long a call waits for a place.
const PLACE_WAIT: Duration = Duration::from_secs(5);
/// A browser that was used less long ago than this keeps its place when somebody else wants one.
const KEPT: Duration = Duration::from_secs(45);
/// The most browsers of one person. The next one ends the one they used least lately.
const PER_PERSON: usize = 2;
/// The most memory one browser may use, in bytes.
const MEMORY: u64 = 400 * 1024 * 1024;
/// How often the browsers are looked at.
const LOOK: Duration = Duration::from_millis(500);

/// How the pool is set up.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The program.
    pub obscura: PathBuf,
    /// The most browsers at once.
    pub places: usize,
    /// How long an unused one is kept.
    pub idle: Duration,
}

struct Entry {
    person: String,
    used: Instant,
    pid: Option<u32>,
    /// `None` when it has ended. A call holds it, so a second reference means that it is at work.
    process: Arc<Mutex<Option<Process>>>,
}

impl Entry {
    fn at_work(&self) -> bool {
        Arc::strong_count(&self.process) > 1
    }
}

type Browsers = HashMap<String, Entry>;

/// Every browser of the service.
pub struct Pool {
    settings: Settings,
    browsers: Mutex<Browsers>,
}

impl Pool {
    /// An empty one, which looks after its browsers for as long as it is held.
    pub fn new(settings: Settings) -> Arc<Self> {
        let pool = Arc::new(Pool {
            settings,
            browsers: Mutex::new(HashMap::new()),
        });
        let watched = Arc::downgrade(&pool);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(LOOK).await;
                let Some(pool) = watched.upgrade() else {
                    return;
                };
                pool.look().await;
            }
        });
        pool
    }

    /// Ends the browsers that nobody uses, and those that use too much.
    async fn look(&self) {
        let mut browsers = self.browsers.lock().await;
        let mut over = Vec::new();
        for (key, entry) in browsers.iter() {
            if entry
                .pid
                .and_then(memory_of)
                .is_some_and(|bytes| bytes > MEMORY)
            {
                over.push((key.clone(), "memory"));
            } else if !entry.at_work() && entry.used.elapsed() > self.settings.idle {
                over.push((key.clone(), "idle"));
            }
        }
        for (key, why) in over {
            if let Some(entry) = browsers.remove(&key) {
                tracing::info!(why, "a browser was ended");
                end(entry).await;
            }
        }
    }

    /// Makes `call`.
    ///
    /// # Errors
    /// [`BrowserError`].
    pub async fn call(self: Arc<Self>, call: Call) -> Result<Answer, BrowserError> {
        if call.tool == Tool::Close {
            let closed = self.browsers.lock().await.remove(&call.browser);
            if let Some(entry) = closed {
                end(entry).await;
            }
            return Ok(Answer {
                text: "The browser is closed.".to_owned(),
                ..Answer::default()
            });
        }
        let process = self.process_for(&call).await?;
        let mut held = process.lock().await;
        let Some(running) = held.as_mut() else {
            return Err(BrowserError::Ended);
        };
        let answer =
            tokio::time::timeout(CALL_TIME, running.call(call.tool, &call.arguments)).await;
        if let Ok(Ok(answer)) = answer {
            if let Some(entry) = self.browsers.lock().await.get_mut(&call.browser) {
                entry.used = Instant::now();
            }
            return Ok(answer);
        }
        tracing::info!(
            slow = answer.is_err(),
            tool = call.tool.name(),
            "a browser did not answer and was ended"
        );
        if let Some(process) = held.take() {
            process.end().await;
        }
        let mut browsers = self.browsers.lock().await;
        // the chat may have a new one by now
        if browsers
            .get(&call.browser)
            .is_some_and(|entry| Arc::ptr_eq(&entry.process, &process))
        {
            browsers.remove(&call.browser);
        }
        Err(BrowserError::Ended)
    }

    /// The browser of `call`, started when the call opens a page.
    async fn process_for(&self, call: &Call) -> Result<Arc<Mutex<Option<Process>>>, BrowserError> {
        let give_up = Instant::now() + PLACE_WAIT;
        loop {
            {
                let mut browsers = self.browsers.lock().await;
                if let Some(entry) = browsers.get_mut(&call.browser) {
                    entry.used = Instant::now();
                    return Ok(Arc::clone(&entry.process));
                }
                if call.tool != Tool::Navigate {
                    return Err(BrowserError::NoPage);
                }
                if self.make_room(&mut browsers, &call.person).await {
                    let process = Process::start(&self.settings.obscura).map_err(|error| {
                        tracing::error!(%error, "a browser could not be started");
                        BrowserError::Unreachable
                    })?;
                    let entry = Entry {
                        person: call.person.clone(),
                        used: Instant::now(),
                        pid: process.id(),
                        process: Arc::new(Mutex::new(Some(process))),
                    };
                    let process = Arc::clone(&entry.process);
                    browsers.insert(call.browser.clone(), entry);
                    tracing::info!(browsers = browsers.len(), "a browser was started");
                    return Ok(process);
                }
            }
            if Instant::now() >= give_up {
                tracing::warn!("every place is taken");
                return Err(BrowserError::Busy);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }

    /// Whether there is a place for one more browser of `person`, after ending one that is not at work if need be.
    async fn make_room(&self, browsers: &mut Browsers, person: &str) -> bool {
        let theirs = browsers
            .values()
            .filter(|entry| entry.person == person)
            .count();
        let goes = if theirs >= PER_PERSON {
            longest_unused(browsers, |entry| entry.person == person)
        } else if browsers.len() >= self.settings.places {
            longest_unused(browsers, |entry| {
                entry.person == person || entry.used.elapsed() > KEPT
            })
        } else {
            return true;
        };
        let Some(entry) = goes.and_then(|key| browsers.remove(&key)) else {
            return false;
        };
        tracing::info!(why = "room", "a browser was ended");
        end(entry).await;
        true
    }
}

fn longest_unused(browsers: &Browsers, may_go: impl Fn(&Entry) -> bool) -> Option<String> {
    browsers
        .iter()
        .filter(|(_, entry)| !entry.at_work() && may_go(entry))
        .min_by_key(|(_, entry)| entry.used)
        .map(|(key, _)| key.clone())
}

/// Ends the browser of `entry`. One at work is killed under its call, which then ends.
async fn end(entry: Entry) {
    if let Ok(mut held) = entry.process.try_lock() {
        if let Some(process) = held.take() {
            process.end().await;
        }
    } else if let Some(pid) = entry
        .pid
        .and_then(|pid| rustix::process::Pid::from_raw(pid.cast_signed()))
    {
        // the call holds the process and has not waited for it, so the number is still its own
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
    }
}

/// The memory a process uses, in bytes.
fn memory_of(pid: u32) -> Option<u64> {
    let statm = std::fs::read_to_string(format!("/proc/{pid}/statm")).ok()?;
    let pages: u64 = statm.split(' ').nth(1)?.parse().ok()?;
    Some(pages * rustix::param::page_size() as u64)
}
