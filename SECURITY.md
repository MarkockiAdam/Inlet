# Security

Inlet handles email and passwords, so security reports are taken seriously.

## Reporting a problem

Please **don't open a public issue** for security problems. Instead, use GitHub's private reporting:
**[Report a vulnerability](https://github.com/MarkockiAdam/Inlet/security/advisories/new)**.

Include what you found, how to reproduce it and what an attacker could do with it. You'll get a reply as soon as possible.

## What's in scope

- Email content running code, or loading remote content without the user asking
- Passwords or tokens leaking out of the Keychain (into files, logs or the network)
- Anything that sends user data anywhere other than the user's own mail provider

## How Inlet protects you

- Email HTML is cleaned with ammonia, shown in a sandboxed frame without scripts, and locked down by a Content Security Policy.
- Tracking pixels and link click-tracking are removed.
- Passwords and OAuth tokens are stored only in the macOS Keychain.
- Attachment names are cleaned before saving, and existing files are never overwritten.
