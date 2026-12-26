# 0004 — The binary link codec is acc (CBOR retired)

> **Languages:** [English](ADR-0004-link-codec-is-acc.md) (primary) · [中文](ADR-0004-link-codec-is-acc.zh-CN.md)

**Status:** Accepted (2026-12-25), landed — `encoding.rs` (`Encoding { Json, Acc }`), `payload.rs` (`encode_acc_value`/`decode_acc_value`/`split_bytes`, `$acc` marker), `induction-guest` (`AccReader`/`AccWriter`), `ciborium` removed from the workspace. Supersedes the "`json` | `cbor`" codec line of ADR-0001.

## Context

ADR-0001 shipped two link codecs: JSON lines and CBOR documents (ciborium), with a `{"$cbor": "<base64>"}` JSON spelling for an opaque byte payload and a real CBOR byte string on a CBOR link.

Since then the stack moved its binary value format to **acc**: fluxen retired CBOR for acc (fluxen ADR 0080), okm stores acc v10 documents, effector's payload is an `acc::Value`, aura's rows are acc documents and prism's `/ws` client leg is acc. Induction was the last CBOR island.

The frames themselves are a JSON-shaped dynamic object tree (`serde_json::Value`: null, bool, number, string, array, string-keyed object). acc's variant layer is the same data model plus native bytes: no tags, no non-text map keys, no integers beyond i64/u64, no indefinite-length items — none of which induction frames ever used (the vocabulary was JSON before CBOR existed).

## Decision

**1. `Encoding { Json, Acc }`, spellings `json` and `acc`.** `cbor` is the retired spelling of the binary codec: `Encoding::parse` and the serde `Deserialize` accept it as an alias for `Acc` (persisted declarations and an env written by an older host keep working), serialization writes `acc` only. There is no CBOR codec in this workspace.

**2. An acc link is one unframed acc variant value per frame.** No version byte: the codec is declared per link through `INDUCTION_ENCODING` (same as JSON lines), and the variant head carries the payload length, so sequential values frame themselves — no terminator, no external length prefix. The guest's `AccReader` decodes from a growing buffer (`Error::Eof` means "needs more bytes"), the writer emits one `encode_acc_value` buffer per frame.

**3. One conversion site for the JSON-shaped value.** `encode_acc_value` / `decode_acc_value` / `split_bytes` in `induction-protocol::payload`: non-negative integers become `Uint`, negative ones `Int`, reals `Float`; objects become string-keyed maps; a variant byte cell (type nibble 7) is lifted out of the tree into `FrameBytes` at its path (leaving `null`), and `FrameBytes::embed` puts the JSON spelling back for `Value`-typed seams. The conversion deliberately does NOT go through acc's serde / JSON-text boundary: that boundary spells integers above 2^53 as text strings; this conversion is lossless for every `u64`/`i64`.

**4. The opaque-payload marker is `$acc`.** On an acc link `Ctx::emit_bytes` writes a native variant byte cell; on a JSON link it stays `{"$acc": "<base64>"}`. `$cbor` is not read or written.

**5. `ciborium` leaves induction entirely.** `induction-protocol` depends on `acc` and `base64`; `induction-guest` on `acc`; tests use acc like production does.

## Consequences

- One binary value format across induction, effector, aura, gravity, prism, fluxen and okm; no second binary codec (or dependency) in the stack.
- The host-side acc link lives where the host carrier already is (effector's `carrier/exec.rs`); `induction-host`'s link stays JSON-lines. Anything that declared `cbor` (a booth encoding, a node language vocabulary entry, a persisted booth record) now speaks acc under the retired spelling or is migrated to `acc` in the same wave.
- Frame size is in the same class as CBOR (if anything slightly smaller on small containers: containers are length-delimited without a count); the win is unity and native bytes, not a size claim.
- A stale peer that still speaks CBOR against an acc link fails at decode (malformed frame), never silently: both sides are installed together.
