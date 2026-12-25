# Security policy

## Reporting a vulnerability

Please report security problems privately through GitHub:
[**Report a vulnerability**](https://github.com/Yatishgrandhe/murmur/security/advisories/new)
(repository › **Security** › **Advisories**). Don't open a public issue or pull request for them.

Include what you found, the Murmur version and operating system, steps to reproduce, and what an attacker could do with it.
Remove dictated text, API keys and tokens from logs before attaching them.

## Supported versions

Fixes go into the latest release. Murmur updates itself unless you turn that off.

## Where to look

Murmur uses the microphone, pastes into other apps (Accessibility on macOS), reads the selected text for voice editing,
reads the login Codex saved (only for ChatGPT transcription), keeps API keys in the system keychain and installs its own
updates. Problems in any of these are especially welcome.
