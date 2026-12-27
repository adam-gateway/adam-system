//! Runs the job of one process: the files go into a file system in memory, the command runs, and what is new or changed
//! in the working directory comes out.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bashkit::{
    Bash, CPythonLimits, Error, ExecutionLimits, FileSystem, FsLimits, InMemoryFs, LimitExceeded,
};
use orch_commands::{
    Done, Job, LeftOut, LeftOutWhy, MAX_LEFT_OUT, MAX_OUTPUT_BYTES, MAX_OUTPUT_FILE_BYTES,
    MAX_OUTPUT_FILES, Stopped, WorkFile, cut_middle, is_file_name, is_within_limits,
};
use sha2::{Digest as _, Sha256};

/// Where the files are, and where the command starts.
pub const WORK: &str = "/work";
/// The longest one `python3` may run.
const PYTHON_TIME: Duration = Duration::from_secs(10);
/// The most memory of one `python3`.
const PYTHON_MEMORY: usize = 192 * 1024 * 1024;
/// The most bytes of every file together, the job's included.
const DISK: u64 = 64 * 1024 * 1024;
/// The longest a command may run as a whole.
pub const COMMAND_TIME: Duration = Duration::from_secs(15);

/// `zip` and `unzip`: the shell's own write a format of their own, which nothing else opens.
const TOOLS: [(&str, &[u8]); 2] = [
    ("zip", include_bytes!("tools/zip")),
    ("unzip", include_bytes!("tools/unzip")),
];

/// Runs `job` to its end or to a limit.
///
/// # Errors
/// The job is over a limit of the wire, or the file system would not take its files.
pub async fn run(job: Job) -> anyhow::Result<Done> {
    anyhow::ensure!(is_within_limits(&job), "the job is over a limit");
    let limits = FsLimits::new()
        .max_total_bytes(DISK)
        .max_file_size(DISK / 2)
        .max_file_count(5_000);
    let mut bash = Bash::builder()
        .fs(Arc::new(InMemoryFs::with_limits(limits)))
        .cwd(WORK)
        .username("user")
        .hostname("chat")
        .env("HOME", "/tmp")
        .env("LANG", "C.UTF-8")
        .env("PATH", "/usr/local/bin:/usr/bin:/bin")
        .builtin_filter(|name| TOOLS.iter().all(|(tool, _)| *tool != name))
        .cpython_with_limits(
            CPythonLimits::default()
                .max_duration(PYTHON_TIME)
                .max_memory(PYTHON_MEMORY)
                .max_output(1024 * 1024),
        )
        .limits(
            ExecutionLimits::new()
                .timeout(COMMAND_TIME)
                // the default is what a fast processor does in about 15 seconds of Python: the clock decides, not the machine
                .max_work_units(1_000_000_000)
                .max_live_intermediate_bytes(64 * 1024 * 1024),
        )
        .build();
    let fs = bash.fs();
    let work = Path::new(WORK);
    fs.mkdir(work, true).await?;
    let bin = Path::new("/usr/local/bin");
    fs.mkdir(bin, true).await?;
    for (name, script) in TOOLS {
        let path = bin.join(name);
        fs.write_file(&path, script).await?;
        fs.chmod(&path, 0o755).await?;
    }
    let mut before = BTreeMap::new();
    for file in job.files {
        fs.write_file(&work.join(&file.name), &file.data).await?;
        before.insert(file.name, digest(&file.data));
    }

    let result = match bash.exec(&job.command).await {
        Ok(result) => result,
        Err(Error::ResourceLimit(limit)) => {
            let mut done = Done::stopped(match limit {
                LimitExceeded::Timeout(_) => Stopped::Time,
                _ => Stopped::Limit,
            });
            done.stderr = cut_middle(&format!("{limit}\n"));
            return Ok(done);
        }
        // a command the shell cannot read
        Err(error) => {
            return Ok(Done {
                exit_code: 2,
                stderr: cut_middle(&format!("bash: {error}\n")),
                ..Done::default()
            });
        }
    };
    let mut done = Done {
        exit_code: result.exit_code,
        stdout: cut_middle(&result.stdout.to_string()),
        stderr: cut_middle(&result.stderr.to_string()),
        ..Done::default()
    };
    // `timeout`'s own code, which a `python3` over its time ends with
    if done.exit_code == 124 {
        done.stopped = Some(Stopped::Time);
    }
    collect(fs.as_ref(), &before, &mut done).await?;
    Ok(done)
}

/// Puts what is new or changed in the working directory into `done`. Hidden files stay out, and nothing says so.
async fn collect(
    fs: &dyn FileSystem,
    before: &BTreeMap<String, [u8; 32]>,
    done: &mut Done,
) -> anyhow::Result<()> {
    let work = Path::new(WORK);
    // the command may have removed the directory
    let Ok(mut entries) = fs.read_dir(work).await else {
        return Ok(());
    };
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let mut bytes = 0;
    for entry in entries {
        if entry.name.starts_with('.') || entry.name == "__pycache__" || !is_file_name(&entry.name)
        {
            continue;
        }
        let why = if entry.metadata.file_type.is_dir() {
            LeftOutWhy::Folder
        } else if !entry.metadata.file_type.is_file() {
            continue;
        } else {
            let data = fs.read_file(&work.join(&entry.name)).await?;
            if before.get(&entry.name) == Some(&digest(&data)) {
                continue;
            }
            if done.files.len() == MAX_OUTPUT_FILES {
                LeftOutWhy::TooMany
            } else if data.len() > MAX_OUTPUT_FILE_BYTES || bytes + data.len() > MAX_OUTPUT_BYTES {
                LeftOutWhy::TooLarge
            } else {
                bytes += data.len();
                done.files.push(WorkFile {
                    name: entry.name,
                    data,
                });
                continue;
            }
        };
        if done.left_out.len() < MAX_LEFT_OUT {
            done.left_out.push(LeftOut {
                name: entry.name,
                why,
            });
        }
    }
    Ok(())
}

fn digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}
