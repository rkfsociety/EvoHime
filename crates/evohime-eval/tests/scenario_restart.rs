//! Cross-process offline recovery through the actual eval executable.
use evohime_local_storage::LocalDatabase;
use serde_json::Value;
use std::process::{Command, Output};

fn invoke(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_evohime-eval"))
        .args(["scenario", "approval-v1"])
        .args(args)
        .output()
        .unwrap()
}
fn success(args: &[&str]) -> Value {
    let output = invoke(args);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn cli_reopens_after_effect_and_rejects_pending_or_changed_identity() {
    let dir = std::env::temp_dir().join(format!(
        "evohime-eval-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("scenario.sqlite");
    let path = file.to_str().unwrap();
    let first = success(&[
        "--seed",
        "7",
        "--attempts",
        "2",
        "--db",
        path,
        "--stop-after",
        "3",
    ]);
    assert_eq!(first["status"], "checkpoint");
    assert_eq!(first["turns"], 3);
    let approved = success(&[
        "--seed",
        "7",
        "--attempts",
        "2",
        "--db",
        path,
        "--resume",
        "--stop-after",
        "1",
    ]);
    assert_eq!(approved["turns"], 4);
    assert_eq!(approved["attempt_id"], first["attempt_id"]);
    assert!(first.get("matrix").is_none());
    for (seed, count) in [("8", "2"), ("7", "1")] {
        let failed = invoke(&[
            "--seed",
            seed,
            "--attempts",
            count,
            "--db",
            path,
            "--resume",
        ]);
        assert!(!failed.status.success());
        assert!(String::from_utf8_lossy(&failed.stderr).contains("scenario_identity_mismatch"));
    }
    let resume = ["--seed", "7", "--attempts", "2", "--db", path, "--resume"];
    let expected = success(&["--seed", "7", "--attempts", "2"]);
    for _ in 0..2 {
        let report = success(&resume);
        assert_eq!(report["turns"], 8);
        assert_eq!(report["scripted_output_tokens"], 28);
        for i in 0..2 {
            let digest = &report["matrix"]["attempts"][i]["output_digest"];
            assert_eq!(digest.as_str().unwrap().len(), 64);
            assert_eq!(digest, &expected["matrix"]["attempts"][i]["output_digest"]);
        }
    }
    {
        let db = LocalDatabase::scenario_journal(Some(&file), true).unwrap();
        let count: i64 = db
            .connection()
            .query_row(
                "SELECT COUNT(DISTINCT call_hash) FROM benchmark_scenario_claims",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 6);
        let attempt = first["attempt_id"].as_str().unwrap();
        let original = db
            .scenario_call_hashes(first["run_id"].as_str().unwrap(), attempt, 2)
            .unwrap();
        let replace =
            "UPDATE benchmark_scenario_claims SET call_hash=?1 WHERE attempt_id=?2 AND position=2";
        assert_eq!(
            db.connection()
                .execute(replace, ["0".repeat(64).as_str(), attempt])
                .unwrap(),
            1
        );
        let rejected = invoke(&resume);
        assert!(!rejected.status.success());
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("scenario_evidence"));
        assert_eq!(
            db.connection()
                .execute(replace, [original[0].as_str(), attempt])
                .unwrap(),
            1
        );
        // Model a crash after the reservation, with no committed receipt.
        let sql = "UPDATE benchmark_scenario_turns
            SET transition_hash=NULL,trace_hash=NULL,evidence_json=NULL
            WHERE position=4 AND attempt_id=?1";
        assert_eq!(db.connection().execute(sql, [attempt]).unwrap(), 1);
    }
    let pending = invoke(&resume);
    assert!(!pending.status.success());
    assert!(String::from_utf8_lossy(&pending.stderr).contains("scenario_pending"));
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
