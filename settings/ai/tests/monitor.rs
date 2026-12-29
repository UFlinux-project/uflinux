use uflinux_ai::{
    agent::{Chat, Session, chat},
    local,
    provider::Provider,
};
use uflinux_ai_client::Config;

#[tokio::test]
#[ignore = "requires a live UFlinux display session and configured Local models"]
async fn monitor_questions() {
    let profile = Config::load().active().cloned().unwrap();
    assert!(profile.local());
    let mut provider = Provider::new(profile.clone(), String::new()).unwrap();
    let bus = zbus::Connection::session().await.unwrap();
    let mut failures = Vec::new();
    for question in [
        "What monitor resolutions are available on this machine?",
        "Use MCP to show all available monitor resolutions.",
        "Jaká rozlišení podporuje můj monitor?",
        "What is my current screen resolution and refresh rate?",
        "Try again. What resolutions are available on my monitor?",
    ] {
        let session = Session {
            owner: bus.unique_name().unwrap().to_string(),
            bus: bus.clone(),
            profile: profile.clone(),
            id: "monitor-test".into(),
            question: question.into(),
            pending: Default::default(),
            budget: Default::default(),
            serial: Default::default(),
            docs_source: Default::default(),
            library: None,
        };
        let request = Chat {
            text: question.to_owned(),
            history: if question.starts_with("Try again") {
                vec![(
                    "Can you list my monitor resolutions?".into(),
                    "I have no MCP servers connected.".into(),
                )]
            } else {
                vec![]
            },
        };
        let answer = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            chat(provider.model().await.unwrap(), session.clone(), &request),
        )
        .await
        .expect("display lookup timed out")
        .unwrap();
        println!(
            "Question {question} | {} calls",
            session.budget.load(std::sync::atomic::Ordering::Relaxed)
        );
        println!("{answer}");
        let mode_tables = answer.matches("| Resolution | Refresh rate (Hz) |").count();
        if session.budget.load(std::sync::atomic::Ordering::Relaxed) == 0
            || !answer.contains(" Hz")
            || (mode_tables == 0 && !question.contains("current"))
        {
            failures.push(question);
        }
    }
    local::unload(&mut provider.runtime).await;
    assert!(failures.is_empty(), "Missing display data for {failures:?}");
}
