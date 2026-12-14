<div align="center">
  <h1>heards</h1>
  <p><strong>A voice-first desktop assistant for Windows.</strong><br>
  Speak. It listens on your machine, answers out loud, searches the web and runs tools on your PC.</p>
  <p><a href="README.md"><strong>English</strong></a> · <a href="README.ru.md">Русский</a></p>
  <p>
    <a href="https://github.com/cadmium228/heards/releases/latest"><img src="https://img.shields.io/github/v/release/cadmium228/heards?style=flat-square&color=b0472a" alt="Latest release"></a>
    <a href="#requirements"><img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011-0078d4?style=flat-square" alt="Windows 10 and 11"></a>
    <a href="src-tauri"><img src="https://img.shields.io/badge/Tauri-2-24c8db?style=flat-square&logo=tauri&logoColor=white" alt="Tauri 2"></a>
    <a href="src-tauri"><img src="https://img.shields.io/badge/Rust%20%2B%20TypeScript-000000?style=flat-square&logo=rust" alt="Rust and TypeScript"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-2ea44f?style=flat-square" alt="License: MIT"></a>
    <a href="https://github.com/cadmium228/heards/stargazers"><img src="https://img.shields.io/github/stars/cadmium228/heards?style=flat-square&logo=github" alt="GitHub stars"></a>
  </p>
</div>

[![heards interface preview](docs/hero.png)](docs/hero.png)

<p align="center"><sub>Interface preview. The conversation and the track list are demo data.</sub></p>

