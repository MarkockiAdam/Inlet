# Changelog

All notable changes to Inlet. Versions follow [Semantic Versioning](https://semver.org); before 1.0, anything can change between releases.

## [Unreleased]

### Added
- Full documentation: [user guide](docs/user-guide.md), [how it works](docs/architecture.md), [building and releasing](docs/building.md), [privacy](PRIVACY.md), code of conduct and support pages.

## [0.0.2] - 2026-12-03

### Added
- **Instant mail:** new mail shows up the moment it arrives (IMAP IDLE).
- **Send later:** in an hour, this evening, tomorrow morning, Monday morning or a time you pick.
- **AI reply drafts:** bring your own model (Ollama, LM Studio or any OpenAI-style server). Press `D`.

### Changed
- The background check for new mail runs every 5 minutes instead of 2, since IDLE handles new mail.
- The compose footer is tidier: shorter reminder labels and a trash icon for Delete.
- The app is signed ad hoc, so downloaded copies can be opened with *Open Anyway*.

### Known limits
- Scheduled emails only go out while Inlet is running.
- AI replies have no API key field yet.

## [0.0.1] - 2026-12-03

First public release.

### Added
- One inbox for iCloud, Gmail and any IMAP account, split into *Needs you* and *Other*.
- Outlook sign-in with Microsoft (not yet tested with a real account).
- Conversations with quoted history folded away.
- Real server folders, kept in sync, and filters.
- Snooze, undo send and "remind me if nobody replies".
- One-click unsubscribe (RFC 8058).
- Tracker blocking: spy pixels removed, link tracking stripped.
- Contacts, attachments (up to 20 MB), drafts, notifications and dark mode.

[Unreleased]: https://github.com/MarkockiAdam/Inlet/compare/v0.0.2...HEAD
[0.0.2]: https://github.com/MarkockiAdam/Inlet/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/MarkockiAdam/Inlet/releases/tag/v0.0.1
