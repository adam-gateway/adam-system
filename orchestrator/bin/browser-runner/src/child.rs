//! One browser: a process that lowers its own limits and becomes Obscura, and the pipes it is spoken to over.

use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::Stdio;

use anyhow::Context as _;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use orch_browser::{Answer, MAX_WIRE_BYTES, Tool};
use rustix::process::{Resource, Rlimit, setrlimit};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

/// What it may map to write to. A browser maps far more than it uses (1.2 GiB for 230 MiB in use, 0.3.0, 2026-12-29), so
/// this stops a runaway only: the pool ends one that uses more than its share.
const DATA_BYTES: u64 = 3 * 1024 * 1024 * 1024;
/// The most processor time of its whole life. A page costs seconds; what is worth stealing costs days.
const CPU_SECS: u64 = 300;

/// Lowers the limits of this process for good and becomes `obscura mcp`.
///
/// # Errors
/// A limit cannot be set, or the program cannot be started. It does not come back otherwise.
pub fn become_browser(obscura: &Path) -> anyhow::Result<()> {
    for (resource, most) in [
        (Resource::Data, DATA_BYTES),
        (Resource::Cpu, CPU_SECS),
        (Resource::Core, 0),
        (Resource::Nofile, 256),
        (Resource::Fsize, 32 * 1024 * 1024),
    ] {
        let limit = Rlimit {
            current: Some(most),
            maximum: Some(most),
        };
        setrlimit(resource, limit).context("a limit could not be set")?;
    }
    // never --stealth, never --allow-private-network
    let error = std::process::Command::new(obscura).arg("mcp").exec();
    Err(error).context("the browser could not be started")
}

/// A browser that runs. Dropped, it is killed.
pub struct Process {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    asked: u64,
}

impl Process {
    /// Starts one, with nothing of this process's environment.
    pub fn start(obscura: &Path) -> std::io::Result<Self> {
        let mut child = Command::new(std::env::current_exe()?)
            .arg("exec")
            .arg(obscura)
            .env_clear()
            // it asks for a home and a place for its files; the pod gives a small one in memory
            .env("HOME", "/tmp")
            .env("TMPDIR", "/tmp")
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(std::io::Error::other("the process has no pipes"));
        };
        Ok(Process {
            child,
            input,
            output: BufReader::new(output),
            asked: 0,
        })
    }

    /// Its process id, while it runs.
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    /// Calls `tool`. After an error the process is of no more use: what it says next may answer this call.
    pub async fn call(
        &mut self,
        tool: Tool,
        arguments: &Map<String, Value>,
    ) -> std::io::Result<Answer> {
        self.asked += 1;
        let mut line = serde_json::to_vec(&json!({
            "jsonrpc": "2.0", "id": self.asked, "method": "tools/call",
            "params": {"name": tool.name(), "arguments": arguments},
        }))?;
        line.push(b'\n');
        self.input.write_all(&line).await?;
        self.input.flush().await?;
        let mut answer = Vec::new();
        (&mut self.output)
            .take(MAX_WIRE_BYTES as u64)
            .read_until(b'\n', &mut answer)
            .await?;
        if answer.last() != Some(&b'\n') {
            return Err(std::io::Error::other("it ended, or said too much"));
        }
        let said: Value = serde_json::from_slice(&answer)?;
        if said["id"] != json!(self.asked) {
            return Err(std::io::Error::other("it answered another call"));
        }
        answer_of(&said["result"]).ok_or_else(|| std::io::Error::other("its answer is not one"))
    }

    /// Kills it and waits until its memory is free.
    pub async fn end(mut self) {
        let _ = self.child.kill().await;
    }
}

/// The result of `tools/call`: its texts, and its last picture.
fn answer_of(result: &Value) -> Option<Answer> {
    let mut answer = Answer {
        failed: result["isError"] == json!(true),
        ..Answer::default()
    };
    for block in result["content"].as_array()? {
        match block["type"].as_str()? {
            "text" => {
                if !answer.text.is_empty() {
                    answer.text.push('\n');
                }
                answer.text.push_str(block["text"].as_str()?);
            }
            "image" if block["mimeType"] == json!("image/png") => {
                answer.picture = Some(STANDARD.decode(block["data"].as_str()?).ok()?);
            }
            _ => {}
        }
    }
    answer.checked()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_obscura_says_is_an_answer_or_nothing() {
        let said = json!({"content": [{"type": "text", "text": "Error: no"}], "isError": true});
        let answer = answer_of(&said).unwrap();
        assert!(answer.failed && answer.text == "Error: no");
        let png = STANDARD.encode(b"\x89PNG\r\n\x1a\nrest");
        let picture = json!({"content": [{"type": "image", "mimeType": "image/png", "data": png}]});
        assert!(answer_of(&picture).unwrap().picture.is_some());
        for bad in [
            json!(null),
            json!({"content": [{"type": "image", "mimeType": "image/png", "data": "aGk="}]}),
        ] {
            assert!(answer_of(&bad).is_none());
        }
    }
}
