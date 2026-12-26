//! `links` (ADR 0064): the GitHub App a person authorizes to link their account. A good file, every
//! kind of mistake named by its key, and the client secret read from a reference and never printed.
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

mod support;

use orch_config::SecretRef;
use support::{Fake, LONG, lines, load};

const HEAD: &str = "\
version: 1
database:
  url: { env: DATABASE_URL }
agents:
  file: agents.yaml
secrets:
  store: pg
  pg:
    current: k1
    keys:
      - { id: k1, key: { env: K1 } }
";

const K1: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
const CLIENT_SECRET: &str = "test-only-github-client-secret";

fn env() -> Fake {
    Fake::default()
        .env("DATABASE_URL", "postgres://u:pw@db/orch")
        .env("K1", K1)
        .env("GITHUB_CLIENT_SECRET", CLIENT_SECRET)
        .env("TOOLS", LONG)
}

const GOOD: &str = "\
links:
  github:
    clientId: Iv1.test-only
    clientSecret: { env: GITHUB_CLIENT_SECRET }
    redirectUris:
      - https://chat.example.test/settings/connections/github
      - http://127.0.0.1:41731/callback
";

fn with(links: &str) -> String {
    format!("{HEAD}{links}")
}

#[test]
fn a_file_without_the_section_links_nothing() {
    let valid = load(HEAD, &env()).unwrap();
    assert!(valid.config.links.is_none());
    assert!(valid.secrets.links_github_client_secret.is_none());
}

#[test]
fn a_good_section_is_read_with_the_defaults_and_the_secret_resolved() {
    let valid = load(&with(GOOD), &env()).unwrap();
    let github = valid
        .config
        .links
        .as_ref()
        .unwrap()
        .github
        .as_ref()
        .unwrap();
    assert_eq!(github.client_id, "Iv1.test-only");
    assert_eq!(github.web_url, "https://github.com");
    assert_eq!(github.api_url, "https://api.github.com");
    assert_eq!(github.redirect_uris.len(), 2);
    assert_eq!(
        github.client_secret,
        SecretRef::Env("GITHUB_CLIENT_SECRET".to_owned())
    );
    assert_eq!(
        valid
            .secrets
            .links_github_client_secret
            .as_ref()
            .unwrap()
            .expose(),
        CLIENT_SECRET
    );
}

#[test]
fn the_client_secret_is_never_printed() {
    let valid = load(&with(GOOD), &env()).unwrap();
    let shown = format!("{:?} {:?}", valid.secrets, valid.config.links);
    assert!(!shown.contains(CLIENT_SECRET), "{shown}");
}

#[test]
fn the_addresses_of_github_can_be_set() {
    let text = with(&GOOD.replace(
        "    redirectUris:",
        "    webUrl: http://github.example.test:3000\n    apiUrl: http://github.example.test:3000/api/v3\n    redirectUris:",
    ));
    let valid = load(&text, &env()).unwrap();
    let github = valid.config.links.unwrap().github.unwrap();
    assert_eq!(github.web_url, "http://github.example.test:3000");
    assert_eq!(github.api_url, "http://github.example.test:3000/api/v3");
}

#[test]
fn it_needs_the_secrets_section_that_seals_the_tokens() {
    let head =
        "version: 1\ndatabase:\n  url: { env: DATABASE_URL }\nagents:\n  file: agents.yaml\n";
    assert_eq!(
        lines(load(&format!("{head}{GOOD}"), &env())),
        ["links: needs the secrets section: the tokens of a linked account are kept sealed there"]
    );
}

#[test]
fn the_addresses_of_github_are_base_urls_without_a_trailing_slash() {
    for (key, bad) in [
        ("webUrl", "ftp://github.example.test"),
        ("webUrl", "https://github.example.test/"),
        ("apiUrl", "https://u:p@api.example.test"),
        ("apiUrl", "https://api.example.test?a=1"),
        ("apiUrl", "not a url"),
    ] {
        let text = with(&GOOD.replace(
            "    redirectUris:",
            &format!("    {key}: '{bad}'\n    redirectUris:"),
        ));
        let errors = lines(load(&text, &env()));
        assert_eq!(errors.len(), 1, "{bad}: {errors:?}");
        assert!(
            errors[0].starts_with(&format!("links.github.{key}: ")),
            "{errors:?}"
        );
    }
}

