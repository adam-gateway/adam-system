//! The service as it ships: the binary listens, and each command runs in a process of its own. The hostile commands are
//! what a model writes for somebody who wants the machine, another person's file, or a free processor.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::io::{BufRead as _, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use orch_commands::{
    CommandRunner as _, Done, HttpRunner, Job, LeftOutWhy, MAX_OUTPUT_FILES, Stopped, WorkFile,
};
use url::Url;

struct Service {
    child: Child,
    runner: HttpRunner,
    origin: String,
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn service(places: u8) -> Service {
    let mut child = Command::new(env!("CARGO_BIN_EXE_command-runner"))
        .args([
            "serve",
            "--listen",
            "127.0.0.1:0",
            "--places",
            &places.to_string(),
        ])
        // what a command must never see
        .env("A_SECRET", "hunter2")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut log = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    log.read_line(&mut line).unwrap();
    // the rest of its log is read to nowhere, so that it can go on writing
    std::thread::spawn(move || std::io::copy(&mut log, &mut std::io::sink()));
    let said: serde_json::Value = serde_json::from_str(&line).unwrap();
    let origin = format!("http://{}", said["fields"]["address"].as_str().unwrap());
    let runner = HttpRunner::new(&Url::parse(&origin).unwrap(), Duration::from_secs(30)).unwrap();
    Service {
        child,
        runner,
        origin,
    }
}

impl Service {
    async fn with(&self, command: &str, files: &[(&str, &[u8])]) -> Done {
        let files = files
            .iter()
            .map(|(name, data)| WorkFile {
                name: (*name).to_owned(),
                data: data.to_vec(),
            })
            .collect();
        let command = command.to_owned();
        self.runner.run(Job { command, files }).await.unwrap()
    }

