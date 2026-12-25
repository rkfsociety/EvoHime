[English](README.md) | [Русский](README.ru.md)

# EvoHime (Eva)

### Personal AI assistant for Windows and Android

**EvoHime** (Eva) is an open-source assistant that combines conversation, project work, tools and coordinated agents. The Windows application uses Rust and Electron with a local supervised runtime; the Android application has its own mobile interface and shares Core functionality. Model requests use your chosen provider, so a local runtime does not necessarily mean offline inference.

[Website](https://rkfsociety.github.io/EvoHime/) · [Development and test history](https://rkfsociety.github.io/EvoHime/development/) · [Documentation](docs/README.md)

## What Eva can do

- Explore code and documentation, plan changes and inspect the results of tools.
- Work with separate projects and saved chats; manage memory and scheduled tasks.
- Coordinate project agents in Hive and display their actual activity on a map.
- On Windows, use a managed browser and bounded application-window observation and actions where supported; complex GUI tasks still require validation.
- On Android, run up to three chats concurrently and switch between them. Work with a selected GitHub repository and branch after authorization; review changes and observe publication and CI results separately.

## Getting started

### Windows

1. [Download EvoHime-Setup.exe](https://github.com/rkfsociety/EvoHime/releases/latest/download/EvoHime-Setup.exe). This web installer downloads the verified compatible module set for installation or repair.
2. Launch Eva, choose a workspace if your task needs one, and configure a provider and model.
3. Describe the task and choose the appropriate access mode. Start with approval-required or read-only access for unfamiliar projects.

### Android

1. Open the [current Android release](https://github.com/rkfsociety/EvoHime/releases/tag/android-latest) and download the signed `EvoHime-Android.apk`.
2. Confirm installation in the Android system installer; allow this source only if required. Keep Play Protect enabled.
3. Configure a provider and model, create a chat or project, and connect GitHub only if your task needs it. The app can check and download updates, but Android controls installation.

## Providers and models

Windows supports LiteRouter, OpenAI-compatible provider profiles, OpenAI Responses, local Ollama and local Codex CLI. Android supports LiteRouter, rout.my, UnoRouter and DeepSeek. Catalogues and limits depend on each provider and account; a model is not necessarily free or available for every capability. Choose a provider and model for a chat or Hive task rather than assuming a fallback is interchangeable. See [provider documentation](docs/providers/README.md).

## Hive and scheduled work

Hive coordinates project agents, shows activity, task phases and waiting reasons, and retains results. Windows has a dedicated background daemon; on Android, saved schedules depend on JobScheduler, connectivity, battery policy and system restrictions. Continuous 8/24-hour mobile operation and complex end-to-end automation are still being validated. A published commit is not the same as independently verified files or successful CI.

## Architecture and security

- **Windows:** Electron UI communicates over a local authenticated channel with Rust Core, which owns state, permissions and SQLite. Separate service modules update independently; Supervisor manages process lifecycle and recovery.
- **Android:** native UI and linked Core share task and tool contracts, with platform-managed scheduling and app-local storage.
- Working data and chat history are stored locally. API credentials are encrypted using Windows DPAPI or Android Keystore-backed encryption respectively.
- Access mode controls confirmations. Windows supports approval-required, read-only and full access; Android's full mode permits publication only within an explicitly authorized current chat/project/repository/branch binding. Other tool and account permissions remain in effect. Unknown outcomes are not confirmation of success.
- When using an external provider, selected context is sent under that provider's terms. A requested window snapshot can include personal data; close sensitive documents before using this tool.

See the [current-state documentation](docs/current-state.md) for implemented scope, limitations and verification evidence.

## System requirements

- Windows 10 version 2004+ or Windows 11, x64. No separate Node.js or Rust installation is needed for normal use.
- Android 10+ (API 29 or later), ARM64, with the signed APK.
- Network access is required for downloading releases and cloud providers. Local-model requirements depend on the selected Ollama model and hardware.

Use the current downloads above rather than obsolete direct installer links. Interface language selection is available in English and Russian; translation coverage is still being improved.

## Support the Project

If you would like to support EvoHime development, you can send USDT via either network below.

### Ethereum (ERC20)

`0x806f0f84059d506ca017501c504693509680960d`

### TON

`UQDnW88gMYJgD3J3sjuoFYctgKhn6ArisE8mnMCQfnYQ9UBx`

Please verify that you have selected the correct network before sending.

## Contributing

You can submit ideas and reproducible bug reports via [GitHub Issues](https://github.com/rkfsociety/EvoHime/issues). Before posting, please review the [Contributing Guide](CONTRIBUTING.md), [Code of Conduct](CODE_OF_CONDUCT.md), and [Security Policy](SECURITY.md). Do not post API keys, tokens, personal data, or working exploits in issues.

## License

This project is licensed under the [MIT License](LICENSE) — free to use, modify, and distribute. The software is provided "as is", without warranty of any kind.
