//! The AI protocol and preferences. No model, network or graphics dependency.
pub mod chats;
pub mod tools;
pub mod visual;
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

pub const BUS: &str = "org.uflinux.AI1";
pub const PATH: &str = "/org/uflinux/AI";
pub const SERVICE: &str = "/usr/libexec/uflinux-ai-service";
pub const LOCAL: &str = "/usr/libexec/uflinux-ai/llama-server";
pub const PACKAGE: &str = "uflinux-ai-local";
pub const SPARK: &str = "Spark-X2.6-4B-AD-Q4_K_M.gguf";
pub const QWEN: &str = "Qwen3-VL-Embedding-2B.i1-Q4_K_M.gguf";
pub const VISION: &str = "Qwen3-VL-Embedding-2B.mmproj-Q8_0.gguf";

// The catalog is shipped even on offline installation media. Test it against
// Rig on each dependency update. Chat and retrieval are independent capabilities.
pub const CLOUD: &[&str] = &[
    "Gemini",
    "Cohere",
    "OpenRouter",
    "Amazon Bedrock",
    "Azure AI Foundry",
    "Vertex AI",
    "Anthropic",
    "Azure OpenAI",
    "ChatGPT",
    "Copilot",
    "DeepSeek",
    "Doubleword",
    "Groq",
    "Hugging Face",
    "Hyperbolic",
    "MiniMax",
    "Mira",
    "Mistral",
    "Moonshot",
    "OpenAI",
    "OpenCode",
    "OpenCode Go",
    "Perplexity",
    "Together",
    "Venice",
    "Voyage AI",
    "xAI",
    "Xiaomi MiMo",
    "Z.ai",
];
pub fn models(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "Gemini" => ("gemini-3.5-flash-lite", "gemini-embedding-2"),
        "Cohere" => ("command-a-03-2025", "embed-v4.0"),
        "OpenRouter" => ("google/gemini-3.5-flash-lite", "cohere/embed-v4"),
        "Amazon Bedrock" => ("openai.gpt-oss-20b-1:0", "amazon.titan-embed-image-v1"),
        "Azure AI Foundry" => ("gpt-4.1-mini", "cohere-embed-v-4-0"),
        "Vertex AI" => ("google/gemini-3.5-flash-lite", "multimodalembedding@001"),
        "Local" => (SPARK, QWEN),
        "Remote" => ("", ""),
        "OpenAI" => ("gpt-4.1-mini", ""),
        "ChatGPT" => ("", ""),
        "Anthropic" => ("claude-sonnet-4-6", ""),
        "DeepSeek" => ("deepseek-chat", ""),
        "Mistral" => ("mistral-small-latest", ""),
        "Groq" => ("llama-3.3-70b-versatile", ""),
        "xAI" => ("grok-4", ""),
        "Perplexity" => ("sonar", ""),
        "Moonshot" => ("kimi-k2.5", ""),
        "Voyage AI" => return None,
        n if CLOUD.contains(&n) => ("", ""),
        _ => return None,
    })
}
pub const EMBEDDERS: &[&str] = &[
    "Local",
    "Gemini",
    "Cohere",
    "OpenRouter",
    "Amazon Bedrock",
    "Azure AI Foundry",
    "Vertex AI",
    "Voyage AI",
    "Remote",
];
pub fn embedding_model(name: &str) -> &'static str {
    if name == "Voyage AI" {
        "voyage-multimodal-3"
    } else {
        models(name).map_or("", |(_, e)| e)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Profile {
    pub provider: String,
    pub server: String,
    pub embedding_server: String,
    /// Empty selects the paired provider for profiles from earlier releases.
    pub embedding_provider: String,
    pub chat_only: bool,
    pub plain_chat: bool,
    pub chat: String,
    pub embedding: String,
    pub credential: String,
    pub roots: Vec<PathBuf>,
    pub text: bool,
    pub images: bool,
    pub history: bool,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            provider: String::new(),
            server: String::new(),
            embedding_server: String::new(),
            embedding_provider: String::new(),
            chat: String::new(),
            embedding: String::new(),
            credential: String::new(),
            roots: vec![],
            text: false,
            images: false,
            history: true,
            chat_only: false,
            plain_chat: false,
        }
    }
}
impl Profile {
    pub fn embedder(&self) -> &str {
        if self.embedding_provider.is_empty() {
            &self.provider
        } else {
            &self.embedding_provider
        }
    }
    pub fn local_embeddings(&self) -> bool {
        !self.chat_only && self.embedder() == "Local"
    }
    pub fn identity(&self) -> String {
        serde_json::to_string(&(&self.provider, &self.server, &self.chat, &self.credential))
            .unwrap()
    }
    pub fn legacy_identity(&self) -> String {
        serde_json::to_string(&(self.space(), &self.credential, &self.chat)).unwrap()
    }

