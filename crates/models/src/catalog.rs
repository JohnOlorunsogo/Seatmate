//! Every model Seatmate can use. Addresses are pinned to a revision and files to a checksum.

use crate::{Model, ModelFile};

/// Used unless the user picks another. On 75 minutes of Nigerian, Kenyan and Ghanaian English
/// (`cargo run --release -p seatmate-asr --example eval`) it gets 16.7% of words wrong. The full
/// size gets 16.5%, which is within chance, for twice the memory and four times the download.
/// Parakeet Unified gets 18.1%, Nemotron 19.4% and Whisper 20.0%.
pub const DEFAULT: &str = "parakeet-tdt-0.6b-v3-int8";

pub fn find(id: &str) -> Option<&'static Model> {
    CATALOG.iter().find(|model| model.id == id)
}

pub const CATALOG: &[Model] = &[
    Model {
        id: "parakeet-tdt-0.6b-v3-int8",
        name: "Parakeet TDT v3, compressed",
        licence: "CC-BY-4.0 (NVIDIA)",
        version: "14bad591109f",
        files: &[
            ModelFile {
                name: "vocab.txt",
                url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/14bad591109f9512ad41f964d38c55b3c5d4a67e/vocab.txt",
                bytes: 93_939,
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
            },
            ModelFile {
                name: "decoder_joint-model.int8.onnx",
                url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/14bad591109f9512ad41f964d38c55b3c5d4a67e/decoder_joint-model.int8.onnx",
                bytes: 23_543_873,
                sha256: "4a4a463225c6fb65618ce2d26b4a38e825a372a170b7dcbc1cd23a3e6d6dc5b0",
            },
            ModelFile {
                name: "encoder-model.int8.onnx",
                url: "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/14bad591109f9512ad41f964d38c55b3c5d4a67e/encoder-model.int8.onnx",
                bytes: 636_386_400,
                sha256: "9aae7296cc0207f48dab8f983a8a359ec21cf7bdc224d0e70af1a817681cc441",
            },
        ],
    },
    Model {
        id: "parakeet-tdt-0.6b-v3",
        name: "Parakeet TDT v3",
        licence: "CC-BY-4.0 (NVIDIA)",
        version: "6dc29320cd91",
        files: &[
            ModelFile {
                name: "vocab.txt",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/vocab.txt",
                bytes: 93_939,
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
            },
            ModelFile {
                name: "encoder-model.onnx",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/encoder-model.onnx",
                bytes: 3_437_572,
                sha256: "8f72233edd8175da74950bbcec59f4fe8405455f6e038cdb2e530c54ab0d46ed",
            },
            ModelFile {
                name: "decoder_joint-model.onnx",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/decoder_joint-model.onnx",
                bytes: 72_584_074,
                sha256: "9ce45c12b84c88366e259d51701eb6061bb40a8f3caee486fb7c3fe52ac131ac",
            },
            ModelFile {
                name: "encoder-model.onnx.data",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-tdt-0.6b-v3/encoder-model.onnx.data",
                bytes: 2_476_376_064,
                sha256: "40c1f3a0455a376fe906eb6caab976231bf0420df1e4e70929b11fba1410ccbc",
            },
        ],
    },
    Model {
        id: "parakeet-unified-en-0.6b",
        name: "Parakeet Unified English",
        licence: "NVIDIA Open Model License",
        version: "6dc29320cd91",
        files: &[
            ModelFile {
                name: "vocab.txt",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-unified-en-0.6b/vocab.txt",
                bytes: 4_929,
                sha256: "ae61c9b743cb47c04ce6fb130444210646ed0f40c953c77ee1855185960af94f",
            },
            ModelFile {
                name: "tokenizer.model",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-unified-en-0.6b/tokenizer.model",
                bytes: 251_056,
                sha256: "07d4e5a63840a53ab2d4d106d2874768143fb3fbdd47938b3910d2da05bfb0a9",
            },
            ModelFile {
                name: "encoder.onnx",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-unified-en-0.6b/encoder.onnx",
                bytes: 4_137_221,
                sha256: "5d5187c67bbcdbdfe9be9b50c66eb823eb0ec18a1d6feafca6841256e5f27140",
            },
            ModelFile {
                name: "decoder_joint.onnx",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-unified-en-0.6b/decoder_joint.onnx",
                bytes: 35_842_420,
                sha256: "dd545f80c461f72b6097f62d3da6ba7c4713f6fabd4f87d48f97349ff62e6d62",
            },
            ModelFile {
                name: "encoder.onnx.data",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/parakeet-unified-en-0.6b/encoder.onnx.data",
                bytes: 2_478_047_232,
                sha256: "a518f14bd20d7d9aa11fc47f41173a628c7e3ce0b0183e77da9eb322054d0b40",
            },
        ],
    },
    Model {
        id: "nemotron-speech-streaming-en-0.6b",
        name: "Nemotron Speech English",
        licence: "NVIDIA Open Model License",
        version: "6dc29320cd91",
        files: &[
            ModelFile {
                name: "config.json",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/nemotron-speech-streaming-en-0.6b/config.json",
                bytes: 980,
                sha256: "c0e8b98c0f25182930e69ef35dbd71452d44fc2113d36d0bfe5bfa272fa6c950",
            },
            ModelFile {
                name: "tokenizer.model",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/nemotron-speech-streaming-en-0.6b/tokenizer.model",
                bytes: 251_056,
                sha256: "07d4e5a63840a53ab2d4d106d2874768143fb3fbdd47938b3910d2da05bfb0a9",
            },
            ModelFile {
                name: "encoder.onnx",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/nemotron-speech-streaming-en-0.6b/encoder.onnx",
                bytes: 4_026_060,
                sha256: "ac093bfc3f8d01355bc0860a94bed02a2f4db2bc1417c76b45c3b507d82f4d28",
            },
            ModelFile {
                name: "decoder_joint.onnx",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/nemotron-speech-streaming-en-0.6b/decoder_joint.onnx",
                bytes: 35_842_420,
                sha256: "637bac59ac84100896c30cee6b5d9493977460abcc997f3ce52c3122ff4b1bd5",
            },
            ModelFile {
                name: "encoder.onnx.data",
                url: "https://huggingface.co/altunenes/parakeet-rs/resolve/6dc29320cd91b7f89552bd27cf2042faebc65f70/nemotron-speech-streaming-en-0.6b/encoder.onnx.data",
                bytes: 2_477_522_944,
                sha256: "992b42cb1deaca0b4758ab00dbb87f05065a32150c001c898f40287134387bac",
            },
        ],
    },
    Model {
        id: "whisper-large-v3-turbo",
        name: "Whisper large-v3-turbo",
        licence: "MIT (OpenAI)",
        version: "5359861c739e",
        files: &[ModelFile {
            name: "ggml-large-v3-turbo.bin",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo.bin",
            bytes: 1_624_555_275,
            sha256: "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69",
        }],
    },
];