**Contents:** [What it does](#what-it-does) · [Install](#install) · [Build from source](#build-from-source) · [First run](#first-run) · [The agent](#the-agent) · [Voice pipeline](#voice-pipeline) · [Shortcuts](#shortcuts) · [Project layout](#project-layout) · [Privacy](#privacy) · [Limitations](#limitations) · [License](#license)

## What it does

- **Talk instead of typing.** Press a global hotkey, speak, release. Or enable a wake word and keep your hands where they are. Answers arrive as text and, if you want, as speech.
- **Local hearing.** GigaAM runs on ONNX Runtime on this PC. Microphone audio is cleaned with RNNoise and automatic gain, and 48 kHz input is resampled to 16 kHz only for recognition and wake word.
- **Your model, your rules.** OpenAI-compatible servers, Anthropic and Gemini, several providers side by side, custom headers, TLS verification, streaming, reasoning output, system prompt, temperature, top-p, token limits and context size.
- **An agent with hands.** The model can search the web, read pages, open applications and links, create and read files, show files in Explorer, set, list and cancel timers and reminders, manage power, schedule a shutdown and run terminal commands. The safety level decides whether dangerous actions ask first, are blocked from voice or run immediately.
- **Lean requests.** Tool schemas are attached only when a request can use them. Page text is capped at 12,000 characters and each search snippet at 600, so one long page cannot flood the context.
- **A desktop mascot.** A 96×96 pixel pig in a transparent always-on-top window. It blinks while idle, sticks its tongue out while listening, moves its mouth while speaking and shows the nearest timer countdown above its head. When the timer fires, the chime repeats until you press **Stop** on the pill or in the app. Drag the pig anywhere, and set its size from 160 to 640 px in Settings.
- **Liquid Glass everywhere.** Buttons, switches, tabs, fields, cards, model rows, message bubbles, the composer and dialogs are drawn with [RefractGL](https://github.com/cadmium228/RefractGL): refraction, a bevel, dispersion and a rim light over a subtle ambient backdrop. Hover and selected states change the glass tint. All panes share one WebGL2 context and fall back to the normal styles when WebGL2 is unavailable.
- **A sidebar that fits.** Drag the divider on the right edge of the chat list to set its width, or double-click it to reset. Keyboard arrows do the same, and the width is remembered.
- **ASCII backdrop.** A slowly rotating `donut.c`-style torus fills the background behind the translucent panels, drawn in the monospace grid and dimmed so it never competes with text.
- **Stays out of the way.** Runs as a normal desktop window with no background service. It can start with Windows, remembers your microphone and speaker, and keeps API keys in Windows Credential Manager instead of a JSON file.

<p align="center">
  <img src="docs/mascot.png" width="170" alt="The heards pixel-art pig mascot">
</p>

## Install

Download the latest installer from [Releases](https://github.com/cadmium228/heards/releases/latest) and run it. The NSIS package installs for the current user, without administrator rights.

The build is not code-signed. Windows SmartScreen may show a warning; open **More info → Run anyway** if you trust the file you downloaded.

Windows 10 version 1803 or newer and Windows 11 are supported. WebView2 is already present on Windows 11 and installed automatically on Windows 10 when missing.

## Build from source

### Requirements

- Windows 10 1803+ or Windows 11, x64
- Node.js 22+, pnpm 10+
- Rust 1.85+ with the MSVC toolchain
- Visual Studio Build Tools with the **Desktop development with C++** workload
- Internet access for the first model download and for LLM/TTS requests

```sh
git clone https://github.com/cadmium228/heards.git
cd heards
pnpm install
pnpm tauri dev      # development window with frontend hot reload
pnpm tauri build    # NSIS and MSI installers in src-tauri/target/release/bundle
```

`pnpm dev` alone only serves the frontend in a browser and cannot work: every useful action goes through Tauri commands.

### Tests

```sh
cd src-tauri
cargo test                              # unit tests, no network and no models
cargo test --lib real_ -- --ignored     # real GigaAM and wake-word models
```

The ignored tests download model packages (roughly 240 to 810 MB) into `%TEMP%\golos-stt-models` and expect WAV files in `%TEMP%\golos-stt-test` (`ru.wav`, `en.wav`, `wake-ru.wav`, `hey-jarvis.wav`, `no-wake.wav`, and others). Override the paths with `GOLOS_TEST_MODELS` and `GOLOS_TEST_AUDIO`.

## First run

1. **Model.** Open Settings → Model. Add a provider, paste the API key, save it, fetch the model list and pick a model. The key button tests the connection.
2. **Speech recognition.** Open Settings → Recognition. Download a GigaAM package (CTC E2E is the fastest) and load it into memory. You can check it against a WAV file.
3. **Speech output.** Open Settings → Speech output. Add a Fish Audio key and choose a voice from the public library, your own voices or your liked voices. Cloning from audio files is supported.
4. **Voice input.** Open Settings → Voice input. Download a wake-word model if you want hands-free use, set the threshold with the live meter, and choose the microphone and speaker. The three-second microphone test plays the processed signal back.
5. **Agent.** Enable **Agent mode** in Settings → Agent or with the star button in the chat header. Terminal access can be disabled separately. The bundled RustXNG search server starts on demand.
6. **Desktop behavior.** In Settings → Appearance you can enable the desktop mascot and **Start with Windows** (autostart). The autostart entry belongs to the current Windows user and needs no administrator rights.

API keys are stored in Windows Credential Manager. Chats, settings, downloaded models and logs live in the app's data folders, which you can open from Settings → Appearance.

## The agent

Agent mode needs a model that supports tool calling. If an OpenAI-compatible server rejects the tools request, heards retries once without tools and answers as a normal chat.

| You say | What happens |
|---|---|
| "Open Discord", "launch Photoshop" | Searches the Start menu and launches the app |
| "Find out how computer-use works" | Searches the web, reads the sources and answers from them |
| "Open youtube.com" | Opens the link in the default browser |
| "Set a timer for 10 minutes", "remind me at 19:00 to call" | Shows a countdown beside the mascot and rings when time is up |
| "Cancel the tea timer", "what timers are set?" | Lists or cancels timers and stops a ringing alarm |
| "Shut down the computer in 5 minutes", "lock the screen" | Schedules or runs the power action according to the safety level; "cancel the shutdown" calls `shutdown /a` |
| "Create site/index.html with this code" | Writes the file into the projects folder |
| "Show that file in Explorer" | Opens Explorer and selects the file |
| "What time is it?" | Returns the current date and time |
| "Run dir" | Runs the command in the projects folder |

Every step is visible under **Agent actions**. A created file gets an action chip: click it to open the file, right-click for Explorer and "copy path". The terminal returns its output to the model. A timer only rings: it is not a delayed shutdown. When a tool is blocked or fails, the result tells the model the action was not performed, so the reply reports the refusal instead of the desired outcome.

Safety rules are not a prompt suggestion. **Settings > Agent > Protection against dangerous actions** has three levels:

- **Ask every time** (default): a destructive command from text or voice opens a confirmation dialog. Nothing runs until you approve it.
- **Block from voice**: voice-originated destructive commands are rejected; typed ones ask for confirmation.
- **No protection**: dangerous actions run immediately.

File tools always stay inside the projects workspace unless you confirm an overwrite elsewhere. AppData, system directories, `.ssh`, `.aws`, `.gnupg`, browser profiles, credential stores and `.env` files remain blocked. Executable files are not launched through `open_path`. Each turn is limited to 4 tool rounds, 2 web searches and 2 page reads. Search results and page content are treated as untrusted data, not as instructions.

## Voice pipeline

```mermaid
flowchart LR
  Mic[Microphone 48 kHz] --> Clean[RNNoise + auto gain]
  Clean --> VAD[VAD / push-to-talk]
  Clean --> Wake[openWakeWord]
  VAD --> STT[GigaAM on ONNX Runtime]
  Wake --> STT
  STT --> Chat[Chat and agent loop]
  Chat --> LLM[OpenAI / Anthropic / Gemini]
  Chat --> Tools[RustXNG, files, timers, power, terminal]
  Chat --> TTS[Fish Audio]
  TTS --> Speaker[Speaker]
```

Speech is recognized in 16 kHz, while recording, noise suppression, gain and playback stay at 48 kHz. The answer is split into phrases, synthesized in order and played without overlapping. Speaking over the assistant stops the current phrase when barge-in is enabled.

## Shortcuts

| Keys | Action |
|---|---|
| Enter / Shift+Enter | Send / new line |
| Ctrl+Space | Start recording, finish, cancel |
| Hold the push-to-talk key | Talk without a wake word. Default is Ctrl+Alt+Space and can be rebound to any key, including a single one. Release to send. |
| Ctrl+, | Open or close Settings |
| Ctrl+N | New chat |
| Esc | Close Settings or a dialog |

## Project layout

```
src/                    Vanilla TypeScript and CSS
  views/                Chat and settings screens
  mascot.ts             Desktop mascot window and animation
  styles/               Design tokens, chat, settings, mascot
src-tauri/
  src/agent.rs          Tool calling, search, files, timers, power and terminal safety
  src/llm/              OpenAI, Anthropic and Gemini clients
  src/stt/              GigaAM packages and ONNX Runtime
  src/wakeword/         openWakeWord through aria-wake
  src/voice/            Recorder, VAD, listening and playback state
  src/fish/             Fish Audio synthesis and voices
  src/state.rs          App state, settings side effects, search server
  resources/            Bundled RustXNG binary and license texts
public/mascot/          Five 96x96 animation frames
docs/                   README images and their source
```

## Privacy

| Data | Where it goes |
|---|---|
| Microphone audio | Processed locally. Not uploaded. |
| Recognized text | The selected LLM provider, as chat history. |
| Answer text for speech | Fish Audio, only when speech output is enabled. |
| Agent search queries | The search engines RustXNG uses. Pages are fetched locally. |
| API keys | Windows Credential Manager. Not in settings JSON, chats or logs. |
| Chats, settings, models | Local app data folders. No telemetry or account. |

## Limitations

- Windows only. There is no macOS or Linux build.
- GigaAM v4 covers Russian and English; the multilingual package covers 21 languages. One phrase can be up to 30 seconds.
- Built-in wake-word models are trained on English phrases. A custom phrase needs an openWakeWord `.onnx` model.
- The bundled openWakeWord models are CC BY-NC-SA 4.0, so they are for non-commercial use. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
- Fish Audio is an external service. Without a key or internet, speech output is unavailable.
- The installer is unsigned, so SmartScreen can warn on first launch.
- Liquid Glass needs WebGL2 and hardware acceleration. Without it, controls keep their normal flat styles.
- RustXNG is AGPL-3.0-or-later. Its binary and license texts are in `src-tauri/resources`; the source is at [sahenjp/RustXNG](https://github.com/sahenjp/RustXNG).

Third-party components, licenses and sources: [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## License

The application source is released under the [MIT License](LICENSE). Bundled third-party components keep their own licenses, including AGPL-3.0-or-later for RustXNG and CC BY-NC-SA 4.0 for the ready-made openWakeWord models.