    pub fn searchable(&self) -> bool {
        !self.chat_only && !self.roots.is_empty() && (self.text || self.images)
    }
    pub fn local(&self) -> bool {
        self.provider == "Local"
    }
    pub fn valid(&self) -> bool {
        models(&self.provider).is_some()
            && !self.chat.trim().is_empty()
            && (if self.chat_only {
                !self.local()
                    && self.provider != "Remote"
                    && self.embedding_provider.is_empty()
                    && self.embedding.is_empty()
            } else {
                EMBEDDERS.contains(&self.embedder())
                    && !self.embedding.trim().is_empty()
                    && (!self.local_embeddings() || self.embedding == QWEN)
                    && (self.provider != "Remote" || self.embedding_provider.is_empty())
            })
            && (!self.local()
                || (self.chat == SPARK
                    && self.local_embeddings()
                    && self.embedding == QWEN
                    && self.credential.is_empty()))
            && [
                self.server.as_str(),
                &self.embedding_server,
                &self.chat,
                &self.embedding,
            ]
            .iter()
            .all(|s| s.len() <= 1024 && !s.chars().any(char::is_control))
            && self.credential.len() <= 64
            && self.credential.chars().all(|c| c.is_ascii_hexdigit())
            && self.roots.len() <= 64
            && self.roots.iter().all(|p| {
                p.is_absolute()
                    && p.parent().is_some()
                    && p.components()
                        .all(|c| !matches!(c, std::path::Component::ParentDir))
            })
    }
    pub fn space(&self) -> String {
        serde_json::to_string(&(
            self.embedder(),
            if self.embedding_provider.is_empty() {
                &self.server
            } else {
                &self.embedding_server
            },
            &self.embedding_server,
            &self.embedding,
            "v1",
        ))
        .unwrap()
    }
}
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    #[default]
    Disabled,
    Unconfigured,
    Ready,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub enabled: bool,
    pub profile: Option<Profile>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            enabled: false,
            profile: None,
        }
    }
}
fn home(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").expect("home directory")).join(fallback)
        })
        .join("uflinux")
}
pub fn path() -> PathBuf {
    home("XDG_CONFIG_HOME", ".config").join("ai.json")
}
pub fn data() -> PathBuf {
    home("XDG_DATA_HOME", ".local/share").join("ai")
}
pub fn model_dir() -> PathBuf {
    data().join("models")
}
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap();
    fs::create_dir_all(parent)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
impl Config {
    pub fn load() -> Self {
        match fs::read(path()) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or(Self {
                enabled: false,
                profile: None,
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::default(),
            _ => Self {
                enabled: false,
                profile: None,
            },
        }
    }
    pub fn save(&self) -> io::Result<()> {
        write(&path(), &serde_json::to_vec(self)?)
    }
    pub fn state(&self) -> State {
        if !self.enabled {
            State::Disabled
        } else if self.profile.as_ref().is_some_and(Profile::valid) {
            State::Ready
        } else {
            State::Unconfigured
        }
    }
    pub fn active(&self) -> Option<&Profile> {
        self.profile
            .as_ref()
            .filter(|_| self.state() == State::Ready)
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Setup {
    pub config: Config,
    pub sealed: String,
}
impl Setup {
    pub fn valid(&self) -> bool {
        self.sealed.len() <= 32768
            && self
                .sealed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c))
            && match &self.config.profile {
                None => self.sealed.is_empty(),
                Some(p) => {
                    self.config.enabled
                        && p.valid()
                        && p.roots.is_empty()
                        && p.credential.is_empty() == self.sealed.is_empty()
                }
            }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn states() {
        let mut c = Config::default();
        assert_eq!(c.state(), State::Disabled);
        assert_eq!(State::default(), State::Disabled);
        assert_eq!(Setup::default().config, c);
        c.enabled = true;
        assert_eq!(c.state(), State::Unconfigured);
        c.profile = Some(Profile {
            provider: "Local".into(),
            chat: SPARK.into(),
            embedding: QWEN.into(),
            ..Default::default()
        });
        assert_eq!(c.state(), State::Ready);
        c.enabled = false;
        assert_eq!(c.state(), State::Disabled);
        assert!(c.active().is_none());
    }
    #[test]
    fn invalid_setup() {
        assert!(
            !Setup {
                sealed: "stray".into(),
                ..Default::default()
            }
            .valid()
        );
        assert!(models("OpenAI").is_some());
        assert!(serde_json::from_str::<Profile>("{}").unwrap().history);
        assert!(
            !serde_json::from_str::<Profile>(r#"{"history":false}"#)
                .unwrap()
                .history
        );
        let mut p = Profile {
            provider: "ChatGPT".into(),
            chat: "example".into(),
            chat_only: true,
            ..Default::default()
        };
        assert!(p.valid() && !p.searchable());
        let identity = p.identity();
        p.chat_only = false;
        p.embedding_provider = "Local".into();
        p.embedding = QWEN.into();
        assert!(p.valid() && p.local_embeddings());
        assert_eq!(p.identity(), identity);
    }
}
