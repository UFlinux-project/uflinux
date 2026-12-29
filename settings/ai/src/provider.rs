use crate::{local, oauth};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use reqwest::{Client, Url};
use rig::{
    catalog::{ModelFacts, ModelSpec},
    http_client::DynHttpClient,
    providers::registry::ProviderId,
    tool::{Tool, ToolContext},
};
use rig::{
    driver::DynModel,
    operation::Completion,
    providers::{cohere::CohereConfig, gemini::GeminiConfig, openai::OpenAIConfig},
};
use rig_agent::AgentBuilder;
use rig_agent::agent::MultiTurnStreamItem;
use serde_json::{Value, json};
use std::time::Duration;
use uflinux_ai_client::Profile;
use zeroize::Zeroizing;

pub struct Provider {
    pub profile: Profile,
    key: Zeroizing<String>,
    embedding_key: Zeroizing<String>,
    pub runtime: Option<local::Runtime>,
    base: String,
    embed: String,
    client: Client,
}
fn endpoint(raw: &str) -> Result<Url> {
    let u = Url::parse(raw).map_err(|_| anyhow::anyhow!("Enter a server URL"))?;
    ensure!(
        u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.fragment().is_none()
            && u.query().is_none(),
        "Do not include credentials or parameters in server URLs"
    );
    ensure!(
        u.scheme() == "https"
            || (u.scheme() == "http"
                && matches!(u.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))),
        "Use HTTPS for remote connections"
    );
    Ok(u)
}
fn registry(name: &str) -> Result<ProviderId> {
    let canonical = |s: &str| {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase()
    };
    ProviderId::all()
        .find(|id| canonical(id.vendor().trim_start_matches("gcp.")) == canonical(name))
        .context("Unknown chat provider")
}
fn routes(p: &Profile) -> Result<(String, String)> {
    let (base, paired) = endpoints(p)?;
    if p.chat_only {
        return Ok((base, String::new()));
    }
    if p.embedding_provider.is_empty() {
        return Ok((base, paired));
    }
    let q = Profile {
        provider: p.embedding_provider.clone(),
        server: p.embedding_server.clone(),
        embedding: p.embedding.clone(),
        ..Default::default()
    };
    Ok((base, endpoints(&q)?.1))
}
fn endpoints(p: &Profile) -> Result<(String, String)> {
    let s = p.server.trim_end_matches('/');
    let (chat, embed) = match p.provider.as_str() {
        "Local" => (
            "http://localhost/v1".into(),
            "http://localhost/embeddings".into(),
        ),
        "Gemini" => (
            "https://generativelanguage.googleapis.com/v1beta".into(),
            format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:embedContent",
                p.embedding
            ),
        ),
        "Cohere" => (
            "https://api.cohere.com".into(),
            "https://api.cohere.com/v2/embed".into(),
        ),
        "OpenRouter" => (
            "https://openrouter.ai/api/v1".into(),
            "https://openrouter.ai/api/v1/embeddings".into(),
        ),
        "Amazon Bedrock" => {
            ensure!(
                !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
                "Enter an AWS region"
            );
            let host = format!("https://bedrock-runtime.{s}.amazonaws.com");
            (
                format!("{host}/openai/v1"),
                format!("{host}/model/{}/invoke", p.embedding),
            )
        }
        "Azure AI Foundry" => {
            ensure!(
                endpoint(s)?
                    .host_str()
                    .unwrap_or("")
                    .ends_with(".services.ai.azure.com"),
                "Enter your Azure AI Foundry resource URL"
            );
            (
                format!("{s}/openai/v1"),
                format!("{s}/models/embeddings?api-version=2024-05-01-preview"),
            )
        }
        "Vertex AI" => {
            ensure!(
                endpoint(s)?
                    .host_str()
                    .unwrap_or("")
                    .ends_with("-aiplatform.googleapis.com")
                    && s.contains("/locations/"),
                "Enter a Vertex project and location URL"
            );
            (
                format!("{s}/endpoints/openapi"),
                format!("{s}/publishers/google/models/{}:predict", p.embedding),
            )
        }
        "Remote" => {
            let e = if p.embedding_server.is_empty() {
                s
            } else {
                p.embedding_server.trim_end_matches('/')
            };
            let a = endpoint(s)?;
            let b = endpoint(e)?;
            ensure!(
                a.host() == b.host() && a.scheme() == b.scheme(),
                "Use the same server for both models"
            );
            (s.to_owned(), format!("{e}/embeddings"))
        }
        "Voyage AI" => (
            String::new(),
            "https://api.voyageai.com/v1/multimodalembeddings".into(),
        ),
        "Azure OpenAI" => {
            ensure!(
                endpoint(s)?
                    .host_str()
                    .unwrap_or("")
                    .ends_with(".openai.azure.com"),
                "Enter your Azure OpenAI resource URL"
            );
            (format!("{s}/openai/v1"), String::new())
        }
        "ChatGPT" => ("https://api.openai.com/v1".into(), String::new()),
        name => {
            registry(name)?;
            (String::new(), String::new())
        }
    };
    Ok((chat, embed))
}

