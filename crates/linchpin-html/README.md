# Unstyled conversation fragments

The conversation module renders escaped HTML without CSS or scripts. The host chooses labels, layout, styles, form destinations, authorization and actions. It must validate submitted names and values, reauthorize citations, and enforce input limits on the server.

- `utterance` and `composer` render plain text and a labelled textarea.
- `citation` submits an opaque reference without creating a link or navigating to an untrusted URL.
- `status` creates a polite live region. Keep that region in the DOM when changing its text. `generation` also adds an indeterminate progress indicator for an active generation. Remove the indicator at a terminal state.
- `action` submits a host-supplied action such as stop or retry. `feedback` groups labelled choices in a fieldset.
- `artifact` shows plain text for review. The host owns any action that applies it.
- `model_selector` renders a labelled select. An absent, unknown or disabled initial selection leaves the required prompt selected. The host still checks a submitted model against its current permissions.

Forms, route registration, anti-replay fields and all behavior remain with the host. Escape guarantees apply to these text fragments, not to markup added by a host. Browser defaults are usable without a stylesheet. Production hosts must check contrast, focus visibility, screen-reader behavior and responsive layout in their own themes.

The example is a synthetic equipment manual. From the workspace root run

```sh
cargo run --offline --locked -p linchpin-html --example conversation > /tmp/conversation.html
uv run --offline --no-project --with playwright python crates/linchpin-html/tests/browser.py /tmp/conversation.html
```

The browser check requires a locally installed Playwright Chromium headless shell. It covers keyboard focus, accessible names, disabled controls, host submissions and two independent host styles.
