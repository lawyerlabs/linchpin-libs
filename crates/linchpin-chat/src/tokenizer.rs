//! Offline token counting with model assets supplied by the host.
use super::Error;
use tokenizers::Tokenizer;

/// The model and its tokenizer must come from the same approved revision.
/// Pass the fully rendered chat template, including any special tokens.
pub struct LocalTokenizer {
    model: String,
    tokenizer: Tokenizer,
}

impl LocalTokenizer {
    /// Load trusted tokenizer JSON. Counting must not silently truncate a
    /// candidate to the model limit or pad it to the size of a batch.
    pub fn new(model: &str, json: &[u8]) -> Result<Self, Error> {
        if model.trim().is_empty() {
            return Err(Error::Denied);
        }
        let mut tokenizer = Tokenizer::from_bytes(json).map_err(|_| Error::Denied)?;
        tokenizer.with_truncation(None).map_err(|_| Error::Denied)?;
        tokenizer.with_padding(None);
        Ok(Self {
            model: model.to_owned(),
            tokenizer,
        })
    }

    pub fn count(&self, model: &str, rendered: &str) -> Option<usize> {
        if model != self.model {
            return None;
        }
        self.tokenizer.encode(rendered, false).ok().map(|e| e.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_the_whole_template_and_refuses_the_wrong_model() {
        let json = br#"{
            "version":"1.0",
            "truncation":{"direction":"Right","max_length":1,"strategy":"LongestFirst","stride":0},
            "pre_tokenizer":{"type":"WhitespaceSplit"},
            "model":{"type":"WordLevel","vocab":{"[UNK]":0,"lamp":1,"off":2},"unk_token":"[UNK]"}
        }"#;
        let counter = LocalTokenizer::new("manual-v1", json).unwrap();
        assert_eq!(counter.count("manual-v1", "lamp off"), Some(2));
        assert_eq!(counter.count("tutor", "lamp off"), None);
        assert!(LocalTokenizer::new("manual-v1", b"invalid").is_err());
    }
}
