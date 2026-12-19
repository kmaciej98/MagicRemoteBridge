# The connection between the TV and the PC

The app on the TV sends what the remote does to the PC. Whoever can speak this protocol controls the PC, its logon screen
included, so it is encrypted and both sides prove who they are.

There are two implementations, which have to match this document: `crates/link` (the PC) and `tv-app/src/link` (the TV).
`tv-app/test/interop.test.ts` lets them talk to each other.

## Goals

Somebody in the same network who can read, change, drop, repeat and insert traffic must not be able to

- control the PC,
- learn what is typed or done,
- pretend to be the PC.

A web page in a browser on the PC that opens `ws://localhost:41230` must not get anywhere either. What an attacker in the
network can always do is to interrupt the connection.

## Transport

WebSocket (RFC 6455) over TCP, the TV is the client. The default port is 41230, the path is `/`. The browser of the TV refuses
some ports, the "bad ports" of the Fetch standard; `mrb_link::tv_can_use_port` tells which. TLS is not possible: the
browser in the TV offers no way to accept a certificate that no public authority has signed.

- Every message is one binary WebSocket message. Anything else ends the connection, except for a close message.
- Messages longer than 128 bytes end the connection.
- The PC refuses a WebSocket request with an `Origin` that starts with `http:` or `https:`. The TV app is a local file and
  sends `file://` or `null`. This only ends such attempts early, the protection is the pairing key.
- The PC gives a new connection 10 seconds for the whole handshake.

Numbers are big-endian. `||` joins bytes.

## Pairing key

32 random bytes, made by the PC for each TV. The key reaches the TV inside the app package, through the SSH connection that
installs it. It is never sent over this connection.

The first 8 bytes of `HMAC-SHA256(pairing key, "MagicRemoteBridge v1 key id")` are the **key id**. It names the key and is not
secret.

## Handshake

```
TV                                                    PC
 │  client hello ───────────────────────────────────▶ │  looks up the key by its id
 │ ◀─────────────────────────────────── server hello  │
 │ ◀─────────────────────────────── Ready, encrypted  │  the PC has proved that it has the key
 │  Ready, encrypted ───────────────────────────────▶ │  the TV has proved that it has the key
 │  messages, encrypted ◀───────────────────────────▶ │
```

| Client hello | Bytes | |
|---|---|---|
| magic | 3 | `MRB` |
| version | 1 | 2 |
| key id | 8 | |
| public key | 65 | P-256, uncompressed (`04`, x, y), made for this connection |

| Server hello | Bytes | |
|---|---|---|
| magic | 3 | `MRB` |
| version | 1 | 2 |
| public key | 65 | as above |

Both lengths are exact. The magic and the version are checked first and stay where they are in every version. A public key that
is not a point on the curve ends the connection.

Both sides compute

```
shared = x coordinate of the ECDH result, 32 bytes
keys   = HKDF-SHA256(
             input key = shared,
             salt      = pairing key,
             info      = "MagicRemoteBridge v2 keys" || client hello || server hello,
             length    = 64)
```

The first 32 bytes of `keys` encrypt what the TV sends, the other 32 what the PC sends.

`Ready` is the first encrypted message in each direction. The TV sends nothing before it has checked the `Ready` of the PC, and
the PC acts on nothing before it has checked the `Ready` of the TV. `Ready` at any other time, or another message in its place,
ends the connection.

### Why it is safe

- Without the pairing key nobody can compute `keys`, not even as a man in the middle who does both key exchanges: the key is
  the salt of the derivation. A valid `Ready` therefore proves possession of it.
- The public keys are new for every connection. Somebody who records the traffic and gets the pairing key later cannot decrypt
  the recording, and messages of one connection are worthless in another.
- Both hello messages go into the keys. If one was changed on the way, the two sides have different keys.
- The directions have different keys, so a message cannot be sent back to where it came from.
- An attacker can make the PC answer with a `Ready` and test guesses of the pairing key against it. The key is 256 random bits,
  so guessing is hopeless.

## Encrypted messages

AES-256-GCM without additional data. The nonce has 12 bytes: the number of the message in this direction, starting with 0. It is
not transmitted. A message that is changed, missing, repeated or out of order therefore fails to decrypt, and that ends the
connection. After 2^32 messages in one direction the connection ends as well.

