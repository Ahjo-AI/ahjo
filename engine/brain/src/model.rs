//! The model that gives a text its vector: two texts that mean much the same
//! have vectors that point much the same way. It runs on this machine, from
//! the files `scripts/brain-model` fetches.

use std::path::Path;

use ort::session::Session;
use ort::value::Tensor;
use sha2::{Digest, Sha256};
use tokenizers::{EncodeOptions, Override, Tokenizer};

/// How many numbers a vector is.
pub const SIZE: usize = 384;
pub type Vector = [i8; SIZE];

/// bge-small-en-v1.5, quantized, and its words. Vectors of two models do not
/// compare, so the files are these or none.
const MODEL: (&str, &str) = (
    "model.onnx",
    "6c9c6101a956d62dfb5e7190c538226c0c5bb9cb27b651234b6df063ee7dbfe4",
);
const WORDS: (&str, &str) = (
    "tokenizer.json",
    "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66",
);
const RUNTIME: &str = if cfg!(windows) {
    "onnxruntime.dll"
} else {
    "libonnxruntime.so"
};
/// What a vector was made by; one made otherwise is made again.
pub const MADE_BY: &str = MODEL.1;
/// What the model was taught to find passages by.
const ASKED: &str = "Represent this sentence for searching relevant passages: ";
/// More of a text adds time and little meaning.
const MOST_TOKENS: usize = 192;
/// What a unit vector is multiplied by: its numbers are rarely over a third.
const SCALE: f32 = 256.0;

pub trait Embed: Send {
    fn embed(&mut self, text: &str) -> Result<Vector, String>;

    fn embed_question(&mut self, question: &str) -> Result<Vector, String> {
        self.embed(&format!("{ASKED}{question}"))
    }
}

pub struct Model {
    words: Tokenizer,
    session: Session,
}

impl Model {
    /// The model whose files are in `folder`.
    pub fn open(folder: &Path) -> Result<Model, String> {
        let read = |(name, sha256): (&str, &str)| {
            let file = folder.join(name);
            let bytes =
                std::fs::read(&file).map_err(|error| format!("{}: {error}", file.display()))?;
            let is_whole = format!("{:x}", HexOf(&Sha256::digest(&bytes))) == sha256;
            match is_whole {
                true => Ok(bytes),
                false => Err(format!("{} is damaged", file.display())),
            }
        };
        let (model, words) = (read(MODEL)?, read(WORDS)?);
        let words = tokenizers::from_bytes(words).map_err(|error| format!("its words: {error}"))?;
        let runtime = folder.join(RUNTIME);
        if !runtime.is_file() {
            return Err(format!("{} is missing", runtime.display()));
        }
        let session = || -> Result<Session, Box<dyn std::error::Error>> {
            let environment = ort::init_from(&runtime)?.with_telemetry(false).build()?;
            Ok(Session::builder(&environment)?
                // On so small a model several threads take longer than one:
                // they mostly wait for each other (ahjo-ssz1.5.8).
                .with_intra_threads(1)?
                .commit_from_memory(&model)?)
        };
        let session = session().map_err(|error| format!("{}: {error}", runtime.display()))?;
        Ok(Model { words, session })
    }

    fn run(&mut self, text: &str) -> Result<Vector, Box<dyn std::error::Error>> {
        let mut whole = EncodeOptions::default();
        whole.truncation = Override::Off;
        whole.padding = Override::Off;
        let encoded = self
            .words
            .encode(text, &whole)
            .wait()
            .map_err(|error| error.to_string())?;
        let ids = encoded.first().map(|one| one.ids()).unwrap_or_default();
        let mut ids: Vec<i64> = ids.iter().map(|id| i64::from(*id)).collect();
        if let Some(last) = ids.last().copied().filter(|_| ids.len() > MOST_TOKENS) {
            ids.truncate(MOST_TOKENS - 1);
            ids.push(last);
        }
        let many = ids.len();
        let of = |values: Vec<i64>| Tensor::from_array(([1, many], values));
        let answer = self.session.run(ort::inputs![
            "input_ids" => of(ids)?,
            "attention_mask" => of(vec![1; many])?,
            "token_type_ids" => of(vec![0; many])?,
        ])?;
        let (_, numbers) = answer["last_hidden_state"].try_extract_tensor::<f32>()?;
        // The first token stands for the whole text.
        let first = numbers.get(..SIZE).ok_or("the model gave no vector")?;
        Ok(small(first))
    }
}

impl Embed for Model {
    fn embed(&mut self, text: &str) -> Result<Vector, String> {
        (self.run(text)).map_err(|error| format!("the model failed: {error}"))
    }
}

/// The direction of a vector, in a byte for each number.
fn small(numbers: &[f32]) -> Vector {
    let length = numbers.iter().map(|one| one * one).sum::<f32>().sqrt();
    std::array::from_fn(|at| {
        let one = numbers[at] / length.max(f32::MIN_POSITIVE) * SCALE;
        // Cut to what a byte holds.
        one.round() as i8
    })
}

/// Bytes, written as hexadecimal digits.
struct HexOf<'a>(&'a [u8]);

impl std::fmt::LowerHex for HexOf<'_> {
    fn fmt(&self, to: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.iter().try_for_each(|byte| write!(to, "{byte:02x}"))
    }
}
