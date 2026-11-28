# Security

What FERRO 0.4 guarantees, and what it does not yet. To report a vulnerability, see
[SECURITY.md](../../SECURITY.md).

## What is verified today

- **HTTPS only.** Downloads over plain HTTP are refused (except from `localhost`,
  for a registry being developed). A redirection from HTTPS to HTTP is refused.
  Addresses carrying credentials are refused.
- **Integrity.** Every artifact has a SHA-256 in its formula. A downloaded file whose
  digest differs is deleted and never installed; a cached file is verified again each
  time it is used, and discarded if it changed.
- **Safe extraction.** An archive cannot write outside its package: absolute paths
  and `..` are refused, symbolic links may only point inside the package, nothing is
  written through a link, hard links, devices and named pipes are refused.
  Permissions are reduced to "executable or not" (no setuid, no world-writable
  files). The number of entries and the unpacked size are limited.
- **No code from a formula is executed.** FERRO 0.4 installs precompiled binaries: it
  copies and links files. Build and test commands are read, not run.
- **Registries over HTTPS only.** Git registries are cloned and archive registries
  downloaded over HTTPS, into a staging directory, then checked before they replace
  the previous version; an archive goes through the same safe extraction as packages.
  Git never asks for a password (`GIT_TERMINAL_PROMPT=0`). A local registry is linked:
  FERRO never deletes your directory.
- **No root.** Everything lives under `~/.ferro`, with the permissions of the user.
- **Transactions.** A failed installation leaves nothing behind and puts the previous
  version back; an interrupted one is reported by `ferro doctor`.
- **Rollbacks verify too.** Undoing an operation installs the previous version from
  the formula that was kept, with its digest: from the cache after a fresh check, or
  downloaded again over HTTPS.
- **Commands have one owner.** A package cannot take the command of another, and a
  file you placed in `bin/` is not replaced without `--force`.

## What is not there yet

- **Authenticity.** A digest proves that a file is the one the formula describes, not
  who published it. The official formulas are embedded in the `ferro` binary, so they
  are as trustworthy as the binary; registries added with `ferro tap add` and formula
  files are trusted as you trust their author and the HTTPS server they come from. Signed registries (in the spirit of TUF: signed metadata,
  key rotation, protection against rollback and expired metadata) and signed
  artifacts belong to the advanced security phase.
- **Isolation.** When FERRO builds from source and runs formula scripts, it will not
  claim a sandbox it does not have: isolation depends on what the system offers, and
  its absence will be stated.
- **Audits.** Automatic audits of the Rust dependencies and of their licenses are to
  be added to the CI.

## The programs you install

FERRO verifies that you get the file its formula names. It does not vouch for what
the program does: install what you trust.
