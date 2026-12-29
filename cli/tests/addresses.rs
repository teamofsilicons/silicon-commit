//! Which Commit and which Silicon Accounts the CLI talks to: flag, environment, saved
//! setting, saved session, default, in that order; and that a sign-in never reaches another
//! Silicon Accounts than its own.

mod support;

use serde_json::{Value, json};
use std::fs;
use support::{Home, json_output, now, run, session, stderr};
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

const PAGES: &str = "https://accounts.teamofsilicons.com";
const ACCOUNTS: &str = "https://backend.accounts.teamofsilicons.com";
const COMMIT: &str = "https://backend.commit.teamofsilicons.com";

/// `commit [args] accounts --json` with these variables: (backend, Silicon Accounts backend).
fn addresses(home: &Home, env: &[(&str, &str)], args: &[&str]) -> (String, String) {
    let mut command = home.command();
    command.envs(env.iter().copied()).args(args);
    let value = json_output(command.args(["accounts", "--json"]).output().unwrap());
    let text = |key: &str| value[key].as_str().unwrap().to_owned();
    (text("api_url"), text("accounts_backend_url"))
}

#[test]
fn a_flag_wins_over_the_environment_over_the_saved_setting_over_the_default() {
    let home = Home::new();
    let own = |n: u8| {
        (
            format!("https://commit{n}.example.org"),
            format!("https://accounts{n}.example.org"),
        )
    };
    assert_eq!(
        addresses(&home, &[], &[]),
        (COMMIT.to_owned(), ACCOUNTS.to_owned())
    );

    // The session of another deployment is used before the default.
    let (commit, accounts) = own(1);
    home.write_session(None, &session(&accounts, &commit, "a", "r", now() + 900));
    assert_eq!(addresses(&home, &[], &[]), own(1));

    let (commit, accounts) = own(2);
    for (name, url) in [
        ("backend-url", &commit),
        ("accounts-backend-url", &accounts),
    ] {
        let saved = home.command().args(["config", name, url]).output().unwrap();
        assert!(saved.status.success(), "{}", stderr(&saved));
        let shown = home.command().args(["config", name]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&shown.stdout).trim(), url);
    }
    assert_eq!(addresses(&home, &[], &[]), own(2));

    let (commit, accounts) = own(3);
    let env = [
        ("SILICON_COMMIT_BACKEND_URL", commit.as_str()),
        ("SILICON_ACCOUNTS_BACKEND_URL", accounts.as_str()),
    ];
    assert_eq!(addresses(&home, &env, &[]), own(3));

    let (commit, accounts) = own(4);
    let args = [
        "--backend-url",
        commit.as_str(),
        "--accounts-backend-url",
        accounts.as_str(),
    ];
    assert_eq!(addresses(&home, &env, &args), own(4));

    for name in ["backend-url", "accounts-backend-url"] {
        let unset = home.command().args(["config", name, "--unset"]).output();
        assert!(unset.unwrap().status.success());
    }
    assert_eq!(addresses(&home, &[], &[]), own(1));
}

#[test]
fn names_and_sign_ins_from_before_the_address_change_are_not_used() {
    let home = Home::new();
    let before = [
        ("COMMIT_API_URL", "https://commit.example.org"),
        ("ACCOUNTS_URL", "https://accounts.example.org"),
    ];
    let hosted = (COMMIT.to_owned(), ACCOUNTS.to_owned());
    assert_eq!(addresses(&home, &before, &[]), hosted);
    for flag in ["--api-url", "--accounts-url"] {
        let output = home
            .command()
            .args([flag, "https://example.org", "accounts"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{flag}");
    }

    // Version 2 was saved for addresses that no longer answer: a new sign-in, at the new ones.
    let mut earlier = session(
        PAGES,
        "https://api.commit.teamofsilicons.com",
        "a",
        "r",
        now() + 900,
    );
    earlier["version"] = json!(2);
    home.write_session(None, &earlier);
    let mut status = home.command();
    let found = json_output(status.args(["login", "status", "--json"]).output().unwrap());
    assert_eq!(found["authenticated"], false);
    assert_eq!(found["reason"], "legacy_session");
    assert_eq!(addresses(&home, &[], &[]), hosted);
}

#[tokio::test(flavor = "multi_thread")]
async fn another_silicon_accounts_asks_for_a_new_sign_in_and_gets_no_token() {
    let home = Home::new();
    let own = MockServer::start().await;
    let other = MockServer::start().await;
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/projects"))
        .and(header("authorization", "Bearer eyJ.saved"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"items": []})))
        .expect(1)
        .mount(&api)
        .await;
    home.write_session(
        None,
        &session(
            &own.uri(),
            &api.uri(),
            "eyJ.saved",
            "sar_saved",
            now() + 1500,
        ),
    );
    let mut save = home.command();
    save.args(["config", "accounts-backend-url", &other.uri()]);
    assert!(run(save).await.status.success());

    let mut list = home.command();
    list.args(["projects", "list"]);
    let refused = run(list).await;
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr(&refused).contains("signed_in_elsewhere"));
    assert!(other.received_requests().await.unwrap().is_empty());
    assert!(api.received_requests().await.unwrap().is_empty());

    // The sign-in was kept: going back to its Silicon Accounts is enough.
    let mut unset = home.command();
    unset.args(["config", "accounts-backend-url", "--unset"]);
    assert!(run(unset).await.status.success());
    let mut list = home.command();
    list.args(["projects", "list"]);
    json_output(run(list).await);
    assert!(other.received_requests().await.unwrap().is_empty());
}

#[test]
fn unusable_addresses_are_not_saved_and_damaged_settings_stop_a_sign_in() {
    let home = Home::new();
    for url in ["http://accounts.example.org", "accounts.example.org", ""] {
        for name in ["backend-url", "accounts-backend-url"] {
            let output = home.command().args(["config", name, url]).output().unwrap();
            assert_ne!(output.status.code(), Some(0), "{name} {url}");
        }
    }
    let file = home.state().join("settings.json");
    assert!(!file.exists());

    fs::create_dir_all(home.state()).unwrap();
    fs::write(&file, "not json").unwrap();
    let login = home
        .command()
        .args(["login", "--slt", "slt_example"])
        .output()
        .unwrap();
    assert_eq!(login.status.code(), Some(1));
    assert!(stderr(&login).contains("unreadable_settings"));
    // Discovery still answers, and says why the saved addresses were left out.
    let output = home
        .command()
        .args(["accounts", "--json"])
        .output()
        .unwrap();
    assert!(stderr(&output).contains("damaged"));
    let found: Value = json_output(output);
    assert_eq!(found["accounts_backend_url"], ACCOUNTS);
}
