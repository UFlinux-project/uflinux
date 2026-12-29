//! Full-screen terminal companion to the graphical provider wizard.
use super::*;
use ratatui::crossterm::{cursor, execute, terminal};
use std::io::Write;
use uflinux_ai_client::*;
fn prompt(label: &str, secret: bool) -> io::Result<String> {
    let mut value = String::new();
    print!("\r\n{label}  ");
    loop {
        io::stdout().flush()?;
        let Input::Key(k) = event::read()? else {
            continue;
        };
        if k.kind == KeyEventKind::Release {
            continue;
        }
        match k.code {
            KeyCode::Esc => return Err(io::Error::from(io::ErrorKind::Interrupted)),
            KeyCode::Enter => return Ok(value.trim().to_owned()),
            KeyCode::Backspace if value.pop().is_some() => print!("\x08 \x08"),
            KeyCode::Char(c) if !c.is_control() && value.len() < 4096 => {
                value.push(c);
                print!("{}", if secret { '•' } else { c });
            }
            _ => {}
        }
    }
}
pub(super) fn configure(w: &mut Wizard) -> io::Result<()> {
    execute!(
        io::stdout(),
        terminal::Clear(terminal::ClearType::All),
        cursor::MoveTo(0, 0)
    )?;
    let local = Command::new(SERVICE)
        .arg("--probe")
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    print!(
        "UFlinux AI      Esc to cancel\r\n1 Cloud   2 Remote   3 Local   4 Disable   5 Set up later\r\n"
    );
    if !local {
        print!("Local is unavailable. Vulkan and at least 4 GiB of GPU memory are required.\r\n")
    }
    let provider = match prompt("Choose a number", false)?.as_str() {
        "1" => {
            for (i, name) in CLOUD.iter().enumerate() {
                print!(
                    "\r\n{:2}  {name}{}",
                    i + 1,
                    if models(name).is_some() {
                        ""
                    } else {
                        "  · unavailable"
                    }
                );
            }
            let index = prompt("Provider number", false)?
                .parse::<usize>()
                .unwrap_or(0);
            *CLOUD
                .get(index.wrapping_sub(1))
                .ok_or_else(|| io::Error::other("Unknown provider"))?
        }
        "2" => "Remote",
        "3" if local => "Local",
        n @ ("4" | "5") => {
            w.ai = Setup::default();
            w.ai.config.enabled = n == "5";
            return Ok(());
        }
        _ => return Err(io::Error::other("Unavailable option")),
    };
    let (chat, embedding) = models(provider)
        .ok_or_else(|| io::Error::other("This provider supports file search only"))?;
    let mut p = Profile {
        provider: provider.into(),
        chat: chat.into(),
        embedding: embedding.into(),
        text: provider == "Local",
        images: provider == "Local",
        ..Default::default()
    };
    let mut embedding_key = String::new();
    let mut key = String::new();
    if p.local() {
        print!("\r\nInstallation includes a 4.4 GB model download and hardware test.")
    } else {
        print!(
            "\r\nChat messages and searches will be sent to this provider. Configure folder access later in Settings."
        );
        if matches!(
            provider,
            "Remote" | "Azure OpenAI" | "Azure AI Foundry" | "Vertex AI" | "Amazon Bedrock"
        ) {
            p.server = prompt(
                if provider == "Amazon Bedrock" {
                    "AWS region"
                } else {
                    "Server base URL"
                },
                false,
            )?;
        }
        if provider == "Remote" {
            p.embedding_server = prompt("Embedding base URL on the same host (optional)", false)?;
        }
        if provider == "ChatGPT" {
            print!(
                "\r\nFinish signing in with ChatGPT in your browser. This uses your ChatGPT plan."
            );
            io::stdout().flush()?;
            let result = Command::new(SERVICE).arg("--sign-in").output()?;
            if !result.status.success() {
                return Err(io::Error::other(
                    String::from_utf8_lossy(&result.stderr).trim().to_owned(),
                ));
            }
            let data: serde_json::Value = serde_json::from_slice(&result.stdout)?;
            let list: Vec<(String, String)> = serde_json::from_value(data["models"].clone())?;
            for (i, (_, name)) in list.iter().enumerate() {
                print!("\r\n{}  {}", i + 1, name)
            }
            let choice = prompt("Chat model number", false)?
                .parse::<usize>()
                .unwrap_or(0);
            p.chat = list
                .get(choice.wrapping_sub(1))
                .ok_or_else(|| io::Error::other("Unknown model"))?
                .0
                .clone();
            key = data["key"].as_str().unwrap_or_default().into();
        } else {
            let model = prompt(&format!("Chat model [{}]", p.chat), false)?;
            if !model.is_empty() {
                p.chat = model
            }
            key = prompt(
                if provider == "Copilot" {
                    "Copilot session token"
                } else {
                    "API key or token"
                },
                true,
            )?;
        }
        if provider != "Remote" {
            print!("\r\nFile search    0 Skip");
            if !embedding.is_empty() {
                print!("    Enter Same provider")
            }
            for (i, e) in EMBEDDERS.iter().enumerate() {
                if *e != provider && (*e != "Local" || local) {
                    print!("\r\n{}  {e}", i + 1)
                }
            }
            let choice = prompt("Search provider", false)?;
            if choice == "0" || choice.is_empty() && embedding.is_empty() {
                p.chat_only = true;
                p.embedding.clear()
            } else if !choice.is_empty() {
                let n = choice.parse::<usize>().unwrap_or(0);
                let name = *EMBEDDERS
                    .get(n.wrapping_sub(1))
                    .filter(|&&e| e != provider && (e != "Local" || local))
                    .ok_or_else(|| io::Error::other("Unavailable search provider"))?;
                p.embedding_provider = name.into();
                p.embedding = embedding_model(name).into();
                if matches!(
                    name,
                    "Remote" | "Amazon Bedrock" | "Vertex AI" | "Azure AI Foundry"
                ) {
                    p.embedding_server = prompt(
                        if name == "Amazon Bedrock" {
                            "AWS region"
                        } else {
                            "Search server URL"
                        },
                        false,
                    )?;
                }
                if name != "Local" {
                    embedding_key = prompt("Search API key or token", true)?;
                }
            }
        }
        if !p.chat_only && !p.local_embeddings() {
            let model = prompt(&format!("Embedding model [{}]", p.embedding), false)?;
            if !model.is_empty() {
                p.embedding = model
            }
        }
    }
    if !prompt("Test and connect? [y/N]", false)?.eq_ignore_ascii_case("y") {
        return Ok(());
    }
    print!("\r\nChecking configuration…");
    io::stdout().flush()?;
    let mut child = Command::new(SERVICE)
        .arg("--seal")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()?;
    serde_json::to_writer(
        child.stdin.take().unwrap(),
        &serde_json::json!({"profile":p,"password":w.account.password,"key":key,"embedding_key":embedding_key}),
    )?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    w.ai = serde_json::from_slice(&output.stdout)?;
    Ok(())
}