#[test]
fn a_redirect_page_is_https_or_a_loopback_listener() {
    for bad in [
        "http://chat.example.test/callback",
        "http://localhost:4000/callback",
        "https://u:p@chat.example.test/x",
        "https://chat.example.test/x#frag",
        "ftp://chat.example.test/x",
        "chat.example.test/x",
        "http://127.0.0.1/callback",
    ] {
        let text = with(&GOOD.replace("http://127.0.0.1:41731/callback", bad));
        let errors = lines(load(&text, &env()));
        assert_eq!(errors.len(), 1, "{bad}: {errors:?}");
        assert!(
            errors[0].starts_with("links.github.redirectUris[1]: "),
            "{errors:?}"
        );
    }
    let twice = with(&GOOD.replace(
        "http://127.0.0.1:41731/callback",
        "https://chat.example.test/settings/connections/github",
    ));
    assert_eq!(
        lines(load(&twice, &env())),
        ["links.github.redirectUris[1]: is listed twice"]
    );
}

#[test]
fn at_least_one_and_at_most_eight_pages_are_listed() {
    let none = with(
        "links:\n  github:\n    clientId: x\n    clientSecret: { env: GITHUB_CLIENT_SECRET }\n    redirectUris: []\n",
    );
    let errors = lines(load(&none, &env()));
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with("links.github.redirectUris: ")),
        "{errors:?}"
    );
    let nine: String = (0..9)
        .map(|i| format!("      - https://c{i}.example.test/x\n"))
        .collect();
    let many = with(&format!(
        "links:\n  github:\n    clientId: x\n    clientSecret: {{ env: GITHUB_CLIENT_SECRET }}\n    redirectUris:\n{nine}"
    ));
    let errors = lines(load(&many, &env()));
    assert!(
        errors
            .iter()
            .any(|e| e.starts_with("links.github.redirectUris: ")),
        "{errors:?}"
    );
}

#[test]
fn the_client_id_has_no_space_and_the_secret_resolves_and_is_not_empty() {
    let text = with(&GOOD.replace("Iv1.test-only", "'Iv1 test'"));
    let errors = lines(load(&text, &env()));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("links.github.clientId: "),
        "{errors:?}"
    );

    let missing = Fake::default()
        .env("DATABASE_URL", "postgres://u:pw@db/orch")
        .env("K1", K1);
    let errors = lines(load(&with(GOOD), &missing));
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("links.github.clientSecret: "),
        "{errors:?}"
    );
    assert!(!errors[0].contains(CLIENT_SECRET));
}

#[test]
fn an_unknown_member_is_refused() {
    let text = with(&GOOD.replace("clientId:", "clientID:"));
    assert!(load(&text, &env()).is_err());
}

const PROVISIONER: &str = "\
auth:
  mode: jwt
  jwt: { issuer: 'https://idp.example/realms/main', audiences: [web], userClaim: sub }
provisioner:
  url: http://platform-api:8080
  kinds: [coder]
  forms:
    coder: { kind: coder, model: { endpoint: main } }
  credentials:
    type: dev-oidc
    tokenUrl: http://mock-oidc:8080/token
    clientId: orchestrator
    clientSecret: { env: GITHUB_CLIENT_SECRET }
    user: dev@example.com
    audience: platform
    roles: [\"platform:agents.own\"]
";

const OWN_APP: &str = "\
links:
  githubApps:
    connectPage: https://chat.example.test/connect/github
    returnUrl: https://chat.example.test/connect/github/done
";

#[test]
fn an_app_of_the_persons_own_needs_the_platform_and_nothing_else() {
    let bare = HEAD.split("secrets:").next().unwrap();
    let valid = load(&format!("{bare}{PROVISIONER}{OWN_APP}"), &env()).unwrap();
    let apps = valid.config.links.unwrap().github_apps.unwrap();
    assert_eq!(
        apps.connect_page,
        "https://chat.example.test/connect/github"
    );
    assert_eq!(
        apps.return_url,
        "https://chat.example.test/connect/github/done"
    );
    assert!(valid.secrets.links_github_client_secret.is_none());
}

#[test]
fn an_app_of_the_persons_own_is_one_way_and_its_pages_are_plain_addresses() {
    let bad = GOOD.to_owned()
        + "  githubApps: { connectPage: 'http://chat.example.test/x', returnUrl: 'https://c.example/y?z=1' }\n";
    let errors = lines(load(&with(&bad), &env()));
    for start in [
        "links.githubApps: goes without links.github",
        "links.githubApps: needs the provisioner section",
        "links.githubApps.connectPage: expected an https URL",
        "links.githubApps.returnUrl: expected an https URL",
    ] {
        assert!(
            errors.iter().any(|e| e.starts_with(start)),
            "{start}: {errors:?}"
        );
    }
    assert_eq!(errors.len(), 4, "{errors:?}");
}
