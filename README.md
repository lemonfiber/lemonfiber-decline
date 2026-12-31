# lemonfiber-decline

The decline service is a small web service inside a [lemonfiber](https://github.com/lemonfiber/lemonfiber)
media stack. It serves the page somebody gets to see when they open the link in
their invitation. There they choose their own password for the household's media
server, or say no. It works with Jellyfin and with Emby.

This repository builds the container image `ghcr.io/lemonfiber/decline`. You do
not run it yourself: lemonfiber installs it as the plugin `decline`, from the
`plugin.toml` here, and writes its configuration.

## Why it exists

When the operator invites somebody, lemonfiber makes an account for them with a
password nobody is told, and hands out a personal link. Only that link opens the
password. The page behind it must work without the operator being around, and
without giving the invitee, or anyone who finds the link later, any other power
over the media server.

So the page is served by this one small service, which holds a media server key
made for it alone and uses it for fixed calls only.

## What it does

**The page** (`/invitation/<secret>`) names who the invitation is for, says
whether what is typed there crosses the network encrypted, and asks for a new
password twice. It loads nothing from elsewhere and runs no script. Opening it
changes nothing.

- **Choosing a password** signs in as that person with the password the link
  opens, sets the one they chose, and signs out again. Of two people who try at
  once, one succeeds and the other reads that the invitation was used. The
  lemonfiber app's own claim goes the same way. The page says that the password is
  set only once it opens the account and the one before it does not. Where that
  cannot be told, it says so, and the invitation stays open. Somebody who then types
  another password is told which of the two counts. The service itself goes on
  trying, and begins no try later than five minutes after that, with the password in memory
  alone.
- **Declining** switches the account off and records that, which lemonfiber tells
  the operator.
- Whoever opens an address that is not, or no longer, an open invitation gets one
  and the same answer, which says nothing about who lives there.

For one invitation something may be sent five times a minute. What is sent for no
invitation counts against the network address it came from, so nobody uses up
somebody else's.

**On its own, every ten seconds, also while the media server does not answer,** it does
three things. Where a look took longer than that, the next one begins a second after it.

- It looks whether somebody signed in with a one-time code. If so, the code stops
  working, and the television it was typed on stays signed in. On Jellyfin wrong passwords
  lock nothing while an invitation is open, so nobody can keep the invited person out. That
  goes on after they chose their password until they signed in with it, for five minutes at
  most. On Emby wrong passwords can lock the account while its invitation is open. The link
  works all the same, and a one-time code does not until the link is used. After they chose
  their password a lock set in those same five minutes is lifted at the next look. A later
  one Emby lifts itself, after a minute, and the page says to wait a few minutes then.
  When it takes an invitation with a code from lemonfiber, it first reads when
  somebody was last in that account, and any other moment named later is the code
  being used. While the media server does not answer, it takes no such invitation.
  On Jellyfin, an account that was there before gets back the number of wrong
  passwords it allowed once the invitation is over, and one lemonfiber made for the
  invitation allows five.
- It takes back every invitation whose window has closed: it removes an account
  lemonfiber made and nobody was ever seen in, and switches off any other: one that
  was there before its invitation, or that somebody has been in. An account
  somebody chose a password for, or opened with its one-time code, is left as it is.
- It lets an account in again fifteen minutes after Jellyfin locked it for wrong
  passwords, where lemonfiber lets it take over that account's locks.

It takes nothing back while the media server does not answer. That an account is
off or gone is said only once it was read back. Until then the page says that the
account can still be signed in to, or that this is not known, and every look tries
again.

It never switches off or removes an administrator's account.

## How the stack runs it

| | |
| --- | --- |
| Listens on | Port 8080 inside its container for the page, which the stack publishes to the household, and port 8081 for lemonfiber's `invite.decline` contract, published on loopback alone |
| What lemonfiber hands it, in `/config` | The invitations (`invitations.json`), which media server it acts on (`server.json`), the key for it (`jellyfin.key`), the SHA-256 of each certificate its internal TLS port may present (`media-server.pins`), and the key lemonfiber asks the contract with (`lemonfiber.key`) |
| What it records there | `claims.json`, who chose a password; `refusals.json`, who declined; `lapses.json`, what was taken back; `waiting.json`, the accounts whose invitation is open, the codes used and the declines not finished yet; `locks.json`, the accounts locked for wrong passwords. All owner-only, and none holds a password, a code or a link |
| Settings | `LEMONFIBER_DECLINE_CONFIG` moves the configuration directory; `LEMONFIBER_DECLINE_JELLYFIN` names the media server's internal TLS port until lemonfiber hands one over (default `https://jellyfin:8920`), and the service refuses to start where it names anything but an HTTPS address. The key goes only over TLS to a certificate whose SHA-256 is pinned, and nowhere while none is |
| Health check | `decline health`, which asks the running service over loopback |
| Container | Distroless base, non-root user, read-only root filesystem, no kernel capabilities |

lemonfiber writes the compose entry and its networks from `plugin.toml`.
The design is written up in the specification:
[`30-repos/lemonfiber-decline.md`](https://github.com/lemonfiber/spec/blob/main/30-repos/lemonfiber-decline.md).

## Known limits

A one-time code stops opening the account within fifteen seconds of its first use where the
media server answers each request within half a second and a whole look takes no more than
five, also while somebody else chooses a password. With a slower server, or one that does
not answer, it stops with the first look that is answered whole.

Whoever signs in with their one-time code and sets a password in the media server itself,
before the look that ends the code, is shut out with that password too: nothing tells the two
apart. They need a new invitation, and the page says to ask for one.

After the clock is set back, the service reads the media server's whole log from that
moment on at every look, until the clock has caught up.

Where it was not certain that a password was set, and the service stopped or the media server
stayed silent for those five minutes, wrong passwords go on locking nothing on Jellyfin until
that person signs in or their invitation is over.

On Emby, choosing a password signs everybody out of that account once: the service switches it off
and on again, because Emby ends the sessions from before in no other way. Where Emby falls silent or
the service stops in between, the account stays off. The page says so, and lemonfiber tells you whose
it is. A new invitation or a reset switches it on again.

On Emby, while it is not certain that a password was set, a device that was let in with the old one
at that moment stays signed in. The first try that is certain ends that. Where none is within
those five minutes, or the service stopped before, choosing the same password with the link once
more ends it, and so does another invitation or a change of the password in Emby.

## Building and testing

You need Rust (the version in [`rust-toolchain.toml`](rust-toolchain.toml)) and
Docker. The build fetches the contract, the adapter kit, the ports and the file
formats from the [`lemonfiber`](https://github.com/lemonfiber/lemonfiber)
repository, at the commit pinned in [`Cargo.toml`](Cargo.toml), so it needs network access the
first time.

```sh
cargo test
docker build -t decline .
```

Images are published from version tags. Each tag builds `linux/amd64` and
`linux/arm64`, and `plugin.toml` pins the digest it published.

## Contributing and security

Read the [contributing guide](https://github.com/lemonfiber/spec/blob/main/50-governance/contributing.md)
before opening a pull request. Report a vulnerability as the
[security policy](https://github.com/lemonfiber/.github/blob/main/SECURITY.md)
describes, not in a public issue.

## Licence

[Hippocratic License 3.0](LICENSE).
