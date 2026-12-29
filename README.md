# Hen

Hen is a local dictation app for macOS on Apple Silicon, based on [Hex](https://github.com/anomalyco/hex). It focuses on Russian and English, including mixed speech. Hold Option to dictate, release it to transcribe and paste, press Escape to cancel, and use Option-Shift-V to paste the last transcript. Hen includes a recording HUD, history and offline GGUF model import.

Hen uses its own app identity, `app.hen.dictation`, and stores its data in `~/Library/Application Support/Hen/Rune`. Setup guides you through microphone and keyboard permissions. On macOS versions with per-app protection grants, text for an app without a grant stays on the clipboard.

## Why

Hex is a full dictation product for several platforms. Hen is a cut-down fork of it for one use: dictating into Mac apps in Russian and English, often mixed in one phrase, as in everyday developer speech.

- It keeps the working Hex desktop dictation and switches off what that use does not need: meetings, screen annotation, self-updates.
- It does not ask for control of the whole Mac. On macOS versions with per-app protection grants you allow pasting app by app.

What Hen is not: a multilingual product (other languages that come with the Hex code are not maintained here), a Windows or Linux app, or a release with prebuilt binaries. You build it from source. The Cargo binary and many internal names still say `hex`, and most of `docs/` describes Hex.

## Set it up through your agent

Give your coding agent this text:

> Set up Hen from this repository on this Mac. Read `README.md` and `llms.txt` first. Check the prerequisites and tell me what is missing before installing anything. Run `bun scripts/build-app.ts`, then `codesign --verify --deep --strict .build/Hen.app`. Then tell me which of the manual steps in the README are left for me. Do not change my privacy settings and do not replace an installed app without asking.

Steps only you can do:

1. Accept the Xcode licence.
2. Copy `.build/Hen.app` to `/Applications` and open it.
3. Grant microphone and keyboard access. On macOS with per-app protection grants, allow Hen to paste into the apps you dictate into, and restart Hen when it asks.
4. Get a speech model. None is bundled. A local GGUF file is imported with `/Applications/Hen.app/Contents/MacOS/hen model import --name '<name>' <file>.gguf`.

## Privacy and network

- Speech is transcribed on this Mac. With default settings Hen sends no audio and no dictated text anywhere. This was read in the code, not confirmed with a packet capture.
- Code imported from Hex for remote dictation and for rewriting transcripts through an external service is still present and can be switched on in the settings file or from the command line.
- When the app in front is [AcuLux Client](https://github.com/venus-8/aculux-oss), Hen hands it the text over a local socket, and AcuLux may send it on to a paired Mac.
- Speech models are downloaded from `huggingface.co`, or from the mirror in `HF_ENDPOINT`. Some optional models inherited from Hex come from GitHub releases.
- The `hen` command talks to the running app over plain HTTP on `127.0.0.1`, authorised by a bearer token in a file only your user can read.

## Prerequisites

- Apple Silicon Mac running macOS 15 or later.
- Xcode with its command line tools selected and licence accepted.
- [Bun](https://bun.sh) and Python 3 with pip and venv support.
- Internet access for the first build and enough disk space for Rust dependencies and the native transcription engine.

## Build

Run from this directory:

```sh
bun scripts/build-app.ts
codesign --verify --deep --strict .build/Hen.app
```

The script prepares pinned Rust and CMake versions under `.build/`, builds the Rust desktop binary and packages `.build/Hen.app` with its icon and licences. It does not install or launch the app. A source archive without git history builds as version `0.0.0`, build `0`, revision `dev`. `HEN_VERSION`, `HEN_BUILD` and `HEN_REVISION` override those values.

Signing defaults to ad-hoc. To use a certificate from your keychain, set `HEN_SIGN_IDENTITY`; set `HEN_EXPECTED_TEAM` to require its team identifier. Keep the same signing identity across upgrades to preserve macOS permission grants. `RUSTUP_HOME`, `CARGO_HOME`, `CARGO_TARGET_DIR`, `RUSTUP_INIT`, `HEN_BUILD_DIR` and `HEN_APP` can override cache and output locations. Run `bun scripts/build-app.ts --help` for the environment interface.

## Tests

After the build has prepared the toolchain, run from this directory:

```sh
export RUSTUP_HOME="${RUSTUP_HOME:-$PWD/.build/rustup-home}"
export CARGO_HOME="${CARGO_HOME:-$PWD/.build/cargo-home}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/.build/cargo-target}"
export RUSTUP_TOOLCHAIN=1.100.1
export MACOSX_DEPLOYMENT_TARGET=15.0
export PATH="$CARGO_HOME/bin:$PWD/.build/engine/cmake-venv/bin:$PATH"
export CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=false
export CARGO_PROFILE_DEV_OPT_LEVEL=2
export HEX_LOCAL_BUILD=1
cargo check --locked --all-targets
cargo test --locked --test keyboard_layout
curl --fail --location https://get.nexte.st/0.9.152/mac -o .build/nextest.tar.gz
echo '2fadf57df4243e691f088ee3bff4f4ab9af16da0c95a1db84b5cb1685e098a76  .build/nextest.tar.gz' | shasum -a 256 -c -
mkdir -p .build/nextest .build/test-home .build/test-tmp
tar -xzf .build/nextest.tar.gz -C .build/nextest
HOME="$PWD/.build/test-home" TMPDIR="$PWD/.build/test-tmp" .build/nextest/cargo-nextest nextest run --locked --bin hex --profile macos --build-jobs 4
bun test scripts/build-app.test.ts
```

The keyboard-layout regression runs each concurrency scenario in a fresh process. The pinned nextest runner also isolates each binary unit test in its own process and applies the macOS suite's concurrency limits. That suite covers imported Hex features that Hen does not expose; some optional fixture and platform tests are ignored. The internal Cargo binary target is still named `hex`; the app executable is `hen`.

## Licence

Hen retains Hex's MIT licence in [LICENSE](LICENSE). Third-party notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md); the app bundle also includes the native engine's licences.
