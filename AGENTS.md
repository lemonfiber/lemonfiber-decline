# AGENTS.md — lemonfiber-decline

> **Start at the roadmap and board on [lemonfiber.app](https://lemonfiber.app),
> rendered from the report of where every unreleased version stands. Then the
> rules** every repository shares:
> [working in the repositories](https://github.com/lemonfiber/spec/blob/main/50-governance/working-in-the-repositories.md)
> and [the rules for agents](https://github.com/lemonfiber/spec/blob/main/50-governance/ai-contributors.md).
> This file holds only what is true of this repository.

## What this repo is

The decline service: the one image that answers an invitation at the page its personal link opens (ADR-0029, ADR-0072). One Rust crate and one distroless image. See the spec:
[`30-repos/lemonfiber-decline.md`](https://github.com/lemonfiber/spec/blob/main/30-repos/lemonfiber-decline.md).

## The one rule you cannot break here

**With its key it changes only what ADR-0029 §2b and ADR-0072 §7 name, on the accounts the core's invitation table names and those the media server itself locked.** It takes the table, its key for the media server, which server that is and the pins of the certificates its internal TLS port may present over `invite.decline`, on a port of its own that the household never reaches, under the plugin's key. It reaches the media server only over TLS, at that port, and sends the key only to a certificate whose SHA-256 is pinned. It forwards nothing.

- **The key sets no password.** A chosen one is set as the person, signed in with the password only the invitation's secret opens (`src/claiming.rs`). The secret, both passwords and the code are in no log line, no error and no `Debug`, and nothing is stored that opens them.
- **Whoever does not hold an open invitation's secret is told one and the same thing**, to the byte, before the media server is asked anything (`src/serving/answering.rs`).
- **A policy is written back whole**, changed only in the fields `src/policy.rs` and `src/locking/carrying.rs` name. An account is switched on only where the media server locked it itself, and on Emby only where the same claim switched it off a moment before to end its sessions (`src/claiming/ending.rs`): that is on record before it is switched off, the account is read just before each write and read back, and one that is not seen to be on again stays off and is told over `locks`. An administrator's account is written only to let it in again after such a lock.
- **Every record is written before the account is**, and a stop between the two is finished at the next look. A claim or a decline that was begun runs to its end in a task of its own, whether or not whoever asked still waits (`src/serving/choosing.rs`, `src/serving/declining.rs`).
- **The page is open to the whole house**, so every caller is held to a time and a size (`src/serving/listening.rs`), and what is sent counts against the invitation it is for (`src/limit.rs`).
- **What cannot be read is never taken for empty.** Without the table or the record of claims nothing is taken back, chosen or declined, and that is said. One exception: the page stays open while the record of refusals or of lapses cannot be read, because an account either of them closed is switched off and takes no password. Nothing is removed on doubt, and nothing is left open on it: an account is removed only where every guard in ADR-0029 §2a holds on reads made just before the call, and otherwise switched off and kept. A record that is set aside is kept under a dated name; nothing deletes one.

A route that passes a request through to the media server, an account written that none of this names, or a removal without every guard holding, is a defect however it is reached.

## Code standards (enforced)

- `unsafe` is **forbidden**. No `unwrap`/`expect`/`panic`/`todo` in non-test code.
- **No lint suppressions in `src/`**: change the code or the rule, never `#[allow]`.
- The image stays distroless and non-root, with nothing in it but the binary.
- **`live/live.py` tries the service on real media servers**: Jellyfin 10.11.11 and 12.4, and Emby. It reads each account back from the server itself, field by field, after its window closed and after a lock. Whatever removes, switches off or lets in an account is tried there. `live.yml` runs it where the program changes.
- **`conformance/invite.decline@1/` holds one recording per case of `invite.decline@1`**, which the image `plugin.toml` pins answers itself (`ARCH-R344`), written by `lemonfiber plugin record .` at the core `targets.toml` names. Re-record whenever an answer or the pinned image changes; a credential minted for a run is recorded as `{minted:sha256}` where an answer holds its SHA-256. `tests/conformance.rs` holds them to the one judge the core reads recordings with, and what `src/lib.rs` says the service speaks to `plugin.toml` (`ARCH-R988`).