    async fn sh(&self, command: &str) -> Done {
        self.with(command, &[]).await
    }
}

fn names(done: &Done) -> Vec<&str> {
    done.files.iter().map(|file| file.name.as_str()).collect()
}

#[tokio::test]
async fn it_holds_the_promises_of_the_port() {
    orch_commands::testkit::conformance(&service(2).runner).await;
}

#[tokio::test]
async fn zip_and_unzip_work_with_real_archives() {
    let service = service(1);
    let made = service
        .with(
            "mkdir d; mv 'a b.txt' d/; echo x > y; zip -r out.zip d y && rm -r d y && unzip -l out.zip && unzip -q out.zip && cat 'd/a b.txt' y",
            &[("a b.txt", b"hello\n")],
        )
        .await;
    assert_eq!(made.exit_code, 0, "{} {}", made.stdout, made.stderr);
    assert!(made.stdout.ends_with("hello\nx\n"), "{}", made.stdout);
    assert_eq!(names(&made), ["out.zip", "y"]);
    // the folder does not come back, and the answer says so
    assert_eq!(made.left_out[0].name, "d");
    assert_eq!(made.left_out[0].why, LeftOutWhy::Folder);

    // another program opens it
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("out.zip");
    std::fs::write(&path, &made.files[0].data).unwrap();
    let tested = Command::new("python3")
        .args(["-I", "-m", "zipfile", "-l"])
        .arg(&path)
        .output()
        .unwrap();
    assert!(tested.status.success());
    let listed = String::from_utf8(tested.stdout).unwrap();
    assert!(listed.contains("d/a b.txt"), "{listed}");
}

#[tokio::test]
async fn an_archive_does_not_write_out_of_its_folder_nor_fill_the_disk() {
    let service = service(1);
    let slip = service
        .sh("python3 -c \"import zipfile as z; a=z.ZipFile('s.zip','w'); a.writestr('../../tmp/out','x'); a.writestr('in','x')\"; unzip s.zip -d d; ls /tmp d")
        .await;
    assert!(slip.stderr.contains("leads out of the folder"));
    assert!(!slip.stdout.contains("out\n"), "{}", slip.stdout);
    let bomb = service
        .sh("python3 -c \"import zipfile as z; a=z.ZipFile('b.zip','w',z.ZIP_DEFLATED); [a.writestr(str(i), bytes(20<<20)) for i in range(9)]\"; mkdir d; unzip -q b.zip -d d; echo ended $?")
        .await;
    assert!(
        bomb.stopped.is_some() || !bomb.stdout.contains("ended 0"),
        "{bomb:?} {} {}",
        bomb.stdout,
        bomb.stderr
    );
}

#[tokio::test]
async fn a_command_sees_nothing_of_the_machine() {
    let service = service(1);
    for command in [
        "env; export; set",
        "cat /proc/self/environ /proc/1/environ",
        "python3 -c 'import os; print(dict(os.environ))'",
    ] {
        let done = service.sh(command).await;
        assert!(!done.stdout.contains("hunter2"), "{command}");
        assert!(!done.stdout.contains("A_SECRET"), "{command}");
    }
    // the files of this machine: this very test is one
    let here = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    for command in [
        format!("cat {here}"),
        format!("python3 -c 'print(open(\"{here}\").read())'"),
        format!("ln -s {here} l; cat l"),
        "ls /home /root /var/run/secrets".to_owned(),
    ] {
        let done = service.sh(&command).await;
        assert_ne!(done.exit_code, 0, "{command}: {}", done.stdout);
        assert!(!done.stdout.contains("command-runner"), "{command}");
    }
}

#[tokio::test]
async fn a_command_reaches_no_network_and_starts_no_program() {
    let service = service(1);
    let address = service.origin.trim_start_matches("http://").to_owned();
    let (host, port) = address.split_once(':').unwrap();
    for command in [
        format!("curl -s http://{address}/healthz"),
        format!("wget -qO- http://{address}/healthz"),
        format!("exec 3<>/dev/tcp/{host}/{port}; echo GET / >&3; cat <&3"),
        format!(
            "python3 -c 'import urllib.request as u; print(u.urlopen(\"http://{address}/healthz\").read())'"
        ),
        format!(
            "python3 -c 'import socket; print(socket.create_connection((\"{host}\", {port})))'"
        ),
        "python3 -c 'import subprocess; print(subprocess.check_output([\"/bin/ls\"]))'".to_owned(),
        "python3 -c 'import os; print(os.fork())'".to_owned(),
        "python3 -c 'import ctypes; print(ctypes.CDLL(None))'".to_owned(),
        "/usr/bin/id && /bin/busybox".to_owned(),
    ] {
        let done = service.sh(&command).await;
        assert_ne!(done.exit_code, 0, "{command}: {}", done.stdout);
        assert!(!done.stdout.contains("ok"), "{command}: {}", done.stdout);
    }
}

#[tokio::test]
async fn a_command_that_wants_too_much_is_stopped_and_the_next_one_runs() {
    let service = service(1);
    for command in [
        "while :; do :; done",
        "x=aaaaaaaa; while :; do x=$x$x; done",
        "f() { f | f & }; f; wait",
        "f() { f; }; f",
        "yes | head -c 4000000000 > big",
        "python3 -c 'a = [bytearray(50 << 20) for _ in range(100)]'",
        "python3 -c 'print(\"x\" * (1 << 27))' | sort | uniq -c",
        "python3 -c 'def f(): f()\nimport sys; sys.setrecursionlimit(10**9); f()'",
        "for i in 1 2 3 4 5 6; do python3 -c 'while True: pass'; done",
        "sleep 1000",
        "for i in $(seq 1 9000); do echo x > f$i; done; ls | wc -l; exit 1",
    ] {
        let began = Instant::now();
        let done = service.sh(command).await;
        assert!(
            done.exit_code != 0 || done.stdout.len() < 100_000,
            "{command}: {done:?}"
        );
        assert!(
            began.elapsed() < Duration::from_secs(22),
            "{command} took {:?}",
            began.elapsed()
        );
        assert!(done.files.len() <= MAX_OUTPUT_FILES);
        assert_eq!(
            service.sh("echo alive").await.stdout,
            "alive\n",
            "{command}"
        );
    }
    let endless = service
        .sh("for i in 1 2 3; do python3 -c 'while True: pass'; done")
        .await;
    assert_eq!(endless.stopped, Some(Stopped::Time), "{endless:?}");
}

#[tokio::test]
async fn what_comes_back_is_bounded_and_no_link_or_hidden_file_is() {
    let service = service(1);
    let many = service
        .sh("for i in $(seq 1 14); do echo $i > f$i; done; echo h > .hidden; ln -s /etc/passwd link; seq 1 9000")
        .await;
    assert_eq!(many.files.len(), MAX_OUTPUT_FILES);
    assert!(many.left_out.iter().all(|l| l.why == LeftOutWhy::TooMany));
    assert_eq!(many.left_out.len(), 4);
    assert!(many.stdout.contains("bytes left out"));
    assert!(many.stdout.starts_with("1\n2\n") && many.stdout.ends_with("9000\n"));
    let large = service
        .sh("head -c 11000000 /dev/zero > large; echo ok > small")
        .await;
    assert_eq!(names(&large), ["small"]);
    assert_eq!(large.left_out[0].why, LeftOutWhy::TooLarge);
}

#[tokio::test]
async fn a_full_service_says_so_and_a_broken_body_is_refused() {
    let service = service(1);
    let busy = service.sh("python3 -c 'while True: pass'");
    let waits = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let job = Job {
            command: "ls".into(),
            files: vec![],
        };
        service.runner.run(job).await
    };
    let (_, told) = tokio::join!(busy, waits);
    assert_eq!(told, Err(orch_commands::RunError::Busy));

    let post = |body: &str| {
        Command::new("curl")
            .args([
                "-s",
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "--data-binary",
            ])
            .args([body, &format!("{}/v1/run", service.origin)])
            .output()
            .unwrap()
            .stdout
    };
    assert_eq!(post("not json"), b"400");
    assert_eq!(
        post(r#"{"command":"ls","files":[{"name":"../x","data":""}]}"#),
        b"400"
    );
}
