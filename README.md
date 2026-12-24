<p align="center">
  <img src="docs/images/banner.png" alt="Seatmate: both sides of the meeting, written down on your own Mac." />
</p>

<p align="center">
  <a href="#what-it-does">What it does</a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="#privacy">Privacy</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#development">Development</a>
</p>

Seatmate is a meeting assistant for the Mac. It records your side and everyone else's in any call
app, without a bot joining the call. It then writes the transcript, a summary and the minutes. The
recording never leaves your computer, and nothing else does either unless you choose an online
language model.

> [!NOTE]
> Seatmate is in development. It has passed its tests and short live trials, but has not been
> through many real calls yet. You build it yourself for now. See
> [what is missing](#what-is-missing).

## What it does

### Records both sides

![The recording screen, with the voices of both sides](docs/images/recording.png)

- Records whatever your Mac plays, so it does not matter which app the call is in.
- Keeps you and the others on separate tracks, so the transcript knows who is who.
- Asks about consent first, and gives you a sentence to paste into the chat.
- Keeps recording when the window is closed or the app crashes. The menu bar shows the time.

### Writes down what was said

![A transcript that follows the recording](docs/images/transcript.png)

- Transcribes on your Mac, offline, right after the meeting.
- Click a line to hear it. Correct it if it is wrong.
- Leaves out “um”, “uh” and other filler words. The list is yours to edit.
- Exports to Markdown.

### Sums it up

![A summary with decisions and action items](docs/images/summary.png)

- Summary, minutes, decisions, action items and open questions.
- Each point links to the moment it was said, so you can check it.
- Uses the language model you choose: LM Studio or Ollama on your Mac, or any service that speaks
  OpenAI's chat format, with your own key.

### Finds it again

![Searching all meetings for a word](docs/images/search.png)

Search every meeting at once, and jump to the line where it was said.

## Getting started

You need:

- a Mac with Apple silicon and macOS 15 or later
- [Rust](https://rustup.rs) 1.90 or later
- [Node.js](https://nodejs.org) and [CMake](https://cmake.org)
- Xcode or its command line tools, and a signing certificate. A free one from *Xcode > Settings >
  Accounts* is enough. macOS ties the permission to record to it.

Build the app, then open it:

```sh
cargo xtask bundle
open target/bundle/Seatmate.app
```

On the first start, **Setup** walks you through the rest:

1. **Sound.** macOS asks whether Seatmate may use the microphone and record the sound of your Mac.
   A short test checks that it hears both.
2. **Speech model.** A one-time download of 660 MB.
3. **Summaries and minutes.** Optional. Pick a language model, or leave it off.

![Setup, with the filler words and the language model](docs/images/setup.png)

Use headphones if you can. Without them, the microphone also hears the others. Seatmate removes
that echo, but headphones do it better.

## Privacy

| What | Where it goes |
| --- | --- |
| Recordings | Stay on your Mac |
| Transcripts | Stay on your Mac, unless you choose an online language model. Then the transcript is sent to that service, and Setup and the consent notice say so |
| API key | Kept in the macOS Keychain |
| Downloads | The speech model, once, from Hugging Face |

There is no account and no tracking. Everything is in
`~/Library/Application Support/Seatmate`. Deleting a meeting moves its recording to the Trash and
deletes its transcript.

Many places require everyone on a call to agree before it is recorded. That is up to you.

## How it works

Three programs share the work, so that a fault in one does not cost you a recording.

```mermaid
flowchart LR
  mic([Microphone]) --> recorder
  mac([Sound of the Mac]) --> recorder
  recorder[<b>Recorder</b><br/>started by macOS] --> files[(Audio files)]
  files --> engine[<b>Engine</b><br/>speech to text]
  engine --> database[(SQLite)]
  engine <-.-> model([Your language model])
  database --> window[<b>Window</b><br/>Tauri and React]
  window -- start, stop --> recorder
```

- **The recorder** does one thing. It has no network, database or model code, and the build fails if
  any gets in. It saves the audio every second.
- **The engine** removes the echo, finds the speech, transcribes it and asks for the summary. If it
  crashes, it starts again and retries.
- **The window** can close or crash while a recording goes on.

Tests kill each program while it works, cut the power to a simulated disk and fill a real one. The
promise they check: at most two seconds of audio are lost.

### Speech models

Seatmate was tested on 75 minutes of Nigerian, Kenyan and Ghanaian English from
[EdAcc](https://huggingface.co/datasets/edinburghcstr/edacc). The default is as accurate as the best
one, within chance, at a quarter of the download.

| Model | Words wrong |
| --- | --- |
| Parakeet TDT v3 | 16.5% |
| **Parakeet TDT v3, compressed (default)** | **16.7%** |
| Parakeet Unified English | 18.1% |
| Nemotron Streaming English | 19.4% |
| Whisper large-v3-turbo | 20.0% |

## Command line

The app contains a small tool, `seatmate`, that can do most of the same:

```sh
alias seatmate="$PWD/target/bundle/Seatmate.app/Contents/MacOS/seatmate"

seatmate start --consent "everyone agreed"
seatmate watch                 # follow the levels live
seatmate stop
seatmate meetings              # list them
seatmate show <meeting>        # print a transcript as Markdown
seatmate search "invoice"
```

`seatmate help` lists the rest.

## Development

```
bins/recorder     records, and nothing else
bins/engine       transcribes and writes summaries
bins/cli          the seatmate command
apps/desktop      the window: React in src, Tauri in src-tauri
crates/capture    microphone and system sound on macOS
crates/session    recordings on disk, and their repair
crates/asr        speech recognition
crates/models     catalogue and download of speech models
crates/notes      summaries and minutes
crates/store      database and search
crates/proto      messages between the programs
brand             logo, colours and the source of every picture
xtask             building the app
```

Work on the screens in a browser, with made-up meetings:

```sh
npm run dev --prefix apps/desktop
```

Before a commit:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask check-deps
npm run build --prefix apps/desktop && npm test --prefix apps/desktop
cargo test --workspace
```

The last one opens a real window for a few seconds. It uses its own data and simulated sound, never
your meetings or your microphone.

Set `SEATMATE_DATA_DIR` to keep development data apart from your own. The logo, the colours and how
to make the pictures again are described in [brand](brand/README.md).

## What is missing

- A download that is ready to use. The app is not notarised yet.
- Live transcripts during the call.
- Names for the individual people among “Others”.
- Windows and Linux.

## Licence

No licence has been chosen yet, so all rights are reserved for now. Code and models from others are
listed in [THIRD_PARTY.md](THIRD_PARTY.md).
