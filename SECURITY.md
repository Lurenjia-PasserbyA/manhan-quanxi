# Security Policy

## Supported Versions

The project is under active M1 development. Security fixes are applied to the
latest `main` branch; no stable release line exists yet.

## Reporting a Vulnerability

Do not open a public issue for security vulnerabilities.

After GitHub Security Advisories are enabled for the repository, report through
the private advisory channel. Until then, contact the repository maintainers
through a private channel listed by the project; do not post details publicly.

Please include:

- Affected component, version/commit, and environment.
- Reproduction steps or proof of concept.
- Potential impact and suggested mitigation if known.
- Whether any credentials, private data, or user assets may be involved.

## Response Expectations

- Acknowledgement target: within 7 days.
- Initial assessment and severity triage target: within 14 days.
- Fix or mitigation plan communicated to the reporter before public disclosure.
- Public disclosure coordinated with the reporter after a fix is available.

## Scope

In scope includes the engine, client, server, data services, asset pipeline,
network protocol, authentication/session handling, and upload/review flows.

Out of scope: vulnerabilities requiring access to already-compromised devices
or accounts, social engineering, denial-of-service through unbounded volumes of
malicious traffic without a specific bypass, and issues in third-party
dependencies already publicly disclosed without additional project impact.

## Safe Harbor

Good-faith security research that follows this policy will not be pursued
legally by the project. Do not access, modify, or exfiltrate other users' data,
and do not degrade service availability.

## Secrets and Data

- Never commit secrets, tokens, private keys, or personal data.
- Logs must be sanitized; avoid recording sensitive values.
- Dangerous operations require explicit human confirmation.
