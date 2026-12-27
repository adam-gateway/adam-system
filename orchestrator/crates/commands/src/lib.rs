//! The `CommandRunner` port (ADR 0143): runs **one shell command over a few files** and hands back what it printed
//! and the files it made.
//!
//! The command is written by a model, for anybody: it is hostile until shown otherwise. So the port promises little.
//! A call has no memory of the one before it, no network, and no way to name a file it was not handed. The real
//! runner is the `command-runner` service, which spawns a process for each call and throws it away; [`HttpRunner`]
//! (feature `http`) calls it.
//!
//! **What a runner answers is untrusted too**: it comes from the process the command ran in. An adapter passes it
//! through [`Done::checked`], which holds the limits below again on this side.

use std::future::Future;
use std::pin::Pin;

use serde::{Deserialize, Serialize};

#[cfg(feature = "http")]
mod http;
#[cfg(feature = "testkit")]
pub mod testkit;

#[cfg(feature = "http")]
pub use http::{HttpRunner, SettingsError};

/// The path of the one call of the service: `POST`, a [`Job`] as JSON, answered with a [`Done`].
pub const RUN_PATH: &str = "/v1/run";
/// The most bytes of a command.
pub const MAX_COMMAND_BYTES: usize = 32 * 1024;
/// The most files a call is handed.
pub const MAX_INPUT_FILES: usize = 50;
/// The most bytes of all the files a call is handed.
pub const MAX_INPUT_BYTES: usize = 20 * 1024 * 1024;
/// The most files a call hands back.
pub const MAX_OUTPUT_FILES: usize = 10;
/// The most bytes of one file a call hands back.
pub const MAX_OUTPUT_FILE_BYTES: usize = 10 * 1024 * 1024;
/// The most bytes of all the files a call hands back.
pub const MAX_OUTPUT_BYTES: usize = 20 * 1024 * 1024;
/// The most bytes of what a command printed, for each of its two streams. More is cut in the middle.
pub const MAX_TEXT_BYTES: usize = 8 * 1024;
/// The most bytes of a file's name.
pub const MAX_NAME_BYTES: usize = 255;
/// The most bytes of the JSON of a [`Job`] or a [`Done`]: 20 MiB of files in base64, and room for the rest.
pub const MAX_WIRE_BYTES: usize = 28 * 1024 * 1024;
/// The most files a call names as left out.
pub const MAX_LEFT_OUT: usize = 20;

/// A file by its name in the working directory. There are no folders on this wire.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkFile {
    /// One name, never a path ([`is_file_name`]).
    pub name: String,
    /// Its content; base64 in JSON.
    #[serde(with = "base64_bytes")]
    pub data: Vec<u8>,
}

impl std::fmt::Debug for WorkFile {
    /// Without the name and the content: both are a person's.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkFile")
            .field("bytes", &self.data.len())
            .finish_non_exhaustive()
    }
}

/// One command to run.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Job {
    /// What the shell reads.
    pub command: String,
    /// What is in the working directory when it starts.
    #[serde(default)]
    pub files: Vec<WorkFile>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job")
            .field("files", &self.files)
            .finish_non_exhaustive()
    }
}

/// Why a command did not run to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stopped {
    /// It took too long.
    Time,
    /// It asked for more memory, work or room than it may have.
    Limit,
}

/// Why a file the command left behind did not come back.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeftOutWhy {
    /// It is a folder: only files come back.
    Folder,
    /// It is over [`MAX_OUTPUT_FILE_BYTES`], or all of them together are over [`MAX_OUTPUT_BYTES`].
    TooLarge,
    /// There were [`MAX_OUTPUT_FILES`] already.
    TooMany,
}

/// A file or a folder the command left behind that did not come back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeftOut {
    /// Its name.
    pub name: String,
    /// Why.
    pub why: LeftOutWhy,
}

/// What a command did.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Done {
    /// What it exited with; not 0 when it was stopped.
    pub exit_code: i32,
    /// What it printed, cut in the middle over [`MAX_TEXT_BYTES`].
    pub stdout: String,
    /// What it printed as errors, cut in the same way.
    pub stderr: String,
    /// Why it was stopped, when it was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped: Option<Stopped>,
    /// The files of the working directory that are new or changed. A command that was stopped hands back none.
    #[serde(default)]
    pub files: Vec<WorkFile>,
    /// What it left there that did not come back.
    #[serde(default)]
    pub left_out: Vec<LeftOut>,
}

