//! One-shot setup helpers. Secrets are passed on private pipes only.
use crate::{local, provider::Provider};
use age::{scrypt, secrecy::SecretString};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};
use uflinux_ai_client::*;
use zeroize::Zeroizing;

pub(crate) fn pack(chat: &str, embedding: &str) -> Result<String> {
    if embedding.is_empty() && !chat.starts_with("ufai:") {
        return Ok(chat.into());
    }
    Ok(format!(
        "ufai:{}",
        serde_json::to_string(&(chat, embedding))?
    ))
}
pub(crate) fn unpack(secret: &str) -> Result<(String, String)> {
    if let Some(data) = secret.strip_prefix("ufai:") {
        Ok(serde_json::from_str(data)?)
    } else {
        Ok((secret.into(), String::new()))
    }
}
pub(crate) fn secret(op: &str, id: &str, key: &str) -> Result<String> {
    if id.is_empty() {
        return Ok(String::new());
    }
    let mut cmd = Command::new("/usr/bin/secret-tool");
    cmd.arg(op);
    if op == "store" {
        cmd.arg("--label=UFlinux AI");
    }
    let mut child = cmd
        .args(["service", "uflinux-ai", "id", id])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().unwrap().write_all(key.as_bytes())?;
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "Unlock your login keyring or reconnect the account."
    );
    Ok(String::from_utf8(out.stdout)?.trim_end().into())
}
pub fn load(profile: Profile) -> Result<Provider> {
    let key = secret("lookup", &profile.credential, "")?;
    Provider::new(profile, key)
}
fn protect(password: String, key: &str) -> Result<String> {
    ensure!(!password.is_empty(), "Choose an account password first");
    let recipient = scrypt::Recipient::new(SecretString::from(password));
    Ok(STANDARD.encode(age::encrypt(&recipient, key.as_bytes())?))
}
fn recover(password: String, data: &str) -> Result<String> {
    let identity = scrypt::Identity::new(SecretString::from(password));
    Ok(String::from_utf8(age::decrypt(
        &identity,
        &STANDARD.decode(data)?,
    )?)?)
}
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Input {
    profile: Profile,
    key: String,
    embedding_key: String,
    reuse: bool,
    password: String,
    setup: Setup,
}
pub async fn setup(mode: &str) -> Result<()> {
    if mode == "--probe" {
        local::device()?;
        return Ok(());
    }
    if mode == "--sign-in" {
        let saved = Config::load().profile.filter(|p| p.provider == "ChatGPT");
        let prev = saved
            .and_then(|p| secret("lookup", &p.credential, "").ok())
            .and_then(|v| unpack(&v).ok())
            .map(|pair| pair.0);
        println!("{}", crate::oauth::login(prev.as_deref()).await?);
        return Ok(());
    }
    if mode == "--forget" {
        if let Some(p) = Config::load().profile {
            if p.provider == "ChatGPT"
                && let Ok(data) = secret("lookup", &p.credential, "")
                && let Ok((key, _)) = unpack(&data)
            {
                let _ = crate::oauth::revoke(&key).await;
            }
            secret("clear", &p.credential, "")?;
        }
        return Ok(());
    }
    let mut bytes = Zeroizing::new(Vec::new());
    std::io::stdin().take(131072).read_to_end(&mut bytes)?;
    let Input {
        mut profile,
        mut key,
        embedding_key,
        reuse,
        password,
        setup,
    } = serde_json::from_slice(&bytes).context("Invalid setup input")?;
    let key = Zeroizing::new(if mode == "--import" {
        ensure!(setup.valid(), "Invalid installer profile");
        let Some(p) = setup.config.profile else {
            return Ok(setup.config.save()?);
        };
        profile = p;
        if !setup.sealed.is_empty() {
            // Installation uses a private session bus and the new account's uid.
            let key = recover(password.clone(), &setup.sealed)?;
            let mut daemon = Command::new("/usr/bin/gnome-keyring-daemon")
                .args(["--unlock", "--components=secrets"])
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .spawn()?;
            daemon
                .stdin
                .take()
                .unwrap()
                .write_all(password.as_bytes())?;
            ensure!(daemon.wait()?.success(), "Could not unlock login keyring");
            key
        } else {
            String::new()
        }
    } else {
        profile.credential.clear();
        let old = Config::load();
        if reuse {
            ensure!(mode == "--configure", "No saved account in installer");
            let previous = old.active().context("Reconnect your provider.")?;
            ensure!(
                previous.provider == profile.provider
                    && previous.server == profile.server
                    && previous.chat == profile.chat,
                "Sign in to the selected provider."
            );
            let existing = unpack(&secret("lookup", &previous.credential, "")?)?;
            key = existing.0;
            profile.credential = previous.credential.clone();
        }
        let key = pack(&key, &embedding_key)?;
        if !key.is_empty() && profile.credential.is_empty() {
            let mut id = [0; 16];
            std::fs::File::open("/dev/urandom")?.read_exact(&mut id)?;
            profile.credential = u128::from_le_bytes(id).to_string();
        }
        key
    });
    let mut provider = Provider::new(profile.clone(), key.to_string())?;
    if profile.local_embeddings() && mode == "--seal" {
        if !profile.local() {
            provider.verify_chat().await?;
        }
        local::device()?;
    } else if profile.local_embeddings() || mode != "--import" {
        if profile.local_embeddings() {
            local::download(profile.local()).await?;
            eprintln!("Testing chat and image search on this GPU…");
        }
        provider.verify().await?;
    }
    if mode != "--import" || profile.local_embeddings() {
        profile.plain_chat = provider.profile.plain_chat;
    }
    if mode == "--configure"
        && let Some(previous) = Config::load().active()
    {
        profile.history = previous.history;
        if previous.identity() == profile.identity()
            && previous.space() == profile.space()
            && previous.chat_only == profile.chat_only
        {
            profile.roots = previous.roots.clone();
            profile.text = previous.text;
            profile.images = previous.images;
        }
    }
    let config = Config {
        enabled: true,
        profile: Some(profile.clone()),
    };
    if mode == "--seal" {
        let sealed = if key.is_empty() {
            String::new()
        } else {
            protect(password, &key)?
        };
        let setup = Setup { config, sealed };
        ensure!(setup.valid(), "Invalid profile");
        println!("{}", serde_json::to_string(&setup)?);
    } else {
        let old = Config::load();
        secret("store", &profile.credential, &key)?;
        config.save()?;
        if let Some(p) = old.profile
            && p.credential != profile.credential
        {
            let _ = secret("clear", &p.credential, "");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn credentials_are_independent() {
        assert_eq!(unpack("legacy").unwrap(), ("legacy".into(), String::new()));
        for (chat, embedding) in [("ufai:api", "embed"), ("", "test"), ("api", "")] {
            let saved = pack(chat, embedding).unwrap();
            assert_eq!(unpack(&saved).unwrap(), (chat.into(), embedding.into()));
        }
    }
    #[test]
    fn encrypted_transfer() {
        let data = protect("owner password".into(), "api-secret").unwrap();
        assert!(!data.contains("api-secret"));
        assert_eq!(
            recover("owner password".into(), &data).unwrap(),
            "api-secret"
        );
        assert!(recover("incorrect password".into(), &data).is_err());
    }
}
