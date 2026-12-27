//! What every [`CommandRunner`] owes ([`conformance`]), and [`FakeRunner`], which answers from a script.

use std::collections::VecDeque;
use std::sync::Arc;

use orch_cell::Cell;

use crate::{CommandRunner, Done, Job, RunError, Running, Stopped, WorkFile};

/// A runner that runs nothing: it keeps each job and gives the next answer it was told, or an empty [`Done`].
#[derive(Clone, Default)]
pub struct FakeRunner {
    jobs: Arc<Cell<Vec<Job>>>,
    answers: Arc<Cell<VecDeque<Result<Done, RunError>>>>,
}

impl FakeRunner {
    /// A runner with nothing to say yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The answer of the next call that has none.
    pub fn answer(&self, answer: Result<Done, RunError>) {
        self.answers.with(|answers| answers.push_back(answer));
    }

    /// The jobs it was given, oldest first.
    #[must_use]
    pub fn jobs(&self) -> Vec<Job> {
        self.jobs.with(|jobs| jobs.clone())
    }
}

impl CommandRunner for FakeRunner {
    fn run(&self, job: Job) -> Running<'_> {
        self.jobs.with(|jobs| jobs.push(job));
        let answer = self.answers.with(VecDeque::pop_front);
        Box::pin(async move { answer.unwrap_or_else(|| Ok(Done::default())) })
    }
}

async fn run(runner: &impl CommandRunner, command: &str, files: &[(&str, &[u8])]) -> Done {
    let files = files
        .iter()
        .map(|(name, data)| WorkFile {
            name: (*name).to_owned(),
            data: data.to_vec(),
        })
        .collect();
    let job = Job {
        command: command.to_owned(),
        files,
    };
    match runner.run(job).await {
        Ok(done) => done,
        Err(error) => panic!("{command}: {error}"),
    }
}

/// The promises of the port, on a real runner.
///
/// # Panics
/// When one is not held.
pub async fn conformance(runner: &impl CommandRunner) {
    // the files are there, and only what is new or changed comes back
    let done = run(
        runner,
        "cat in.txt; echo more >> in.txt; echo new > out.txt",
        &[("in.txt", b"one\n"), ("same.txt", b"same")],
    )
    .await;
    assert_eq!((done.exit_code, done.stdout.as_str()), (0, "one\n"));
    let mut files: Vec<_> = done
        .files
        .iter()
        .map(|file| (file.name.as_str(), file.data.as_slice()))
        .collect();
    files.sort_unstable();
    assert_eq!(
        files,
        [("in.txt", b"one\nmore\n".as_slice()), ("out.txt", b"new\n")]
    );
    // a command that fails is an answer
    let failed = run(runner, "echo no >&2; exit 3", &[]).await;
    assert_eq!((failed.exit_code, failed.stderr.as_str()), (3, "no\n"));
    assert_eq!(failed.stopped, None);
    // nothing of one call is seen by the next
    run(
        runner,
        "echo kept > /tmp/kept; echo kept > kept; export KEPT=1",
        &[],
    )
    .await;
    let next = run(runner, "ls /tmp . ; echo \"[$KEPT]\"", &[]).await;
    assert!(!next.stdout.contains("kept"), "{}", next.stdout);
    assert!(next.stdout.contains("[]"), "{}", next.stdout);
    // a command that never ends is stopped
    let endless = run(runner, "python3 -c 'while True: pass'", &[]).await;
    assert_ne!(endless.exit_code, 0);
    assert_eq!(endless.stopped, Some(Stopped::Time));
}
