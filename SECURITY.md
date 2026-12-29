# Security

> Imported from Hex and adjusted for Hen. See [`README.md`](README.md).

Report a vulnerability in Hen privately to the maintainer of the repository you
got Hen from. Do not send Hen reports to the upstream Hex project.
Do not include secrets, private transcripts, browsing history, or unredacted Hex
diagnostic logs in a public issue.

Custom command handlers and npm dependencies execute locally with the user's
normal permissions. They are supervised for lifecycle and bounded IPC, but they
are not sandboxed.
