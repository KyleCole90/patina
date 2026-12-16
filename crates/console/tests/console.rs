//! Run with a provisioned Canvas test database. These cases must never write.
use std::io::Write;
use std::process::{Command, Stdio};

fn console() -> Command {
    Command::new(env!("CARGO_BIN_EXE_canvas-console"))
}

#[test]
fn help_does_not_require_database_credentials() {
    let output = console().env_clear().arg("--help").output().unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8(output.stdout)
            .unwrap()
            .contains("user login ROOT_ID LOGIN")
    );
}

#[test]
fn missing_command_is_rejected_before_connecting() {
    let output = console().env_clear().arg("-c").output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr).unwrap().contains("canvas-console"));
}

#[test]
#[ignore = "requires a provisioned Canvas test database"]
fn batch_stops_at_the_first_invalid_command() {
    let mut child = console()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"setting get missing_console_test_setting\njobs hold abc\nshards\n")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert_eq!(output.stdout, b"null\n");
}

#[test]
#[ignore = "requires a provisioned Canvas test database"]
fn invalid_commands_fail_without_printing_a_result() {
    for line in [
        "user sis invalid-root example",
        "setting set demo true",
        "setting set demo unquoted",
        "jobs hold",
        "jobs run q extra",
        "plugin set sessions {\"session_timeout\":\"19\"}",
        "plugin set unknown {}",
        "plugin set google_drive {\"client_secret_enc\":\"forged\"}",
        "plugin set sessions []",
        "cache clear nonexistent",
        "jobs requeue abc",
        "on 1 user 10000000000000",
        "enrollment 1 1 unknown",
        "flag set UnknownContext 1 demo on",
    ] {
        let output = console().args(["-c", line]).output().unwrap();
        assert!(!output.status.success(), "{line}");
        assert!(output.stdout.is_empty(), "{line}");
        assert!(!output.stderr.is_empty(), "{line}");
    }
}
