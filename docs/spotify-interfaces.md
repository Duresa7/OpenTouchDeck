# Spotify Rust interfaces

The shared contracts live in `td_host::integrations::spotify`. Each lane edits
only its owned files and the tests it adds there. Coordinate changes to shared
types before editing them.

| Owner | Files |
| --- | --- |
| A · OAuth and tokens | `app/crates/td-host/src/integrations/spotify/{oauth,tokens}.rs` and OAuth/token test files |
| B · Web API | `app/crates/td-host/src/integrations/spotify/api.rs` and its HTTP adapter, fake server and test files |
| C · Companion source | `app/crates/td-host/src/integrations/spotify/source.rs`, `app/crates/td-companion/src/{integrations,live,controls,layouts,editor}` and their entry points and Spotify tests |
| Shared | `app/crates/td-host/src/integrations/spotify/{mod,model}.rs`, `app/crates/td-host/src/integrations/mod.rs`, this document and the Cargo manifests and lockfile |

Lane A implements `TokenSource` over `TokenEndpoint` and `TokenStore`. It
injects the browser and clock, owns the six-month authorization lifetime and
uses `SecretTokenStore` for the refresh record. Lane A exchanges the
`Authorization` fields from the loopback listener, including the exact
runtime redirect URI. Lane B implements `SpotifyApi` with one method per Web
API endpoint and accepts an `AccessToken` on each authenticated call. Artwork
has its own method without a token.

Lane C implements `SpotifySource` through the existing Integration registry
and Companion session. It supplies `Demand` from the reported Pages of
eligible Devices and the open Plugin preview. The source asks `TokenSource`
for a bearer and retries an explicit Web API 401 once with
`on_unauthorized`. Send writes serially, coalesce volume and keep cooldowns
shared. Read playback 400 ms after the last action of a burst, and once more
1.5 s after a skip that hasn't landed. Resolve row keys against the current view
before issuing a command. Use `device_eligibility` for delivery and controls
and `tile_eligibility` in the Tile panel. The Device push path already uses
the same typed reason for Spotify Tiles on physical Devices.

The UI writer reads `SpotifyPageModel` and emits `SpotifyPageIntent` through
the Companion page session. Spotify belongs in Audio alongside Media and
Volume. Mirror the Rust category in Slint's catalog. Use the saved Client ID
for Connect and Reconnect, and show the registered `redirect_uri` for Copy.
Link `PRIVACY_URL` from setup and About. Render only eligible looks and sizes,
put buttons outside the artwork and keep the Spotify mark and content link
visible. Now playing, Up next, playing controls, Connect target switching,
Likes and playlist shortcuts have separate typed fields or intents.