impl std::fmt::Debug for Done {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Done")
            .field("exit_code", &self.exit_code)
            .field("stopped", &self.stopped)
            .field("files", &self.files)
            .field("left_out", &self.left_out.len())
            .finish_non_exhaustive()
    }
}

impl Done {
    /// A command that was stopped, and nothing else is known of it.
    #[must_use]
    pub fn stopped(why: Stopped) -> Self {
        Done {
            exit_code: 137,
            stopped: Some(why),
            ..Done::default()
        }
    }

    /// The answer with every limit of this crate held again, or `None` for one that a runner of this crate never
    /// gives: a file whose name is a path, a name twice, or more files or bytes than there may be. The texts are cut.
    #[must_use]
    pub fn checked(mut self) -> Option<Self> {
        let mut names = std::collections::BTreeSet::new();
        let mut bytes = 0usize;
        for file in &self.files {
            bytes = bytes.saturating_add(file.data.len());
            if !is_file_name(&file.name)
                || !names.insert(file.name.as_str())
                || file.data.len() > MAX_OUTPUT_FILE_BYTES
            {
                return None;
            }
        }
        if self.files.len() > MAX_OUTPUT_FILES
            || bytes > MAX_OUTPUT_BYTES
            || self.left_out.len() > MAX_LEFT_OUT
            || self.left_out.iter().any(|left| !is_file_name(&left.name))
        {
            return None;
        }
        self.stdout = cut_middle(&self.stdout);
        self.stderr = cut_middle(&self.stderr);
        Some(self)
    }
}

/// Why a call has no [`Done`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RunError {
    /// Every place is taken. The command did not run.
    #[error("the command runner is busy")]
    Busy,
    /// The runner could not be reached. The command may have run; it left nothing behind.
    #[error("the command runner could not be reached")]
    Unreachable,
    /// The job is over a limit of this crate. The command did not run.
    #[error("the job is over a limit of the command runner")]
    Refused,
    /// The runner answered something that is no [`Done`].
    #[error("the command runner's answer is not one")]
    BadAnswer,
}

/// What [`CommandRunner::run`] returns.
pub type Running<'a> = Pin<Box<dyn Future<Output = Result<Done, RunError>> + Send + 'a>>;

/// Runs one command over a few files. Object safe, so that a surface names no adapter.
///
/// An implementation owes: nothing of one call is seen by another; the command reaches no network and no file but the
/// job's; it is stopped after a time of the implementation's own; and the answer holds the limits of this crate.
pub trait CommandRunner: Send + Sync + 'static {
    /// Runs `job` to its end, or stops it.
    ///
    /// # Errors
    /// [`RunError`]. A command that fails is no error: it is a [`Done`] with its exit code.
    fn run(&self, job: Job) -> Running<'_>;
}

/// Whether `job` holds the limits of a call.
#[must_use]
pub fn is_within_limits(job: &Job) -> bool {
    let bytes: usize = job.files.iter().map(|file| file.data.len()).sum();
    let names: std::collections::BTreeSet<_> = job.files.iter().map(|f| &f.name).collect();
    job.command.len() <= MAX_COMMAND_BYTES
        && job.files.len() <= MAX_INPUT_FILES
        && bytes <= MAX_INPUT_BYTES
        && names.len() == job.files.len()
        && job.files.iter().all(|file| is_file_name(&file.name))
}

/// Whether `name` is one name of a file: no path, no control character, not `.` or `..`, at most [`MAX_NAME_BYTES`].
#[must_use]
pub fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control())
}

/// `text` when it is within [`MAX_TEXT_BYTES`], else its start and its end around a line that says how much is
/// missing: what a command prints last is often what matters.
#[must_use]
pub fn cut_middle(text: &str) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text.to_owned();
    }
    // the line in the middle needs less than this
    const ROOM: usize = 64;
    let half = (MAX_TEXT_BYTES - ROOM) / 2;
    let mut head = half;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - half;
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    format!(
        "{}\n[... {} bytes left out ...]\n{}",
        &text[..head],
        tail - head,
        &text[tail..]
    )
}

