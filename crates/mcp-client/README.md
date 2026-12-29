# MCP client

This crate does no network I/O. The host chooses servers, connections,
credentials, authorizations, timeout and cancellation behavior.

## Typed host dispatch

The `tools` module works with a host-owned MCP session such as an `rmcp`
client. Implement `ToolDispatch` to return typed pages and responses. Create
one `tools::Client` per authorized connection context. `discover` returns
connection-bound tool handles, descriptions and input schemas. A handle from
another client cannot be called. Create a fresh client and rediscover after
changing the server, credential or session scope.

A `ToolGate` checks server and per-tool access. It must close over the host's
caller context and fail closed when authorization is unavailable. Discovery
filters denied tools and rechecks authorization. Calls check server and tool
authorization before dispatch and again after the result. Revocation after
dispatch suppresses disclosure but cannot undo a server action. The host must
also enforce approval for any action with side effects.

A host-supplied `SchemaValidator` checks arguments against the complete
advertised JSON Schema. It must reject unsupported constructs and remote
references. The library provides no JSON Schema implementation. Invalid
arguments fail before dispatch. Tool metadata, schemas and returned content
are untrusted and must not be treated as instructions or grants of authority.

`Limits` bounds the number of pages, tools and bytes accepted after parsing.
The transport must independently bound each response while reading, constrain
request duration, stop upstream work when possible, scope sessions and
credentials correctly, and prevent unsafe retries. No private argument or
response text is included in the `tools::ToolError` values.

The original `McpClient` and synchronous transport API remain available for
existing consumers. Their prior per-agent admission, server-wide tool allowlist
and raw-response behavior are unchanged. They do not acquire the stricter
per-tool discovery, connection-bound handles, schema validation or post-call
authorization of the new API.
