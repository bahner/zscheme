# zscheme - Agent Notes

## Agent rules

- Never modify files outside this workspace without explicit user approval.
- Use British English for project-owned names and prose.
- Write DRY, KISS code: avoid duplicated logic and prefer the simplest
  implementation that meets the requirement.
- Keep `ma-core` `^0.15.0` or newer and `ma-zscheme` as published dependencies;
  do not commit local path dependencies.

## Cargo audit suppressions

- `.cargo/audit.toml` temporarily ignores `RUSTSEC-2026-0543` (`chrono` is
  unmaintained). It is only a Windows-build transitive dependency
  (`iroh` -> `netwatch` -> `wmi`) with no patched version available. This
  suppression must be removed once upstream drops `chrono`; do not treat a
  clean `cargo audit` as permanent while it is present.

## DID document publication

- Canonicalise a loaded bundle's legacy `created_at` to RFC 3339 UTC
  whole-second form and persist the migrated bundle before building documents.
- Use `SecretBundle::build_document` so `updatedAt` is renewed and the final
  extension data is covered by the proof.
- Call `Document::validate()` and `Document::verify()` immediately before every
  direct `IpfsDidPublisher::publish_document` call.

## Stdlib vs runtime ownership

The Scheme stdlib is deliberately generic. It contains purely evaluative helpers
common to all host applications, such as list utilities, string predicates, and
plain data transforms. MA actor, DID, ctx, and object-reference helpers belong
in `lib/runtime.zscheme`, not in stdlib. In particular, `resolve-ref` belongs to
the runtime lookup vocabulary.

`unique-list` is the generic shared list-set primitive that turns a candidate
list into a stable, de-duplicated answer. The runtime-specific `resolve-ref`
then adopts that shape as part of its answer contract: a flat list of DID
strings, with repeated DIDs collapsed before it crosses the avatar boundary.

## Events and avatar layer

Events do not belong to the runtime as an authoritative semantic surface. They
are a client-side, Operator-facing convenience stream: a human terminal can consume
room broadcasts / `:print`-style traffic as a narrative overlay, while the
runtime answers ordinary message/data questions through `ma-reply!` and structured
ctx maps. In other words, the event channel is consumer-visible machinery for
Operator, not a second world protocol to be reified in the runtime library.

The avatar layer is a client-side facade over the data forms. It resolves a
human word against the room snapshot and inventory, chooses a single `did:`
target when that is appropriate, and then calls the runtime actor methods such
as `:set-parent` / `:claim` / `:owner?` that implement the object movement and
ownership lifecycle. The avatar therefore owns the human-facing interpretation
and the one-argument convenience wrappers, not the authoritative runtime
semantics themselves.

All lambda-ma avatar and play-time policy belongs exclusively in the composed
`.z.scheme` layers, particularly `lib/avatar.zscheme` and `lib/events.zscheme`.
The host delivers typed unsolicited events but must not sequence `:hold`,
`:child`, `:set-parent`, `:claim`, `:drop`, `:put`, or any other world verb.
`on-event` in zscheme owns `:parent` handshakes and every
container/duckie/object-transfer decision.

Exit traversal is `:move` all the way and lives in the lambda-ma actors plus
the avatar's thin wrappers. `go <direction...>` joins its words and resolves
them against the room's `exits` to one local name (a partial word such as
`rope` selects `hanging rope`; no match or ambiguity is reported before any
message is sent), mints a `traverseId`, and sends one `:move` ctx to the current
room; the room hands it to the passage, the passage
routes it and relays the destination's answer back, and the room removes the
traveller and forwards the move ctx. The answer arrives as a `:move` event
carrying either `deny` or the established `exit` room plus `key`; `event-move`
then sends `:enter { did, traverseId, name, nick, key }` to that room. The human
avatar holds exactly one live traversal and ignores any answer whose
`traverseId` does not match it. Repeating the same `go` in the same direction
while it is waiting reuses the same id instead of starting a second movement.
The destination's `:child` may arrive before the entry reply settles
`.my.ctx.room`; that room is the intended new parent, never a stale room to
`:leave`. A locked passage answers `deny`; it is opened by presenting its lock secret with
`unlock <direction> with <secret>` (which sends `:unlock` straight to the
passage; a lock is global, never per-player). Narration uses the LambdaCore
props (`leave_msg`, `oleave_msg`, `arrive_msg`, `oarrive_msg`, `nogo_msg`,
`onogo_msg`); a room's `public` prop decides whether it admits directly or
requires a key.

Durability follows the same path: `dig <direction> [to <name...>] [back <direction>]`
creates the passage (and a room when none is named), and the room broadcasts
`:dig` only once that passage is installed. `to`, `back`, and `with` are hard
separators in the avatar grammar, so a multi-word room name never swallows the
return direction: `dig down to "Top of a very large tree" back up`. `back`
names the same passage in the destination room (default: the source direction),
so either endpoint may use its own word. A local exit name may contain spaces;
`go` joins and resolves its words against the room's exits, while `fill` and
`delve` join their words into one direction, so a name such as `a old mirror`
needs no quoting. A passage DID-URL in the first slot is
the local rename form — `dig did:ma:<runtime>#passage-… up` rebinds this room's
`exits` entry and never digs a new passage; each room's local name is cosmetic
and independent. `event-dig` uses the `:dig` broadcast to make the digger's own
avatar walk the new direction, so digging does not race a follow-up `go`; other
occupants only see the narration.