impl Provider {
    pub fn new(p: Profile, key: String) -> Result<Self> {
        let (key, embedding_key) = crate::vault::unpack(&key)?;
        if !p.embedding_provider.is_empty() && !matches!(p.embedder(), "Local" | "Remote") {
            ensure!(
                !embedding_key.is_empty(),
                "Enter the embedding provider key"
            )
        }
        ensure!(p.valid(), "Incomplete profile");
        ensure!(
            p.local() || p.provider == "Remote" || !key.is_empty(),
            "A provider credential is required"
        );
        let (base, embed) = routes(&p)?;
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        Ok(Self {
            profile: p,
            key: Zeroizing::new(key),
            embedding_key: Zeroizing::new(embedding_key),
            runtime: None,
            base,
            embed,
            client,
        })
    }
    async fn http(&mut self, embedding: bool) -> Result<Client> {
        if (embedding && self.profile.local_embeddings()) || (!embedding && self.profile.local()) {
            local::start(&mut self.runtime, embedding).await
        } else {
            Ok(self.client.clone())
        }
    }
    pub async fn model(&mut self) -> Result<DynModel<Completion>> {
        let t = rig_reqwest::ReqwestClient::from(self.http(false).await?);
        let model = self.profile.chat.clone();
        if self.profile.provider == "ChatGPT" {
            let credential = oauth::access(
                &self.client,
                &mut self.key,
                &self.profile,
                &self.embedding_key,
            )
            .await?;
            let mut m = OpenAIConfig::new(credential)
                .with_base_url(&self.base)
                .connect(t)
                .responses(model);
            m.wire = m.wire.with_store(false);
            return Ok(m.into());
        }
        let key = self.key.to_string();
        if self.base.is_empty() {
            let id = registry(&self.profile.provider)?;
            let config = id
                .config(key)
                .context("This provider requires a different sign-in method.")?;
            return Ok(config.completion_model(
                &model,
                DynHttpClient::new(t),
                ModelFacts::new(ModelSpec::new(id, model.clone())),
            ));
        }
        Ok(match self.profile.provider.as_str() {
            "Gemini" => GeminiConfig::new(key).connect(t).completion(model).into(),
            "Cohere" => CohereConfig::new(key)
                .connect(t)
                .native_completion(model)
                .into(),
            _ => OpenAIConfig::new(if key.is_empty() {
                "local".to_owned()
            } else {
                key
            })
            .with_base_url(&self.base)
            .connect(t)
            .chat(model)
            .into(),
        })
    }
    pub async fn verify(&mut self) -> Result<()> {
        let result = self.verify_models().await;
        local::unload(&mut self.runtime).await;
        result
    }
    pub async fn verify_chat(&mut self) -> Result<()> {
        self.profile.plain_chat = false;
        if !self.profile.local() && !self.probe(true).await? {
            self.profile.plain_chat = true;
        }
        if self.profile.local() || self.profile.plain_chat {
            ensure!(
                self.probe(false).await?,
                "Chat test failed. Check sign-in, model and streaming support."
            )
        }
        Ok(())
    }
    async fn probe(&mut self, tools: bool) -> Result<bool> {
        let model = self.model().await?;
        let agent = AgentBuilder::new(model).max_tokens(256);
        let agent = if tools {
            agent.tool(Probe).build()
        } else {
            agent.build()
        };
        let mut stream = agent
            .prompt(if tools {
                "Call the test_connection tool once."
            } else {
                "Reply with OK."
            })
            .max_turns(1)
            .stream();
        while let Some(item) = stream.next().await {
            match item {
                Ok(MultiTurnStreamItem::ToolCall { .. }) => return Ok(tools),
                Ok(MultiTurnStreamItem::FinalResponse(answer)) => {
                    return Ok(!tools && !answer.output().trim().is_empty());
                }
                Err(e) if self.profile.local() => bail!("Local chat test failed: {e:?}"),
                Err(_) => return Ok(false),
                _ => {}
            }
        }
        Ok(false)
    }
    async fn verify_models(&mut self) -> Result<()> {
        self.verify_chat().await?;
        if self.profile.chat_only {
            return Ok(());
        }
        let a = self.embed("blue", None, true).await?;
        let b = self
            .embed("", Some(&crate::index::sample([0, 0, 255])?), false)
            .await?;
        ensure!(
            a.len() == b.len(),
            "Image and text vector dimensions differ"
        );
        if matches!(self.profile.embedder(), "Remote" | "Local") {
            let red = self
                .embed("", Some(&crate::index::sample([255, 0, 0])?), false)
                .await?;
            let red_query = self.embed("red", None, true).await?;
            ensure!(
                shared_space(&a, &b, &red_query, &red),
                "The image and text embeddings did not match the two color samples. Select a shared multimodal embedding model."
            );
        }
        Ok(())
    }
    pub async fn embed(
        &mut self,
        text: &str,
        image: Option<&[u8]>,
        query: bool,
    ) -> Result<Vec<f32>> {
        let http = self.http(true).await?;
        let model = &self.profile.embedding;
        let b64 = image.map(|v| STANDARD.encode(v));
        let uri = b64.as_ref().map(|b| format!("data:image/jpeg;base64,{b}"));
        let typ = if query {
            "search_query"
        } else {
            "search_document"
        };
        let mut post = http.post(&self.embed);
        let kind = self.profile.embedder();
        let key = if self.profile.embedding_provider.is_empty() {
            &self.key
        } else {
            &self.embedding_key
        };
        if kind == "Gemini" {
            post = post.header("x-goog-api-key", key.as_str())
        } else if !key.is_empty() {
            post = post.bearer_auth(key.as_str())
        }
        let body = match kind {
            "Local" => {
                let instruction = if query {
                    "Find the document or image that matches this search."
                } else {
                    "Represent the user's input."
                };
                let input = if image.is_some() {
                    "<__media__>".into()
                } else {
                    text.replace("<|", "< |").replace("<__media__>", " ")
                };
                let prompt = format!(
                    "<|im_start|>system\n{instruction}<|im_end|>\n<|im_start|>user\n{input}<|im_end|>\n<|im_start|>assistant\n"
                );
                let content = if let Some(b) = b64 {
                    json!({"prompt_string":prompt,"multimodal_data":[b]})
                } else {
                    json!(prompt)
                };
                json!({"content":content,"embd_normalize":2})
            }
            "Gemini" => {
                let part = if let Some(b) = b64 {
                    json!({"inlineData":{"mimeType":"image/jpeg","data":b}})
                } else {
                    json!({"text":if query{format!("task: search result | query: {text}")}else{format!("title: none | text: {text}")}})
                };
                json!({"model":format!("models/{model}"),"content":{"parts":[part]},"outputDimensionality":768})
            }
            "Cohere" => {
                let content = if let Some(u) = uri {
                    json!({"type":"image_url","image_url":{"url":u}})
                } else {
                    json!({"type":"text","text":text})
                };
                json!({"model":model,"input_type":typ,"inputs":[{"content":[content]}],"embedding_types":["float"]})
            }
            "Amazon Bedrock" => {
                if let Some(b) = b64 {
                    json!({"inputImage":b})
                } else {
                    json!({"inputText":text})
                }
            }
            "Vertex AI" => {
                if let Some(b) = b64 {
                    json!({"instances":[{"image":{"bytesBase64Encoded":b}}]})
                } else {
                    json!({"instances":[{"text":text}]})
                }
            }
            "Azure AI Foundry" if image.is_some() => {
                post = http
                    .post(
                        self.embed
                            .replace("/models/embeddings", "/models/images/embeddings"),
                    )
                    .bearer_auth(key.as_str());
                json!({"model":model,"input":[{"image":uri}],"input_type":"document"})
            }
            "Voyage AI" => {
                let part = if let Some(uri) = uri {
                    json!({"type":"image_base64","image_base64":uri})
                } else {
                    json!({"type":"text","text":text})
                };
                json!({"model":model,"inputs":[{"content":[part]}],"input_type":if query{"query"}else{"document"}})
            }
            "OpenRouter" if image.is_some() => {
                json!({"model":model,"input":[{"content":[{"type":"image_url","image_url":{"url":uri}}]}]})
            }
            _ => {
                if let Some(u) = uri {
                    json!({"model":model,"messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":u}}]}],"encoding_format":"float"})
                } else {
                    json!({"model":model,"input":text,"encoding_format":"float"})
                }
            }
        };
        let mut response = post
            .json(&body)
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("Embedding server unavailable"))?;
        ensure!(
            response.status().is_success(),
            "{} embedding test failed ({})",
            if image.is_some() { "Image" } else { "Text" },
            response.status()
        );
        let mut buf = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                buf.len() + chunk.len() <= 1024 * 1024,
                "Oversized embedding response"
            );
            buf.extend_from_slice(&chunk)
        }
        let value: Value = serde_json::from_slice(&buf)?;
        let raw = [
            "/data/0/embedding",
            "/embedding/values",
            "/embeddings/float/0",
            "/predictions/0/imageEmbedding",
            "/predictions/0/textEmbedding",
            "/0/embedding",
            "/embedding",
        ]
        .iter()
        .find_map(|k| value.pointer(k))
        .context("Invalid embedding reply")?;
        let raw = if raw[0].is_array() { &raw[0] } else { raw };
        let mut vector: Vec<f32> = serde_json::from_value(raw.clone())?;
        if self.profile.local_embeddings() {
            vector.truncate(1024)
        }
        normalize(vector)
    }
}
struct Probe;
impl Tool for Probe {
    const NAME: &'static str = "test_connection";
    type Args = Value;
    type Output = String;
    type Error = std::io::Error;
    fn description(&self) -> String {
        "Test the connection without performing any action.".into()
    }
    fn parameters(&self) -> Value {
        json!({"type":"object","properties":{},"additionalProperties":false})
    }
    async fn call(&self, _: &mut ToolContext, _: Value) -> std::io::Result<String> {
        Ok("OK".into())
    }
}
// Reject servers that silently ignore images or route to incompatible spaces.
fn shared_space(blue: &[f32], blue_image: &[f32], red: &[f32], red_image: &[f32]) -> bool {
    [red.len(), red_image.len(), blue_image.len()]
        .iter()
        .all(|n| *n == blue.len())
        && (0..blue.len())
            .map(|i| (blue[i] - red[i]) * (blue_image[i] - red_image[i]))
            .sum::<f32>()
            > 0.0
}
pub fn normalize(mut v: Vec<f32>) -> Result<Vec<f32>> {
    ensure!(
        (2..=16384).contains(&v.len()),
        "Unsupported vector dimension"
    );
    let norm = v.iter().map(|a| a * a).sum::<f32>().sqrt();
    ensure!(norm.is_finite() && norm > 0.0, "Invalid embedding");
    for n in &mut v {
        *n /= norm
    }
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog() {
        let canonical = |name: &str| {
            name.chars()
                .filter(char::is_ascii_alphanumeric)
                .collect::<String>()
                .to_ascii_lowercase()
        };
        for id in rig::providers::registry::ProviderId::all() {
            let name = canonical(id.vendor().trim_start_matches("gcp."));
            if matches!(name.as_str(), "llamacpp" | "ollama") {
                continue;
            }
            assert!(
                uflinux_ai_client::CLOUD
                    .iter()
                    .any(|entry| canonical(entry).starts_with(&name)),
                "Missing provider {name}"
            );
        }
    }
    #[tokio::test]
    async fn cloud_models() {
        for name in uflinux_ai_client::CLOUD {
            if matches!(*name, "ChatGPT" | "Voyage AI") {
                continue;
            }
            let server = match *name {
                "Vertex AI" => "https://us-aiplatform.googleapis.com/v1/projects/p/locations/us",
                "Azure AI Foundry" => "https://p.services.ai.azure.com",
                "Azure OpenAI" => "https://p.openai.azure.com",
                "Amazon Bedrock" => "us-east-1",
                _ => "",
            };
            let p = Profile {
                provider: name.to_string(),
                server: server.into(),
                chat: "example".into(),
                chat_only: true,
                ..Default::default()
            };
            let mut p = Provider::new(p, "test".into()).unwrap_or_else(|e| panic!("{name}: {e}"));
            p.model().await.unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }
    #[test]
    fn no_cross_host() {
        let mut p = Profile {
            provider: "Remote".into(),
            server: "https://one/v1".into(),
            embedding_server: "https://two/v1".into(),
            ..Default::default()
        };
        assert!(routes(&p).is_err());
        p.embedding_server = "https://one:8001/v1".into();
        assert!(routes(&p).is_ok());
        assert!(endpoint("http://one").is_err());
        assert!(endpoint("https://user:pass@one").is_err());
    }
    #[tokio::test]
    #[ignore = "requires local model files and Vulkan"]
    async fn local_models() {
        let mut p = Provider::new(
            Profile {
                provider: "Local".into(),
                chat: uflinux_ai_client::SPARK.into(),
                embedding: uflinux_ai_client::QWEN.into(),
                ..Default::default()
            },
            String::new(),
        )
        .unwrap();
        p.verify().await.unwrap();
        assert!(p.runtime.is_none());
    }
    #[test]
    fn multimodal_gate() {
        let (a, b) = (&[1., 0.], &[0., 1.]);
        assert!(shared_space(a, a, b, b));
        assert!(!shared_space(a, a, b, a));
        assert!(!shared_space(a, b, b, a));
        assert!(!shared_space(a, a, b, &[1.]));
    }
    #[test]
    fn vectors() {
        assert!(normalize(vec![0., 0.]).is_err());
        assert!(normalize(vec![1., f32::NAN]).is_err());
        assert_eq!(normalize(vec![3., 4.]).unwrap(), [0.6, 0.8]);
    }
}

#[cfg(test)]
mod wire_tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };
    // A single-request loopback server rejects credentials sent to the wrong service.
    async fn mock(
        path: &'static str,
        token: &'static str,
        reply: &'static str,
    ) -> Result<(String, tokio::task::JoinHandle<Value>)> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}/v1", listener.local_addr()?);
        let task = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert_ne!(reader.read_line(&mut headers).await.unwrap(), 0);
            }
            assert!(headers.starts_with(&format!("POST /v1/{path} ")));
            assert!(
                headers
                    .to_ascii_lowercase()
                    .contains(&format!("authorization: bearer {token}\r\n"))
            );
            let n = headers
                .to_ascii_lowercase()
                .lines()
                .find_map(|s| {
                    s.strip_prefix("content-length: ")
                        .map(|s| s.parse::<usize>().unwrap())
                })
                .unwrap();
            let mut bytes = vec![0; n];
            reader.read_exact(&mut bytes).await.unwrap();
            let mime = if path == "embeddings" {
                "application/json"
            } else {
                "text/event-stream"
            };
            reader.get_mut().write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",reply.len()).as_bytes()).await.unwrap();
            serde_json::from_slice(&bytes).unwrap()
        });
        Ok((url, task))
    }
    #[tokio::test]
    async fn split_credentials_and_streamed_responses() -> Result<()> {
        let (search, search_req) = mock(
            "embeddings",
            "search-key",
            r#"{"data":[{"embedding":[3,4]}]}"#,
        )
        .await?;
        let (chat,chat_req)=mock("responses","chat-key",concat!(
            "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"item_id\":\"msg_1\",\"output_index\":0,\"content_index\":0,\"delta\":\"OK\"}\n\n",
            "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"model\":\"example\",\"output\":[{\"id\":\"msg_1\",\"type\":\"message\",\"status\":\"completed\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"OK\",\"annotations\":[]}]}]}}\n\n"
        )).await?;
        let key=json!({"access_token":"chat-key","refresh_token":"renew","id_token":"test","scope":"chatgpt.tokens.use.direct","client_id":"test","host":"test","expires":4102444800u64,"sub":"test"}).to_string();
        let p = Profile {
            provider: "ChatGPT".into(),
            chat: "example".into(),
            embedding_provider: "Remote".into(),
            embedding_server: search,
            embedding: "vision".into(),
            ..Default::default()
        };
        let mut provider = Provider::new(p, crate::vault::pack(&key, "search-key")?)?;
        assert_eq!(provider.base, "https://api.openai.com/v1");
        provider.base = chat;
        let reply = provider.probe(false).await?;
        let request = chat_req.await?;
        assert_eq!(request["stream"], true);
        assert_eq!(request["store"], false);
        assert!(reply);
        assert_eq!(provider.embed("file", None, true).await?, [0.6, 0.8]);
        let request = search_req.await?;
        assert_eq!(request["input"], "file");
        Ok(())
    }
}
