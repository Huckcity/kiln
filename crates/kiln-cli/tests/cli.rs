//! The kiln binary: exit codes and output formats.

use std::process::Command;

fn kiln() -> Command {
    Command::new(env!("CARGO_BIN_EXE_kiln"))
}

fn fixture(name: &str) -> String {
    format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn exit_codes() {
    let ok = kiln()
        .args([
            "validate",
            "--no-terminology-packages",
            "--no-tx",
            &fixture("patient-ok.json"),
        ])
        .output()
        .unwrap();
    assert_eq!(
        ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let bad = kiln()
        .args([
            "validate",
            "--no-terminology-packages",
            "--no-tx",
            &fixture("patient-unknown-prop.json"),
        ])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stdout).contains("Unrecognized property 'nickname'"));
    let usage = kiln().args(["validate", "--bogus"]).output().unwrap();
    assert_eq!(usage.status.code(), Some(2));
}

#[test]
fn operation_outcome_output() {
    let out = kiln()
        .args([
            "validate",
            "--no-terminology-packages",
            "--no-tx",
            "--output",
            "outcome",
            &fixture("patient-bad-date.json"),
        ])
        .output()
        .unwrap();
    let j = kiln::json::parse(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert_eq!(j.str_at("resourceType"), Some("OperationOutcome"));
    let issues = j.get("issue").unwrap().as_array().unwrap();
    assert!(issues.iter().any(|i| i.str_at("severity") == Some("error")));
}

#[test]
fn fhirpath_command() {
    let out = kiln()
        .args([
            "fhirpath",
            "Patient.name.family",
            &fixture("patient-ok.json"),
        ])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Bloggs");
}

#[test]
fn pro_features_need_a_licence() {
    let out = kiln()
        .env("KILN_CONFIG", std::env::temp_dir().join("kiln-no-licence"))
        .env_remove("KILN_LICENSE")
        .args([
            "validate",
            "--no-terminology-packages",
            "--no-tx",
            "--report",
            "junit:out.xml",
            &fixture("patient-ok.json"),
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("Kiln Pro"));
}
