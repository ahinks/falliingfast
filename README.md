<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/falling-fast-logo-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/falling-fast-logo-light.png">
    <img src="assets/falling-fast-logo-light.png" alt="Falling Fast" width="380">
  </picture>
</h1>

<p align="center"><b>Talk, it clicks. A voice and screen assistant in your system tray, for KDE Plasma and Windows, with any AI model.</b></p>

<p align="center">
  <a href="https://github.com/ahinks/falliingfast/actions/workflows/ci.yml"><img src="https://github.com/ahinks/falliingfast/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-6d28d9" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Arch%20%2F%20CachyOS-preview-6d28d9" alt="Arch Linux and CachyOS: preview">
  <img src="https://img.shields.io/badge/Windows-preview-6d28d9" alt="Windows: preview">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/falling-fast-hero-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/falling-fast-hero-light.png">
    <img src="assets/falling-fast-hero-light.png" alt="The words Talk, it clicks, next to a file manager. Someone said Open the invoice from March; the purple Falling Fast drop is on that file, and the Falling Fast popover shows the task as Working.">
  </picture>
</p>

Hold **Ctrl+Space**, say what you want, let go. Falling Fast looks at your screen, does the steps in your apps, and asks before anything you cannot undo.

It is a fork of [Freefall](https://github.com/walidboulanouar/freefall), an open source agent made for the Mac first. Falling Fast adds a real tray app for Linux and Windows, up to three assistants at once, and a count of what every request used.

> [!IMPORTANT]
> **This is a preview.** The automatic tests pass, but nobody has finished the [real desktop checklist](clients/tray/CHECKLIST.md) yet, on KDE or on Windows. Drive mode, which moves your real mouse, stays locked until that is done.

**Jump to:** [Install](#install) · [First five minutes](#first-five-minutes) · [Features](#features) · [How it works](#how-it-works) · [Token use](#token-use-and-speed) · [Safety](#safety) · [Compared](#compared) · [Credits](#credits)

## Install

| Your computer | What you get today | How |
|---|---|---|
| **Arch Linux, CachyOS** | The tray app, the command line and the brain, in one package | The three commands below |
| **Windows 10 and 11** | The tray app, built from source. The installer (MSI) has only the terminal version so far | [Tray app](clients/tray/README.md#build-and-test), [installer](clients/windows/README.md#packaging) |
| **Other Linux** | The tray app, built from source with Qt 6.8 or newer | [Tray app](clients/tray/README.md#build-and-test) |
| **Mac** | Nothing new here: use the original | [Freefall](https://github.com/walidboulanouar/freefall) |

On Arch Linux or CachyOS:

```bash
git clone https://github.com/ahinks/falliingfast
cd falliingfast/clients/linux/packaging/arch
makepkg -si
```

It installs about 325 MB, most of it its own copy of Python. [Package details](clients/linux/packaging/arch/README.md).

## First five minutes

1. Open **Falling Fast** from the app menu. A purple drop appears in the tray.
2. Settings opens by itself. Pick a model and paste its key, or pick a model that runs on your own computer.
3. Tap **Ctrl+Space** and type `scroll down`. You are in **Dry run**: it shows what it would do and clicks nothing.
4. Hold **Ctrl+Space** and say something harder, like "find the invoice from March and open it".
5. When you trust it, switch to **Background**.

To stop everything at any time, press **Super+Esc** (Win+Esc on Windows).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/falling-fast-popover-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/falling-fast-popover-light.png">
    <img src="assets/falling-fast-popover-light.png" alt="The Falling Fast popover with a field to ask, the four modes and three assistants: one working, one waiting for approval, one done." width="760">
  </picture>
</p>

> The pictures on this page are drawn from the app's own interface code, with made-up requests and numbers. They are not photos of a finished run.

## Features

**Talk or type**
- **Push to talk.** Tap Ctrl+Space to type, hold it to speak. Speech needs an OpenAI key, DeepSeek as your model, or [a speech model on your own computer](docs/freefall-manual.md#use-any-model). Replies can be read aloud by your desktop's own voice.
- **Three assistants.** Say "meanwhile" to start another request while the first one works. Only one can use the mouse and keyboard at a time.
- **Instant commands.** "Scroll down", "type hello world", "open Files" and "what is 15 percent of 80" run without asking the main AI model.
- **Saved workflows.** Save steps you repeat and run them by name, again without the main model.

**Any AI, including your own**
- **Cloud models.** OpenAI, Anthropic, Gemini, OpenRouter and DeepSeek, with your own key.
- **Local models.** Ollama, LM Studio, vLLM or any OpenAI-compatible server.
- **A small local pointer.** Dexter-1 or a small vision model can find the button to click on your own hardware. Settings downloads either one, says the size first, and Auto times what you have and picks.
- **Other AIs.** Claude Code, Codex and Cursor can use Falling Fast through MCP, behind the same safety checks. Turn it on in Settings, under Other AIs.

**Made to look at home**
- **Liquid Glass or Smoked glass**, following your desktop's light or dark setting. The text is tested for contrast of at least 4.5 to 1, over busy wallpapers too.

<p align="center">
  <img src="assets/falling-fast-looks.png" alt="The same Falling Fast popover in both looks: Liquid Glass on a light desktop and Smoked glass on a dark one." width="860">
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/falling-fast-settings-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/falling-fast-settings-light.png">
    <img src="assets/falling-fast-settings-light.png" alt="Falling Fast Settings, where you pick the model, its key and the pointer." width="760">
  </picture>
</p>

## How it works

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/falling-fast-how-it-works-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/falling-fast-how-it-works-light.png">
    <img src="assets/falling-fast-how-it-works-light.png" alt="How Falling Fast works. You ask. Instant commands and workflows need no planner call; anything else goes to your model, which can hand clicking to a local pointer. Every route passes the safety gate before it reaches your apps.">
  </picture>
</p>

1. **You ask**, by voice or by typing.
2. **The cheapest route goes first.** If it is an instant command or a saved workflow, the main model is never called.
3. **Otherwise your model plans.** It gets the screen and the text of the app, and writes one command per line. Each line runs as soon as it is written.
4. **The safety gate checks every action**, whichever route it came from.
5. **It says what happened**, including "did not happen" and "could not tell".

The part that thinks (the "brain") is Python and runs on your computer. The tray app is Rust and Qt 6.

## Token use and speed

Every request shows what it used: model calls, tokens, screenshots, time, and the cost when the provider reports one. Voice and typing are counted separately, and a number nobody reported is never made up.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/falling-fast-activity-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/falling-fast-activity-light.png">
    <img src="assets/falling-fast-activity-light.png" alt="The Falling Fast Activity window, listing requests with their time, model calls, tokens and cost. The numbers are samples." width="760">
  </picture>
</p>

<p align="center"><sub>Sample numbers, to show the window. Not a measurement.</sub></p>

**What each route calls**

| Route | Example | Main model | Safety check | Speech to text |
|---|---|---:|---:|---:|
| Scrolling, sums | "scroll down" | 0 | 0 | 1 if spoken |
| Press, click, type or open | "type hello world" | 0 | 1, with a screenshot (0 with the offline check, or without an OpenAI key) | 1 if spoken |
| Saved workflow | "run workflow report" | 0 | As above, for each step | 1 if spoken |
| Everything else | "find the invoice" | 1 or more | Up to 1 for each click, press or typed line | 1 if spoken |

**Real token and dollar savings: not measured yet.** That needs a run with real, paid models. The benchmark for it is ready (`bench.py --real`), and its results will go here, for voice and for text.

**Speed and weight**, measured on a 4 core cloud machine with no graphics card, with stand-in models (21 December 2026):

| What | Result |
|---|---|
| Processor use while idle, three assistants open | 0.02% |
| Screenshots while idle | 0 |
| Tap to the popover on screen | 10 ms (first tap after a start: 115 ms, the very first one ever: 395 ms) |
| Memory with three assistants busy | 305 MB drawn by software OpenGL, 95 MB without OpenGL. The brain adds 48 MB |

The 305 MB is over our own 200 MB target, and the 395 ms is over our 150 ms target. A computer with a real graphics card is not measured yet. The method and every number: [clients/tray/BENCH.md](clients/tray/BENCH.md).

## Safety

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/falling-fast-confirm-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="assets/falling-fast-confirm-light.png">
    <img src="assets/falling-fast-confirm-light.png" alt="Falling Fast asks before deleting two archives, with a countdown and buttons to allow it or cancel." width="760">
  </picture>
</p>

| Mode | What it may do |
|---|---|
| **Dry run** | Plans and shows every step. Clicks nothing |
| **Guide** | Explains, points and draws on the screen. Never acts |
| **Background** | Works inside the app you chose. Your mouse stays yours |
| **Drive** | Uses your real mouse and keyboard. **Locked for now** |

- **It asks before what you cannot undo:** sending, deleting, paying, entering passwords. If you do not answer, that means no.
- **You can turn that off** in Settings, under Safety. Then it does those things without asking. Quitting an app, closing a window and requests from other AIs still ask.
- **It refuses commands that can wipe or break your computer.** You can turn that off in the same place. Then it asks first, unless you turned asking off too.
- **Super+Esc stops everything.** This one has no off switch.
- **Private** limits it to one app: it sees only that app's windows.
- **Your keys** stay in KWallet, GNOME Keyring or Windows Credential Manager, never in a file.
- **Password fields** are never read.

**What leaves your computer**

| Who gets it | What |
|---|---|
| The model you picked | Your request, screenshots, and the text of the app in use. DeepSeek also gets your voice if you have no OpenAI key |
| OpenAI, only if you saved an OpenAI key | Your voice when you hold to talk, and a screenshot for the safety check of an action. **Check for risk on this computer only**, in Settings, stops the second one and saves its tokens. That check cannot see the screen, so it can miss more |
| Nobody else | There is no telemetry |

With a local model, a speech model on your own computer (or typing only) and no OpenAI key, nothing leaves.

## Compared

There are many projects like this. These are the closest ones, read in December 2026. **Everything about the others comes from their own pages. We did not test them.**

| | Falling Fast | [Freefall](https://github.com/walidboulanouar/freefall) | [Airglide](https://github.com/castor639/airglide) | [OpenDive](https://github.com/elreco/opendive) | [OpenSky](https://github.com/saadkamal/opensky) | [Paraglide](https://github.com/priyanshusaini105/paraglide) |
|---|---|---|---|---|---|---|
| **License** | MIT | MIT | MIT | MIT | MIT | MIT or Apache 2.0 |
| **Made for** | KDE Plasma and Windows tray | Mac first, Windows and Linux previews | Mac menu bar | Windows, Mac, Linux | Mac, Windows, Linux | GNOME on Wayland first, Windows preview |
| **Models** | Any cloud or local | Any cloud or local | Cloud, local, own server | ChatGPT, Gemini Live, Ollama | ChatGPT, Gemini Live, OpenRouter, local | OpenRouter, others, local |
| **Commands with no main model** | Yes | Yes | Yes | Yes | Yes | Yes |
| **Replays your steps** | Workflows you save | Routines | Not found | Not found | Not found | Learns them by itself |
| **Assistants at once** | 3 | 1 | 3 | Not found | Not found | Not found |
| **Usage shown per request** | Yes, voice and text apart | Yes | Not found | Yes | Cost table in its docs | Not found |
| **Published tests** | Speed and call counts. **No task success scores yet** | Speed | One 10 request comparison | 10 and 50 task sets | Speed, with raw data | Click accuracy and speed |

**Where the others are ahead of us:**

- **Proof on real desktops.** OpenSky, OpenDive and Paraglide publish results from real runs. We have not yet.
- **Easy install.** OpenSky has signed installers for all three systems.
- **Learning.** Paraglide replays what worked before by itself. That is our next project.
- **Airglide's own test** of ten requests gave Freefall 0.3.0 3 out of 10 and Airglide 10 out of 10. It was one run, on their list. We share Freefall's brain, so we take it seriously and have not repeated it yet.

## For developers

| Want | Go to |
|---|---|
| Build and test the tray app | [clients/tray](clients/tray/README.md) |
| All commands, models, MCP setup, the brain | [The Freefall manual](docs/freefall-manual.md) |
| How to contribute | [CONTRIBUTING.md](CONTRIBUTING.md) |
| Report a security problem | [SECURITY.md](SECURITY.md) |

The programs are still called `freefall`, `freefall-brain` and `freefall-tray`, and data stays in the `freefall` folders. That keeps it easy to bring in fixes from the original project.

## Next

- [ ] Finish the real desktop checklist on KDE and Windows, then unlock Drive
- [ ] Put the tray app in the Windows installer
- [ ] Measure real token use and cost, voice and text
- [ ] Learn from finished requests and replay them without a model

## Credits

- **[Freefall](https://github.com/walidboulanouar/freefall)** by walidboulanouar and contributors (MIT). The brain, the safety gate and the Windows and Linux base come from there. Falling Fast is a separate fork, not an official release of it.
- **[Airglide](https://github.com/castor639/airglide)** (MIT). The rules for running several assistants and parts of the drop's motion are ported from it. [Notice](clients/tray/THIRD_PARTY_NOTICES.md).
- **[Dexter-1](https://huggingface.co/SteelmanLabs/Dexter-1-0.8B)** by Steelman Labs (Apache 2.0). Optional, downloaded only when you ask.
- **OpenDive, OpenSky, Paraglide** and the other projects above, for ideas and for publishing how they measure.

## License

MIT. See [LICENSE](LICENSE).
