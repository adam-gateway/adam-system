//! `cargo xtask ci test-part <part>`: one part of the orchestrator workspace's tests, or every part in
//! turn without an argument, as a developer runs them.
//!
//! The workspace has about 780 test programs, and building and linking them in one job took 63 of its
//! 80 minutes (2026-12-28). `orchestrator.yml` runs one job per part, and each builds only its own packages.
//! [`PARTS`] names the packages of every part but two: `rest` is the workspace minus those, so a new
//! crate is always tested, and `features` is the binary's builds with other features.

use anyhow::Result;

use crate::util::{Cmd, pass_on, refuse, root};

/// The packages of each named part, grouped so that the parts take about as long as each other.
pub const PARTS: &[(&str, &[&str])] = &[
    ("app", &["orch-app", "orch-core", "orch-ports"]),
    (
        "surfaces",
        &[
            "orch-api",
            "orch-agui-projection",
            "orch-surface-agui",
            "orch-surface-thread-tools",
        ],
    ),
    (
        "stores",
        &[
            "orch-e2e",
            "orch-store-postgres",
            "orch-store-sqlite",
            "orch-agent-a2a",
        ],
    ),
];

/// The binary with other features than its default ones; the workspace run cannot cover them.
const FEATURES: &[&[&str]] = &[
    &[
        "--no-default-features",
        "--features",
        "auth-header",
        "--bins",
    ],
    // the build without `push-webpush` refuses a `push` section (`a_build_without_the_feature_refuses_the_section`)
    &[
        "--no-default-features",
        "--features",
        "auth-header,secrets-pg",
        "--bins",
    ],
    &["--features", "provisioner-dac-plane"],
    &["--features", "agent-local"],
];

/// Every part, in the order of `orchestrator.yml`'s matrix.
pub fn names() -> Vec<&'static str> {
    let mut out: Vec<_> = PARTS.iter().map(|(name, _)| *name).collect();
    out.extend(["rest", "features"]);
    out
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

/// The `cargo` commands of a part; `None` for a name that is no part.
pub fn commands(part: &str) -> Option<Vec<Vec<String>>> {
    let nextest = |packages: Vec<String>| {
        let mut args = words(&["nextest", "run", "--locked", "--profile", "ci"]);
        args.extend(packages);
        args
    };
    if let Some((_, packages)) = PARTS.iter().find(|(name, _)| *name == part) {
        return Some(vec![nextest(
            packages.iter().flat_map(|p| words(&["-p", p])).collect(),
        )]);
    }
    match part {
        "rest" => {
            let mut packages = words(&["--workspace"]);
            for package in PARTS.iter().flat_map(|(_, packages)| *packages) {
                packages.extend(words(&["--exclude", package]));
            }
            // nextest does not run doctests: this part runs those of every package.
            Some(vec![
                nextest(packages),
                words(&["test", "--doc", "--workspace", "--locked"]),
            ])
        }
        "features" => Some(
            FEATURES
                .iter()
                .map(|features| {
                    let mut args = words(&["test", "--locked", "-p", "orchestrator"]);
                    args.extend(words(features));
                    args
                })
                .collect(),
        ),
        _ => None,
    }
}

pub fn run(part: Option<&str>) -> Result<()> {
    let parts: Vec<&str> = match part {
        Some(part) => vec![part],
        None => names(),
    };
    for part in parts {
        let Some(commands) = commands(part) else {
            refuse!("no test part {part}; the parts are {}", names().join(", "));
        };
        for args in commands {
            let workspace = root().join("orchestrator");
            pass_on(Cmd::new("cargo").dir(workspace).args(&args).status()?)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_package_exists_and_is_in_one_part() {
        let mut seen = std::collections::BTreeSet::new();
        for package in PARTS.iter().flat_map(|(_, packages)| *packages) {
            let dir = package.trim_start_matches("orch-");
            let manifest = root().join(format!("orchestrator/crates/{dir}/Cargo.toml"));
            let text = std::fs::read_to_string(&manifest)
                .unwrap_or_else(|e| panic!("{}: {e}", manifest.display()));
            assert!(
                text.contains(&format!("name = \"{package}\"")),
                "{package} is not the package of {}",
                manifest.display()
            );
            assert!(seen.insert(package), "{package} is in two parts");
        }
    }

    #[test]
    fn the_rest_is_the_workspace_without_the_named_packages() {
        let rest = commands("rest").unwrap();
        let line = rest[0].join(" ");
        assert!(line.contains("--workspace"), "{line}");
        for package in PARTS.iter().flat_map(|(_, packages)| *packages) {
            assert!(line.contains(&format!("--exclude {package}")), "{package}");
        }
        assert_eq!(rest[1].join(" "), "test --doc --workspace --locked");
        assert!(commands("nothing").is_none());
    }

    #[test]
    fn the_workflow_runs_every_part() {
        let text =
            std::fs::read_to_string(root().join(".github/workflows/orchestrator.yml")).unwrap();
        let matrix = format!("part: [{}]", names().join(", "));
        assert!(text.contains(&matrix), "orchestrator.yml has no `{matrix}`");
        assert!(text.contains("cargo xtask ci test-part ${{ matrix.part }}"));
    }
}