mod base64_bytes {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use serde::{Deserialize as _, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = std::borrow::Cow::<str>::deserialize(deserializer)?;
        STANDARD
            .decode(text.as_bytes())
            .map_err(|_| serde::de::Error::custom("not base64"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn file(name: &str, bytes: usize) -> WorkFile {
        WorkFile {
            name: name.to_owned(),
            data: vec![7; bytes],
        }
    }

    fn done(files: Vec<WorkFile>) -> Done {
        Done {
            files,
            ..Done::default()
        }
    }

    #[test]
    fn the_wire_is_json_with_base64_files() {
        let job = Job {
            command: "ls".into(),
            files: vec![WorkFile {
                name: "a.txt".into(),
                data: b"hi".to_vec(),
            }],
        };
        let json = serde_json::to_string(&job).unwrap();
        assert_eq!(
            json,
            r#"{"command":"ls","files":[{"name":"a.txt","data":"aGk="}]}"#
        );
        assert_eq!(serde_json::from_str::<Job>(&json).unwrap(), job);
        let answer = r#"{"exitCode":1,"stdout":"","stderr":"no","stopped":"time","leftOut":[{"name":"d","why":"folder"}]}"#;
        let read: Done = serde_json::from_str(answer).unwrap();
        assert_eq!(read.stopped, Some(Stopped::Time));
        assert_eq!(read.left_out[0].why, LeftOutWhy::Folder);
    }

    #[test]
    fn a_name_that_is_a_path_is_no_name() {
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "/etc/passwd",
            "a\\b",
            "a\nb",
            &"x".repeat(256),
        ] {
            assert!(!is_file_name(bad), "{bad:?}");
        }
        for good in ["a", ".env", "..a", "Bericht März.pdf"] {
            assert!(is_file_name(good), "{good:?}");
        }
    }

    #[test]
    fn an_answer_over_a_limit_or_with_a_path_is_refused_whole() {
        assert!(done(vec![file("a", 1), file("b", 1)]).checked().is_some());
        assert!(done(vec![file("../a", 1)]).checked().is_none());
        assert!(done(vec![file("a", 1), file("a", 1)]).checked().is_none());
        assert!(
            done(vec![file("a", MAX_OUTPUT_FILE_BYTES + 1)])
                .checked()
                .is_none()
        );
        let many = (0..=MAX_OUTPUT_FILES)
            .map(|n| file(&n.to_string(), 1))
            .collect();
        assert!(done(many).checked().is_none());
        let heavy = (0..3)
            .map(|n| file(&n.to_string(), MAX_OUTPUT_FILE_BYTES))
            .collect();
        assert!(done(heavy).checked().is_none());
    }

    #[test]
    fn a_long_text_keeps_its_start_and_its_end() {
        let text = format!("start{}end", "ä".repeat(MAX_TEXT_BYTES));
        let cut = cut_middle(&text);
        assert!(cut.len() <= MAX_TEXT_BYTES);
        assert!(cut.starts_with("start") && cut.ends_with("end"));
        assert!(cut.contains("bytes left out"));
        assert_eq!(cut_middle("short"), "short");
    }

    #[test]
    fn a_job_holds_its_limits_or_is_refused() {
        let job = |files| Job {
            command: "ls".into(),
            files,
        };
        assert!(is_within_limits(&job(vec![file("a", 1)])));
        assert!(!is_within_limits(&job(vec![file("a", 1), file("a", 1)])));
        assert!(!is_within_limits(&job(vec![file(
            "a",
            MAX_INPUT_BYTES + 1
        )])));
        assert!(!is_within_limits(&Job {
            command: "x".repeat(MAX_COMMAND_BYTES + 1),
            files: vec![]
        }));
    }

    #[test]
    fn debug_shows_no_word_of_a_person() {
        let job = Job {
            command: "echo secret-word".into(),
            files: vec![WorkFile {
                name: "secret-name".into(),
                data: b"secret-data".to_vec(),
            }],
        };
        assert!(!format!("{job:?}").contains("secret"));
        let done = Done {
            stdout: "secret".into(),
            files: job.files,
            ..Done::default()
        };
        assert!(!format!("{done:?}").contains("secret"));
    }
}
