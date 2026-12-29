//! Public ChatGPT plan OAuth for open-source clients. The browser only sees a
//! loopback launch URL on its command line. No credentials enter preferences.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    time::timeout,
};
use uflinux_ai_client::{Config, Profile};
use uuid::Uuid;

const AUTH: &str = "https://auth.openai.com";
const API: &str = "https://api.openai.com/v1";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const REGISTER: &str = "dynamic_agent_client";
const GRANT: &str = "chatgpt.tokens.use.direct";
#[derive(Serialize, Deserialize)]
struct Account {
    client_id: String,
    host: String,
    sub: String,
    id_token: String,
    scope: String,
    access_token: String,
    refresh_token: String,
    expires: u64,
}
fn now() -> u64 {
    std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs()
}
fn random() -> String {
    let mut bytes = [0u8; 32];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut bytes)
        .expect("OS random source");
    B64.encode(bytes)
}
fn client() -> Result<Client> {
    Ok(Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(30))
        .build()?)
}
fn field<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    v[k].as_str()
        .filter(|x| !x.is_empty())
        .context("Incomplete ChatGPT response")
}
async fn form(http: &Client, url: &str, pairs: &[(&str, &str)]) -> Result<reqwest::Response> {
    let mut encoded = Url::parse(AUTH)?;
    encoded.query_pairs_mut().extend_pairs(pairs);
    Ok(http
        .post(url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(encoded.query().unwrap_or_default().to_owned())
        .send()
        .await
        .map_err(|_| anyhow::anyhow!("Could not contact ChatGPT"))?)
}
async fn tokens(http: &Client, pairs: &[(&str, &str)]) -> Result<Value> {
    let response = form(http, TOKEN, pairs).await?;
    ensure!(
        response.status().is_success(),
        "Sign in with ChatGPT again."
    );
    Ok(response.json().await?)
}
async fn metadata(http: &Client, key: &str) -> Result<String> {
    let data: Value = http
        .get(format!("{AUTH}/.well-known/openid-configuration"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let url = field(&data, key)?;
    ensure!(
        data["issuer"] == AUTH && url.starts_with("https://auth.openai.com/"),
        "Unexpected identity server"
    );
    Ok(url.into())
}
fn claims(v: &Value, id: &str, nonce: &str) -> Result<String> {
    let audience = &v["aud"];
    ensure!(
        v["iss"] == AUTH
            && (audience == id
                || audience
                    .as_array()
                    .is_some_and(|a| a.iter().any(|s| s == id) && v["azp"] == id))
            && v["nonce"] == nonce
            && v["exp"].as_u64().unwrap_or(0) > now(),
        "Unexpected ChatGPT identity"
    );
    Ok(field(v, "sub")?.into())
}
async fn verify(http: &Client, id: &str, nonce: &str, jwt: &str) -> Result<String> {
    let (message, signature) = jwt.rsplit_once('.').context("Invalid identity token")?;
    let (head, body) = message.split_once('.').context("Invalid identity token")?;
    let header: Value = serde_json::from_slice(&B64.decode(head)?)?;
    ensure!(header["alg"] == "RS256", "Unsupported identity signature");
    let kid = field(&header, "kid")?;
    let keys: Value = http
        .get(metadata(http, "jwks_uri").await?)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let key = keys["keys"]
        .as_array()
        .and_then(|a| a.iter().find(|k| k["kid"] == kid && k["kty"] == "RSA"))
        .context("Unknown signing key")?;
    let public = ring::signature::RsaPublicKeyComponents {
        n: B64.decode(field(key, "n")?)?,
        e: B64.decode(field(key, "e")?)?,
    };
    public
        .verify(
            &ring::signature::RSA_PKCS1_2048_8192_SHA256,
            message.as_bytes(),
            &B64.decode(signature)?,
        )
        .map_err(|_| anyhow::anyhow!("Invalid ChatGPT signature"))?;
    claims(&serde_json::from_slice(&B64.decode(body)?)?, id, nonce)
}
fn callback(url: &Url, state: &str, client: &str) -> Result<(String, String)> {
    let value = |k: &str| {
        url.query_pairs()
            .find(|(name, _)| name == k)
            .map(|(_, x)| x.into_owned())
            .unwrap_or_default()
    };
    ensure!(
        url.path() == "/auth/callback" && value("state") == state,
        "Invalid sign-in callback"
    );
    ensure!(
        value("error").is_empty() && !value("code").is_empty(),
        "Sign-in cancelled or plan access denied."
    );
    let mut id = value("client_id");
    if client != REGISTER {
        ensure!(
            id.is_empty() || id == client,
            "Account registration changed"
        );
        id = client.into()
    }
    ensure!(
        !id.is_empty() && id != REGISTER,
        "Missing account registration"
    );
    Ok((value("code"), id))
}
async fn receive(
    listener: TcpListener,
    base: &str,
    launch: &str,
    auth: &str,
    state: &str,
    client: &str,
) -> Result<(String, String)> {
    loop {
        let (sock, _) = listener.accept().await?;
        let mut sock = BufReader::new(sock.take(16384));
        let mut request = String::new();
        if !matches!(timeout(Duration::from_secs(2),sock.read_line(&mut request)).await,Ok(Ok(n)) if n>0)
        {
            continue;
        }
        let Some(path) = request
            .strip_prefix("GET ")
            .and_then(|x| x.split_whitespace().next())
        else {
            continue;
        };
        let Ok(url) = Url::parse(&format!("{base}{path}")) else {
            continue;
        };
        let mut result = None;
        let reply = if path == launch {
            format!("302 Found\r\nLocation: {auth}\r\n\r\n")
        } else if url.path() == "/auth/callback"
            && url.query_pairs().any(|(k, v)| k == "state" && v == state)
        {
            result = Some(callback(&url, state, client));
            "200 OK\r\nContent-Type: text/plain\r\n\r\nReturn to UFlinux AI to finish signing in."
                .into()
        } else {
            "404 Not Found\r\n\r\n".into()
        };
        let _ = sock
            .get_mut()
            .get_mut()
            .write_all(format!("HTTP/1.1 {reply}").as_bytes())
            .await;
        if let Some(result) = result {
            return result;
        }
    }
}
fn apply(account: &mut Account, v: &Value) -> Result<()> {
    if let Some(s) = v["scope"].as_str() {
        account.scope = s.into()
    }
    ensure!(
        account.scope.split_whitespace().any(|x| x == GRANT),
        "ChatGPT plan usage was not enabled for this app."
    );
    account.access_token = field(v, "access_token")?.into();
    account.expires = now().saturating_add(
        v["expires_in"]
            .as_u64()
            .context("Missing token expiration")?,
    );
    if let Ok(refresh) = field(v, "refresh_token") {
        account.refresh_token = refresh.into()
    }
    ensure!(
        !account.refresh_token.is_empty(),
        "Allow offline access to continue."
    );
    Ok(())
}
pub async fn login(saved: Option<&str>) -> Result<Value> {
    let old = saved.and_then(|s| serde_json::from_str::<Account>(s).ok());
    let client_id = old.as_ref().map_or(REGISTER, |a| &a.client_id);
    let host = old
        .as_ref()
        .map(|a| a.host.clone())
        .unwrap_or_else(|| Uuid::new_v4().urn().to_string());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", listener.local_addr()?);
    let redirect = format!("{base}/auth/callback");
    let launch = format!("/start/{}", random());
    let (state, nonce, verifier) = (random(), random(), random());
    let challenge = B64.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = Url::parse("https://auth.openai.com/api/accounts/authorize")?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", client_id),
        ("ext_agent_host_id", &host),
        ("response_type", "code"),
        ("redirect_uri", &redirect),
        (
            "scope",
            "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct",
        ),
        ("resource", API),
        ("state", &state),
        ("nonce", &nonce),
        ("code_challenge_method", "S256"),
        ("code_challenge", &challenge),
    ]);
    if let Some(old) = &old {
        url.query_pairs_mut()
            .append_pair("id_token_hint", &old.id_token);
    } else {
        url.query_pairs_mut()
            .append_pair("agent_name_hint", "UFlinux AI");
    }
    let mut browser = tokio::process::Command::new("xdg-open")
        .arg(format!("{base}{launch}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Open a browser to sign in")?;
    tokio::spawn(async move {
        let _ = browser.wait().await;
    });
    let (code, id) = timeout(
        Duration::from_secs(180),
        receive(listener, &base, &launch, url.as_str(), &state, client_id),
    )
    .await
    .context("Sign-in timed out")??;
    let http = client()?;
    let v = tokens(
        &http,
        &[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &id),
            ("code_verifier", &verifier),
            ("redirect_uri", &redirect),
            ("resource", API),
        ],
    )
    .await?;
    let jwt = field(&v, "id_token")?;
    let sub = verify(&http, &id, &nonce, jwt).await?;
    ensure!(
        old.is_none_or(|a| a.sub == sub),
        "Sign in with the original account or disconnect it first."
    );
    let mut account = Account {
        client_id: id,
        host,
        sub,
        id_token: jwt.into(),
        access_token: String::new(),
        refresh_token: String::new(),
        expires: 0,
        scope: String::new(),
    };
    apply(&mut account, &v)?;
    let data: Value = http
        .get(format!("{API}/models"))
        .bearer_auth(&account.access_token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let models = data["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["visibility"] == "list")
        .filter_map(|m| Some((m["slug"].as_str()?, m["display_name"].as_str()?)))
        .collect::<Vec<_>>();
    ensure!(
        !models.is_empty(),
        "No models available on this ChatGPT account."
    );
    Ok(json!({"key":serde_json::to_string(&account)?,"models":models}))
}
pub async fn access(
    http: &Client,
    key: &mut String,
    p: &Profile,
    embedding: &str,
) -> Result<String> {
    let mut a: Account = serde_json::from_str(key).context("Sign in with ChatGPT")?;
    ensure!(
        a.scope.split_whitespace().any(|s| s == GRANT),
        "ChatGPT plan access was not authorized."
    );
    if a.expires <= now() + 90 {
        if Config::load().active() != Some(p) {
            bail!("Sign in with ChatGPT again.")
        }
        let v = tokens(
            http,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", &a.client_id),
                ("refresh_token", &a.refresh_token),
                ("resource", API),
            ],
        )
        .await?;
        apply(&mut a, &v)?;
        if Config::load().active() != Some(p) {
            bail!("AI configuration changed")
        }
        let next = serde_json::to_string(&a)?;
        crate::vault::secret(
            "store",
            &p.credential,
            &crate::vault::pack(&next, embedding)?,
        )?;
        *key = next;
    }
    Ok(a.access_token)
}
pub async fn revoke(key: &str) -> Result<()> {
    let a: Account = serde_json::from_str(key)?;
    let http = client()?;
    let url = metadata(&http, "revocation_endpoint").await?;
    form(
        &http,
        &url,
        &[
            ("token", &a.refresh_token),
            ("token_type_hint", "refresh_token"),
            ("client_id", &a.client_id),
        ],
    )
    .await?
    .error_for_status()?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn callback_binds_registration() {
        let u =
            Url::parse("http://127.0.0.1/auth/callback?state=test&code=ok&client_id=abc").unwrap();
        assert!(callback(&u, "other", REGISTER).is_err());
        assert!(callback(&u, "test", "def").is_err());
        assert_eq!(callback(&u, "test", REGISTER).unwrap().1, "abc");
        let v = json!({"iss":AUTH,"aud":"abc","nonce":"xyz","sub":"user","exp":now()+60});
        assert!(claims(&v, "abc", "abc").is_err());
        assert!(claims(&v, "abc", "xyz").is_ok());
    }
}
