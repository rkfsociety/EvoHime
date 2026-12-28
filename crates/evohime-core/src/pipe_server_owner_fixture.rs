//! Windows OS-process fixture for the installed-shape owner attestation.
//! Copies only the current test executable into its own ephemeral directory.
//! Does not launch installed Eva, load provider configuration, or contact services.

use super::*;
use evohime_desktop_ipc::windows_security::{
    current_logon_session, harden_directory_owner_only, harden_file_owner_only, process_identity,
};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use tokio::net::windows::named_pipe::ClientOptions;

const CHILD_NAME: &str = "installed_shape_owner_accepts_only_original_shell_generation";
const ROLE_ENV: &str = "EVOHIME_TEST_OWNER_FIXTURE_ROLE";
const ROOT_ENV: &str = "EVOHIME_TEST_OWNER_FIXTURE_ROOT";
const WAIT: Duration = Duration::from_secs(30);

struct OwnedChild(Child);

impl OwnedChild {
    fn wait_success(&mut self) {
        let start = Instant::now();
        loop {
            if let Some(result) = self.0.try_wait().expect("wait fixture child") {
                assert!(result.success(), "fixture child failed: {result}");
                return;
            }
            assert!(start.elapsed() < WAIT, "fixture child timed out");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn spawn(root: &Path, image: &str, role: &str) -> OwnedChild {
    let (_, module) = module_path!().split_once("::").expect("test module path");
    let test = format!("{module}::{CHILD_NAME}");
    OwnedChild(
        Command::new(root.join(image))
            .args(["--exact", &test, "--nocapture"])
            .env(ROOT_ENV, root)
            .env(ROLE_ENV, role)
            .env_remove("EVOHIME_DEV_MODE")
            // Nested libtest summaries must not enter the parent CI shard's
            // stdout. Child assertions and exit status remain authoritative;
            // stderr retains diagnostic failures without duplicate summaries.
            .stdout(Stdio::null())
            .spawn()
            .expect("start exact owned fixture image"),
    )
}

fn wait_marker(root: &Path, name: &str) {
    let start = Instant::now();
    loop {
        if root.join(name).is_file() {
            return;
        }
        assert!(start.elapsed() < WAIT, "fixture marker timed out: {name}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn write_context(root: &Path) {
    let mut context = LaunchContext::generate(
        current_user_sid().unwrap(),
        current_logon_session().unwrap(),
        0,
    )
    .unwrap();
    context.supervisor_pid = std::process::id();
    let pending = root.join("context.tmp");
    std::fs::write(&pending, serde_json::to_vec(&context).unwrap()).unwrap();
    harden_file_owner_only(&pending).unwrap();
    std::fs::rename(pending, root.join("context.json")).unwrap();
}

fn read_context(root: &Path) -> LaunchContext {
    wait_marker(root, "context.json");
    serde_json::from_slice(&std::fs::read(root.join("context.json")).unwrap()).unwrap()
}

fn run_async<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

async fn client_claim(root: &Path, index: usize, expected: bool) {
    let context = read_context(root);
    wait_marker(root, &format!("ready-{index}"));
    let mut client = ClientOptions::new().open(&context.pipe_name).unwrap();
    let nonce = tokio::time::timeout(WAIT, transport::read_frame(&mut client))
        .await
        .unwrap()
        .unwrap();
    let nonce = String::from_utf8(nonce).unwrap();
    let proof = context.secret.proof("shell", "fixture-shared-hmac", &nonce);
    transport::write_frame(&mut client, proof.as_bytes())
        .await
        .unwrap();
    let reply = tokio::time::timeout(WAIT, transport::read_frame(&mut client))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply, vec![u8::from(expected)]);
    transport::write_frame(&mut client, b"ack").await.unwrap();
}

async fn check_actual_core_peers(root: &Path) {
    let context = read_context(root);
    let pinned = pin_owner_shell(&context).expect("exact live installed-shape ancestry");
    let policy = AuthenticationPolicy {
        enforce: true,
        owner_shell: Some(pinned),
    };
    for (index, expected) in [(1, false), (2, true), (3, false)] {
        let sid = current_user_sid().unwrap();
        let mut security = PipeSecurity::owner_only(&sid).unwrap();
        let mut server = unsafe {
            ServerOptions::new()
                .create_with_security_attributes_raw(&context.pipe_name, security.as_raw())
        }
        .unwrap();
        std::fs::write(root.join(format!("ready-{index}")), b"ready").unwrap();
        tokio::time::timeout(WAIT, server.connect())
            .await
            .unwrap()
            .unwrap();

        let mut verifier = HandshakeVerifier::new(context.clone(), DEFAULT_NONCE_TTL_MS).unwrap();
        let nonce = verifier.issue_nonce(now_ms()).unwrap();
        transport::write_frame(&mut server, nonce.value.as_bytes())
            .await
            .unwrap();
        let proof = tokio::time::timeout(WAIT, transport::read_frame(&mut server))
            .await
            .unwrap()
            .unwrap();
        let peer = peer_identity(server.as_raw_handle()).unwrap();
        let verified = verifier
            .verify(
                &HandshakeRequest {
                    protocol_major: 1,
                    client_id: "fixture-shared-hmac".into(),
                    client_role: "shell".into(),
                    nonce: nonce.value,
                    proof: String::from_utf8(proof).unwrap(),
                    capabilities: Vec::new(),
                    peer,
                },
                now_ms(),
            )
            .expect("all three clients know the same valid HMAC");

        // Production peer decision, not a test-dispatched role name.
        let allowed =
            owner_shell_peer_verified(&verified.client_role, &policy, server.as_raw_handle());
        assert_eq!(allowed, expected, "owner attestation peer {index}");
        if index == 2 {
            let actual = process_identity(policy.owner_shell.as_ref().unwrap().pid).unwrap();
            assert!(policy
                .owner_shell
                .as_ref()
                .unwrap()
                .matches_generation(&actual));
        }
        transport::write_frame(&mut server, &[u8::from(allowed)])
            .await
            .unwrap();
        let ack = tokio::time::timeout(WAIT, transport::read_frame(&mut server))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ack, b"ack");
    }
}

// Only invoked by the parent fixture test in an exact child process.
fn owner_process_fixture_child() {
    let root = PathBuf::from(std::env::var_os(ROOT_ENV).expect("fixture root"));
    let role = std::env::var(ROLE_ENV).expect("fixture role");
    // All paths here are sibling copies in the created test-only directory.
    match role.as_str() {
        "shell" => {
            let mut supervisor = spawn(&root, "evohime-supervisor.exe", "supervisor");
            run_async(client_claim(&root, 2, true));
            // Same exact executable but a different OS process generation.
            let mut restarted = spawn(&root, "EvoHime.exe", "replacement-shell");
            restarted.wait_success();
            supervisor.wait_success();
        }
        "supervisor" => {
            write_context(&root);
            let mut core = spawn(&root, "evohime-core.exe", "core");
            // Ordinary caller knows the same secret and claims the same role.
            run_async(client_claim(&root, 1, false));
            core.wait_success();
        }
        "core" => run_async(check_actual_core_peers(&root)),
        "replacement-shell" => run_async(client_claim(&root, 3, false)),
        "standalone" => {
            let context = read_context(&root);
            assert!(pin_owner_shell(&context).is_none());
        }
        _ => panic!("unknown synthetic fixture role"),
    }
}

#[test]
fn installed_shape_owner_accepts_only_original_shell_generation() {
    // The same harness entry point runs all child roles; no separate ignored
    // test is registered. Normal invocations always exercise the full fixture.
    if std::env::var_os(ROLE_ENV).is_some() {
        owner_process_fixture_child();
        return;
    }
    assert!(std::env::var_os(ROOT_ENV).is_none());
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path();
    harden_directory_owner_only(root).unwrap();
    let source = std::env::current_exe().unwrap();
    for image in ["EvoHime.exe", "evohime-supervisor.exe", "evohime-core.exe"] {
        std::fs::copy(&source, root.join(image)).unwrap();
    }

    // Fake launch context alone cannot create a trusted standalone parent.
    write_context(root);
    spawn(root, "evohime-core.exe", "standalone").wait_success();
    std::fs::remove_file(root.join("context.json")).unwrap();

    // Real OS lineage and actual named pipe client identities.
    spawn(root, "EvoHime.exe", "shell").wait_success();
}