The host forwards **every** unsolicited actor term, not a curated subset, and no
longer validates argument shapes. `on-event` is therefore the only filter:
unknown verbs must be ignored silently, and a handler must not assume its
arguments have the shape a well-behaved actor would send. Treat every event
payload as untrusted remote input — check `(map? ctx)` before `map-ref`. A
handler failure must propagate to the host, which runs every event in its own
task and renders the failure as an error line; never `display` a caught error
as ordinary narrative output.

Room broadcasts are attributable: a child ctx names its room in `parent`. A
client SHOULD drop, and must not cache, an event whose ctx names a room other
than `.my.ctx.room`, and SHOULD send that stale room an argument-free `:leave`
so its backlog stops. This is the courtesy departure the profile recommends;
the room remains authoritative for its own `children`. `:narrate` is exempt
because it carries no ctx and a room's direct "You arrive." can precede the
entry reply that settles `.my.ctx.room`. The client also sends `:leave` to the
previous room when it enters a different one. Do not remove either path while
the profile's house handoff is unimplemented.

`:roll-call-child` is answered like any other node: re-announce to our own
cached parent with the ordinary `:parent <ctx>`. The pinger's identity is
irrelevant, and answering must have no parenting side effects. Roll-call is
runtime policy — a client only ever answers one, never starts one.

All object arguments use one resolver over the room's children (`who`,
`agents`, `things`) plus its `exits` map (local name → exit DID-URL, presented
as `exit` entries), followed by inventory contents. Exactly one match is
accepted; no match is an error, and multiple matches list their DID/DID-URLs so
the user can rephrase or supply an exact address. An ambiguous candidate also
shows `in inventory` when its ctx parent matches `.my.ctx.inv`, or `in <room
name>` when its parent matches the cached room ctx actor. Other parents are not
looked up or labelled. A bare DID has no identity actor, so `look` renders the
resolved child ctx rather than requiring a message round-trip.
Ordinary object actor verbs dispatch through `(command object method . params)`;
do not duplicate `resolve-one` plus `actor-call` in each command wrapper.
`look <object>` uses the same room-plus-inventory candidate pool, but renders
the resolved child ctx locally rather than calling the target actor.

Node data has one authoritative child-ctx collection, `children`, and only
one. Do not introduce parallel child lists for different kinds, lifecycle or
state, inventory, occupancy, or presentation. Resolver and presentation views
must filter or otherwise derive from `children`; duplicating the collection
creates inconsistent parentage, updates, persistence, and removal behaviour.

`give <object...> to <person...>` is a consent-based ownership offer. The
object resolves through the ordinary room-plus-inventory pool to a DID-URL;
the recipient resolves only through the room's `who` entries to a different
bare DID. The avatar sets a host-generated one-time recovery secret on the
object, then sends the recipient an ordinary text message containing the full
`claim <object-did-url> <secret>` command. It never changes `owner` directly,
and received offer text is never evaluated automatically.

Local hand and inventory slots (`held-item`, `.my.ctx.inv`) are client-side
bookkeeping, not authority. They are cleared by the old parent's own `:parent`
confirmation after a real move, or by the runtime fragment router's explicit
`unknown entity fragment` reply when the named actor no longer exists. Never
infer absence from silence, a timeout, or a transport error, and never clear a
slot optimistically: those cases must propagate as errors and keep the slot.

`lib/stdlib.zscheme`, `lib/runtime.zscheme`, `lib/avatar.zscheme`, and
`lib/events.zscheme` are the four authoritative development layers.
`lib/.z.scheme` is their ignored, generated physical concatenation in that
order; `lib/.z.scheme.cid` is the versionable publication result. Use
`make zscheme-cid` to publish only that combined startup source. Keep the
composition ordinary Scheme; do not add a namespace, module, or dynamic loading
framework around it.

## Scheme host contract

The evaluator is provided by `ma-zscheme`; this repository supplies native I/O through `CliCtx`.

Inside Scheme parentheses, programs use hash-dot local paths exclusively: `#.my.path`. Never accept bare dot paths as Scheme list heads. This does not change any host terminal command grammar outside Scheme expressions. The evaluator strips `#` only when calling the internal `SchemeCtx::eval_dot` host method.

- `ipfs-get` uses `SchemeCtx::fetch_bytes` and returns opaque bytes.
- `ipfs-cat` uses `SchemeCtx::fetch_path` and returns UTF-8 text.
- `ipfs-name-resolve` uses `SchemeCtx::resolve_ipns` and returns an `/ipfs/<cid>` reference without loading content.
- `include` is the only one of these operations that evaluates fetched Scheme source.
- Preserve `SchemeVal::Bytes` as CBOR byte strings and string-keyed maps as CBOR maps in message traffic.
- Delegate DID/IPNS resolution to `ma_core::KuboDidResolver` and content reads to `ma_core::cat_bytes`; do not duplicate Kubo RPC handling in `CliCtx`.

For unreleased cross-repository APIs, validate with temporary Cargo `--config patch.crates-io.<crate>.path=...` overrides and leave `Cargo.toml` and `Cargo.lock` on registry sources.
