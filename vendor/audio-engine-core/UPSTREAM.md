# Upstream provenance

This source tree is based on `audio-engine-core` 2.2.0 at upstream revision
`c5a5e86021d64cbecfc17eac0bdb11fd97cc7c91`.

Local changes are intentionally limited to the decoder's configured HTTP source
policy and its tests. Legacy decoder entry points remain public-only. The new
opaque policy can authorize one configured origin and path subtree, checks DNS,
literal hosts, redirects, Range and full-download fallback, disables ambient
system proxies, caps redirects at ten hops, and rejects nested encoded path
escapes. Application-supplied credentials remain separate from the policy and
are attached only after target validation.

Keep the MIT and Apache-2.0 license files with this snapshot. When refreshing the
upstream base, preserve these security boundaries and run the local configured
source fixtures before changing the root dependency or lockfile.
