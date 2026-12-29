use serde_json::json;
use std::{
    fs,
    io::Write,
    process::{Command, Stdio},
};
use uflinux_ai_client::{Config, Profile, QWEN, SPARK};

#[test]
fn offline_states_do_not_start_or_touch_user_data() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join(".config/uflinux");
    fs::create_dir_all(&config).unwrap();
    let ready = Some(Profile {
        provider: "Local".into(),
        chat: SPARK.into(),
        embedding: QWEN.into(),
        ..Default::default()
    });
    let cases = [
        None,
        Some(Config::default()),
        Some(Config {
            enabled: true,
            profile: None,
        }),
        Some(Config {
            enabled: false,
            profile: ready.clone(),
        }),
        Some(Config {
            enabled: true,
            profile: ready,
        }),
    ];
    for case in cases {
        if let Some(state) = case {
            if state.active().is_some() {
                fs::create_dir(dir.path().join("uflinux-locked")).unwrap();
            }
            fs::write(config.join("ai.json"), serde_json::to_vec(&state).unwrap()).unwrap();
        }
        let result = Command::new(env!("CARGO_BIN_EXE_uflinux-ai-service"))
            .env_clear()
            .env("HOME", dir.path())
            .env("XDG_RUNTIME_DIR", dir.path())
            .output()
            .unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        assert!(!dir.path().join("uflinux-ai.lock").exists());
        assert!(!dir.path().join(".local").exists());
    }
}

#[test]
fn installer_may_not_preauthorize_folders() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_uflinux-ai-service"))
        .env_clear()
        .env("HOME", dir.path())
        .arg("--import")
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let body = json!({"setup":{"config":{"enabled":true,"profile":{
    "provider":"Remote","server":"https://example.invalid/v1","chat":"chat","embedding":"embed","roots":["/home/owner"],"text":true
    }}}});
    cmd.stdin
        .take()
        .unwrap()
        .write_all(body.to_string().as_bytes())
        .unwrap();
    assert!(!cmd.wait_with_output().unwrap().status.success());
    assert!(!dir.path().join(".config/uflinux/ai.json").exists());
}
