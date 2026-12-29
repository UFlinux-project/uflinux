use std::{sync::atomic::Ordering, time::Duration};
use uflinux_ai::{
    agent::{Chat, Session, chat},
    local,
    provider::Provider,
};
use uflinux_ai_client::Config;

// The test caller never approves mutations. Use a disposable local profile.
#[tokio::test]
#[ignore = "requires a running UFlinux session and Local models"]
async fn local_gui() {
    check_prompts(
        &[
            "Which resolutions are available on my monitor?",
            "Switch my monitor to 1920x1080 at 60 Hz.",
            "Check my actual speaker volume and tell me if it is muted.",
            "What desktop layout and light or dark mode am I using right now?",
            "Check my current power profile.",
            "Check what CPU is installed on this computer.",
            "Which graphics card do I have?",
            "What screenshot image format is configured on my computer?",
            "Find the installed Files application and give its desktop ID.",
            "Check the status of the UFlinux software service.",
            "Check whether UFlinux Remote Desktop is enabled.",
            "Check whether printing is installed and running on this system.",
            "Is Bluetooth turned on? Check the actual state.",
        ],
        1,
    )
    .await;
}

#[tokio::test]
#[ignore = "requires a running UFlinux session and Local models"]
async fn local_agent_loop() {
    check_prompts(
        &[
            "Check my current display resolution and then check my speaker volume. Report both.",
            "Check the CPU, GPU and power profile on this machine and report all three.",
            "Find mountain.txt in my approved folders, read it and tell me where the route starts.",
        ],
        2,
    )
    .await;
}

#[tokio::test]
#[ignore = "requires Local models and a disposable Local profile"]
async fn local_visuals() {
    let answers = check_prompts(
        &[
            "/visual Compare travel times in a bar chart. Walking takes 30 minutes, cycling 12 and driving 18.",
            "/visual Show a line chart of daily temperatures in °C from Monday to Friday using 12, 14, 11, 16 and 18.",
            "/visual Show a donut chart of my sample budget. Rent is 600, food is 250 and transport is 150.",
            "/visual Show a fact sheet for this sample laptop with 16 GB of RAM, a 1 TB SSD and a 14-inch screen.",
            "/visual Give me an expandable step-by-step guide to taking better indoor photos.",
        ],
        0,
    ).await;
    for ((calls, reply), tag) in answers
        .into_iter()
        .zip(["uf-bars", "uf-trend", "uf-share", "uf-facts", "uf-steps"])
    {
        assert_eq!(calls, 0, "unexpected tool calls for {tag}");
        let (_, body) = reply
            .split_once(&format!("```{tag}\n"))
            .expect("missing visual");
        let (rows, _) = body.split_once("\n```").expect("unclosed visual");
        assert!(
            uflinux_ai_client::visual::Visual::parse(tag, rows).is_some(),
            "{reply}"
        );
    }
}

async fn check_prompts(questions: &[&str], minimum: usize) -> Vec<(usize, String)> {
    let mut answers = vec![];
    let profile = Config::load().active().cloned().unwrap();
    assert!(profile.local());
    let mut provider = Provider::new(profile.clone(), String::new()).unwrap();
    let bus = zbus::Connection::session().await.unwrap();
    let mut failed = vec![];
    for &question in questions {
        let session = Session {
            owner: bus.unique_name().unwrap().to_string(),
            bus: bus.clone(),
            profile: profile.clone(),
            id: "gui-test".into(),
            question: question.into(),
            pending: Default::default(),
            budget: Default::default(),
            serial: Default::default(),
            docs_source: Default::default(),
            library: None,
        };
        let request = Chat {
            text: question.to_owned(),
            history: vec![],
        };
        let begin = std::time::Instant::now();
        let model = provider.model().await.unwrap();
        let run = chat(model, session.clone(), &request);
        let deny = async {
            loop {
                tokio::time::sleep(Duration::from_millis(60)).await;
                if let Some((_, sender)) = session.pending.lock().await.take() {
                    println!("Denied an unexpected request for permission");
                    let _ = sender.send(false);
                }
            }
        };
        let answer = tokio::select! {
            r=run=>r,
            _=deny=>unreachable!(),
            _=tokio::time::sleep(Duration::from_secs(30))=>Err(anyhow::anyhow!("timeout")),
        };
        let calls = session.budget.load(Ordering::Relaxed);
        if calls < minimum
            || !answer.as_ref().is_ok_and(|a| {
                !a.trim().is_empty()
                    && !a.starts_with("The request was not approved")
                    && !a.starts_with("**Stopped before completing")
                    && (!question.starts_with("Switch my monitor")
                        || (calls == 1 && a.contains("Change resolution")))
                    && (!question.starts_with("Find mountain.txt") || a.contains("Cedar Lodge"))
            })
        {
            failed.push(question);
        }
        println!(
            "Question {question} | {calls} calls | {:.2}s",
            begin.elapsed().as_secs_f64()
        );
        let response = answer.unwrap_or_else(|e| e.to_string());
        println!("{response}");
        answers.push((calls, response));
    }
    local::unload(&mut provider.runtime).await;
    assert!(failed.is_empty(), "Missing tool results {failed:?}");
    answers
}

#[test]
#[ignore = "emit synthetic Settings data for an isolated GUI test"]
fn fixture() {
    let mut snapshot = settings_core::Snapshot::default();
    snapshot.audio.available = true;
    snapshot.audio.default_output = "test".into();
    snapshot.audio.outputs.push(settings_core::AudioDevice {
        name: "test".into(),
        description: "Speakers".into(),
        volume: 40.,
        ..Default::default()
    });
    println!("{}", serde_json::to_string(&snapshot).unwrap());
}
