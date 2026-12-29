# Chat turns

One Conversation per authorized scope. Serialize start and finish. The caller supplies approved instructions, evidence and a fail-closed guard. A successful start returns bounded messages and an opaque run sequence. Only finish with a verified, disclosable answer appends an exchange. Pass None on every other terminal path. The host owns expiry, identity, deduplication, source authorization and external cancellation. A completed pair is retained only if it fits in the byte budget. Earlier pairs are trimmed whole.

Adding Message::Assistant affects exhaustive Rust matches in downstream code. Both bundled adapters encode prior answers as assistant messages. Tests use invented strings.
