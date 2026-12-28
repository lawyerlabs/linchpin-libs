# Rules for agents in linchpin-libs

`lawyerlabs/linchpin-libs` is the home for reusable Rust crates owned by
Linchpin. It is not an app: it holds no app policy, no `ee/` code, and no
dependency on any Sign, Share or Setup crate.

The key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are used as in
RFC 2119 and RFC 8174. When you depart from a SHOULD, say so and why in
the PR.

## Branch flow

1. Feature and fix branches start from `origin/dev` and target `dev`.
   `main` is the pin source: it receives reviewed promotions from `dev`,
   not feature or fix branches.
2. Apps pin this repo at one `rev` merged on `main`. A `rev` move in a
   consumer is its own PR.
3. Work in a worktree inside the repo at
   `.worktrees/<branch-name-with-slashes-as-dashes>`, never on `dev`,
   `wip` or `main`. Stage files by name; never `git add -A` from a
   directory that contains a worktree.
4. You MUST ask your operator before any step a new commit cannot undo:
   publishing, releasing, using a secret, spending money, force-pushing
   anything but your own PR branch, deleting a branch or tag, merging,
   approving, or closing or relabelling what you did not open.

## Code

5. Crates live in `crates/<name>` and inherit `version`, `edition`,
   `license` and `repository` from the workspace. Workspace edition is
   2024 and `rust-version` is 1.95; new code MUST compile at that MSRV.
   Dependencies are pinned in `[workspace.dependencies]` and a crate
   enables only the features it needs, with `default-features = false`
   unless a default is deliberate and recorded in the PR.
6. Crates MUST use `#![forbid(unsafe_code)]`. Non-test code SHOULD NOT
   panic; return typed errors instead. Do not silence a lint with an
   `allow` attribute or a lint-config edit — fix the code.
7. A crate reports facts only: provenance, confidence and dropped-content
   notes. Wording, labels and policy (for example "unredacted" or
   "approximate") belong to the consuming app, never to this repo.
8. No network access, except to loopback and through the two LLM
   provider paths named below. A crate MUST NOT fetch,
   download or phone home at build or run time; models and other data
   are supplied by the caller as file paths or bytes. Never bundle
   models or real documents in Git. Fixtures MUST be synthetic.
   A crate MAY send requests to a local model endpoint on the same
   machine. Such a crate MUST:
   - accept only a literal loopback IP address (`127.0.0.0/8` or
     `::1`), not a host name, and refuse any other address before
     connecting;
   - ignore proxy settings and refuse redirects;
   - set finite connect and read timeouts;
   - never put request or response content, or provider error text,
     in logs or error messages.
   Exception (owner decision, 2026-12-26): two LLM provider paths MAY
   send requests off the machine. They are the `linchpin-llm-openrouter`
   crate and `OpenAiClient::with_https` in `linchpin-llm-openai`. The
   caller chooses the crate or constructor on purpose. These paths send
   only when the caller calls `complete`. `OpenAiClient::new` and every
   other crate keep the loopback rule.
   Both paths MUST use HTTPS, verify the server certificate against the
   public Mozilla roots, ignore proxy settings, refuse redirects, set
   finite timeouts, cap the response body and keep keys, hosts, content
   and provider error text out of errors and logs. They MUST NOT offer a
   way to turn verification off. In addition:
   - OpenRouter sends only to `https://openrouter.ai/api/v1`. It refuses
     an empty API key or model.
   - The OpenAI option sends to the HTTPS base URL that the caller
     supplies. The API key is optional. It refuses `http://`, user
     information, a query, a fragment and a base URL that ends in `/v1`.
     A server with a private or self-signed certificate is refused.

   Tests MUST use a local mock server, never a real model or a remote
   host.
9. Do not read GPL, LGPL or AGPL source. Dependencies whose licences are
   not on the allowlist MUST NOT be added; record every new dependency
   in `ATTRIBUTION.md` and `NOTICE` before merging it. The allowlist is in
   [`crates/doc-convert/ATTRIBUTION.md`](crates/doc-convert/ATTRIBUTION.md).

## Tests and checks

10. Integration tests SHOULD be one binary per crate, `tests/it/main.rs`.
    Assert relations (contains, order, row counts), not exact output.
11. Before opening a PR, run:
    - `cargo fmt --all --check`
    - `cargo clippy --workspace --all-targets --locked -- -D warnings`
    - `cargo test --workspace --locked`
    Report in the PR what ran and what did not. A check that fails on
    `main`/`dev` is not yours to fix; link the failing run instead.
12. Local build cache: use a `CARGO_TARGET_DIR` under
    `~/.cache/linchpin-apps/`, never RAM-backed `/tmp`. Do not clear a
    shared cache while a build is running.
13. Windows builds MUST be verified on a real Windows runner, never by
    cross-checking from Linux. A feature that only builds on Linux MUST
    stay behind a cargo feature until a Windows build is proven.