The content is always 8 bytes, so a message has 24 bytes with its tag. The equal length keeps the content of a message to itself,
but not everything about it: when messages are sent, and how many, still shows when the user is pointing and when typing. The first byte is the type, then follow the fields, and the rest is zero. A receiver ends the connection if the type is
unknown, a field has a value that is not allowed, or the rest is not zero.

| Type | Name | Sender | Fields |
|---|---|---|---|
| `00` | Ready | both | |
| `01` | Ping | both | |
| `02` | Pong | both | |
| `10` | Move | TV | dx `i16`, dy `i16`: relative movement in pixels, to the right and down; time `u16`: see below |
| `11` | Button | TV | pressed `bool`: the wheel button (OK) |
| `12` | LongPress | TV | the wheel button was held without moving. No Button for this press |
| `13` | Wheel | TV | delta `i16`: 120 is one notch, positive is away from the user (scroll up) |
| `14` | Key | TV | code `u16`, pressed `bool`: button of the remote, key code as the TV reports it |
| `15` | Text | TV | character `u32`: a Unicode scalar value from the keyboard on the screen |
| `16` | PointerVisible | TV | visible `bool`: whether the pointer of the remote is active |
| `17` | ShutDownConfirmed | TV | the user agreed to ConfirmShutDown |
| `20` | ConfirmShutDown | PC | ask the user whether the PC should be shut down |
| `21` | ToggleKeyboard | PC | show or hide the keyboard on the TV |
| `22` | PcDisplay | PC | active `bool`: 0 while the display of the PC is off or its screensaver runs. Sent after the handshake and whenever it changes. Until then the TV takes 1 |

A `bool` is 0 or 1.

The time of a Move is when the TV measured the movement, in ms, modulo 65536. The TV measures about every 10 ms, but the
network delivers moves in bunches, so the PC can use the differences between consecutive times (modulo 65536) to play the moves
back in the rhythm in which they were made. When the network was too slow and moves were added up before sending, the time is
that of the last measurement in them. The clock has no fixed start and is not related to the clock of the PC.

The TV allows its screensaver while it has no connection, while the HDMI input has no signal, and while the last PcDisplay said 0.

While one of the keys 8, 13, 33, 34 or 37 to 40 is held, the TV may send Key with `pressed` = 1 again and again, like a keyboard
does. Every other key is sent once when it goes down and once when it comes up. The TV releases everything that is pressed
before the remote stops steering the PC. If the connection ends first, the PC has to do that.

## Signs of life

A side that has received nothing for 4 seconds sends a Ping. The answer to a Ping is a Pong. A side that has received nothing
for 12 seconds ends the connection. Any valid message counts as a sign of life.

## End of the connection

There is no farewell message: either side closes the WebSocket or the TCP connection, for every reason. The TV then connects
again, with new keys. During the handshake the PC gives a reason with the WebSocket close code, so that the TV can tell the user
what to do:

| Code | Meaning |
|---|---|
| 4001 | The PC does not know the key id. The app has to be installed again from the PC |
| 4002 | The PC speaks another version. The app has to be installed again from the PC |

These codes are not authenticated. The TV uses them only to choose a text.

## Limits

What the protocol does not protect against:

- **Pairing.** The pairing key reaches the TV inside the app package, over the SSH connection of the TV's Developer Mode. The PC
  accepts the host key of the TV the first time it sees it, so an active attacker in the network at that moment can pose as
  the TV and take the key. Later installations check that the host key is still the same.
- **The TV itself.** Whoever can log in to the Developer Mode SSH of the TV can read the key from the installed app. While Key
  Server is on in the Developer Mode app, anybody in the network can download the private SSH key of the TV, and it is protected
  only by the short passphrase that the app shows. Turn Key Server off once the TV is paired.
- **Traffic analysis.** See above: the timing of the messages is visible.
- **Interruption.** Anybody who can drop packets can end the connection.

## Changes

A change of anything in this document, except for its wording, needs a new version number in the hello messages and in the label
of the keys. The label of the key id stays, so that a TV with an older app is still recognised and told to install it again
(4002) instead of being unknown (4001).

- Version 2: Move has the time, PcDisplay is new. A TV app of version 1 is refused with 4002.
