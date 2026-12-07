# Privacy policy

Open TouchDeck keeps Layouts, Devices, Pairings, settings and Plugin secrets on
your PC. It has no analytics, telemetry, advertising or automatic crash reporting.
It does not upload those records, your files, Tile actions or usage history.
Your own Plugins and Integrations can send requests and data to services you
configure on your behalf; those services have their own privacy policies.

## Spotify Plugin

The Spotify Plugin is off by default and connects directly from your PC to
Spotify using the personal Spotify Developer Dashboard Client ID you supply.
The privacy link on the Spotify page opens this file on the `main` branch, so it
always shows the current policy.

### What Open TouchDeck stores

- **Spotify refresh token:** stored in Windows Credential Manager (or your
  system keyring on other platforms), along with the Client ID binding,
  authorization timestamp and granted scopes. Access tokens stay in memory only
  and are never written to disk.
- **Client ID and playlist shortcuts:** your Client ID and any playlist
  shortcuts you add (their label and Spotify playlist URI) are saved in Open
  TouchDeck's local settings on this PC.
- **Playback data:** current track metadata, album artwork, Up next queue
  items, saved-track state and Spotify Connect device lists are kept only
  temporarily in memory while displayed. Open TouchDeck keeps no listening
  history.

### Where your data goes

Nothing goes anywhere except Spotify. Your Spotify tokens, playback commands,
library actions and metadata requests are sent only to Spotify's official
Accounts and Web API endpoints (`https://accounts.spotify.com` and
`https://api.spotify.com`), and album artwork is fetched from Spotify's official
image CDN (such as `https://i.scdn.co`) without your Spotify bearer token. Open
TouchDeck never transfers Spotify data to any third-party service.

### Deleting local data (Disconnect)

Clicking **Disconnect** on the Spotify Plugin page cancels active Spotify work,
deletes your stored refresh token from Windows Credential Manager (or your
system keyring on other platforms), and clears cached playback metadata,
artwork, queue items and Spotify Connect device data from the app and eligible
displays.

Changing the Client ID also clears the previous authorization and cached
Spotify data.

### Revoking access on Spotify's side

To revoke Open TouchDeck's access from your Spotify account:

1. Open [Spotify Account — Manage apps](https://www.spotify.com/account/apps/) and sign in.
2. Find the app you created in the Spotify Developer Dashboard.
3. Select **Remove Access**.

## Native 2.0 update checks

Automatic update checks default to on. The Rust updater checks on its first enabled
poll, then at most once every 24 hours while the Windows app runs. Linux never checks. Failed checks count
toward that interval. Restarting the app resets the interval. The Windows host starts the updater on a blocking worker after startup and reloads
the preference before every poll. Checks download and verify available updates.
About shows the result and offers **Install and restart** once an update is staged.
Installation requires that explicit action. Settings > This PC > Check for updates
turns automatic checks on and off; it does not start an immediate check.

An enabled check sends HTTPS GET requests to
`https://api.github.com/repos/Duresa7/OpenTouchDeck/releases?per_page=100&page=1`.
It can request further numbered pages to find the newest stable 2.x version (up to
ten pages; reaching the limit without finishing fails the check). Drafts,
prereleases and other major versions are ignored.

Requests carry `User-Agent: OpenTouchDeck/<installed app version>`. The API request
also carries `Accept: application/vnd.github+json`; downloads use
`Accept: application/octet-stream`. There is no request body, authentication token,
cookie, Device identifier, PC name or persistent app identifier. GitHub sees the
app version, request URL and the public IP address of your connection, plus normal
HTTPS connection information. Your network's DNS resolver can see hostname lookups.

When a newer release exists, the same operation downloads its `.msi.sig` and MSI
from this repository's GitHub Releases download URLs. GitHub can redirect downloads
to its release asset hosting. These requests disclose which release and installer
you download and use the same User-Agent. The updater verifies the MSI and its
signed filename and version with the public key built into the app. Temporary
downloads are removed when the update result is dropped, and any left by a quit
during a download are removed the next time the app starts. It refuses unsigned,
altered, differently signed or older updates.

**Install and restart** verifies the staged MSI's signature again, then starts
Windows Installer for the current user without requesting administrator access.
An app running as administrator refuses the operation; reopen it normally first.
The app saves queued editor changes and shuts down the Companion. After a successful
installation, the MSI reopens Open TouchDeck. Installation does not make another
update download request. Staging survives the app's exit so Windows Installer can
read it, and the next app start removes it. A verification or launch failure leaves
the current app open and shows an error in About.

## Turn checks off

The native preference is `automatic_update_checks` in `app-settings.json` in the
app's configuration folder. Turn off Settings > This PC > Check for updates; the
switch writes that field and keeps any other fields in the file. If the file is
damaged, the switch is off and says so, and nothing rewrites the file. You can also
close the app and create or edit that file, preserving any other fields:

```json
{ "automatic_update_checks": false }
```

On Windows the default path is
`%APPDATA%\io.github.duresa7.touchdeck\app-settings.json`. Source builds use
`td_core::app_dirs::Dirs::current().app_settings()`; on Linux the default folder is
`$XDG_CONFIG_HOME/io.github.duresa7.touchdeck` (normally
`~/.config/io.github.duresa7.touchdeck`). Development configuration overrides are
described in [setup](setup.md).

When this setting is false, the native updater makes no update requests, including
downloads. It checks the setting before every poll. Turning it off cannot recall
a request that has already been sent. Unreadable or corrupt settings return an
error instead of silently turning checks back on.

## Current 1.x app and other requested downloads

The frozen Electron 1.x app still checks `latest.json` on GitHub at startup and
every six hours, as described in [packaging](packaging.md). The new native
preference does not change the frozen Electron updater.

Apart from update checks and your Integrations, nothing leaves the PC
automatically. Features that you explicitly ask to fetch online content also make
requests: for example, picking an online icon downloads it from its provider, and
installing a curated icon pack downloads it from the npm registry. Offline icon
pack searches and local imports stay on the PC. These requested downloads are
separate from the update-check setting. Open TouchDeck does not send Layouts,
settings or usage data with them.
