//! The embedding model: Qwen3-Embedding-0.6B, chosen by a test on this
//! project's own chats (n8s topic, Subject shift, point 3).

use fastembed::Qwen3TextEmbedding;
use hf_hub::api::sync::ApiBuilder;
use hf_hub::{Cache, Repo, RepoType};
use std::path::PathBuf;

/// Of the socket and of the saved vectors: a new one for another model, or
/// for another length of text.
pub const NAME: &str = "qwen3-0.6b-q8-300";

/// More made it slower.
pub const THREADS: usize = 4;

/// Of a text, in tokens; the texts are shorter.
const LONGEST: usize = 512;

/// Its two files on Hugging Face, each at a fixed revision: the vectors that
/// are saved must stay comparable.
const FILES: [(&str, &str, &str); 2] = [
    (
        "Qwen/Qwen3-Embedding-0.6B-GGUF",
        "370f27d7550e0def9b39c1f16d3fbaa13aa67728",
        "Qwen3-Embedding-0.6B-Q8_0.gguf",
    ),
    (
        "Qwen/Qwen3-Embedding-0.6B",
        "97b0c614be4d77ee51c0cef4e5f07c00f9eb65b3",
        "tokenizer.json",
    ),
];

/// Makes the vector of one text.
pub type Embed = Box<dyn FnMut(&str) -> Result<Vec<f32>, String>>;

fn repo((name, revision, _): (&str, &str, &str)) -> Repo {
    Repo::with_revision(name.into(), RepoType::Model, revision.into())
}

pub fn downloaded() -> bool {
    let cache = Cache::from_env();
    FILES.iter().all(|f| cache.repo(repo(*f)).get(f.2).is_some())
}

/// Loads the model; the first time it is downloaded, 640 MB.
pub fn load() -> Result<Embed, String> {
    let cache = Cache::from_env();
    let mut paths: Vec<PathBuf> = Vec::new();
    for f in FILES {
        let path = match cache.repo(repo(f)).get(f.2) {
            Some(p) => p,
            None => ApiBuilder::from_env()
                .with_progress(false)
                .build()
                .and_then(|api| api.repo(repo(f)).get(f.2))
                .map_err(|e| format!("downloading {}: {e}", f.2))?,
        };
        paths.push(path);
    }
    let model = Qwen3TextEmbedding::from_gguf(&paths[0], &paths[1], &candle_core::Device::Cpu, LONGEST)
        .map_err(|e| format!("loading {NAME}: {e}"))?;
    Ok(Box::new(move |text| {
        let mut made = model.embed(&[text]).map_err(|e| e.to_string())?;
        made.pop().ok_or_else(|| "no embedding".to_string())
    }))
}
