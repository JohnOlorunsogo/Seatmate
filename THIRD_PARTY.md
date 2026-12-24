# Third-party code

Code copied or adapted into this repository. Library dependencies are listed in `Cargo.lock`.

| Our file | Source | Licence | Use |
| --- | --- | --- | --- |
| `crates/capture/src/ring.rs` | [Anarlog](https://github.com/fastrepl/anarlog) `crates/audio-actual/src/rt_ring.rs` at `ac587be` | MIT, Copyright (c) 2023-present Fastrepl, Inc. | Approach to mono downmix and drop counting; rewritten |
| `crates/asr/assets/silero_vad.onnx` | [Silero VAD](https://github.com/snakers4/silero-vad) | MIT, Copyright (c) 2020-present Silero Team | Speech detection model, unchanged |

Nothing may come from Anarlog's `enterprise/` folder, which is commercially licensed.

The window ships React (MIT, Copyright (c) Meta Platforms, Inc. and affiliates) and Tauri's
JavaScript library (MIT or Apache-2.0). Before a public release, the licence texts of every library
in `Cargo.lock` and `apps/desktop/package-lock.json` have to be collected into the app.

## Speech models

Downloaded by the user, not part of this repository. Sources and checksums are in
`crates/models/src/catalog.rs`.

| Model | Licence | What it asks for |
| --- | --- | --- |
| Parakeet TDT 0.6B v3 | CC-BY-4.0, NVIDIA | Name NVIDIA and the licence in the app |
| Parakeet Unified English 0.6B, Nemotron Speech Streaming English 0.6B | NVIDIA Open Model License | Include the licence when passing the model on |
| Whisper large-v3-turbo | MIT, OpenAI | Include the licence when passing the model on |

Echo removal uses the `aec3` crate, a port of WebRTC's canceller (MIT and BSD-3-Clause). Its
`PATENT` grant from Google has to be shipped with the app too.

## Test speech

Accuracy is measured on part of [EdAcc](https://huggingface.co/datasets/edinburghcstr/edacc)
(CC-BY-SA-4.0). It is used for measuring only and stays out of this repository.
