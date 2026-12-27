//! The throwaway process: it takes its own rights away, reads one job from its input, runs it and writes the answer.

use std::io::{Read as _, Write as _};

use anyhow::Context as _;
use orch_commands::{Job, MAX_WIRE_BYTES};
use rustix::process::{DumpableBehavior, Resource, Rlimit, set_dumpable_behavior, setrlimit};

/// The most memory it may write to: the guest of one `python3` (192 MiB), the files, and room for both to be copied once.
const DATA_BYTES: u64 = 448 * 1024 * 1024;
/// The most processor time.
const CPU_SECS: u64 = 18;

/// Lowers what this process may use, for good. The shell has limits of its own; these are for a command that gets around
/// them.
fn lower_limits() -> anyhow::Result<()> {
    let hard = |most: u64| Rlimit {
        current: Some(most),
        maximum: Some(most),
    };
    for (resource, most) in [
        (Resource::Data, DATA_BYTES),
        (Resource::Cpu, CPU_SECS),
        (Resource::Core, 0),
        (Resource::Nofile, 32),
        (Resource::Fsize, 128 * 1024 * 1024),
    ] {
        setrlimit(resource, hard(most)).context("a limit could not be set")?;
    }
    // no other process of this user reads its memory: it holds a person's files
    set_dumpable_behavior(DumpableBehavior::NotDumpable).context("not dumpable")
}

/// Runs the job on standard input.
///
/// # Errors
/// The job cannot be read, or the answer cannot be written.
pub fn main() -> anyhow::Result<()> {
    lower_limits()?;
    let mut body = Vec::new();
    std::io::stdin()
        .take(MAX_WIRE_BYTES as u64 + 1)
        .read_to_end(&mut body)?;
    let job: Job = serde_json::from_slice(&body).context("the job is not one")?;
    drop(body);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()?;
    let done = runtime.block_on(crate::shell::run(job))?;
    let answer = serde_json::to_vec(&done)?;
    let mut out = std::io::stdout().lock();
    out.write_all(&answer)?;
    out.flush()?;
    // nothing of the runtime is worth waiting for
    std::process::exit(0)
}
